//! State of the daemon and everything that changes it from the window's side.
//!
//! One lock, held only for short looks and changes: never while a command runs, the engine is
//! called or the user is asked.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, atomic::AtomicBool, mpsc},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use lumen_proto::*;
use serde::{Deserialize, Serialize};

use crate::{
    engine::{self, Conn, Engine, Provider},
    library::{self, Library},
    mcp::Server,
    settings::{self, Settings, write_atomic},
    trust,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Edit {
    pub path: PathBuf,
    pub before: Option<String>,
    pub after: String,
    pub turn: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Used {
    pub name: String,
    pub path: String,
    pub tokens: u32,
    pub why: String,
}

/// One chat. Serialised as it is; `live` is what does not survive a restart.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub project: String,
    pub mode: Mode,
    pub model: String,
    pub effort: String,
    pub items: Vec<Item>,
    pub status: Status,
    pub queue: Vec<String>,
    pub jcode: String,
    pub turn: u32,
    pub turn_label: String,
    pub edits: Vec<Edit>,
    /// Files the model has seen: read by the agent or added with `@`.
    pub files: Vec<Used>,
    /// Rules with `paths` and skills already sent in full.
    pub loaded: Vec<Used>,
    /// What the instructions looked like when the model last got them.
    pub sent: BTreeMap<String, String>,
    pub context: Vec<CtxSnapshot>,
    pub updated_ms: u64,
    /// Started by an automation: its actions do not start other automations.
    pub from_auto: bool,
    /// "wait" | "skip" | "stop"
    pub on_permission: String,
    #[serde(skip)]
    pub live: Live,
}

#[derive(Default)]
pub struct Live {
    pub conn: Option<Conn>,
    pub asks: HashMap<u64, mpsc::Sender<Answer>>,
    pub jobs: HashMap<u32, Arc<Job>>,
    /// Results that came after the 100 seconds, to be sent when the turn is over.
    pub late: Vec<String>,
    pub compacting: bool,
    pub dirty: bool,
    pub usage: Option<(u32, u32)>,
    /// Set by Stop: what still comes from the old turn is dropped.
    pub stopped: bool,
    /// jcode is working on a turn. A chat can wait for the user while jcode is idle.
    pub busy: bool,
    pub subs: Vec<Conn>,
    /// Goes up with every Stop. Whatever began under an older number must not act any more.
    pub stops: u64,
}

impl Chat {
    pub fn settle(&mut self) {
        self.status = if !self.live.asks.is_empty() {
            Status::Waiting
        } else if self.live.busy {
            Status::Working
        } else {
            Status::Idle
        };
    }
}

pub struct Job {
    pub pid: i32,
    pub out: PathBuf,
    pub line: String,
    pub ended: Mutex<Option<i32>>,
    pub killed: AtomicBool,
}

#[derive(Default)]
pub struct Slot {
    pub state: String,
    pub error: String,
    pub server: Option<Arc<Server>>,
}

#[derive(Default)]
pub struct State {
    pub set: Settings,
    pub broken_settings: String,
    pub conn: Connection,
    pub sandbox: Sandbox,
    pub projects: HashMap<String, Known>,
    pub chats: BTreeMap<String, Chat>,
    pub runs: Vec<RunView>,
    pub used: BTreeMap<String, u64>,
    /// Automation file → its last text without errors.
    pub good: BTreeMap<String, String>,
    pub servers: BTreeMap<(String, String), Slot>,
    pub next: u64,
}

#[derive(Default)]
pub struct Known {
    pub lib: Library,
    pub trust: Trust,
    pub changed: Vec<ChangedFile>,
    pub runs: Vec<Runnable>,
    pub files: Vec<String>,
}

pub struct Core {
    pub st: Mutex<State>,
    pub engine: Mutex<Option<Engine>>,
    pub tick: Mutex<u64>,
    pub changed: Condvar,
    /// One reading of the files at a time. Without it a slow reading that began before
    /// "Trust folder" could put the old answer back over the new one.
    pub reading: Mutex<()>,
    /// The scripted model of the demo: (address, key).
    pub scripted: Option<(String, String)>,
}

impl State {
    pub fn id(&mut self) -> u64 {
        self.next = self.next.max(now_ms() * 1000) + 1;
        self.next
    }
    pub fn lib(&self, project: &str) -> Library {
        self.projects.get(project).map(|k| k.lib.clone()).unwrap_or_default()
    }
    pub fn model(&self, id: &str) -> Option<&Model> {
        self.conn.models.iter().find(|m| m.id == id)
    }
    /// Carry favourites and hidden models from the settings into the list.
    pub fn mark(&mut self) {
        for m in &mut self.conn.models {
            (m.starred, m.hidden) = (self.set.starred_models.contains(&m.id), self.set.hidden_models.contains(&m.id));
        }
    }
    /// The effort if this model takes it, else the default.
    pub fn fit(&self, model: &str, effort: &str) -> String {
        self.model(model).filter(|m| m.efforts.iter().any(|e| e == effort)).map(|_| effort.to_owned()).unwrap_or_default()
    }
    /// "cc/opus-high", chosen before copies were folded, is "cc/opus" with high effort.
    fn unfold(&self, model: &mut String, effort: &mut String) {
        if self.model(model).is_none()
            && let Some((base, e)) = engine::split_effort(model)
            && self.fit(base, e) == e
        {
            (*model, *effort) = (base.to_owned(), e.to_owned());
        }
    }
}

impl Core {
    pub fn new(scripted: Option<(String, String)>) -> Result<Arc<Core>> {
        for d in ["chats", "out", "trust"] {
            fs::create_dir_all(paths::data().join(d))?;
        }
        let mut st = State::default();
        match Settings::load() {
            Ok(s) => st.set = s,
            Err(e) => st.broken_settings = format!("{e:#}"),
        }
        let read = |n: &str| fs::read_to_string(paths::data().join(n)).ok();
        st.runs = read("runs.json").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        for r in st.runs.iter_mut().filter(|r| r.live) {
            (r.live, r.word) = (false, "Interrupted".into());
        }
        (st.used, st.good) = read("state.json").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        for f in fs::read_dir(paths::data().join("chats"))?.flatten() {
            let Ok(mut c) = fs::read_to_string(f.path()).map_err(drop).and_then(|t| serde_json::from_str::<Chat>(&t).map_err(drop)) else {
                eprintln!("skipped an unreadable chat: {}", f.path().display());
                continue;
            };
            // Whatever was going on ended with the previous daemon.
            if c.status != Status::Idle {
                c.status = Status::Interrupted;
            }
            for i in &mut c.items {
                match i {
                    Item::Tool { state: s @ RunState::Running, job, .. } => (*s, *job) = (RunState::Stopped, None),
                    Item::Ask { state: s @ AskState::Pending, .. } => *s = AskState::Denied,
                    _ => {}
                }
            }
            st.chats.insert(c.id.clone(), c);
        }
        st.conn = Connection {
            endpoint: st.set.endpoint.clone(),
            model: st.set.model.clone(),
            effort: st.set.effort.clone(),
            has_key: settings::key_file().exists() || !st.set.key_env.is_empty(),
            key_from: if st.set.key_env.is_empty() { "Stored by Lumen".into() } else { st.set.key_env.clone() },
            found_env: ["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "OPENROUTER_API_KEY"]
                .into_iter()
                .find(|k| std::env::var(k).is_ok_and(|v| !v.is_empty()))
                .map(str::to_owned),
            scripted: scripted.is_some(),
            ..Default::default()
        };
        st.sandbox = crate::sandbox::check();
        let core = Arc::new(Core { st: Mutex::new(st), engine: Mutex::new(None), tick: Mutex::new(0), changed: Condvar::new(), reading: Mutex::new(()), scripted });
        core.refresh();
        Ok(core)
    }

    pub fn bump(&self) {
        *self.tick.lock().unwrap() += 1;
        self.changed.notify_all();
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let r = f(&mut self.st.lock().unwrap());
        self.bump();
        r
    }

    /// For bookkeeping no window shows.
    pub fn with_quiet<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut self.st.lock().unwrap())
    }

    /// Change one chat. `None` when it is gone.
    pub fn chat<R>(&self, id: &str, f: impl FnOnce(&mut Chat) -> R) -> Option<R> {
        self.with(|st| {
            let c = st.chats.get_mut(id)?;
            c.live.dirty = true;
            c.updated_ms = now_ms();
            Some(f(c))
        })
    }

    pub fn save_settings(&self) -> Result<()> {
        let st = self.st.lock().unwrap();
        if !st.broken_settings.is_empty() {
            bail!("{}. Fix it first: Lumen will not overwrite it.", st.broken_settings);
        }
        st.set.save()
    }

    /// Write chats that changed. Text is made under the lock, files are written after it.
    pub fn save(&self) {
        let (chats, runs, state) = {
            let mut st = self.st.lock().unwrap();
            let chats: Vec<_> = st
                .chats
                .values_mut()
                .filter(|c| c.live.dirty)
                .filter_map(|c| {
                    c.live.dirty = false;
                    Some((c.id.clone(), serde_json::to_vec(c).ok()?))
                })
                .collect();
            (chats, serde_json::to_vec(&st.runs).unwrap_or_default(), serde_json::to_vec(&(&st.used, &st.good)).unwrap_or_default())
        };
        let put = |name: String, data: &[u8]| {
            let p = paths::data().join(name);
            if fs::read(&p).ok().as_deref() != Some(data)
                && let Err(e) = write_atomic(&p, data)
            {
                eprintln!("{e:#}");
            }
        };
        for (id, data) in chats {
            put(format!("chats/{id}.json"), &data);
        }
        put("runs.json".into(), &runs);
        put("state.json".into(), &state);
    }

    // ── files on disk ────────────────────────────────────────────────────────

    /// Read projects and libraries again; tell the windows only if something is different.
    pub fn refresh(&self) {
        let _one = self.reading.lock().unwrap();
        let (set, used, mut good, list) = {
            let st = self.st.lock().unwrap();
            let mut list: Vec<PathBuf> = st.set.recent.clone();
            list.extend(st.chats.values().map(|c| PathBuf::from(&c.project)).filter(|p| !st.set.recent.contains(p)));
            list.sort();
            list.dedup();
            (st.set.clone(), st.used.clone(), st.good.clone(), list)
        };
        let mut found = HashMap::new();
        for p in list.into_iter().filter(|p| p.is_dir()) {
            let (t, changed) = trust::state(&p, &set);
            let mut lib = library::load(Some(&p), matches!(t, Trust::Trusted), &set, &used);
            for a in &mut lib.autos {
                if a.good.is_empty() {
                    // The file has an error: the last good version stays in force.
                    a.good = good.get(&a.path).cloned().unwrap_or_default();
                    a.enabled = automation::Automation::parse(&a.good).is_ok_and(|x| x.enabled);
                } else {
                    good.insert(a.path.clone(), a.good.clone());
                }
            }
            let mut files = vec![];
            list_files(&p, &p, 6, &mut files);
            let runs = library::runnables(&p);
            found.insert(p.display().to_string(), Known { lib, trust: t, changed, runs, files });
        }
        let mut st = self.st.lock().unwrap();
        let same = st.projects.len() == found.len()
            && found.iter().all(|(k, n)| {
                st.projects.get(k).is_some_and(|o| o.lib == n.lib && o.trust == n.trust && o.changed == n.changed && o.files == n.files && o.runs == n.runs)
            });
        st.good = good;
        if !same {
            st.projects = found;
            drop(st);
            self.bump();
        }
    }

    // ── connection ───────────────────────────────────────────────────────────

    pub fn key(&self) -> String {
        if let Some((_, k)) = &self.scripted {
            return k.clone();
        }
        let env = self.st.lock().unwrap().set.key_env.clone();
        if env.is_empty() {
            fs::read_to_string(settings::key_file()).unwrap_or_default().trim().to_owned()
        } else {
            std::env::var(env).unwrap_or_default()
        }
    }

    pub fn connect(&self, endpoint: &str, key: &str, use_env: bool) -> Result<()> {
        let endpoint = endpoint.trim().trim_end_matches('/').to_owned();
        self.with(|st| {
            st.conn.state = ConnState::Checking;
            st.conn.endpoint = endpoint.clone();
        });
        let env = self.st.lock().unwrap().conn.found_env.clone().filter(|_| use_env);
        let real = match (&env, key.is_empty()) {
            (Some(e), _) => std::env::var(e).unwrap_or_default(),
            (None, true) => self.key(),
            (None, false) => key.trim().to_owned(),
        };
        let state = match engine::probe(&endpoint, &real) {
            engine::Probe::Rejected => ConnState::Rejected,
            engine::Probe::Unreachable(detail) => ConnState::Unreachable { detail },
            engine::Probe::Ok(models) => {
                // Only a connection that works is kept.
                if self.scripted.is_none() && env.is_none() && !key.is_empty() {
                    settings::store_key(&real)?;
                }
                let n = models.len();
                self.with(|st| {
                    st.conn.models = models;
                    st.mark();
                    let mut own = (std::mem::take(&mut st.conn.model), std::mem::take(&mut st.conn.effort));
                    st.unfold(&mut own.0, &mut own.1);
                    if st.model(&own.0).is_none() {
                        own.0 = pick_model(&st.conn.models);
                    }
                    own.1 = st.fit(&own.0, &own.1);
                    (st.conn.model, st.conn.effort) = own;
                    let mut chats = std::mem::take(&mut st.chats);
                    for c in chats.values_mut() {
                        st.unfold(&mut c.model, &mut c.effort);
                    }
                    st.chats = chats;
                    st.conn.has_key = !real.is_empty();
                    st.set.endpoint = endpoint.clone();
                    st.set.model = st.conn.model.clone();
                    st.set.effort = st.conn.effort.clone();
                    if env.is_some() || !key.is_empty() {
                        st.set.key_env = env.clone().unwrap_or_default();
                    }
                    st.conn.key_from = if st.set.key_env.is_empty() { "Stored by Lumen".into() } else { st.set.key_env.clone() };
                });
                // The next message starts jcode with the new address.
                *self.engine.lock().unwrap() = None;
                self.save_settings()?;
                ConnState::Connected { models: n }
            }
        };
        self.with(|st| st.conn.state = state);
        Ok(())
    }

    /// A connection to jcode for one chat, starting jcode when needed.
    pub fn open_engine(&self) -> Result<(Conn, mpsc::Receiver<serde_json::Value>)> {
        let provider = {
            let key = self.key();
            let st = self.st.lock().unwrap();
            Provider { endpoint: st.conn.endpoint.clone(), key, model: st.conn.model.clone(), models: st.conn.models.clone() }
        };
        if provider.endpoint.is_empty() {
            bail!("No model is connected yet. Open Settings and connect one.");
        }
        let mut e = self.engine.lock().unwrap();
        let usable = e.as_mut().is_some_and(|e| e.alive() && e.provider.endpoint == provider.endpoint && e.provider.key == provider.key);
        if !usable {
            // Drop first: the old one holds the socket path.
            *e = None;
            match Engine::start(provider) {
                Ok(new) => *e = Some(new),
                Err(err) => {
                    drop(e);
                    self.with(|st| st.conn.state = ConnState::EngineFailed { detail: format!("{err:#}") });
                    return Err(err);
                }
            }
        }
        e.as_ref().unwrap().open()
    }

    // ── requests from the window ─────────────────────────────────────────────

    pub fn open_project(&self, path: &str) -> Result<String> {
        let p = fs::canonicalize(paths::untilde(path.trim())).with_context(|| format!("There is no folder {path}"))?;
        if !p.is_dir() {
            bail!("{path} is not a folder");
        }
        // With Lumen's own data inside, every command could reach the key and the trust records.
        for own in [paths::data(), paths::config(), paths::claude()] {
            if fs::canonicalize(&own).unwrap_or(own).starts_with(&p) {
                bail!("{} holds Lumen's own files. Open a project folder inside it.", paths::tilde(&p));
            }
        }
        self.with(|st| {
            st.set.recent.retain(|r| *r != p);
            st.set.recent.insert(0, p.clone());
            st.set.recent.truncate(12);
        });
        self.save_settings()?;
        self.refresh();
        Ok(p.display().to_string())
    }

    /// A folder an automation works in: known to Lumen, without moving it up the recent list.
    pub fn open_project_quietly(&self, path: &str) -> Result<String> {
        if self.st.lock().unwrap().projects.contains_key(path) {
            return Ok(path.to_owned());
        }
        self.open_project(path)
    }

    pub fn trust(&self, path: &str, yes: bool) -> Result<()> {
        let p = Path::new(path);
        if yes {
            let files = library::project_files(p);
            // What the user saw must be what gets approved.
            let shown = self.st.lock().unwrap().projects.get(path).map(|k| (k.trust, k.changed.clone(), k.runs.clone()));
            let now = trust::state(p, &self.st.lock().unwrap().set.clone());
            if let Some((t, changed, runs)) = shown
                && ((t, changed) != now || runs != library::runnables(p))
            {
                self.refresh();
                bail!("The files changed while this window was open. Look at the list again.");
            }
            trust::write(p, &files)?;
            self.with(|st| st.set.declined.remove(p));
        } else {
            // A folder trusted before keeps its record, so its checks go on blocking.
            if trust::read(p).is_none() {
                self.with(|st| st.set.declined.insert(p.to_owned()));
            }
        }
        self.save_settings()?;
        self.refresh();
        Ok(())
    }

    pub fn toggle(&self, key: &str, on: bool) -> Result<()> {
        let is_ext = Path::new(key).join("extension.toml").exists();
        let is_auto = key.ends_with(".toml");
        if is_auto {
            let text = fs::read_to_string(key).context("cannot read the file")?;
            let text = automation::edit(&text, automation::Section::Top, &[("enabled", on.into())], &[])?;
            return self.save_file(key, &text);
        }
        self.with(|st| match (is_ext, on) {
            (true, true) => drop(st.set.extensions.insert(key.into())),
            (true, false) => drop(st.set.extensions.remove(key)),
            (false, true) => drop(st.set.off.remove(key)),
            (false, false) => drop(st.set.off.insert(key.into())),
        });
        if !on && let Some(name) = key.strip_prefix("server:") {
            self.with(|st| st.servers.retain(|(_, n), _| n != name));
        }
        self.save_settings()?;
        self.refresh();
        Ok(())
    }

    /// Approve the present files of an extension and switch it on.
    pub fn approve_extension(&self, path: &str) -> Result<()> {
        let dir = Path::new(path);
        trust::write(dir, &library::runnable_files(dir))?;
        self.with(|st| st.set.extensions.insert(path.into()));
        self.save_settings()?;
        self.refresh();
        Ok(())
    }

    /// Save a file from the window. Only files the library knows, or a new one in its folders.
    /// An edit made here counts as approved, so it does not ask the user about their own change.
    pub fn save_file(&self, path: &str, text: &str) -> Result<()> {
        let p = Path::new(path);
        if path.contains("/../") || !p.is_absolute() {
            bail!("not a path Lumen edits");
        }
        let (known, projects, exts) = {
            let st = self.st.lock().unwrap();
            let known = st.projects.values().any(|k| k.lib.items.iter().any(|i| i.path == path) || k.lib.autos.iter().any(|a| a.path == path));
            let exts: Vec<PathBuf> = st.projects.values().flat_map(|k| k.lib.extensions.iter().map(|e| PathBuf::from(&e.path))).collect();
            (known, st.projects.keys().map(PathBuf::from).collect::<Vec<_>>(), exts)
        };
        let ours = p.starts_with(paths::config())
            || projects.iter().any(|d| p.starts_with(d.join(".lumen")) || p == d.join("AGENTS.md"));
        if !known && !ours {
            bail!("{} is not one of Lumen's files", paths::tilde(p));
        }
        // Remember who was up to date before the write: only they get the new text approved.
        let before: Vec<(PathBuf, BTreeMap<String, String>, bool)> = projects
            .iter()
            .filter(|d| p.starts_with(d))
            .map(|d| (d.clone(), library::project_files(d), false))
            .chain(exts.iter().filter(|d| p.starts_with(d)).map(|d| (d.clone(), library::runnable_files(d), true)))
            .filter(|(d, now, _)| trust::read(d).as_ref() == Some(now) || (now.is_empty() && trust::read(d).is_none()))
            .collect();
        write_atomic(p, text.as_bytes())?;
        if text.starts_with("#!") {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(p, fs::Permissions::from_mode(0o755))?;
        }
        for (d, _, ext) in before {
            trust::write(&d, &if ext { library::runnable_files(&d) } else { library::project_files(&d) })?;
        }
        self.refresh();
        Ok(())
    }

    pub fn new_extension(&self, name: &str) -> Result<String> {
        let clean: String = name.trim().to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
        if clean.trim_matches('-').is_empty() {
            bail!("Give the extension a name");
        }
        let dir = paths::config().join("extensions").join(&clean);
        if dir.exists() {
            bail!("{} already exists", paths::tilde(&dir));
        }
        let put = |f: &str, t: &str| write_atomic(&dir.join(f), t.as_bytes());
        put("extension.toml", &format!("name = \"{clean}\"\nversion = \"0.1.0\"\ndescription = \"What this extension is for\"\n"))?;
        put(
            "skills/example/SKILL.md",
            "---\nname: example\ndescription: Say when the agent should open this skill.\n---\n\n1. Write the steps here.\n",
        )?;
        put(
            "automations/example.toml",
            "# Runs when a turn ends. Turn it on when it does what you want.\nname = \"Example\"\nenabled = false\n\n[when]\nevent = \"turn.end\"\n\n[[do]]\ntype = \"notify\"\nmessage = \"Done\"\n",
        )?;
        self.approve_extension(&dir.display().to_string())?;
        Ok(dir.display().to_string())
    }

    pub fn answer(&self, chat: &str, ask: u64, a: Answer) -> Result<()> {
        let sent = self.chat(chat, |c| c.live.asks.remove(&ask).is_some_and(|t| t.send(a).is_ok())).unwrap_or(false);
        if !sent {
            bail!("This question is no longer open");
        }
        Ok(())
    }

    // ── undo ─────────────────────────────────────────────────────────────────

    pub fn undo(&self, chat: &str, only: Option<&str>) -> Result<()> {
        let (edits, turn, project) = self.chat(chat, |c| (c.edits.clone(), c.turn, c.project.clone())).context("no such chat")?;
        let mut skipped = vec![];
        let mut done: Vec<(PathBuf, u32)> = vec![];
        let mut files: Vec<&PathBuf> = edits.iter().map(|e| &e.path).collect();
        files.sort();
        files.dedup();
        for f in files {
            let rel = rel(&project, f);
            let from = match only {
                Some(o) if o != rel => continue,
                Some(_) => 0,
                None => turn,
            };
            let mine: Vec<&Edit> = edits.iter().filter(|e| e.path == *f && e.turn >= from).collect();
            let (Some(first), Some(last)) = (mine.first(), mine.last()) else { continue };
            let root = fs::canonicalize(&project).ok().filter(|r| f.starts_with(r));
            let place = crate::files::Place::new(root.as_deref(), f)?;
            if place.text().ok().as_deref() != Some(&last.after) {
                skipped.push(rel);
                continue;
            }
            match &first.before {
                Some(t) => place.write(t.as_bytes())?,
                None => place.remove()?,
            }
            done.push((f.clone(), from));
        }
        self.chat(chat, |c| c.edits.retain(|e| !done.iter().any(|(p, t)| e.path == *p && e.turn >= *t)));
        self.refresh();
        if !skipped.is_empty() {
            bail!("Changed since, so not undone: {}", skipped.join(", "));
        }
        Ok(())
    }

    // ── what the window sees ─────────────────────────────────────────────────

    pub fn snapshot(&self, project: &str, open: &str) -> Snapshot {
        let st = self.st.lock().unwrap();
        let known = st.projects.get(project);
        let lib = known.map(|k| &k.lib);
        let mut sessions: Vec<&Chat> = st.chats.values().collect();
        sessions.sort_by_key(|c| std::cmp::Reverse(c.id.clone()));
        let mut list: Vec<String> = st.set.recent.iter().map(|p| p.display().to_string()).collect();
        list.extend(st.projects.keys().filter(|k| !list.contains(k)).cloned().collect::<Vec<_>>());
        let session = match st.chats.get(open) {
            Some(c) => Some(crate::context::view(&st, c)),
            None if known.is_some() => Some(crate::context::fresh(&st, project)),
            None => None,
        };
        Snapshot {
            protocol: PROTOCOL,
            first_run: !st.set.ready,
            connection: st.conn.clone(),
            sandbox: st.sandbox.clone(),
            settings_path: if st.broken_settings.is_empty() { paths::tilde(settings::path()) } else { st.broken_settings.clone() },
            default_mode: st.set.default_mode,
            rules: st.set.rules_for(project),
            projects: list
                .iter()
                .filter_map(|p| {
                    let k = st.projects.get(p)?;
                    let own: Vec<&LibItem> = k.lib.items.iter().filter(|i| i.place == Place::Project).collect();
                    Some(Project {
                        path: p.clone(),
                        name: name_of(p),
                        trust: k.trust,
                        runs: k.runs.clone(),
                        changed: k.changed.clone(),
                        instructions: own.iter().filter(|i| !i.skill).count(),
                        instruction_name: own.iter().find(|i| !i.skill).map(|i| i.name.clone()).unwrap_or_default(),
                        skills: own.iter().filter(|i| i.skill).count(),
                        servers: k.lib.servers.iter().filter(|s| s.from.starts_with(p)).map(|s| s.name.clone()).collect(),
                    })
                })
                .collect(),
            project: project.to_owned(),
            sessions: sessions
                .iter()
                .map(|c| SessionMeta { id: c.id.clone(), title: c.title.clone(), project: c.project.clone(), status: c.status })
                .collect(),
            session,
            library: lib.map(|l| l.items.clone()).unwrap_or_default(),
            automations: lib
                .into_iter()
                .flat_map(|l| &l.autos)
                .map(|a| AutoView { runs: st.runs.iter().rev().filter(|r| r.path == a.path).take(12).cloned().collect(), ..a.clone() })
                .collect(),
            extensions: lib.map(|l| l.extensions.clone()).unwrap_or_default(),
            servers: lib
                .into_iter()
                .flat_map(|l| &l.servers)
                .map(|s| {
                    let slot = st.servers.get(&(project.to_owned(), s.name.clone()));
                    let on = !st.set.off.contains(&format!("server:{}", s.name));
                    let state = match slot {
                        _ if !on => "Off",
                        _ if !s.trusted => "Needs trust",
                        Some(x) => &x.state,
                        None => "Not started",
                    };
                    ServerView {
                        name: s.name.clone(),
                        command: format!("{} {}", s.command, s.args.join(" ")),
                        from: paths::tilde(&s.from),
                        on,
                        network: s.network,
                        state: state.to_owned(),
                        error: slot.map(|x| x.error.clone()).unwrap_or_default(),
                        tools: slot
                            .and_then(|x| x.server.as_ref())
                            .map(|x| x.tools.iter().map(|t| (t.name.clone(), first_sentence(&t.about))).collect())
                            .unwrap_or_default(),
                    }
                })
                .collect(),
            files: known.map(|k| k.files.clone()).unwrap_or_default(),
        }
    }

    // ── MCP servers ──────────────────────────────────────────────────────────

    /// Start the trusted, switched-on servers of a project that are not running yet.
    pub fn start_servers(&self, project: &str) {
        let todo: Vec<library::ServerDef> = {
            let mut st = self.st.lock().unwrap();
            let defs = st.lib(project).servers;
            // A server whose definition changed or lost trust must not go on with old rights.
            st.servers.retain(|(p, n), s| {
                p != project || s.server.as_ref().is_none_or(|x| defs.iter().any(|d| d.name == *n && *d == x.def && d.trusted))
            });
            defs.into_iter()
                .filter(|d| d.trusted && !d.command.is_empty() && !st.set.off.contains(&format!("server:{}", d.name)))
                .filter(|d| !st.servers.contains_key(&(project.to_owned(), d.name.clone())))
                .collect()
        };
        std::thread::scope(|s| {
            for d in todo {
                s.spawn(move || {
                    let k = (project.to_owned(), d.name.clone());
                    self.with(|st| st.servers.insert(k.clone(), Slot { state: "Starting".into(), ..Default::default() }));
                    let slot = match Server::start(&d, Path::new(project)) {
                        Ok(x) => Slot { state: "Running".into(), error: String::new(), server: Some(Arc::new(x)) },
                        Err(e) => Slot { state: "Stopped".into(), error: format!("{e:#}"), server: None },
                    };
                    self.with(|st| st.servers.insert(k, slot));
                });
            }
        });
    }

    pub fn watch_servers(&self) {
        let live: Vec<_> = {
            let st = self.st.lock().unwrap();
            st.servers.iter().filter_map(|(k, s)| Some((k.clone(), s.server.clone()?))).collect()
        };
        for (k, s) in live {
            if let Some(why) = s.ended() {
                self.with(|st| st.servers.insert(k, Slot { state: "Stopped".into(), error: why, server: None }));
            }
        }
    }
}

fn pick_model(models: &[Model]) -> String {
    ["opus-5-6", "sonnet-5-6", "opus", "sonnet", "gpt-5"]
        .iter()
        .find_map(|w| models.iter().find(|m| !m.hidden && m.id.contains(w)))
        .or(models.first())
        .map(|m| m.id.clone())
        .unwrap_or_default()
}

fn first_sentence(s: &str) -> String {
    s.lines().next().unwrap_or("").chars().take(120).collect()
}

pub fn name_of(p: &str) -> String {
    p.rsplit('/').next().unwrap_or(p).to_owned()
}

pub fn rel(project: &str, p: &Path) -> String {
    p.strip_prefix(project).map(|r| r.display().to_string()).unwrap_or_else(|_| paths::tilde(p))
}

/// Files for the `@` menu.
fn list_files(dir: &Path, base: &Path, depth: usize, out: &mut Vec<String>) {
    let mut v: Vec<PathBuf> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    v.sort();
    for p in v {
        if out.len() >= 2000 {
            return;
        }
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if p.is_dir() {
            if depth > 0 && !p.is_symlink() && !name.starts_with('.') && !matches!(&*name, "node_modules" | "target" | "__pycache__" | "dist") {
                list_files(&p, base, depth - 1, out);
            }
        } else if !crate::policy::is_secret(&name) {
            out.push(p.strip_prefix(base).unwrap_or(&p).display().to_string());
        }
    }
}

/// How long a tool may keep jcode waiting. jcode gives up at 120 s.
pub fn patience() -> Duration {
    let ms = std::env::var("LUMEN_PATIENCE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(95_000);
    Duration::from_millis(ms)
}

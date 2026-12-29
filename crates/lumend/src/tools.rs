//! The tools the model can call, and the road every call takes:
//! Block rule → gate automations → Ask rule → Allow rule → mode → maybe a card → the action.
//!
//! jcode waits 120 seconds for a result. [`Reply`] therefore answers by itself a little
//! earlier ("still running", "waiting for the user"); the real result follows as a message.

use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use lumen_proto::*;
use serde_json::{Value, json};

use crate::{
    automations,
    context,
    files::Place,
    core::{Core, Edit, Job, Used, name_of, patience, rel},
    engine::Conn,
    library::tokens,
    policy::{self, Action, Verdict},
    sandbox,
    trust,
};

/// Who is calling: the chat itself, or a subagent shown inside one row of it.
#[derive(Clone)]
pub struct Caller {
    pub chat: String,
    pub project: String,
    pub conn: Conn,
    /// The row of the subagent.
    pub sub: Option<u64>,
    /// Results a subagent still waits for after its turn ended.
    pub owed: Arc<AtomicUsize>,
    /// The subagent's turn is over and it can take a message.
    pub idle: Arc<AtomicBool>,
    /// The chat's count of stops when this call came in.
    pub stops: u64,
    /// What a kind of agent may call. `None`: everything its caller may.
    pub limits: Option<Arc<crate::agents::Limits>>,
}

pub fn definitions(main: bool) -> Vec<Value> {
    let t = |name: &str, about: &str, props: Value, need: &[&str]| {
        json!({"name": name, "description": about, "parameters": {"type": "object", "properties": props, "required": need}})
    };
    let s = |d: &str| json!({"type": "string", "description": d});
    let n = |d: &str| json!({"type": "integer", "description": d});
    let b = |d: &str| json!({"type": "boolean", "description": d});
    let mut v = vec![
        t("read", "Read a text file. Long files come in parts.", json!({"path": s("File path"), "offset": n("First line, from 1"), "limit": n("How many lines")}), &["path"]),
        t("search", "Search file contents with a regular expression, or list files when query is empty.", json!({"query": s("Regular expression"), "path": s("Folder or file to look in"), "glob": s("Only files like this, e.g. **/*.rs")}), &["query"]),
        t("write", "Create a file or replace all of its text.", json!({"path": s("File path"), "content": s("The whole new text")}), &["path", "content"]),
        t("edit", "Replace one exact fragment of a file. Fails if the fragment is missing or occurs more than once.", json!({"path": s("File path"), "old": s("Exact text to replace"), "new": s("New text")}), &["path", "old", "new"]),
        t("bash", "Run a shell command in the project folder, inside a sandbox without network.", json!({"command": s("The command"), "network": b("The command needs the network"), "outside_sandbox": b("Run with the user's full access. Always asks"), "reason": s("Why it needs the network or full access")}), &["command"]),
        t("job", "See the output of a command that is still running, or stop it.", json!({"id": n("Job number"), "stop": b("Stop it")}), &["id"]),
        t("web_fetch", "Fetch a web page or file over HTTP and return its text.", json!({"url": s("Address")}), &["url"]),
        t("skill", "Open a skill: returns its full text.", json!({"name": s("Skill name")}), &["name"]),
    ];
    if main {
        let choice = json!({"type": "object", "properties": {"label": {"type": "string"}, "description": {"type": "string"}}, "required": ["label"]});
        let options = json!({"type": "array", "items": choice, "maxItems": 5, "description": "Choices to offer"});
        v.push(t("ask_user", "Ask the user a question. Then end your turn; the answer is their next message.", json!({"question": s("The question"), "options": options, "multiple": b("Several may be chosen")}), &["question"]));
        v.push(t("agent", "Give a self-contained piece of work to a second agent with the same tools. Returns only its final answer.", json!({"task": s("What to do and what to report back")}), &["task"]));
    }
    v
}

/// Offered only while a chat is in plan mode.
pub fn plan_tool() -> Value {
    json!({"name": "plan", "description": "Give the user your plan for approval. Then end your turn.", "parameters": {"type": "object", "properties": {"text": {"type": "string", "description": "The plan, in Markdown"}}, "required": ["text"]}})
}

/// All tools of a chat: Lumen's own plus those of running MCP servers.
pub fn all(core: &Core, project: &str, main: bool) -> Vec<Value> {
    let mut v = definitions(main);
    let st = core.st.lock().unwrap();
    if main && let Some(k) = st.projects.get(project) {
        crate::agents::describe(&mut v, &k.lib);
    }
    for ((_, server), slot) in st.servers.iter().filter(|((p, _), _)| p == project) {
        for t in slot.server.iter().flat_map(|s| &s.tools) {
            v.push(json!({"name": mcp_name(server, &t.name), "description": t.about, "parameters": t.schema}));
        }
    }
    v
}

fn mcp_name(server: &str, tool: &str) -> String {
    let clean = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect::<String>();
    format!("{}__{}", clean(server), clean(tool))
}

// ── the answer to jcode ──────────────────────────────────────────────────────

struct Reply {
    core: Arc<Core>,
    who: Caller,
    call: String,
    /// What to say if time runs out; `None` once jcode has its answer.
    early: Mutex<Option<String>>,
}

impl Reply {
    fn new(core: &Arc<Core>, who: &Caller, call: &str) -> Arc<Reply> {
        let r = Arc::new(Reply {
            core: core.clone(),
            who: who.clone(),
            call: call.into(),
            early: Mutex::new(Some("Still running. End your turn; the result will arrive as a new message.".into())),
        });
        let w = Arc::downgrade(&r);
        std::thread::spawn(move || {
            std::thread::sleep(patience());
            if let Some(r) = w.upgrade() {
                let mut e = r.early.lock().unwrap();
                if let Some(text) = e.take() {
                    r.who.owed.fetch_add(1, Ordering::SeqCst);
                    let _ = r.who.conn.tool_result(&r.call, &text, false);
                }
            }
        });
        r
    }

    fn say_if_late(&self, text: String) {
        if let Some(e) = self.early.lock().unwrap().as_mut() {
            *e = text;
        }
    }

    fn finish(&self, what: &str, out: Result<String, String>) {
        let (text, failed) = match out {
            Ok(t) => (if t.is_empty() { "Done, no output.".into() } else { t }, false),
            Err(t) => (t, true),
        };
        let in_time = self.early.lock().unwrap().take().is_some();
        if in_time {
            let _ = self.who.conn.tool_result(&self.call, &text, failed);
            return;
        }
        let msg = format!("Result of the earlier call ({what}):\n{text}");
        if self.who.sub.is_some() {
            // One result per turn, and only between turns: each needs an answer of its own.
            while !self.who.idle.swap(false, Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(50));
                if self.core.st.lock().unwrap().chats.get(&self.who.chat).is_none_or(|c| c.live.subs.is_empty()) {
                    return;
                }
            }
            self.who.owed.fetch_sub(1, Ordering::SeqCst);
            let _ = self.who.conn.send(&msg, None);
        } else {
            self.who.owed.fetch_sub(1, Ordering::SeqCst);
            if crate::turn::stops(&self.core, &self.who.chat) != self.who.stops {
                return;
            }
            crate::turn::deliver(&self.core, &self.who.chat, msg);
        }
    }
}

// ── one call ─────────────────────────────────────────────────────────────────

struct Call<'a> {
    core: &'a Arc<Core>,
    who: &'a Caller,
    reply: Arc<Reply>,
}

const STOPPED: &str = "The user stopped this turn.";

/// A path as the model wrote it, resolved to the real file. `place` is how it is opened: by
/// handle, so that swapping a folder for a link after the check leads nowhere.
struct Target {
    place: Place,
    real: PathBuf,
    rel: String,
    inside: bool,
    secret: bool,
    own: bool,
}

fn resolve(project: &str, path: &str) -> Result<Target, String> {
    if path.trim().is_empty() {
        return Err("The path is empty.".into());
    }
    let given = paths::untilde(path.trim());
    let joined = Path::new(project).join(given);
    // The deepest part that exists decides where a new file would really land.
    let (mut head, mut tail) = (joined.clone(), vec![]);
    let real = loop {
        match fs::canonicalize(&head) {
            Ok(r) => break tail.iter().rev().fold(r, |p, t: &std::ffi::OsString| p.join(t)),
            Err(_) => {
                // A dangling link would let a write create its far end somewhere else.
                if head.is_symlink() {
                    return Err(format!("{path} is a broken link."));
                }
                match (head.file_name().map(|n| n.to_owned()), head.parent().map(Path::to_owned)) {
                    (Some(n), Some(p)) => {
                        tail.push(n);
                        head = p;
                    }
                    _ => return Err(format!("{path} is not a usable path.")),
                }
            }
        }
    };
    let root = fs::canonicalize(project).map_err(|e| e.to_string())?;
    let inside = real.starts_with(&root);
    let r = real.strip_prefix(&root).map(|p| p.display().to_string()).unwrap_or_else(|_| paths::tilde(&real));
    let named = |p: &Path| p.file_name().is_some_and(|n| policy::is_secret(&n.to_string_lossy()));
    Ok(Target {
        place: Place::new(inside.then_some(&*root), &real).map_err(|e| e.to_string())?,
        secret: named(&real) || named(&joined),
        own: inside && policy::is_own(&r) || sandbox::own_places().iter().any(|p| real.starts_with(p)),
        inside,
        rel: r,
        real,
    })
}

struct Card {
    title: String,
    body: String,
    diff: Vec<DiffLine>,
    warning: String,
    reason: String,
}

impl Call<'_> {
    /// Add a row to the chat, or a step to the subagent's row. Returns the row's number.
    fn row(&self, verb: &str, target: &str, tag: &str, detail: Detail) -> u64 {
        let id = self.core.with(|st| st.id());
        self.core.chat(&self.who.chat, |c| match self.who.sub {
            Some(row) => {
                if let Some(Item::Tool { detail: Detail::Steps { steps }, .. }) = find(&mut c.items, row) {
                    steps.push(format!("{verb} {target}"));
                }
            }
            None => c.items.push(Item::Tool {
                id,
                verb: verb.into(),
                target: target.into(),
                count: String::new(),
                tag: tag.into(),
                state: RunState::Running,
                started_ms: now_ms(),
                took_ms: 0,
                detail,
                job: None,
            }),
        });
        id
    }

    fn done(&self, row: u64, ok: bool, f: impl FnOnce(&mut Item)) {
        self.core.chat(&self.who.chat, |c| {
            if let Some(i) = find(&mut c.items, row) {
                if let Item::Tool { state, started_ms, took_ms, job, .. } = i {
                    if *state == RunState::Running {
                        *state = if ok { RunState::Done } else { RunState::Failed };
                    }
                    (*took_ms, *job) = (now_ms().saturating_sub(*started_ms), None);
                }
                f(i);
            }
        });
    }

    /// The whole decision. `Ok(())` means: do it now.
    fn permit(&self, tool: &str, action: &Action, subject: &str, card: Card) -> Result<(), String> {
        self.decide(tool, action, subject, card)?;
        // Stop may have been pressed while a check ran or a card was open.
        if crate::turn::stops(self.core, &self.who.chat) == self.who.stops { Ok(()) } else { Err(STOPPED.into()) }
    }

    /// For tools that need no permission of their own: only the user's checks look at them.
    fn gate(&self, tool: &str, subject: &str) -> Result<(), String> {
        automations::gate(self.core, &self.who.project, &self.who.chat, "tool.before", tool, subject, None).map(drop).map_err(|b| {
            let text = format!("Blocked. {} Stopped by the user's check \"{}\". Do not try to get around this.", b.reason, b.name);
            let target = format!("{tool} {subject}");
            self.core.chat(&self.who.chat, |c| c.items.push(Item::Blocked { target, reason: b.reason, by_name: b.name, by_path: b.path }));
            text
        })
    }

    fn decide(&self, tool: &str, action: &Action, subject: &str, card: Card) -> Result<(), String> {
        let (mode, rules, sandbox, on_permission) = {
            let st = self.core.st.lock().unwrap();
            let c = st.chats.get(&self.who.chat).ok_or("The chat is gone.")?;
            (c.mode, st.set.rules_for(&self.who.project), st.sandbox.ok, c.on_permission.clone())
        };
        let shown = match action {
            Action::Read { path, .. } | Action::Edit { path, .. } => path.clone(),
            Action::Command { command, .. } => command.clone(),
            Action::Fetch { host } => host.clone(),
            Action::Tool { name } => name.clone(),
        };
        let stop = |reason: &str, by: (String, String)| {
            self.core.chat(&self.who.chat, |c| {
                c.items.push(Item::Blocked { target: shown.clone(), reason: reason.into(), by_name: by.0.clone(), by_path: by.1 })
            });
            let by = if by.0.is_empty() { String::new() } else { format!(" Stopped by the user's check \"{}\".", by.0) };
            Err(format!("Blocked. {reason}{by} Do not try to get around this."))
        };
        if let Some(reason) = policy::blocked(&rules, action) {
            return stop(&reason, Default::default());
        }
        let path = match action {
            Action::Read { path, .. } | Action::Edit { path, .. } => Some(path.as_str()),
            _ => None,
        };
        if let Err(b) = automations::gate(self.core, &self.who.project, &self.who.chat, "tool.before", tool, subject, path) {
            return stop(&b.reason, (b.name, b.path));
        }
        let (why, always, once) = match policy::decide(mode, &rules, sandbox, action) {
            Verdict::Allow => return Ok(()),
            Verdict::Block { reason } => return stop(&reason, Default::default()),
            Verdict::Ask { why, always, once } => (why, always, once),
        };
        let denied = |c: &str| Err(format!("The user did not allow this: {c}. Do not try another way to do the same; ask or go on without it."));
        match on_permission.as_str() {
            "skip" => return denied(&shown),
            "stop" => {
                self.core.chat(&self.who.chat, |c| c.items.push(Item::Note { text: format!("Stopped: it needed permission for {shown}") }));
                crate::turn::stop(self.core, &self.who.chat);
                return denied(&shown);
            }
            _ => {}
        }
        let label = match &always {
            Some((RuleAction::Command, m)) => format!("Always allow {m}"),
            Some((RuleAction::Network, m)) => format!("Always allow {}{m}", if matches!(action, Action::Fetch { .. }) { "" } else { "network for " }),
            Some((RuleAction::Edit, _)) => "Always allow edits in this folder".into(),
            Some((RuleAction::Tool, m)) => format!("Always allow {}", m.rsplit("__").next().unwrap_or(m)),
            None => String::new(),
        };
        let why = [why, card.reason].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
        self.reply.say_if_late("Waiting for the user. End your turn. The result will arrive as a new message.".into());
        automations::fire(self.core, &self.who.project, &self.who.chat, "permission.asked", tool, subject, path);
        let ans = ask(self.core, &self.who.chat, Some(self.who.stops), |id| Item::Ask {
            id,
            title: card.title,
            body: card.body,
            diff: card.diff,
            why,
            warning: card.warning,
            always: label,
            once,
            state: AskState::Pending,
        });
        self.reply.say_if_late("Still running. End your turn; the result will arrive as a new message.".into());
        match ans {
            Answer::Deny => denied(&shown),
            Answer::Allow => Ok(()),
            Answer::Always => {
                if let Some((kind, matches)) = always {
                    self.core.with(|st| {
                        let r = Rule { folder: self.who.project.clone(), action: kind, matches, decision: RuleDecision::Allow };
                        if !st.set.rules.contains(&r) {
                            st.set.rules.push(r);
                        }
                    });
                    if let Err(e) = self.core.save_settings() {
                        self.core.chat(&self.who.chat, |c| c.items.push(Item::Note { text: format!("The rule was not saved: {e:#}") }));
                    }
                }
                Ok(())
            }
        }
    }

    /// Rules with `paths` that this file brings in: they travel with the result.
    fn rules(&self, file: &str) -> String {
        self.core.with(|st| {
            let lib = st.lib(&self.who.project);
            let Some(c) = st.chats.get_mut(&self.who.chat) else { return String::new() };
            let mut out = String::new();
            for (i, text) in context::rules_for(&lib, c, file) {
                out += &format!("\n<instructions from=\"{}\">\n{}\n</instructions>", rel(&self.who.project, Path::new(&i.path)), text.trim());
                // A subagent has its own context: the rule goes to it again and is not counted here.
                if self.who.sub.is_none() {
                    c.loaded.push(Used { name: i.name.clone(), path: i.path.clone(), tokens: tokens(&text), why: format!("Matched {}", i.globs.join(", ")) });
                }
                st.used.insert(i.path.clone(), now_ms());
            }
            out
        })
    }

    fn read(&self, a: &Value) -> Result<String, String> {
        let p = resolve(&self.who.project, text(a, "path"))?;
        let title = if p.secret { "Read a file with keys?".to_owned() } else { format!("Read a file outside {}?", name_of(&self.who.project)) };
        let action = Action::Read { path: p.rel.clone(), inside: p.inside, secret: p.secret };
        self.permit("read", &action, &p.rel, Card { title, body: p.rel.clone(), diff: vec![], warning: String::new(), reason: String::new() })?;
        let row = self.row("Read", &p.rel, "", Detail::None);
        let out = (|| {
            if p.place.open().and_then(|f| f.metadata()).map_err(|e| format!("{}: {e}", p.rel))?.len() > 20_000_000 {
                return Err("The file is too big to read. Use search or bash.".to_owned());
            }
            let bytes = p.place.read().map_err(|e| format!("{}: {e}", p.rel))?;
            if bytes.iter().take(8000).any(|b| *b == 0) {
                return Err("This is not a text file.".into());
            }
            let all = String::from_utf8_lossy(&bytes).into_owned();
            let total = all.lines().count();
            let from = a["offset"].as_u64().unwrap_or(1).max(1) as usize;
            let limit = a["limit"].as_u64().unwrap_or(1500).clamp(1, 3000) as usize;
            let part: Vec<&str> = all.lines().skip(from - 1).take(limit).collect();
            let to = from - 1 + part.len();
            let body = part.join("\n");
            Ok((body, from, to, total))
        })();
        let (body, from, to, total) = match out {
            Ok(x) => x,
            Err(e) => {
                self.done(row, false, |i| set_detail(i, Detail::Text { text: e.clone() }));
                return Err(e);
            }
        };
        let size = tokens(&body);
        self.core.chat(&self.who.chat, |c| {
            // What a subagent reads stays in its own context.
            if self.who.sub.is_none() {
                add_file(&mut c.files, &p.rel, &p.real, size, "Read by the agent");
            }
        });
        let note = format!("Lines {from} to {to} of {total}. Added to the context as Files, {} tokens.", approx(size));
        self.done(row, true, |i| set_detail(i, Detail::Text { text: note }));
        let more = if to < total { format!("\n[lines {from}-{to} of {total}; read on with offset {}]", to + 1) } else { String::new() };
        Ok(body + &more + &self.rules(&p.rel))
    }

    fn search(&self, a: &Value) -> Result<String, String> {
        let p = resolve(&self.who.project, Some(text(a, "path")).filter(|s| !s.is_empty()).unwrap_or("."))?;
        let q = text(a, "query");
        let re = regex::RegexBuilder::new(q).size_limit(2_000_000).build().map_err(|e| format!("Not a valid pattern: {e}"))?;
        let globs: Vec<String> = Some(text(a, "glob")).filter(|g| !g.is_empty()).map(str::to_owned).into_iter().collect();
        let action = Action::Read { path: p.rel.clone(), inside: p.inside, secret: p.secret };
        self.permit("search", &action, q, Card { title: format!("Search outside {}?", name_of(&self.who.project)), body: p.rel.clone(), diff: vec![], warning: String::new(), reason: String::new() })?;
        let row = self.row("Searched", if q.is_empty() { &p.rel } else { q }, "", Detail::None);
        let mut hits = vec![];
        let mut n = 0;
        walk(&p.place, "", 40, &mut |name, f| {
            if n >= 2000 || !globs.is_empty() && !automation::glob_any(&globs, name) {
                return;
            }
            let shown = match (p.rel.as_str(), name) {
                ("", n) => n.to_owned(),
                (r, "") => r.to_owned(),
                (r, n) => format!("{r}/{n}"),
            };
            if q.is_empty() {
                n += 1;
                hits.push(shown);
                return;
            }
            let Ok(t) = f.text() else { return };
            for (i, l) in t.lines().enumerate().filter(|(_, l)| re.is_match(l)) {
                n += 1;
                if hits.len() < 200 {
                    hits.push(format!("{shown}:{}: {}", i + 1, l.trim().chars().take(200).collect::<String>()));
                }
            }
        });
        let word = if n == 1 { "1 match".into() } else { format!("{n} matches") };
        self.done(row, true, |i| {
            if let Item::Tool { count, .. } = i {
                *count = word.clone();
            }
            set_detail(i, Detail::Text { text: hits.iter().take(40).cloned().collect::<Vec<_>>().join("\n") });
        });
        Ok(if hits.is_empty() { "No matches.".into() } else { format!("{word}\n{}", hits.join("\n")) })
    }

    fn change(&self, tool: &str, a: &Value) -> Result<String, String> {
        let p = resolve(&self.who.project, text(a, "path"))?;
        let make = || -> Result<(Option<String>, String), String> {
            let before = match p.place.text() {
                Ok(t) => Some(t),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(format!("{}: {e}", p.rel)),
            };
            if tool == "write" {
                return Ok((before, text(a, "content").to_owned()));
            }
            let (old, new) = (text(a, "old"), text(a, "new"));
            let t = before.ok_or_else(|| format!("{} does not exist.", p.rel))?;
            if old.is_empty() {
                return Err("The fragment to replace is empty.".into());
            }
            match t.matches(old).count() {
                1 => Ok((Some(t.clone()), t.replacen(old, new, 1))),
                0 => Err(format!("The fragment was not found in {}. Read the file again.", p.rel)),
                n => Err(format!("The fragment occurs {n} times in {}. Give a longer one.", p.rel)),
            }
        };
        let (shown, after) = make()?;
        let diff = trust::diff(shown.as_deref().unwrap_or(""), &after, 2);
        let (add, del) = trust::count(&diff);
        let action = Action::Edit { path: p.rel.clone(), inside: p.inside, secret: p.secret, own: p.own };
        let title = if p.own {
            "Change a file that controls Lumen?".to_owned()
        } else if p.inside {
            format!("Edit a file in {}?", name_of(&self.who.project))
        } else {
            format!("Edit a file outside {}?", name_of(&self.who.project))
        };
        let body = format!("{}  +{add} −{del}", p.rel);
        self.permit(tool, &action, &p.rel, Card { title, body, diff: diff.clone(), warning: String::new(), reason: String::new() })?;
        // The answer may have taken an hour: work from the file as it is now.
        let (before, after) = match make() {
            // `write` replaces everything, so it may only replace what the card showed.
            Ok((b, _)) if tool == "write" && b != shown => Err(format!("{} changed while the question was open. Read it again.", p.rel)),
            r => r,
        }
        .inspect_err(|_| {
            let text = format!("{} changed while the question was open, so the edit was not made.", p.rel);
            self.core.chat(&self.who.chat, |c| c.items.push(Item::Note { text }));
        })?;
        let diff = trust::diff(before.as_deref().unwrap_or(""), &after, 2);
        p.place.write(after.as_bytes()).map_err(|e| format!("{}: {e}", p.rel))?;
        let verb = if before.is_none() { "Created" } else { "Edited" };
        let row = self.row(verb, &p.rel, "", Detail::Diff { lines: diff.clone() });
        self.done(row, true, |i| {
            if let Item::Tool { count, .. } = i {
                *count = format!("+{add} −{del}");
            }
        });
        self.core.chat(&self.who.chat, |c| c.edits.push(Edit { path: p.real.clone(), before, after, turn: c.turn }));
        // Automations first (a formatter may rewrite the file), then remember the final text.
        automations::fire(self.core, &self.who.project, &self.who.chat, "tool.after", tool, &p.rel, Some(&p.rel));
        if let Ok(t) = p.place.text() {
            self.core.chat(&self.who.chat, |c| {
                if let Some(e) = c.edits.iter_mut().rfind(|e| e.path == p.real) {
                    e.after = t;
                }
            });
        }
        Ok(format!("{verb} {} (+{add} −{del}).{}", p.rel, self.rules(&p.rel)))
    }

    fn bash(&self, a: &Value) -> Result<String, String> {
        let line = text(a, "command").trim().to_owned();
        if line.is_empty() {
            return Err("The command is empty.".into());
        }
        let flag = |k: &str| a[k].as_bool().unwrap_or(false);
        let (network, outside) = (flag("network"), flag("outside_sandbox"));
        let reason = text(a, "reason").trim().to_owned();
        if (network || outside) && reason.is_empty() {
            return Err("Give a reason: why does this need the network or full access?".into());
        }
        let action = Action::Command { command: line.clone(), network, outside };
        let sandboxed = !outside && self.core.st.lock().unwrap().sandbox.ok;
        let here = name_of(&self.who.project);
        let parsed = policy::parse_command(&line);
        let title = if !sandboxed {
            "Run this outside the sandbox?".to_owned()
        } else if network {
            let who = parsed.parts.first().map(|w| name_of(&w[0])).unwrap_or("this command".into());
            format!("Let {who} use the network?")
        } else if parsed.parts.len() > 1 {
            format!("Run several commands in {here}?")
        } else {
            format!("Run a command in {here}?")
        };
        let warning = if sandboxed { String::new() } else { "It will have your full access to this computer.".into() };
        let reason = if reason.is_empty() { reason } else { format!("The agent says: {reason}") };
        self.permit("bash", &action, &line, Card { title, body: line.clone(), diff: vec![], warning, reason })?;

        let tag = if !sandboxed { "outside sandbox" } else if network { "network" } else { "" };
        let cmd = if sandboxed {
            let planning = self.core.st.lock().unwrap().chats.get(&self.who.chat).is_some_and(|c| c.mode == Mode::Plan);
            // Never falls through to a plain shell: no sandbox, no command.
            sandbox::command_with(&sandbox::Job { project: Path::new(&self.who.project), line: &line, network, show: vec![], clean_home: false, env: vec![] }, planning)
                .map_err(|e| format!("The sandbox did not start, so nothing ran: {e:#}"))?
        } else {
            sandbox::outside(Path::new(&self.who.project), &line)
        };
        let row = self.row("Running", &line, tag, Detail::None);
        let (code, out) = self.run(row, cmd, &line)?;
        let failed = code != Some(0);
        let shown = cut(&out, 6000);
        self.done(row, !failed, |i| {
            if let Item::Tool { verb, .. } = i {
                *verb = "Ran".into();
            }
            set_detail(i, Detail::Text { text: shown });
        });
        automations::fire(self.core, &self.who.project, &self.who.chat, "tool.after", "bash", &line, None);
        if failed && code.is_some() {
            automations::fire(self.core, &self.who.project, &self.who.chat, "tool.failed", "bash", &line, None);
        }
        let mut res = cut(&out, 30_000);
        match code {
            Some(0) => {}
            Some(c) => res += &format!("\n[exit code {c}]"),
            None => res += "\n[stopped]",
        }
        if failed && sandboxed && !network && NET_HINTS.iter().any(|h| out.contains(h)) {
            res += "\n[The sandbox has no network. If this needs it, call bash again with network: true and a reason.]";
        }
        Ok(res)
    }

    fn run(&self, row: u64, cmd: Command, line: &str) -> Result<(Option<i32>, String), String> {
        run_job(self.core, &self.who.chat, self.who.stops, &self.who.project, row, cmd, line, |number| {
            self.reply.say_if_late(format!("Still running, job {number}. Check it with the job tool, or end your turn: the result will arrive as a new message."))
        })
    }

    fn job(&self, a: &Value) -> Result<String, String> {
        let id = a["id"].as_u64().ok_or("Which job? Give its number.")? as u32;
        let job = {
            let st = self.core.st.lock().unwrap();
            st.chats.get(&self.who.chat).and_then(|c| c.live.jobs.get(&id).cloned()).ok_or(format!("There is no job {id}."))?
        };
        if a["stop"].as_bool().unwrap_or(false) {
            kill(&job);
            return Ok(format!("Job {id} is being stopped."));
        }
        let state = match *job.ended.lock().unwrap() {
            Some(c) => format!("Job {id} ended with code {c}: {}", job.line),
            None => format!("Job {id} is still running: {}", job.line),
        };
        Ok(format!("{state}\n{}", tail(&job.out, 12_000)))
    }

    fn fetch(&self, a: &Value) -> Result<String, String> {
        let url = text(a, "url").trim();
        let rest = url.strip_prefix("https://").or(url.strip_prefix("http://")).ok_or("Only http and https addresses.")?;
        let host = rest.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("").to_owned();
        if host.is_empty() {
            return Err("There is no host in this address.".into());
        }
        let action = Action::Fetch { host: host.clone() };
        self.permit("web_fetch", &action, url, Card { title: format!("Open a page from {host}?"), body: url.into(), diff: vec![], warning: String::new(), reason: String::new() })?;
        let row = self.row("Fetched", url, "network", Detail::None);
        // No redirects: the user allowed this host, not the one it points to.
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent("lumen/0.1")
            .build()
            .into();
        let res = agent.get(url).call().map_err(|e| e.to_string()).and_then(|mut r| {
            let code = r.status().as_u16();
            if (300..400).contains(&code) {
                let to = r.headers().get("location").and_then(|l| l.to_str().ok()).unwrap_or("nowhere").to_owned();
                return Ok(format!("It redirects to {to}. Fetch that address if you need it."));
            }
            let t = r.body_mut().with_config().limit(3_000_000).read_to_string().map_err(|e| e.to_string())?;
            let t = if t.trim_start().starts_with('<') { plain(&t) } else { t };
            if code == 200 { Ok(cut(&t, 40_000)) } else { Err(format!("HTTP {code}\n{}", cut(&t, 2000))) }
        });
        let note = match &res {
            Ok(t) => cut(t, 2000),
            Err(e) => e.clone(),
        };
        self.done(row, res.is_ok(), |i| set_detail(i, Detail::Text { text: note }));
        res
    }

    fn skill(&self, a: &Value) -> Result<String, String> {
        let name = text(a, "name").trim();
        let row = self.row("Opened the skill", name, "", Detail::None);
        let r = load_skill(self.core, &self.who.chat, name, "Opened by the agent");
        self.done(row, r.is_some(), |_| {});
        r.ok_or(format!("There is no skill {name}."))
    }

    fn mcp(&self, name: &str, a: &Value) -> Result<String, String> {
        let found = {
            let st = self.core.st.lock().unwrap();
            st.servers.iter().filter(|((p, _), _)| *p == self.who.project).find_map(|((_, s), slot)| {
                let srv = slot.server.as_ref()?;
                let t = srv.tools.iter().find(|t| mcp_name(s, &t.name) == name)?;
                Some((s.clone(), t.name.clone(), srv.clone()))
            })
        };
        let (server, tool, srv) = found.ok_or(format!("There is no tool {name}."))?;
        let body = format!("{tool}\n{}", serde_json::to_string_pretty(a).unwrap_or_default());
        let action = Action::Tool { name: name.into() };
        self.permit(name, &action, &a.to_string(), Card { title: format!("Use a tool from {server}?"), body, diff: vec![], warning: String::new(), reason: String::new() })?;
        let row = self.row("Used", &format!("{server}: {tool}"), "", Detail::None);
        let r = srv.tool(&tool, a).map_err(|e| format!("{e:#}"));
        let note = cut(r.as_ref().unwrap_or_else(|e| e), 4000);
        self.done(row, r.is_ok(), |i| set_detail(i, Detail::Text { text: note }));
        r.map(|t| cut(&t, 40_000))
    }

    fn agent(&self, a: &Value) -> Result<String, String> {
        static BUSY: AtomicUsize = AtomicUsize::new(0);
        let task = text(a, "task").trim().to_owned();
        if self.who.sub.is_some() {
            return Err("A second agent cannot start another one.".into());
        }
        if BUSY.fetch_add(1, Ordering::SeqCst) >= 4 {
            BUSY.fetch_sub(1, Ordering::SeqCst);
            return Err("Four agents are already working. Wait for one of them.".into());
        }
        let kind = match text(a, "kind") {
            "" => Ok(None),
            name => {
                let lib = self.core.st.lock().unwrap().lib(&self.who.project);
                crate::agents::find(&lib, name).map(Some)
            }
        };
        let kind = kind.inspect_err(|_| {
            BUSY.fetch_sub(1, Ordering::SeqCst);
        })?;
        if let Some(k) = &kind {
            self.core.with(|st| {
                let path = st.lib(&self.who.project).agents.into_iter().find(|a| a.active && a.name == k.name).map(|a| a.path);
                path.map(|p| st.used.insert(p, now_ms()))
            });
        }
        let tag = kind.as_ref().map_or("", |k| k.name.as_str());
        let row = self.row("Agent", task.lines().next().unwrap_or(""), tag, Detail::Steps { steps: vec![] });
        automations::fire(self.core, &self.who.project, &self.who.chat, "agent.start", "", &task, None);
        let r = crate::turn::subagent(self.core, self.who, row, &task, kind).map_err(|e| format!("{e:#}"));
        automations::fire(self.core, &self.who.project, &self.who.chat, "agent.end", "", &task, None);
        BUSY.fetch_sub(1, Ordering::SeqCst);
        let last = r.as_ref().unwrap_or_else(|e| e).clone();
        self.done(row, r.is_ok(), |i| {
            if let Item::Tool { detail: Detail::Steps { steps }, .. } = i {
                steps.push(cut(&last, 3000));
            }
        });
        r
    }
}

const NET_HINTS: [&str; 6] =
    ["Could not resolve", "Temporary failure in name resolution", "Network is unreachable", "Name or service not known", "ENOTFOUND", "EAI_AGAIN"];

pub fn call(core: &Arc<Core>, who: &Caller, id: &str, name: &str, input: &Value) {
    let c = Call { core, who, reply: Reply::new(core, who, id) };
    let r = match name {
        _ if crate::turn::stops(core, &who.chat) != who.stops => Err(STOPPED.into()),
        _ if who.limits.as_ref().is_some_and(|l| !l.permits(name)) => Err(format!("This agent may not use {name}.")),
        "read" => c.read(input),
        "search" => c.search(input),
        "write" | "edit" => c.change(name, input),
        "bash" => c.bash(input),
        "job" => c.gate(name, "").and_then(|_| c.job(input)),
        "web_fetch" => c.fetch(input),
        "skill" => c.gate(name, text(input, "name")).and_then(|_| c.skill(input)),
        "agent" => c.gate(name, text(input, "task")).and_then(|_| c.agent(input)),
        "ask_user" => c.gate(name, text(input, "question")).and_then(|_| {
            let q = text(input, "question").to_owned();
            let options = choices(&input["options"]);
            let multiple = input["multiple"].as_bool().unwrap_or(false);
            let item = if options.is_empty() { Item::Text { text: q } } else { Item::Question { text: q, options, multiple } };
            core.chat(&who.chat, |c| {
                c.items.push(item);
                c.live.asked = true;
            });
            Ok("The user sees the question. End your turn and wait for their message.".into())
        }),
        "plan" => c.gate(name, "").and_then(|_| {
            let t = text(input, "text").trim().to_owned();
            match core.chat(&who.chat, |c| (c.mode == Mode::Plan && !t.is_empty()).then(|| {
                c.items.push(Item::Plan { text: t });
                c.live.asked = true;
            })).flatten() {
                Some(()) => Ok("The user sees the plan. End your turn and wait for their answer.".into()),
                None => Err("The chat is not in plan mode, or the plan is empty.".into()),
            }
        }),
        _ => c.mcp(name, input),
    };
    let what = match name {
        "bash" => text(input, "command"),
        "read" | "write" | "edit" => text(input, "path"),
        _ => "",
    };
    // Refused or stopped is not failed.
    if r.as_ref().is_err_and(|e| !["Blocked.", "The user did not allow", "This agent may not", STOPPED].iter().any(|d| e.starts_with(d))) {
        let path = Some(what).filter(|p| name != "bash" && !p.is_empty());
        automations::fire(core, &who.project, &who.chat, "tool.failed", name, what, path);
    }
    c.reply.finish(format!("{name} {what}").trim(), r);
}

/// Run to the end, as a job of the chat. Output goes to a file, so it is whole and can be
/// watched. `stops` is the chat's count when the command was allowed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_job(core: &Core, chat: &str, stops: u64, project: &str, row: u64, mut cmd: Command, line: &str, started: impl FnOnce(u32)) -> Result<(Option<i32>, String), String> {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = paths::data().join("out").join(format!("{row}.txt"));
    let file = fs::File::create(&path).map_err(|e| e.to_string())?;
    cmd.stdout(file.try_clone().map_err(|e| e.to_string())?).stderr(file);
    let mut child = cmd.spawn().map_err(|e| format!("The command did not start: {e}"))?;
    let job = Arc::new(Job { pid: child.id() as i32, out: path.clone(), line: line.into(), ended: Mutex::new(None), killed: AtomicBool::new(false) });
    let on = core.chat(chat, |c| {
        c.live.jobs.insert(number, job.clone());
        if let Some(Item::Tool { job, .. }) = find(&mut c.items, row) {
            *job = Some(number);
        }
        c.live.stops == stops
    });
    // The chat was deleted meanwhile: nothing of it stays behind.
    if on.is_none() {
        let _ = fs::remove_file(&path);
    }
    // Stop came between the permission and here, and did not know of this process.
    if on != Some(true) {
        kill(&job);
    }
    let project = PathBuf::from(project);
    let mut planted = vec![];
    started(number);
    let mut shown = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(e.to_string()),
        }
        planted.extend(sandbox::git_guard(&project));
        if shown.elapsed() > Duration::from_millis(700) {
            shown = Instant::now();
            let tail = tail(&path, 6000);
            core.chat(chat, |c| {
                if let Some(i) = find(&mut c.items, row) {
                    set_detail(i, Detail::Text { text: tail });
                }
            });
        }
    };
    *job.ended.lock().unwrap() = Some(status.code().unwrap_or(-1));
    planted.extend(sandbox::git_guard(&project));
    if !planted.is_empty() {
        planted.dedup();
        let text = format!("The command created {}. Git would run what it names, so Lumen moved it aside.", planted.join(", "));
        core.chat(chat, |c| c.items.push(Item::Note { text }));
    }
    let killed = job.killed.load(Ordering::SeqCst);
    if killed {
        core.chat(chat, |c| {
            if let Some(Item::Tool { state, .. }) = find(&mut c.items, row) {
                *state = RunState::Stopped;
            }
        });
    }
    let out = fs::read(&path).map(|b| strip_ansi(&String::from_utf8_lossy(&b))).unwrap_or_default();
    Ok((if killed { None } else { status.code() }, out.trim_end().to_owned()))
}

/// The options of a question: at most five, each with a label of its own.
fn choices(v: &Value) -> Vec<Choice> {
    let mut out: Vec<Choice> = vec![];
    for o in v.as_array().into_iter().flatten() {
        // A bare string is a label too.
        let label = o.as_str().unwrap_or_else(|| text(o, "label")).trim().replace('\n', " ");
        if !label.is_empty() && out.len() < 5 && !out.iter().any(|c| c.label == label) {
            out.push(Choice { label, about: text(o, "description").trim().to_owned() });
        }
    }
    out
}

/// Show a card and wait for the answer, however long it takes. A stopped chat answers "no".
/// With `stops`, a chat stopped since then gets no new card.
pub fn ask(core: &Arc<Core>, chat: &str, stops: Option<u64>, card: impl FnOnce(u64) -> Item) -> Answer {
    let (tx, rx) = mpsc::channel();
    let id = core.with(|st| st.id());
    let shown = core.chat(chat, |c| {
        if stops.is_some_and(|s| s != c.live.stops) {
            return false;
        }
        c.items.push(card(id));
        c.live.asks.insert(id, tx);
        c.settle();
        true
    });
    if shown != Some(true) {
        return Answer::Deny;
    }
    automations::ping(core, chat);
    let a = rx.recv().unwrap_or(Answer::Deny);
    core.chat(chat, |c| {
        if let Some(Item::Ask { state, .. }) = c.items.iter_mut().find(|i| matches!(i, Item::Ask { id: x, .. } if *x == id)) {
            *state = if a == Answer::Deny { AskState::Denied } else { AskState::Allowed };
        }
        c.live.asks.remove(&id);
        c.settle();
    });
    a
}

/// Full text of a skill the model asked for, noted in the chat's context.
pub fn load_skill(core: &Core, chat: &str, name: &str, why: &str) -> Option<String> {
    let (project, i) = core.with_quiet(|st| {
        let project = st.chats.get(chat)?.project.clone();
        let i = st.lib(&project).items.into_iter().find(|i| i.skill && i.active && !i.by_user_only && i.name == name)?;
        Some((project, i))
    })?;
    let dir = Path::new(&i.path).parent()?;
    let body = crate::library::front(i.body.as_deref()?).1;
    let body = crate::invoke::fill(body, "", dir, &project).0;
    note_skill(core, chat, &i, &body, why);
    Some(format!("Skill {name}, from {}:\n{body}", dir.display()))
}

/// A skill went to the model in full.
pub fn note_skill(core: &Core, chat: &str, i: &LibItem, body: &str, why: &str) {
    core.with(|st| {
        let Some(c) = st.chats.get_mut(chat) else { return };
        c.live.dirty = true;
        if !c.loaded.iter().any(|l| l.path == i.path) {
            c.loaded.push(Used { name: i.name.clone(), path: i.path.clone(), tokens: tokens(body), why: why.into() });
        }
        st.used.insert(i.path.clone(), now_ms());
    });
}

pub fn add_file(files: &mut Vec<Used>, name: &str, path: &Path, size: u32, why: &str) {
    match files.iter_mut().find(|f| f.name == name) {
        Some(f) => f.tokens = f.tokens.max(size),
        None => files.push(Used { name: name.into(), path: path.display().to_string(), tokens: size, why: why.into() }),
    }
}

pub fn kill(job: &Job) {
    job.killed.store(true, Ordering::SeqCst);
    if job.ended.lock().unwrap().is_none() {
        // SAFETY: kill(2) on the process group created for this command. The group leader is
        // not reaped before `ended` is set, so the number cannot belong to someone else.
        unsafe { libc::killpg(job.pid, libc::SIGKILL) };
    }
}

fn text<'a>(a: &'a Value, k: &str) -> &'a str {
    a[k].as_str().unwrap_or("")
}

pub fn find(items: &mut [Item], row: u64) -> Option<&mut Item> {
    items.iter_mut().rev().find(|i| matches!(i, Item::Tool { id, .. } if *id == row))
}

fn set_detail(i: &mut Item, d: Detail) {
    if let Item::Tool { detail, .. } = i {
        *detail = d;
    }
}

/// Every file below `p`, by handle and never through a link.
fn walk(p: &Place, name: &str, depth: usize, f: &mut dyn FnMut(&str, &Place)) {
    let Ok(list) = p.list() else { return f(name, p) };
    for (n, dir) in list {
        if policy::is_secret(&n) || matches!(&*n, ".git" | "node_modules" | "target" | "__pycache__") {
            continue;
        }
        let Ok(next) = p.join(&n) else { continue };
        let path = if name.is_empty() { n } else { format!("{name}/{n}") };
        if !dir {
            f(&path, &next);
        } else if depth > 0 {
            walk(&next, &path, depth - 1, f);
        }
    }
}

/// Keep the beginning and the end: errors live at the end, the command's sense at the start.
pub fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let at = |mut i: usize| {
        while !s.is_char_boundary(i) {
            i += 1;
        }
        i
    };
    let (a, b) = (at(max / 3), at(s.len() - max * 2 / 3));
    format!("{}\n[… {} characters cut …]\n{}", &s[..a], b - a, &s[b..])
}

fn tail(p: &Path, max: u64) -> String {
    let Ok(mut f) = fs::File::open(p) else { return String::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(max)));
    let mut b = vec![];
    let _ = f.read_to_end(&mut b);
    strip_ansi(&String::from_utf8_lossy(&b)).trim_end().to_owned()
}

fn strip_ansi(s: &str) -> String {
    static RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new("\x1b(\\[[0-9;?]*[ -/]*[@-~]|\\][^\x07]*\x07|[@-Z\\\\-_])").unwrap());
    RE.replace_all(s, "").replace("\r\n", "\n")
}

/// Text of an HTML page, roughly.
fn plain(html: &str) -> String {
    let re = |p: &str| regex::Regex::new(p).unwrap();
    let t = re("(?is)<(script|style|head|svg|nav)[^>]*>.*?</(script|style|head|svg|nav)>").replace_all(html, " ");
    let t = re("(?i)<(br|/p|/div|/li|/h[1-6]|/tr)[^>]*>").replace_all(&t, "\n");
    let t = re("(?s)<[^>]+>").replace_all(&t, "");
    let t = t.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&");
    re("\\n\\s*\\n+").replace_all(&re("[ \\t]+").replace_all(&t, " "), "\n\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_judged_by_where_they_lead() {
        let d = std::env::temp_dir().join(format!("lumen-paths-{}", std::process::id()));
        let p = d.join("proj");
        fs::create_dir_all(p.join("src")).unwrap();
        fs::create_dir_all(p.join(".lumen")).unwrap();
        fs::write(d.join("out.txt"), "x").unwrap();
        fs::write(p.join(".env"), "x").unwrap();
        std::os::unix::fs::symlink(d.join("out.txt"), p.join("link")).unwrap();
        std::os::unix::fs::symlink(&d, p.join("up")).unwrap();
        std::os::unix::fs::symlink(p.join(".env"), p.join("innocent")).unwrap();
        std::os::unix::fs::symlink(d.join("nowhere"), p.join("dangling")).unwrap();
        std::os::unix::fs::symlink(p.join(".lumen"), p.join("cfg")).unwrap();
        let pr = p.display().to_string();
        let r = |x: &str| resolve(&pr, x).unwrap();
        assert!(r("src/new.rs").inside && r("./src/../src/a").inside);
        assert!(!r("../out.txt").inside && !r("link").inside && !r("up/new.txt").inside && !r("/etc/passwd").inside);
        assert!(r("innocent").secret && r(".env").secret && r("sub/.env.local").secret);
        assert!(r("cfg/automations/x.toml").own && r(".git/hooks/x").own && !r("src/x").own);
        assert!(resolve(&pr, "dangling").is_err());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_question_offers_at_most_five_different_labels() {
        let v = json!([{"label": "a", "description": "d"}, "b", {"label": "a"}, {"label": " "}, "c", "d", "e", "f"]);
        let got = choices(&v);
        assert_eq!((got.len(), got[0].about.as_str(), got[1].label.as_str()), (5, "d", "b"));
        assert!(choices(&Value::Null).is_empty());
    }

    #[test]
    fn long_text_keeps_both_ends() {
        let s = format!("start{}конец", "я".repeat(5000));
        let c = cut(&s, 900);
        assert!(c.starts_with("start") && c.ends_with("конец") && c.len() < 1100);
    }

    #[test]
    fn html_and_ansi() {
        assert_eq!(plain("<head>x</head><p>a &amp; b</p><p>c</p>"), "a & b\nc");
        assert_eq!(strip_ansi("\x1b[1;32mok\x1b[0m"), "ok");
    }
}

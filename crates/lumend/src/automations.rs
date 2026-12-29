//! Running automations: gates that can stop an action, reactions to events, schedules.
//!
//! A gate fails closed. Exit code 0 lets the action through; code 2 blocks it with the
//! script's words; anything else (another code, a timeout, a missing script, no sandbox, files
//! that changed since they were trusted) blocks it as "Check failed".

use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use lumen_proto::{
    automation::{Automation, Cron, Step, When},
    *,
};
use serde_json::json;

use crate::{
    core::Core,
    library::{self, Library},
    sandbox, tools, trust, turn,
};

pub struct Stop {
    pub reason: String,
    pub name: String,
    pub path: String,
}

struct Event<'a> {
    name: &'a str,
    tool: &'a str,
    subject: &'a str,
    path: Option<&'a str>,
    project: &'a str,
    chat: &'a str,
}

impl Event<'_> {
    fn json(&self) -> String {
        json!({"event": self.name, "tool": self.tool, "command": if self.tool == "bash" { self.subject } else { "" },
               "text": self.subject, "path": self.path, "folder": self.project, "session": self.chat})
        .to_string()
    }
}

/// Gates that were trusted once and now wait for a review: they block what they match.
fn frozen(lib: &Library, project: &str, changed: bool) -> Vec<(String, Automation)> {
    let mut out = vec![];
    let mut add = |dir: &Path, under: &str| {
        for (f, text) in trust::read(dir).unwrap_or_default() {
            if f.starts_with(under)
                && f.ends_with(".toml")
                && let Ok(a) = Automation::parse(&text)
                && a.enabled
                && a.has_gate()
            {
                out.push((dir.join(&f).display().to_string(), a));
            }
        }
    };
    if changed {
        add(Path::new(project), ".lumen/automations/");
    }
    for e in lib.extensions.iter().filter(|e| !e.approved && !e.changed.is_empty()) {
        add(Path::new(&e.path), "automations/");
    }
    out
}

/// → what the scripts that let it through want the model to know.
pub fn gate(core: &Arc<Core>, project: &str, chat: &str, event: &str, tool: &str, subject: &str, path: Option<&str>) -> Result<Vec<String>, Stop> {
    // Read the files now: an edit made a moment ago must already count.
    core.refresh();
    let (lib, changed) = {
        let st = core.st.lock().unwrap();
        (st.lib(project), st.projects.get(project).is_some_and(|k| k.trust == Trust::Changed))
    };
    let ev = Event { name: event, tool, subject, path, project, chat };
    let fits = |a: &Automation| {
        matches!(&a.when, When::Event { event: e, tool: t } if e == event && library::same_tool(t, tool)) && a.matches(subject, path)
    };
    if let Some((p, a)) = frozen(&lib, project, changed).into_iter().find(|(_, a)| fits(a)) {
        return Err(Stop { reason: "Check failed: its files changed and wait for your review.".into(), name: a.name, path: p });
    }
    let mut context = vec![];
    for (view, a) in library::listening(&lib, event, tool) {
        if a.has_gate() && a.matches(subject, path) {
            if let Some((reason, _)) = chain(core, &view.path, &a, &ev, &mut context) {
                return Err(Stop { reason, name: a.name, path: view.path.clone() });
            }
        }
    }
    Ok(context)
}

/// What the checks of `turn.end` make of the end of a turn.
pub enum After {
    Done,
    /// Code 2: the agent hears the script's words and goes on.
    GoOn { name: String, words: String },
    /// The check did not take place. The turn ends: a broken check must not go round for ever.
    Broken(String),
}

pub fn has_turn_gate(core: &Core, project: &str) -> bool {
    let st = core.st.lock().unwrap();
    let lib = st.lib(project);
    let changed = st.projects.get(project).is_some_and(|k| k.trust == Trust::Changed);
    library::listening(&lib, "turn.end", "").iter().any(|(_, a)| a.has_gate())
        || frozen(&lib, project, changed).iter().any(|(_, a)| matches!(&a.when, When::Event { event, .. } if event == "turn.end"))
}

pub fn turn_end(core: &Arc<Core>, project: &str, chat: &str) -> After {
    core.refresh();
    let (lib, changed) = {
        let st = core.st.lock().unwrap();
        (st.lib(project), st.projects.get(project).is_some_and(|k| k.trust == Trust::Changed))
    };
    let ev = Event { name: "turn.end", tool: "", subject: "", path: None, project, chat };
    let mine = |a: &Automation| matches!(&a.when, When::Event { event, .. } if event == "turn.end") && a.matches("", None);
    let mut broken = frozen(&lib, project, changed)
        .into_iter()
        .find(|(_, a)| mine(a))
        .map(|(_, a)| format!("{}: its files changed and wait for your review.", a.name));
    for (view, a) in library::listening(&lib, "turn.end", "") {
        if a.has_gate() && a.matches("", None) {
            match chain(core, &view.path, &a, &ev, &mut vec![]) {
                Some((words, true)) => return After::GoOn { name: a.name, words },
                Some((why, false)) => broken = Some(format!("{}: {why}", a.name)),
                None => {}
            }
        }
    }
    broken.map_or(After::Done, After::Broken)
}

/// For a chat that ends: Lumen stops (or, one day, the chat is deleted). Only commands and
/// notes can still happen, and they are waited for.
pub fn session_end(core: &Arc<Core>, chat: &str) {
    let Some(project) = core.st.lock().unwrap().chats.get(chat).filter(|c| !c.from_auto).map(|c| c.project.clone()) else { return };
    let lib = core.st.lock().unwrap().lib(&project);
    let ev = Event { name: "session.end", tool: "", subject: "", path: None, project: &project, chat };
    for (view, a) in library::listening(&lib, "session.end", "") {
        if a.matches("", None) && a.steps.iter().all(|s| s.kind == "shell" || s.kind == "notify") {
            chain(core, &view.path, &a, &ev, &mut vec![]);
        }
    }
}

/// Reactions that cannot stop anything. After a tool they run before the model goes on, so a
/// formatter is done when the next edit comes; otherwise in the background.
/// → what the scripts of `prompt.before` and `session.start` want the model to know.
pub fn fire(core: &Arc<Core>, project: &str, chat: &str, event: &str, tool: &str, subject: &str, path: Option<&str>) -> Vec<String> {
    let (lib, from_auto) = {
        let st = core.st.lock().unwrap();
        (st.lib(project), st.chats.get(chat).is_some_and(|c| c.from_auto))
    };
    let mut context = vec![];
    if from_auto {
        return context;
    }
    for (view, a) in library::listening(&lib, event, tool) {
        if a.has_gate() || !a.matches(subject, path) {
            continue;
        }
        // What must be over before things go on: a formatter, words for the model, a last look.
        let waits = ["tool.after", "prompt.before", "session.start", "compact.before"].contains(&event);
        let quick = waits && a.steps.iter().all(|s| s.kind == "shell" || s.kind == "notify");
        let (core2, view_path) = (core.clone(), view.path.clone());
        let (n, t, s, p, pr, ch) =
            (event.to_owned(), tool.to_owned(), subject.to_owned(), path.map(str::to_owned), project.to_owned(), chat.to_owned());
        let go = move || {
            let ev = Event { name: &n, tool: &t, subject: &s, path: p.as_deref(), project: &pr, chat: &ch };
            let mut said = vec![];
            chain(&core2, &view_path, &a, &ev, &mut said);
            said
        };
        if quick { context.extend(go()) } else { drop(std::thread::spawn(go)) }
    }
    context
}

/// Run by hand or by the clock.
pub fn run_now(core: &Arc<Core>, path: &str, event: &str) -> anyhow::Result<()> {
    let (project, a) = {
        let st = core.st.lock().unwrap();
        let hit = st.projects.iter().find_map(|(p, k)| Some((p.clone(), k.lib.autos.iter().find(|a| a.path == path)?.clone())));
        let (project, v) = hit.ok_or_else(|| anyhow::anyhow!("There is no such automation"))?;
        anyhow::ensure!(v.trusted, "The files of this folder are not trusted yet");
        let a = Automation::parse(&v.good).map_err(|e| anyhow::anyhow!("Line {}: {}", e.line, e.message))?;
        anyhow::ensure!(a.complete(), "The automation is not finished");
        anyhow::ensure!(!matches!(a.when, When::Event { .. }), "It reacts to an event, so it cannot be started by hand");
        anyhow::ensure!(!st.runs.iter().any(|r| r.live && r.path == path), "It is already running");
        let folder = if a.folder.is_empty() { project } else { paths::untilde(&a.folder).display().to_string() };
        (folder, a)
    };
    let project = core.open_project_quietly(&project)?;
    let (core, path, event) = (core.clone(), path.to_owned(), event.to_owned());
    std::thread::spawn(move || {
        let ev = Event { name: &event, tool: "", subject: "", path: None, project: &project, chat: "" };
        chain(&core, &path, &a, &ev, &mut vec![]);
        core.save();
    });
    Ok(())
}

/// Do the steps in order. Returns the reason if a gate said no, and whether it was the script
/// itself that said so (code 2) rather than the check not taking place.
fn chain(core: &Arc<Core>, path: &str, a: &Automation, ev: &Event, context: &mut Vec<String>) -> Option<(String, bool)> {
    let begun = Instant::now();
    let ms = || begun.elapsed().as_millis() as u64;
    let id = core.with(|st| st.id());
    let mut run = RunView {
        id,
        path: path.into(),
        word: "Running".into(),
        what: if ev.subject.is_empty() { a.sentence() } else { ev.subject.lines().next().unwrap_or("").chars().take(200).collect() },
        at_ms: now_ms(),
        event: ev.name.into(),
        live: true,
        session: ev.chat.into(),
        ..Default::default()
    };
    let mark = |w: &str, t: u64| Mark { word: w.into(), ms: t };
    run.marks.push(mark("Matched", 0));
    if a.cond.is_some() {
        run.marks.push(mark("Matched", 0));
    }
    let first = run.marks.len();
    run.marks.extend(a.steps.iter().map(|_| Mark::default()));
    if a.has_gate() {
        run.marks.push(Mark::default());
    }
    let show = |run: &RunView| {
        core.with(|st| {
            match st.runs.iter_mut().find(|r| r.id == run.id) {
                Some(r) => *r = run.clone(),
                None => st.runs.push(run.clone()),
            }
            let extra = st.runs.len().saturating_sub(400);
            st.runs.drain(..extra);
        })
    };
    let mut stop = None;
    for (i, s) in a.steps.iter().enumerate() {
        run.marks[first + i] = mark("Running", ms());
        show(&run);
        let r = step(core, path, a, s, ev, &mut run, &show, context);
        match r {
            Ok(()) => run.marks[first + i] = mark("Passed", ms()),
            Err(e) => {
                // A chain that breaks before its gate blocks too: the check did not take place.
                let gate_here = s.gate || a.steps[i..].iter().any(|s| s.gate);
                run.marks[first + i] = mark(if gate_here { "Blocked" } else { "Failed" }, ms());
                if gate_here {
                    let n = run.marks.len() - 1;
                    run.marks[n] = mark("Blocked", ms());
                    stop = Some((e.clone(), s.gate && run.code == "2"));
                }
                run.said = e;
                run.word = if gate_here { "Blocked".into() } else { "Failed".into() };
                break;
            }
        }
    }
    if run.word == "Running" || run.word == "Waiting for you" {
        run.word = "Passed".into();
        if a.has_gate() {
            let n = run.marks.len() - 1;
            run.marks[n] = mark("Skipped", ms());
        }
    }
    (run.live, run.took_ms) = (false, ms());
    show(&run);
    if !a.has_gate() && !ev.chat.is_empty() && ev.name != "turn.end" {
        core.chat(ev.chat, |c| {
            c.items.push(Item::Automation { name: a.name.clone(), path: path.into(), word: run.word.clone(), took_ms: run.took_ms })
        });
    }
    stop
}

#[allow(clippy::too_many_arguments)]
fn step(core: &Arc<Core>, path: &str, a: &Automation, s: &Step, ev: &Event, run: &mut RunView, show: &dyn Fn(&RunView), context: &mut Vec<String>) -> Result<(), String> {
    match s.kind.as_str() {
        "shell" => {
            let (code, said, printed) = shell(path, s, ev).map_err(|e| if s.gate { format!("Check failed: {e}") } else { e })?;
            run.code = code.map(|c| c.to_string()).unwrap_or_else(|| format!("None, no answer in {}s", s.timeout));
            run.said = said.clone();
            match code {
                Some(0) => {
                    if ev.name == "prompt.before" || ev.name == "session.start" {
                        context.extend(additional(&printed));
                    }
                    Ok(())
                }
                Some(2) if s.gate => Err(if said.is_empty() { "The script said no.".into() } else { said }),
                _ if s.gate => Err(match code {
                    None => format!("Check failed: no answer in {} seconds.", s.timeout),
                    Some(c) => format!("Check failed (code {c}). {said}").trim().into(),
                }),
                _ => Err(if said.is_empty() { format!("It ended with {}.", run.code) } else { said }),
            }
        }
        "notify" => {
            notify(&a.name, &s.message);
            Ok(())
        }
        "ask" => {
            let chat = if ev.chat.is_empty() { chat_for(core, a, s, ev.project) } else { ev.chat.to_owned() };
            (run.word, run.session) = ("Waiting for you".into(), chat.clone());
            show(run);
            let q = if s.message.is_empty() { a.name.clone() } else { s.message.clone() };
            let ans = tools::ask(core, &chat, None, |id| Item::Ask {
                id,
                title: q,
                body: String::new(),
                diff: vec![],
                why: format!("Asked by the automation {}.", a.name),
                warning: String::new(),
                always: String::new(),
                once: false,
                state: AskState::Pending,
            });
            run.word = "Running".into();
            if ans == Answer::Deny { Err("You said no.".into()) } else { Ok(()) }
        }
        "agent" => {
            let chat = chat_for(core, a, s, ev.project);
            run.session = chat.clone();
            turn::send(core, &chat, &s.prompt, false).map_err(|e| format!("{e:#}"))?;
            loop {
                let (status, busy, note) = {
                    let st = core.st.lock().unwrap();
                    let Some(c) = st.chats.get(&chat) else { return Err("The chat is gone.".into()) };
                    let note = match c.items.last() {
                        Some(Item::Note { text }) => text.clone(),
                        _ => String::new(),
                    };
                    (c.status, c.live.busy, note)
                };
                let word = if status == Status::Waiting { "Waiting for you" } else { "Running" };
                if run.word != word {
                    run.word = word.into();
                    show(run);
                }
                match status {
                    Status::Idle if !busy => return if note.is_empty() { Ok(()) } else { Err(note) },
                    Status::Interrupted => return Err("The engine stopped in the middle.".into()),
                    _ => std::thread::sleep(Duration::from_millis(200)),
                }
            }
        }
        _ => Err("This step has no type yet.".into()),
    }
}

fn chat_for(core: &Core, a: &Automation, s: &Step, project: &str) -> String {
    turn::create(
        core,
        turn::New {
            project: project.into(),
            title: a.name.clone(),
            mode: Mode::from_key(&s.mode).unwrap_or_default(),
            from_auto: true,
            on_permission: s.on_permission.clone(),
        },
    )
}

/// `{"additionalContext": "…"}`, printed by a script, goes to the model with the message.
fn additional(printed: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(printed).ok()?;
    Some(tools::cut(v["additionalContext"].as_str()?, 10_000)).filter(|s| !s.is_empty())
}

/// (exit code or `None` on timeout, what it said, what it printed to stdout)
fn shell(path: &str, s: &Step, ev: &Event) -> Result<(Option<i32>, String, String), String> {
    let file = Path::new(path);
    let dir = file.parent().unwrap_or(Path::new("/"));
    let line = match s.run.strip_prefix("./") {
        Some(r) => format!("'{}'/{r}", dir.display().to_string().replace('\'', "'\\''")),
        None => s.run.clone(),
    };
    if let Some(script) = library::script_of(file, &s.run).filter(|p| !p.exists()) {
        return Err(format!("{} was not found.", script.file_name().unwrap_or_default().to_string_lossy()));
    }
    let mut env = vec![("LUMEN_EVENT".to_owned(), ev.name.to_owned()), ("LUMEN_COMMAND".into(), ev.subject.to_owned())];
    env.extend(ev.path.map(|p| ("LUMEN_PATH".to_owned(), p.to_owned())));
    let job = sandbox::Job { project: Path::new(ev.project), line: &line, network: s.network, show: vec![dir.to_owned()], clean_home: true, env };
    let mut child = sandbox::command(&job)
        .map_err(|e| format!("{e:#}"))?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let (mut inp, out, err) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let data = ev.json();
    // A script that never reads its input must not hang us: write from a thread of its own.
    std::thread::spawn(move || drop(inp.write_all(data.as_bytes())));
    let grab = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut b = vec![];
            let _ = r.by_ref().take(200_000).read_to_end(&mut b);
            // Keep the pipe drained, or a chatty script would wait for us until its timeout.
            let _ = std::io::copy(&mut r, &mut std::io::sink());
            String::from_utf8_lossy(&b).trim().to_owned()
        })
    };
    let (o, e) = (grab(Box::new(out)), grab(Box::new(err)));
    let until = Instant::now() + Duration::from_secs(s.timeout.max(1));
    let code = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(st) => break Some(st.code().unwrap_or(-1)),
            None if Instant::now() > until => {
                // SAFETY: kill(2) on the group created for this child, which is not reaped yet.
                unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
                let _ = child.wait();
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let (o, e) = (o.join().unwrap_or_default(), e.join().unwrap_or_default());
    sandbox::git_guard(Path::new(ev.project));
    let said = tools::cut(if e.is_empty() { &o } else { &e }, 2000);
    Ok((code, said, o))
}

fn notify(title: &str, text: &str) {
    let _ = Command::new("notify-send")
        .args(["--app-name=Lumen", title, text])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|mut c| std::thread::spawn(move || c.wait()));
}

/// A question in a chat nobody may be looking at.
pub fn ping(core: &Core, chat: &str) {
    let title = {
        let st = core.st.lock().unwrap();
        st.chats.get(chat).filter(|c| c.from_auto).map(|c| c.title.clone())
    };
    if let Some(t) = title {
        notify(&t, "Needs your OK");
    }
}

/// Called every few seconds. A run missed by less than a day is made up for once.
pub fn clock(core: &Arc<Core>) {
    let now = now_ms() / 60_000;
    let due: Vec<String> = core.with_quiet(|st| {
        let mut list: Vec<(String, String)> = st
            .projects
            .values()
            .flat_map(|k| &k.lib.autos)
            .filter(|a| a.trusted && a.enabled)
            .filter_map(|a| match Automation::parse(&a.good).ok()?.when {
                When::Schedule(s) => Some((a.path.clone(), s)),
                _ => None,
            })
            .collect();
        list.sort();
        list.dedup();
        list.into_iter()
            .filter(|(p, s)| {
                let last = st.used.insert(format!("clock:{p}"), now).unwrap_or(now);
                let Ok(c) = Cron::parse(s) else { return false };
                (last.max(now.saturating_sub(24 * 60)) + 1..=now).any(|m| hits(&c, m))
            })
            .map(|(p, _)| p)
            .collect()
    });
    for p in due {
        if let Err(e) = run_now(core, &p, "schedule") {
            eprintln!("schedule {p}: {e:#}");
        }
    }
}

fn hits(c: &Cron, minute: u64) -> bool {
    let t = (minute * 60) as libc::time_t;
    // SAFETY: localtime_r only writes into the struct given to it.
    let tm = unsafe {
        let mut tm = std::mem::zeroed::<libc::tm>();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    c.hits(tm.tm_min as u32, tm.tm_hour as u32, tm.tm_mday as u32, tm.tm_mon as u32 + 1, tm.tm_wday as u32)
}

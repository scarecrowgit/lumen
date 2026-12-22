//! A chat's life: sending, listening to jcode, stopping, subagents, compacting, branching.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use lumen_proto::*;
use serde_json::Value;

use crate::{
    automations,
    context,
    core::{Chat, Core, rel},
    engine::Conn,
    library::tokens,
    tools::{self, Caller},
};

pub struct New {
    pub project: String,
    pub title: String,
    pub mode: Mode,
    pub from_auto: bool,
    pub on_permission: String,
}

pub fn create(core: &Core, n: New) -> String {
    core.with(|st| {
        let id = format!("{:020}", st.id());
        let c = Chat {
            id: id.clone(),
            title: n.title,
            project: n.project,
            mode: n.mode,
            model: st.conn.model.clone(),
            effort: st.conn.effort.clone(),
            from_auto: n.from_auto,
            on_permission: n.on_permission,
            updated_ms: now_ms(),
            ..Default::default()
        };
        st.chats.insert(id.clone(), c);
        id
    })
}

pub fn title_of(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("New chat").trim();
    // The first sentence is usually the subject.
    let line = line.split(". ").next().unwrap_or(line).trim_end_matches('.');
    let mut out: String = line.chars().take(48).collect();
    if line.chars().count() > 48 {
        out = out.rsplit_once(' ').map(|(a, _)| a.to_owned()).unwrap_or(out) + "…";
    }
    out
}

/// A message from the user: starts a turn, joins the running one, or waits in the queue.
pub fn send(core: &Arc<Core>, chat: &str, text: &str, now: bool) -> Result<()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    let (busy, asking, conn) = core.chat(chat, |c| (c.live.busy, !c.live.asks.is_empty(), c.live.conn.clone())).context("The chat is gone")?;
    if busy && now && let Some(conn) = conn {
        let (core, chat, text) = (core.clone(), chat.to_owned(), text.to_owned());
        std::thread::spawn(move || {
            let project = core.chat(&chat, |c| c.project.clone()).unwrap_or_default();
            if let Err(b) = automations::gate(&core, &project, &chat, "prompt.before", "", &text, None) {
                core.chat(&chat, |c| c.items.push(not_sent(b)));
                return;
            }
            core.chat(&chat, |c| c.items.push(Item::User { text: text.clone() }));
            let _ = conn.interject(&text);
        });
        return Ok(());
    }
    if busy || asking {
        core.chat(chat, |c| c.queue.push(text.into()));
        return Ok(());
    }
    begin(core, chat, text.into(), true);
    Ok(())
}

fn not_sent(b: automations::Stop) -> Item {
    Item::Blocked { target: "This message was not sent".into(), reason: b.reason, by_name: b.name, by_path: b.path }
}

pub fn stops(core: &Core, chat: &str) -> u64 {
    core.st.lock().unwrap().chats.get(chat).map(|c| c.live.stops).unwrap_or(u64::MAX)
}

/// A result that came after its turn: goes to the model without showing up as the user's words.
pub fn deliver(core: &Arc<Core>, chat: &str, text: String) {
    let go = core.chat(chat, |c| {
        c.live.late.push(text);
        !c.live.busy && !c.live.stopped
    });
    if go == Some(true) {
        flush(core, chat);
    }
}

fn flush(core: &Arc<Core>, chat: &str) {
    let next = core
        .chat(chat, |c| {
            if c.live.busy {
                None
            } else if !c.live.late.is_empty() {
                Some((std::mem::take(&mut c.live.late).join("\n\n"), false))
            } else if !c.queue.is_empty() && c.live.asks.is_empty() {
                Some((c.queue.remove(0), true))
            } else {
                None
            }
        })
        .flatten();
    if let Some((text, mine)) = next {
        begin(core, chat, text, mine);
    }
}

fn begin(core: &Arc<Core>, chat: &str, text: String, mine: bool) {
    let took = core.chat(chat, |c| {
        if c.live.busy {
            // A late result must not turn into the user's words.
            if mine { c.queue.insert(0, text.clone()) } else { c.live.late.push(text.clone()) }
            return None;
        }
        (c.live.busy, c.live.stopped) = (true, false);
        if mine {
            c.items.push(Item::User { text: text.clone() });
            c.turn += 1;
            c.turn_label = format!("Turn {}: {}", c.turn, title_of(&text));
            if c.title.is_empty() {
                c.title = title_of(&text);
            }
        }
        c.settle();
        Some(c.live.stops)
    });
    let Some(Some(stops)) = took else { return };
    let (core, chat) = (core.clone(), chat.to_owned());
    std::thread::spawn(move || {
        if let Err(e) = start(&core, &chat, &text, mine, stops)
            && self::stops(&core, &chat) == stops
        {
            core.chat(&chat, |c| c.items.push(Item::Note { text: format!("{e:#}") }));
            over(&core, &chat, false);
        }
        core.save();
    });
}

fn start(core: &Arc<Core>, chat: &str, text: &str, mine: bool, stops: u64) -> Result<()> {
    let (project, first) = core.chat(chat, |c| (c.project.clone(), c.jcode.is_empty())).context("The chat is gone")?;
    core.refresh();
    core.start_servers(&project);
    if mine {
        if first {
            automations::fire(core, &project, chat, "session.start", "", "", None);
        }
        if let Err(b) = automations::gate(core, &project, chat, "prompt.before", "", text, None) {
            core.chat(chat, |c| c.items.push(not_sent(b)));
            if self::stops(core, chat) == stops {
                over(core, chat, false);
            }
            return Ok(());
        }
        automations::fire(core, &project, chat, "prompt.before", "", text, None);
    }
    let conn = connection(core, chat, &project)?;
    let body = if mine { compose(core, chat, &project, text) } else { text.to_owned() };
    // Stopped while the check, a server or jcode was starting: nothing goes out.
    if self::stops(core, chat) != stops {
        return Ok(());
    }
    let lib = core.st.lock().unwrap().lib(&project);
    let now = context::always(&lib);
    let news = core
        .chat(chat, |c| {
            let n = context::news(&c.sent, &now);
            c.sent = now.clone();
            n
        })
        .flatten();
    core.with(|st| {
        for p in now.keys() {
            st.used.insert(p.clone(), now_ms());
        }
    });
    conn.send(&body, news.as_deref())
}

/// Tell jcode the chat's model and effort: over `conn`, or the chat's own if it has one open.
pub fn tune(core: &Core, chat: &str, conn: Option<&Conn>) -> Result<()> {
    let Some((own, model, effort, takes, anthropic)) = core.with(|st| {
        let c = st.chats.get(chat)?;
        let takes = st.model(&c.model).is_some_and(|m| !m.efforts.is_empty());
        Some((c.live.conn.clone(), c.model.clone(), c.effort.clone(), takes, crate::engine::is_anthropic(&st.conn.endpoint)))
    }) else {
        return Ok(());
    };
    let Some(conn) = conn.or(own.as_ref()) else { return Ok(()) };
    if !model.is_empty() {
        conn.model(&model)?;
    }
    if takes {
        conn.effort(&model, &effort, anthropic)?;
    }
    Ok(())
}

/// The chat's connection to jcode, made or renewed. Tools are set every time it is new.
fn connection(core: &Arc<Core>, chat: &str, project: &str) -> Result<Conn> {
    let (old, sid) = core.chat(chat, |c| (c.live.conn.clone(), c.jcode.clone())).context("The chat is gone")?;
    let defs = tools::all(core, project, true);
    if let Some(c) = old
        && core.engine.lock().unwrap().as_mut().is_some_and(|e| e.alive())
        && c.tools(&defs).is_ok()
    {
        return Ok(c);
    }
    let (conn, rx) = core.open_engine()?;
    let sid = if sid.is_empty() {
        let lib = core.st.lock().unwrap().lib(project);
        let sid = conn.create(&context::system(&lib, project))?;
        core.chat(chat, |c| c.sent = context::always(&lib));
        sid
    } else {
        conn.attach(&sid).context("jcode no longer has this chat")?
    };
    conn.tools(&defs)?;
    tune(core, chat, Some(&conn))?;
    core.chat(chat, |c| {
        c.jcode = sid;
        c.live.conn = Some(conn.clone());
    });
    let who = Caller { chat: chat.into(), project: project.into(), conn: conn.clone(), sub: None, owed: Arc::default(), idle: Arc::default(), stops: 0 };
    let core = core.clone();
    std::thread::spawn(move || listen(&core, &who, rx));
    Ok(conn)
}

/// `/skill rest` and `@file` become text the model can use.
fn compose(core: &Core, chat: &str, project: &str, text: &str) -> String {
    let mut out = text.to_owned();
    if let Some(rest) = text.strip_prefix('/') {
        let (name, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if let Some(body) = tools::load_skill(core, chat, name, &format!("You asked with /{name}")) {
            out = format!("{body}\n\n{}", if tail.trim().is_empty() { "Do what this skill describes." } else { tail.trim() });
        }
    }
    for w in text.split_whitespace().filter_map(|w| w.strip_prefix('@')) {
        let w = w.trim_end_matches([',', '.', ':', ';', '?', '!', ')']);
        let listed = core.st.lock().unwrap().projects.get(project).is_some_and(|k| k.files.iter().any(|f| f == w));
        let p = Path::new(project).join(w);
        // Only names from the list of project files: no secrets and nothing outside.
        if !listed || std::fs::canonicalize(&p).is_ok_and(|r| !r.starts_with(project)) {
            continue;
        }
        if let Ok(t) = std::fs::read_to_string(&p) {
            let t = tools::cut(&t, 60_000);
            core.chat(chat, |c| tools::add_file(&mut c.files, w, &p, tokens(&t), "You added it with @"));
            out += &format!("\n\n<file path=\"{}\">\n{t}\n</file>", rel(project, &p));
        }
    }
    out
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn run_call(core: &Arc<Core>, who: &Caller, v: &Value) {
    let (core, who, v) = (core.clone(), who.clone(), v.clone());
    std::thread::spawn(move || tools::call(&core, &who, s(&v, "call_id"), s(&v, "name"), &v["input"]));
}

fn listen(core: &Arc<Core>, who: &Caller, rx: mpsc::Receiver<Value>) {
    let chat = &who.chat;
    // jcode message id → row of the text being written.
    let mut open: Option<(String, usize)> = None;
    for v in rx {
        match s(&v, "ev") {
            "text_delta" | "text_replace" => {
                let (id, text, whole) = (s(&v, "message_id").to_owned(), s(&v, "text"), v["ev"] == "text_replace");
                core.chat(chat, |c| {
                    if c.live.stopped {
                        return;
                    }
                    let at = open.as_ref().filter(|(m, at)| *m == id && matches!(c.items.get(*at), Some(Item::Text { .. }))).map(|o| o.1);
                    match at.and_then(|at| c.items.get_mut(at)) {
                        Some(Item::Text { text: t }) if whole => *t = text.into(),
                        Some(Item::Text { text: t }) => t.push_str(text),
                        _ if text.trim().is_empty() => {}
                        _ => {
                            c.items.push(Item::Text { text: text.into() });
                            open = Some((id, c.items.len() - 1));
                        }
                    }
                });
            }
            "tool_call" => {
                let live = core.st.lock().unwrap().chats.get(chat).filter(|c| !c.live.stopped).map(|c| c.live.stops);
                match live {
                    Some(stops) => run_call(core, &Caller { stops, ..who.clone() }, &v),
                    None => drop(who.conn.tool_result(s(&v, "call_id"), "The user stopped this turn.", true)),
                }
            }
            // Tools jcode runs itself still leave a trace.
            "tool_done" if matches!(s(&v, "name"), "websearch") => {
                let id = core.with(|st| st.id());
                core.chat(chat, |c| {
                    c.items.push(Item::Tool {
                        id,
                        verb: "Searched the web".into(),
                        target: String::new(),
                        count: String::new(),
                        tag: "network".into(),
                        state: if v["error"].is_null() { RunState::Done } else { RunState::Failed },
                        started_ms: now_ms(),
                        took_ms: 0,
                        detail: Detail::Text { text: tools::cut(s(&v, "output"), 4000) },
                        job: None,
                    })
                });
            }
            "token_usage" => {
                let n = |k: &str| v[k].as_u64().unwrap_or(0);
                // Anthropic counts cached input apart, OpenAI inside `input`.
                let cached = n("cache_read_input") + n("cache_creation_input");
                let input = if cached > n("input") { n("input") + cached } else { n("input").max(cached) };
                let window = v["effective_budget"].as_u64().unwrap_or(200_000);
                core.chat(chat, |c| c.live.usage = Some((input as u32, window as u32)));
            }
            "turn_stopped" => {
                core.chat(chat, |c| {
                    if !c.live.stopped {
                        c.items.push(Item::Note { text: s(&v, "message").into() });
                    }
                });
            }
            "error" => {
                core.chat(chat, |c| {
                    if !c.live.stopped {
                        c.items.push(Item::Note { text: s(&v, "message").into() });
                    }
                });
            }
            "turn_done" => {
                open = None;
                over(core, chat, true);
            }
            _ => {}
        }
    }
    // jcode went away. If this connection was still the chat's, its turn cannot finish.
    let broken = core.chat(chat, |c| {
        c.live.conn = None;
        let b = c.live.busy;
        c.live.busy = false;
        c.settle();
        if b {
            c.status = Status::Interrupted;
        }
        b
    });
    if broken == Some(true) {
        core.save();
    }
}

fn over(core: &Arc<Core>, chat: &str, natural: bool) {
    let known = core.with(|st| {
        let c = st.chats.get_mut(chat)?;
        if !c.live.busy {
            return None;
        }
        c.live.busy = false;
        c.live.compacting = false;
        c.live.dirty = true;
        c.settle();
        let (project, stopped) = (c.project.clone(), c.live.stopped);
        let lib = st.lib(&project);
        let shot = context::account(st, &lib, &project, st.chats.get(chat));
        let c = st.chats.get_mut(chat)?;
        match c.context.first_mut() {
            Some(f) if f.label == shot.label => *f = shot,
            _ => c.context.insert(0, shot),
        }
        c.context.truncate(40);
        Some((project, stopped))
    });
    let Some((project, stopped)) = known else { return };
    if natural && !stopped {
        automations::fire(core, &project, chat, "turn.end", "", "", None);
    }
    core.save();
    if !stopped {
        flush(core, chat);
    }
}

pub fn stop(core: &Arc<Core>, chat: &str) {
    let Some((conn, jobs, subs)) = core.chat(chat, |c| {
        c.live.stopped = true;
        c.live.stops += 1;
        c.queue.clear();
        c.live.late.clear();
        // Dropping the senders answers every open question with "no".
        c.live.asks.clear();
        (c.live.conn.clone(), c.live.jobs.values().cloned().collect::<Vec<_>>(), std::mem::take(&mut c.live.subs))
    }) else {
        return;
    };
    for j in jobs {
        tools::kill(&j);
    }
    for c in subs {
        let _ = c.cancel();
        c.close();
    }
    let (core, chat) = (core.clone(), chat.to_owned());
    std::thread::spawn(move || {
        if let Some(c) = conn {
            let _ = c.cancel();
        }
        // jcode normally says `turn_done`; do not depend on it.
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until && core.st.lock().unwrap().chats.get(&chat).is_some_and(|c| c.live.busy) {
            std::thread::sleep(Duration::from_millis(50));
        }
        over(&core, &chat, false);
        core.chat(&chat, |c| c.settle());
    });
}

pub fn subagent(core: &Arc<Core>, parent: &Caller, row: u64, task: &str) -> Result<String> {
    let (conn, rx) = core.open_engine()?;
    let lib = core.st.lock().unwrap().lib(&parent.project);
    let system = context::system(&lib, &parent.project) + "\nYou are a helper working for another agent. Do the task and answer with the result only.";
    conn.create(&system)?;
    conn.tools(&tools::all(core, &parent.project, false))?;
    tune(core, &parent.chat, Some(&conn))?;
    let on = core.chat(&parent.chat, |c| {
        let on = c.live.stops == parent.stops;
        if on {
            c.live.subs.push(conn.clone());
        }
        on
    });
    if on != Some(true) {
        conn.close();
        bail!("The agent was stopped.");
    }
    let who = Caller {
        chat: parent.chat.clone(),
        project: parent.project.clone(),
        conn: conn.clone(),
        sub: Some(row),
        owed: Arc::new(AtomicUsize::new(0)),
        idle: Arc::new(AtomicBool::new(false)),
        stops: parent.stops,
    };
    conn.send(task, None)?;
    let (mut text, mut id) = (String::new(), String::new());
    for v in rx {
        match s(&v, "ev") {
            "text_delta" | "text_replace" => {
                if s(&v, "message_id") != id || v["ev"] == "text_replace" {
                    id = s(&v, "message_id").into();
                    text.clear();
                }
                text += s(&v, "text");
            }
            "tool_call" => run_call(core, &who, &v),
            "error" => bail!("{}", s(&v, "message")),
            "turn_done" => {
                if who.owed.load(Ordering::SeqCst) == 0 {
                    conn.close();
                    return Ok(if text.trim().is_empty() { "The agent finished without an answer.".into() } else { text });
                }
                who.idle.store(true, Ordering::SeqCst);
            }
            _ => {}
        }
    }
    bail!("The agent was stopped.")
}

pub fn compact(core: &Arc<Core>, chat: &str) -> Result<()> {
    let project = core
        .chat(chat, |c| {
            if c.live.busy || c.jcode.is_empty() {
                return None;
            }
            c.live.compacting = true;
            Some(c.project.clone())
        })
        .flatten()
        .context("Compacting waits until the turn is over")?;
    let r = connection(core, chat, &project).and_then(|c| c.compact());
    core.chat(chat, |c| {
        c.live.compacting = false;
        // Rules and skills sent as messages are summed up now: send them again when needed.
        c.loaded.clear();
        c.items.push(Item::Note {
            text: match &r {
                Ok(m) => format!("Compact: {}", if m.is_empty() { "done" } else { m }),
                Err(e) => match format!("{e:#}").split_once("Cannot compact:** ") {
                    Some((_, why)) => format!("Nothing to compact yet. {}", why.trim()),
                    None => format!("Compacting did not work: {e:#}"),
                },
            },
        });
    });
    Ok(())
}

/// A new chat with the same history. Files stay as they are.
pub fn branch(core: &Arc<Core>, chat: &str) -> Result<String> {
    let project = core.chat(chat, |c| (!c.live.busy && !c.jcode.is_empty()).then(|| c.project.clone())).flatten().context("Branch when the turn is over")?;
    let sid = connection(core, chat, &project)?.fork()?;
    let new = create(core, New { project, title: String::new(), mode: Mode::AskFirst, from_auto: false, on_permission: String::new() });
    core.with(|st| {
        let c = st.chats.get(chat)?;
        let copy = Chat {
            id: new.clone(),
            title: format!("{} · branch", c.title),
            project: c.project.clone(),
            mode: c.mode,
            model: c.model.clone(),
            effort: c.effort.clone(),
            items: c.items.iter().filter(|i| !matches!(i, Item::Ask { state: AskState::Pending, .. })).cloned().collect(),
            jcode: sid,
            turn: c.turn,
            turn_label: c.turn_label.clone(),
            files: c.files.clone(),
            loaded: c.loaded.clone(),
            sent: c.sent.clone(),
            context: c.context.clone(),
            updated_ms: now_ms(),
            ..Default::default()
        };
        st.chats.insert(new.clone(), copy);
        Some(())
    });
    Ok(new)
}

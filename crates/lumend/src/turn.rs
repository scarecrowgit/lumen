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
    core::{Chat, Core, Mark, Past, rel},
    engine::Conn,
    images,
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
    let text = &lumen_proto::images::split(text).0;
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
            // What the agent edited in this turn before it cannot be told apart: it counts from the next.
            let ran = core.chat(&chat, |c| {
                let ran = ran_before(&c.items, c.items.len());
                c.items.push(Item::User { text: text.clone(), turn: c.turn + 1, at_ms: now_ms() });
                ran
            });
            let _ = conn.interject_with(&(ran.unwrap_or_default() + &images::words(&text)), &images::load(&chat, &text));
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

const PLAN_ON: &str = "Plan mode is on: change nothing. Read and think, then give your plan with the plan tool.";
const PLAN_OFF: &str = "Plan mode is off: you may make changes again.";

/// Ends what the user ran by hand since their last message; [`place`] looks past it.
const RAN: &str = "\n</user_commands>\n\n";

/// The commands the user ran themselves before the message in row `at`: since the last message
/// that went out, so that going back to it gives them again.
fn ran_before(items: &[Item], at: usize) -> String {
    let mut out = vec![];
    for i in (0..at.min(items.len())).rev() {
        match &items[i] {
            Item::User { .. } if !matches!(items.get(i + 1), Some(Item::Blocked { target, .. }) if target == NOT_SENT) => break,
            Item::Tool { tag, target, detail, state, .. } if tag == BY_USER => {
                let said = match detail {
                    Detail::Text { text } => text.as_str(),
                    _ => "",
                };
                let still = if *state == RunState::Running { "\n[still running]" } else { "" };
                out.push(format!("$ {target}\n{said}{still}"));
            }
            _ => {}
        }
    }
    if out.is_empty() {
        return String::new();
    }
    out.reverse();
    format!("<user_commands>\nThe user ran these themselves:\n{}{RAN}", out.join("\n\n"))
}

/// The chat's tools: the usual ones, and `plan` while it plans.
fn tools_for(core: &Core, chat: &str, project: &str) -> Vec<Value> {
    let mut v = tools::all(core, project, true);
    if core.st.lock().unwrap().chats.get(chat).is_some_and(|c| c.mode == Mode::Plan) {
        v.push(tools::plan_tool());
    }
    v
}

const NOT_SENT: &str = "This message was not sent";

fn not_sent(b: automations::Stop) -> Item {
    Item::Blocked { target: NOT_SENT.into(), reason: b.reason, by_name: b.name, by_path: b.path }
}

pub(crate) fn stopped(c: &Chat) -> bool {
    c.live.stopped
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
    begin_when(core, chat, text, mine, |_| true);
}

/// [`begin`], unless the chat has moved on: `fits` looks and the turn is taken under one lock.
pub(crate) fn begin_when(core: &Arc<Core>, chat: &str, text: String, mine: bool, fits: impl FnOnce(&mut Chat) -> bool) {
    let took = core.chat(chat, |c| {
        if !fits(c) {
            return None;
        }
        if c.live.busy {
            // A late result must not turn into the user's words.
            if mine { c.queue.insert(0, text.clone()) } else { c.live.late.push(text.clone()) }
            return None;
        }
        (c.live.busy, c.live.stopped) = (true, false);
        (c.live.errored, c.live.asked) = (false, false);
        c.live.serial += 1;
        c.live.suggestion.clear();
        if mine {
            (c.live.begun, c.live.continued) = (true, 0);
            c.turn += 1;
            c.items.push(Item::User { text: text.clone(), turn: c.turn, at_ms: now_ms() });
            c.marks.push(Mark { turn: c.turn, files: c.files.len(), loaded: c.loaded.len(), sent: None, plan: c.told_plan });
            // One message after a rewind it can still be undone, not later.
            if let Some(old) = c.past.take_if(|p| c.turn > p.from).and_then(|p| p.conn) {
                old.close();
            }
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
            core.chat(&chat, |c| {
                c.items.push(Item::Note { text: format!("{e:#}") });
                c.live.errored = true;
            });
            over(&core, &chat, false);
        }
        core.save();
    });
}

fn start(core: &Arc<Core>, chat: &str, text: &str, mine: bool, stops: u64) -> Result<()> {
    let (project, first) = core.chat(chat, |c| (c.project.clone(), c.jcode.is_empty())).context("The chat is gone")?;
    core.refresh();
    core.start_servers(&project);
    // What the user's scripts want the model to know along with this message.
    let mut extra = vec![];
    if mine {
        if first {
            extra = automations::fire(core, &project, chat, "session.start", "", "", None);
        }
        match automations::gate(core, &project, chat, "prompt.before", "", text, None) {
            Ok(said) => extra.extend(said),
            Err(b) => {
                core.chat(chat, |c| c.items.push(not_sent(b)));
                if self::stops(core, chat) == stops {
                    over(core, chat, false);
                }
                return Ok(());
            }
        }
        extra.extend(automations::fire(core, &project, chat, "prompt.before", "", text, None));
    }
    let conn = connection(core, chat, &project)?;
    let pictures = if mine { images::load(chat, text) } else { vec![] };
    let mut body = match if mine { compose(core, chat, &project, &images::words(text), stops) } else { Ok(text.to_owned()) } {
        Ok(body) => body,
        // A command inside the skill failed: nothing of the message goes out.
        Err(b) => {
            if self::stops(core, chat) == stops {
                core.chat(chat, |c| c.items.push(not_sent(b)));
                over(core, chat, false);
            }
            return Ok(());
        }
    };
    if mine {
        let ran = core.chat(chat, |c| {
            let at = c.items.iter().rposition(|i| matches!(i, Item::User { turn, .. } if *turn == c.turn));
            at.map(|at| ran_before(&c.items, at)).unwrap_or_default()
        });
        body.insert_str(0, &ran.unwrap_or_default());
    }
    if let Some(told) = core.chat(chat, |c| c.told.clone()) {
        body.insert_str(0, &told);
    }
    // Stopped while the check, a server or jcode was starting: nothing goes out.
    if self::stops(core, chat) != stops {
        return Ok(());
    }
    let lib = core.st.lock().unwrap().lib(&project);
    let now = context::always(&lib);
    let news = core
        .chat(chat, |c| {
            let n = context::news(&c.sent, &now);
            let had = std::mem::replace(&mut c.sent, now.clone());
            if let Some(m) = c.marks.last_mut().filter(|_| n.is_some()) {
                m.sent.get_or_insert(had);
            }
            n
        })
        .flatten();
    core.with(|st| {
        for p in now.keys() {
            st.used.insert(p.clone(), now_ms());
        }
    });
    // Beside the message, not in it: it must stay findable in the history.
    // A change into or out of plan mode is told once.
    let (planning, told) = core.chat(chat, |c| (c.mode == Mode::Plan, c.told_plan)).context("The chat is gone")?;
    let line = (planning != told).then_some(if planning { PLAN_ON } else { PLAN_OFF });
    let note = news.into_iter().chain(extra).chain(line.map(str::to_owned)).collect::<Vec<_>>().join("\n\n");
    conn.send_with(&body, Some(note.as_str()).filter(|n| !n.is_empty()), &pictures)?;
    core.chat(chat, |c| {
        c.told.clear();
        c.told_plan = planning;
    });
    Ok(())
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
    let defs = tools_for(core, chat, project);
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
    adopt(core, chat, project, sid, conn.clone(), rx)?;
    Ok(conn)
}

/// From now on the chat talks to jcode over `conn`, which has the session `sid` open.
fn adopt(core: &Arc<Core>, chat: &str, project: &str, sid: String, conn: Conn, rx: mpsc::Receiver<Value>) -> Result<()> {
    conn.tools(&tools_for(core, chat, project))?;
    tune(core, chat, Some(&conn))?;
    core.chat(chat, |c| {
        c.jcode = sid;
        c.live.conn = Some(conn.clone());
    });
    let who = Caller { chat: chat.into(), project: project.into(), conn, sub: None, owed: Arc::default(), idle: Arc::default(), stops: 0, limits: None };
    let core = core.clone();
    std::thread::spawn(move || listen(&core, &who, rx));
    Ok(())
}

/// `/skill rest` and `@file` become text the model can use.
fn compose(core: &Arc<Core>, chat: &str, project: &str, text: &str, stops: u64) -> Result<String, automations::Stop> {
    let mut out = text.to_owned();
    if let Some(rest) = text.strip_prefix('/') {
        let (name, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if let Some(made) = crate::invoke::user(core, chat, name, tail.trim(), stops) {
            out = made?;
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
    Ok(out)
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
    let mut tally = crate::usage::Tally::default();
    for v in rx {
        // Kept open for undoing a rewind: the chat goes on elsewhere.
        if !core.st.lock().unwrap().chats.get(chat).is_some_and(|c| c.live.conn.as_ref().is_some_and(|now| now.same(&who.conn))) {
            continue;
        }
        tally.see(core, chat, &v);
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
                        c.live.errored = true;
                        c.items.push(Item::Note { text: s(&v, "message").into() });
                    }
                });
            }
            "turn_done" => {
                open = None;
                finished(core, &who.conn, chat);
            }
            _ => {}
        }
    }
    // jcode went away. If this connection was still the chat's, its turn cannot finish.
    let broken = core.chat(chat, |c| {
        // After a rewind it is not, and the next turn may already have begun.
        if !c.live.conn.as_ref().is_some_and(|now| now.same(&who.conn)) {
            return false;
        }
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

/// jcode is done. The checks of `turn.end` may send it on, up to five times in a row.
fn finished(core: &Arc<Core>, conn: &Conn, chat: &str) {
    let going = core.st.lock().unwrap().chats.get(chat).filter(|c| c.live.busy && !c.live.stopped && c.live.asks.is_empty()).map(|c| (c.project.clone(), c.live.stops));
    let Some((project, stops)) = going.filter(|g| automations::has_turn_gate(core, &g.0)) else { return over(core, chat, true) };
    let (core, conn, chat) = (core.clone(), conn.clone(), chat.to_owned());
    std::thread::spawn(move || {
        let after = automations::turn_end(&core, &project, &chat);
        // Stop was pressed meanwhile: it sees to the end of the turn.
        if self::stops(&core, &chat) != stops {
            return;
        }
        let note = |text: String| core.chat(&chat, |c| c.items.push(Item::Note { text }));
        match after {
            automations::After::Done => {}
            automations::After::Broken(why) => drop(note(why)),
            automations::After::GoOn { name, words } => {
                let may = core.chat(&chat, |c| {
                    c.live.continued += 1;
                    c.live.continued <= 5
                });
                if may == Some(true) {
                    note(format!("{name} sent the agent on: {}", tools::cut(&words, 1000)));
                    match conn.send(&format!("A check the user runs when you finish asks you to go on:\n{words}"), None) {
                        Ok(()) => return,
                        Err(e) => drop(note(format!("{e:#}"))),
                    }
                } else {
                    note(format!("{name} still says no after 5 tries in a row, so the turn ends here."));
                }
            }
        }
        over(&core, &chat, true);
    });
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
        // What waited in the queue goes first; the goal is judged after the turn that leaves nothing.
        crate::goal::after_turn(core, chat);
        crate::suggest::after_turn(core, chat);
    }
}

pub fn stop(core: &Arc<Core>, chat: &str) {
    let Some((conn, jobs, subs)) = core.chat(chat, |c| {
        c.live.stopped = true;
        c.live.stops += 1;
        c.queue.clear();
        c.live.late.clear();
        if c.goal.take().is_some() {
            c.items.push(Item::Note { text: "Goal stopped".into() });
        }
        if c.repeat.take().is_some() {
            c.items.push(Item::Note { text: "Loop stopped".into() });
        }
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

pub fn subagent(core: &Arc<Core>, parent: &Caller, row: u64, task: &str, kind: Option<crate::agents::Kind>) -> Result<String> {
    let (conn, rx) = core.open_engine()?;
    let mut lib = core.st.lock().unwrap().lib(&parent.project);
    let (prompt, model, limits) = match kind {
        Some(k) => (format!("\n\n{}", k.prompt), k.model, Some(Arc::new(k.limits))),
        None => Default::default(),
    };
    // The style is for what the user reads; a helper reports to the agent.
    lib.style = None;
    let may = |name: &str| limits.as_ref().is_none_or(|l| l.permits(name));
    if !may("skill") {
        lib.items.retain(|i| !i.skill);
    }
    let system = context::system(&lib, &parent.project) + "\nYou are a helper working for another agent. Do the task and answer with the result only." + &prompt;
    let sid = conn.create(&system)?;
    let _errand = crate::manage::Errand::new(core, Some(&parent.chat), &sid, &conn);
    let mut defs = tools::all(core, &parent.project, false);
    defs.retain(|t| may(t["name"].as_str().unwrap_or("")));
    conn.configure(&defs, may("websearch"))?;
    tune(core, &parent.chat, Some(&conn))?;
    other_model(core, &parent.chat, &conn, &model)?;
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
        limits,
    };
    conn.send(task, None)?;
    let (mut text, mut id) = (String::new(), String::new());
    let other = {
        let st = core.st.lock().unwrap();
        st.chats.get(&who.chat).and_then(|c| crate::agents::model_for(&st.conn.models, &model, &c.model))
    };
    let mut tally = crate::usage::Tally::of(other);
    for v in rx {
        tally.see(core, &who.chat, &v);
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

/// A kind of agent may ask for another model than the chat's.
fn other_model(core: &Core, chat: &str, conn: &Conn, wanted: &str) -> Result<()> {
    let Some((model, effort, anthropic)) = core.with_quiet(|st| {
        let c = st.chats.get(chat)?;
        let model = crate::agents::model_for(&st.conn.models, wanted, &c.model)?;
        let takes = st.model(&model).is_some_and(|m| !m.efforts.is_empty());
        let effort = takes.then(|| st.fit(&model, &c.effort));
        Some((model, effort, crate::engine::is_anthropic(&st.conn.endpoint)))
    }) else {
        return Ok(());
    };
    conn.model(&model)?;
    if let Some(e) = effort {
        conn.effort(&model, &e, anthropic)?;
    }
    Ok(())
}

/// A copy of the chat's jcode session as it is now, also in the middle of a turn. `None`: the
/// chat has none yet.
pub(crate) fn copy_session(core: &Arc<Core>, chat: &str) -> Result<Option<String>> {
    let gone = "The chat is gone";
    for _ in 0..50 {
        let (sid, conn) = core.chat(chat, |c| (c.jcode.clone(), c.live.conn.clone())).context(gone)?;
        if sid.is_empty() {
            return Ok(None);
        }
        if let Some(conn) = conn {
            return conn.fork().map(Some);
        }
        // No connection: open the chat's own, and hold it so that no turn opens a second one.
        if let Ok(project) = hold(core, chat, |c| Some(c.project.clone())) {
            let r = connection(core, chat, &project).and_then(|c| c.fork());
            release(core, chat);
            return r.map(Some);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!("The chat is busy. Ask again in a moment.")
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
    let r = connection(core, chat, &project).and_then(|c| {
        automations::fire(core, &project, chat, "compact.before", "", "", None);
        c.compact()
    });
    if r.is_ok() {
        automations::fire(core, &project, chat, "compact.after", "", "", None);
    }
    core.chat(chat, |c| {
        c.live.compacting = false;
        // Rules and skills sent as messages are summed up now: send them again when needed.
        c.loaded.clear();
        // The summary may have lost that plan mode is on.
        c.told_plan &= c.mode != Mode::Plan;
        c.marks.iter_mut().for_each(|m| m.loaded = 0);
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

// ── going back ───────────────────────────────────────────────────────────────

/// Keep the chat still while its history changes: nothing else may start meanwhile.
fn hold<R>(core: &Core, chat: &str, f: impl FnOnce(&mut Chat) -> Option<R>) -> Result<R> {
    core.chat(chat, |c| {
        if c.live.busy || c.live.compacting || !c.live.asks.is_empty() {
            bail!("This works when the turn is over");
        }
        let r = f(c).context("There is nothing to go back to")?;
        c.live.busy = true;
        Ok(r)
    })
    .context("The chat is gone")?
}

/// The end of [`hold`]. What was sent meanwhile waits in the queue.
fn release(core: &Arc<Core>, chat: &str) {
    core.chat(chat, |c| c.live.busy = false);
    flush(core, chat);
}

/// The end of the retold part of a message, see [`retell`].
const TOLD: &str = "\n</conversation>\n\n";

/// Where in jcode's history the message `said[at]` stands. `said` are the user's messages, `rows`
/// also has messages Lumen sent, and may lack some that never went out. `None` when it is not
/// there or could be one of several: then it must not be guessed.
fn place(rows: &[(bool, String)], said: &[&str], at: usize) -> Option<usize> {
    let same = |r: &(bool, String), t: &str| {
        let sent = r.1.rsplit_once(TOLD).map_or(&r.1[..], |x| x.1);
        let sent = sent.rsplit_once(RAN).map_or(sent, |x| x.1).trim();
        let skill = || t.strip_prefix('/').is_some_and(|s| sent.starts_with(&format!("Skill {}, ", s.split_whitespace().next().unwrap_or(""))));
        r.0 && (sent == t || sent.strip_prefix(t).is_some_and(|x| x.starts_with("\n\n<file ")) || skill())
    };
    let (mut first, mut from) = (None, 0);
    for (i, t) in said.iter().enumerate().take(at + 1) {
        if let Some(j) = (from..rows.len()).find(|j| same(&rows[*j], t)) {
            from = j + 1;
            first = (i == at).then_some(j);
        }
    }
    let (mut last, mut to) = (None, rows.len());
    for (i, t) in said.iter().enumerate().skip(at).rev() {
        if let Some(j) = (0..to).rev().find(|j| same(&rows[*j], t)) {
            to = j;
            last = (i == at).then_some(j);
        }
    }
    first.filter(|_| first == last)
}

/// The conversation as text, for a jcode session that starts in the middle of it.
fn retell(items: &[Item], window: u32) -> String {
    let most = if window == 0 { 200_000 } else { (window as usize * 2).min(400_000) };
    let (mut parts, mut n) = (vec![], 0);
    for i in items.iter().rev() {
        let t = match i {
            Item::User { text, .. } => format!("User: {text}"),
            Item::Text { text } => format!("Assistant: {text}"),
            Item::Tool { verb, target, count, .. } => format!("[{}]", format!("{verb} {target} {count}").trim()),
            Item::Plan { text } => format!("Assistant's plan:\n{text}"),
            Item::Question { text, options, .. } => {
                format!("Assistant asked: {text} ({})", options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>().join(", "))
            }
            _ => continue,
        };
        n += t.len();
        if n > most {
            parts.push("(The beginning is left out.)".into());
            break;
        }
        parts.push(t);
    }
    parts.reverse();
    format!("<conversation>\nThis was said before:\n\n{}{TOLD}", parts.join("\n\n"))
}

/// Where a chat goes on: a jcode session, or what a new one has to be told.
#[derive(Default)]
struct Start {
    sid: String,
    told: String,
    /// The session is open here already. jcode loses messages, and even what was just taken back,
    /// when a session is left and opened again at once.
    conn: Option<(Conn, mpsc::Receiver<Value>)>,
}

/// The chat before its row `n`, in a session of its own. The chat's session stays as it is.
fn before(core: &Arc<Core>, chat: &str, project: &str, n: usize) -> Result<Start> {
    let (items, sid, window) = core
        .with(|st| {
            let c = st.chats.get(chat)?;
            Some((c.items.clone(), c.jcode.clone(), st.model(&c.model).map_or(0, |m| m.context)))
        })
        .context("The chat is gone")?;
    if !items[..n].iter().any(|i| matches!(i, Item::User { .. } | Item::Text { .. })) {
        return Ok(Default::default());
    }
    if !sid.is_empty() {
        let conn = connection(core, chat, project)?;
        let (summed, rows) = conn.history()?;
        // Messages a check held back never went to the model.
        let out = |i: usize| !matches!(items.get(i + 1), Some(Item::Blocked { target, .. }) if target == NOT_SENT);
        let said: Vec<(usize, &str)> = items
            .iter()
            .enumerate()
            .filter_map(|(i, x)| match x {
                Item::User { text, .. } if out(i) => Some((i, text.as_str())),
                _ => None,
            })
            .collect();
        // As they went out: without the lines that name pictures.
        let sent: Vec<String> = said.iter().map(|s| images::words(s.1)).collect();
        let texts: Vec<&str> = sent.iter().map(String::as_str).collect();
        let Some(at) = said.iter().position(|s| s.0 >= n) else { return Ok(Start { sid: conn.fork()?, ..Default::default() }) };
        if let Some(keep) = place(&rows, &texts, at).filter(|k| *k > 0 && *k >= summed) {
            let sid = conn.fork()?;
            let (copy, events) = core.open_engine()?;
            copy.attach(&sid)?;
            copy.rewind(keep)?;
            // Trust, but check: a message that was taken back must not come back.
            if copy.history().is_ok_and(|(_, left)| left == rows[..keep]) {
                return Ok(Start { sid, conn: Some((copy, events)), ..Default::default() });
            }
            copy.close();
        }
    }
    Ok(Start { told: retell(&items[..n], window), ..Default::default() })
}

/// Drop the row `n`, which began the turn `from`, and everything after it. `fresh`: the model starts anew.
fn trim(c: &mut Chat, n: usize, from: u32, fresh: bool) {
    c.items.truncate(n);
    c.turn = from.saturating_sub(1);
    c.goal.take_if(|g| g.since >= from);
    c.repeat.take_if(|r| r.since >= from);
    c.context.retain(|s| s.label.strip_prefix("Turn ").and_then(|l| l.split(':').next()?.parse::<u32>().ok()).is_none_or(|t| t < from));
    c.turn_label = c.context.first().map(|s| s.label.clone()).unwrap_or_default();
    c.told_plan = !fresh && c.marks.iter().find(|m| m.turn >= from).is_some_and(|m| m.plan);
    if fresh {
        (c.files, c.loaded, c.marks) = Default::default();
    } else if let Some(i) = c.marks.iter().position(|m| m.turn >= from) {
        let gone = c.marks.split_off(i);
        c.files.truncate(gone[0].files);
        c.loaded.truncate(gone[0].loaded);
        if let Some(had) = gone.into_iter().find_map(|m| m.sent) {
            c.sent = had;
        }
    } else {
        // Not known what it had by then: rules and skills are sent again when needed.
        c.loaded.clear();
    }
    if n == 0 && !c.renamed {
        c.title.clear();
    }
}

/// The turn a message began. Without a number no edit counts as made after it.
fn turn_of(c: &Chat, n: usize) -> Option<u32> {
    match c.items.get(n)? {
        Item::User { turn: 0, .. } => Some(c.turn + 1),
        Item::User { turn, .. } => Some(*turn),
        _ => None,
    }
}

/// Take back the message in row `n` and all that followed. With `text` that is said instead.
pub fn rewind(core: &Arc<Core>, chat: &str, n: usize, files: bool, text: Option<String>) -> Result<()> {
    let (project, from, edits) = hold(core, chat, |c| Some((c.project.clone(), turn_of(c, n)?, c.edits.clone())))?;
    let new = before(core, chat, &project, n).inspect_err(|_| release(core, chat))?;
    let (put, left) = if files { crate::core::put_back(&project, &edits, None, from) } else { Default::default() };
    let jobs = core.chat(chat, |c| {
        let gone = c.items[n..].iter().filter(|i| matches!(i, Item::User { .. })).count();
        let count = |n: usize, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
        let mut note = format!("{} taken back", count(gone, "message"));
        if !put.is_empty() {
            note += &format!(", {} put back", count(put.len(), "file"));
        }
        if !left.is_empty() {
            note += &format!(". {}", crate::core::left_alone(&left));
        }
        let was = Past {
            conn: c.live.conn.take(),
            note,
            from,
            put: put.clone(),
            title: c.title.clone(),
            items: c.items.clone(),
            jcode: std::mem::replace(&mut c.jcode, new.sid.clone()),
            told: std::mem::replace(&mut c.told, new.told),
            turn: c.turn,
            turn_label: c.turn_label.clone(),
            edits: c.edits.clone(),
            files: c.files.clone(),
            loaded: c.loaded.clone(),
            sent: c.sent.clone(),
            marks: c.marks.clone(),
            context: c.context.clone(),
            told_plan: c.told_plan,
        };
        if let Some(older) = c.past.replace(Box::new(was)).and_then(|p| p.conn) {
            older.close();
        }
        trim(c, n, from, new.sid.is_empty());
        // Edits that stay belong to the turns that are left.
        c.edits.retain(|e| e.turn < from || !put.iter().any(|p| p.path == e.path));
        c.edits.iter_mut().for_each(|e| e.turn = e.turn.min(c.turn));
        leave(c)
    });
    jobs.iter().flatten().for_each(|j| tools::kill(j));
    if let Some((conn, events)) = new.conn {
        settle_in(core, chat, &project, new.sid, conn, events);
    }
    core.refresh();
    // The new text goes before anything that was sent meanwhile.
    if let Some(t) = text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()) {
        let t = images::keep(core, chat, &t, &[]).unwrap_or(t);
        core.chat(chat, |c| c.queue.insert(0, t));
    }
    release(core, chat);
    core.save();
    Ok(())
}

pub fn undo_rewind(core: &Arc<Core>, chat: &str) -> Result<()> {
    let (project, past, edits) = hold(core, chat, |c| Some((c.project.clone(), c.past.take()?, c.edits.clone())))?;
    // First without what came after the rewind, then as it was before it.
    let (_, mut left) = crate::core::put_back(&project, &edits, None, past.from);
    for p in &past.put {
        if !crate::core::swap(&project, &p.path, p.now.as_deref(), Some(&p.was)) {
            left.push(crate::core::rel(&project, &p.path));
        }
    }
    let old = core.chat(chat, |c| {
        let p = *past;
        let left = std::mem::replace(&mut c.live.conn, p.conn);
        (c.title, c.items, c.jcode, c.told) = (p.title, p.items, p.jcode, p.told);
        (c.turn, c.turn_label, c.edits, c.context) = (p.turn, p.turn_label, p.edits, p.context);
        (c.files, c.loaded, c.sent, c.marks) = (p.files, p.loaded, p.sent, p.marks);
        c.told_plan = p.told_plan;
        (left, leave(c))
    });
    if let Some((conn, jobs)) = old {
        jobs.iter().for_each(|j| tools::kill(j));
        conn.inspect(Conn::close);
    }
    // The model may have been changed meanwhile. If jcode is not there, the next message sees to it.
    let _ = tune(core, chat, None);
    core.refresh();
    release(core, chat);
    core.save();
    left.sort();
    left.dedup();
    if !left.is_empty() {
        bail!("{}", crate::core::left_alone(&left));
    }
    Ok(())
}

/// What still runs for the turns that are gone ends, like with Stop.
fn leave(c: &mut Chat) -> Vec<Arc<crate::core::Job>> {
    c.live.stops += 1;
    c.live.late.clear();
    c.status = Status::Idle;
    c.live.jobs.values().cloned().collect()
}

/// Go on over a connection that is open already. If that fails, the next message opens its own.
fn settle_in(core: &Arc<Core>, chat: &str, project: &str, sid: String, conn: Conn, events: mpsc::Receiver<Value>) {
    if adopt(core, chat, project, sid, conn.clone(), events).is_err() {
        conn.close();
    }
}

/// A new chat with the same history, or with what came before the row `n`. Files stay as they are.
pub fn branch(core: &Arc<Core>, chat: &str, n: Option<usize>) -> Result<String> {
    let (project, from) = hold(core, chat, |c| {
        let from = match n {
            Some(n) => turn_of(c, n)?,
            None => c.turn + 1,
        };
        (!c.items.is_empty()).then(|| (c.project.clone(), from))
    })?;
    let r = match n {
        Some(n) => before(core, chat, &project, n),
        // Rewound and not sent anything since: there is no session to copy yet.
        None => match core.chat(chat, |c| (c.jcode.is_empty(), c.told.clone())) {
            Some((true, told)) => Ok(Start { told, ..Default::default() }),
            _ => connection(core, chat, &project).and_then(|c| c.fork()).map(|sid| Start { sid, ..Default::default() }),
        },
    };
    if r.is_err() {
        release(core, chat);
    }
    let start = r?;
    let new = create(core, New { project: project.clone(), title: String::new(), mode: Mode::AskFirst, from_auto: false, on_permission: String::new() });
    images::copy(chat, &new);
    core.with(|st| {
        let c = st.chats.get(chat)?;
        let mut copy = Chat {
            id: new.clone(),
            title: format!("{} · branch", c.title),
            project: c.project.clone(),
            mode: c.mode,
            model: c.model.clone(),
            effort: c.effort.clone(),
            items: c.items.clone(),
            jcode: start.sid.clone(),
            told: start.told,
            turn: c.turn,
            turn_label: c.turn_label.clone(),
            files: c.files.clone(),
            loaded: c.loaded.clone(),
            sent: c.sent.clone(),
            marks: c.marks.clone(),
            context: c.context.clone(),
            told_plan: c.told_plan,
            updated_ms: now_ms(),
            ..Default::default()
        };
        if let Some(n) = n {
            let fresh = copy.jcode.is_empty();
            trim(&mut copy, n, from, fresh);
        }
        copy.items.retain(|i| !matches!(i, Item::Ask { state: AskState::Pending, .. }));
        copy.live.dirty = true;
        st.chats.insert(new.clone(), copy);
        Some(())
    });
    if let Some((conn, events)) = start.conn {
        settle_in(core, &new, &project, start.sid, conn, events);
    }
    release(core, chat);
    core.save();
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(t: &[&str]) -> Vec<(bool, String)> {
        // "> …" is the user's.
        t.iter().map(|t| (t.starts_with("> "), t.trim_start_matches("> ").to_owned())).collect()
    }

    #[test]
    fn a_message_is_found_in_the_history_or_not_at_all() {
        let h = rows(&["> one", "a", "> Skill notes, from ~/x\nbody", "b", "> Result of the earlier call (ls):\none", "c", "> look @a.rs\n\n<file path=\"a.rs\">\nx\n</file>", "d", "> one", "e"]);
        let said = ["one", "/notes for me", "look @a.rs", "one"];
        assert_eq!([0, 1, 2, 3].map(|i| place(&h, &said, i)), [Some(0), Some(2), Some(6), Some(8)]);
        // The same words twice, but only one of them went out: which one cannot be told.
        assert_eq!(place(&rows(&["> ok", "a"]), &["ok", "ok"], 1), None);
        assert_eq!(place(&h, &["one", "never sent"], 1), None);
        // "one more" is another message than "one".
        assert_eq!(place(&rows(&["> one more", "a", "> one", "b"]), &["one more", "one"], 1), Some(2));
    }

    #[test]
    fn the_users_own_commands_go_with_the_next_message_once() {
        let user = || Item::User { text: "u".into(), turn: 1, at_ms: 0 };
        let ran = |line: &str| Item::Tool { id: 1, verb: "Ran".into(), target: line.into(), count: String::new(), tag: BY_USER.into(), state: RunState::Done, started_ms: 0, took_ms: 0, detail: Detail::Text { text: format!("out of {line}") }, job: None };
        let held = Item::Blocked { target: NOT_SENT.into(), reason: String::new(), by_name: String::new(), by_path: String::new() };
        let items = [ran("a"), user(), ran("b"), user(), held, ran("c"), user()];
        let got = ran_before(&items, 6);
        // "b" went with a message that was held back, so it goes again.
        assert!(got.contains("$ b\nout of b\n\n$ c") && !got.contains("$ a") && got.ends_with(RAN), "{got}");
        assert_eq!(ran_before(&items, 1).matches("$ ").count(), 1);
        assert!(ran_before(&[user(), user()], 1).is_empty());
        assert_eq!(place(&[(true, got + "next")], &["next"], 0), Some(0));
    }

    #[test]
    fn a_retold_beginning_is_not_part_of_the_message() {
        let user = |t: &str| Item::User { text: t.into(), turn: 1, at_ms: 0 };
        let t = retell(&[user("first"), Item::Text { text: "answer".into() }, Item::Note { text: "hidden".into() }], 0);
        assert!(t.contains("User: first\n\nAssistant: answer") && !t.contains("hidden"), "{t}");
        assert_eq!(place(&[(true, t + "next"), (false, "b".into())], &["first", "next"], 1), Some(0));
        let long = retell(&[user(&"a".repeat(3000)), user("end")], 1000);
        assert!(long.contains("left out") && long.contains("User: end") && !long.contains("aaa"), "{long}");
    }

    #[test]
    fn a_trimmed_chat_knows_what_the_model_had() {
        let used = |n: &str| crate::core::Used { name: n.into(), ..Default::default() };
        let shot = |n: u32| CtxSnapshot { label: format!("Turn {n}: x"), ..Default::default() };
        let mut c = Chat {
            title: "T".into(),
            items: (1..=3).flat_map(|turn| [Item::User { text: "q".into(), turn, at_ms: 0 }, Item::Text { text: "a".into() }]).collect(),
            turn: 3,
            context: vec![shot(3), shot(2), shot(1)],
            files: vec![used("a"), used("b")],
            loaded: vec![used("r")],
            sent: [("p".to_owned(), "new".to_owned())].into(),
            marks: vec![
                Mark { turn: 1, ..Default::default() },
                Mark { turn: 2, files: 1, loaded: 0, sent: None, plan: true },
                Mark { turn: 3, files: 2, loaded: 1, sent: Some([("p".to_owned(), "old".to_owned())].into()), plan: false },
            ],
            ..Default::default()
        };
        assert_eq!((turn_of(&c, 2), turn_of(&c, 3)), (Some(2), None));
        trim(&mut c, 2, 2, false);
        assert_eq!((c.items.len(), c.turn, c.turn_label.as_str(), c.context.len()), (2, 1, "Turn 1: x", 1));
        assert_eq!((c.files.len(), c.loaded.len(), c.marks.len(), c.sent["p"].as_str()), (1, 0, 1, "old"));
        assert!(c.told_plan, "what the model had been told by then");
        trim(&mut c, 0, 1, true);
        assert_eq!((c.title.as_str(), c.turn, c.files.len(), c.marks.len()), ("", 0, 0, 0));
    }
}

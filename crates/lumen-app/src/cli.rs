//! The terminal side: `run`, `doctor`, `stop`, `help`.

use std::io::{BufRead, IsTerminal, Read, Write};

use lumen_proto::{client, *};

const HELP: &str = "lumen                 open the window
lumen --demo          the same with a sample project and a scripted model
lumen run \"…\"         ask in the current folder and print the answer; text on standard
                      input goes after the question: git diff | lumen run \"review this\"
      --continue      go on in the latest chat of this folder
      --resume CHAT   go on in a chat, by its id or title
      --model MODEL   the model of the chat
      --effort LEVEL  its effort: default, low, medium, high, …
      --mode MODE     ask-first, work-in-folder, run-on-its-own or plan
      --output-format text|json
                      json: one object with the answer, at the end
      --json          print events as JSON lines; questions are answered with no
lumen chats           list the chats of this folder (--all: of every folder)
lumen doctor          check jcode, the sandbox and the model connection
lumen stop            stop the background process";

/// `None`: no command, open the window.
pub fn main(args: &[String], demo: bool) -> Option<i32> {
    let r = match args.first().map(String::as_str) {
        None => return None,
        Some("run") => run(&args[1..], demo),
        Some("chats") => chats(&args[1..], demo),
        Some("doctor") => doctor(demo),
        Some("stop") => stop(),
        Some("help" | "--help" | "-h") => {
            println!("{HELP}");
            Ok(0)
        }
        Some(x) => {
            eprintln!("lumen: there is no command {x}\n\n{HELP}");
            Ok(2)
        }
    };
    Some(r.unwrap_or_else(|e| {
        eprintln!("lumen: {e:#}");
        1
    }))
}

#[derive(Debug, Default)]
struct Ask {
    /// `--json`: the rows as they come.
    events: bool,
    /// `--output-format json`: the answer as one object.
    whole: bool,
    mode: Option<Mode>,
    model: Option<String>,
    effort: Option<String>,
    latest: bool,
    resume: Option<String>,
    words: String,
}

fn asked(args: &[String]) -> anyhow::Result<Ask> {
    let (mut a, mut words) = (Ask::default(), vec![]);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| anyhow::anyhow!("{arg} needs a value"));
        match arg.as_str() {
            "--json" => a.events = true,
            "--continue" => a.latest = true,
            "--resume" => a.resume = Some(value()?),
            "--model" => a.model = Some(value()?),
            "--effort" => a.effort = Some(value()?).map(|e| if e == "default" { String::new() } else { e }),
            "--output-format" => match value()?.as_str() {
                "text" => a.whole = false,
                "json" => a.whole = true,
                other => anyhow::bail!("the output format is text or json, not {other}"),
            },
            "--mode" => {
                let m = value()?;
                a.mode = Some(Mode::from_key(&m).ok_or_else(|| anyhow::anyhow!("there is no mode {m}"))?);
            }
            _ => words.push(arg.as_str()),
        }
    }
    anyhow::ensure!(!(a.latest && a.resume.is_some()), "--continue or --resume, not both");
    a.words = words.join(" ");
    Ok(a)
}

/// The question, and after it what was piped in.
fn question(words: &str, piped: &str) -> String {
    let parts = [words.trim(), piped.trim_end()];
    parts.into_iter().filter(|p| !p.trim().is_empty()).collect::<Vec<_>>().join("\n\n")
}

/// The chat meant by `--resume`, or the latest of this folder for `--continue`.
fn find_chat<'a>(all: &'a [SessionMeta], here: Option<&str>, by: Option<&str>) -> anyhow::Result<&'a SessionMeta> {
    let local = |c: &&SessionMeta| here.is_none_or(|h| c.project == h);
    let Some(by) = by else {
        let latest = all.iter().filter(local).filter(|c| !c.archived).max_by_key(|c| c.updated_ms);
        return latest.ok_or_else(|| anyhow::anyhow!("there is no chat in this folder yet"));
    };
    if let Some(c) = all.iter().find(|c| c.id == by) {
        return Ok(c);
    }
    let q = by.to_lowercase();
    // Chats of this folder first, then the others.
    for near in [true, false] {
        for exact in [true, false] {
            let fits = |c: &&SessionMeta| if exact { c.title.to_lowercase() == q } else { c.title.to_lowercase().contains(&q) };
            let found: Vec<&SessionMeta> = all.iter().filter(|c| !near || local(c)).filter(fits).collect();
            match found[..] {
                [one] => return Ok(one),
                [] => {}
                _ => anyhow::bail!("more than one chat is called like \"{by}\": use its id, see lumen chats"),
            }
        }
    }
    anyhow::bail!("there is no chat \"{by}\", see lumen chats")
}

fn here(demo: bool) -> anyhow::Result<Option<String>> {
    Ok(if demo { None } else { Some(std::env::current_dir()?.canonicalize()?.display().to_string()) })
}

fn run(args: &[String], demo: bool) -> anyhow::Result<i32> {
    let a = asked(args)?;
    let mut piped = vec![];
    if !std::io::stdin().is_terminal() {
        std::io::stdin().lock().take(10_000_000).read_to_end(&mut piped)?;
    }
    let text = question(&a.words, &String::from_utf8_lossy(&piped));
    anyhow::ensure!(!text.is_empty(), "say what to do: lumen run \"…\"");
    let (mut tx, mut rx) = client::connect_or_start(demo)?;
    let here = here(demo)?;
    if let Some(h) = &here {
        tx.send(&Request::OpenProject { path: h.clone() })?;
    }
    let (events, whole) = (a.events, a.whole);
    let ask = std::io::stdin().is_terminal() && std::io::stderr().is_terminal() && !events && !whole;
    // The chat to speak in: not chosen yet, being opened (`None`: a new one), spoken in.
    let (mut chosen, mut id): (Option<Option<String>>, String) = (None, String::new());
    let (mut before, mut shown, mut printed, mut answered) = (0, 0, 0, vec![]);
    while let Some(f) = rx.next() {
        let s = match f {
            Frame::Error { message } => anyhow::bail!("{message}"),
            Frame::State { state } => state,
            _ => continue,
        };
        let Some(wanted) = &chosen else {
            if !here.as_ref().is_none_or(|h| s.project == *h) || matches!(s.connection.state, ConnState::Checking) {
                continue;
            }
            anyhow::ensure!(!s.connection.models.is_empty(), "no model is connected. Open the window once: lumen");
            let old = match (a.latest, a.resume.as_deref()) {
                (false, None) => None,
                (_, by) => Some(find_chat(&s.sessions, here.as_deref(), by)?),
            };
            if let Some(m) = &a.model {
                anyhow::ensure!(s.connection.models.iter().any(|x| x.id == *m), "there is no model {m} at this address");
            }
            if let Some(e) = a.effort.as_deref().filter(|e| !e.is_empty()) {
                // Of the model asked for; else of the chat's, which the daemon knows better.
                let model = a.model.clone().unwrap_or_else(|| s.connection.model.clone());
                let takes = s.connection.models.iter().filter(|x| old.is_some() && a.model.is_none() || x.id == model).any(|x| x.efforts.iter().any(|y| y == e));
                anyhow::ensure!(takes, "the model does not take the effort {e}");
            }
            match old {
                Some(c) => {
                    anyhow::ensure!(!matches!(c.status, Status::Working | Status::Waiting), "that chat is busy");
                    let session = c.id.clone();
                    tx.send(&Request::OpenSession { session: session.clone() })?;
                    if let Some(mode) = a.mode {
                        tx.send(&Request::SetMode { session: Some(session.clone()), mode })?;
                    }
                    if let Some(model) = a.model.clone() {
                        tx.send(&Request::SetModel { session: Some(session.clone()), model })?;
                    }
                    if let Some(effort) = a.effort.clone() {
                        tx.send(&Request::SetEffort { session: Some(session.clone()), effort })?;
                    }
                    chosen = Some(Some(session));
                }
                None => {
                    tx.send(&Request::NewChat { mode: a.mode, model: a.model.clone(), effort: a.effort.clone() })?;
                    chosen = Some(None);
                }
            }
            continue;
        };
        if id.is_empty() {
            let Some(c) = s.session.as_ref().filter(|c| !c.id.is_empty() && wanted.as_ref().is_none_or(|w| c.id == *w)) else { continue };
            id = c.id.clone();
            (before, shown) = (c.items.len(), c.items.len());
            for (name, _, why) in &c.guards_off {
                eprintln!("  {name} is not active. {why}");
            }
            tx.send(&Request::Send { session: Some(id.clone()), text: text.clone(), now: false })?;
            continue;
        }
        let Some(c) = s.session.as_ref().filter(|c| c.id == id) else { continue };
        let busy = c.status == Status::Working || c.status == Status::Waiting;
        for (n, i) in c.items.iter().enumerate().skip(shown) {
            // The last item may still grow: words are printed as they come, rows when they end.
            let last = n + 1 == c.items.len() && busy;
            match i {
                _ if events => {
                    if last {
                        break;
                    }
                    println!("{}", serde_json::to_string(i)?);
                }
                Item::Text { .. } if whole => {
                    if last {
                        break;
                    }
                }
                Item::Text { text } => {
                    print!("{}", text.get(printed..).unwrap_or(""));
                    std::io::stdout().flush()?;
                    printed = text.len();
                    if last {
                        break;
                    }
                    println!();
                    printed = 0;
                }
                Item::Tool { state: RunState::Running, .. } if last => break,
                Item::Tool { verb, target, count, took_ms, state, .. } => {
                    let end = if *state == RunState::Failed { ", failed" } else { "" };
                    eprintln!("  {verb} {target} {count} · {}{end}", took(*took_ms));
                }
                Item::Blocked { target, reason, by_name, .. } => eprintln!("  Blocked {target}: {reason} {by_name}"),
                Item::Note { text } => eprintln!("  {text}"),
                // In the one object at the end.
                Item::Plan { .. } | Item::Question { .. } if whole => {}
                Item::Plan { text } => println!("{text}"),
                Item::Question { text, options, .. } => {
                    println!("{text}");
                    options.iter().for_each(|o| println!("- {}", o.label));
                }
                Item::Ask { state: AskState::Pending, .. } => break,
                _ => {}
            }
            shown = n + 1;
        }
        for i in &c.items {
            let Item::Ask { id: q, title, body, why, warning, always, state: AskState::Pending, .. } = i else { continue };
            if answered.contains(q) {
                continue;
            }
            answered.push(*q);
            let answer = if ask {
                eprintln!("\n{title}\n  {}\n{why} {warning}", body.replace('\n', "\n  "));
                eprint!("[y] yes{}  [n] no: ", if always.is_empty() { String::new() } else { format!("  [a] {}", always.to_lowercase()) });
                let mut l = String::new();
                std::io::stdin().lock().read_line(&mut l)?;
                match l.trim() {
                    "y" | "yes" => Answer::Allow,
                    "a" if !always.is_empty() => Answer::Always,
                    _ => Answer::Deny,
                }
            } else {
                eprintln!("  Not allowed without a terminal: {title}");
                Answer::Deny
            };
            tx.send(&Request::Answer { session: id.clone(), ask: *q, answer })?;
        }
        let new = c.items.get(before..).unwrap_or_default();
        let started = new.iter().any(|i| matches!(i, Item::User { .. }));
        let jobs = c.items.iter().any(|i| matches!(i, Item::Tool { state: RunState::Running, .. }));
        if started && !busy && !jobs && shown == c.items.len() {
            let failed = matches!(c.items.last(), Some(Item::Note { .. }));
            if whole {
                let result = new.iter().rev().find_map(|i| if let Item::Text { text } | Item::Plan { text } = i { Some(text.as_str()) } else { None }).unwrap_or("");
                println!("{}", serde_json::json!({ "type": "result", "session_id": id, "is_error": failed, "result": result }));
            }
            return Ok(failed as i32);
        }
    }
    anyhow::bail!("lumend went away")
}

fn chats(args: &[String], demo: bool) -> anyhow::Result<i32> {
    let all = args.iter().any(|a| a == "--all");
    let here = if all { None } else { here(demo)? };
    let (_tx, mut rx) = client::connect_or_start(demo)?;
    while let Some(f) = rx.next() {
        let Frame::State { state: s } = f else { continue };
        let mut list: Vec<&SessionMeta> = s.sessions.iter().filter(|c| !c.archived && here.as_ref().is_none_or(|h| c.project == *h)).collect();
        list.sort_by_key(|c| std::cmp::Reverse(c.updated_ms));
        for c in list {
            let folder = if all || demo { format!("  {}", paths::tilde(&c.project)) } else { String::new() };
            println!("{}  {:<10}  {}{folder}", c.id, ago(c.updated_ms), if c.title.is_empty() { "New chat" } else { &c.title });
        }
        return Ok(0);
    }
    anyhow::bail!("lumend went away")
}

fn doctor(demo: bool) -> anyhow::Result<i32> {
    let (_tx, mut rx) = client::connect_or_start(demo)?;
    let mut bad = 0;
    let mut say = |ok: bool, what: &str, more: String| {
        println!("{}  {what}{}", if ok { "ok  " } else { "FAIL" }, if more.is_empty() { more } else { format!(": {more}") });
        bad += !ok as i32;
    };
    let version = std::process::Command::new(std::env::var_os("LUMEN_JCODE").unwrap_or("jcode".into())).arg("--version").output();
    match version {
        Ok(o) => say(true, "jcode", String::from_utf8_lossy(&o.stdout).trim().to_owned()),
        Err(e) => say(false, "jcode", e.to_string()),
    }
    while let Some(f) = rx.next() {
        let Frame::State { state: s } = f else { continue };
        if s.connection.state == ConnState::Checking {
            continue;
        }
        say(s.sandbox.ok, "sandbox", s.sandbox.detail.clone());
        match &s.connection.state {
            ConnState::Connected { models } => say(true, "model", format!("{} at {}, {models} available", s.connection.model, s.connection.endpoint)),
            ConnState::None => say(false, "model", "not connected yet, open the window: lumen".into()),
            ConnState::Rejected => say(false, "model", "the key was not accepted".into()),
            ConnState::Unreachable { detail } | ConnState::EngineFailed { detail } => say(false, "model", detail.clone()),
            ConnState::Checking => {}
        }
        for p in &s.projects {
            say(true, "folder", format!("{} ({:?})", paths::tilde(&p.path), p.trust).to_lowercase());
        }
        break;
    }
    Ok((bad > 0) as i32)
}

fn stop() -> anyhow::Result<i32> {
    match client::connect(&paths::socket()) {
        Err(_) => println!("lumend is not running"),
        Ok((mut tx, mut rx)) => {
            tx.send(&Request::Quit)?;
            while rx.next().is_some() {}
            println!("Stopped");
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_and_piped_text() {
        let words = |a: &[&str]| asked(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let a = words(&["--resume", "the one", "review", "this", "--effort", "default"]).unwrap();
        assert_eq!((a.words.as_str(), a.resume.as_deref(), a.effort.as_deref()), ("review this", Some("the one"), Some("")));
        assert!(words(&["--model"]).is_err() && words(&["--continue", "--resume", "x"]).is_err());
        assert_eq!(question("review this", "diff\n"), "review this\n\ndiff");
        assert_eq!((question("", " x\n"), question("q", "\n")), (" x".into(), "q".into()));
    }

    #[test]
    fn a_chat_is_found_by_id_title_or_as_the_latest() {
        let c = |id: &str, title: &str, project: &str, at| SessionMeta { id: id.into(), title: title.into(), project: project.into(), updated_ms: at, ..Default::default() };
        let all = [c("1", "Fix the login", "p", 5), c("2", "Fix the logout", "p", 9), c("3", "Other", "q", 20)];
        let find = |here, by| find_chat(&all, here, by).map(|c| c.id.clone()).ok();
        assert_eq!((find(Some("p"), None), find(None, None), find(Some("x"), None)), (Some("2".into()), Some("3".into()), None));
        assert_eq!((find(Some("p"), Some("1")), find(Some("p"), Some("LOGOUT")), find(Some("p"), Some("other"))), (Some("1".into()), Some("2".into()), Some("3".into())));
        assert_eq!((find(Some("p"), Some("fix the")), find(Some("p"), Some("none"))), (None, None));
    }
}

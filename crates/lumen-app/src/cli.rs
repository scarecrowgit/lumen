//! The terminal side: `run`, `doctor`, `stop`, `help`.

use std::io::{BufRead, IsTerminal, Write};

use lumen_proto::{client, *};

const HELP: &str = "lumen                 open the window
lumen --demo          the same with a sample project and a scripted model
lumen run \"…\"         ask in the current folder and print the answer
      --mode MODE     ask-first, work-in-folder, run-on-its-own or plan
      --json          print events as JSON lines; questions are answered with no
lumen doctor          check jcode, the sandbox and the model connection
lumen stop            stop the background process";

/// `None`: no command, open the window.
pub fn main(args: &[String], demo: bool) -> Option<i32> {
    let r = match args.first().map(String::as_str) {
        None => return None,
        Some("run") => run(&args[1..], demo),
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

fn run(args: &[String], demo: bool) -> anyhow::Result<i32> {
    let (mut json, mut mode, mut words) = (false, None, vec![]);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "--mode" => {
                let m = it.next().map(String::as_str).unwrap_or("");
                mode = Some(Mode::from_key(m).ok_or_else(|| anyhow::anyhow!("there is no mode {m}"))?);
            }
            _ => words.push(a.as_str()),
        }
    }
    let text = words.join(" ");
    anyhow::ensure!(!text.trim().is_empty(), "say what to do: lumen run \"…\"");
    let (mut tx, mut rx) = client::connect_or_start(demo)?;
    let here = if demo { None } else { Some(std::env::current_dir()?.canonicalize()?.display().to_string()) };
    if let Some(h) = &here {
        tx.send(&Request::OpenProject { path: h.clone() })?;
    }
    let ask = std::io::stdin().is_terminal() && std::io::stderr().is_terminal() && !json;
    let (mut sent, mut id) = (false, String::new());
    let (mut shown, mut printed, mut answered) = (0, 0, vec![]);
    while let Some(f) = rx.next() {
        let s = match f {
            Frame::Error { message } => anyhow::bail!("{message}"),
            Frame::State { state } => state,
            _ => continue,
        };
        let ready = here.as_ref().is_none_or(|h| s.project == *h) && !matches!(s.connection.state, ConnState::Checking);
        if !sent {
            if !ready {
                continue;
            }
            anyhow::ensure!(!s.connection.models.is_empty(), "no model is connected. Open the window once: lumen");
            tx.send(&Request::OpenSession { session: String::new() })?;
            // Plan mode holds from the first tool call, so it comes with the message.
            tx.send(&match mode {
                Some(Mode::Plan) => Request::Plan { session: None, text: text.clone() },
                _ => Request::Send { session: None, text: text.clone(), now: false },
            })?;
            sent = true;
            continue;
        }
        let Some(c) = s.session.as_ref().filter(|c| !c.id.is_empty()) else { continue };
        if id.is_empty() {
            id = c.id.clone();
            for (name, _, why) in &c.guards_off {
                eprintln!("  {name} is not active. {why}");
            }
            if let Some(m) = mode.filter(|m| *m != Mode::Plan) {
                tx.send(&Request::SetMode { session: Some(id.clone()), mode: m })?;
            }
        }
        if c.id != id {
            continue;
        }
        let busy = c.status == Status::Working || c.status == Status::Waiting;
        for (n, i) in c.items.iter().enumerate().skip(shown) {
            // The last item may still grow: words are printed as they come, rows when they end.
            let last = n + 1 == c.items.len() && busy;
            match i {
                _ if json => {
                    if last {
                        break;
                    }
                    println!("{}", serde_json::to_string(i)?);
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
        let started = c.items.iter().any(|i| matches!(i, Item::User { .. }));
        let jobs = c.items.iter().any(|i| matches!(i, Item::Tool { state: RunState::Running, .. }));
        if started && !busy && !jobs && shown == c.items.len() {
            return Ok(if matches!(c.items.last(), Some(Item::Note { .. })) { 1 } else { 0 });
        }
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

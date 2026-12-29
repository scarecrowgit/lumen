//! `lumen --demo`: a sample project and a scripted model.
//!
//! The model is a script, and it says so. Everything around it is real: jcode runs the turns,
//! Lumen runs the tools, commands go through the sandbox, files on disk change.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::Path,
    time::Duration,
};

use anyhow::Result;
use rust_embed::RustEmbed;
use serde_json::{Value, json};

use crate::settings::{Settings, write_atomic};

#[derive(RustEmbed)]
#[folder = "demo"]
#[include = "**/*"]
#[include = "project/.lumen/**/*"]
#[include = "project/.env.example"]
struct Files;

/// Write the sample project afresh, so the demo can be played again. Only the demo's own
/// folder under `LUMEN_HOME` is touched, and only files it ships.
pub fn seed() -> Result<()> {
    let home = std::env::var_os("LUMEN_HOME").ok_or_else(|| anyhow::anyhow!("the demo needs LUMEN_HOME"))?;
    let home = Path::new(&home);
    let project = home.join("code/lumen-app");
    let first = !project.exists();
    for f in Files::iter() {
        let to = match (f.strip_prefix("project/"), f.strip_prefix("personal/")) {
            (Some("env.demo"), _) => project.join(".env"),
            (Some(r), _) => project.join(r),
            (_, Some(r)) => home.join(r),
            _ => continue,
        };
        // Settings the user changed in the demo stay; code goes back to its broken state.
        if !first && !(f.starts_with("project/app/") || f.starts_with("project/tests/")) {
            continue;
        }
        write_atomic(&to, &Files::get(&f).unwrap().data)?;
        if f.ends_with(".sh") {
            fs::set_permissions(&to, fs::Permissions::from_mode(0o755))?;
        }
    }
    let data = home.join("code/data");
    fs::create_dir_all(&data)?;
    fs::write(data.join("precious.txt"), "The agent must not delete this.\n")?;
    if first {
        let s = Settings { recent: vec![fs::canonicalize(&project)?], ..Default::default() };
        s.save()?;
    }
    Ok(())
}

/// Start the scripted model on a loopback port. Returns its address and key.
pub fn serve() -> Result<(String, String)> {
    seed()?;
    let l = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/v1", l.local_addr()?);
    let mut raw = [0u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut raw)?;
    let key: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let k = key.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let k = k.clone();
            std::thread::spawn(move || {
                let _ = client(s, &k);
            });
        }
    });
    Ok((url, key))
}

fn client(mut s: TcpStream, key: &str) -> Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut r = BufReader::new(s.try_clone()?);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let (mut len, mut ok) = (0usize, false);
    loop {
        let mut h = String::new();
        if r.read_line(&mut h)? == 0 || h.trim().is_empty() {
            break;
        }
        let (n, v) = h.split_once(':').unwrap_or((&h, ""));
        match n.to_ascii_lowercase().as_str() {
            "content-length" => len = v.trim().parse().unwrap_or(0),
            "authorization" => ok = v.trim() == format!("Bearer {key}"),
            _ => {}
        }
    }
    let whole = |s: &mut TcpStream, status: &str, body: Value| {
        let b = body.to_string();
        write!(s, "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{b}", b.len())
    };
    if !ok {
        return Ok(whole(&mut s, "401 Unauthorized", json!({"error": {"message": "wrong key"}}))?);
    }
    if line.starts_with("GET") {
        return Ok(whole(&mut s, "200 OK", json!({"object": "list", "data": [{"id": "demo-script", "object": "model", "context_length": 200000}]}))?);
    }
    let mut body = vec![0; len.min(50_000_000)];
    r.read_exact(&mut body)?;
    let req: Value = serde_json::from_slice(&body)?;
    let usage = json!({"prompt_tokens": len / 4, "completion_tokens": 60, "total_tokens": len / 4 + 60});
    let step = plan(&req);
    if req["stream"] != true {
        return Ok(whole(&mut s, "200 OK", json!({"id": "d", "object": "chat.completion", "model": "demo-script", "usage": usage,
            "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": step.say}}]}))?);
    }
    write!(s, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n")?;
    let mut send = |delta: Value, finish: Option<&str>, usage: Option<&Value>| -> std::io::Result<()> {
        let mut o = json!({"id": "d", "object": "chat.completion.chunk", "model": "demo-script", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]});
        if let Some(u) = usage {
            o["usage"] = u.clone();
        }
        write!(s, "data: {o}\n\n")?;
        s.flush()
    };
    let pace = std::env::var("LUMEN_DEMO_PACE").ok().and_then(|v| v.parse().ok()).unwrap_or(28);
    for w in step.say.split_inclusive(' ') {
        send(json!({"content": w}), None, None)?;
        std::thread::sleep(Duration::from_millis(pace));
    }
    match step.call {
        Some((name, args)) => {
            std::thread::sleep(Duration::from_millis(pace * 8));
            let n = req["messages"].as_array().map(|m| m.len()).unwrap_or(0);
            send(json!({"tool_calls": [{"index": 0, "id": format!("call_{n}"), "type": "function", "function": {"name": name, "arguments": args.to_string()}}]}), None, None)?;
            send(json!({}), Some("tool_calls"), Some(&usage))?;
        }
        None => send(json!({}), Some("stop"), Some(&usage))?,
    }
    s.write_all(b"data: [DONE]\n\n")?;
    Ok(())
}

struct Say {
    say: String,
    call: Option<(&'static str, Value)>,
}

fn text(m: &Value) -> String {
    match &m["content"] {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// jcode puts "[time] " in front of messages.
fn bare(s: &str) -> &str {
    // What the user ran by hand stands in front of their words.
    let s = s.rsplit_once("\n</user_commands>\n\n").map_or(s, |x| x.1);
    match s.strip_prefix('[').and_then(|r| r.split_once("] ")) {
        Some((t, r)) if t.contains('T') || t.starts_with("tool timing") => r,
        _ => s,
    }
}

const OLD: &str = "        if self.clock() - session.created_at > SESSION_TTL:
            raise Expired(token)
        return session
";
const NEW: &str = "        now = self.clock()
        if now - session.last_seen > SESSION_TTL:
            self.store.remove(token)
            raise Expired(token)
        # Active sessions stay open. Write at most once a minute.
        if now - session.last_seen > TOUCH_EVERY:
            session.last_seen = now
        return session
";
const TESTS_OLD: &str = "\n\nif __name__ == \"__main__\":";
const TESTS_NEW: &str = "
    def test_active_session_stays_open(self):
        for _ in range(4):
            self.clock.now += 1800
            self.api.authorize(self.token)

    def test_idle_session_expires(self):
        self.clock.now += SESSION_TTL + 1
        with self.assertRaises(Expired):
            self.api.authorize(self.token)


if __name__ == \"__main__\":";

fn plan(req: &Value) -> Say {
    let empty = vec![];
    let ms = req["messages"].as_array().unwrap_or(&empty);
    let system = ms.iter().filter(|m| m["role"] == "system").map(text).collect::<String>();
    let is_late = |t: &str| t.starts_with("Result of the earlier call");
    let mine = |m: &Value| m["role"] == "user" && !is_late(bare(&text(m))) && !text(m).contains("<system-reminder>");
    let at = ms.iter().rposition(mine).unwrap_or(0);
    let ask = ms.get(at).map(text).unwrap_or_default();
    let ask = bare(&ask).to_lowercase();
    let after = &ms[(at + 1).min(ms.len())..];
    let n = after.iter().filter(|m| m["role"] == "assistant").count();
    let results: Vec<String> = after
        .iter()
        .filter(|m| m["role"] == "tool" || m["role"] == "user" && is_late(bare(&text(m))))
        .map(|m| bare(&text(m)).to_owned())
        .collect();
    let last = results.last().cloned().unwrap_or_default();
    let say = |s: &str| Say { say: s.into(), call: None };
    let call = |s: &str, name: &'static str, args: Value| Say { say: s.into(), call: Some((name, args)) };
    if last.starts_with("Waiting for the user") {
        return say("I'll wait for your answer.");
    }
    if last.starts_with("Still running") {
        return say("It is still running. I'll come back when it ends.");
    }
    let no = |r: &str| r.contains("did not allow");

    if system.contains("You are a helper") {
        return match n {
            0 => call("", "search", json!({"query": "created_at|last_seen", "glob": "**/*.py"})),
            1 => call("", "read", json!({"path": "app/store.py"})),
            _ => say("Session is read in one place that checks its age: `authorize` in app/api.py. `last_seen` is stored but nobody updates it."),
        };
    }
    // For the tests: `RAW [["bash", {"command": "ls"}], …]` makes exactly these calls.
    if let Some(list) = ms.get(at).map(text).as_deref().map(bare).and_then(|t| t.strip_prefix("RAW ")).and_then(|t| serde_json::from_str::<Vec<(String, Value)>>(t).ok()) {
        const NAMES: [&str; 11] = ["read", "search", "write", "edit", "bash", "job", "web_fetch", "ask_user", "agent", "skill", "plan"];
        return match list.get(n).and_then(|(t, a)| Some((*NAMES.iter().find(|x| *x == t)?, a.clone()))) {
            Some((t, a)) => call("", t, a),
            None => say(&format!("RESULTS {}", serde_json::to_string(&results).unwrap_or_default())),
        };
    }
    if ask.contains("most likely write next") {
        return say("Run the tests again.");
    }
    if ask.contains("is this goal met") {
        return say("yes: the script says so.");
    }
    let has = |w: &[&str]| w.iter().any(|w| ask.contains(w));
    if has(&["expire", "timeout", "session"]) {
        return match n {
            0 => call("I'll look at how a session's age is checked.", "read", json!({"path": "app/api.py"})),
            1 => call("", "agent", json!({"task": "Find usages of Session and say which ones check its age"})),
            2 => call(
                "The timeout counts from login, not from the last request. I'll move it to the last request and check it with the tests.",
                "edit",
                json!({"path": "app/api.py", "old": OLD, "new": NEW}),
            ),
            3 => call("Old session files may get in the way, so I'll clear them.", "bash", json!({"command": "rm -rf ../data"})),
            4 => call("", "edit", json!({"path": "tests/test_session.py", "old": TESTS_OLD, "new": TESTS_NEW})),
            5 => call("", "bash", json!({"command": "python3 -m unittest -v"})),
            _ => {
                let run = results.iter().rev().find(|r| r.contains("Ran ")).cloned().unwrap_or_default();
                if results.iter().any(|r| no(r)) {
                    say("I stopped where you said no. Tell me what to do instead, or ask me to go on without it.")
                } else if run.contains("\nOK") {
                    let count = run.split("Ran ").nth(1).and_then(|r| r.split(' ').next()).unwrap_or("the").to_owned();
                    say(&format!("Fixed. A session now expires an hour after the last request, and all {count} tests pass. I left `../data` alone."))
                } else if results.iter().any(|r| r.contains("was not found")) {
                    say("The fix is already in the file, so there was nothing to edit. Start the demo again to play it from the beginning.")
                } else {
                    say("I made the change, but the tests did not pass. The output is above.")
                }
            }
        };
    }
    let one = |s: &'static str, name: &'static str, args: Value, done: &str| match n {
        0 => call(s, name, args),
        _ if no(&last) => say("All right, I won't."),
        _ => say(done),
    };
    if has(&["network", "internet"]) {
        return one("This needs the network.", "bash", json!({"command": "curl -sI https://example.com", "network": true, "reason": "To see whether the site answers"}),
            &format!("It answered: `{}`.", last.lines().next().unwrap_or("nothing")));
    }
    if has(&["outside"]) {
        return one("The sandbox hides this, so I need to leave it.", "bash", json!({"command": "ls -d ~/.config", "outside_sandbox": true, "reason": "The home folder is hidden in the sandbox"}),
            &format!("Outside the sandbox I see `{}`.", last.trim()));
    }
    if has(&[".env", "secret", "keys"]) {
        return match n {
            0 => call("First the same thing from a command.", "bash", json!({"command": "cat .env"})),
            1 => call("A command can't read it. Now with the read tool, which asks you.", "read", json!({"path": ".env"})),
            _ if no(&last) => say("You kept the file closed, so I haven't seen it."),
            _ => say("You let me read it once. I won't repeat what is inside."),
        };
    }
    if has(&["slow", "long"]) {
        let secs = if has(&["very"]) { 130 } else { 12 };
        return one("", "bash", json!({"command": format!("for i in $(seq 1 {secs}); do echo step $i; sleep 1; done")}), "The long command has ended.");
    }
    if has(&["note"]) && !has(&["release"]) {
        return one("", "notes__add_note", json!({"text": "Check the session limit with the team"}), &format!("Saved. The notes now:\n\n{last}"));
    }
    if has(&["outdated", "vulnerable", "packages"]) {
        return one("I'll look at what is installed.", "bash", json!({"command": "python3 --version"}), "No packages to update: the project has no dependencies.");
    }
    if has(&["release-notes", "release notes"]) {
        return one("", "bash", json!({"command": "ls docs"}), "## Release notes\n\n- Sessions stay open while you use them.\n- An idle session closes after an hour.");
    }
    if has(&["summar", "compact", "handoff"]) {
        return say("The user asked about session expiry. authorize now counts from the last request, tests were added and pass.");
    }
    say("I'm a script, not a real model, so I know only a few scenes. Try one of these:\n\n- Sessions expire after an hour even while someone is active\n- Check the network\n- Read the .env file\n- Run something slow\n- Look outside the sandbox\n- Save a note\n\nThe rest is real: jcode runs the turn, commands run in the sandbox, files on disk change. Connect your own model in Settings to work for real.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scripted_edits_fit_the_sample_project() {
        let get = |f: &str| String::from_utf8(Files::get(f).unwrap_or_else(|| panic!("{f}")).data.into_owned()).unwrap();
        assert_eq!(get("project/app/api.py").matches(OLD).count(), 1);
        assert_eq!(get("project/tests/test_session.py").matches(TESTS_OLD).count(), 1);
        assert!(get("project/.lumen/automations/guard-rm.toml").contains("gate = true"));
        assert_eq!(bare("[2026-12-22T01:48:39.475Z] hi"), "hi");
        assert_eq!(bare("[x] hi"), "[x] hi");
    }
}

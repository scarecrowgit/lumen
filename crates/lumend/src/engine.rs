//! The only module that knows about jcode.
//!
//! Lumen runs its own copy: own home, own sockets, an empty working folder. So jcode finds no
//! `AGENTS.md`, `.mcp.json` or `~/.claude.json` to act on; the real project path is never told
//! to it. Built-in tools are off except `websearch`; everything that touches the
//! computer arrives here as a `tool_call` and is carried out by Lumen. If Lumen goes away in
//! the middle of a call, jcode does not fall back to its own tool.

use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream, process::CommandExt},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use lumen_proto::{Model, paths};
use serde_json::{Value, json};

/// The version the protocol was checked with.
pub const TESTED: &str = "1.2.4";

#[derive(Clone, Debug, PartialEq)]
pub struct Provider {
    pub endpoint: String,
    pub key: String,
    pub model: String,
    pub models: Vec<Model>,
}

/// Not a model: a name in jcode's config that takes no effort. See [`Conn::effort`].
const NO_EFFORT: &str = "lumen-no-effort";

impl Provider {
    /// The endpoint as a provider of its own in jcode's config. Only there can jcode be told
    /// which models take an effort: by itself it knows a few names and refuses the rest.
    fn profile(&self) -> Result<String> {
        let mut models: Vec<Value> = self
            .models
            .iter()
            .map(|m| {
                let mut o = json!({"id": m.id, "reasoning": !m.efforts.is_empty()});
                if m.context > 0 {
                    o["context_window"] = json!(m.context);
                }
                o
            })
            .collect();
        models.push(json!({"id": NO_EFFORT, "reasoning": false}));
        let mut p = json!({"type": "openai-compatible", "base_url": self.endpoint, "auth": "bearer", "api_key_env": "LUMEN_MODEL_KEY", "models": models});
        if !self.model.is_empty() {
            p["default_model"] = json!(self.model);
        }
        Ok(format!("\n{}", toml::to_string(&json!({"providers": {"lumen": p}}))?))
    }

    fn anthropic(&self) -> bool {
        is_anthropic(&self.endpoint)
    }
}

pub fn is_anthropic(endpoint: &str) -> bool {
    endpoint.trim_end_matches('/').ends_with("api.anthropic.com")
}

pub struct Engine {
    child: Child,
    api: PathBuf,
    pub provider: Provider,
}

impl Drop for Engine {
    fn drop(&mut self) {
        end_leftovers();
        let _ = self.child.wait();
    }
}

/// Processes of this Lumen's own jcode: they carry its private `JCODE_HOME`. jcode starts a
/// daemon that outlives the bridge, and a killed `lumend` leaves both behind. The user's
/// ordinary jcode has another home and is never touched.
fn ours() -> Vec<i32> {
    let mark = format!("JCODE_HOME={}", paths::data().join("jcode/jcode").display()).into_bytes();
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|p| *p != std::process::id() as i32)
        .filter(|p| fs::read(format!("/proc/{p}/environ")).is_ok_and(|e| e.split(|b| *b == 0).any(|v| v == mark)))
        .collect()
}

pub fn end_leftovers() {
    let until = Instant::now() + Duration::from_secs(2);
    let mut signal = libc::SIGTERM;
    loop {
        // A finished child stays in /proc without an environment, so it does not count.
        let list = ours();
        if list.is_empty() {
            return;
        }
        for p in list {
            // SAFETY: plain kill(2) on a process checked a moment ago to be ours.
            unsafe { libc::kill(p, signal) };
        }
        if Instant::now() > until {
            signal = libc::SIGKILL;
        }
        if Instant::now() > until + Duration::from_secs(1) {
            return;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// `LUMEN_TRACE=1`: every frame to and from jcode goes to the log. Off by default, since the
/// frames hold the whole conversation.
fn trace(way: &str, line: &str) {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("LUMEN_TRACE").is_some());
    if *ON {
        let end = (0..=line.len().min(600)).rev().find(|i| line.is_char_boundary(*i)).unwrap_or(0);
        eprintln!("{way} {}", &line[..end]);
    }
}

fn jcode() -> std::ffi::OsString {
    std::env::var_os("LUMEN_JCODE").unwrap_or_else(|| "jcode".into())
}

pub fn version() -> Result<String> {
    let o = Command::new(jcode()).arg("--version").env("JCODE_NO_AUTO_UPDATE", "1").output().context("jcode is not installed")?;
    let t = String::from_utf8_lossy(&o.stdout);
    let v = t.split_whitespace().find_map(|w| w.strip_prefix('v')).context("jcode did not say its version")?;
    Ok(v.to_owned())
}

impl Engine {
    pub fn start(provider: Provider) -> Result<Engine> {
        let v = version()?;
        if v != TESTED {
            bail!("Lumen is built for jcode {TESTED}, but found {v}");
        }
        let data = paths::data().join("jcode");
        let (home, jhome, work, rt) = (data.join("home"), data.join("jcode"), data.join("empty"), paths::runtime().join("jcode"));
        for d in [&home, &jhome, &work, &rt] {
            fs::create_dir_all(d)?;
            fs::set_permissions(d, fs::Permissions::from_mode(0o700))?;
        }
        if fs::read_dir(&work)?.next().is_some() {
            bail!("{} must stay empty", paths::tilde(&work));
        }
        // Tools answer within 100 seconds on their own, so jcode must not move them to the
        // background after its usual 3.
        let mut config = "[tools]\nauto_background_timeout_ms = 0\n\n[features]\nmemory = false\nswarm = false\nmessage_timestamps = false\n\n[ambient]\nenabled = false\n".to_owned();
        if !provider.anthropic() {
            config += &provider.profile()?;
        }
        fs::write(jhome.join("config.toml"), config)?;
        end_leftovers();
        let api = rt.join("api.sock");
        let _ = fs::remove_file(&api);
        let log = fs::File::create(data.join("log.txt"))?;
        let mut c = Command::new(jcode());
        c.env_clear().current_dir(&work).stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log).process_group(0);
        for k in ["PATH", "LANG", "LC_ALL", "TZ", "USER", "SSL_CERT_FILE", "NIX_SSL_CERT_FILE", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY"] {
            if let Some(v) = std::env::var_os(k) {
                c.env(k, v);
            }
        }
        c.env("HOME", &home).env("JCODE_HOME", &jhome).env("JCODE_RUNTIME_DIR", &rt).env("XDG_RUNTIME_DIR", &rt);
        for (k, v) in [
            ("JCODE_NO_TELEMETRY", "1"),
            ("DO_NOT_TRACK", "1"),
            ("JCODE_NO_AUTO_UPDATE", "1"),
            ("JCODE_MEMORY_ENABLED", "0"),
            ("JCODE_SWARM_ENABLED", "0"),
            ("JCODE_AMBIENT_ENABLED", "0"),
        ] {
            c.env(k, v);
        }
        c.args(["api-bridge", "--no-update"]);
        if provider.anthropic() {
            c.env("ANTHROPIC_API_KEY", &provider.key).args(["-p", "anthropic-api"]);
        } else {
            c.env("LUMEN_MODEL_KEY", if provider.key.is_empty() { "none" } else { &provider.key }).args(["--provider-profile", "lumen"]);
        }
        if !provider.model.is_empty() {
            c.args(["-m", &provider.model]);
        }
        c.arg("--socket").arg(rt.join("jcode.sock")).arg("--api-socket").arg(&api);
        crate::sandbox::plain_signals(&mut c);
        let child = c.spawn().context("jcode did not start")?;
        let mut e = Engine { child, api, provider };
        let until = Instant::now() + Duration::from_secs(20);
        while UnixStream::connect(&e.api).is_err() {
            if let Some(st) = e.child.try_wait()? {
                let log = fs::read_to_string(data.join("log.txt")).unwrap_or_default();
                bail!("jcode stopped ({st}): {}", log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no message"));
            }
            if Instant::now() > until {
                bail!("jcode did not open its socket in 20 seconds");
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        Ok(e)
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// One connection per chat: jcode ties custom tools to the connection that set them.
    pub fn open(&self) -> Result<(Conn, mpsc::Receiver<Value>)> {
        let s = UnixStream::connect(&self.api).context("jcode is not running")?;
        let (tx, rx) = mpsc::channel();
        let conn = Conn { w: Arc::new(Mutex::new(s.try_clone()?)), n: Arc::new(AtomicU64::new(1)), wait: Arc::default(), sid: Arc::default() };
        let wait = conn.wait.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(s).lines() {
                trace("<", line.as_deref().unwrap_or("closed"));
                let Ok(v) = line.map_err(drop).and_then(|l| serde_json::from_str::<Value>(&l).map_err(drop)) else { break };
                match v["reply_to"].as_u64().and_then(|n| wait.lock().unwrap().remove(&n)) {
                    Some(t) => drop(t.send(v)),
                    None => {
                        if tx.send(v).is_err() {
                            break;
                        }
                    }
                }
            }
            // Dropping the senders wakes everyone who still waits for a reply.
            wait.lock().unwrap().clear();
        });
        conn.call(json!({"req": "hello", "min_version": 1, "max_version": 1, "client": "lumen/0.1"}))?;
        Ok((conn, rx))
    }
}

#[derive(Clone)]
pub struct Conn {
    w: Arc<Mutex<UnixStream>>,
    n: Arc<AtomicU64>,
    wait: Arc<Mutex<HashMap<u64, mpsc::Sender<Value>>>>,
    sid: Arc<Mutex<String>>,
}

impl Conn {
    fn write(&self, id: u64, mut req: Value) -> Result<()> {
        req["v"] = json!(1);
        req["id"] = json!(id);
        let mut line = serde_json::to_vec(&req)?;
        trace(">", &String::from_utf8_lossy(&line));
        line.push(b'\n');
        self.w.lock().unwrap().write_all(&line).context("jcode went away")
    }

    /// Send without waiting. An error comes back as an ordinary `error` event.
    fn post(&self, mut req: Value) -> Result<()> {
        req["session_id"] = json!(*self.sid.lock().unwrap());
        self.write(self.n.fetch_add(1, Ordering::Relaxed), req)
    }

    pub fn call(&self, req: Value) -> Result<Value> {
        let id = self.n.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.wait.lock().unwrap().insert(id, tx);
        self.write(id, req)?;
        let r = rx.recv_timeout(Duration::from_secs(60)).context("jcode did not answer")?;
        if r["ev"] == "error" {
            bail!("{}", r["message"].as_str().unwrap_or("jcode refused the request"));
        }
        Ok(r)
    }

    fn with_sid(&self, mut req: Value) -> Result<Value> {
        req["session_id"] = json!(*self.sid.lock().unwrap());
        self.call(req)
    }

    pub fn create(&self, system: &str) -> Result<String> {
        let dir = paths::data().join("jcode/empty");
        let r = self.call(json!({"req": "create_session", "working_dir": dir, "system_prompt": system}))?;
        self.keep(&r)
    }

    pub fn attach(&self, sid: &str) -> Result<String> {
        let r = self.call(json!({"req": "attach_session", "session_id": sid}))?;
        self.keep(&r)
    }

    fn keep(&self, r: &Value) -> Result<String> {
        let sid = r["session"]["session_id"].as_str().context("jcode gave no session")?.to_owned();
        *self.sid.lock().unwrap() = sid.clone();
        Ok(sid)
    }

    /// Must follow every create and attach, before the first message.
    pub fn tools(&self, custom: &[Value]) -> Result<()> {
        self.configure(custom, true)
    }

    /// `web`: whether jcode's own web search is offered too.
    pub fn configure(&self, custom: &[Value], web: bool) -> Result<()> {
        let enabled: &[&str] = if web { &["websearch"] } else { &[] };
        self.with_sid(json!({"req": "configure_tools", "tools": {"enabled": enabled, "custom": custom}}))?;
        // Trust, but check: a built-in shell or file tool here would go around the sandbox.
        let r = self.with_sid(json!({"req": "list_tools"}))?;
        let known = |n: &str| web && n == "websearch" || custom.iter().any(|c| c["name"] == n);
        if let Some(t) = r["tools"].as_array().into_iter().flatten().filter_map(|t| t["name"].as_str()).find(|n| !known(n)) {
            bail!("jcode still offers its own tool {t}, so this chat was not started");
        }
        Ok(())
    }

    pub fn send(&self, text: &str, reminder: Option<&str>) -> Result<()> {
        self.send_with(text, reminder, &[])
    }
    /// With pictures, as (media type, base64).
    pub fn send_with(&self, text: &str, reminder: Option<&str>, images: &[(String, String)]) -> Result<()> {
        // jcode confirms a message only when its turn is over.
        self.post(json!({"req": "send_message", "content": text, "system_reminder": reminder, "images": images}))
    }
    /// Slip a message into the running turn at the next safe point.
    pub fn interject(&self, text: &str) -> Result<()> {
        self.interject_with(text, &[])
    }
    pub fn interject_with(&self, text: &str, images: &[(String, String)]) -> Result<()> {
        self.post(json!({"req": "soft_interrupt", "content": text, "images": images, "urgent": false}))
    }
    pub fn tool_result(&self, call: &str, output: &str, failed: bool) -> Result<()> {
        let error = failed.then_some(output);
        self.with_sid(json!({"req": "tool_result", "call_id": call, "output": output, "error": error})).map(drop)
    }
    pub fn cancel(&self) -> Result<()> {
        self.with_sid(json!({"req": "cancel"})).map(drop)
    }
    pub fn compact(&self) -> Result<String> {
        Ok(self.with_sid(json!({"req": "compact"}))?["message"].as_str().unwrap_or("").to_owned())
    }
    pub fn model(&self, model: &str) -> Result<()> {
        self.with_sid(json!({"req": "set_model", "model": model})).map(drop)
    }
    /// An empty effort is the provider's default. jcode has no request for that, but it forgets
    /// the effort when the model changes to one that takes none; nothing is sent to the endpoint.
    pub fn effort(&self, model: &str, effort: &str, anthropic: bool) -> Result<()> {
        let effort = match effort {
            // What Anthropic's own API does when nothing is set.
            "" if anthropic => "high",
            "" => {
                self.model(NO_EFFORT)?;
                return self.model(model);
            }
            e => e,
        };
        self.with_sid(json!({"req": "set_reasoning_effort", "effort": effort})).map(drop)
    }
    pub fn fork(&self) -> Result<String> {
        let r = self.with_sid(json!({"req": "fork_session"}))?;
        Ok(r["session"]["session_id"].as_str().context("jcode gave no session")?.to_owned())
    }
    /// The messages jcode counts, as (from the user?, text), and how many of the first ones may
    /// be gone from the context, with only a summary in their place.
    pub fn history(&self) -> Result<(usize, Vec<(bool, String)>)> {
        let r = self.with_sid(json!({"req": "get_history"}))?;
        let (mut summed, mut rows) = (0, vec![]);
        for m in r["messages"].as_array().into_iter().flatten() {
            let text = m["content"].as_str().unwrap_or("");
            match m["role"].as_str() {
                Some("system") => summed = summed.max(summed_up(text)),
                Some(who @ ("user" | "assistant")) => rows.push((who == "user", text.to_owned())),
                _ => {}
            }
        }
        Ok((summed, rows))
    }
    /// Forget everything after the first `keep` messages of [`Conn::history`]. jcode does not look
    /// at its own summary here: with `keep` inside the summed up part the model would get the
    /// summary alone, without even the next message.
    pub fn rewind(&self, keep: usize) -> Result<()> {
        self.with_sid(json!({"req": "rewind", "message_index": keep})).map(drop)
    }
    pub fn same(&self, other: &Conn) -> bool {
        Arc::ptr_eq(&self.w, &other.w)
    }
    /// What jcode is about to send: (names of the tools, messages). Only between turns.
    pub fn context(&self) -> Result<Value> {
        Ok(self.with_sid(json!({"req": "runtime_command", "command": "context"}))?["data"].take())
    }
    pub fn close(&self) {
        let _ = self.w.lock().unwrap().shutdown(std::net::Shutdown::Both);
    }
}

/// "Earlier conversation compacted - showing all 6 compacted …", "… Showing 64 of 128 compacted …" → how many.
fn summed_up(text: &str) -> usize {
    let Some(t) = text.strip_prefix("Earlier conversation compacted - ") else { return 0 };
    let after = |w: &str| t.split_once(w).and_then(|(_, r)| r.split(' ').next()?.parse().ok());
    after("showing all ").or_else(|| after("Showing ")).unwrap_or(0)
}

const EFFORTS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

/// "cc/opus-high" → ("cc/opus", "high")
pub fn split_effort(id: &str) -> Option<(&str, &str)> {
    let (base, e) = id.rsplit_once('-')?;
    EFFORTS.contains(&e).then_some((base, e))
}

/// The models a chat can use. Left out: those that cannot call tools or write text, and the
/// copies of a model with an effort in the name (`opus-high`), when the model itself takes one.
pub fn catalog(data: &[Value]) -> Vec<Model> {
    let mut all: Vec<Model> = vec![];
    for m in data {
        let Some(id) = m["id"].as_str() else { continue };
        let can = &m["capabilities"];
        let writes = m["output_modalities"].as_array().is_none_or(|o| o.iter().any(|x| x == "text"));
        if !writes || can["tool_calling"] == false || all.iter().any(|a| a.id == id) {
            continue;
        }
        let has = |e: &str| can["effort_tiers"].as_array().is_some_and(|t| t.iter().any(|x| x == e)) || can["effort"][e]["supported"] == true;
        let mut efforts: Vec<String> = EFFORTS.iter().filter(|e| has(e)).map(|e| (*e).to_owned()).collect();
        // Endpoints that list only names: the families that have taken an effort since they exist.
        if efforts.is_empty() && can.is_null() && ["gpt-5", "o1", "o3", "o4"].iter().any(|f| id.starts_with(f)) {
            efforts = ["low", "medium", "high"].map(str::to_owned).to_vec();
        }
        let context = ["context_length", "max_input_tokens", "context_window"].iter().find_map(|k| m[*k].as_u64()).unwrap_or(0);
        all.push(Model { id: id.into(), efforts, context: context.min(u32::MAX as u64) as u32, ..Default::default() });
    }
    let copy = |m: &Model| split_effort(&m.id).is_some_and(|(b, e)| all.iter().any(|a| a.id == b && a.efforts.iter().any(|x| x == e)));
    let copies: Vec<bool> = all.iter().map(copy).collect();
    let mut n = copies.into_iter();
    all.retain(|_| !n.next().unwrap());
    all
}

/// Ask an endpoint for its models: checks the address and the key at once.
pub enum Probe {
    Ok(Vec<Model>),
    Rejected,
    Unreachable(String),
}

pub fn probe(endpoint: &str, key: &str) -> Probe {
    let base = endpoint.trim_end_matches('/');
    let anthropic = is_anthropic(base);
    let url = if anthropic { format!("{base}/v1/models?limit=100") } else { format!("{base}/models") };
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(12))).http_status_as_error(false).build().into();
    let mut r = agent.get(&url);
    if anthropic {
        r = r.header("x-api-key", key).header("anthropic-version", "2023-06-01");
    } else if !key.is_empty() {
        r = r.header("authorization", format!("Bearer {key}"));
    }
    match r.call() {
        Err(e) => Probe::Unreachable(e.to_string()),
        Ok(mut a) => match a.status().as_u16() {
            401 | 403 => Probe::Rejected,
            200 => {
                let v: Value = a.body_mut().read_json().unwrap_or_default();
                match v["data"].as_array() {
                    Some(d) => Probe::Ok(catalog(d)),
                    None => Probe::Unreachable("it answered, but not with a list of models".into()),
                }
            }
            s => Probe::Unreachable(format!("it answered with HTTP {s}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_is_recognised() {
        let e = "Earlier conversation compacted - ";
        assert_eq!(summed_up(&format!("{e}showing all 6 compacted historical messages. Redraw may be slower.")), 6);
        assert_eq!(summed_up(&format!("{e}64 older historical messages hidden. Showing 64 of 128 compacted messages.")), 64);
        assert_eq!(summed_up(&format!("{e}240 historical messages hidden from the UI.")), 0);
        assert_eq!(summed_up("Something else, showing all 6"), 0);
    }

    #[test]
    fn copies_and_models_without_tools_are_left_out() {
        let tiers = json!({"tool_calling": true, "effort_tiers": ["none", "low", "high", "max", "persistent"]});
        let all = catalog(&[
            json!({"id": "cc/opus", "capabilities": tiers, "output_modalities": ["text"], "context_length": 1000000}),
            json!({"id": "cc/opus-low", "capabilities": tiers}),
            json!({"id": "cc/opus-max", "capabilities": tiers}),
            // The model does not take these: they stay models of their own.
            json!({"id": "cc/opus-medium", "capabilities": {"tool_calling": true}}),
            json!({"id": "cc/opus-persistent", "capabilities": {"tool_calling": true}}),
            // No "tiny" to choose the effort of.
            json!({"id": "tiny-high"}),
            json!({"id": "draw", "output_modalities": ["image"]}),
            json!({"id": "film", "capabilities": {"tool_calling": false}}),
            json!({"id": "claude", "capabilities": {"effort": {"supported": true, "low": {"supported": true}, "xhigh": {"supported": false}}}}),
            json!({"id": "gpt-5.5"}),
        ]);
        let seen: Vec<(&str, String)> = all.iter().map(|m| (m.id.as_str(), m.efforts.join(" "))).collect();
        let want = [("cc/opus", "low high max"), ("cc/opus-medium", ""), ("cc/opus-persistent", ""), ("tiny-high", ""), ("claude", "low"), ("gpt-5.5", "low medium high")];
        assert_eq!(seen, want.map(|(a, b)| (a, b.to_owned())));
        assert_eq!(all[0].context, 1_000_000);
    }
}

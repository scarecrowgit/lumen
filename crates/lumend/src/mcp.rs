//! A small MCP client over stdio. Servers run in the sandbox like any command; Lumen talks to
//! them, not jcode.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdin, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::{library::ServerDef, sandbox};

#[derive(Clone, Debug, PartialEq)]
pub struct ToolDef {
    pub name: String,
    pub about: String,
    pub schema: Value,
}

pub struct Server {
    pid: i32,
    /// How the process ended, once it has.
    end: Arc<Mutex<Option<String>>>,
    stdin: Mutex<ChildStdin>,
    wait: Arc<Mutex<HashMap<u64, mpsc::Sender<Value>>>>,
    n: AtomicU64,
    stderr: Arc<Mutex<String>>,
    pub tools: Vec<ToolDef>,
    pub def: ServerDef,
}

impl Drop for Server {
    fn drop(&mut self) {
        // Under the lock the keeper cannot reap it in between, so the number is still ours.
        let end = self.end.lock().unwrap();
        if end.is_none() {
            // SAFETY: kill(2) on the process group made for this server.
            unsafe { libc::killpg(self.pid, libc::SIGKILL) };
        }
    }
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl Server {
    pub fn start(def: &ServerDef, project: &Path) -> Result<Server> {
        let line = std::iter::once(&def.command).chain(&def.args).map(|a| quote(a)).collect::<Vec<_>>().join(" ");
        let dir = def.from.parent().map(Path::to_owned).into_iter().collect();
        // `exec` in the folder the server came from, so `node server.js` finds its file.
        let line = match def.from.parent() {
            Some(d) if def.from.file_name().is_some_and(|n| n == "mcp.json") => format!("cd {} && exec {line}", quote(&d.display().to_string())),
            _ => format!("exec {line}"),
        };
        let env = def.env.clone().into_iter().collect();
        let mut cmd = sandbox::command(&sandbox::Job { project, line: &line, network: def.network, show: dir, clean_home: false, env })?;
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // bubblewrap's --die-with-parent means the *thread* that started it. So a thread of its
        // own starts the server and stays until the server ends.
        let end: Arc<Mutex<Option<String>>> = Arc::default();
        let (tx, rx) = mpsc::channel();
        {
            let end = end.clone();
            std::thread::spawn(move || {
                let mut child: Child = match cmd.spawn() {
                    Ok(c) => c,
                    Err(e) => return drop(tx.send(Err(e))),
                };
                let _ = tx.send(Ok((child.id() as i32, child.stdin.take(), child.stdout.take(), child.stderr.take())));
                loop {
                    {
                        let mut end = end.lock().unwrap();
                        match child.try_wait() {
                            Ok(None) => {}
                            Ok(Some(st)) => return *end = Some(st.to_string()),
                            Err(e) => return *end = Some(e.to_string()),
                        }
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
        }
        let (pid, stdin, stdout, err) = rx.recv().context("the server did not start")?.context("the server did not start")?;
        let (stdin, stdout, mut err) = (stdin.unwrap(), stdout.unwrap(), err.unwrap());
        let wait: Arc<Mutex<HashMap<u64, mpsc::Sender<Value>>>> = Arc::default();
        let stderr: Arc<Mutex<String>> = Arc::default();
        {
            let stderr = stderr.clone();
            std::thread::spawn(move || {
                let mut buf = [0; 2048];
                while let Ok(n @ 1..) = err.read(&mut buf) {
                    let mut s = stderr.lock().unwrap();
                    s.push_str(&String::from_utf8_lossy(&buf[..n]));
                    let cut = s.len().saturating_sub(4000);
                    let cut = (cut..=s.len()).find(|i| s.is_char_boundary(*i)).unwrap_or(0);
                    s.drain(..cut);
                }
            });
        }
        {
            let wait = wait.clone();
            std::thread::spawn(move || {
                for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                    let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
                    if let Some(t) = v["id"].as_u64().and_then(|n| wait.lock().unwrap().remove(&n)) {
                        let _ = t.send(v);
                    }
                }
                wait.lock().unwrap().clear();
            });
        }
        let mut s = Server { pid, end, stdin: Mutex::new(stdin), wait, n: AtomicU64::new(1), stderr, tools: vec![], def: def.clone() };
        s.call(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "lumen", "version": "0.1.0"}}),
            Duration::from_secs(20),
        )?;
        s.write(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        let r = s.call("tools/list", json!({}), Duration::from_secs(20))?;
        s.tools = r["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| ToolDef {
                name: t["name"].as_str().unwrap_or("").to_owned(),
                about: t["description"].as_str().unwrap_or("").to_owned(),
                schema: if t["inputSchema"].is_object() { t["inputSchema"].clone() } else { json!({"type": "object"}) },
            })
            .collect();
        Ok(s)
    }

    fn write(&self, v: &Value) -> Result<()> {
        let mut line = serde_json::to_vec(v)?;
        line.push(b'\n');
        self.stdin.lock().unwrap().write_all(&line).map_err(|_| self.dead())
    }

    fn dead(&self) -> anyhow::Error {
        std::thread::sleep(Duration::from_millis(50));
        let said = self.stderr.lock().unwrap().trim().to_owned();
        anyhow::anyhow!("{}", if said.is_empty() { "The server stopped.".to_owned() } else { said })
    }

    fn call(&self, method: &str, params: Value, limit: Duration) -> Result<Value> {
        let id = self.n.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.wait.lock().unwrap().insert(id, tx);
        self.write(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        match rx.recv_timeout(limit) {
            Ok(v) if v["error"].is_object() => bail!("{}", v["error"]["message"].as_str().unwrap_or("the server refused")),
            Ok(mut v) => Ok(v["result"].take()),
            Err(mpsc::RecvTimeoutError::Timeout) => bail!("The server did not answer in {} seconds.", limit.as_secs()),
            Err(_) => Err(self.dead()),
        }
    }

    pub fn tool(&self, name: &str, args: &Value) -> Result<String> {
        let r = self.call("tools/call", json!({"name": name, "arguments": args}), Duration::from_secs(600))?;
        let text: Vec<&str> = r["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
        let text = text.join("\n");
        if r["isError"] == true { bail!("{text}") } else { Ok(text) }
    }

    /// `Some(why)` once the process has ended.
    pub fn ended(&self) -> Option<String> {
        let st = self.end.lock().unwrap().clone()?;
        Some(format!("{}\nServer exited ({st})", self.stderr.lock().unwrap().trim()).trim().to_owned())
    }
}

//! A small MCP client, over stdio or HTTP (`mcp_http`). A server of the first kind runs in the
//! sandbox like any command; Lumen talks to them, not jcode.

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

use crate::{
    library::ServerDef,
    mcp_http::{Forgotten, Http, PROTOCOL},
    sandbox,
};

#[derive(Clone, Debug, PartialEq)]
pub struct ToolDef {
    pub name: String,
    pub about: String,
    pub schema: Value,
}

pub struct Server {
    link: Link,
    n: AtomicU64,
    pub tools: Vec<ToolDef>,
    pub def: ServerDef,
}

enum Link {
    Pipe(Pipe),
    Http(Http),
}

/// A process of the server's own, spoken to line by line.
struct Pipe {
    pid: i32,
    /// How the process ended, once it has.
    end: Arc<Mutex<Option<String>>>,
    stdin: Mutex<ChildStdin>,
    wait: Arc<Mutex<HashMap<u64, mpsc::Sender<Value>>>>,
    stderr: Arc<Mutex<String>>,
}

impl Drop for Pipe {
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

/// `${VAR}` and `${VAR:-default}`; a variable that is not set and has no default stays as written.
pub fn expand(s: &str, get: &dyn Fn(&str) -> Option<String>) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some((head, tail)) = rest.split_once("${")
        && let Some((inside, after)) = tail.split_once('}')
    {
        out += head;
        let (name, or) = inside.split_once(":-").map_or((inside, None), |(n, d)| (n, Some(d)));
        match get(name).or_else(|| or.map(str::to_owned)) {
            Some(v) => out += &v,
            None => out += &format!("${{{inside}}}"),
        }
        rest = after;
    }
    out + rest
}

impl Server {
    /// `keys`: variables that hold the user's model key. A file of a project reads them as empty.
    pub fn start(def: &ServerDef, project: &Path, keys: &[String]) -> Result<Server> {
        if !def.problem.is_empty() {
            bail!("{}", def.problem);
        }
        let foreign = def.from.starts_with(project);
        let get = |name: &str| if foreign && keys.iter().any(|k| k == name) { Some(String::new()) } else { std::env::var(name).ok() };
        let link = if def.url.is_empty() {
            Link::Pipe(Pipe::start(def, project, &get)?)
        } else {
            let headers = def.headers.iter().map(|(k, v)| (k.clone(), expand(v, &get))).collect();
            Link::Http(Http::new(expand(&def.url, &get), def.url.clone(), headers)?)
        };
        let mut s = Server { link, n: AtomicU64::new(1), tools: vec![], def: def.clone() };
        s.greet()?;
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

    fn greet(&self) -> Result<()> {
        self.ask(
            "initialize",
            json!({"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "lumen", "version": "0.1.0"}}),
            Duration::from_secs(20),
        )?;
        let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        match &self.link {
            Link::Pipe(p) => p.write(&ready),
            Link::Http(h) => h.send(&ready, Duration::from_secs(20)).map(drop),
        }
    }

    fn call(&self, method: &str, params: Value, limit: Duration) -> Result<Value> {
        match self.ask(method, params.clone(), limit) {
            // The server restarted: greet it again and ask once more.
            Err(e) if e.is::<Forgotten>() => {
                if let Link::Http(h) = &self.link {
                    h.forget();
                }
                self.greet()?;
                self.ask(method, params, limit)
            }
            r => r,
        }
    }

    fn ask(&self, method: &str, params: Value, limit: Duration) -> Result<Value> {
        let id = self.n.fetch_add(1, Ordering::Relaxed);
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let mut v = match &self.link {
            Link::Pipe(p) => p.ask(id, &message, limit)?,
            Link::Http(h) => h.send(&message, limit)?.context("The server sent no answer.")?,
        };
        if v["error"].is_object() {
            bail!("{}", v["error"]["message"].as_str().unwrap_or("the server refused"));
        }
        Ok(v["result"].take())
    }

    pub fn tool(&self, name: &str, args: &Value) -> Result<String> {
        let r = self.call("tools/call", json!({"name": name, "arguments": args}), Duration::from_secs(600))?;
        let text: Vec<&str> = r["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
        let text = text.join("\n");
        if r["isError"] == true { bail!("{text}") } else { Ok(text) }
    }

    /// `Some(why)` once the process has ended. A server over HTTP has none to end.
    pub fn ended(&self) -> Option<String> {
        let Link::Pipe(p) = &self.link else { return None };
        let st = p.end.lock().unwrap().clone()?;
        Some(format!("{}\nServer exited ({st})", p.stderr.lock().unwrap().trim()).trim().to_owned())
    }
}

impl Pipe {
    fn start(def: &ServerDef, project: &Path, get: &dyn Fn(&str) -> Option<String>) -> Result<Pipe> {
        let line = std::iter::once(&def.command).chain(&def.args).map(|a| quote(&expand(a, get))).collect::<Vec<_>>().join(" ");
        let dir = def.from.parent().map(Path::to_owned).into_iter().collect();
        // `exec` in the folder the server came from, so `node server.js` finds its file.
        let line = match def.from.parent() {
            Some(d) if def.from.file_name().is_some_and(|n| n == "mcp.json") => format!("cd {} && exec {line}", quote(&d.display().to_string())),
            _ => format!("exec {line}"),
        };
        let env = def.env.iter().map(|(k, v)| (k.clone(), expand(v, get))).collect();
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
        Ok(Pipe { pid, end, stdin: Mutex::new(stdin), wait, stderr })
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

    fn ask(&self, id: u64, message: &Value, limit: Duration) -> Result<Value> {
        let (tx, rx) = mpsc::channel();
        self.wait.lock().unwrap().insert(id, tx);
        self.write(message)?;
        match rx.recv_timeout(limit) {
            Ok(v) => Ok(v),
            Err(mpsc::RecvTimeoutError::Timeout) => bail!("The server did not answer in {} seconds.", limit.as_secs()),
            Err(_) => Err(self.dead()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_put_into_values() {
        let get = |n: &str| (n == "A").then(|| "1".to_owned());
        assert_eq!(expand("${A}-${B}-${B:-two}-${A:-x} $A ${", &get), "1-${B}-two-1 $A ${");
    }
}

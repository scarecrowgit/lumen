//! MCP over HTTP ("streamable HTTP"): each message is a POST, the answer is JSON or a stream of
//! events. No OAuth: a token goes into `headers`.

use std::{
    io::{BufRead, BufReader, Read},
    sync::Mutex,
    time::Duration,
};

use anyhow::{Result, anyhow, bail};
use serde_json::Value;

pub const PROTOCOL: &str = "2025-06-18";

pub struct Http {
    agent: ureq::Agent,
    url: String,
    /// The address as it is written, for messages: the real one may carry a token.
    shown: String,
    headers: Vec<(String, String)>,
    /// What `initialize` gave; goes with everything after it.
    session: Mutex<Option<String>>,
}

/// The server no longer knows the session: begin again.
#[derive(Debug)]
pub struct Forgotten;

impl std::fmt::Display for Forgotten {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("The server has forgotten the session.")
    }
}

impl std::error::Error for Forgotten {}

impl Http {
    pub fn new(url: String, shown: String, headers: Vec<(String, String)>) -> Result<Http> {
        if !url.starts_with("http://") && !url.starts_with("https://") {
            bail!("Only http and https addresses: {shown}");
        }
        // No redirects: the headers are meant for this address and no other.
        let agent = ureq::Agent::config_builder().max_redirects(0).http_status_as_error(false).user_agent("lumen/0.1").build().into();
        Ok(Http { agent, url, shown, headers, session: Mutex::default() })
    }

    pub fn forget(&self) {
        *self.session.lock().unwrap() = None;
    }

    /// Send one message. With an `id` in it, the answer to that id.
    pub fn send(&self, message: &Value, limit: Duration) -> Result<Option<Value>> {
        let mut req = self.agent.post(&self.url).header("content-type", "application/json").header("accept", "application/json, text/event-stream");
        for (k, v) in &self.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let session = self.session.lock().unwrap().clone();
        if let Some(s) = &session {
            req = req.header("mcp-session-id", s.as_str()).header("mcp-protocol-version", PROTOCOL);
        }
        let failed = |e: String| anyhow!("{}", e.replace(&self.url, &self.shown));
        let mut r = req.config().timeout_global(Some(limit)).build().send(message.to_string().as_bytes()).map_err(|e| match e {
            ureq::Error::Timeout(_) => anyhow!("The server did not answer in {} seconds.", limit.as_secs()),
            e => failed(format!("{}: {e}", self.shown)),
        })?;
        let header = |name: &str| r.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
        let (given, kind, code) = (header("mcp-session-id"), header("content-type").unwrap_or_default(), r.status().as_u16());
        match code {
            200..300 => {}
            401 | 403 => bail!("The server refused (HTTP {code}). It may want a sign-in (OAuth), which is not supported; a token can go into \"headers\"."),
            404 if session.is_some() => return Err(Forgotten.into()),
            _ => {
                let mut body = String::new();
                let _ = r.body_mut().as_reader().take(400).read_to_string(&mut body);
                return Err(failed(format!("{} answered HTTP {code}. {}", self.shown, body.trim()).trim().to_owned()));
            }
        }
        if given.is_some() {
            *self.session.lock().unwrap() = given;
        }
        let Some(id) = message["id"].as_u64() else { return Ok(None) };
        let body = r.body_mut().with_config().limit(20_000_000).reader();
        let found = if kind.starts_with("text/event-stream") { event(BufReader::new(body), id) } else { serde_json::from_reader(body).ok() };
        found.map(Some).ok_or_else(|| anyhow!("The server sent no answer."))
    }
}

/// The event that answers `id`; notes and questions of the server's own are passed over.
fn event(stream: impl BufRead, id: u64) -> Option<Value> {
    let mut data = String::new();
    for line in stream.lines().map_while(Result::ok).chain([String::new()]) {
        if let Some(d) = line.strip_prefix("data:") {
            data += d.strip_prefix(' ').unwrap_or(d);
            data.push('\n');
        } else if line.is_empty() {
            let v: Option<Value> = serde_json::from_str(&std::mem::take(&mut data)).ok();
            if let Some(v) = v.filter(|v| v["id"].as_u64() == Some(id) && v.get("method").is_none()) {
                return Some(v);
            }
        }
    }
    None
}

impl Drop for Http {
    fn drop(&mut self) {
        // Say goodbye, without waiting for it.
        let Some(session) = self.session.get_mut().unwrap().take() else { return };
        let (agent, url, headers) = (self.agent.clone(), self.url.clone(), self.headers.clone());
        std::thread::spawn(move || {
            let mut req = agent.delete(&url).header("mcp-session-id", session.as_str());
            for (k, v) in &headers {
                req = req.header(k.as_str(), v.as_str());
            }
            let _ = req.config().timeout_global(Some(Duration::from_secs(3))).build().call();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_found_in_a_stream_of_events() {
        let s = "event: message\ndata: {\"method\":\"ping\",\"id\":2}\n\ndata: {\"id\":1,\ndata: \"result\":1}\n\ndata: {\"id\":2,\"result\":\"x\"}\n";
        assert_eq!(event(s.as_bytes(), 2).unwrap()["result"], "x");
        assert_eq!(event(s.as_bytes(), 1).unwrap()["result"], 1);
        assert_eq!(event(s.as_bytes(), 3), None);
    }
}

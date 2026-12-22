//! The client end of the socket: used by the window and by `lumen run`.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};

use crate::{Frame, PROTOCOL, Request, paths};

pub struct Sender(UnixStream);

impl Sender {
    pub fn send(&mut self, r: &Request) -> Result<()> {
        let mut line = serde_json::to_vec(r)?;
        line.push(b'\n');
        self.0.write_all(&line)?;
        Ok(())
    }
    pub fn try_clone(&self) -> Result<Sender> {
        Ok(Sender(self.0.try_clone()?))
    }
}

pub struct Receiver(BufReader<UnixStream>);

impl Receiver {
    /// Blocks. `None` when the daemon went away.
    pub fn next(&mut self) -> Option<Frame> {
        loop {
            let mut line = String::new();
            if self.0.read_line(&mut line).ok()? == 0 {
                return None;
            }
            // A frame this build does not know is skipped, not fatal.
            if let Ok(f) = serde_json::from_str(&line) {
                return Some(f);
            }
        }
    }
}

pub fn connect(socket: &Path) -> Result<(Sender, Receiver)> {
    let s = UnixStream::connect(socket).with_context(|| format!("no lumend at {}", socket.display()))?;
    let mut tx = Sender(s.try_clone()?);
    tx.send(&Request::Hello { protocol: PROTOCOL })?;
    Ok((tx, Receiver(BufReader::new(s))))
}

/// After an update the old `lumend` may still run. Its frames mean something else to this
/// build, so it is asked to leave, unless a chat is in the middle of something.
fn replace_older(socket: &Path) -> Result<()> {
    let Ok(s) = UnixStream::connect(socket) else { return Ok(()) };
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut tx = Sender(s.try_clone()?);
    let mut lines = BufReader::new(s).lines();
    let state = loop {
        match lines.next() {
            Some(Ok(l)) => match serde_json::from_str::<serde_json::Value>(&l) {
                Ok(mut v) if v["frame"] == "state" => break v["state"].take(),
                _ => continue,
            },
            _ => return Ok(()),
        }
    };
    if state["protocol"] == PROTOCOL {
        return Ok(());
    }
    let busy = state["sessions"].as_array().into_iter().flatten().any(|c| matches!(c["status"].as_str(), Some("working" | "waiting")));
    if busy {
        bail!("Lumen was updated, but its background process from before is still busy with a chat. Finish there, or run: lumen stop");
    }
    tx.send(&Request::Quit)?;
    while let Some(Ok(_)) = lines.next() {}
    // The socket is closed a moment before the process is gone.
    std::thread::sleep(Duration::from_millis(300));
    Ok(())
}

/// Connect, starting `lumend` (next to this binary, or from `PATH`) when it is not there.
/// It gets its own session, so it outlives the window.
pub fn connect_or_start(demo: bool) -> Result<(Sender, Receiver)> {
    let socket = paths::socket();
    replace_older(&socket)?;
    if let Ok(c) = connect(&socket) {
        return Ok(c);
    }
    let sibling = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("lumend"))).filter(|p| p.exists());
    let program = sibling.unwrap_or_else(|| "lumend".into());
    std::fs::create_dir_all(paths::data())?;
    let log = std::fs::File::create(paths::data().join("lumend.log"))?;
    use std::os::unix::process::CommandExt;
    let mut child = Command::new(&program)
        .args(demo.then_some("--demo"))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .process_group(0)
        .spawn()
        .with_context(|| format!("cannot start {}", program.display()))?;
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until {
        if let Ok(c) = connect(&socket) {
            return Ok(c);
        }
        if let Some(st) = child.try_wait()? {
            bail!("lumend stopped right away ({st}). See {}", paths::tilde(paths::data().join("lumend.log")));
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    bail!("lumend did not answer")
}

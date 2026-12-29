//! `/status`: what `lumen doctor` says, for the window.

use lumen_proto::*;

use crate::core::Core;

pub fn checks(core: &Core) -> Vec<Check> {
    let check = |ok: bool, what: &str, more: String| Check { ok, what: what.into(), more };
    let version = std::process::Command::new(std::env::var_os("LUMEN_JCODE").unwrap_or("jcode".into())).arg("--version").output();
    let mut out = vec![match version {
        Ok(o) => check(true, "jcode", String::from_utf8_lossy(&o.stdout).trim().to_owned()),
        Err(e) => check(false, "jcode", e.to_string()),
    }];
    let st = core.st.lock().unwrap();
    out.push(check(st.sandbox.ok, "Sandbox", st.sandbox.detail.clone()));
    let c = &st.conn;
    out.push(match &c.state {
        ConnState::Connected { models } => check(true, "Model", format!("{} at {}, {models} available", c.model, c.endpoint)),
        ConnState::None => check(false, "Model", "Not connected yet".into()),
        ConnState::Checking => check(false, "Model", "Being checked".into()),
        ConnState::Rejected => check(false, "Model", "The key was not accepted".into()),
        ConnState::Unreachable { detail } | ConnState::EngineFailed { detail } => check(false, "Model", detail.clone()),
    });
    for (path, k) in &st.projects {
        out.push(check(true, "Folder", format!("{} ({})", paths::tilde(path), format!("{:?}", k.trust).to_lowercase())));
    }
    out[3..].sort_by(|a, b| a.more.cmp(&b.more));
    out
}

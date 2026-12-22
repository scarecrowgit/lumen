//! Where Lumen keeps things. `LUMEN_HOME` moves all of it (the demo and the tests do).

use std::path::{Path, PathBuf};

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())
}

fn base() -> Option<PathBuf> {
    std::env::var_os("LUMEN_HOME").map(PathBuf::from)
}

/// Instructions, skills, automations, extensions and `settings.toml`.
pub fn config() -> PathBuf {
    match base() {
        Some(b) => b.join("config"),
        None => std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("lumen"),
    }
}

/// History, logs, the engine's own data.
pub fn data() -> PathBuf {
    match base() {
        Some(b) => b.join("data"),
        None => std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("lumen"),
    }
}

/// The personal folder of Claude Code, read but never written. Under `LUMEN_HOME` it is a
/// folder of its own, so a demo never shows the user's real instructions.
pub fn claude() -> PathBuf {
    match base() {
        Some(b) => b.join("claude"),
        None => home().join(".claude"),
    }
}

/// Sockets. Short on purpose: a Unix socket path holds 107 bytes.
pub fn runtime() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    match base() {
        // FNV-1a: several homes can run side by side.
        Some(b) => {
            let h = b.to_string_lossy().bytes().fold(0xcbf29ce484222325u64, |h, c| (h ^ c as u64).wrapping_mul(0x100000001b3));
            dir.join(format!("lumen-{:08x}", h as u32))
        }
        None => dir.join("lumen"),
    }
}

pub fn socket() -> PathBuf {
    runtime().join("lumend.sock")
}

/// `/home/me/code/x` → `~/code/x`.
pub fn tilde(p: impl AsRef<Path>) -> String {
    let p = p.as_ref();
    match p.strip_prefix(home()) {
        Ok(r) if r.as_os_str().is_empty() => "~".into(),
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    }
}

pub fn untilde(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(r) => home().join(r),
        None if p == "~" => home(),
        None => PathBuf::from(p),
    }
}

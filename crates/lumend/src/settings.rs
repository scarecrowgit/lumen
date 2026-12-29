//! `~/.config/lumen/settings.toml`: switches, rules, trusted folders. The one place where a
//! choice made in the window is kept, and it is a plain file.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

use anyhow::{Context, Result};
use lumen_proto::{Mode, Rule, paths};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub ready: bool,
    pub default_mode: Mode,
    pub endpoint: String,
    pub model: String,
    /// For new chats. Empty: the provider decides.
    pub effort: String,
    pub starred_models: BTreeSet<String>,
    pub hidden_models: BTreeSet<String>,
    /// Take the key from this environment variable instead of the stored one.
    pub key_env: String,
    /// Switched off by the user: `skill:/path`, `file:/path`, `server:name`, `part:…`.
    pub off: BTreeSet<String>,
    /// The chosen output style. Empty: none.
    pub style: String,
    /// Extensions switched on. They start off.
    pub extensions: BTreeSet<String>,
    pub recent: Vec<PathBuf>,
    /// Folders opened with "Open without them".
    pub declined: BTreeSet<PathBuf>,
    pub rules: Vec<Rule>,
    /// Ask for a likely next message after each turn.
    pub suggest: bool,
    /// Extension folder → its settings.
    pub values: BTreeMap<String, BTreeMap<String, String>>,
}

pub fn path() -> PathBuf {
    paths::config().join("settings.toml")
}

impl Settings {
    /// A broken file is an error, not a reason to start with defaults: defaults would drop the
    /// user's Block rules.
    pub fn load() -> Result<Settings> {
        match fs::read_to_string(path()) {
            Ok(t) => toml::from_str(&t).with_context(|| format!("{} has an error", paths::tilde(path()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", paths::tilde(path()))),
        }
    }
    pub fn save(&self) -> Result<()> {
        write_atomic(&path(), toml::to_string_pretty(self)?.as_bytes())
    }
    pub fn rules_for(&self, project: &str) -> Vec<Rule> {
        self.rules.iter().filter(|r| r.folder == project).cloned().collect()
    }
}

/// Write next to the file, then rename: a crash never leaves half a file. Links are followed,
/// so a config that is a link into a dotfiles repository stays a link.
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> Result<()> {
    let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let dir = real.parent().context("no folder")?;
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".lumen-{}", crate::files::random()?));
    let done = (|| {
        use std::io::Write;
        fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?.write_all(data)?;
        if let Ok(m) = fs::metadata(&real) {
            fs::set_permissions(&tmp, m.permissions())?;
        }
        fs::rename(&tmp, &real)
    })();
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done.with_context(|| format!("cannot write {}", paths::tilde(path)))
}

/// The model key: a file only the owner can read.
pub fn key_file() -> PathBuf {
    paths::data().join("key")
}

pub fn store_key(key: &str) -> Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let p = key_file();
    fs::create_dir_all(p.parent().unwrap())?;
    let _ = fs::remove_file(&p);
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p)?.write_all(key.as_bytes())?;
    Ok(())
}

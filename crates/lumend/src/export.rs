//! `/export name`: a chat written into a new file of its project.

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::{core::Core, files::Place};

/// → the name it was written under.
pub fn write(core: &Core, chat: &str, file: &str) -> Result<String> {
    let (project, text) = {
        let st = core.st.lock().unwrap();
        let c = st.chats.get(chat).context("The chat is gone")?;
        (c.project.clone(), lumen_proto::export::markdown(&c.title, &c.items))
    };
    let name = name(file)?;
    let root = std::fs::canonicalize(&project).context("The folder of this chat is gone")?;
    // No link is followed and nothing that exists is touched.
    Place::new(Some(&root), &root.join(&name))
        .and_then(|p| p.create(text.as_bytes()))
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => anyhow::anyhow!("{} already exists. Choose another name.", name.display()),
            _ => anyhow::anyhow!("Cannot write {}: {e}", name.display()),
        })?;
    core.refresh();
    Ok(name.display().to_string())
}

/// A plain path below the project: no `..`, and nothing hidden, where automations, skills and
/// git keep what they run.
fn name(file: &str) -> Result<PathBuf> {
    let file = file.trim();
    let mut p = PathBuf::from(file);
    let plain = Path::new(file).components().all(|c| matches!(c, Component::Normal(n) if !n.to_string_lossy().starts_with('.')));
    if file.is_empty() || file.ends_with('/') || !plain {
        bail!("Give the name of a new file in the project, like notes/chat.md");
    }
    if p.extension().is_none() {
        p.set_extension("md");
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_names_below_the_project() {
        assert_eq!(name(" notes/chat ").unwrap(), PathBuf::from("notes/chat.md"));
        assert_eq!(name("a.txt").unwrap(), PathBuf::from("a.txt"));
        for bad in ["", "/etc/x", "../x", "a/../../x", "~/.ssh/x", ".git/hooks/x", "a/.lumen/x", "dir/"] {
            assert!(bad.starts_with('~') || name(bad).is_err(), "{bad}");
        }
    }
}

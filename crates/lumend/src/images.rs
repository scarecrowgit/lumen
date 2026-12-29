//! The pictures of a chat: kept as files beside it, sent with their message, removed with it.

use std::{fs, path::Path};

use anyhow::{Context, Result, bail};
use lumen_proto::{images::*, *};
use sha2::{Digest, Sha256};

use crate::{core::Core, files::Place};

/// What is said when a message is pictures only: an empty message is none.
const ALONE: &str = "Look at the attached image.";

/// What the model is given in words for a message.
pub fn words(text: &str) -> String {
    let (words, names) = split(text);
    if words.is_empty() && !names.is_empty() { ALONE.into() } else { words }
}

/// Keep the pictures of a new message, `sent` with it or named in it with `@`, and name them at
/// its end.
pub fn keep(core: &Core, chat: &str, text: &str, sent: &[String]) -> Result<String> {
    let (words, mut names) = split(text);
    let mut add = |bytes: &[u8]| -> Result<()> {
        if let Some(why) = refused(bytes) {
            bail!("{why}");
        }
        if names.len() >= MOST {
            bail!("A message can have {MOST} pictures at most.");
        }
        let ending = kind(bytes).map(|k| k.1).unwrap_or_default();
        let hash: String = Sha256::digest(bytes).iter().take(8).map(|b| format!("{b:02x}")).collect();
        let name = format!("{hash}.{ending}");
        let file = dir(chat).join(&name);
        fs::create_dir_all(dir(chat)).and_then(|_| fs::write(&file, bytes)).context("Cannot keep the picture")?;
        names.push(name);
        Ok(())
    };
    for s in sent {
        add(&unbase64(s).context("A picture arrived damaged")?)?;
    }
    let mut missed = vec![];
    for (name, bytes) in mentioned(core, chat, &words) {
        if let Err(e) = bytes.and_then(|b| add(&b)) {
            missed.push(format!("{name} was not attached. {e:#}"));
        }
    }
    for text in missed {
        core.chat(chat, |c| c.items.push(Item::Note { text }));
    }
    Ok(join(&words, &names))
}

fn is_picture(name: &str) -> bool {
    let low = name.to_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp"].iter().any(|e| low.ends_with(e))
}

/// `@picture.png`: only names from the list of project files, read through no link.
fn mentioned(core: &Core, chat: &str, words: &str) -> Vec<(String, Result<Vec<u8>>)> {
    let named: Vec<&str> = words.split_whitespace().filter_map(|w| w.strip_prefix('@')).map(|w| w.trim_end_matches([',', '.', ':', ';', '?', '!', ')'])).filter(|w| is_picture(w)).collect();
    if named.is_empty() {
        return vec![];
    }
    let (project, listed) = {
        let st = core.st.lock().unwrap();
        let project = st.chats.get(chat).map(|c| c.project.clone()).unwrap_or_default();
        let files = st.projects.get(&project).map(|k| k.files.clone()).unwrap_or_default();
        (project, files)
    };
    let read = |w: &str| -> Result<Vec<u8>> {
        let root = fs::canonicalize(&project)?;
        let real = fs::canonicalize(root.join(w))?;
        let place = Place::new(Some(&root), &real)?;
        if place.open()?.metadata()?.len() > BIG as u64 {
            bail!("A picture can be 5 MB at most.");
        }
        Ok(place.read()?)
    };
    named.into_iter().filter(|w| listed.iter().any(|f| f == w)).map(|w| (w.to_owned(), read(w))).collect()
}

/// The pictures of a message as (media type, base64), for the engine.
pub fn load(chat: &str, text: &str) -> Vec<(String, String)> {
    split(text)
        .1
        .iter()
        .filter_map(|n| {
            let bytes = fs::read(dir(chat).join(n)).ok()?;
            Some((kind(&bytes)?.0.to_owned(), base64(&bytes)))
        })
        .collect()
}

/// A branch of a chat takes the pictures along.
pub fn copy(from: &str, to: &str) {
    for e in fs::read_dir(dir(from)).into_iter().flatten().flatten() {
        let into = dir(to).join(e.file_name());
        let _ = fs::create_dir_all(dir(to)).and_then(|_| fs::copy(Path::new(&e.path()), into));
    }
}

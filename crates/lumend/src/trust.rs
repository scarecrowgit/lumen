//! Which folders may run things. Trust is tied to the text of the files that run: the whole
//! text is kept, so a change is noticed exactly and can be shown as a diff.

use std::{collections::BTreeMap, fs, path::{Path, PathBuf}};

use anyhow::Result;
use lumen_proto::{ChangedFile, DiffLine, Trust, paths};

use crate::settings::{Settings, write_atomic};

type Files = BTreeMap<String, String>;

fn file(dir: &Path) -> PathBuf {
    // Percent-style escaping keeps different folders apart.
    let name: String = dir
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c.to_string() } else { format!("_{:x}_", c as u32) })
        .collect();
    let name = if name.len() > 200 { format!("{}-{}", &name[..120], &name[name.len() - 70..]) } else { name };
    paths::data().join("trust").join(name + ".json")
}

/// The files as they were approved; `None` if never.
pub fn read(dir: &Path) -> Option<Files> {
    let (path, files): (PathBuf, Files) = serde_json::from_str(&fs::read_to_string(file(dir)).ok()?).ok()?;
    (path == dir).then_some(files)
}

pub fn write(dir: &Path, files: &Files) -> Result<()> {
    write_atomic(&file(dir), &serde_json::to_vec(&(dir, files))?)
}

pub fn forget(dir: &Path) {
    let _ = fs::remove_file(file(dir));
}

pub fn state(project: &Path, set: &Settings) -> (Trust, Vec<ChangedFile>) {
    let now = crate::library::project_files(project);
    match read(project) {
        Some(old) if old == now => (Trust::Trusted, vec![]),
        // Checks that were trusted and vanished go on blocking until the user has looked.
        Some(old) if now.is_empty() && old.values().any(|t| t.contains("gate = true")) => (Trust::Changed, changes(&old, &now)),
        _ if now.is_empty() => (Trust::Nothing, vec![]),
        Some(old) => (Trust::Changed, changes(&old, &now)),
        None if set.declined.contains(project) => (Trust::Declined, vec![]),
        None => (Trust::New, vec![]),
    }
}

pub fn changes(old: &Files, now: &Files) -> Vec<ChangedFile> {
    let mut out = vec![];
    for k in old.keys().chain(now.keys().filter(|k| !old.contains_key(*k))) {
        let (a, b) = (old.get(k), now.get(k));
        if a != b {
            let word = match (a, b) {
                (None, _) => "New",
                (_, None) => "Removed",
                _ => "Changed",
            };
            let blank = String::new();
            out.push(ChangedFile { path: k.clone(), word: word.into(), diff: diff(a.unwrap_or(&blank), b.unwrap_or(&blank), 2) });
        }
    }
    out
}

/// Changed lines with a little context around them.
pub fn diff(a: &str, b: &str, context: usize) -> Vec<DiffLine> {
    let d = similar::TextDiff::from_lines(a, b);
    let mut out = vec![];
    for group in d.grouped_ops(context) {
        for op in group {
            for c in d.iter_changes(&op) {
                let (sign, n) = match c.tag() {
                    similar::ChangeTag::Equal => (' ', c.new_index()),
                    similar::ChangeTag::Insert => ('+', c.new_index()),
                    similar::ChangeTag::Delete => ('-', c.old_index()),
                };
                out.push(DiffLine { sign, n: n.unwrap_or(0) as u32 + 1, text: c.value().trim_end_matches('\n').to_owned() });
            }
        }
    }
    out
}

pub fn count(d: &[DiffLine]) -> (u32, u32) {
    (d.iter().filter(|l| l.sign == '+').count() as u32, d.iter().filter(|l| l.sign == '-').count() as u32)
}

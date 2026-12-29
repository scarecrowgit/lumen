//! A chat as a whole: its name, its place in the list, and its end.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, bail};
use lumen_proto::*;

use crate::{
    core::{Chat, Core},
    engine::Conn,
    tools, turn,
};

pub fn change(core: &Arc<Core>, chat: &str, change: ChatChange) -> Result<()> {
    match change {
        ChatChange::Rename { title } => {
            let title = name_from(&title);
            if title.is_empty() {
                bail!("A chat needs a name");
            }
            edit(core, chat, |c| {
                (c.title, c.renamed) = (title.clone(), true);
                // Undoing a rewind must not bring the old name back.
                if let Some(p) = &mut c.past {
                    p.title = title.clone();
                }
            })
        }
        ChatChange::Pin { on } => edit(core, chat, |c| c.pinned = on),
        ChatChange::Archive { on } => edit(core, chat, |c| {
            c.archived = on;
            // Nothing goes on by itself in a chat that is out of sight.
            if on && (c.goal.take().is_some() | c.repeat.take().is_some()) {
                c.items.push(Item::Note { text: "Goal and loop stopped: the chat was archived".into() });
            }
        }),
        ChatChange::Delete => delete(core, chat),
    }
}

/// An empty chat with its own mode, model and effort; the defaults are left as they are.
pub fn new_chat(core: &Core, project: String, mode: Option<Mode>, model: Option<String>, effort: Option<String>) -> String {
    let mode = mode.unwrap_or_else(|| core.st.lock().unwrap().set.default_mode);
    let id = turn::create(core, turn::New { project, title: String::new(), mode, from_auto: false, on_permission: String::new() });
    core.with(|st| {
        let Some(c) = st.chats.get(&id) else { return };
        let model = model.unwrap_or_else(|| c.model.clone());
        let effort = st.fit(&model, &effort.unwrap_or_else(|| c.effort.clone()));
        if let Some(c) = st.chats.get_mut(&id) {
            (c.model, c.effort) = (model, effort);
        }
    });
    id
}

/// Something is said in an archived chat: it is wanted again.
pub fn wake(core: &Core, chat: &str) {
    if core.st.lock().unwrap().chats.get(chat).is_some_and(|c| c.archived) {
        let _ = edit(core, chat, |c| c.archived = false);
    }
}

/// One line, not too long.
fn name_from(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect()
}

/// Unlike [`Core::chat`] this is not something happening in the chat: its time stays.
fn edit(core: &Core, chat: &str, f: impl FnOnce(&mut Chat)) -> Result<()> {
    core.with(|st| {
        let c = st.chats.get_mut(chat)?;
        c.live.dirty = true;
        f(c);
        Some(())
    })
    .context("The chat is gone")?;
    core.save();
    Ok(())
}

/// Stop what runs, forget the chat, remove its own files. Nothing outside Lumen's data folder.
fn delete(core: &Arc<Core>, chat: &str) -> Result<()> {
    // Its files are found by its id: only one that Lumen gives may name them.
    if chat.is_empty() || !chat.bytes().all(|b| b.is_ascii_digit()) {
        bail!("The chat is gone");
    }
    // Its scripts hear of the end while it is still there.
    if core.st.lock().unwrap().chats.contains_key(chat) {
        crate::automations::session_end(core, chat);
    }
    // So that `save` cannot have the chat in hand and write it back.
    let writing = core.saving.lock().unwrap();
    // Its goal and loop are fields of it; the side question stands beside the chats. What still
    // runs on threads of its own finds no chat any more and ends.
    let mut c = core
        .with(|st| {
            st.sides.remove(chat);
            st.chats.remove(chat)
        })
        .context("The chat is gone")?;
    let data = paths::data();
    let _ = fs::remove_file(data.join("chats").join(format!("{}.json", c.id)));
    drop(writing);
    let jobs: Vec<_> = c.live.jobs.values().cloned().collect();
    jobs.iter().for_each(|j| tools::kill(j));
    // Dropping the senders answers every open question with "no".
    c.live.asks.clear();
    for conn in std::mem::take(&mut c.live.subs).into_iter().chain(c.live.conn.take()) {
        let _ = conn.cancel();
        conn.close();
    }
    let past = c.past.take();
    if let Some(conn) = past.as_ref().and_then(|p| p.conn.as_ref()) {
        Conn::close(conn);
    }
    // What its commands wrote.
    let rows = c.items.iter().chain(past.iter().flat_map(|p| &p.items)).filter_map(|i| match i {
        Item::Tool { id, .. } => Some(*id),
        _ => None,
    });
    for f in rows.map(|id| data.join("out").join(format!("{id}.txt"))).chain(jobs.iter().map(|j| j.out.clone())) {
        if f.starts_with(data.join("out")) {
            let _ = fs::remove_file(f);
        }
    }
    let mut sessions = c.sessions;
    sessions.extend([c.jcode].into_iter().chain(past.map(|p| p.jcode)));
    let _ = fs::remove_dir_all(lumen_proto::images::dir(&c.id));
    let root = data.join("jcode");
    forget_sessions(&root, &sessions);
    // The engine writes a session down once more when it notices that the turn was cut.
    std::thread::spawn(move || {
        for wait in [500, 1500, 5000] {
            std::thread::sleep(std::time::Duration::from_millis(wait));
            forget_sessions(&root, &sessions);
        }
    });
    Ok(())
}

/// A session for one errand: a side question's copy, a helper's. It may hold the whole
/// conversation, so it goes when the errand is over and does not wait for the chat's end.
pub struct Errand {
    core: Arc<Core>,
    chat: Option<String>,
    sid: String,
    conn: Conn,
}

impl Errand {
    pub fn new(core: &Arc<Core>, chat: Option<&str>, sid: &str, conn: &Conn) -> Errand {
        // Should the daemon be killed before the end, deleting the chat still finds it.
        if let Some(c) = chat {
            core.chat(c, |c| c.sessions.push(sid.to_owned()));
        }
        Errand { core: core.clone(), chat: chat.map(str::to_owned), sid: sid.to_owned(), conn: conn.clone() }
    }
}

impl Drop for Errand {
    fn drop(&mut self) {
        let _ = self.conn.cancel();
        self.conn.close();
        let sid = std::mem::take(&mut self.sid);
        if let Some(c) = &self.chat {
            self.core.chat(c, |c| c.sessions.retain(|s| *s != sid));
        }
        std::thread::spawn(move || {
            // The engine may write it down once more after the connection is closed.
            for wait in [0, 500, 1500, 5000] {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                forget_sessions(&paths::data().join("jcode"), std::slice::from_ref(&sid));
            }
        });
    }
}

/// Before the engine starts: sessions no chat goes on in, left when the daemon ended before an
/// [`Errand`] was cleared away. The engine's folder is Lumen's own, nobody else's sessions are there.
pub fn tidy(core: &Core) {
    let data = paths::data();
    let wanted = {
        let st = core.st.lock().unwrap();
        // A chat that could not be read may still need its session.
        let known = |f: &Path| f.extension().is_none_or(|e| e != "json") || f.file_stem().is_some_and(|s| st.chats.contains_key(&*s.to_string_lossy()));
        if !fs::read_dir(data.join("chats")).is_ok_and(|d| d.flatten().all(|f| known(&f.path()))) {
            return;
        }
        st.chats.values().flat_map(|c| [Some(c.jcode.clone()), c.past.as_ref().map(|p| p.jcode.clone())]).flatten().collect::<Vec<_>>()
    };
    let there = fs::read_dir(data.join("jcode/jcode/sessions")).into_iter().flatten().flatten().map(|f| f.file_name().to_string_lossy().into_owned());
    let left = unwanted(there, &wanted);
    if !left.is_empty() {
        forget_sessions(&data.join("jcode"), &left);
    }
}

fn unwanted(files: impl Iterator<Item = String>, wanted: &[String]) -> Vec<String> {
    let mut v: Vec<String> = files.filter(|f| f.starts_with("session_")).map(|f| f.split('.').next().unwrap_or("").to_owned()).filter(|s| !wanted.contains(s)).collect();
    v.sort();
    v.dedup();
    v
}

/// The engine's own record of a chat: files and folders named after one of its sessions.
fn forget_sessions(root: &Path, sessions: &[String]) {
    let mine = |name: &str| sessions.iter().any(|s| s.len() > 8 && name.strip_prefix(s.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')));
    let mut todo: Vec<(PathBuf, usize)> = vec![(root.to_owned(), 5)];
    while let Some((dir, depth)) = todo.pop() {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let (Ok(kind), name) = (e.file_type(), e.file_name().to_string_lossy().into_owned()) else { continue };
            // Never through a link.
            if mine(&name) {
                let _ = if kind.is_dir() { fs::remove_dir_all(e.path()) } else { fs::remove_file(e.path()) };
            } else if kind.is_dir() && depth > 0 {
                todo.push((e.path(), depth - 1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sessions_no_chat_goes_on_in_are_left_over() {
        let there = ["session_a_1.json", "session_a_1.journal.jsonl", "session_b_2.json", "session_b_2.bak", "index.db"].map(String::from);
        assert_eq!(unwanted(there.into_iter(), &["session_a_1".into(), String::new()]), ["session_b_2"]);
    }

    #[test]
    fn only_the_files_of_the_chats_own_sessions_go() {
        let d = std::env::temp_dir().join(format!("lumen-manage-{}", std::process::id()));
        fs::create_dir_all(d.join("sessions/session_abc_123456_dir")).unwrap();
        let put = |f: &str| fs::write(d.join("sessions").join(f), "x").unwrap();
        ["session_abc_123456.json", "session_abc_123456.journal.jsonl", "session_abc_1234567.json", "other.json"].map(put);
        forget_sessions(&d, &["session_abc_123456".into(), String::new()]);
        let mut left: Vec<String> = fs::read_dir(d.join("sessions")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        let _ = fs::remove_dir_all(&d);
        assert_eq!(left, ["other.json", "session_abc_1234567.json", "session_abc_123456_dir"]);
        assert_eq!(name_from("  a\n  name "), "a name");
    }
}

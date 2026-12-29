//! Questions on the side: a copy of the chat's session without any tool. The chat itself does not
//! change. `/btw` uses it, and so does whatever else has to judge a conversation.

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};
use lumen_proto::*;

use crate::{context, core::Core, turn, usage};

const ASIDE: &str = "A side question, not a task: answer it briefly from what was said. You have no tools.";

/// Ask and wait for the whole answer. `chat` is `None` where nothing was said yet. `each` sees
/// the answer grow and says whether it is still wanted.
pub fn ask(core: &Arc<Core>, chat: Option<&str>, project: &str, question: &str, mut each: impl FnMut(&str) -> bool) -> Result<String> {
    let (project, told) = match chat {
        Some(c) => core.chat(c, |c| (c.project.clone(), c.told.clone())).context("The chat is gone")?,
        None => (project.to_owned(), String::new()),
    };
    let copy = match chat {
        Some(c) => turn::copy_session(core, c)?,
        None => None,
    };
    if let (Some(c), Some(sid)) = (chat, &copy) {
        remember(core, c, sid);
    }
    let (conn, events) = core.open_engine()?;
    let r = (|| {
        let body = match &copy {
            Some(sid) => {
                conn.attach(sid)?;
                question.to_owned()
            }
            None => {
                let lib = core.st.lock().unwrap().lib(&project);
                let sid = conn.create(&context::system(&lib, &project))?;
                chat.iter().for_each(|c| remember(core, c, &sid));
                told + question
            }
        };
        conn.configure(&[], false)?;
        if let Some(c) = chat {
            turn::tune(core, c, Some(&conn))?;
        }
        conn.send(&body, Some(ASIDE))?;
        let (mut text, mut id) = (String::new(), String::new());
        let mut tally = usage::Tally::default();
        loop {
            let v = events.recv_timeout(Duration::from_secs(180)).context("No answer came")?;
            chat.iter().for_each(|c| tally.see(core, c, &v));
            match v["ev"].as_str().unwrap_or("") {
                ev @ ("text_delta" | "text_replace") => {
                    let m = v["message_id"].as_str().unwrap_or("");
                    if m != id || ev == "text_replace" {
                        id = m.into();
                        text.clear();
                    }
                    text += v["text"].as_str().unwrap_or("");
                    if !each(&text) {
                        bail!("Closed");
                    }
                }
                "tool_call" => conn.tool_result(v["call_id"].as_str().unwrap_or(""), "There are no tools here. Answer in words.", true)?,
                "error" => bail!("{}", v["message"].as_str().unwrap_or("the model did not answer")),
                "turn_done" => return Ok(text.trim().to_owned()),
                _ => {}
            }
        }
    })();
    let _ = conn.cancel();
    conn.close();
    r
}

/// So that deleting the chat takes what jcode wrote for the question along.
fn remember(core: &Core, chat: &str, sid: &str) {
    core.chat(chat, |c| c.sessions.push(sid.to_owned()));
}

/// `/btw`: the answer grows in the card above the field.
pub fn btw(core: &Arc<Core>, chat: Option<String>, project: &str, question: &str) {
    let question = question.trim().to_owned();
    if question.is_empty() {
        return;
    }
    let key = chat.clone().unwrap_or_else(|| project.to_owned());
    let id = core.with(|st| {
        let id = st.id();
        st.sides.insert(key.clone(), Side { id, question: question.clone(), ..Default::default() });
        id
    });
    let (core, project) = (core.clone(), project.to_owned());
    std::thread::spawn(move || {
        // Closed, or another question since: this one is not wanted any more.
        let put = |f: &dyn Fn(&mut Side)| core.with(|st| st.sides.get_mut(&key).filter(|s| s.id == id).map(f).is_some());
        let r = ask(&core, chat.as_deref(), &project, &question, |t| put(&|s| s.answer = t.to_owned()));
        put(&|s| {
            s.done = true;
            match &r {
                Ok(t) => s.answer = t.clone(),
                Err(e) => s.error = format!("{e:#}"),
            }
        });
    });
}

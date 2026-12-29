//! "Suggest the next message": after a turn a side question for what the user would likely write.
//! Only while it is switched on. A goal writes the next message itself, so there is none then.

use std::sync::Arc;

use crate::{core::Core, side, turn};

const QUESTION: &str = "What would the user most likely write next? Answer with that message alone, on one line. If nothing is likely, answer `none`.";

pub fn after_turn(core: &Arc<Core>, chat: &str) {
    let due = {
        let st = core.st.lock().unwrap();
        st.chats.get(chat).filter(|c| {
            let l = &c.live;
            st.set.suggest && c.goal.is_none() && c.queue.is_empty() && l.late.is_empty() && l.asks.is_empty() && !l.busy && !l.asked && !l.errored && !c.from_auto
        })
        .map(|c| (c.project.clone(), c.live.serial))
    };
    let Some((project, serial)) = due else { return };
    let (core, chat) = (core.clone(), chat.to_owned());
    std::thread::spawn(move || {
        let wanted = || {
            let st = core.st.lock().unwrap();
            st.set.suggest && st.chats.get(&chat).is_some_and(|c| c.live.serial == serial && !turn::stopped(c))
        };
        let Ok(answer) = side::ask(&core, Some(&chat), &project, QUESTION, |_| wanted()) else { return };
        let Some(text) = line(&answer) else { return };
        if wanted() {
            core.chat(&chat, |c| c.live.suggestion = text);
        }
    });
}

/// The first line of the answer, without the marks a model likes around it.
fn line(answer: &str) -> Option<String> {
    let l = answer.lines().map(str::trim).find(|l| !l.is_empty())?.trim_matches(['"', '`', '*', '\'']).trim();
    (!l.is_empty() && !l.trim_end_matches('.').eq_ignore_ascii_case("none") && l.chars().count() <= 200).then(|| l.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_suggestion_is_one_plain_line_or_nothing() {
        assert_eq!(line("\n\"Run the tests\"\nwhy"), Some("Run the tests".into()));
        assert_eq!(line("None."), None);
        assert_eq!(line(&"a".repeat(201)), None);
    }
}

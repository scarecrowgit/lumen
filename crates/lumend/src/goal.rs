//! `/goal`: after each finished turn a side question judges from the conversation whether the
//! condition is met; if not, the agent goes on with the reason. It waits while something waits for
//! the user, and after a restart until the user's next turn.

use std::sync::Arc;

use anyhow::{Context, Result};
use lumen_proto::*;

use crate::{core::Core, side, turn};

const MOST_TURNS: u32 = 25;

#[derive(Debug, PartialEq)]
enum Verdict {
    Met,
    Missing,
    Impossible,
}

pub fn set(core: &Arc<Core>, chat: &str, condition: &str) -> Result<()> {
    let condition: String = condition.chars().take(4000).collect();
    let idle = core
        .chat(chat, |c| {
            let idle = !c.live.busy && c.live.asks.is_empty();
            // Set in the middle of a turn, that turn already counts.
            c.goal = Some(Goal { condition: condition.clone(), turns: 1, since: c.turn + idle as u32, ..Default::default() });
            idle
        })
        .context("The chat is gone")?;
    if idle { turn::send(core, chat, &condition, false) } else { Ok(()) }
}

pub fn clear(core: &Core, chat: &str) {
    core.chat(chat, |c| {
        if c.goal.take().is_some() {
            c.items.push(Item::Note { text: "Goal stopped".into() });
        }
    });
}

pub fn after_turn(core: &Arc<Core>, chat: &str) {
    let due = core.chat(chat, |c| {
        let goal = c.goal.as_mut()?;
        if c.live.errored {
            c.goal = None;
            c.items.push(Item::Note { text: "Goal ended after an error".into() });
            return None;
        }
        let waits = c.live.busy || c.live.compacting || c.live.asked || !c.live.asks.is_empty() || !c.queue.is_empty() || !c.live.late.is_empty();
        (!waits && !goal.checking).then(|| {
            goal.checking = true;
            (goal.condition.clone(), c.project.clone(), c.live.serial, c.live.stops)
        })
    });
    let Some(Some((condition, project, serial, stops))) = due else { return };
    let (core, chat) = (core.clone(), chat.to_owned());
    std::thread::spawn(move || {
        let question = format!(
            "Is this goal met? Judge only from the conversation above.\nGoal: {condition}\nAnswer with one line: `yes: why`, `no: what is still missing` or `impossible: why`."
        );
        let wanted = |core: &Core| core.st.lock().unwrap().chats.get(&chat).is_some_and(|c| c.live.stops == stops && c.live.serial == serial && c.goal.is_some());
        let answer = side::ask(&core, Some(&chat), &project, &question, |_| wanted(&core));
        let judged = answer.map_err(|e| format!("{e:#}")).and_then(|a| parse(&a).ok_or(format!("it answered: {}", a.chars().take(200).collect::<String>())));
        // Nothing else has happened since the turn that was judged, and it is the same goal.
        let same = |c: &crate::core::Chat| c.live.stops == stops && c.live.serial == serial && !c.live.busy && c.goal.as_ref().is_some_and(|g| g.condition == condition);
        let next = core.chat(&chat, |c| {
            if let Some(g) = c.goal.as_mut().filter(|g| g.condition == condition) {
                g.checking = false;
            }
            if !same(c) {
                return None;
            }
            match &judged {
                Ok((Verdict::Met, why)) => end(c, "Goal met", why),
                Ok((Verdict::Impossible, why)) => end(c, "Goal cannot be met", why),
                Err(why) => end(c, "Goal ended, the check failed", why),
                Ok((Verdict::Missing, why)) if c.goal.as_ref().is_some_and(|g| g.turns >= MOST_TURNS) => end(c, "Goal stopped after 25 turns", why),
                Ok((Verdict::Missing, why)) => return Some(why.clone()),
            }
            None
        });
        if let Some(Some(why)) = next {
            let text = format!("The goal is not met yet: {why}\nThe goal: {condition}\nGo on.");
            turn::begin_when(&core, &chat, text, false, |c| {
                let go = same(c);
                if go && let Some(g) = &mut c.goal {
                    (g.turns, g.reason) = (g.turns + 1, why.clone());
                    // A check of `turn.end` has its five tries in each turn of the goal.
                    c.live.continued = 0;
                    c.items.push(Item::Note { text: format!("Goal not met yet: {why}") });
                }
                go
            });
        } else if core.st.lock().unwrap().chats.get(&chat).is_some_and(|c| c.live.serial != serial) {
            // A turn that ended while this check ran found it in the way: judge that one now.
            after_turn(&core, &chat);
        }
        core.save();
    });
}

fn end(c: &mut crate::core::Chat, word: &str, why: &str) {
    c.goal = None;
    let text = if why.is_empty() { word.to_owned() } else { format!("{word}: {why}") };
    c.items.push(Item::Note { text });
}

/// "**No:** two tests still fail" → (Missing, "two tests still fail")
fn parse(answer: &str) -> Option<(Verdict, String)> {
    let plain = |c: char| c.is_whitespace() || "*_#>`\"'".contains(c);
    let line = answer.trim_start_matches(plain);
    let word: String = line.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let verdict = match word.to_ascii_lowercase().as_str() {
        "yes" => Verdict::Met,
        "no" => Verdict::Missing,
        "impossible" => Verdict::Impossible,
        _ => return None,
    };
    let why = line[word.len()..].trim_start_matches(|c: char| plain(c) || ":,.;-".contains(c));
    let why = why.lines().next().unwrap_or("").trim_end_matches(plain);
    Some((verdict, why.chars().take(400).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verdict_is_read_or_refused() {
        assert_eq!(parse("**No:** two tests fail\nmore"), Some((Verdict::Missing, "two tests fail".into())));
        assert_eq!(parse("yes"), Some((Verdict::Met, String::new())));
        assert_eq!(parse(" Impossible - no network"), Some((Verdict::Impossible, "no network".into())));
        assert_eq!(parse("Nothing is done"), None);
        assert_eq!(parse("I think so"), None);
    }
}

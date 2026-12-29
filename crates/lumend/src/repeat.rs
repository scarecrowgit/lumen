//! `/loop`: the same words again and again, each time the chat is idle and the time has come.
//! One per chat, kept over a restart, gone after three days.

use std::sync::Arc;

use anyhow::{Context, Result, bail};
use lumen_proto::*;

use crate::{core::{Chat, Core}, turn};

const LIFE_MS: u64 = 3 * 86_400_000;

/// "30s", "5m", "2h" → seconds, from half a minute to a day.
pub fn interval(t: &str) -> Result<u64> {
    let s = [('s', 1), ('m', 60), ('h', 3600)]
        .iter()
        .find_map(|(unit, each)| t.trim().strip_suffix(*unit)?.parse::<u64>().ok()?.checked_mul(*each))
        .filter(|s| (30..=86_400).contains(s));
    s.with_context(|| format!("{t} is not a time from 30s to 24h, like 5m or 2h"))
}

/// Words for `chat` every `every`; an empty `every` ends it.
pub fn set(core: &Core, chat: &str, every: &str, text: &str) -> Result<()> {
    if every.is_empty() {
        core.chat(chat, |c| {
            if c.repeat.take().is_some() {
                c.items.push(Item::Note { text: "Loop stopped".into() });
            }
        });
        return Ok(());
    }
    let every_s = interval(every)?;
    let text = text.trim().to_owned();
    if text.is_empty() {
        bail!("Say what to send: /loop 5m check the build");
    }
    let now = now_ms();
    core.chat(chat, |c| {
        c.repeat = Some(Repeat { text, every: every.trim().into(), every_s, next_ms: now + every_s * 1000, until_ms: now + LIFE_MS, since: c.turn })
    })
    .context("The chat is gone")
}

fn idle(c: &Chat) -> bool {
    !c.live.busy && !c.live.compacting && c.live.asks.is_empty() && c.queue.is_empty() && c.live.late.is_empty()
}

/// Once a second.
pub fn tick(core: &Arc<Core>) {
    let now = now_ms();
    let due: Vec<(String, bool)> = {
        let st = core.st.lock().unwrap();
        // Without a model the turn would only fail: it waits.
        let ready = matches!(st.conn.state, ConnState::Connected { .. });
        st.chats
            .values()
            .filter_map(|c| {
                let r = c.repeat.as_ref()?;
                let over = now >= r.until_ms;
                (over || ready && now >= r.next_ms && idle(c)).then(|| (c.id.clone(), over))
            })
            .collect()
    };
    for (chat, over) in due {
        if over {
            core.chat(&chat, |c| {
                c.repeat = None;
                c.items.push(Item::Note { text: "Loop ended after 3 days".into() });
            });
            continue;
        }
        let Some(text) = core.st.lock().unwrap().chats.get(&chat).and_then(|c| Some(c.repeat.as_ref()?.text.clone())) else { continue };
        turn::begin_when(core, &chat, text.clone(), true, |c| {
            let go = idle(c) && c.repeat.as_ref().is_some_and(|r| r.text == text && now >= r.next_ms);
            if go && let Some(r) = &mut c.repeat {
                r.next_ms = now + r.every_s * 1000;
            }
            go
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_from_half_a_minute_to_a_day() {
        assert_eq!(["30s", "5m", "2h", "24h"].map(|t| interval(t).unwrap()), [30, 300, 7200, 86400]);
        for bad in ["29s", "25h", "5", "m", "", "-5m", "5d", "1.5h", "5м"] {
            assert!(interval(bad).is_err(), "{bad}");
        }
    }
}

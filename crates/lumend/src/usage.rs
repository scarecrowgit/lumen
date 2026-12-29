//! What a chat has spent: jcode sends the tokens of every call to the provider.

use lumen_proto::Spent;
use serde_json::Value;

use crate::{core::Core, engine};

/// The events of one connection, as far as they tell what was spent. jcode reports a call's
/// tokens more than once, so only the latest report of a call counts, when the call is over.
#[derive(Default)]
pub struct Tally(Option<Value>, Option<String>);

impl Tally {
    /// For a connection that asks another model than the chat's: a kind of agent may.
    pub fn of(model: Option<String>) -> Tally {
        Tally(None, model)
    }

    pub fn see(&mut self, core: &Core, chat: &str, v: &Value) {
        if let Some(done) = self.take(v) {
            count(core, chat, self.1.as_deref(), &done);
        }
    }

    fn take(&mut self, v: &Value) -> Option<Value> {
        match v["ev"].as_str().unwrap_or("") {
            "token_usage" => {
                self.0 = Some(v.clone());
                None
            }
            "tool_call" | "turn_done" | "error" => self.0.take(),
            "connection_phase" if v["phase"] == "sending request" => self.0.take(),
            _ => None,
        }
    }
}

fn count(core: &Core, chat: &str, other: Option<&str>, v: &Value) {
    core.with(|st| {
        let anthropic = engine::is_anthropic(&st.conn.endpoint);
        let chosen = st.conn.model.clone();
        let Some(c) = st.chats.get_mut(chat) else { return };
        let own = if c.model.is_empty() { chosen } else { c.model.clone() };
        let model = other.map_or(own, str::to_owned);
        add(&mut c.spent, &model, v, anthropic);
        c.live.dirty = true;
    });
}

fn add(spent: &mut Vec<Spent>, model: &str, v: &Value, anthropic: bool) {
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    let (input, read, write) = (n("input"), n("cache_read_input"), n("cache_creation_input"));
    // Anthropic counts cached input apart, OpenAI inside `input`.
    let fresh = if anthropic { input } else { input.saturating_sub(read + write) };
    let at = spent.iter().position(|s| s.model == model).unwrap_or_else(|| {
        spent.push(Spent { model: model.to_owned(), ..Default::default() });
        spent.len() - 1
    });
    let s = &mut spent[at];
    s.input += fresh;
    s.cache_read += read;
    s.cache_write += write;
    s.output += n("output");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_call_counts_once_however_often_it_is_reported() {
        let ev = |ev: &str, output: u64| json!({"ev": ev, "output": output, "phase": "sending request"});
        let mut t = Tally::default();
        let seen: Vec<u64> = [ev("token_usage", 1), ev("text_done", 0), ev("token_usage", 7), ev("tool_call", 0), ev("connection_phase", 0), ev("token_usage", 3), ev("turn_done", 0)]
            .iter()
            .filter_map(|v| Some(t.take(v)?["output"].as_u64()?))
            .collect();
        assert_eq!(seen, [7, 3]);
    }

    #[test]
    fn cached_input_is_counted_once_whoever_reports_it() {
        let mut s = vec![];
        add(&mut s, "a", &json!({"input": 10, "output": 2, "cache_read_input": 100, "cache_creation_input": 5}), true);
        add(&mut s, "a", &json!({"input": 115, "output": 3, "cache_read_input": 100, "cache_creation_input": 5}), false);
        add(&mut s, "b", &json!({"input": 1, "output": 1}), false);
        assert_eq!(s[0], Spent { model: "a".into(), input: 20, cache_read: 200, cache_write: 10, output: 5 });
        assert_eq!((s.len(), s[1].input), (2, 1));
    }
}

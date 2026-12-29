//! What the user has said before, for going back to it from the message field.

use lumen_proto::*;

use crate::core::Core;

/// As many as anyone goes back through.
const MOST: usize = 200;

/// Messages of the chats of a folder, oldest first.
pub fn said(core: &Core, project: &str) -> Vec<String> {
    let rows: Vec<(u64, String)> = {
        let st = core.st.lock().unwrap();
        st.chats
            .values()
            .filter(|c| c.project == project)
            .flat_map(|c| &c.items)
            .filter_map(|i| match i {
                // Pictures belong to their own chat.
                Item::User { text, at_ms, .. } => Some((*at_ms, lumen_proto::images::split(text).0)).filter(|r| !r.1.is_empty()),
                _ => None,
            })
            .collect()
    };
    ordered(rows)
}

/// By time; the same thing said again counts once, at its latest.
fn ordered(mut rows: Vec<(u64, String)>) -> Vec<String> {
    rows.sort_by_key(|r| r.0);
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<String> = rows.into_iter().rev().map(|r| r.1).filter(|t| seen.insert(t.clone())).take(MOST).collect();
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oldest_first_and_each_once() {
        let r = |at, t: &str| (at, t.to_owned());
        assert_eq!(ordered(vec![r(3, "a"), r(1, "a"), r(2, "b"), r(4, "c")]), ["b", "a", "c"]);
    }
}

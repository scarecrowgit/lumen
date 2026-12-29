//! Search over the words of every chat, archived ones too.

use lumen_proto::*;

use crate::core::Core;

/// Per chat, and in all.
const EACH: usize = 3;
const MOST: usize = 20;

struct Doc {
    session: String,
    title: String,
    project: String,
    archived: bool,
    rows: Vec<(usize, String)>,
}

/// The texts are copied under the lock and searched without it. Newest chats first.
pub fn find(core: &Core, query: &str) -> Vec<Hit> {
    let docs: Vec<Doc> = {
        let st = core.st.lock().unwrap();
        st.chats
            .values()
            .rev()
            .map(|c| Doc {
                session: c.id.clone(),
                title: c.title.clone(),
                project: c.project.clone(),
                archived: c.archived,
                rows: c.items.iter().enumerate().filter_map(|(n, i)| Some((n, words(i)?))).collect(),
            })
            .collect()
    };
    hits(&docs, query)
}

fn words(i: &Item) -> Option<String> {
    match i {
        Item::User { text, .. } | Item::Text { text } | Item::Plan { text } => Some(text.clone()),
        Item::Tool { target, .. } => Some(target.clone()),
        Item::Question { text, options, .. } => Some(options.iter().fold(text.clone(), |all, o| format!("{all}\n{}", o.label))),
        _ => None,
    }
}

fn hits(docs: &[Doc], query: &str) -> Vec<Hit> {
    let q = query.trim().to_lowercase();
    if q.chars().count() < 2 {
        return vec![];
    }
    let mut out = vec![];
    for d in docs {
        // The latest mention is the one looked for most often.
        let found = d.rows.iter().rev().filter_map(|(row, text)| Some((*row, snippet(text, &q)?))).take(EACH);
        out.extend(found.map(|(row, line)| Hit { session: d.session.clone(), title: d.title.clone(), project: d.project.clone(), row, line, archived: d.archived }));
        if out.len() >= MOST {
            break;
        }
    }
    out.truncate(MOST);
    out
}

/// The line that holds `q` (given in lower case), cut to a part around it.
fn snippet(text: &str, q: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let low = l.to_lowercase();
        let at = low[..low.find(q)?].chars().count();
        let from = at.saturating_sub(24);
        let part: String = l.chars().skip(from).take(90).collect();
        let more = l.chars().count() > from + 90;
        Some(format!("{}{}{}", if from > 0 { "…" } else { "" }, part.trim(), if more { "…" } else { "" }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_found_line_is_shown_around_the_word() {
        let d = Doc { session: "1".into(), title: "t".into(), project: "p".into(), archived: true, rows: vec![(0, "Первая\nЖдём ОТВЕТ от них".into()), (2, "no".into()), (3, format!("{}needle{}", "a ".repeat(60), " b".repeat(60)))] };
        let docs = [d];
        let h = hits(&docs, "ответ");
        assert_eq!((h.len(), h[0].row, h[0].line.as_str(), h[0].archived), (1, 0, "Ждём ОТВЕТ от них", true));
        let h = hits(&docs, "NEEDLE");
        assert!(h[0].line.starts_with('…') && h[0].line.ends_with('…') && h[0].line.contains("needle"), "{}", h[0].line);
        assert!(hits(&docs, "n").is_empty() && hits(&docs, "absent").is_empty());
    }
}

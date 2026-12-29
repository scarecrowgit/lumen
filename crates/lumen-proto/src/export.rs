//! A chat as Markdown: what `/export` writes.

use crate::Item;

/// What was said, and a line for what was done. Checks, questions and notes stay out.
pub fn markdown(title: &str, items: &[Item]) -> String {
    let mut out = format!("# {}\n", if title.is_empty() { "New chat" } else { title });
    let mut tools = false;
    for i in items {
        let (part, tool) = match i {
            Item::User { text, .. } => (format!("## You\n\n{text}\n"), false),
            Item::Text { text } => (format!("## Answer\n\n{}\n", text.trim_end()), false),
            Item::Plan { text } => (format!("## Plan\n\n{}\n", text.trim_end()), false),
            Item::Question { text, options, .. } => {
                let options: String = options.iter().map(|o| format!("- {}\n", format!("{}: {}", o.label, o.about).trim_end_matches([':', ' ']))).collect();
                (format!("## Question\n\n{text}\n{}{options}", if options.is_empty() { "" } else { "\n" }), false)
            }
            Item::Tool { verb, target, count, .. } => (format!("- {}\n", format!("{verb} {} {count}", target.replace('\n', " ")).trim_end()), true),
            _ => continue,
        };
        // Lines of one list stand together.
        if !(tool && tools) {
            out.push('\n');
        }
        out += &part;
        tools = tool;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_said_and_done() {
        let tool = Item::Tool { id: 1, verb: "Read".into(), target: "a.rs".into(), count: String::new(), tag: String::new(), state: Default::default(), started_ms: 0, took_ms: 0, detail: crate::Detail::None, job: None };
        let items = [Item::User { text: "hi".into(), turn: 1, at_ms: 0 }, tool.clone(), tool, Item::Note { text: "no".into() }, Item::Text { text: "done\n".into() }];
        assert_eq!(markdown("T", &items), "# T\n\n## You\n\nhi\n\n- Read a.rs\n- Read a.rs\n\n## Answer\n\ndone\n");
        let choice = crate::Choice { label: "SQLite".into(), about: String::new() };
        let cards = [Item::Plan { text: "1. do".into() }, Item::Question { text: "Which?".into(), options: vec![choice], multiple: false }];
        assert_eq!(markdown("", &cards), "# New chat\n\n## Plan\n\n1. do\n\n## Question\n\nWhich?\n\n- SQLite\n");
    }
}

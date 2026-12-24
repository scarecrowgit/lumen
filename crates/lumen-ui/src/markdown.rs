//! The Markdown agents write: paragraphs, headings, lists, tasks, tables, code, `code`, **bold**,
//! *italic*, ~~struck~~, links. Anything else stays as the text it is.

use gpui::{Div, FontStyle, FontWeight, Hsla, ParentElement, StrikethroughStyle, Styled, TextRun, UnderlineStyle, div, font, prelude::FluentBuilder, px};

use crate::{select, theme::*};

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text(Vec<Span>),
    Heading(u8, Vec<Span>),
    /// Indent level, marker, text.
    Item(u8, String, Vec<Span>),
    Code(String),
    Quote(Vec<Span>),
    /// Columns that stand on the right (numbers), then the rows, the heading first.
    Table(Vec<bool>, Vec<Vec<Vec<Span>>>),
    Rule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Bold,
    Italic,
    Struck,
    Code,
    Link,
}

pub type Span = (Kind, String);

/// "| a | b |" → "a", "b". A bar inside `code` or after a backslash is a part of the cell.
fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let (mut out, mut cell, mut code, mut chars) = (vec![], String::new(), false, t.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => cell.push(chars.next().unwrap()),
            '|' if !code => out.push(std::mem::take(&mut cell).trim().to_owned()),
            _ => {
                code ^= c == '`';
                cell.push(c);
            }
        }
    }
    if !cell.trim().is_empty() {
        out.push(cell.trim().to_owned());
    }
    out
}

/// "|---|--:|" → which columns stand on the right.
fn table_rule(line: &str) -> Option<Vec<bool>> {
    let c = cells(line);
    let ok = |c: &String| c.contains('-') && c.trim_matches(':').bytes().all(|b| b == b'-');
    (line.contains('|') && !c.is_empty() && c.iter().all(ok)).then(|| c.iter().map(|c| c.ends_with(':') && !c.starts_with(':')).collect())
}

pub fn parse(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = vec![];
    let mut code: Option<String> = None;
    let mut para = String::new();
    fn flush(para: &mut String, out: &mut Vec<Block>) {
        if !para.is_empty() {
            out.push(Block::Text(spans(&std::mem::take(para))));
        }
    }
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let t = line.trim_start();
        if let Some(c) = &mut code {
            if t.starts_with("```") {
                out.push(Block::Code(code.take().unwrap().trim_end().to_owned()));
            } else {
                c.push_str(line);
                c.push('\n');
            }
            continue;
        }
        let hashes = t.bytes().take_while(|b| *b == b'#').count();
        let marker = t
            .strip_prefix("- ")
            .or(t.strip_prefix("* "))
            .or(t.strip_prefix("• "))
            .map(|r| ("•".to_owned(), r))
            .or_else(|| {
                let n = t.bytes().take_while(u8::is_ascii_digit).count();
                let r = t[n..].strip_prefix(". ").or(t[n..].strip_prefix(") "))?;
                (1..4).contains(&n).then(|| (format!("{}.", &t[..n]), r))
            });
        let rule = t.contains('|').then(|| lines.peek().and_then(|n| table_rule(n))).flatten().filter(|r| r.len() == cells(t).len());
        if let Some(right) = rule {
            flush(&mut para, &mut out);
            lines.next();
            let row = |l: &str| {
                let mut c: Vec<_> = cells(l).iter().map(|c| spans(c)).collect();
                c.resize(right.len(), vec![]);
                c
            };
            let mut rows = vec![row(t)];
            while let Some(l) = lines.next_if(|l| l.contains('|')) {
                rows.push(row(l));
            }
            out.push(Block::Table(right, rows));
        } else if t.starts_with("```") {
            flush(&mut para, &mut out);
            code = Some(String::new());
        } else if t.is_empty() {
            flush(&mut para, &mut out);
        } else if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            flush(&mut para, &mut out);
            out.push(Block::Heading(hashes as u8, spans(t[hashes..].trim())));
        } else if t.len() >= 3 && t.bytes().all(|b| b == b'-' || b == b'*') {
            flush(&mut para, &mut out);
            out.push(Block::Rule);
        } else if let Some((m, r)) = marker {
            flush(&mut para, &mut out);
            let (m, r) = match r.split_at_checked(4) {
                Some(("[ ] ", r)) => ("☐".into(), r),
                Some(("[x] " | "[X] ", r)) => ("☑".into(), r),
                _ => (m, r),
            };
            out.push(Block::Item(((line.len() - t.len()) / 2).min(4) as u8, m, spans(r)));
        } else if let Some(r) = t.strip_prefix('>') {
            flush(&mut para, &mut out);
            // The lines of one quote belong together.
            let mut all = r.trim().to_owned();
            while let Some(l) = lines.next_if(|l| l.trim_start().starts_with('>')) {
                all = format!("{all}\n{}", l.trim_start()[1..].trim());
            }
            out.push(Block::Quote(spans(&all)));
        } else {
            if !para.is_empty() {
                para.push('\n');
            }
            para.push_str(line);
        }
    }
    flush(&mut para, &mut out);
    // An open fence: the answer is still being written.
    if let Some(c) = code {
        out.push(Block::Code(c.trim_end().to_owned()));
    }
    out
}

/// What stands between `mark` and the next one: "*a*" → "a". Marks with a space inside, or in the
/// middle of a word (`snake_case`, `2*3*4`, `__init__.py`), are only characters.
fn between<'a>(rest: &'a str, mark: &str, before: Option<char>) -> Option<(&'a str, &'a str)> {
    let r = rest.strip_prefix(mark)?;
    let one = mark.len() == 1;
    let line = mark.starts_with('_');
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    // A single mark is single: "**/" opens no "*".
    if r.starts_with(char::is_whitespace) || one && r.starts_with(mark) || (one || line) && word(before) {
        return None;
    }
    let end = r.match_indices(mark).map(|m| m.0).find(|e| {
        let after = &r[e + mark.len()..];
        let name = line && after.strip_prefix('.').is_some_and(|a| word(a.chars().next()));
        *e > 0 && !r[..*e].ends_with(|c: char| c.is_whitespace() || c == '\\') && !((one || line) && word(after.chars().next())) && !(one && after.starts_with(mark)) && !name
    })?;
    (!r[..end].contains("\n\n")).then(|| (&r[..end], &r[end + mark.len()..]))
}

fn spans(s: &str) -> Vec<Span> {
    let mut out: Vec<Span> = vec![];
    let mut plain = String::new();
    let mut rest = s;
    let mut before = None;
    while let Some(c) = rest.chars().next() {
        // `code` inside of **bold** stays code.
        let inside = |k: Kind, t: &str| spans(t).into_iter().map(|(i, t)| (if i == Kind::Plain { k } else { i }, t)).collect::<Vec<_>>();
        let hit = if c == '`' {
            rest[1..].find('`').filter(|e| *e > 0).map(|e| (vec![(Kind::Code, rest[1..=e].to_owned())], &rest[e + 2..]))
        } else if let Some((t, r)) = between(rest, "**", before).or_else(|| between(rest, "__", before)) {
            Some((inside(Kind::Bold, t), r))
        } else if let Some((t, r)) = between(rest, "~~", before) {
            Some((inside(Kind::Struck, t), r))
        } else if let Some((t, r)) = between(rest, "*", before).or_else(|| between(rest, "_", before)) {
            Some((inside(Kind::Italic, t), r))
        } else if let Some(r) = rest.strip_prefix('[') {
            // The address is shown too: a link must not hide where it leads.
            r.split_once("](").and_then(|(name, r)| {
                let (url, tail) = r.split_once(')')?;
                (!name.contains(['\n', '[']) && !url.contains(char::is_whitespace))
                    .then(|| (vec![(Kind::Link, if name == url { url.to_owned() } else { format!("{name} ({url})") })], tail))
            })
        } else {
            None
        };
        if let Some((s, r)) = hit {
            if !plain.is_empty() {
                out.push((Kind::Plain, std::mem::take(&mut plain)));
            }
            before = rest[..rest.len() - r.len()].chars().next_back();
            out.extend(s);
            rest = r;
            continue;
        }
        // "\*" is a star. "\d" stays as it is.
        let c = if c == '\\' && rest[1..].starts_with(['*', '_', '`', '~', '[', ']', '#', '|', '<', '>']) {
            rest = &rest[1..];
            rest.chars().next().unwrap()
        } else {
            c
        };
        plain.push(c);
        // The rest of a row of marks opens nothing: "** b" is no "*".
        let run = if matches!(c, '*' | '_' | '~') { rest.len() - rest.trim_start_matches(c).len() } else { c.len_utf8() };
        plain.extend(std::iter::repeat_n(c, run / c.len_utf8() - 1));
        rest = &rest[run..];
        before = Some(c);
    }
    if !plain.is_empty() {
        out.push((Kind::Plain, plain));
    }
    out
}

fn styled(s: &[Span], color: Hsla, heavy: bool) -> select::Text {
    let text: String = s.iter().map(|x| x.1.as_str()).collect();
    let runs = s
        .iter()
        .map(|(k, t)| {
            let mut f = font(if *k == Kind::Code { MONO } else { SANS });
            if *k == Kind::Italic {
                f.style = FontStyle::Italic;
            }
            f.weight = match k {
                Kind::Bold => FontWeight::SEMIBOLD,
                _ if heavy => MEDIUM,
                _ => FontWeight::NORMAL,
            };
            TextRun {
                len: t.len(),
                font: f,
                color: if *k == Kind::Bold || *k == Kind::Code || heavy { ink_strong() } else { color },
                background_color: None,
                underline: (*k == Kind::Link).then(|| UnderlineStyle { color: Some(line_3()), thickness: px(1.), wavy: false }),
                strikethrough: (*k == Kind::Struck).then(|| StrikethroughStyle { color: Some(ink_muted()), thickness: px(1.) }),
            }
        })
        .collect();
    select::styled(text, Some(runs)).before("\n\n")
}

/// Columns share the width by the length of what is in them, so short ones do not take half of it.
fn table(right: &[bool], rows: Vec<Vec<Vec<Span>>>) -> Div {
    let long = |c: usize| rows.iter().map(|r| r[c].iter().map(|s| s.1.chars().count()).sum::<usize>()).max().unwrap_or(0).clamp(5, 48);
    let share: Vec<f32> = (0..right.len()).map(|c| long(c) as f32).collect();
    col().body().children(rows.into_iter().enumerate().map(|(n, r)| {
        div().flex().gap(px(16.)).py(px(8.)).border_b_1().border_color(if n == 0 { line_2() } else { line_1() }).children(r.into_iter().enumerate().map(|(c, s)| {
            let t = styled(&s, if n == 0 { ink_muted() } else { ink() }, false).before(if c > 0 { "\t" } else if n > 0 { "\n" } else { "\n\n" });
            div().flex_basis(px(0.)).flex_grow(share[c]).min_w_0().when(right[c], |d| d.text_right()).child(t)
        }))
    }))
}

pub fn view(text: &str) -> Div {
    let mut d = col().body_lg().text_color(ink()).gap(px(10.));
    for b in parse(text) {
        d = d.child(match b {
            Block::Text(s) => div().child(styled(&s, ink(), false)),
            Block::Heading(n, s) => {
                let size = [22., 19., 16.][(n as usize - 1).min(2)];
                div().pt(px(4.)).sized(size, size * 1.35).child(styled(&s, ink_strong(), true))
            }
            Block::Item(level, m, s) => div()
                .flex()
                .gap(px(10.))
                .pl(px(level as f32 * 18.))
                .mt(px(-4.))
                .child(div().flex_none().min_w(px(12.)).subtle().child(m.clone()))
                .child(grow().child(styled(&s, ink(), false).before("\n").lead(format!("{}{} ", "  ".repeat(level as usize), match &*m { "•" => "-", "☐" => "- [ ]", "☑" => "- [x]", m => m })))),
            Block::Code(t) => crate::output(t).text_color(ink_code()),
            Block::Quote(s) => div().pl(px(14.)).border_l_1().border_color(line_2()).child(styled(&s, ink_muted(), false)),
            Block::Table(right, rows) => table(&right, rows),
            Block::Rule => div().h(px(1.)).bg(line_1()),
        });
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_and_spans() {
        let b = parse("# T\nHi `x` and **b**\nmore\n\n- one\n  1. two\n```rs\nfn a() {}\n```\nend");
        assert_eq!(b[0], Block::Heading(1, vec![(Kind::Plain, "T".into())]));
        let Block::Text(s) = &b[1] else { panic!("{b:?}") };
        assert_eq!(s.iter().map(|x| x.0).collect::<Vec<_>>(), [Kind::Plain, Kind::Code, Kind::Plain, Kind::Bold, Kind::Plain]);
        assert_eq!(b[2], Block::Item(0, "•".into(), vec![(Kind::Plain, "one".into())]));
        assert_eq!(b[3], Block::Item(1, "1.".into(), vec![(Kind::Plain, "two".into())]));
        assert_eq!(b[4], Block::Code("fn a() {}".into()));
        assert_eq!(b.len(), 6);
    }

    #[test]
    fn unfinished_marks_stay_text() {
        assert_eq!(parse("a ** b ` c [x"), [Block::Text(vec![(Kind::Plain, "a ** b ` c [x".into())])]);
        assert_eq!(parse("```\npart"), [Block::Code("part".into())]);
        assert_eq!(parse("[ok](http://e.com)"), [Block::Text(vec![(Kind::Link, "ok (http://e.com)".into())])]);
        assert_eq!(parse("Привет, `мир`").len(), 1);
    }

    fn marks(s: &str) -> String {
        let Block::Text(s) = &parse(s)[0] else { panic!("no text in {s}") };
        s.iter().map(|(k, t)| match k { Kind::Plain => t.clone(), k => format!("<{k:?} {t}>") }).collect()
    }

    #[test]
    fn marks_inside_a_line() {
        assert_eq!(marks("a *b c* d, _e_ и ~~было~~"), "a <Italic b c> d, <Italic e> и <Struck было>");
        assert_eq!(marks("**`cargo test` runs** and __x__"), "<Code cargo test><Bold  runs> and <Bold x>");
        assert_eq!(marks("***both***"), "<Bold *both>*");
        // These are not marks.
        for s in ["snake_case_name", "2*3*4 = 24", "a * b * c", "~/a and ~/b", "*", "**", "f(*args, **kwargs)", "glob **/*.rs and *.py", "__init__.py", "a__b__c", "_private.py and _x.rs"] {
            assert_eq!(marks(s), s);
        }
        assert_eq!(marks("\\*not\\* and C:\\dir"), "*not* and C:\\dir");
        assert_eq!(marks("**жирный** *курсив*"), "<Bold жирный> <Italic курсив>");
    }

    #[test]
    fn tables_tasks_and_quotes() {
        let b = parse("Files:\n| File | Lines |\n|:---|---:|\n| `a|b` | 12 |\n| **c** |\nafter\n- [ ] one\n- [x] two\n> a\n> b");
        assert_eq!(b.len(), 6, "{b:?}");
        let Block::Table(right, rows) = &b[1] else { panic!("{b:?}") };
        assert_eq!(right, &[false, true]);
        assert_eq!(rows[1], [vec![(Kind::Code, "a|b".into())], vec![(Kind::Plain, "12".into())]]);
        assert_eq!(rows[2], [vec![(Kind::Bold, "c".into())], vec![]]);
        assert_eq!(b[3], Block::Item(0, "☐".into(), vec![(Kind::Plain, "one".into())]));
        assert_eq!(b[5], Block::Quote(vec![(Kind::Plain, "a\nb".into())]));
        // Still being written, or no table at all.
        assert_eq!(parse("| a | b |").len(), 1);
        assert_eq!(parse("a | b\n---").len(), 2);
    }
}

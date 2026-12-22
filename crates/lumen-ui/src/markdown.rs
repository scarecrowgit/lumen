//! The Markdown agents write: paragraphs, headings, lists, code, `code`, **bold**, links.
//! Anything else stays as the text it is.

use gpui::{Div, FontWeight, Hsla, ParentElement, Styled, TextRun, UnderlineStyle, div, font, px};

use crate::{select, theme::*};

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text(Vec<Span>),
    Heading(u8, Vec<Span>),
    /// Indent level, marker, text.
    Item(u8, String, Vec<Span>),
    Code(String),
    Quote(Vec<Span>),
    Rule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Bold,
    Code,
    Link,
}

pub type Span = (Kind, String);

pub fn parse(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = vec![];
    let mut code: Option<String> = None;
    let mut para = String::new();
    fn flush(para: &mut String, out: &mut Vec<Block>) {
        if !para.is_empty() {
            out.push(Block::Text(spans(&std::mem::take(para))));
        }
    }
    for line in text.lines() {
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
        if t.starts_with("```") {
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
            out.push(Block::Item(((line.len() - t.len()) / 2).min(4) as u8, m, spans(r)));
        } else if let Some(r) = t.strip_prefix("> ") {
            flush(&mut para, &mut out);
            out.push(Block::Quote(spans(r)));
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

fn spans(s: &str) -> Vec<Span> {
    let mut out: Vec<Span> = vec![];
    let mut plain = String::new();
    let mut rest = s;
    while !rest.is_empty() {
        let hit = if let Some(r) = rest.strip_prefix('`') {
            r.find('`').filter(|e| *e > 0).map(|e| (Kind::Code, r[..e].to_owned(), &r[e + 1..]))
        } else if let Some(r) = rest.strip_prefix("**") {
            r.find("**").filter(|e| *e > 0).map(|e| (Kind::Bold, r[..e].to_owned(), &r[e + 2..]))
        } else if let Some(r) = rest.strip_prefix('[') {
            // The address is shown too: a link must not hide where it leads.
            r.split_once("](").and_then(|(name, r)| {
                let (url, tail) = r.split_once(')')?;
                (!name.contains(['\n', '[']) && !url.contains(char::is_whitespace))
                    .then(|| (Kind::Link, if name == url { url.to_owned() } else { format!("{name} ({url})") }, tail))
            })
        } else {
            None
        };
        match hit {
            Some((k, t, r)) => {
                if !plain.is_empty() {
                    out.push((Kind::Plain, std::mem::take(&mut plain)));
                }
                out.push((k, t));
                rest = r;
            }
            None => {
                let c = rest.chars().next().unwrap();
                plain.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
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
                strikethrough: None,
            }
        })
        .collect();
    select::styled(text, Some(runs)).before("\n\n")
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
                .child(grow().child(styled(&s, ink(), false).before("\n").lead(format!("{}{} ", "  ".repeat(level as usize), if m == "•" { "-" } else { &m })))),
            Block::Code(t) => crate::output(t).text_color(ink_code()),
            Block::Quote(s) => div().pl(px(14.)).border_l_1().border_color(line_2()).child(styled(&s, ink_muted(), false)),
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
}

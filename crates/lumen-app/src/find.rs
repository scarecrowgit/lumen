//! Finding words: in all chats from the command menu, in the open one with Ctrl+F, and the way
//! to the row they were found in.

use gpui::{AnyElement, AppContext, Context, Entity, Focusable, IntoElement, ListOffset, ParentElement, StatefulInteractiveElement, Styled, Subscription, Window, div, px};
use lumen_proto::*;
use lumen_ui::{Editor, EditorEvent, *};

use crate::shell::{Page, Shell};

/// Ctrl+F: the field, and where its words are.
pub struct Finding {
    text: Entity<Editor>,
    chat: String,
    /// One for each time the words occur: the row it is in.
    hits: Vec<usize>,
    at: usize,
    _sub: Subscription,
}

/// All that a row shows, or shows when it is unfolded.
fn shown(i: &Item) -> Vec<String> {
    match i {
        Item::User { text, .. } => vec![lumen_proto::images::split(text).0],
        Item::Text { text } | Item::Note { text } | Item::Plan { text } => vec![text.clone()],
        Item::Question { text, options, .. } => std::iter::once(text.clone()).chain(options.iter().map(|o| o.label.clone())).collect(),
        Item::Tool { target, detail, .. } => {
            let mut v = vec![target.clone()];
            match detail {
                Detail::Text { text } => v.push(text.clone()),
                Detail::Diff { lines } => v.extend(lines.iter().map(|l| l.text.clone())),
                Detail::Steps { steps } => v.extend(steps.iter().cloned()),
                Detail::None => {}
            }
            v
        }
        Item::Blocked { target, reason, .. } => vec![target.clone(), reason.clone()],
        Item::Ask { title, body, state: AskState::Pending, .. } => vec![title.clone(), body.clone()],
        _ => vec![],
    }
}

fn places(items: &[Item], words: &str) -> Vec<usize> {
    let q = words.to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    let times = |i: &Item| shown(i).iter().map(|t| t.to_lowercase().matches(&q).count()).sum::<usize>();
    items.iter().enumerate().flat_map(|(n, i)| std::iter::repeat_n(n, times(i))).collect()
}

impl Shell {
    pub fn find_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Chat || self.session_id().is_empty() {
            return;
        }
        if let Some(f) = &self.finding {
            window.focus(&f.text.focus_handle(cx), cx);
            return cx.notify();
        }
        let text = cx.new(|cx| {
            let mut e = Editor::line("Find in this chat", cx);
            e.keys = true;
            e
        });
        let sub = cx.subscribe_in(&text, window, |s: &mut Self, _, e: &EditorEvent, w, cx| match e {
            EditorEvent::Changed => s.look(true, cx),
            EditorEvent::Submit => s.next_hit(true, cx),
            EditorEvent::Back => s.next_hit(false, cx),
            EditorEvent::Cancel => s.stop_finding(w, cx),
            _ => {}
        });
        window.focus(&text.focus_handle(cx), cx);
        self.finding = Some(Finding { text, chat: self.session_id(), hits: vec![], at: 0, _sub: sub });
        cx.notify();
    }

    pub fn stop_finding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.finding, self.lit) = (None, None);
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    /// Look again: for new words, or because the chat changed.
    pub fn look(&mut self, anew: bool, cx: &mut Context<Self>) {
        let here = self.session_id();
        self.finding.take_if(|f| f.chat != here);
        let Some(f) = &self.finding else { return };
        let hits = places(self.session().map(|s| &s.items[..]).unwrap_or_default(), f.text.read(cx).text());
        let Some(f) = &mut self.finding else { return };
        let at = if anew { 0 } else { f.at.min(hits.len().saturating_sub(1)) };
        (f.hits, f.at) = (hits, at);
        if anew {
            self.lit = None;
            self.show_hit(cx);
        }
        cx.notify();
    }

    fn next_hit(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.finding
            && !f.hits.is_empty()
        {
            f.at = (f.at + if down { 1 } else { f.hits.len() - 1 }) % f.hits.len();
            self.show_hit(cx);
        }
        cx.notify();
    }

    /// Scroll to the row of the present hit; a folded row opens.
    fn show_hit(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.finding.as_ref().and_then(|f| f.hits.get(f.at).copied()) else { return };
        if let Some(Item::Tool { id, .. }) = self.session().and_then(|s| s.items.get(row)) {
            let id = *id;
            self.folded.insert(id, true);
            self.list.remeasure_items(row..row + 1);
        }
        self.jump = Some((self.session_id(), row));
        self.reveal(cx);
    }

    pub fn find_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = self.finding.as_ref()?;
        let typed = !f.text.read(cx).text().is_empty();
        let count = match f.hits.len() {
            0 if typed => "No matches".to_owned(),
            0 => String::new(),
            n => format!("{} of {n}", f.at + 1),
        };
        let bar = row()
            .flex_none()
            .h(px(44.))
            .px(px(20.))
            .gap(px(10.))
            .border_b_1()
            .border_color(line_1())
            .child(icon("search", 16.).text_color(ink_muted()))
            .child(grow().strong().child(f.text.clone()))
            .child(div().num().subtle().child(count))
            .child(kbd("Enter"))
            .child(icon_button("find-close", "close", false).on_click(cx.listener(|s, _, w, cx| s.stop_finding(w, cx))));
        Some(bar.into_any_element())
    }

    /// Ask the daemon; the answer comes to this window alone.
    pub fn search_chats(&mut self, text: &str) {
        if text.chars().count() >= 2 && !text.starts_with(['~', '/']) {
            self.send(Request::Search { text: text.to_owned() });
        }
    }

    /// Show the row that was asked for, once its chat is the open one.
    pub fn reveal(&mut self, cx: &mut Context<Self>) {
        let Some((chat, row)) = self.jump.clone() else { return };
        let Some(s) = self.session() else { return };
        if s.id != chat || s.items.len() <= row || self.listed.0 != chat {
            return;
        }
        self.jump = None;
        self.lit = Some(row);
        self.list.pause_following_tail();
        self.list.scroll_to(ListOffset { item_ix: row, offset_in_item: px(0.) });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_time_counts_also_in_what_is_folded() {
        let tool = Item::Tool { id: 1, verb: "Ran".into(), target: "ls".into(), count: String::new(), tag: String::new(), state: RunState::Done, started_ms: 0, took_ms: 0, detail: Detail::Text { text: "Token token".into() }, job: None };
        let items = [Item::User { text: "a token".into(), turn: 1, at_ms: 0 }, tool, Item::Text { text: "none".into() }];
        assert_eq!(places(&items, "TOKEN"), [0, 1, 1]);
        assert!(places(&items, "").is_empty());
    }
}

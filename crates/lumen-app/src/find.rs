//! Finding words: in all chats from the command menu, and the way to the row they were found in.

use gpui::{Context, ListOffset, px};
use lumen_proto::*;

use crate::shell::Shell;

impl Shell {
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

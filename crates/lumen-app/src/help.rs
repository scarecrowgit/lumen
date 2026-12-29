//! The page behind `/help` and `?`: the keys, and the commands of the menu.

use gpui::{IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px};
use lumen_ui::*;

use crate::{
    commands::COMMANDS,
    shell::{Shell, cell, line, page},
};

const KEYS: &[(&str, &str)] = &[
    ("Enter", "Send"),
    ("Shift+Enter", "New line"),
    ("/  @", "Commands and skills, files"),
    ("?", "This page, from an empty field"),
    ("Shift+Tab", "Next permission mode"),
    ("Shift+Up  Shift+Down", "More or less effort, in an empty field"),
    ("Alt+P", "Choose a model"),
    ("Up  Down", "Take back a waiting message; then earlier messages of this folder"),
    ("Tab", "Take the suggested message, from an empty field"),
    ("!command", "Run a command yourself, in the sandbox"),
    ("Ctrl+R", "Search earlier messages"),
    ("Esc", "Close what is on top, then stop the turn"),
    ("Esc Esc", "Rewind, from an empty field"),
    ("Ctrl+K", "Search chats, run an action, open a folder"),
    ("Ctrl+F", "Find in this chat; Enter and Shift+Enter move"),
    ("Ctrl+V", "Paste text or a picture; pictures can be dropped too"),
    ("Ctrl+N", "New chat"),
    ("Ctrl+Q", "Close the window"),
];

fn table(title: &'static str, rows: impl Iterator<Item = (String, String)>) -> gpui::Div {
    col().flex_none().max_w(px(720.)).child(div().pb(px(10.)).child(label(title))).children(rows.map(|(a, b)| line().child(cell(34.).mono().text_color(ink()).child(select::text(a))).child(cell(66.).child(select::text(b)))))
}

impl Shell {
    /// `/status`: the checks of `lumen doctor`.
    pub fn status(&self) -> impl IntoElement {
        let rows = self.checks.iter().map(|c| {
            line().child(cell(14.).child(div().text_color(ink()).child(c.what.clone()))).child(cell(10.).child(if c.ok { "OK" } else { "Failed" })).child(cell(76.).child(select::text(c.more.clone())))
        });
        let body = col().flex_none().max_w(px(820.)).children(rows);
        page("status").child(div().title().child(select::text("Status"))).child(body).when(self.checks.is_empty(), |d| d.child(div().muted().child("Looking…")))
    }

    pub fn help(&self) -> impl IntoElement {
        let keys = KEYS.iter().map(|(k, what)| (k.to_string(), what.to_string()));
        let commands = COMMANDS.iter().map(|c| (format!("{} {}", c.name, c.args), c.about.to_owned()));
        page("help").child(div().title().child(select::text("Keys and commands"))).child(table("Keys", keys)).child(table("Commands", commands))
    }
}

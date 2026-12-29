//! The page behind `/help` and `?`: the keys, and the commands of the menu.

use gpui::{IntoElement, ParentElement, Styled, div, px};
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
    ("Up  Down", "Earlier messages of this folder"),
    ("Ctrl+R", "Search earlier messages"),
    ("Esc", "Close what is on top, then stop the turn"),
    ("Esc Esc", "Rewind, from an empty field"),
    ("Ctrl+K", "Search chats, run an action, open a folder"),
    ("Ctrl+N", "New chat"),
    ("Ctrl+Q", "Close the window"),
];

fn table(title: &'static str, rows: impl Iterator<Item = (String, String)>) -> gpui::Div {
    col().flex_none().max_w(px(720.)).child(div().pb(px(10.)).child(label(title))).children(rows.map(|(a, b)| line().child(cell(34.).mono().text_color(ink()).child(select::text(a))).child(cell(66.).child(select::text(b)))))
}

impl Shell {
    pub fn help(&self) -> impl IntoElement {
        let keys = KEYS.iter().map(|(k, what)| (k.to_string(), what.to_string()));
        let commands = COMMANDS.iter().map(|c| (format!("{} {}", c.name, c.args), c.about.to_owned()));
        page("help").child(div().title().child(select::text("Keys and commands"))).child(table("Keys", keys)).child(table("Commands", commands))
    }
}

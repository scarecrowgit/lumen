//! Lumen's components for GPUI: tokens, icons, controls, the text editor, rays, Markdown.
//! Values come from the design system (tokens.json) and the harness mockups; nothing here
//! knows about the daemon.

pub mod controls;
pub mod editor;
pub mod markdown;
pub mod motion;
pub mod rays;
pub mod select;
pub mod theme;

use std::borrow::Cow;

use gpui::{App, AssetSource, IntoElement, SharedString, Styled, px, svg};

pub use controls::*;
pub use editor::{Editor, EditorEvent};
pub use theme::*;

macro_rules! icons {
    ($($n:literal),*) => { &[$(($n, include_bytes!(concat!("../assets/", $n, ".svg")))),*] };
}

static ICONS: &[(&str, &[u8])] = icons![
    "logo", "search", "chat", "automations", "instructions", "extensions", "settings", "plus", "changes", "context", "chevron",
    "down", "close", "back", "send", "wide", "star", "starred", "show", "hide", "fork", "rewind", "edit",
    "copy", "check", "more"
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS.iter().find(|(n, _)| *n == path).map(|(_, d)| Cow::Borrowed(*d)))
    }
    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(ICONS.iter().map(|(n, _)| (*n).into()).collect())
    }
}

/// Takes the colour of the text around it unless given one with `text_color`.
pub fn icon(name: &'static str, size: f32) -> gpui::Svg {
    svg().path(name).size(px(size)).flex_none()
}

pub fn init(cx: &mut App) {
    editor::bind_keys(cx);
}

/// `None` elements in builder chains.
pub fn maybe<E: IntoElement>(e: Option<E>) -> Option<gpui::AnyElement> {
    e.map(|e| e.into_any_element())
}

//! Text input: one line or many, wrapped, with selection, undo, clipboard and input methods.
//!
//! The text, cursor and undo live in [`Buffer`], which knows nothing about the screen and is
//! tested on its own. [`Editor`] draws it.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, GlobalElementId, Hsla, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollHandle, SharedString, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, div, fill, point,
    prelude::*, px, relative, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::*;

actions!(
    lumen_editor,
    [
        Backspace, Delete, DeleteWord, Left, Right, WordLeft, WordRight, Up, Down, Home, End, Top, Bottom, SelectLeft, SelectRight,
        SelectWordLeft, SelectWordRight, SelectUp, SelectDown, SelectHome, SelectEnd, SelectAll, Copy, Cut, Paste, Undo, Redo, Enter,
        Newline, Escape, Save, Tab, BackTab
    ]
);

pub fn bind_keys(cx: &mut App) {
    let c = Some("Editor");
    macro_rules! keys { ($($k:literal => $a:expr),* $(,)?) => { cx.bind_keys([$(KeyBinding::new($k, $a, c)),*]) }; }
    keys! {
        "backspace" => Backspace, "shift-backspace" => Backspace, "delete" => Delete, "ctrl-backspace" => DeleteWord, "ctrl-w" => DeleteWord,
        "left" => Left, "right" => Right, "ctrl-left" => WordLeft, "ctrl-right" => WordRight, "up" => Up, "down" => Down,
        "home" => Home, "end" => End, "ctrl-home" => Top, "ctrl-end" => Bottom,
        "shift-left" => SelectLeft, "shift-right" => SelectRight, "ctrl-shift-left" => SelectWordLeft, "ctrl-shift-right" => SelectWordRight,
        "shift-up" => SelectUp, "shift-down" => SelectDown, "shift-home" => SelectHome, "shift-end" => SelectEnd, "ctrl-a" => SelectAll,
        "ctrl-c" => Copy, "ctrl-x" => Cut, "ctrl-v" => Paste, "ctrl-z" => Undo, "ctrl-shift-z" => Redo, "ctrl-y" => Redo,
        "enter" => Enter, "shift-enter" => Newline, "escape" => Escape, "ctrl-s" => Save, "tab" => Tab, "shift-tab" => BackTab,
    }
}

// ── text without a screen ────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct Buffer {
    text: String,
    /// The end that moves and the end that stays.
    head: usize,
    tail: usize,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    /// Position after the last typed character: typing on joins the same undo step.
    typing: Option<usize>,
}

impl Buffer {
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn selection(&self) -> Range<usize> {
        self.head.min(self.tail)..self.head.max(self.tail)
    }
    pub fn set(&mut self, t: String) {
        *self = Buffer { head: t.len(), tail: t.len(), text: t, ..Default::default() };
    }
    /// New text for the same document (the file was saved or reloaded): the cursor stays.
    pub fn reload(&mut self, t: String) {
        let head = snap(&t, self.head);
        *self = Buffer { text: t, head, tail: head, ..Default::default() };
    }

    pub fn replace(&mut self, r: Range<usize>, new: &str) {
        let (a, b) = (snap(&self.text, r.start), snap(&self.text, r.end.max(r.start)));
        let one = new.chars().count() == 1 && a == b && !new.starts_with(char::is_whitespace);
        if !(one && self.typing == Some(a)) {
            self.undo.push((self.text.clone(), self.head));
            if self.undo.len() > 300 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.text.replace_range(a..b, new);
        self.head = a + new.len();
        self.tail = self.head;
        self.typing = (new.chars().count() == 1).then_some(self.head);
    }
    pub fn insert(&mut self, new: &str) {
        self.replace(self.selection(), new);
    }
    pub fn go(&mut self, to: usize, select: bool) {
        self.head = snap(&self.text, to);
        if !select {
            self.tail = self.head;
        }
        self.typing = None;
    }
    pub fn undo(&mut self) -> bool {
        self.swap(true)
    }
    pub fn redo(&mut self) -> bool {
        self.swap(false)
    }
    fn swap(&mut self, back: bool) -> bool {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some((t, at)) = from.pop() else { return false };
        to.push((std::mem::replace(&mut self.text, t), self.head));
        self.head = snap(&self.text, at);
        (self.tail, self.typing) = (self.head, None);
        true
    }

    pub fn prev(&self) -> usize {
        self.text[..self.head].grapheme_indices(true).next_back().map(|g| g.0).unwrap_or(0)
    }
    pub fn next(&self) -> usize {
        self.text[self.head..].graphemes(true).next().map(|g| self.head + g.len()).unwrap_or(self.text.len())
    }
    pub fn word_left(&self) -> usize {
        self.text[..self.head].unicode_word_indices().next_back().map(|w| w.0).unwrap_or(0)
    }
    pub fn word_right(&self) -> usize {
        self.text[self.head..].unicode_word_indices().next().map(|(i, w)| self.head + i + w.len()).unwrap_or(self.text.len())
    }
    pub fn line_start(&self) -> usize {
        self.text[..self.head].rfind('\n').map(|i| i + 1).unwrap_or(0)
    }
    pub fn line_end(&self) -> usize {
        self.text[self.head..].find('\n').map(|i| self.head + i).unwrap_or(self.text.len())
    }

    fn to16(&self, at: usize) -> usize {
        self.text[..snap(&self.text, at)].encode_utf16().count()
    }
    fn from16(&self, at: usize) -> usize {
        let mut n = 0;
        for (i, c) in self.text.char_indices() {
            if n >= at {
                return i;
            }
            n += c.len_utf16();
        }
        self.text.len()
    }
}

fn snap(t: &str, i: usize) -> usize {
    let mut i = i.min(t.len());
    while !t.is_char_boundary(i) {
        i -= 1;
    }
    i
}

// ── on the screen ────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    Changed,
    /// Enter, where it does not make a new line.
    Submit,
    Cancel,
    Save,
    /// Arrows, when [`Editor::menu`] is on.
    Up,
    Down,
    Tab,
    Blur,
    /// Shift+Tab, or Shift+Enter in a single line, when [`Editor::keys`] is on.
    Back,
    /// Shift+Up and Shift+Down in an empty field, when [`Editor::keys`] is on.
    More,
    Less,
    /// Paste with a picture or files in the clipboard, when [`Editor::keys`] is on.
    Picture,
}

pub struct Editor {
    pub buf: Buffer,
    focus: FocusHandle,
    hint: SharedString,
    multiline: bool,
    /// Enter makes a new line (a file) instead of sending (a message).
    file: bool,
    masked: bool,
    /// A menu is open above the field: arrows and Tab belong to it.
    pub menu: bool,
    /// The hint is an offer: in an empty field Tab takes it.
    pub offer: bool,
    /// Its keys mean more than typing (the message field): Shift+Tab, Shift+arrows when empty,
    /// and the arrows that have nowhere left to go are reported.
    pub keys: bool,
    marked: Option<Range<usize>>,
    selecting: bool,
    /// Column to keep when moving over short lines.
    goal: Option<Pixels>,
    reveal: bool,
    scroll: ScrollHandle,
    shown: Vec<(usize, WrappedLine)>,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    shift: Pixels,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Editor {
    pub fn line(hint: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Editor {
            buf: Buffer::default(),
            focus: cx.focus_handle().tab_index(0).tab_stop(true),
            hint: hint.into(),
            multiline: false,
            file: false,
            masked: false,
            menu: false,
            offer: false,
            keys: false,
            marked: None,
            selecting: false,
            goal: None,
            reveal: false,
            scroll: ScrollHandle::new(),
            shown: vec![],
            bounds: Bounds::default(),
            line_height: px(20.),
            shift: px(0.),
        }
    }
    /// Enter sends, Shift+Enter makes a new line.
    pub fn message(hint: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Editor { multiline: true, ..Self::line(hint, cx) }
    }
    pub fn file(cx: &mut Context<Self>) -> Self {
        Editor { multiline: true, file: true, ..Self::line("", cx) }
    }
    pub fn secret(hint: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Editor { masked: true, ..Self::line(hint, cx) }
    }

    pub fn text(&self) -> &str {
        self.buf.text()
    }
    pub fn set_text(&mut self, t: impl Into<String>, cx: &mut Context<Self>) {
        self.buf.set(t.into());
        self.touch(cx);
    }
    pub fn reload(&mut self, t: impl Into<String>, cx: &mut Context<Self>) {
        self.buf.reload(t.into());
        cx.notify();
    }
    pub fn set_hint(&mut self, t: impl Into<SharedString>, cx: &mut Context<Self>) {
        let t = t.into();
        if self.hint != t {
            self.hint = t;
            cx.notify();
        }
    }
    pub fn is_focused(&self, w: &Window) -> bool {
        self.focus.is_focused(w)
    }

    fn touch(&mut self, cx: &mut Context<Self>) {
        self.reveal = true;
        cx.notify();
    }
    fn changed(&mut self, cx: &mut Context<Self>) {
        (self.goal, self.marked) = (None, None);
        self.touch(cx);
        cx.emit(EditorEvent::Changed);
    }
    fn go(&mut self, to: usize, select: bool, cx: &mut Context<Self>) {
        self.buf.go(to, select);
        self.goal = None;
        self.touch(cx);
    }
    fn delete(&mut self, to: usize, cx: &mut Context<Self>) {
        let s = self.buf.selection();
        let r = if s.is_empty() { to.min(s.start)..to.max(s.start) } else { s };
        if !r.is_empty() {
            self.buf.replace(r, "");
            self.changed(cx);
        }
    }

    /// What is drawn: the text, or a dot for each character of a secret.
    fn display(&self) -> String {
        if self.masked { "•".repeat(self.buf.text.chars().count()) } else { self.buf.text.clone() }
    }
    fn to_display(&self, i: usize) -> usize {
        if self.masked { self.buf.text[..i].chars().count() * "•".len() } else { i }
    }
    fn from_display(&self, i: usize) -> usize {
        if self.masked {
            let n = i / "•".len();
            self.buf.text.char_indices().nth(n).map(|c| c.0).unwrap_or(self.buf.text.len())
        } else {
            i
        }
    }

    /// Place of a position, from the top left of the text.
    fn place(&self, i: usize) -> Point<Pixels> {
        let i = self.to_display(i);
        let mut y = px(0.);
        for (n, (start, l)) in self.shown.iter().enumerate() {
            if i <= start + l.len() || n + 1 == self.shown.len() {
                let p = l.position_for_index(i.saturating_sub(*start).min(l.len()), self.line_height).unwrap_or_default();
                return point(p.x, p.y + y);
            }
            y += l.size(self.line_height).height;
        }
        point(px(0.), px(0.))
    }
    fn index_at(&self, p: Point<Pixels>) -> usize {
        let p = point(p.x + self.shift, if self.multiline { p.y } else { px(1.) });
        if p.y < px(0.) {
            return 0;
        }
        let mut y = px(0.);
        for (start, l) in &self.shown {
            let h = l.size(self.line_height).height;
            if p.y < y + h {
                let i = l.closest_index_for_position(point(p.x.max(px(0.)), p.y - y), self.line_height).unwrap_or_else(|i| i);
                return snap(&self.buf.text, self.from_display(start + i));
            }
            y += h;
        }
        self.buf.text.len()
    }

    fn vertical(&mut self, down: bool, select: bool, cx: &mut Context<Self>) {
        let p = self.place(self.buf.head);
        let x = *self.goal.get_or_insert(p.x);
        let y = p.y + self.line_height * if down { 1.5 } else { -0.5 };
        let to = if y < px(0.) { 0 } else { self.index_at(point(x - self.shift, y)) };
        self.buf.go(to, select);
        self.touch(cx);
    }

    fn arrow(&mut self, down: bool, cx: &mut Context<Self>) {
        let edge = || self.place(self.buf.head).y == if down { self.place(self.buf.text.len()).y } else { px(0.) };
        if self.menu || !self.multiline || self.keys && edge() {
            cx.emit(if down { EditorEvent::Down } else { EditorEvent::Up });
        } else {
            self.vertical(down, false, cx);
        }
    }
    /// An arrow that was reported and not wanted: the cursor moves after all.
    pub fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        self.vertical(down, false, cx);
    }
    fn shift_arrow(&mut self, down: bool, cx: &mut Context<Self>) {
        if self.keys && self.buf.text.is_empty() {
            cx.emit(if down { EditorEvent::Less } else { EditorEvent::More });
        } else {
            self.vertical(down, true, cx);
        }
    }
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let pasted = cx.read_from_clipboard();
        if self.keys && pasted.as_ref().is_some_and(|c| c.entries().iter().any(|e| !matches!(e, gpui::ClipboardEntry::String(_)))) {
            return cx.emit(EditorEvent::Picture);
        }
        if let Some(t) = pasted.and_then(|c| c.text()) {
            let t = t.replace("\r\n", "\n");
            self.buf.insert(&if self.multiline { t } else { t.trim().replace('\n', " ") });
            self.changed(cx);
        }
    }
    fn copy(&mut self, cx: &mut Context<Self>) {
        let s = self.buf.selection();
        if !s.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(self.buf.text[s].to_owned()));
        } else {
            // Nothing chosen here: the page may have something.
            cx.propagate();
        }
    }
    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        window.prevent_default();
        self.selecting = true;
        let at = self.index_at(e.position - self.bounds.origin);
        match e.click_count {
            2 => {
                self.buf.go(at, false);
                let (a, b) = (self.buf.word_left(), self.buf.word_right());
                // Between words the nearest word may be far: keep to the line.
                self.buf.go(a.max(self.buf.line_start()), false);
                self.go(b, true, cx);
            }
            3 => {
                self.buf.go(at, false);
                let (a, b) = (self.buf.line_start(), self.buf.line_end());
                self.buf.go(a, false);
                self.go(b, true, cx);
            }
            _ => self.go(at, e.modifiers.shift, cx),
        }
    }
    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting && e.pressed_button == Some(MouseButton::Left) {
            let at = self.index_at(e.position - self.bounds.origin);
            self.go(at, true, cx);
        }
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(&mut self, r: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        if self.masked {
            return None;
        }
        let r = self.buf.from16(r.start)..self.buf.from16(r.end);
        actual.replace(self.buf.to16(r.start)..self.buf.to16(r.end));
        Some(self.buf.text[r].to_owned())
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let s = self.buf.selection();
        Some(UTF16Selection { range: self.buf.to16(s.start)..self.buf.to16(s.end), reversed: self.buf.head < self.buf.tail })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| self.buf.to16(m.start)..self.buf.to16(m.end))
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }
    fn replace_text_in_range(&mut self, r: Option<Range<usize>>, new: &str, _: &mut Window, cx: &mut Context<Self>) {
        let r = r.map(|r| self.buf.from16(r.start)..self.buf.from16(r.end)).or(self.marked.take()).unwrap_or(self.buf.selection());
        let new = if self.multiline { new.to_owned() } else { new.replace('\n', " ") };
        self.buf.replace(r, &new);
        self.changed(cx);
    }
    fn replace_and_mark_text_in_range(&mut self, r: Option<Range<usize>>, new: &str, sel: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let r = r.map(|r| self.buf.from16(r.start)..self.buf.from16(r.end)).or(self.marked.take()).unwrap_or(self.buf.selection());
        let start = snap(&self.buf.text, r.start);
        self.buf.replace(r, new);
        self.changed(cx);
        self.marked = (!new.is_empty()).then(|| start..start + new.len());
        if let Some(s) = sel {
            let at = |n: usize| start + new.char_indices().scan(0, |u, (i, c)| { let was = *u; *u += c.len_utf16(); Some((was, i)) }).find(|x| x.0 >= n).map(|x| x.1).unwrap_or(new.len());
            self.buf.go(at(s.start), false);
            self.buf.go(at(s.end), true);
        }
    }
    fn bounds_for_range(&mut self, r: Range<usize>, b: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let p = self.place(self.buf.from16(r.start));
        Some(Bounds::new(b.origin + p - point(self.shift, px(0.)), size(px(1.), self.line_height)))
    }
    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.buf.to16(self.index_at(p - self.bounds.origin)))
    }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        macro_rules! on { ($d:expr, $($a:ty => $f:expr),* $(,)?) => { $d$(.on_action(cx.listener(|e: &mut Self, _: &$a, _, cx| { let f: fn(&mut Self, &mut Context<Self>) = $f; f(e, cx) })))* }; }
        let d = div()
            .id("editor")
            .key_context("Editor")
            .track_focus(&self.focus)
            .w_full()
            // The whole height of a field takes the click, not only the line of text.
            .map(|d| if self.multiline { d.h_full() } else { d.h(px(36.)).flex().items_center() })
            .min_w_0()
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(|e, _: &MouseUpEvent, _, _| e.selecting = false))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|e, _: &MouseUpEvent, _, _| e.selecting = false))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_action(cx.listener(Self::paste));
        let d = on!(d,
            Backspace => |e, cx| e.delete(e.buf.prev(), cx),
            Delete => |e, cx| e.delete(e.buf.next(), cx),
            DeleteWord => |e, cx| e.delete(e.buf.word_left(), cx),
            Left => |e, cx| { let s = e.buf.selection(); e.go(if s.is_empty() { e.buf.prev() } else { s.start }, false, cx) },
            Right => |e, cx| { let s = e.buf.selection(); e.go(if s.is_empty() { e.buf.next() } else { s.end }, false, cx) },
            WordLeft => |e, cx| e.go(e.buf.word_left(), false, cx),
            WordRight => |e, cx| e.go(e.buf.word_right(), false, cx),
            Up => |e, cx| e.arrow(false, cx),
            Down => |e, cx| e.arrow(true, cx),
            Home => |e, cx| e.go(e.buf.line_start(), false, cx),
            End => |e, cx| e.go(e.buf.line_end(), false, cx),
            Top => |e, cx| e.go(0, false, cx),
            Bottom => |e, cx| e.go(usize::MAX, false, cx),
            SelectLeft => |e, cx| e.go(e.buf.prev(), true, cx),
            SelectRight => |e, cx| e.go(e.buf.next(), true, cx),
            SelectWordLeft => |e, cx| e.go(e.buf.word_left(), true, cx),
            SelectWordRight => |e, cx| e.go(e.buf.word_right(), true, cx),
            SelectUp => |e, cx| e.shift_arrow(false, cx),
            SelectDown => |e, cx| e.shift_arrow(true, cx),
            SelectHome => |e, cx| e.go(e.buf.line_start(), true, cx),
            SelectEnd => |e, cx| e.go(e.buf.line_end(), true, cx),
            SelectAll => |e, cx| { e.buf.go(0, false); e.go(usize::MAX, true, cx) },
            Copy => |e, cx| e.copy(cx),
            Cut => |e, cx| { e.copy(cx); if !e.masked && !e.buf.selection().is_empty() { e.buf.insert(""); e.changed(cx) } },
            Undo => |e, cx| if e.buf.undo() { e.changed(cx) },
            Redo => |e, cx| if e.buf.redo() { e.changed(cx) },
            Enter => |e, cx| if e.file { e.buf.insert("\n"); e.changed(cx) } else { cx.emit(EditorEvent::Submit) },
            Newline => |e, cx| if e.multiline { e.buf.insert("\n"); e.changed(cx) } else { cx.emit(if e.keys { EditorEvent::Back } else { EditorEvent::Submit }) },
            Escape => |_, cx| cx.emit(EditorEvent::Cancel),
            Save => |_, cx| cx.emit(EditorEvent::Save),
        );
        d.on_action(cx.listener(|e, _: &Tab, w, cx| if e.menu || e.offer && e.buf.text.is_empty() { cx.emit(EditorEvent::Tab) } else { w.focus_next(cx) }))
            .on_action(cx.listener(|e, _: &BackTab, w, cx| if e.keys { cx.emit(EditorEvent::Back) } else { w.focus_prev(cx) }))
            .when(self.multiline, |d| d.overflow_y_scroll().track_scroll(&self.scroll))
            .child(Text { editor: cx.entity() })
    }
}

struct Text {
    editor: Entity<Editor>,
}

struct Ready {
    lines: Vec<(usize, WrappedLine)>,
}

fn shape(e: &Editor, width: Option<Pixels>, window: &mut Window) -> Vec<(usize, WrappedLine)> {
    let style = window.text_style();
    let empty = e.buf.text.is_empty();
    let text: SharedString = if empty { e.hint.clone() } else { e.display().into() };
    let color: Hsla = if empty { ink_subtle() } else { style.color };
    let run = |len, underline| TextRun { len, font: style.font(), color, background_color: None, underline, strikethrough: None };
    let runs = match e.marked.as_ref().filter(|_| !empty && !e.masked) {
        Some(m) => vec![
            run(m.start, None),
            run(m.end - m.start, Some(UnderlineStyle { color: Some(color), thickness: px(1.), wavy: false })),
            run(text.len() - m.end, None),
        ],
        None => vec![run(text.len(), None)],
    };
    let font_size = style.font_size.to_pixels(window.rem_size());
    let wrap = if e.multiline { width } else { None };
    let lines = window.text_system().shape_text(text, font_size, &runs, wrap, None).unwrap_or_default();
    let mut at = 0;
    lines
        .into_iter()
        .map(|l| {
            let start = at;
            at += l.len() + 1;
            (start, l)
        })
        .collect()
}

impl Element for Text {
    type RequestLayoutState = ();
    type PrepaintState = Ready;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let lh = window.line_height();
        if !self.editor.read(cx).multiline {
            style.size.height = lh.into();
            return (window.request_layout(style, [], cx), ());
        }
        let editor = self.editor.clone();
        // The text style is only on the window's stack now, so take it along.
        let text_style = window.text_style();
        let id = window.request_measured_layout(style, move |known, space, window, cx| {
            let width = known.width.or(match space.width {
                gpui::AvailableSpace::Definite(w) => Some(w),
                _ => None,
            });
            let refine = gpui::TextStyleRefinement {
                font_family: Some(text_style.font_family.clone()),
                font_size: Some(text_style.font_size),
                line_height: Some(text_style.line_height),
                ..Default::default()
            };
            let lines = window.with_text_style(Some(refine), |window| shape(editor.read(cx), width, window));
            let h = lines.iter().fold(px(0.), |h, (_, l)| h + l.size(lh).height);
            size(width.unwrap_or_default(), h.max(lh))
        });
        (id, ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Ready {
        Ready { lines: shape(self.editor.read(cx), Some(bounds.size.width), window) }
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), ready: &mut Ready, window: &mut Window, cx: &mut App) {
        let lh = window.line_height();
        let lines = std::mem::take(&mut ready.lines);
        let (focus, caret, boxes, shift, moved) = self.editor.update(cx, |e, _| {
            let mut moved = false;
            e.shown = lines;
            e.bounds = bounds;
            e.line_height = lh;
            let empty = e.buf.text.is_empty();
            let caret = if empty { point(px(0.), px(0.)) } else { e.place(e.buf.head) };
            if !e.multiline {
                // Keep the cursor inside the field.
                let w = bounds.size.width - px(2.);
                if caret.x - e.shift > w {
                    e.shift = caret.x - w;
                } else if caret.x < e.shift {
                    e.shift = caret.x;
                }
                if empty {
                    e.shift = px(0.);
                }
            } else if std::mem::take(&mut e.reveal) {
                let view = e.scroll.bounds().size.height;
                let mut o = e.scroll.offset();
                let (top, bottom) = (caret.y + o.y, caret.y + o.y + lh);
                if view > px(0.) && (top < px(0.) || bottom > view) {
                    o.y -= if top < px(0.) { top } else { bottom - view };
                    e.scroll.set_offset(o);
                    moved = true;
                }
            }
            // One box for each row of the selection.
            let s = e.buf.selection();
            let mut boxes = vec![];
            if !s.is_empty() {
                let (a, b) = (e.place(s.start), e.place(s.end));
                let mut y = a.y;
                while y <= b.y {
                    let x0 = if y == a.y { a.x } else { px(0.) };
                    let x1 = if y == b.y { b.x } else { bounds.size.width };
                    boxes.push(Bounds::from_corners(point(x0, y), point(x1.max(x0 + px(3.)), y + lh)));
                    y += lh;
                }
            }
            (e.focus.clone(), caret, boxes, e.shift, moved)
        });
        if moved {
            // `notify` while the window draws is lost: ask for the frame with the caret in it after this one.
            let editor = self.editor.clone();
            window.on_next_frame(move |_, cx| editor.update(cx, |_, cx| cx.notify()));
        }
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.editor.clone()), cx);
        let o = bounds.origin - point(shift, px(0.));
        let focused = focus.is_focused(window);
        window.with_content_mask(Some(gpui::ContentMask { bounds: Bounds::new(bounds.origin - point(px(1.), px(0.)), bounds.size + size(px(2.), px(0.))) }), |window| {
            for b in boxes {
                window.paint_quad(fill(Bounds::new(o + b.origin, b.size), Hsla { a: if focused { 0.22 } else { 0.1 }, ..ink_strong() }));
            }
            let mut y = px(0.);
            let shown = self.editor.update(cx, |e, _| std::mem::take(&mut e.shown));
            for (_, l) in &shown {
                let _ = l.paint(o + point(px(0.), y), lh, TextAlign::Left, None, window, cx);
                y += l.size(lh).height;
            }
            self.editor.update(cx, |e, _| e.shown = shown);
            if focused {
                window.paint_quad(fill(Bounds::new(o + caret, size(px(1.5), lh)), ink_strong()));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(t: &str) -> Buffer {
        let mut b = Buffer::default();
        b.set(t.into());
        b
    }

    #[test]
    fn cyrillic_and_emoji_move_by_character() {
        let mut b = buf("Привет 👩‍💻!");
        b.go(b.prev(), false);
        b.go(b.prev(), false);
        assert_eq!(&b.text()[b.head..], "👩‍💻!", "one step over a joined emoji");
        b.go(b.word_left(), false);
        assert_eq!(b.head, 0);
        assert_eq!(b.word_right(), "Привет".len());
        b.go(3, false);
        assert_eq!(b.head, 2, "never inside a letter");
    }

    #[test]
    fn typing_is_one_undo_step_and_a_space_starts_another() {
        let mut b = buf("");
        for c in "да нет".chars() {
            b.insert(&c.to_string());
        }
        b.undo();
        assert_eq!(b.text(), "да");
        b.undo();
        assert_eq!(b.text(), "");
        b.redo();
        b.redo();
        assert_eq!(b.text(), "да нет");
        assert!(!b.redo());
    }

    #[test]
    fn selection_is_replaced() {
        let mut b = buf("one two\nthree");
        b.go(4, false);
        b.go(7, true);
        b.insert("2");
        assert_eq!(b.text(), "one 2\nthree");
        assert_eq!((b.line_start(), b.line_end()), (0, 5));
        b.undo();
        assert_eq!(b.text(), "one two\nthree");
    }

    #[test]
    fn utf16_positions() {
        let b = buf("я👍x");
        assert_eq!(b.to16(b.text().len()), 4);
        assert_eq!((b.from16(1), b.from16(3), b.from16(4)), (2, 6, 7));
    }
}

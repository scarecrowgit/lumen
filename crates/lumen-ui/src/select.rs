//! Text that can be selected with the mouse and copied. GPUI has none: its text is only drawn.
//!
//! Every [`text`] gets a place in reading order: an area ("chat", "dialog", …), a row and a number
//! within the row. A selection is two such places, so it can run over many paragraphs and
//! messages, and stays right when some of them scroll out of sight. [`Tracker`] follows the mouse.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    ops::Range,
};

use gpui::{
    App, Bounds, ClipboardItem, CursorStyle, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Style, StyledText, TextLayout, TextRun, Window, px,
};

use crate::theme::*;

type Area = &'static str;
/// Row, number within the row.
type Place = (usize, usize);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Sel {
    area: Area,
    /// Where the mouse went down, and where it is now: a place and a byte in its text.
    from: (Place, usize),
    to: (Place, usize),
}

impl Sel {
    fn ends(&self) -> ((Place, usize), (Place, usize)) {
        if self.from <= self.to { (self.from, self.to) } else { (self.to, self.from) }
    }
    fn range(&self, at: Place, text: &str) -> Range<usize> {
        let (a, z) = self.ends();
        if at < a.0 || at > z.0 {
            return 0..0;
        }
        let start = if at == a.0 { floor(text, a.1) } else { 0 };
        let end = if at == z.0 { floor(text, z.1) } else { text.len() };
        start..end.max(start)
    }
    fn empty(&self) -> bool {
        self.from == self.to
    }
}

/// The text may have changed since the selection was made.
fn floor(t: &str, mut i: usize) -> usize {
    i = i.min(t.len());
    while !t.is_char_boundary(i) {
        i -= 1;
    }
    i
}

struct Shown {
    area: Area,
    at: Place,
    text: SharedString,
    layout: TextLayout,
    hitbox: Hitbox,
}

struct Piece {
    text: SharedString,
    before: &'static str,
    lead: SharedString,
}

#[derive(Default)]
struct State {
    /// Where the next text goes.
    area: Area,
    row: usize,
    next: HashMap<(Area, usize), usize>,
    /// Texts of the last frame.
    shown: Vec<Shown>,
    sel: Option<Sel>,
    dragging: bool,
    /// What a double or triple click has chosen.
    whole: Option<(Place, Range<usize>)>,
    /// All texts of the selection's area seen since it began, also those scrolled away.
    pieces: BTreeMap<Place, Piece>,
}

thread_local! { static STATE: RefCell<State> = RefCell::default(); }

fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// At the start of every frame, before any text is made.
pub fn begin(area_name: Area) {
    state(|s| {
        s.shown.clear();
        s.next.clear();
        (s.area, s.row) = (area_name, 0);
    });
}

/// The texts made from here on belong to `name`. A selection never leaves its area.
pub fn area(name: Area) {
    state(|s| (s.area, s.row) = (name, 0));
}

/// Row `n` of a list that makes its rows when it needs them, maybe more than once.
pub fn row_of(name: Area, n: usize) {
    state(|s| {
        (s.area, s.row) = (name, n);
        s.next.insert((name, n), 0);
    });
}

pub fn clear() {
    state(|s| (s.sel, s.dragging) = (None, false));
}

/// Something is selected: a click that ends a selection is not a click.
pub fn active() -> bool {
    state(|s| s.sel.is_some_and(|s| !s.empty()))
}

pub fn selected() -> Option<String> {
    state(|s| {
        let sel = s.sel.filter(|s| !s.empty())?;
        let (a, z) = sel.ends();
        let mut out = String::new();
        for (at, p) in s.pieces.range(a.0..=z.0) {
            let r = sel.range(*at, &p.text);
            if !out.is_empty() {
                out.push_str(p.before);
            }
            if r.start == 0 && !r.is_empty() {
                out.push_str(&p.lead);
            }
            out.push_str(&p.text[r]);
        }
        (!out.is_empty()).then_some(out)
    })
}

/// Text to select. Looks like any other child text.
pub fn text(t: impl Into<SharedString>) -> Text {
    styled(t, None)
}

pub fn styled(t: impl Into<SharedString>, runs: Option<Vec<TextRun>>) -> Text {
    let (area, at) = state(|s| {
        let n = s.next.entry((s.area, s.row)).or_default();
        *n += 1;
        (s.area, (s.row, *n))
    });
    let text = t.into();
    Text { area, at, inner: StyledText::new(text.clone()), text, runs, before: "\n", lead: SharedString::default() }
}

pub struct Text {
    area: Area,
    at: Place,
    text: SharedString,
    runs: Option<Vec<TextRun>>,
    before: &'static str,
    lead: SharedString,
    inner: StyledText,
}

impl Text {
    /// What a copy puts between the text before and this one. A new line if not said.
    pub fn before(mut self, s: &'static str) -> Self {
        self.before = s;
        self
    }
    /// A mark that is drawn apart ("•") and copied along.
    pub fn lead(mut self, s: impl Into<SharedString>) -> Self {
        self.lead = s.into();
        self
    }
}

fn mark() -> Hsla {
    Hsla { a: 0.24, ..ink_strong() }
}

/// The same runs, with a background where the selection is.
fn marked(runs: Vec<TextRun>, sel: Range<usize>) -> Vec<TextRun> {
    let (mut out, mut at) = (Vec::with_capacity(runs.len() + 2), 0);
    for r in runs {
        let end = at + r.len;
        let (a, z) = (sel.start.clamp(at, end), sel.end.clamp(at, end));
        for (len, on) in [(a - at, false), (z - a, true), (end - z, false)] {
            if len > 0 {
                out.push(TextRun { len, background_color: if on { Some(mark()) } else { r.background_color }, ..r.clone() });
            }
        }
        at = end;
    }
    out
}

impl Element for Text {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, id: Option<&GlobalElementId>, i: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let range = state(|s| s.sel.filter(|s| s.area == self.area).map(|s| s.range(self.at, &self.text))).unwrap_or(0..0);
        let mut runs = self.runs.take().unwrap_or_else(|| vec![window.text_style().to_run(self.text.len())]);
        if !range.is_empty() {
            runs = marked(runs, range);
        }
        self.inner = StyledText::new(self.text.clone()).with_runs(runs);
        self.inner.request_layout(id, i, window, cx)
    }

    fn prepaint(&mut self, id: Option<&GlobalElementId>, i: Option<&InspectorElementId>, b: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Hitbox {
        self.inner.prepaint(id, i, b, &mut (), window, cx);
        let hitbox = window.insert_hitbox(b, HitboxBehavior::Normal);
        state(|s| {
            if s.sel.is_some_and(|s| s.area == self.area) {
                s.pieces.insert(self.at, Piece { text: self.text.clone(), before: self.before, lead: self.lead.clone() });
            }
            s.shown.push(Shown { area: self.area, at: self.at, text: self.text.clone(), layout: self.inner.layout().clone(), hitbox: hitbox.clone() });
        });
        hitbox
    }

    fn paint(&mut self, id: Option<&GlobalElementId>, i: Option<&InspectorElementId>, b: Bounds<Pixels>, _: &mut (), hitbox: &mut Hitbox, window: &mut Window, cx: &mut App) {
        self.inner.paint(id, i, b, &mut (), &mut (), window, cx);
        window.set_cursor_style(CursorStyle::IBeam, hitbox);
    }
}

impl Shown {
    fn index(&self, p: Point<Pixels>) -> usize {
        let b = self.hitbox.bounds;
        if p.y < b.top() {
            return 0;
        }
        if p.y > b.bottom() {
            return self.text.len();
        }
        let (Ok(i) | Err(i)) = self.layout.index_for_position(p);
        // A text cut short with "…" is copied whole when the mouse reaches its end.
        if i >= self.layout.len().saturating_sub("…".len()) && self.layout.len() != self.text.len() {
            return self.text.len();
        }
        floor(&self.text, i)
    }
    /// How far the point is: lines first, then along the line.
    fn distance(&self, p: Point<Pixels>) -> (Pixels, Pixels) {
        let b = self.hitbox.bounds;
        let off = |v: Pixels, a: Pixels, z: Pixels| (a - v).max(v - z).max(px(0.));
        (off(p.y, b.top(), b.bottom()), off(p.x, b.left(), b.right()))
    }
}

fn word(t: &str, i: usize) -> Range<usize> {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let start = t[..i].char_indices().rev().take_while(|(_, c)| part(*c)).last().map(|x| x.0).unwrap_or(i);
    let end = t[i..].char_indices().find(|(_, c)| !part(*c)).map(|x| i + x.0).unwrap_or(t.len());
    // Not on a word: the one character under the mouse.
    if start == end { i..t[i..].chars().next().map(|c| i + c.len_utf8()).unwrap_or(i) } else { start..end }
}

fn down(e: &MouseDownEvent, window: &mut Window) {
    let changed = state(|s| {
        let had = s.sel.is_some();
        let hit = s.shown.iter().rev().find(|t| t.hitbox.is_hovered(window));
        let Some(t) = hit else {
            (s.sel, s.dragging) = (None, false);
            return had;
        };
        let i = t.index(e.position);
        let (area, at) = (t.area, t.at);
        if let Some(sel) = s.sel.as_mut().filter(|x| e.modifiers.shift && x.area == area) {
            sel.to = (at, i);
        } else {
            let r = match e.click_count {
                1 => i..i,
                2 => word(&t.text, i),
                _ => 0..t.text.len(),
            };
            s.sel = Some(Sel { area, from: (at, r.start), to: (at, r.end) });
            s.whole = (e.click_count > 1).then_some((at, r));
            s.pieces.clear();
        }
        s.dragging = true;
        true
    });
    if changed {
        window.refresh();
    }
}

fn drag(e: &MouseMoveEvent, window: &mut Window) {
    let changed = state(|s| {
        if !s.dragging {
            return false;
        }
        if e.pressed_button != Some(MouseButton::Left) {
            s.dragging = false;
            return false;
        }
        let Some(sel) = &mut s.sel else { return false };
        let Some(t) = nearest(&s.shown, sel.area, e.position) else { return false };
        let to = (t.at, t.index(e.position));
        // A word chosen with a double click stays until the mouse leaves it.
        if let Some(w) = &s.whole {
            if w.0 == to.0 && w.1.contains(&to.1) {
                return false;
            }
            s.whole = None;
        }
        std::mem::replace(&mut sel.to, to) != to
    });
    if changed {
        window.refresh();
    }
}

/// Where a selection of `area` can begin between its texts too, from the nearest one. The first
/// child of the box around them: a field or a button on top of it takes the mouse for itself.
pub struct Field(pub Area);

impl Element for Field {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style { position: gpui::Position::Absolute, ..Default::default() };
        style.inset = gpui::Edges::all(px(0.).into());
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, b: Bounds<Pixels>, _: &mut (), window: &mut Window, _: &mut App) -> Hitbox {
        window.insert_hitbox(b, HitboxBehavior::Normal)
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), hitbox: &mut Hitbox, window: &mut Window, _: &mut App) {
        let (area, hitbox) = (self.0, hitbox.clone());
        // After everything on top has had the press: what took it has prevented the default.
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, _| {
            if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || e.click_count > 1 || window.default_prevented() || !hitbox.is_hovered(window) {
                return;
            }
            state(|s| {
                if s.dragging {
                    return;
                }
                if let Some(t) = nearest(&s.shown, area, e.position) {
                    let at = (t.at, t.index(e.position));
                    (s.sel, s.dragging, s.whole) = (Some(Sel { area, from: at, to: at }), true, None);
                    s.pieces.clear();
                }
            });
            // The next frame remembers the texts.
            window.refresh();
        });
    }
}

fn nearest(shown: &[Shown], area: Area, p: Point<Pixels>) -> Option<&Shown> {
    shown.iter().filter(|t| t.area == area).min_by(|a, b| a.distance(p).partial_cmp(&b.distance(p)).unwrap())
}

/// Follows the mouse. One per window, after everything else.
pub struct Tracker;

impl Element for Tracker {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (window.request_layout(Style { position: gpui::Position::Absolute, ..Default::default() }, [], cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) {}
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, _: &mut App) {
        window.on_mouse_event(|e: &MouseDownEvent, phase, window, _| {
            if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                down(e, window);
            }
        });
        window.on_mouse_event(|e: &MouseMoveEvent, phase, window, _| {
            if phase == DispatchPhase::Capture {
                drag(e, window);
            }
        });
        window.on_mouse_event(|e: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && e.button == MouseButton::Left && state(|s| std::mem::take(&mut s.dragging)) {
                // The middle button pastes it, as everywhere on Linux.
                if let Some(t) = selected() {
                    cx.write_to_primary(ClipboardItem::new_string(t));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(all: &[(Place, &'static str, &'static str, &'static str)]) {
        state(|s| s.pieces = all.iter().map(|(at, t, before, lead)| (*at, Piece { text: (*t).into(), before, lead: (*lead).into() })).collect());
    }
    fn select(from: (Place, usize), to: (Place, usize)) -> Option<String> {
        state(|s| s.sel = Some(Sel { area: "t", from, to }));
        selected()
    }

    #[test]
    fn a_selection_runs_over_texts_in_reading_order() {
        pieces(&[((0, 1), "Привет, мир", "\n", ""), ((0, 2), "one", "\n", "• "), ((2, 1), "end", "\n\n", "")]);
        // "Привет" is 12 bytes.
        assert_eq!(select(((0, 1), 0), ((0, 1), 12)).unwrap(), "Привет");
        assert_eq!(select(((0, 1), 14), ((2, 1), 2)).unwrap(), "мир\n• one\n\nen");
        assert_eq!(select(((2, 1), 2), ((0, 1), 14)).unwrap(), "мир\n• one\n\nen", "dragged upwards");
        assert_eq!(select(((0, 2), 1), ((2, 1), 0)).unwrap(), "ne\n\n");
        assert_eq!(select(((0, 2), 1), ((0, 2), 1)), None);
        // The text got shorter, or its bytes moved.
        assert_eq!(select(((0, 1), 0), ((0, 1), 13)).unwrap(), "Привет,");
        assert_eq!(select(((0, 1), 0), ((0, 1), 3)).unwrap(), "П");
        assert_eq!(select(((0, 2), 0), ((0, 2), 99)).unwrap(), "• one");
    }

    struct Page(gpui::FocusHandle);
    impl gpui::Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            use gpui::{InteractiveElement, ParentElement, Styled};
            begin("page");
            gpui::div()
                .id("page")
                .track_focus(&self.0)
                .size_full()
                .child(gpui::div().relative().h(px(200.)).child(Field("page")).child(gpui::div().h(px(60.)).child(text("first line")))
                    .child(gpui::div().h(px(60.)).child(text("second line"))))
                .child(Tracker)
        }
    }

    #[gpui::test]
    fn the_mouse_selects(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, point};
        let (_, cx) = cx.add_window_view(|_, cx| Page(cx.focus_handle()));
        cx.run_until_parked();
        let (a, z) = (point(px(1.), px(5.)), point(px(400.), px(65.)));
        cx.simulate_mouse_move(a, None, Modifiers::none());
        cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(z, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(z, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(selected().as_deref(), Some("first line\nsecond line"));
        // From the gap between the two, and only a click there.
        let gap = point(px(90.), px(50.));
        cx.simulate_mouse_down(gap, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(z, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(z, MouseButton::Left, Modifiers::none());
        assert_eq!(selected().as_deref(), Some("second line"));
        cx.simulate_click(gap, Modifiers::none());
        assert_eq!(selected(), None);
        cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(z, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(z, MouseButton::Left, Modifiers::none());
        assert!(selected().is_some());
        // A click next to any text takes it away.
        let far = point(px(100.), px(300.));
        cx.simulate_click(far, Modifiers::none());
        assert_eq!(selected(), None);
    }

    #[test]
    fn words_and_runs() {
        assert_eq!(word("fn main_loop()", 5), 3..12);
        assert_eq!(word("a, b", 1), 0..1, "at the end of a word: the word");
        assert_eq!(word("a, b", 2), 2..3);
        assert_eq!(word("мир", 6), 0..6);
        let run = |len| TextRun { len, font: gpui::font("x"), color: ink(), background_color: None, underline: None, strikethrough: None };
        let r: Vec<_> = marked(vec![run(3), run(4)], 2..5).iter().map(|r| (r.len, r.background_color.is_some())).collect();
        assert_eq!(r, [(2, false), (1, true), (2, true), (2, false)]);
    }
}

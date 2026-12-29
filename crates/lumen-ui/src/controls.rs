//! Buttons, switches, rows. Each returns a `Stateful<Div>`: add `.on_click(..)` to it.
//! All of them take keyboard focus, and show it.

use gpui::{Div, ElementId, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement, StyleRefinement, Styled, div, prelude::FluentBuilder, px};

use crate::{icon, select, theme::*};

fn focus(s: StyleRefinement) -> StyleRefinement {
    s.border_color(ink_strong())
}

/// `on`: white. One per screen.
pub fn button(id: impl Into<ElementId>, text: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let text: SharedString = text.into();
    let b = row()
        .id(id)
        .tab_index(0)
        .flex_none()
        .justify_center()
        .gap(px(8.))
        .h(px(40.))
        .px(px(16.))
        .rounded(px(10.))
        .border_1()
        .sized(14., 20.)
        .font_weight(MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .active(|s| s.opacity(0.7))
        .when(!text.is_empty(), |d| d.child(text));
    if on {
        b.bg(action())
            .border_color(action())
            .text_color(on_action())
            .hover(|s| s.bg(ink()).border_color(ink()))
            // White on white would not show: the ring goes dark and outside.
            .focus_visible(|s| s.border_color(line_3()).border_2())
    } else {
        b.border_color(line_2()).text_color(ink()).hover(|s| s.bg(surface_2()).border_color(line_3())).focus_visible(focus)
    }
}

pub fn small_button(id: impl Into<ElementId>, text: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    button(id, text, on).h(px(32.)).px(px(12.)).text_size(px(13.)).rounded(px(8.))
}

/// A square button with an icon, and maybe a word or number next to it.
pub fn icon_button(id: impl Into<ElementId>, name: &'static str, pressed: bool) -> Stateful<Div> {
    row()
        .id(id)
        .tab_index(0)
        .flex_none()
        .justify_center()
        .gap(px(7.))
        .min_w(px(32.))
        .h(px(32.))
        .px(px(7.))
        .rounded(px(8.))
        .border_1()
        .small()
        .cursor_pointer()
        .text_color(if pressed { ink_strong() } else { ink_muted() })
        .border_color(if pressed { line_2() } else { gpui::transparent_black() })
        .when(pressed, |d| d.bg(surface_2()))
        .hover(|s| s.bg(surface_2()).text_color(ink_strong()))
        .active(|s| s.opacity(0.7))
        .focus_visible(focus)
        .when(!name.is_empty(), |d| d.child(icon(name, 18.).text_color(if pressed { ink_strong() } else { ink_muted() })))
}

/// The name of a button that has only an icon, next to the mouse.
struct Tip(SharedString);

impl gpui::Render for Tip {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().small().text_color(ink()).font_family(SANS).bg(surface_2()).border_1().border_color(line_2()).rounded(px(7.)).px(px(8.)).py(px(4.)).child(self.0.clone())
    }
}

/// A small icon that shows up with the mouse over `group`, or with the keyboard on it.
pub fn quiet_icon(id: impl Into<ElementId>, name: &'static str, tip: &'static str, group: SharedString) -> Stateful<Div> {
    use gpui::AppContext;
    icon_button(id, "", false)
        .min_w(px(28.))
        .h(px(28.))
        .px(px(5.))
        .opacity(0.)
        .group_hover(group, |s| s.opacity(1.))
        .focus_visible(|s| s.opacity(1.))
        .child(icon(name, 16.).text_color(ink_muted()))
        .tooltip(move |_, cx| cx.new(|_| Tip(tip.into())).into())
}

/// A word with a small arrow: opens a menu above or below it.
pub fn menu_button(id: impl Into<ElementId>, text: impl Into<SharedString>, open: bool) -> Stateful<Div> {
    icon_button(id, "", open).child(text.into()).child(icon("down", 14.).text_color(ink_muted()))
}

pub fn link(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .flex_none()
        .small()
        .muted()
        .underline()
        .text_decoration_color(line_3())
        .cursor_pointer()
        .hover(|s| s.text_color(ink_strong()))
        .focus_visible(|s| s.text_color(ink_strong()).bg(line_1()))
        .child(text.into())
}

pub fn toggle(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .flex_none()
        .w(px(38.))
        .h(px(22.))
        .p(px(2.))
        .rounded_full()
        .border_1()
        .border_color(gpui::transparent_black())
        .relative()
        .bg(control_off())
        .cursor_pointer()
        .focus_visible(|s| s.border_color(line_3()))
        .children(crate::motion::switch(on))
}

/// Uppercase mono label.
pub fn label(text: impl AsRef<str>) -> Div {
    div().font_family(MONO).sized(11., 15.).subtle().whitespace_nowrap().child(SharedString::from(text.as_ref().to_uppercase()))
}

pub fn kbd(text: impl Into<SharedString>) -> Div {
    div().flex_none().font_family(MONO).sized(11., 18.).subtle().border_1().border_color(line_2()).rounded(px(5.)).px(px(6.)).child(text.into())
}

/// One option of several, with a ring that fills.
pub fn choice(id: impl Into<ElementId>, on: bool, body: impl IntoElement) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .flex()
        .items_start()
        .gap(px(14.))
        .py(px(14.))
        .border_t_1()
        .border_color(line_1())
        .body()
        .text_color(if on { ink() } else { ink_muted() })
        .cursor_pointer()
        .focus_visible(|s| s.border_color(ink_strong()))
        .child(
            div()
                .flex_none()
                .size(px(16.))
                .mt(px(3.))
                .rounded_full()
                .map(|d| if on { d.border(px(5.)).border_color(ink_strong()) } else { d.border_1().border_color(line_3()) }),
        )
        .child(grow().child(body))
}

/// A row of a menu.
pub fn item(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    row()
        .id(id)
        .w_full()
        .min_h(px(36.))
        .px(px(10.))
        .py(px(7.))
        .gap(px(12.))
        .rounded(px(8.))
        .body()
        .cursor_pointer()
        .text_color(ink())
        .when(on, |d| d.bg(line_1()).text_color(ink_strong()))
        .hover(|s| s.bg(line_1()).text_color(ink_strong()))
        .active(|s| s.opacity(0.7))
}

/// The arrow of something that folds: 0 closed, 1 open.
pub fn chevron(size: f32, open: f32) -> gpui::Svg {
    icon("chevron", size).text_color(ink_subtle()).with_transformation(gpui::Transformation::rotate(gpui::percentage(open * 0.25)))
}

pub fn menu() -> Div {
    col().occlude().bg(surface_1()).border_1().border_color(line_2()).rounded(px(14.)).p(px(6.)).gap(px(1.))
}

/// The bordered box around a text field.
pub fn field(focused: bool) -> Div {
    row()
        .h(px(40.))
        .px(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(if focused { line_3() } else { line_2() })
        .bg(surface_1())
        .text_color(ink_strong())
}

pub fn note() -> Div {
    col().border_1().border_color(line_2()).rounded(px(10.)).px(px(16.)).py(px(14.)).gap(px(4.)).bg(surface_1())
}

/// Command output and other raw text.
pub fn output(text: impl Into<SharedString>) -> Div {
    div()
        .border_1()
        .border_color(line_1())
        .rounded(px(10.))
        .px(px(14.))
        .py(px(12.))
        .font_family(MONO)
        .sized(12.5, 20.)
        .muted()
        .child(select::text(text))
}

pub fn dot(c: gpui::Hsla) -> Div {
    div().flex_none().size(px(6.)).rounded_full().bg(c)
}

pub struct CodeLine {
    pub sign: char,
    pub n: u32,
    pub text: SharedString,
}

/// A diff: four greys, colour only on the 2 px bar. `quiet` takes the colour away too, for
/// when the Context panel owns it.
pub fn code(id: impl Into<ElementId>, lines: impl IntoIterator<Item = CodeLine>, quiet: bool) -> Stateful<Div> {
    code_box(id).children(lines.into_iter().map(|l| code_line(l, quiet)))
}

/// The frame of a diff, for one that puts its own rows in.
pub fn code_box(id: impl Into<ElementId>) -> Stateful<Div> {
    col()
        .id(id)
        .border_1()
        .border_color(line_1())
        .rounded(px(10.))
        .bg(surface_0())
        .py(px(10.))
        .font_family(MONO)
        .sized(12.5, 20.)
        .overflow_x_scroll()
}

pub fn code_line(l: CodeLine, quiet: bool) -> Div {
    let (bar, text) = match (l.sign, quiet) {
        ('+', false) => (Some(spectrum(2)), ink_strong()),
        ('-', false) => (Some(spectrum(4)), ink_subtle()),
        ('+', true) => (Some(ink_strong()), ink_strong()),
        ('-', true) => (Some(line_3()), ink_subtle()),
        _ => (None, ink_code()),
    };
    div()
        .flex()
        .flex_none()
        .min_h(px(20.))
        .whitespace_nowrap()
        .child(div().flex_none().w(px(2.)).when_some(bar, |d, c| d.bg(c)))
        .child(div().flex_none().w(px(42.)).pr(px(12.)).text_right().subtle().child(l.n.to_string()))
        .child(div().flex_none().w(px(18.)).muted().child(if l.sign == '-' { "−".to_owned() } else { l.sign.to_string() }))
        .child(div().flex_none().pr(px(14.)).text_color(text).child(select::text(if l.text.is_empty() { " ".into() } else { l.text })))
}

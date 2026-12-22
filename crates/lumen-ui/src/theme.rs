//! Tokens of the Lumen design system. Monochrome first: the five spectrum colours belong to
//! light only (rays, nodes, 6 px dots, 1 to 2 px lines), never to text, buttons or surfaces.

use gpui::{Div, FontWeight, Hsla, Styled, div, px, rgb};

macro_rules! tokens {
    ($($(#[$d:meta])* $n:ident = $v:literal;)*) => { $($(#[$d])* pub fn $n() -> Hsla { rgb($v).into() })* };
}

tokens! {
    surface_0 = 0x0A0A0A;
    surface_1 = 0x111111;
    surface_2 = 0x161616;
    line_1 = 0x222222;
    line_2 = 0x2E2E2E;
    line_3 = 0x5A5A5A;
    ink_strong = 0xFFFFFF;
    ink = 0xEDEDED;
    ink_muted = 0xA1A1A1;
    ink_subtle = 0x808080;
    ink_code = 0xD4D4D4;
    action = 0xFFFFFF;
    on_action = 0x0A0A0A;
    control_off = 0x2A2A2A;
    control_knob = 0x7A7A7A;
}

/// Violet, blue, teal, amber, coral: Instructions, Skills, Tools, Files, Conversation.
pub fn spectrum(i: usize) -> Hsla {
    rgb([0x9B87F5, 0x5B9DFF, 0x4FD1B5, 0xF2C14E, 0xFF6B5B][i % 5]).into()
}

pub const SANS: &str = "Geist";
pub const MONO: &str = "Geist Mono";
pub const MEDIUM: FontWeight = FontWeight::MEDIUM;

/// Text styles of the mockups.
pub trait Type: Styled + Sized {
    fn sized(self, size: f32, line: f32) -> Self {
        self.text_size(px(size)).line_height(px(line))
    }
    fn display(self) -> Self {
        self.sized(40., 44.).font_weight(MEDIUM).text_color(ink_strong())
    }
    fn title(self) -> Self {
        self.sized(26., 31.).font_weight(MEDIUM).text_color(ink_strong())
    }
    fn heading(self) -> Self {
        self.sized(18., 24.).font_weight(MEDIUM).text_color(ink_strong())
    }
    fn body_lg(self) -> Self {
        self.sized(15., 25.)
    }
    fn body(self) -> Self {
        self.sized(14., 21.)
    }
    fn small(self) -> Self {
        self.sized(13., 19.)
    }
    fn mono(self) -> Self {
        self.font_family(MONO).sized(13., 20.)
    }
    fn num(self) -> Self {
        self.font_family(MONO).sized(12., 18.).whitespace_nowrap()
    }
    fn strong(self) -> Self {
        self.text_color(ink_strong())
    }
    fn muted(self) -> Self {
        self.text_color(ink_muted())
    }
    fn subtle(self) -> Self {
        self.text_color(ink_subtle())
    }
}
impl<T: Styled> Type for T {}

pub fn row() -> Div {
    div().flex().items_center()
}
pub fn col() -> Div {
    div().flex().flex_col()
}
/// Takes the space that is left and lets its text be cut.
pub fn grow() -> Div {
    div().flex_1().min_w_0()
}

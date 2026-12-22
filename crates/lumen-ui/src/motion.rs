//! Movement. Light moves slowly, the interface reacts fast. With `LUMEN_REDUCED_MOTION=1`
//! everything jumps to its end.

use std::time::{Duration, Instant};

use gpui::{Animation, AnimationExt, Div, ElementId, IntoElement, ParentElement, SpringAnimation, SpringConfig, Styled, div, linear_color_stop, linear_gradient, px, relative};

use crate::theme::*;

pub fn reduced() -> bool {
    static R: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("LUMEN_REDUCED_MOTION").is_some_and(|v| !v.is_empty() && v != "0"));
    *R
}

/// cubic-bezier(0.16, 1, 0.3, 1), near enough: a quick start and a long glide.
pub fn ease_light(t: f32) -> f32 {
    1. - (1. - t).powi(5)
}
pub fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(4)
}

fn spring(to: f32) -> SpringAnimation<f32> {
    // As stiff as it can be without swinging over.
    SpringAnimation::new(SpringConfig::new(520., 46., 1.)).to(to)
}

/// The inside of a switch: the knob glides, the track fills. Starts in place, moves on a change.
pub fn switch(on: bool) -> [gpui::AnyElement; 2] {
    let to = if on { 1. } else { 0. };
    let mix = |v: f32, a: gpui::Hsla, b: gpui::Hsla| gpui::Hsla { l: a.l + (b.l - a.l) * v.clamp(0., 1.), ..a };
    let track = move |d: Div, v: f32| d.opacity(v.clamp(0., 1.));
    let knob = move |d: Div, v: f32| d.ml(px(16. * v)).bg(mix(v, control_knob(), surface_0()));
    let fill = div().absolute().inset_0().rounded_full().bg(action());
    let dot = div().relative().size(px(16.)).rounded_full();
    if reduced() {
        return [track(fill, to).into_any_element(), knob(dot, to).into_any_element()];
    }
    [fill.with_spring("track", spring(to), track).into_any_element(), dot.with_spring("knob", spring(to), knob).into_any_element()]
}

/// Comes in from a little to the side: `x` and `y` are where it starts. Not for elements that are
/// placed absolutely. The same `id` does not play twice in a row, a new one does.
pub fn enter<E: Styled + IntoElement + 'static>(id: impl Into<ElementId>, e: E, x: f32, y: f32) -> gpui::AnyElement {
    if reduced() {
        return e.into_any_element();
    }
    e.with_animation(id, Animation::new(Duration::from_millis(220)).with_easing(ease_out), move |e, t| {
        let e = e.opacity(t);
        // At rest nothing is left of it, so offsets of its own are free again.
        if t < 1. { e.relative().left(px(x * (1. - t))).top(px(y * (1. - t))) } else { e }
    })
    .into_any_element()
}

/// A value on its way: the app keeps one for each thing that opens and closes.
#[derive(Clone, Copy, Debug)]
pub struct Glide {
    from: f32,
    to: f32,
    at: Instant,
    ms: f32,
}

impl Glide {
    pub fn at(v: f32) -> Self {
        Glide { from: v, to: v, at: Instant::now(), ms: 0. }
    }
    /// From wherever it is now.
    pub fn aim(&mut self, to: f32, ms: u64, now: Instant) {
        if self.to != to {
            *self = Glide { from: self.value(now).0, to, at: now, ms: if reduced() { 0. } else { ms as f32 } };
        }
    }
    /// The value, and whether it still moves.
    pub fn value(&self, now: Instant) -> (f32, bool) {
        let t = if self.ms > 0. { now.duration_since(self.at).as_secs_f32() * 1000. / self.ms } else { 1. };
        if t >= 1. { (self.to, false) } else { (self.from + (self.to - self.from) * ease_out(t), true) }
    }
}

/// Text of something in progress: breathes instead of shimmering.
pub fn working(id: impl Into<ElementId>, d: Div) -> gpui::AnyElement {
    if reduced() {
        return d.muted().into_any_element();
    }
    d.strong()
        .with_animation(id, Animation::new(Duration::from_millis(1800)).repeat(), |d, t| {
            d.opacity(0.5 + 0.5 * (t * std::f32::consts::TAU).sin().abs())
        })
        .into_any_element()
}

/// The 1 px line under the composer while the agent works: four gradients in a row, moving.
pub fn progress(quiet: bool) -> gpui::AnyElement {
    let clear = |c: gpui::Hsla| gpui::Hsla { a: 0., ..c };
    let piece = |a: gpui::Hsla, b: gpui::Hsla| div().h_full().flex_1().bg(linear_gradient(90., linear_color_stop(a, 0.), linear_color_stop(b, 1.)));
    let c = |i| if quiet { ink_strong() } else { spectrum(i) };
    let line = div()
        .absolute()
        .top_0()
        .h(px(1.))
        .w(relative(1.))
        .flex()
        .child(piece(clear(c(0)), c(0)))
        .children((0..4).map(|i| piece(c(i), c(i + 1))))
        .child(piece(c(4), clear(c(4))));
    let frame = div().relative().h(px(1.)).w_full().overflow_hidden();
    if reduced() {
        return frame.child(line).into_any_element();
    }
    frame
        .child(line.with_animation("sweep", Animation::new(Duration::from_millis(1600)).repeat(), |l, t| l.left(relative(t * 2. - 1.))))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glide_turns_around_from_where_it_is() {
        let t0 = Instant::now();
        let after = |ms| t0 + Duration::from_millis(ms);
        let mut g = Glide::at(0.);
        assert_eq!(g.value(t0), (0., false));
        g.aim(100., 200, t0);
        let (half, moves) = g.value(after(60));
        assert!(half > 50. && half < 100. && moves, "{half}");
        g.aim(0., 200, after(60));
        assert_eq!(g.value(after(60)).0, half);
        assert_eq!(g.value(after(260)), (0., false));
    }
}

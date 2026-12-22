//! Refraction: a white beam comes in and leaves as five rays, one for each part of the
//! context. The panel's rows decide where the rays end.

use std::time::Duration;

use gpui::{Animation, AnimationExt, Bounds, Hsla, IntoElement, PathBuilder, Pixels, Styled, Window, canvas, fill, linear_color_stop, linear_gradient, point, px, size};

use crate::{motion, theme::*};

const FROM: (f32, f32) = (30., 140.);
const END: f32 = 86.;

/// `ys`: middle of each row, in pixels from the top. Draws in a 104 px wide column.
pub fn rays(ys: Vec<f32>, height: f32) -> gpui::AnyElement {
    let draw = |ys: Vec<f32>, t: f32| {
        canvas(|_, _, _| (), move |b, _, window, _| paint(b, &ys, t, window)).absolute().top_0().left_0().w(px(104.))
    };
    if motion::reduced() {
        return draw(ys, 1.).h(px(height)).into_any_element();
    }
    gpui::div()
        .absolute()
        .top_0()
        .left_0()
        .w(px(104.))
        .h(px(height))
        // 900 ms a ray, 70 ms between them, then the nodes.
        .with_animation("rays", Animation::new(Duration::from_millis(1250)), move |d, t| {
            use gpui::ParentElement;
            d.child(draw(ys.clone(), t).h(px(height)))
        })
        .into_any_element()
}

fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (gpui::Rgba::from(a), gpui::Rgba::from(b));
    gpui::Rgba { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: a.a + (b.a - a.a) * t }.into()
}

fn paint(b: Bounds<Pixels>, ys: &[f32], t: f32, window: &mut Window) {
    let at = |x: f32, y: f32| b.origin + point(px(x), px(y));
    let white = ink_strong();
    window.paint_quad(fill(
        Bounds::new(at(0., FROM.1 - 0.75), size(px(30.), px(1.5))),
        linear_gradient(90., linear_color_stop(Hsla { a: 0., ..white }, 0.), linear_color_stop(white, 1.)),
    ));
    let ms = t * 1250.;
    for (i, &y) in ys.iter().enumerate() {
        let hue = spectrum(i);
        let p = motion::ease_light(((ms - i as f32 * 70.) / 900.).clamp(0., 1.));
        // The curve in short pieces: each has one colour, together they run from white to the hue.
        const N: usize = 28;
        let curve = |t: f32| {
            let u = 1. - t;
            let bez = |a: f32, b: f32, c: f32, d: f32| u * u * u * a + 3. * u * u * t * b + 3. * u * t * t * c + t * t * t * d;
            (bez(FROM.0, 62., 54., END), bez(FROM.1, FROM.1, y, y))
        };
        for (width, alpha) in [(5., 0.10), (3., 0.12), (1.4, 1.)] {
            for k in 0..N {
                let (a, z) = (k as f32 / N as f32, ((k + 1) as f32 / N as f32).min(p));
                if a >= p {
                    break;
                }
                let (p0, p1) = (curve(a), curve(z));
                let mut path = PathBuilder::stroke(px(width));
                path.move_to(at(p0.0, p0.1));
                path.line_to(at(p1.0, p1.1));
                if let Ok(path) = path.build() {
                    let c = mix(white, hue, ((a - 0.15) / 0.75).clamp(0., 1.));
                    window.paint_path(path, Hsla { a: alpha, ..c });
                }
            }
        }
        let pop = ((ms - 675. - i as f32 * 70.) / 280.).clamp(0., 1.);
        let r = if pop < 0.6 { pop / 0.6 * 1.4 } else { 1.4 - (pop - 0.6) / 0.4 * 0.4 };
        for (radius, alpha) in [(8. * r, 0.18), (3.5 * r, 1.)] {
            disc(window, at(END, y), radius, Hsla { a: alpha, ..hue });
        }
    }
    disc(window, at(FROM.0, FROM.1), 3.5, white);
}

fn disc(window: &mut Window, c: gpui::Point<Pixels>, r: f32, color: Hsla) {
    let b = Bounds::new(c - point(px(r), px(r)), size(px(2. * r), px(2. * r)));
    window.paint_quad(fill(b, color).corner_radii(px(r)));
}

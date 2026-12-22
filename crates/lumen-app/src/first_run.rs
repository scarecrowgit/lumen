//! The first run: model, folder, how much to ask. Three steps to the first answer.

use gpui::{Context, Entity, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, linear_color_stop, linear_gradient, prelude::FluentBuilder, px};
use lumen_proto::*;
use lumen_ui::*;

use crate::shell::Shell;

pub struct FirstRun {
    pub step: usize,
    pub mode: Mode,
    pub endpoint_seen: String,
    pub folder: Entity<Editor>,
}

impl FirstRun {
    pub fn new(folder: Entity<Editor>) -> Self {
        FirstRun { step: 0, mode: Mode::AskFirst, endpoint_seen: String::new(), folder }
    }
}

const NAMES: [&str; 3] = ["Connect a model", "Pick a folder", "Choose how much to ask"];

impl Shell {
    fn next_step(&mut self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.first.step += 1;
        cx.notify();
    }

    pub fn first_run(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let step = self.first.step;
        let connected = matches!(self.s.connection.state, ConnState::Connected { .. });
        let roomy = window.viewport_size().width > px(760.);
        // The beam of light comes from the left edge to the number of the step.
        let headline = |i: usize, about: &'static str| {
            div()
                .relative()
                .child(col().gap(px(10.)).child(div().display().child(NAMES[i])).child(div().muted().child(about)))
                .when(roomy, |d| {
                    let clear = gpui::Hsla { a: 0., ..ink_strong() };
                    d.child(div().absolute().left(px(-440.)).top(px(21.)).w(px(384.)).h(px(1.5)).bg(linear_gradient(90., linear_color_stop(clear, 0.), linear_color_stop(ink_strong(), 1.))))
                        .child(div().absolute().left(px(-42.)).top(px(13.)).num().text_size(px(14.)).strong().child(format!("0{}", i + 1)))
                })
        };
        let mut d = col().w_full().max_w(px(560.)).gap(px(32.));
        for i in 0..step {
            let value = if i == 0 { self.s.connection.endpoint.trim_start_matches("https://").trim_start_matches("http://").to_owned() } else { paths::tilde(&self.s.project) };
            d = d.child(
                row()
                    .relative()
                    .gap(px(12.))
                    .pb(px(16.))
                    .when(i > 0, |d| d.mt(px(-16.)))
                    .border_b_1()
                    .border_color(line_1())
                    .when(roomy, |d| d.child(div().absolute().left(px(-42.)).num().subtle().child(format!("0{}", i + 1))))
                    .child(div().flex_none().muted().child(NAMES[i]))
                    .child(grow().mono().subtle().text_right().truncate().child(value))
                    .child(link(("change", i), "Change").on_click(cx.listener(move |s, _, _, cx| {
                        s.first.step = i;
                        cx.notify();
                    }))),
            );
        }
        d = match step {
            0 => {
                let found = self.s.connection.found_env.clone();
                let scripted = self.s.connection.scripted;
                let form = self.connect_form(cx).into_any_element();
                d.child(
                    col()
                        .gap(px(28.))
                        .child(headline(0, "Any Anthropic or OpenAI-compatible endpoint. The key is kept in a file only you can read."))
                        .when(scripted, |d| d.child(note().child(div().strong().child("Demo: a scripted model is connected")).child(div().small().muted().child("No key is needed. The engine, the tools and the sandbox are real."))))
                        .children(found.filter(|_| !scripted).map(|k| {
                            row()
                                .min_h(px(56.))
                                .gap(px(12.))
                                .border_t_1()
                                .border_b_1()
                                .border_color(line_1())
                                .child(row().flex_1().gap(px(6.)).child("Found").child(div().mono().strong().child(k.clone())))
                                .child(small_button("use-env", if self.s.connection.key_from == k { "In use" } else { "Use it" }, false).on_click(cx.listener(|s, _, _, cx| s.test_connection(true, cx))))
                        }))
                        .when(!scripted, |d| d.child(form))
                        .child(
                            row()
                                .gap(px(16.))
                                .pt(px(8.))
                                .child(button("continue-1", "Continue", connected).when(!connected, |d| d.opacity(0.4)).when(connected, |d| d.on_click(cx.listener(Self::next_step))))
                                .when(!connected, |d| d.child(div().small().subtle().child("Test the connection to continue"))),
                        ),
                )
            }
            1 => {
                let now = self.s.project.clone();
                let p = self.project().cloned();
                let picked = p.is_some();
                let list = self.s.projects.clone();
                let found = p.map(|p| {
                    let mut c = col().pt(px(10.));
                    let row_of = |t: String, more: &'static str| row().min_h(px(48.)).gap(px(16.)).border_t_1().border_color(line_1()).child(grow().strong().child(t)).child(div().small().muted().child(more));
                    if p.instructions > 0 {
                        c = c.child(row_of(if p.instructions == 1 { format!("{} · 1 file", p.instruction_name) } else { format!("Instructions · {} files", p.instructions) }, "Loaded by themselves"));
                    }
                    if p.skills > 0 {
                        c = c.child(row_of(format!("Skills · {}", p.skills), "Opened when needed"));
                    }
                    if !p.runs.is_empty() {
                        c = c.child(row_of(format!("Things that can run · {}", p.runs.len()), "You approve these after Start"));
                    }
                    if p.instructions + p.skills + p.runs.len() == 0 {
                        c = c.child(div().muted().child("Nothing found here. Lumen works without it, and you can add instructions later."));
                    }
                    c
                });
                d.child(
                    col()
                        .gap(px(28.))
                        .child(headline(1, "The agent works inside this folder and asks before going outside it."))
                        .child(
                            col().gap(px(8.)).child(div().small().muted().child("Open a folder")).child(row().gap(px(8.)).child(field(false).flex_1().min_w_0().mono().child(self.first.folder.clone())).child(button("browse", "Browse…", false).on_click(cx.listener(|s, _, w, cx| s.pick_folder(w, cx)))).child(button("open-path", "Open", false).on_click(cx.listener(|s, _, _, cx| {
                                let path = s.first.folder.read(cx).text().to_owned();
                                s.send(Request::OpenProject { path });
                            })))),
                        )
                        .when(!list.is_empty(), |d| {
                            d.child(col().child(div().pb(px(10.)).child(label("Recent"))).children(list.iter().enumerate().map(|(i, p)| {
                                let path = p.path.clone();
                                choice(("recent", i), p.path == now, div().mono().child(paths::tilde(&p.path))).py(px(11.)).on_click(cx.listener(move |s, _, _, _| s.send(Request::OpenProject { path: path.clone() })))
                            })))
                        })
                        .children(found.map(|f| col().border_t_1().border_color(line_1()).pt(px(20.)).child(label("Found in this folder")).child(f)))
                        .child(row().gap(px(16.)).child(button("continue-2", "Continue", picked).when(!picked, |d| d.opacity(0.4)).when(picked, |d| d.on_click(cx.listener(Self::next_step)))).child(link("skip-2", "Skip").on_click(cx.listener(Self::next_step)))),
                )
            }
            _ => {
                let mode = self.first.mode;
                let ok = self.s.sandbox.ok;
                d.child(
                    col()
                        .gap(px(28.))
                        .child(headline(2, "You can change this for each chat, right next to the message field."))
                        .child(col().children(Mode::ALL.map(|m| {
                            choice(m.key(), m == mode, col().gap(px(3.)).child(div().text_size(px(15.)).font_weight(MEDIUM).strong().child(m.name())).child(m.about())).py(px(18.)).on_click(cx.listener(move |s, _, _, cx| {
                                s.first.mode = m;
                                cx.notify();
                            }))
                        })))
                        .child(div().border_t_1().border_color(line_1()).pt(px(18.)).small().muted().child(if ok {
                            "Commands run in a sandbox. They can't see your home folder or secrets.".to_owned()
                        } else {
                            format!("Sandbox isn't available. Every command will ask first. Install bubblewrap to fix it. {}", self.s.sandbox.detail)
                        }))
                        .child(row().child(button("start", "Start", true).on_click(cx.listener(|s, _, _, _| {
                            let mode = s.first.mode;
                            s.send(Request::FinishFirstRun { mode });
                        })))),
                )
            }
        };
        for i in step + 1..3 {
            d = d.child(
                div()
                    .relative()
                    .pt(px(16.))
                    .when(i > step + 1, |d| d.mt(px(-16.)))
                    .border_t_1()
                    .border_color(line_1())
                    .subtle()
                    .when(roomy, |d| d.child(div().absolute().left(px(-42.)).num().child(format!("0{}", i + 1))))
                    .child(NAMES[i]),
            );
        }
        col()
            .size_full()
            .child(row().flex_none().h(px(72.)).px(px(32.)).gap(px(10.)).child(icon("logo", 20.).text_color(ink_strong())).child(div().text_size(px(15.)).font_weight(MEDIUM).strong().child("Lumen")))
            .child(col().id("first-run").flex_1().min_h_0().overflow_y_scroll().items_center().px(px(48.)).pt(px(48.)).pb(px(64.)).child(motion::enter(("step-in", step), div().w_full().max_w(px(560.)).child(d), 0., 10.)))
    }
}

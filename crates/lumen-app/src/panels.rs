//! The right side of the chat: Context (what the model sees) and Changes (what it changed).

use gpui::{Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px};
use lumen_proto::*;
use lumen_ui::*;

use crate::shell::{Menu, Panel, Shell, bar, bar_title, wrap_code};

const ROW: f32 = 56.;
const ITEM: f32 = 54.;

impl Shell {
    pub fn context_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.s.session.clone().unwrap_or_default();
        let turn = self.turn.min(s.context.len().saturating_sub(1));
        let c = s.context.get(turn).cloned().unwrap_or_default();
        let new = s.items.is_empty();
        let share = c.total as f32 / c.window.max(1) as f32;
        let full = share >= 0.85 && turn == 0;
        let name = if new {
            "First message".to_owned()
        } else if turn == 0 {
            "This turn".into()
        } else {
            c.label.split(':').next().unwrap_or("").to_owned()
        };
        let header = bar()
            .child(grow().child(bar_title("Context")))
            .child(menu_button("turn", name, self.menu == Menu::Turn).when(s.context.len() > 1, |d| d.on_click(cx.listener(|s, _, _, cx| s.flip(Menu::Turn, cx)))))
            .child(icon_button("close-context", "close", false).on_click(cx.listener(|s, _, _, cx| {
                s.panel = Panel::None;
                cx.notify();
            })));

        // Rays end at the middle of each row, wherever the open ones push it.
        let (mut top, mut ys) = (0., vec![]);
        let mut rows = col().pl(px(104.));
        for (i, p) in c.parts.iter().enumerate().take(5) {
            let open = self.open_parts[i] && !p.items.is_empty();
            // The rays follow the rows while they move apart.
            let high = self.glide(format!("part-{i}"), if open { p.items.len() as f32 * ITEM + 8. } else { 0. }, 240);
            ys.push(top + ROW / 2.);
            top += ROW + high;
            rows = rows.child(
                row()
                    .id(("part", i))
                    .tab_index(0)
                    .h(px(ROW))
                    .gap(px(8.))
                    .cursor_pointer()
                    .focus_visible(|s| s.bg(surface_2()))
                    .child(div().w(px(22.)).flex_none().num().subtle().child(format!("0{}", i + 1)))
                    .child(grow().flex().flex_col().child(div().font_weight(MEDIUM).strong().child(p.name.clone())).child(div().small().subtle().truncate().child(p.sub.clone())))
                    .child(div().num().text_size(px(13.)).strong().child(approx(p.tokens)))
                    .child(chevron(16., self.turn_of(format!("part-{i}"), open)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.open_parts[i] = !s.open_parts[i];
                        cx.notify();
                    })),
            );
            if high > 0.5 {
                rows = rows.child(col().h(px(high)).overflow_hidden().children(p.items.iter().enumerate().map(|(k, it)| {
                    let path = it.path.clone();
                    col()
                        .h(px(ITEM))
                        .flex_none()
                        .justify_center()
                        .border_t_1()
                        .border_color(line_1())
                        .child(row().gap(px(12.)).child(grow().mono().text_size(px(12.5)).truncate().child(select::text(it.name.clone()))).child(div().num().muted().child(approx(it.tokens))))
                        .child(row().gap(px(12.)).child(grow().small().subtle().truncate().child(select::text(it.why.clone()))).when(!it.path.is_empty() && i < 3, |d| {
                            d.child(link(("open-item", i * 1000 + k), "Open file").on_click(cx.listener(move |s, _, _, cx| s.open_library_file(&path, cx))))
                        }))
                })));
            }
        }
        let note = if new {
            "This goes out with your first message."
        } else if full {
            "The window is almost full. Lumen compacts the chat before the next request."
        } else {
            ""
        };
        let total_note = if !c.counted { "An estimate until the first reply".to_owned() } else { format!("{:.0}% used, counted by the provider", (share * 100.).max(1.)) };
        let session = s.id.clone();
        let can = !new && turn == 0 && !s.compacting && s.status == Status::Idle;
        let total = div()
            .ml(px(20.))
            .mt(px(12.))
            .py(px(18.))
            .border_t_1()
            .border_color(line_1())
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                grow()
                    .child(row().gap(px(6.)).text_size(px(22.)).line_height(px(28.)).font_weight(MEDIUM).strong().child(kilo(c.total)).child(div().muted().child(format!("of {}k", c.window / 1000))))
                    .child(div().small().subtle().child(select::text(total_note))),
            )
            .child(small_button("compact", "Compact now", false).when(!can, |d| d.opacity(0.4)).when(can, |d| d.on_click(cx.listener(move |s, _, _, _| s.send(Request::Compact { session: session.clone() })))));
        let skipped = c.not_loaded.len();
        let open = self.not_loaded;
        let rest = div()
            .ml(px(20.))
            .border_t_1()
            .border_color(line_1())
            .child(
                row()
                    .id("not-loaded")
                    .tab_index(0)
                    .h(px(52.))
                    .gap(px(8.))
                    .cursor_pointer()
                    .focus_visible(|s| s.bg(surface_2()))
                    .child(grow().muted().child("Not loaded"))
                    .child(div().num().subtle().child(skipped.to_string()))
                    .child(chevron(16., self.turn_of("not-loaded", open)))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.not_loaded = !s.not_loaded;
                        cx.notify();
                    })),
            )
            .when(open, |d| {
                d.child(motion::enter("not-loaded-in", col().children(c.not_loaded.iter().map(|i| {
                    col().py(px(10.)).border_t_1().border_color(line_1()).child(div().mono().truncate().child(select::text(i.name.clone()))).child(div().small().subtle().child(select::text(i.why.clone())))
                })), 0., -6.))
            });
        let turns = self.shows(Menu::Turn).then(|| {
            let m = menu().id("turns").w(px(300.)).max_h(px(400.)).overflow_y_scroll().children(s.context.iter().enumerate().map(|(i, t)| {
                item(("turn-item", i), i == turn)
                    .child(grow().truncate().child(if i == 0 { "This turn".to_owned() } else { t.label.clone() }))
                    .child(div().num().subtle().child(kilo(t.total)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.turn = i;
                        s.close_menu(cx);
                    }))
            }));
            div().absolute().top(px(50.)).right(px(52.)).child(self.as_menu(Menu::Turn, -6., m, cx))
        });
        col()
            .relative()
            .child(select::Field("panel"))
            .flex_none()
            .w(px(420.))
            .h_full()
            .bg(surface_0())
            .border_l_1()
            .border_color(line_1())
            .child(header)
            .child(
                col()
                    .id("context-body")
                    .track_scroll(&self.cards.context_scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pt(px(20.))
                    .pb(px(32.))
                    .pr(px(20.))
                    .when(!note.is_empty(), |d| d.child(div().pl(px(20.)).pb(px(16.)).child(select::text(note))))
                    .child(div().relative().flex_none().child(rays::rays(ys, top.max(280.))).child(rows))
                    .child(total)
                    .when(s.compacting, |d| {
                        d.child(
                            col()
                                .ml(px(20.))
                                .pb(px(18.))
                                .child(motion::working("compacting", div().child("Compacting…")))
                                .child(div().small().subtle().child(select::text("The originals stay in the chat history. Instructions load again afterwards."))),
                        )
                    })
                    .child(rest)
                    .children(crate::cards::usage(&s.usage)),
            )
            .children(turns)
    }

    pub fn changes_panel(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.s.session.clone().unwrap_or_default();
        let at = self.change.min(s.changes.len().saturating_sub(1));
        let (add, del) = s.changes.iter().fold((0, 0), |a, c| (a.0 + c.added, a.1 + c.removed));
        let sum = match s.changes.len() {
            0 => String::new(),
            1 => format!("1 file +{add} −{del}"),
            n => format!("{n} files +{add} −{del}"),
        };
        let wide = self.wide && !Self::overlay(window);
        let session = s.id.clone();
        let mut body = col().id("changes-body").flex_1().min_h_0().overflow_y_scroll().px(px(20.)).pt(px(12.)).pb(px(24.)).gap(px(16.));
        if let Some(c) = s.changes.get(at) {
            let (sess, path) = (s.id.clone(), c.path.clone());
            body = body
                .child(col().children(s.changes.iter().enumerate().map(|(i, c)| {
                    row()
                        .id(("change", i))
                        .tab_index(0)
                        .min_h(px(44.))
                        .gap(px(12.))
                        .border_b_1()
                        .border_color(line_1())
                        .cursor_pointer()
                        .text_color(if i == at { ink_strong() } else { ink_muted() })
                        .focus_visible(|s| s.bg(surface_2()))
                        .child(grow().mono().truncate().child(c.path.clone()))
                        .child(div().num().child(format!("+{} −{}", c.added, c.removed)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.change = i;
                            cx.notify();
                        }))
                })))
                .child(
                    row().min_h(px(32.)).gap(px(12.)).child(grow().mono().strong().truncate().child(select::text(c.path.clone()))).child(if c.foreign {
                        div().small().strong().child(select::text("Changed since. Review before undoing.")).into_any_element()
                    } else {
                        small_button("undo-file", "Undo this file", false)
                            .on_click(cx.listener(move |s, _, _, _| s.send(Request::UndoFile { session: sess.clone(), path: path.clone() })))
                            .into_any_element()
                    }),
                )
                .child(code("change-diff", wrap_code(&c.diff), false).flex_none());
        } else {
            body = body.child(div().pt(px(12.)).muted().child(select::text("No changed files in this chat.")));
        }
        let can = s.changes.iter().any(|c| c.this_turn && !c.foreign);
        col()
            .relative()
            .child(select::Field("panel"))
            .w_full()
            .h_full()
            .bg(surface_0())
            .border_l_1()
            .border_color(line_1())
            .child(
                bar()
                    .child(bar_title("Changes"))
                    .child(grow().num().subtle().child(sum))
                    // Over the page there is no other width.
                    .children((!Self::overlay(window)).then(|| icon_button("wide", "wide", wide).on_click(cx.listener(|s, _, _, cx| {
                        s.wide = !s.wide;
                        cx.notify();
                    }))))
                    .child(icon_button("close-changes", "close", false).on_click(cx.listener(|s, _, _, cx| {
                        s.panel = Panel::None;
                        cx.notify();
                    }))),
            )
            .child(body)
            .child(
                row()
                    .flex_none()
                    .px(px(20.))
                    .py(px(14.))
                    .gap(px(16.))
                    .border_t_1()
                    .border_color(line_1())
                    .child(grow().small().subtle().child(select::text("Covers edits made by the agent. Changes made by commands can't be undone here.")))
                    .child(small_button("undo-turn", "Undo this turn", false).when(!can, |d| d.opacity(0.4)).when(can, |d| {
                        d.on_click(cx.listener(move |s, _, _, _| s.send(Request::UndoTurn { session: session.clone() })))
                    })),
            )
    }
}

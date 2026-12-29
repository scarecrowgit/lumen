//! Cards in the chat that wait for the user's next words: a plan to agree to.

use gpui::{AnyElement, AppContext, Context, Entity, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px};
use lumen_proto::*;
use lumen_ui::*;

use crate::shell::Shell;

pub struct Cards {
    /// "What should change?" under a plan.
    change: Entity<Editor>,
    _subs: Vec<Subscription>,
}

impl Cards {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let change = cx.new(|cx| Editor::line("What should change?", cx));
        let subs = vec![cx.subscribe_in(&change, window, |s: &mut Shell, _, e: &EditorEvent, _, cx| {
            if *e == EditorEvent::Submit {
                s.change_plan(cx);
            }
        })];
        Cards { change, _subs: subs }
    }
}

/// The card at row `n` still waits: nothing of its kind and no message came after it.
fn open(items: &[Item], n: usize) -> bool {
    let kind = items.get(n).map(std::mem::discriminant);
    !items.iter().skip(n + 1).any(|i| matches!(i, Item::User { .. }) || Some(std::mem::discriminant(i)) == kind)
}

impl Shell {
    /// Buttons show only when the turn is over: before that there is nothing to answer.
    fn waits(&self, n: usize) -> bool {
        self.session().is_some_and(|s| matches!(s.status, Status::Idle | Status::Interrupted) && !s.compacting && open(&s.items, n))
    }

    fn start_plan(&mut self, mode: Mode) {
        let session = self.some_session();
        self.list.scroll_to_end();
        self.send(Request::SetMode { session: session.clone(), mode });
        self.send(Request::Send { session, text: "Go ahead with the plan.".into(), now: false });
    }

    fn change_plan(&mut self, cx: &mut Context<Self>) {
        let text = self.cards.change.read(cx).text().trim().to_owned();
        if !text.is_empty() {
            self.cards.change.update(cx, |e, cx| e.set_text("", cx));
            let session = self.some_session();
            self.list.scroll_to_end();
            self.send(Request::Plan { session, text });
        }
    }

    pub fn plan_card(&mut self, n: usize, text: String, cx: &mut Context<Self>) -> AnyElement {
        card()
            .child(label("Plan"))
            .child(markdown::view(&text))
            .when(self.waits(n), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(button("plan-free", "Start, edit freely", true).on_click(cx.listener(|s, _, _, _| s.start_plan(Mode::WorkInFolder))))
                        .child(button("plan-ask", "Start, ask first", false).on_click(cx.listener(|s, _, _, _| s.start_plan(Mode::AskFirst)))),
                )
                .child(
                    row()
                        .gap(px(8.))
                        .child(field(false).flex_1().min_w_0().child(self.cards.change.clone()))
                        .child(button("plan-change", "Send", false).on_click(cx.listener(|s, _, _, cx| s.change_plan(cx)))),
                )
            })
            .into_any_element()
    }
}

fn card() -> gpui::Div {
    col().border_1().border_color(line_3()).rounded(px(14.)).bg(surface_1()).p(px(20.)).gap(px(14.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_waits_until_something_answers_it() {
        let plan = || Item::Plan { text: "p".into() };
        let user = || Item::User { text: "u".into(), turn: 1, at_ms: 0 };
        assert!(open(&[user(), plan(), Item::Text { text: "t".into() }], 1));
        assert!(!open(&[plan(), user()], 0));
        assert!(!open(&[plan(), plan()], 0) && open(&[plan(), plan()], 1));
    }
}

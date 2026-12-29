//! Cards in the chat that wait for the user's next words: a plan to agree to, a question with
//! choices.

use gpui::{AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px};
use lumen_proto::*;
use lumen_ui::*;

use crate::shell::Shell;

pub struct Cards {
    /// "What should change?" under a plan.
    change: Entity<Editor>,
    /// An answer of one's own under a question.
    own: Entity<Editor>,
    /// Options ticked so far: (chat, row, which).
    ticked: (String, usize, Vec<usize>),
    /// The goal is shown in full.
    goal_open: bool,
    /// The Context panel's scroll: `/usage` goes to its end.
    pub context_scroll: gpui::ScrollHandle,
    _subs: Vec<Subscription>,
}

impl Cards {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let change = cx.new(|cx| Editor::line("What should change?", cx));
        let own = cx.new(|cx| Editor::line("Or answer in your own words", cx));
        let subs = vec![
            cx.subscribe_in(&change, window, |s: &mut Shell, _, e: &EditorEvent, _, cx| {
                if *e == EditorEvent::Submit {
                    s.change_plan(cx);
                }
            }),
            cx.subscribe_in(&own, window, |s: &mut Shell, _, e: &EditorEvent, _, cx| {
                if *e == EditorEvent::Submit {
                    s.answer_own(cx);
                }
            }),
        ];
        Cards { change, own, ticked: Default::default(), goal_open: false, context_scroll: Default::default(), _subs: subs }
    }
}

/// Which options the answer names: it is the next message, one label to a line.
fn chosen(items: &[Item], n: usize, options: &[Choice]) -> Vec<bool> {
    let answer = items.iter().skip(n + 1).find_map(|i| match i {
        Item::User { text, .. } => Some(text.as_str()),
        _ => None,
    });
    options.iter().map(|o| answer.is_some_and(|a| a.lines().any(|l| l == o.label))).collect()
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

    /// A card grows and shrinks without its row changing: the list has to measure it again.
    pub fn sync_cards(&mut self, old: &Snapshot) {
        let Some(s) = &self.s.session else { return };
        let was = old.session.as_ref();
        if was.is_some_and(|w| w.status == s.status && w.compacting == s.compacting && w.items.len() == s.items.len()) {
            return;
        }
        for (n, i) in s.items.iter().enumerate() {
            if matches!(i, Item::Plan { .. } | Item::Question { .. }) {
                self.list.remeasure_items(n..n + 1);
            }
        }
    }

    fn answer_with(&mut self, text: String) {
        let session = self.some_session();
        self.list.scroll_to_end();
        self.send(Request::Send { session, text, now: false });
    }

    fn answer_own(&mut self, cx: &mut Context<Self>) {
        let text = self.cards.own.read(cx).text().trim().to_owned();
        if !text.is_empty() {
            self.cards.own.update(cx, |e, cx| e.set_text("", cx));
            self.answer_with(text);
        }
    }

    fn ticks(&self, n: usize) -> &[usize] {
        let (chat, row, which) = &self.cards.ticked;
        if *chat == self.session_id() && *row == n { which } else { &[] }
    }

    fn tick(&mut self, n: usize, i: usize, cx: &mut Context<Self>) {
        let mut which = self.ticks(n).to_vec();
        match which.iter().position(|x| *x == i) {
            Some(at) => drop(which.remove(at)),
            None => which.push(i),
        }
        which.sort();
        self.cards.ticked = (self.session_id(), n, which);
        self.list.remeasure_items(n..n + 1);
        cx.notify();
    }

    pub fn question_card(&mut self, n: usize, text: String, options: Vec<Choice>, multiple: bool, cx: &mut Context<Self>) -> AnyElement {
        let waits = self.waits(n);
        let was = self.session().map(|s| chosen(&s.items, n, &options)).unwrap_or_default();
        let ticks = self.ticks(n).to_vec();
        let labels: Vec<String> = options.iter().map(|o| o.label.clone()).collect();
        let rows = options.into_iter().enumerate().map(|(i, o)| {
            let on = if waits { ticks.contains(&i) } else { was.get(i) == Some(&true) };
            let label = o.label.clone();
            row()
                .id(("option", n * 8 + i))
                .min_h(px(40.))
                .px(px(12.))
                .py(px(8.))
                .gap(px(12.))
                .rounded(px(10.))
                .border_1()
                .border_color(if on { ink_strong() } else { line_2() })
                .when(on, |d| d.bg(surface_2()))
                .when(waits, |d| {
                    d.tab_index(0).cursor_pointer().hover(|s| s.bg(surface_2())).focus_visible(|s| s.border_color(ink_strong())).on_click(cx.listener(move |s, _, _, cx| {
                        if multiple { s.tick(n, i, cx) } else { s.answer_with(label.clone()) }
                    }))
                })
                .child(div().flex_none().font_weight(MEDIUM).text_color(if on || waits { ink_strong() } else { ink_muted() }).child(select::text(o.label)))
                .child(grow().small().muted().child(select::text(o.about)))
                .when(on, |d| d.child(icon("check", 14.).text_color(ink_strong())))
        });
        let rows: Vec<_> = rows.collect();
        card()
            .child(col().gap(px(6.)).child(label(if multiple { "Question · several answers" } else { "Question" })).child(markdown::view(&text)))
            .child(col().gap(px(6.)).children(rows))
            .when(waits, |d| {
                let send = multiple.then(|| {
                    let none = ticks.is_empty();
                    row().child(button("answer-ticked", "Send", !none).when(none, |d| d.opacity(0.4)).when(!none, |d| {
                        d.on_click(cx.listener(move |s, _, _, _| {
                            let words: Vec<&str> = s.ticks(n).iter().filter_map(|i| labels.get(*i).map(String::as_str)).collect();
                            let words = words.join("\n");
                            s.answer_with(words)
                        }))
                    }))
                });
                d.children(send).child(
                    row()
                        .gap(px(8.))
                        .child(field(false).flex_1().min_w_0().child(self.cards.own.clone()))
                        .child(button("answer-own", "Answer", false).on_click(cx.listener(|s, _, _, cx| s.answer_own(cx)))),
                )
            })
            .into_any_element()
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

    pub fn goal_command(&mut self, args: &str, cx: &mut Context<Self>) {
        let set = self.session().is_some_and(|s| s.goal.is_some());
        match args {
            "" if set => self.cards.goal_open = !self.cards.goal_open,
            "" => self.error = "There is no goal. /goal <condition> sets one.".into(),
            "clear" => self.send(Request::Goal { session: self.some_session(), condition: None }),
            _ => {
                self.list.scroll_to_end();
                self.send(Request::Goal { session: self.some_session(), condition: Some(args.to_owned()) });
            }
        }
        cx.notify();
    }

    /// The goal above the field: what, how far, Stop. A click on it shows all of it.
    pub fn goal_row(&mut self, goal: Goal, cx: &mut Context<Self>) -> AnyElement {
        let open = self.cards.goal_open;
        let far = if goal.checking { "checking…".to_owned() } else { format!("turn {}", goal.turns) };
        col()
            .px(px(4.))
            .gap(px(2.))
            .child(
                row()
                    .gap(px(8.))
                    .small()
                    .child(label("Goal"))
                    .child(div().id("goal").flex_1().min_w_0().cursor_pointer().when(!open, |d| d.truncate()).child(select::text(goal.condition)).on_click(cx.listener(|s, _, _, cx| {
                        if !select::active() {
                            s.cards.goal_open = !s.cards.goal_open;
                            cx.notify();
                        }
                    })))
                    .child(div().flex_none().muted().child(far))
                    .child(small_button("goal-stop", "Stop", false).h(px(26.)).on_click(cx.listener(|s, _, _, _| s.send(Request::Goal { session: s.some_session(), condition: None })))),
            )
            .when(open && !goal.reason.is_empty(), |d| d.child(div().small().muted().child(select::text(goal.reason))))
            .into_any_element()
    }

    pub fn loop_command(&mut self, args: &str) {
        let (every, text) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        match every {
            "" => self.error = "Say how often and what: /loop 5m check the build".into(),
            "stop" | "clear" if text.is_empty() => self.send(Request::Loop { session: self.some_session(), every: String::new(), text: String::new() }),
            _ => self.send(Request::Loop { session: self.some_session(), every: every.to_owned(), text: text.trim().to_owned() }),
        }
    }

    /// The loop above the field: what, how often, when next, Stop.
    pub fn loop_row(&mut self, repeat: Repeat, cx: &mut Context<Self>) -> AnyElement {
        let left = repeat.next_ms.saturating_sub(now_ms()).div_ceil(1000);
        let when = match left {
            0 => "due".to_owned(),
            1..60 => format!("next in {left}s"),
            60..3600 => format!("next in {}m", left.div_ceil(60)),
            _ => format!("next in {}h {}m", left / 3600, left % 3600 / 60),
        };
        row()
            .px(px(4.))
            .gap(px(8.))
            .small()
            .child(label("Loop"))
            .child(grow().truncate().child(select::text(repeat.text)))
            .child(div().flex_none().muted().child(format!("every {} · {when}", repeat.every)))
            .child(small_button("loop-stop", "Stop", false).h(px(26.)).on_click(cx.listener(|s, _, _, _| s.loop_command("stop"))))
            .into_any_element()
    }

    /// The side question above the field.
    pub fn side_card(&mut self, side: Side, cx: &mut Context<Self>) -> AnyElement {
        let answer = side.answer.clone();
        let question = side.question.clone();
        card()
            .p(px(14.))
            .gap(px(8.))
            .child(
                row()
                    .gap(px(8.))
                    .child(label("By the way"))
                    .child(grow().small().muted().truncate().child(select::text(side.question)))
                    .child(icon_button("side-close", "close", false).on_click(cx.listener(|s, _, _, _| s.close_side()))),
            )
            .when(!side.answer.is_empty(), |d| d.child(div().id("side-answer").max_h(px(260.)).overflow_y_scroll().child(markdown::view(&side.answer))))
            .when(!side.error.is_empty(), |d| d.child(div().small().strong().child(select::text(side.error))))
            .when(!side.done, |d| d.child(motion::working("side", div().small().child("Thinking…"))))
            .when(side.done, |d| {
                d.child(
                    row()
                        .gap(px(8.))
                        .when(!answer.is_empty(), |d| {
                            d.child(small_button("side-copy", "Copy", false).on_click(cx.listener(move |_, _, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(answer.clone())))))
                        })
                        .child(small_button("side-ask", "Ask in the chat", false).on_click(cx.listener(move |s, _, _, _| {
                            s.answer_with(question.clone());
                            s.close_side();
                        }))),
                )
            })
            .into_any_element()
    }

    pub fn close_side(&mut self) {
        let session = self.some_session();
        self.send(Request::CloseSide { session });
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

/// The end of the Context panel: tokens by model, as the provider counted them.
pub fn usage(spent: &[Spent]) -> Option<gpui::Div> {
    (!spent.is_empty()).then(|| {
        col().ml(px(20.)).pt(px(16.)).gap(px(10.)).border_t_1().border_color(line_1()).child(label("Token use")).children(spent.iter().map(|s| {
            let parts = [("input", s.input), ("cache read", s.cache_read), ("cache write", s.cache_write), ("output", s.output)];
            col()
                .gap(px(2.))
                .child(div().mono().truncate().child(select::text(s.model.clone())))
                .children(parts.map(|(name, n)| row().gap(px(12.)).child(grow().small().subtle().child(name)).child(div().num().muted().child(select::text(many(n))))))
        }))
    })
}

/// "812", "34.1k", "2.40M"
fn many(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..1_000_000 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.2}M", n as f64 / 1e6),
    }
}

fn card() -> gpui::Div {
    col().border_1().border_color(line_3()).rounded(px(14.)).bg(surface_1()).p(px(20.)).gap(px(14.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_ticks_its_options() {
        let options: Vec<Choice> = ["a", "b"].map(|l| Choice { label: l.into(), about: String::new() }).into();
        let user = |t: &str| Item::User { text: t.into(), turn: 1, at_ms: 0 };
        let q = Item::Note { text: String::new() };
        assert_eq!(chosen(&[q.clone(), user("a\nb")], 0, &options), [true, true]);
        assert_eq!(chosen(&[q.clone(), user("b"), user("a")], 0, &options), [false, true]);
        assert_eq!(chosen(&[q], 0, &options), [false, false]);
    }

    #[test]
    fn a_card_waits_until_something_answers_it() {
        let plan = || Item::Plan { text: "p".into() };
        let user = || Item::User { text: "u".into(), turn: 1, at_ms: 0 };
        assert!(open(&[user(), plan(), Item::Text { text: "t".into() }], 1));
        assert!(!open(&[plan(), user()], 0));
        assert!(!open(&[plan(), plan()], 0) && open(&[plan(), plan()], 1));
    }
}

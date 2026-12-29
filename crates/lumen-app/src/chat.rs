//! The chat: what was said, what the tools did, questions, and the field to write in.

use gpui::{
    AnyElement, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div,
    list, prelude::FluentBuilder, px, relative,
};
use lumen_proto::*;
use lumen_ui::*;

use crate::commands::{self, COMMANDS};
use crate::shell::{Menu, Page, Panel, Shell, bar, bar_title, wrap_code};

/// A row of the `/` or `@` menu.
struct Pick {
    name: String,
    about: String,
    group: &'static str,
}

/// A waiting message in one line: its words, and how many pictures go with them.
fn queued(text: &str) -> String {
    let (words, names) = lumen_proto::images::split(text);
    let pictures = match names.len() {
        0 => return words,
        1 => "1 picture".to_owned(),
        n => format!("{n} pictures"),
    };
    if words.is_empty() { pictures } else { format!("{words} · {pictures}") }
}

fn quiet_row(i: &Item) -> bool {
    matches!(i, Item::Tool { .. } | Item::Automation { .. } | Item::Blocked { .. })
}

impl Shell {
    /// Keep the list's idea of its rows in step with the chat: only rows that differ are
    /// measured again, so a long chat stays smooth.
    pub fn sync_list(&mut self, old: &Snapshot) {
        let new = self.s.session.as_ref();
        let (id, items) = new.map(|s| (s.id.clone(), &s.items[..])).unwrap_or_default();
        let n = items.len();
        let here = |chat: &str, row: usize| chat == id && matches!(items.get(row), Some(Item::User { .. }));
        self.editing.take_if(|e| !here(&e.chat, e.row));
        self.going_back.take_if(|(chat, row)| !here(chat, *row));
        if self.listed.0 != id || n < self.listed.1 {
            self.list.reset(n);
        } else {
            let was = old.session.as_ref().map(|s| &s.items[..]).unwrap_or_default();
            if n > self.listed.1 {
                self.list.splice(self.listed.1..self.listed.1, n - self.listed.1);
                // Rows look at their neighbours for spacing and for what is open by default.
                self.list.remeasure_items(self.listed.1.saturating_sub(2)..self.listed.1);
                let now = std::time::Instant::now();
                self.born.extend((self.listed.1..n).map(|i| (i, now)));
            }
            for i in 0..self.listed.1.min(was.len()) {
                if was[i] != items[i] {
                    self.list.remeasure_items(i..i + 1);
                }
            }
        }
        self.listed = (id, n);
        self.sync_cards(old);
    }

    /// Once a second while something runs, for the clocks in the rows.
    pub fn start_ticking(&mut self, cx: &mut Context<Self>) {
        let runs = |s: &Shell| {
            s.session().is_some_and(|c| c.items.iter().any(|i| matches!(i, Item::Tool { state: RunState::Running, .. })))
                || s.s.automations.iter().any(|a| a.runs.iter().any(|r| r.live))
                || s.session().is_some_and(|c| c.repeat.is_some())
        };
        if self.ticking || !runs(self) {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let go = this.update(cx, |s, cx| {
                    s.ticking = runs(s);
                    cx.notify();
                    s.ticking
                });
                if !matches!(go, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    pub fn sync_hint(&mut self, cx: &mut Context<Self>) {
        let hint = match self.session().map(|s| s.status) {
            Some(Status::Working) => "Add to the queue",
            Some(Status::Waiting) => "Waiting for your answer above",
            _ => "Ask for a change, / for skills, @ for files",
        };
        let offer = self.session().filter(|s| s.status == Status::Idle).map(|s| s.suggestion.clone()).filter(|s| !s.is_empty());
        let hint = offer.as_ref().map_or_else(|| hint.to_owned(), |s| format!("{s} · Tab"));
        self.composer.update(cx, |e, cx| {
            e.offer = offer.is_some();
            e.set_hint(hint, cx)
        });
    }

    // ── the field ────────────────────────────────────────────────────────────

    fn picks(&self, cx: &Context<Self>) -> Vec<Pick> {
        if self.picks_shut {
            return vec![];
        }
        let text = self.composer.read(cx).text();
        // A shell command: `/` and `@` are its own.
        if text.starts_with('!') {
            return vec![];
        }
        if text.starts_with('/') && !text.contains(char::is_whitespace) {
            let skills = self.s.library.iter().filter(|i| i.skill && i.active && !i.by_model_only).map(|i| Pick {
                name: format!("/{}", i.name),
                about: if i.hint.is_empty() { i.first.clone() } else { format!("{} · {}", i.hint, i.first) },
                group: "Skills",
            });
            // A skill of the user's own takes the place of a command of the same name.
            let mine = |name: &str| self.s.library.iter().any(|i| i.skill && i.active && !i.by_model_only && name[1..] == i.name);
            let own = COMMANDS.iter().filter(move |c| !mine(c.name)).map(|c| Pick { name: c.name.into(), about: if c.args.is_empty() { c.about.into() } else { format!("{} · {}", c.args, c.about) }, group: "Commands" });
            let q = text[1..].to_lowercase();
            let mut v: Vec<Pick> = skills.chain(own).filter(|p| p.name.to_lowercase().contains(&q)).collect();
            // The one typed in full comes first: Enter means it.
            v.sort_by_key(|p| p.name[1..].to_lowercase() != q);
            v.truncate(40);
            return v;
        }
        if let Some((name, typed)) = text.split_once(' ')
            && !typed.contains('\n')
            && let Some((group, values)) = self.values(name)
        {
            let q = typed.trim().to_lowercase();
            let fits = |v: &(String, String)| v.0.to_lowercase().contains(&q) || v.1.to_lowercase().contains(&q);
            return values.into_iter().filter(fits).map(|(value, about)| Pick { name: format!("{name} {value}"), about, group }).collect();
        }
        let last = text.rsplit(char::is_whitespace).next().unwrap_or("");
        if let Some(q) = last.strip_prefix('@') {
            let q = q.to_lowercase();
            let changed: Vec<&str> = self.session().map(|s| s.changes.iter().map(|c| c.path.as_str()).collect()).unwrap_or_default();
            let mut v: Vec<Pick> = self
                .s
                .files
                .iter()
                .filter(|f| f.to_lowercase().contains(&q))
                .map(|f| Pick { name: f.clone(), about: if changed.contains(&f.as_str()) { "Changed".into() } else { String::new() }, group: "" })
                .collect();
            // A match in the file's own name comes before one in its folder.
            v.sort_by_key(|p| (p.about.is_empty(), !p.name.rsplit('/').next().unwrap_or("").to_lowercase().contains(&q), p.name.len()));
            v.truncate(8);
            return v;
        }
        vec![]
    }

    pub fn on_composer(&mut self, _: &Entity<Editor>, e: &EditorEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.picks_shut &= *e != EditorEvent::Changed;
        let n = self.picks(cx).len();
        match e {
            EditorEvent::Changed => {
                if self.composer.read(cx).text() == "?" {
                    self.composer.update(cx, |c, cx| c.set_text("", cx));
                    return self.go(Page::Help, cx);
                }
                (self.lit, self.escaped) = (None, None);
                self.notice.clear();
                self.picked = 0;
                self.menu = Menu::None;
                self.composer.update(cx, |c, _| c.menu = n > 0);
            }
            EditorEvent::Up if n > 0 => self.picked = (self.picked + n - 1) % n,
            EditorEvent::Down if n > 0 => self.picked = (self.picked + 1) % n,
            EditorEvent::Tab if n > 0 => self.pick(self.picked, window, cx),
            EditorEvent::Tab if self.composer.read(cx).text().is_empty() => {
                if let Some(s) = self.session().map(|s| s.suggestion.clone()) {
                    self.composer.update(cx, |c, cx| c.set_text(s, cx));
                }
            }
            EditorEvent::Submit if n > 0 => self.pick(self.picked, window, cx),
            EditorEvent::Submit => self.submit(false, window, cx),
            EditorEvent::Cancel => {
                if n > 0 {
                    // Only the menu goes: what was typed stays.
                    self.picks_shut = true;
                    self.composer.update(cx, |c, _| c.menu = false);
                } else if !self.escape(cx) {
                    self.escape_idle(window, cx);
                }
            }
            EditorEvent::Up => self.up(window, cx),
            EditorEvent::Down => self.down(cx),
            EditorEvent::Back => self.next_mode(),
            EditorEvent::More => self.more_effort(1),
            EditorEvent::Less => self.more_effort(-1),
            EditorEvent::Picture => self.paste_picture(cx),
            _ => {}
        }
        let groups: Vec<_> = self.picks(cx).iter().map(|p| p.group).collect();
        // Files stand without a heading.
        self.picks_scroll.scroll_to_item(if groups.first() == Some(&"") { self.picked } else { crate::dialogs::child_of(&groups, self.picked) });
        cx.notify();
    }

    fn pick(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.picks(cx).into_iter().nth(i) else { return };
        let text = self.composer.read(cx).text().to_owned();
        // One that needs words after it waits for them in the field.
        // A value of a command: run it.
        if p.name.starts_with('/') && let Some((c, args)) = commands::parse(&p.name).filter(|(_, a)| !a.is_empty()) {
            self.composer.update(cx, |c, cx| {
                c.menu = false;
                c.set_text("", cx)
            });
            return self.own_command(c.name, args, window, cx);
        }
        let new = if commands::parse(&p.name).is_some_and(|(c, _)| c.args.starts_with('<')) {
            format!("{} ", p.name)
        } else if p.group == "Commands" {
            self.composer.update(cx, |c, cx| {
                c.menu = false;
                c.set_text("", cx)
            });
            return self.own_command(&p.name, "", window, cx);
        } else if p.group == "Skills" {
            format!("{} ", p.name)
        } else {
            let at = text.rfind('@').unwrap_or(0);
            format!("{}@{} ", &text[..at], p.name)
        };
        self.composer.update(cx, |c, cx| {
            c.menu = false;
            c.set_text(new, cx)
        });
    }

    fn submit(&mut self, now: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).text().trim().to_owned();
        if text.is_empty() && self.attached.is_empty() && !self.has_comments() {
            return;
        }
        if let Some((c, args)) = commands::parse(&text) {
            // These send words of their own, later or aside: pictures would be left behind.
            if !self.attached.is_empty() && !args.is_empty() && matches!(c.name, "/goal" | "/loop" | "/btw") {
                self.error = format!("Pictures cannot go with {}. Send them with an ordinary message.", c.name);
                return cx.notify();
            }
            self.composer.update(cx, |c, cx| c.set_text("", cx));
            return self.own_command(c.name, args, window, cx);
        }
        if let Some(command) = text.strip_prefix('!').map(str::trim) {
            if !command.is_empty() {
                self.composer.update(cx, |c, cx| c.set_text("", cx));
                self.list.scroll_to_end();
                self.send(Request::Shell { session: self.some_session(), command: command.to_owned() });
            }
            return;
        }
        if self.s.connection.models.is_empty() {
            self.error = "No model is connected. Open Settings and connect one.".into();
            return;
        }
        self.composer.update(cx, |c, cx| c.set_text("", cx));
        self.list.scroll_to_end();
        let text = self.with_comments(text);
        if let Some(r) = self.message(self.some_session(), text, now) {
            self.send(r);
        }
    }

    /// Stop the running turn. What waited in the queue is not sent any more, and not lost either.
    pub fn stop_turn(&mut self, cx: &mut Context<Self>) {
        let mut back = self.session().map(|c| c.queue.clone()).unwrap_or_default();
        if !back.is_empty() {
            back.extend(Some(self.composer.read(cx).text().to_owned()).filter(|t| !t.trim().is_empty()));
            self.composer.update(cx, |c, cx| c.set_text(back.join("\n\n"), cx));
        }
        self.send(Request::Stop { session: self.session_id() });
        cx.notify();
    }

    /// Escape twice in an empty field, with nothing running: `/rewind`.
    fn escape_idle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let idle = self.session().is_some_and(|s| !s.items.is_empty() && matches!(s.status, Status::Idle | Status::Interrupted));
        if !idle || self.page != Page::Chat || !self.composer.read(cx).text().is_empty() {
            return;
        }
        let now = std::time::Instant::now();
        if self.escaped.take().is_some_and(|at| now.duration_since(at).as_millis() < 700) {
            self.own_command("/rewind", "", window, cx);
        } else {
            self.escaped = Some(now);
        }
    }

    /// Shift+Tab: the next permission mode, around.
    fn next_mode(&mut self) {
        let Some(now) = self.session().map(|s| s.mode) else { return };
        let at = Mode::ALL.iter().position(|m| *m == now).unwrap_or(0);
        self.send(Request::SetMode { session: self.some_session(), mode: Mode::ALL[(at + 1) % Mode::ALL.len()] });
    }

    pub fn say_instead(&mut self, cx: &mut Context<Self>) {
        let text = self.instead.read(cx).text().trim().to_owned();
        if !text.is_empty() {
            self.instead.update(cx, |e, cx| e.set_text("", cx));
            self.send(Request::Send { session: self.some_session(), text, now: false });
        }
    }

    fn unqueue(&mut self, at: usize) -> Option<String> {
        let text = self.session()?.queue.get(at)?.clone();
        let session = self.session_id();
        self.send(Request::Unqueue { session, at, text: text.clone() });
        Some(text)
    }

    /// A message that waits goes back into the field, in front of what is there.
    pub fn take_back(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.unqueue(at) else { return };
        self.composer.update(cx, |c, cx| {
            let draft = c.text().trim();
            let new = if draft.is_empty() { text } else { format!("{text}\n\n{draft}") };
            c.set_text(new, cx)
        });
        window.focus(&self.composer.focus_handle(cx), cx);
    }

    fn answer(&mut self, ask: u64, answer: Answer) {
        let session = self.session_id();
        self.send(Request::Answer { session, ask, answer });
    }

    // ── rows ─────────────────────────────────────────────────────────────────

    fn render_item(&mut self, n: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &self.s.session else { return div().into_any_element() };
        let Some(item) = s.items.get(n).cloned() else { return div().into_any_element() };
        let tight = quiet_row(&item) && n > 0 && quiet_row(&s.items[n - 1]);
        let last = n + 1 == s.items.len();
        let quiet = self.panel == Panel::Context;
        select::row_of("chat", n);
        let body: AnyElement = match item {
            Item::User { text, at_ms, .. } => self.said(n, text, at_ms, cx),
            Item::Text { text } => markdown::view(&text).into_any_element(),
            Item::Note { text } => div().small().muted().child(select::text(text)).into_any_element(),
            Item::Plan { text } => self.plan_card(n, text, cx),
            Item::Question { text, options, multiple } => self.question_card(n, text, options, multiple, cx),
            Item::Automation { name, path, word, took_ms } => {
                let word = if word == "Passed" { String::new() } else { format!(" · {word}") };
                row()
                    .id(("auto-row", n))
                    .min_h(px(26.))
                    .pl(px(24.))
                    .small()
                    .subtle()
                    .cursor_pointer()
                    .hover(|s| s.text_color(ink()))
                    .child(format!("{name} · {}{word}", took(took_ms)))
                    .on_click(cx.listener(move |s, _, _, cx| s.open_automation(&path, cx)))
                    .into_any_element()
            }
            Item::Blocked { target, reason, by_name, by_path } => col()
                .pl(px(24.))
                .pt(px(5.))
                .pb(px(8.))
                .gap(px(2.))
                .child(row().gap(px(8.)).strong().child("Blocked").child(grow().mono().truncate().child(select::text(target))))
                .child(div().flex().flex_wrap().gap_x(px(4.)).small().muted().child(div().max_w_full().child(select::text(reason))).when(!by_name.is_empty(), |d| {
                    d.child("Stopped by").child(link(("guard", n), by_name).text_color(ink()).on_click(cx.listener(move |s, _, _, cx| s.open_automation(&by_path, cx))))
                }))
                .into_any_element(),
            Item::Tool { id, verb, target, count, tag, state, started_ms, took_ms, detail, job } => {
                self.tool_row(n, last, quiet, id, verb, target, count, tag, state, started_ms, took_ms, detail, job, cx)
            }
            Item::Ask { id, title, body, diff, why, warning, always, once, state } => match state {
                AskState::Allowed => return div().into_any_element(),
                AskState::Denied => self.denied(n, &title, &body, cx),
                AskState::Pending => col()
                    .border_1()
                    .border_color(line_3())
                    .rounded(px(14.))
                    .bg(surface_1())
                    .p(px(20.))
                    .gap(px(14.))
                    .child(col().gap(px(6.)).child(label("Needs your OK")).child(div().heading().child(select::text(title))))
                    .when(!body.is_empty(), |d| d.child(output(body).bg(surface_0()).text_color(ink_strong())))
                    .when(!diff.is_empty(), |d| d.child(code(("ask-diff", n), wrap_code(&diff), quiet).max_h(px(260.)).overflow_y_scroll()))
                    .when(!why.is_empty(), |d| d.child(div().small().muted().child(select::text(why))))
                    .when(!warning.is_empty(), |d| d.child(div().small().strong().child(select::text(warning))))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(button(("allow", id), if once { "Allow once" } else { "Allow" }, true).on_click(cx.listener(move |s, _, _, _| s.answer(id, Answer::Allow))))
                            .when(!always.is_empty(), |d| d.child(button(("always", id), always, false).on_click(cx.listener(move |s, _, _, _| s.answer(id, Answer::Always)))))
                            .child(button(("deny", id), "Don't allow", false).on_click(cx.listener(move |s, _, _, _| s.answer(id, Answer::Deny)))),
                    )
                    .into_any_element(),
            },
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .px(px(32.))
            .when(self.lit == Some(n), |d| d.bg(surface_1()))
            .pt(px(if n == 0 { 28. } else if tight { 0. } else { 18. }))
            .when(last, |d| d.pb(px(20.)))
            .child(match self.born.get(&n).filter(|at| at.elapsed().as_millis() < 400) {
                Some(_) => motion::enter(("born", n), div().w_full().max_w(px(720.)).child(body), 0., 10.),
                None => div().w_full().max_w(px(720.)).child(body).into_any_element(),
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn tool_row(
        &self, n: usize, _last: bool, quiet: bool, id: u64, verb: String, target: String, count: String, tag: String, state: RunState, started: u64,
        ms: u64, detail: Detail, job: Option<u32>, cx: &mut Context<Self>,
    ) -> AnyElement {
        let running = state == RunState::Running;
        let items = self.session().map(|s| &s.items[..]).unwrap_or_default();
        // The latest command stays open: its result is what one looks for.
        let newest = verb == "Ran" && !items[n + 1..].iter().any(|i| matches!(i, Item::Tool { verb, .. } if verb == "Ran"));
        let has = match &detail {
            Detail::None => false,
            Detail::Text { text } => !text.is_empty(),
            Detail::Diff { lines } => !lines.is_empty(),
            Detail::Steps { steps } => !steps.is_empty(),
        };
        // The row has room for one line. A longer command stands in full above its result.
        let whole = (verb == "Ran" && (target.contains('\n') || target.chars().count() > 70)).then(|| target.clone());
        let has = has || whole.is_some();
        let open = has && self.folded.get(&id).copied().unwrap_or(newest);
        let is_run = verb == "Ran" || verb == "Running";
        let time = if running { took(now_ms().saturating_sub(started) / 1000 * 1000) } else { took(ms) };
        let time = if running && time.ends_with(".0s") { time.replace(".0s", "s") } else { time };
        let state_word = match state {
            RunState::Failed => "Failed",
            RunState::Stopped => "Stopped",
            _ => "",
        };
        let mut words = String::new();
        if is_run || running && ms == 0 && started > 0 && now_ms().saturating_sub(started) > 2000 {
            words = format!("· {time}");
        }
        let head = row()
            .id(("tool", id))
            .tab_index(0)
            .min_h(px(32.))
            .py(px(5.))
            .gap(px(10.))
            .body()
            .muted()
            .rounded(px(5.))
            .when(has, |d| d.cursor_pointer().hover(|s| s.text_color(ink())))
            .focus_visible(|s| s.bg(surface_2()))
            .child(div().w(px(14.)).flex_none().when(has, |d| {
                d.child(chevron(14., self.turn_of(id, open)))
            }))
            .child(div().flex_none().when(running, |d| d.strong()).child(if verb == "Agent" { "Agent ·".to_owned() } else { verb.clone() }))
            .child(div().min_w_0().truncate().when(verb != "Agent", |d| d.mono()).text_color(if verb == "Agent" { ink_muted() } else { ink() }).child(select::text(target.replace('\n', " "))))
            .when(!count.is_empty(), |d| d.child(div().num().child(count)))
            .when(!tag.is_empty(), |d| d.child(div().flex_none().small().strong().child(tag)))
            .when(!words.is_empty(), |d| d.child(div().flex_none().child(words)))
            .when(!state_word.is_empty(), |d| d.child(div().flex_none().small().strong().child(state_word)))
            .when_some(job.filter(|_| running), |d, job| {
                d.child(grow()).child(small_button(("stop-job", id), "Stop", false).h(px(26.)).on_click(cx.listener(move |s, _, _, cx| {
                    cx.stop_propagation();
                    let session = s.session_id();
                    s.send(Request::StopJob { session, job });
                })))
            })
            .on_click(cx.listener(move |s, _, _, cx| {
                if select::active() {
                    return;
                }
                s.folded.insert(id, !open);
                s.toggled = Some((id, std::time::Instant::now()));
                s.list.remeasure_items(n..n + 1);
                cx.notify();
            }));
        let whole = whole.filter(|_| open).map(|w| output(w).text_color(ink()));
        let more = open.then(|| match detail {
            Detail::Text { text } => output(text).into_any_element(),
            Detail::Diff { lines } => code(("diff", id), wrap_code(&lines), quiet).into_any_element(),
            Detail::Steps { steps } => {
                let end = steps.len();
                col()
                    .ml(px(-18.))
                    .pl(px(17.))
                    .border_l_1()
                    .border_color(line_2())
                    .gap(px(6.))
                    .muted()
                    .children(steps.into_iter().enumerate().map(|(i, s)| {
                        // The last line is the agent's answer once it is done.
                        if i + 1 == end && !running { markdown::view(&s).body().into_any_element() } else { div().child(select::text(s)).into_any_element() }
                    }))
                    .into_any_element()
            }
            Detail::None => div().into_any_element(),
        });
        let more = more.map(|m| div().ml(px(24.)).mt(px(4.)).mb(px(10.)).flex().flex_col().gap(px(6.)).children(whole).child(m));
        let fresh = self.toggled.is_some_and(|(t, at)| t == id && at.elapsed().as_millis() < 300);
        col().child(head).children(more.map(|m| if fresh { motion::enter(("unfold", id), m, 0., -6.) } else { m.into_any_element() })).into_any_element()
    }

    fn denied(&self, n: usize, title: &str, body: &str, cx: &mut Context<Self>) -> AnyElement {
        let s = self.session().unwrap();
        let what = body.lines().next().unwrap_or("").to_owned();
        let what = if what.is_empty() { title.to_owned() } else { what };
        let line = row().gap(px(6.)).child("You didn't allow").child(grow().mono().strong().truncate().child(select::text(what)));
        let answered = s.items[n + 1..].iter().any(|i| matches!(i, Item::User { .. } | Item::Ask { .. }));
        if answered || s.status == Status::Working {
            return div().pl(px(24.)).muted().child(line).into_any_element();
        }
        col()
            .border_1()
            .border_color(line_2())
            .rounded(px(14.))
            .px(px(20.))
            .py(px(18.))
            .gap(px(12.))
            .child(line)
            .child(div().small().muted().child("What should Lumen do instead?"))
            .child(
                row()
                    .gap(px(8.))
                    .child(field(false).flex_1().min_w_0().child(self.instead.clone()))
                    .child(button("tell", "Tell Lumen", true).on_click(cx.listener(|s, _, _, cx| s.say_instead(cx)))),
            )
            .child(row().child(link("without", "Continue without it").on_click(cx.listener(|s, _, _, _| {
                let session = s.some_session();
                s.send(Request::Send { session, text: "Continue without it.".into(), now: false });
            }))))
            .into_any_element()
    }

    // ── the page ─────────────────────────────────────────────────────────────

    pub fn chat(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(s) = self.s.session.clone() else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(col().gap(px(16.)).items_center().child("Open a folder to start.").child(button("open", "Open folder…", true).on_click(cx.listener(|s, _, w, cx| {
                    s.pick_folder(w, cx);
                }))))
                .into_any_element();
        };
        let new = s.items.is_empty();
        let shot = s.context.first();
        let percent = shot.map(|c| c.total as f32 / c.window.max(1) as f32 * 100.).unwrap_or(0.);
        let percent = if percent > 0. && percent < 1. { "<1%".to_owned() } else { format!("{percent:.0}%") };
        let title = if s.title.is_empty() || new { "New chat".to_owned() } else { s.title.clone() };
        let quiet = self.panel == Panel::Context;
        let flip = |p: Panel| {
            cx.listener(move |s: &mut Shell, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Shell>| {
                s.panel = if s.panel == p { Panel::None } else { p };
                cx.notify();
            })
        };
        let header = bar()
            .child(div().min_w_0().child(bar_title(title)))
            .child(grow().mono().subtle().truncate().child(self.project_name()))
            .child(icon_button("changes", "changes", self.panel == Panel::Changes).on_click(flip(Panel::Changes)))
            .child(icon_button("context", "context", quiet).child(div().num().child(percent)).on_click(flip(Panel::Context)));

        let thread: AnyElement = if new {
            let rule = match s.mode {
                Mode::AskFirst => "It asks before edits and commands.",
                Mode::WorkInFolder => "It edits and runs commands here, and asks before using the network.",
                Mode::RunOnItsOwn => "It works on its own and asks before leaving this folder.",
                Mode::Plan => "It reads and plans, and changes nothing until you agree.",
            };
            let name = self.project_name();
            let demo = self.s.connection.scripted;
            col()
                .id("hero")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .items_center()
                .px(px(32.))
                .child(
                    col()
                        .w_full()
                        .max_w(px(720.))
                        .pt(px(160.))
                        .gap(px(12.))
                        .child(div().display().child("What should we work on?"))
                        .child(div().muted().child(format!("Lumen reads files in {name} freely. {rule}")))
                        .when(demo, |d| {
                            const TRY: [&str; 5] = [
                                "Sessions expire after an hour even while someone is active. Find out why and fix it.",
                                "Check the network",
                                "Read the .env file",
                                "Run something slow",
                                "Save a note",
                            ];
                            d.child(
                                col()
                                    .pt(px(24.))
                                    .child(div().pb(px(10.)).child(label("Demo: a scripted model, everything else is real")))
                                    .children(TRY.iter().enumerate().map(|(i, t)| {
                                        row()
                                            .id(("try", i))
                                            .tab_index(0)
                                            .min_h(px(44.))
                                            .border_t_1()
                                            .border_color(line_1())
                                            .cursor_pointer()
                                            .hover(|s| s.bg(surface_1()))
                                            .focus_visible(|s| s.bg(surface_2()))
                                            .child(*t)
                                            .on_click(cx.listener(move |s, _, _, _| s.send(Request::Send { session: None, text: t.to_string(), now: false })))
                                    })),
                            )
                        }),
                )
                .into_any_element()
        } else {
            list(self.list.clone(), cx.processor(Self::render_item)).flex_1().min_h_0().into_any_element()
        };
        let thread = motion::enter(gpui::SharedString::from(format!("thread-{}", s.id)), col().relative().flex_1().min_h_0().child(select::Field("chat")).child(thread), 0., 8.);
        let page = col()
            .id("chat-page")
            .on_drop(cx.listener(|s, p: &gpui::ExternalPaths, _, cx| s.drop_files(p.paths(), cx)))
            .flex_1()
            .min_w_0()
            .h_full()
            .child(header)
            .children(self.find_bar(cx))
            .child(thread)
            .child(div().flex_none().flex().justify_center().px(px(32.)).pb(px(20.)).child(self.write_box(&s, quiet, window, cx)));
        // The panel slides: while it closes, what was in it stays until it is out of sight.
        let over = Self::overlay(window);
        let room: f32 = window.viewport_size().width.into();
        let full = if self.panel_last == Panel::Changes && self.wide && !over { (room - if Self::narrow(window) { 64. } else { 240. }) / 2. } else { 420. };
        let wide = self.glide("panel", if self.panel == Panel::None { 0. } else { full }, 240);
        select::area("panel");
        let panel = (wide > 0.5).then(|| match self.panel_last {
            Panel::Changes => self.changes_panel(window, cx).into_any_element(),
            _ => self.context_panel(cx).into_any_element(),
        });
        select::area("page");
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(page)
            .when_some(panel, |d, p| {
                let p = div().relative().flex_none().w(px(full.max(wide))).h_full().child(p);
                if over {
                    d.child(div().absolute().top_0().right(px(wide - full)).bottom_0().occlude().border_l_1().border_color(line_3()).child(p))
                } else {
                    d.child(div().flex_none().h_full().w(px(wide)).overflow_hidden().child(p))
                }
            })
            .into_any_element()
    }

    fn write_box(&mut self, s: &SessionView, quiet: bool, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.absorb(cx);
        let draft = !self.composer.read(cx).text().trim().is_empty() || !self.attached.is_empty() || self.has_comments();
        let shell = self.composer.read(cx).text().trim_start().starts_with('!');
        let working = s.status == Status::Working;
        let asking = s.status == Status::Waiting;
        select::area("box");
        let picks = self.picks(cx);
        let focused = self.composer.focus_handle(cx).is_focused(window);
        let mut above = col().gap(px(8.)).pb(px(8.));
        let mut any = false;
        for (n, (name, path, why)) in s.guards_off.iter().enumerate() {
            any = true;
            let path = path.clone();
            above = above.child(
                row().px(px(4.)).gap(px(5.)).small().text_color(ink()).child(link(("off", n), name.clone()).strong().on_click(cx.listener(move |s, _, _, cx| s.open_automation(&path, cx)))).child(format!("is not active. {why}")),
            );
        }
        if let Some(goal) = &s.goal {
            any = true;
            above = above.child(self.goal_row(goal.clone(), cx));
        }
        if let Some(repeat) = &s.repeat {
            any = true;
            above = above.child(self.loop_row(repeat.clone(), cx));
        }
        if let Some(side) = &s.side {
            any = true;
            above = above.child(self.side_card(side.clone(), cx));
        }
        if let Some(c) = self.comment_chips(cx) {
            any = true;
            above = above.child(c);
        }
        if let Some(p) = self.previews(cx) {
            any = true;
            above = above.child(p);
        }
        for (n, q) in s.queue.iter().enumerate() {
            any = true;
            let group: gpui::SharedString = format!("next-{n}").into();
            above = above.child(
                row()
                    .group(group.clone())
                    .px(px(4.))
                    .gap(px(8.))
                    .small()
                    .muted()
                    .child(label("Next"))
                    .child(grow().truncate().child(select::text(queued(q))))
                    .child(quiet_icon(("next-edit", n), "edit", "Take back into the field (Up)", group.clone()).on_click(cx.listener(move |s, _, w, cx| s.take_back(n, w, cx))))
                    .child(quiet_icon(("next-drop", n), "close", "Remove", group).on_click(cx.listener(move |s, _, _, _| { s.unqueue(n); }))),
            );
        }
        if !self.notice.is_empty() {
            any = true;
            above = above.child(row().px(px(4.)).small().muted().child(select::text(self.notice.clone())));
        }
        if self.meta(&s.id).is_some_and(|m| m.archived) {
            any = true;
            let session = s.id.clone();
            above = above.child(row().px(px(4.)).gap(px(12.)).child(grow().small().muted().child("This chat is archived.")).child(
                small_button("unarchive", "Bring back", false).on_click(cx.listener(move |s, _, _, _| s.manage(session.clone(), ChatChange::Archive { on: false }))),
            ));
        }
        if !s.rewound.is_empty() {
            any = true;
            let session = s.id.clone();
            above = above.child(
                row().px(px(4.)).gap(px(12.)).child(grow().small().muted().child(select::text(s.rewound.clone()))).when(!working && !asking, |d| {
                    d.child(small_button("undo-rewind", "Undo", false).on_click(cx.listener(move |s, _, _, _| s.send(Request::UndoRewind { session: session.clone() }))))
                }),
            );
        }
        if s.status == Status::Interrupted {
            any = true;
            above = above.child(row().px(px(4.)).gap(px(12.)).child(grow().child("This turn was interrupted.")).child(small_button("continue", "Continue", false).on_click(cx.listener(|s, _, _, _| {
                let session = s.some_session();
                s.send(Request::Send { session, text: "Go on from where you stopped.".into(), now: false });
            }))));
        }
        let idle_button = {
            let on = !asking;
            button("send", "", on).w(px(40.)).px(px(0.)).child(icon("send", 16.).text_color(if on { on_action() } else { ink() })).on_click(cx.listener(|s, _, w, cx| s.submit(false, w, cx)))
        };
        let model = if s.model.is_empty() { "No model".to_owned() } else { s.model.clone() };
        let effort = self.takes_effort(&s.model).then(|| format!("{} effort", effort_name(&s.effort)));
        let field = col()
            .relative()
            .border_1()
            .border_color(if focused { line_3() } else { line_2() })
            .rounded(px(14.))
            .bg(surface_1())
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|s, _, w, cx| {
                w.focus(&s.composer.focus_handle(cx), cx);
                w.prevent_default();
            }))
            .child(div().px(px(18.)).pt(px(14.)).pb(px(4.)).max_h(px(220.)).flex().text_size(px(15.)).line_height(px(23.)).strong().child(self.composer.clone()))
            .child(
                row()
                    .gap(px(4.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .py(px(6.))
                    .child(menu_button("mode", s.mode.name(), self.menu == Menu::Mode).on_click(cx.listener(|s, _, _, cx| s.flip(Menu::Mode, cx))))
                    .child(menu_button("model", model, self.menu == Menu::Model).relative().child(self.spot("model")).on_click(cx.listener(|s, _, w, cx| s.toggle_models(w, cx))))
                    .children(effort.map(|e| menu_button("effort", e, self.menu == Menu::Effort).relative().child(self.spot("effort")).on_click(cx.listener(|s, _, _, cx| s.flip(Menu::Effort, cx)))))
                    .child(grow())
                    .when(shell, |d| d.child(div().pr(px(8.)).child(label("Shell command · runs in the sandbox"))))
                    .when(working, |d| {
                        d.child(motion::working("working", div().small().pr(px(8.)).child("Working…")))
                            .when(draft && !shell, |d| d.child(small_button("now", "Send now", false).on_click(cx.listener(|s, _, w, cx| s.submit(true, w, cx)))))
                    })
                    .when(working || asking && !draft, |d| {
                        d.child(button("stop", "", false).w(px(40.)).px(px(0.)).child(div().size(px(10.)).rounded(px(2.)).bg(ink_strong())).on_click(cx.listener(|s, _, _, cx| s.stop_turn(cx))))
                    })
                    .when(!working && !(asking && !draft), |d| d.child(idle_button)),
            )
            .when(working, |d| d.child(div().absolute().left(px(14.)).right(px(14.)).bottom(px(-1.)).child(motion::progress(quiet))));

        let mut group = "";
        let popup = if !picks.is_empty() {
            let mut m = menu().id("picks").track_scroll(&self.picks_scroll).left_0().right_0().max_h(px(420.)).overflow_y_scroll();
            for (i, p) in picks.into_iter().enumerate() {
                if p.group != group {
                    group = p.group;
                    m = m.child(div().px(px(10.)).pt(px(8.)).pb(px(4.)).child(label(group)));
                }
                // Files and the values of a command take the whole row.
                let file = p.group.is_empty() || p.name.contains(' ');
                m = m.child(
                    item(("pick", i), i == self.picked)
                        .child(div().mono().truncate().map(|d| if file { d.flex_1().min_w_0() } else { d.w(px(196.)).flex_none() }).child(p.name))
                        .child(div().small().muted().truncate().child(p.about))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.pick(i, w, cx);
                            w.focus(&s.composer.focus_handle(cx), cx);
                            cx.notify();
                        })),
                );
            }
            Some(motion::enter("picks-in", m, 0., 6.))
        } else if self.shows(Menu::Mode) {
            let now = s.mode;
            Some(self.as_menu(
                Menu::Mode,
                6.,
                menu()
                    .left_0()
                    .w(px(440.))
                    .children(Mode::ALL.into_iter().map(|m| {
                        item(m.key(), m == now)
                            .px(px(12.))
                            .py(px(10.))
                            .child(col().flex_1().min_w_0().gap(px(2.)).child(div().strong().child(m.name())).child(div().small().muted().child(m.about())))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                let session = s.some_session();
                                s.send(Request::SetMode { session, mode: m });
                                s.close_menu(cx);
                            }))
                    })),
                cx,
            ))
        } else if self.shows(Menu::Effort) {
            Some(self.effort_menu(cx))
        } else if self.shows(Menu::Model) {
            Some(self.model_menu(cx))
        } else {
            None
        };
        div()
            .relative()
            .w_full()
            .max_w(px(720.))
            .child(self.spot("box"))
            .when(any, |d| d.child(above))
            .child(field)
            .children(popup.map(|p| div().absolute().bottom(relative(1.)).left_0().right_0().pb(px(8.)).flex().child(div().w_full().child(p))))
    }

    pub fn open_automation(&mut self, path: &str, cx: &mut Context<Self>) {
        if path.is_empty() || self.keep_draft(path, cx) {
            return;
        }
        self.auto = Some(crate::automation::AutomationPage::open(path, cx));
        self.go(Page::Automation, cx);
        self.sync_automation(cx);
    }

    /// The open file has unsaved text and something else wants its place: show it instead.
    pub fn keep_file(&mut self, instead: &str, cx: &mut Context<Self>) -> bool {
        let dirty = !self.open_file.is_empty() && self.file.read(cx).text() != self.file_base;
        if dirty {
            self.go(Page::Instructions, cx);
            if self.open_file != instead {
                self.error = "Save or undo the changes in this file first.".into();
            }
        }
        dirty
    }

    pub fn open_library_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.known_file(path).is_none() {
            self.error = format!("Open {} in your editor: Lumen shows it, but does not edit it.", paths::tilde(path));
            return cx.notify();
        }
        if self.keep_file(path, cx) {
            return;
        }
        let Some(i) = self.known_file(path) else { return };
        self.file_base = i.body.clone().unwrap_or_default();
        self.open_file = path.to_owned();
        self.file_outside = false;
        let t = self.file_base.clone();
        self.file.update(cx, |f, cx| f.set_text(t, cx));
        self.go(Page::Instructions, cx);
    }

}

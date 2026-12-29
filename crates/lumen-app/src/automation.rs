//! Automations: the list, and one automation as a chain of nodes or as its file. Both views
//! edit the same TOML text; comments in it survive.

use gpui::{
    AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px, relative,
};
use lumen_proto::{
    automation::{Automation, Cond, Cron, EVENTS, STEPS, Section, When, edit, insert_step, remove_step, retype_step},
    *,
};
use lumen_ui::*;

use crate::shell::{Menu, Page, Shell, bar, bar_title, cell, head, line, page};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Node {
    When,
    If,
    Do(usize),
    Then,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Name,
    Schedule,
    Cond,
    Run,
    Timeout,
    Prompt,
    Message,
}

pub struct AutomationPage {
    pub path: String,
    text: String,
    base: String,
    /// Last draft without errors: the chain shows it while the file is being fixed.
    good: String,
    file: Entity<Editor>,
    as_file: bool,
    sel: Option<Node>,
    fields: Vec<(Field, Entity<Editor>)>,
    run: Option<u64>,
    test: bool,
    sample: Entity<Editor>,
    unsaved_new: bool,
    /// The node was opened by a click, not by itself: in a narrow window only then its fields
    /// lie over the page.
    clicked: bool,
    _subs: Vec<Subscription>,
    field_subs: Vec<Subscription>,
}

const FRESH: &str = "name = \"New automation\"\nenabled = true\n\n[when]\n\n[[do]]\n";

impl AutomationPage {
    pub fn open(path: &str, cx: &mut Context<Shell>) -> Self {
        let file = cx.new(Editor::file);
        let sample = cx.new(|cx| Editor::line("rm -rf ../data", cx));
        let subs = vec![
            cx.subscribe(&file, |s: &mut Shell, f, e: &EditorEvent, cx| {
                match e {
                    EditorEvent::Changed => {
                        let t = f.read(cx).text().to_owned();
                        if let Some(a) = &mut s.auto {
                            if Automation::parse(&t).is_ok() {
                                a.good = t.clone();
                            }
                            a.text = t;
                        }
                    }
                    EditorEvent::Save => s.save_automation(cx),
                    _ => {}
                }
                cx.notify();
            }),
            cx.observe(&sample, |_, _, cx| cx.notify()),
        ];
        AutomationPage {
            path: path.into(),
            text: String::new(),
            base: String::new(),
            good: String::new(),
            file,
            as_file: false,
            sel: None,
            fields: vec![],
            run: None,
            test: false,
            sample,
            unsaved_new: false,
            clicked: false,
            _subs: subs,
            field_subs: vec![],
        }
    }

    fn parsed(&self) -> Option<Automation> {
        Automation::parse(&self.good).ok()
    }

    fn set(&mut self, t: String, cx: &mut Context<Shell>) {
        self.good = t.clone();
        self.text = t.clone();
        self.file.update(cx, |f, cx| f.reload(t, cx));
    }

    fn nodes(a: &Automation) -> Vec<Node> {
        let mut v = vec![Node::When];
        if a.cond.is_some() {
            v.push(Node::If);
        }
        v.extend((0..a.steps.len()).map(Node::Do));
        if a.has_gate() {
            v.push(Node::Then);
        }
        v
    }

    /// Make the text fields for the chosen node and fill them.
    fn choose(&mut self, n: Option<Node>, cx: &mut Context<Shell>) {
        (self.sel, self.run, self.test) = (n, None, false);
        (self.fields, self.field_subs) = (vec![], vec![]);
        let Some(a) = self.parsed() else { return };
        let mut want: Vec<(Field, String, &str)> = vec![];
        match n {
            Some(Node::When) => {
                want.push((Field::Name, a.name.clone(), "Name"));
                if let When::Schedule(s) = &a.when {
                    want.push((Field::Schedule, s.clone(), "0 9 * * 1-5"));
                }
            }
            Some(Node::If) => want.push((
                Field::Cond,
                match &a.cond {
                    Some(Cond::Contains(s) | Cond::Matches(s)) => s.clone(),
                    Some(Cond::Paths(p)) => p.join(", "),
                    None => String::new(),
                },
                "rm -rf",
            )),
            Some(Node::Do(i)) => {
                if let Some(s) = a.steps.get(i) {
                    match s.kind.as_str() {
                        "shell" => {
                            want.push((Field::Run, s.run.clone(), "./check.sh"));
                            want.push((Field::Timeout, s.timeout.to_string(), "30"));
                        }
                        "agent" => want.push((Field::Prompt, s.prompt.clone(), "What should it do?")),
                        "ask" | "notify" => want.push((Field::Message, s.message.clone(), "What to say")),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        for (f, text, hint) in want {
            let e = cx.new(|cx| {
                let mut e = if f == Field::Prompt { Editor::message(hint.to_owned(), cx) } else { Editor::line(hint.to_owned(), cx) };
                e.set_text(text, cx);
                e
            });
            self.field_subs.push(cx.subscribe(&e, move |s: &mut Shell, e, ev: &EditorEvent, cx| match ev {
                EditorEvent::Changed => {
                    let t = e.read(cx).text().to_owned();
                    s.field_changed(f, &t, cx);
                }
                EditorEvent::Save | EditorEvent::Submit => s.save_automation(cx),
                _ => {}
            }));
            self.fields.push((f, e));
        }
    }

    fn field(&self, f: Field) -> Option<Entity<Editor>> {
        self.fields.iter().find(|x| x.0 == f).map(|x| x.1.clone())
    }
}

impl Shell {
    /// Follow the file unless the user has a draft.
    pub fn sync_automation(&mut self, cx: &mut Context<Self>) {
        let Some(a) = &mut self.auto else { return };
        let Some(v) = self.s.automations.iter().find(|v| v.path == a.path) else { return };
        a.unsaved_new = false;
        if v.text != a.base {
            let clean = a.text == a.base;
            a.base = v.text.clone();
            if clean || a.text == v.text {
                a.good = if v.good.is_empty() { v.text.clone() } else { v.good.clone() };
                a.text = v.text.clone();
                let t = v.text.clone();
                a.file.update(cx, |f, cx| f.reload(t, cx));
                if Automation::parse(&a.text).is_err() {
                    a.as_file = true;
                } else if a.fields.is_empty() {
                    // The step in the middle is what one usually came for.
                    let n = a.parsed().map(|p| if p.steps.is_empty() { Node::When } else { Node::Do(0) });
                    a.choose(n, cx);
                }
            }
        }
    }

    fn change(&mut self, f: impl FnOnce(&str) -> anyhow::Result<String>, again: bool, cx: &mut Context<Self>) {
        let Some(a) = &mut self.auto else { return };
        match f(&a.good) {
            Ok(t) => {
                match Automation::parse(&t) {
                    // An incomplete value (half a schedule) stays in its field until it makes sense.
                    Err(e) => self.error = e.message,
                    Ok(_) => {
                        self.error.clear();
                        a.set(t, cx);
                        if again {
                            let s = a.sel;
                            a.choose(s, cx);
                        }
                    }
                }
            }
            Err(e) => self.error = format!("{e:#}"),
        }
        cx.notify();
    }

    fn field_changed(&mut self, f: Field, t: &str, cx: &mut Context<Self>) {
        let Some(a) = &self.auto else { return };
        let step = match a.sel {
            Some(Node::Do(i)) => Section::Do(i),
            _ => Section::Top,
        };
        let cond = a.parsed().and_then(|p| p.cond);
        match f {
            Field::Name => self.change(|s| edit(s, Section::Top, &[("name", t.into())], &[]), false, cx),
            Field::Schedule => self.change(|s| edit(s, Section::When, &[("schedule", t.trim().into())], &["event", "tool", "manual"]), false, cx),
            Field::Run => self.change(|s| edit(s, step, &[("run", t.into())], &[]), false, cx),
            Field::Prompt => self.change(|s| edit(s, step, &[("prompt", t.into())], &[]), false, cx),
            Field::Message => self.change(|s| edit(s, step, &[("message", t.into())], &[]), false, cx),
            Field::Timeout => match t.trim().parse::<i64>() {
                Ok(n) if n > 0 => self.change(|s| edit(s, step, &[("timeout", n.into())], &[]), false, cx),
                _ => {
                    self.error = "Seconds are a number, like 5.".into();
                    cx.notify();
                }
            },
            Field::Cond => {
                let v: (&str, toml_edit::Value) = match cond {
                    Some(Cond::Paths(_)) => ("paths", t.split(',').map(|p| p.trim()).filter(|p| !p.is_empty()).collect::<toml_edit::Array>().into()),
                    Some(Cond::Matches(_)) => ("matches", t.into()),
                    _ => ("contains", t.into()),
                };
                self.change(|s| edit(s, Section::If, &[v], &[]), false, cx)
            }
        }
    }

    /// The open automation has unsaved text and something else wants its place: show it instead.
    /// A new one nobody has touched yet may go.
    pub fn keep_draft(&mut self, instead: &str, cx: &mut Context<Self>) -> bool {
        let Some(a) = self.auto.as_ref().filter(|a| a.text.as_str() != if a.unsaved_new { FRESH } else { a.base.as_str() }) else { return false };
        let other = a.path != instead;
        self.go(Page::Automation, cx);
        if other {
            self.error = "Save or undo the changes in this automation first.".into();
        }
        true
    }

    fn undo_automation(&mut self, cx: &mut Context<Self>) {
        let Some(a) = self.auto.take() else { return };
        if a.unsaved_new { self.go(Page::Automations, cx) } else { self.open_automation(&a.path, cx) }
    }

    pub fn save_automation(&mut self, cx: &mut Context<Self>) {
        let Some(a) = &mut self.auto else { return };
        if a.text == a.base && !a.unsaved_new {
            return;
        }
        // A file with an error may be saved: the last good version stays in force.
        a.base = a.text.clone();
        let (path, text) = (a.path.clone(), a.text.clone());
        self.send(Request::SaveFile { path, text });
        cx.notify();
    }

    fn new_automation(&mut self, cx: &mut Context<Self>) {
        if self.keep_draft("", cx) {
            return;
        }
        let dir = format!("{}/.lumen/automations", self.s.project);
        let path = (1..).map(|n| if n == 1 { format!("{dir}/new-automation.toml") } else { format!("{dir}/new-automation-{n}.toml") });
        let path = path.into_iter().find(|p| !self.s.automations.iter().any(|a| a.path == *p)).unwrap();
        let mut a = AutomationPage::open(&path, cx);
        a.set(FRESH.into(), cx);
        a.unsaved_new = true;
        a.choose(Some(Node::When), cx);
        self.auto = Some(a);
        self.go(Page::Automation, cx);
    }

    // ── the list ─────────────────────────────────────────────────────────────

    pub fn automations(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let all: Vec<(AutoView, Option<Automation>)> =
            self.s.automations.iter().map(|v| (v.clone(), Automation::parse(if v.good.is_empty() { &v.text } else { &v.good }).ok())).collect();
        let waits = |v: &AutoView| v.runs.first().is_some_and(|r| r.live && r.word == "Waiting for you");
        let fits = |f: usize, v: &AutoView, a: &Option<Automation>| match f {
            1 => waits(v) || Automation::parse(&v.text).is_err() || !v.trusted && v.place == Place::Project,
            2 => matches!(a, Some(Automation { when: When::Event { .. }, .. })),
            3 => matches!(a, Some(Automation { when: When::Schedule(_), .. })),
            4 => !v.enabled,
            _ => true,
        };
        let top = div().flex().flex_wrap().items_end().gap(px(20.)).child(div().flex_1().min_w(px(320.)).display().child("What should happen by itself?"));
        let new = |on| button("new-automation", "New automation", on);
        if all.is_empty() {
            return page("automations").child(top).child(
                col()
                    .pt(px(72.))
                    .gap(px(16.))
                    .items_start()
                    .child(div().max_w(px(460.)).text_size(px(15.)).child(select::text("No automations yet. Start with a check before risky commands, or a job that runs every morning.")))
                    .child(new(true).on_click(cx.listener(|s, _, _, cx| s.new_automation(cx)))),
            );
        }
        let tabs = row().gap(px(20.)).border_b_1().border_color(line_1()).children(["All", "Needs you", "On events", "On schedule", "Paused"].iter().enumerate().map(|(i, t)| {
            let on = self.filter == i;
            row()
                .id(("filter", i))
                .tab_index(0)
                .gap(px(6.))
                .pb(px(12.))
                .mb(px(-1.))
                .border_b_1()
                .border_color(if on { ink_strong() } else { gpui::transparent_black() })
                .text_color(if on { ink_strong() } else { ink_muted() })
                .cursor_pointer()
                .hover(|s| s.text_color(ink()))
                .focus_visible(|s| s.bg(surface_2()))
                .child(*t)
                .child(div().num().subtle().child(all.iter().filter(|(v, a)| fits(i, v, a)).count().to_string()))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.filter = i;
                    cx.notify();
                }))
        }));
        let rows: Vec<_> = all.iter().filter(|(v, a)| fits(self.filter, v, a)).collect();
        let none = rows.is_empty();
        let table = col().child(head(&[("Name", 36.), ("When", 24.), ("Last run", 28.), ("On", 12.)])).children(rows.into_iter().map(|(v, a)| {
            let (path, key, on) = (v.path.clone(), v.path.clone(), v.enabled);
            let (trusted, place_of) = (v.trusted, v.place);
            let name = a.as_ref().map(|a| a.name.clone()).unwrap_or_else(|| v.path.rsplit('/').next().unwrap_or("").to_owned());
            let place = match v.place {
                Place::Personal => "Personal".to_owned(),
                Place::Project => self.project_name(),
                Place::Extension => "From an extension".into(),
            };
            let note = if Automation::parse(&v.text).is_err() {
                "The file has an error. The last version that worked is in use."
            } else if !v.trusted && v.place == Place::Extension {
                "Its extension is off."
            } else if !v.trusted {
                "Off until its files are trusted."
            } else if !v.missing_script.is_empty() {
                "Its script was not found."
            } else {
                ""
            };
            let last = v.runs.first();
            let word = match last {
                None => "Not yet".to_owned(),
                Some(r) if r.word == "Blocked" => format!("Blocked {}", r.what),
                Some(r) => r.word.clone(),
            };
            let loud = last.is_some_and(|r| r.word != "Passed" && r.word != "Skipped");
            line()
                .id(gpui::SharedString::from(format!("auto-{}", v.path)))
                .cursor_pointer()
                .hover(|s| s.bg(surface_1()))
                .child(cell(36.).child(div().strong().truncate().child(name)).child(div().small().subtle().child(place)).when(!note.is_empty(), |d| d.child(div().small().text_color(ink()).child(note))))
                .child(cell(24.).child(a.as_ref().map(|a| a.when_text()).filter(|w| !w.is_empty()).unwrap_or_else(|| "Not set".into())))
                .child(cell(28.).child(div().truncate().when(loud, |d| d.strong()).child(word)).children(last.map(|r| div().small().subtle().child(ago(r.at_ms)))))
                .child(cell(12.).flex().justify_end().child(toggle(gpui::SharedString::from(format!("auto-on-{}", v.path)), on && v.trusted).on_click(cx.listener(move |s, _, _, cx| {
                    cx.stop_propagation();
                    // It is off because its files are not trusted: that is what has to change.
                    match place_of {
                        _ if trusted => s.send(Request::Toggle { key: key.clone(), on: !on }),
                        Place::Extension => {
                            s.go(Page::Extensions, cx);
                            s.error = "Turn on the extension first.".into();
                        }
                        _ => s.review(&s.s.project.clone(), cx),
                    }
                }))))
                .on_click(cx.listener(move |s, _, _, cx| s.open_automation(&path, cx)))
        }));
        page("automations")
            .child(top.child(new(true).on_click(cx.listener(|s, _, _, cx| s.new_automation(cx)))))
            .child(
                col()
                    .gap(px(24.))
                    .child(tabs)
                    .child(table)
                    .when(none, |d| d.child(div().muted().child("Nothing here right now.")))
                    .child(div().small().subtle().child(select::text("Schedules run while Lumen works in the background, even with this window closed."))),
            )
    }

    // ── one automation ───────────────────────────────────────────────────────

    pub fn automation_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(a) = &self.auto else { return div().into_any_element() };
        let view = self.s.automations.iter().find(|v| v.path == a.path).cloned().unwrap_or_default();
        let error = Automation::parse(&a.text).err();
        let p = a.parsed();
        let dirty = a.text != a.base || a.unsaved_new;
        let complete = p.as_ref().is_some_and(|p| p.complete());
        let on = p.as_ref().is_some_and(|p| p.enabled);
        let by_event = matches!(p, Some(Automation { when: When::Event { .. }, .. }));
        let runs = view.runs.clone();
        let live = runs.first().filter(|r| r.live).cloned();
        let shown = a.run.and_then(|id| runs.iter().find(|r| r.id == id).cloned()).or(live.clone().filter(|_| a.run.is_none() && a.sel.is_none() && !a.test));
        let waiting = shown.as_ref().filter(|r| r.live && r.word == "Waiting for you").cloned();
        let as_file = a.as_file;
        let seg = |id: &'static str, t: &'static str, on: bool| {
            row().id(id).tab_index(0).h(px(28.)).px(px(12.)).rounded(px(7.)).small().cursor_pointer().text_color(if on { ink_strong() } else { ink_muted() }).when(on, |d| d.bg(line_1())).focus_visible(|s| s.bg(line_2())).child(t)
        };
        let name = p.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| "Automation".into());
        let path = a.path.clone();
        let header = bar()
            .gap(px(10.))
            .child(icon_button("back", "back", false).on_click(cx.listener(|s, _, _, cx| s.go(Page::Automations, cx))))
            .child(div().min_w_0().child(bar_title(name)))
            .child(toggle("enabled", on).on_click(cx.listener(move |s, _, _, cx| s.change(|t| edit(t, Section::Top, &[("enabled", (!on).into())], &[]), false, cx))))
            .child(grow())
            .child(
                row()
                    .p(px(3.))
                    .gap(px(2.))
                    .border_1()
                    .border_color(line_2())
                    .rounded(px(10.))
                    .child(seg("flow", "Flow", !as_file).on_click(cx.listener(|s, _, _, cx| {
                        if let Some(a) = &mut s.auto {
                            a.as_file = false;
                        }
                        cx.notify();
                    })))
                    .child(seg("file", "File", as_file).on_click(cx.listener(|s, _, _, cx| {
                        if let Some(a) = &mut s.auto {
                            (a.as_file, a.run, a.test) = (true, None, false);
                        }
                        cx.notify();
                    }))),
            )
            .child(small_button("test", "Test", false).when(!complete, |d| d.opacity(0.4)).when(complete, |d| {
                d.on_click(cx.listener(|s, _, _, cx| {
                    if let Some(a) = &mut s.auto {
                        (a.test, a.run, a.as_file) = (true, None, false);
                        // Begin with an example that matches.
                        if a.sample.read(cx).text().is_empty()
                            && let Some(Cond::Contains(t)) = a.parsed().and_then(|p| p.cond)
                        {
                            a.sample.update(cx, |e, cx| e.set_text(format!("{t} ../data"), cx));
                        }
                    }
                    cx.notify();
                }))
            }))
            .when(!by_event, |d| {
                let can = complete && live.is_none() && !dirty;
                d.child(small_button("run", if live.is_some() { "Running" } else { "Run now" }, false).when(!can, |d| d.opacity(0.4)).when(can, |d| {
                    d.on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(a) = &mut s.auto {
                            a.choose(None, cx);
                        }
                        s.send(Request::RunAutomation { path: path.clone() });
                    }))
                }))
            })
            .when(dirty, |d| d.child(link("undo-auto", if self.auto.as_ref().is_some_and(|a| a.unsaved_new) { "Discard" } else { "Undo changes" }).on_click(cx.listener(|s, _, _, cx| s.undo_automation(cx)))))
            .child(small_button("save-auto", if dirty { "Save" } else { "Saved" }, dirty && waiting.is_none()).when(!dirty, |d| d.opacity(0.4)).on_click(cx.listener(|s, _, _, cx| s.save_automation(cx))));

        let sentence = p.as_ref().map(|p| p.sentence()).unwrap_or_default();
        let body = if as_file {
            self.as_file(error.as_ref(), &sentence, cx)
        } else if let Some(p) = &p {
            self.as_flow(p, error.is_some(), &sentence, &view, shown.as_ref(), cx)
        } else {
            div().muted().child(select::text("The file has an error, and there is no version that worked. Open it as a file.")).into_any_element()
        };
        let over = Self::overlay(window);
        let quiet = over && !self.auto.as_ref().is_some_and(|a| a.clicked || a.test || a.run.is_some());
        let side = if as_file || quiet { None } else { p.as_ref().and_then(|p| self.auto_side(p, &view, shown.as_ref(), cx)) };
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(col().flex_1().min_w_0().h_full().child(header).child(div().id("auto-body").flex_1().min_h_0().overflow_y_scroll().px(px(32.)).pt(px(32.)).pb(px(48.)).child(body)))
            .children(side.map(|s| motion::enter(gpui::SharedString::from(self.side_key()), div().h_full().child(s), 24., 0.)).map(|s| if over { div().absolute().top_0().right_0().bottom_0().occlude().border_l_1().border_color(line_3()).child(s) } else { div().h_full().child(s) }))
            .into_any_element()
    }

    /// Another step or run on the right comes in anew; editing it does not.
    fn side_key(&self) -> String {
        self.auto.as_ref().map(|a| format!("side-{:?}-{:?}-{}", a.sel, a.run, a.test)).unwrap_or_default()
    }

    fn as_file(&self, error: Option<&automation::FileError>, sentence: &str, _: &mut Context<Self>) -> AnyElement {
        let a = self.auto.as_ref().unwrap();
        let lines = a.text.split('\n').count();
        col()
            .max_w(px(720.))
            .mx_auto()
            .gap(px(16.))
            .child(div().mono().subtle().child(paths::tilde(&a.path)))
            .children(error.map(|e| note().child(div().strong().child(format!("Line {}: {}", e.line, e.message))).child(div().small().muted().child(select::text("The last version that worked stays active until you fix this.")))))
            .child(
                div()
                    .flex()
                    .border_1()
                    .border_color(line_2())
                    .rounded(px(10.))
                    .py(px(14.))
                    .child(col().flex_none().w(px(56.)).children((1..=lines).map(|n| {
                        let bad = error.is_some_and(|e| e.line == n);
                        row()
                            .h(px(22.))
                            .justify_end()
                            .gap(px(10.))
                            .pr(px(14.))
                            .num()
                            .text_color(if bad { ink_strong() } else { ink_subtle() })
                            .when(bad, |d| d.child(dot(spectrum(4))))
                            .child(n.to_string())
                    })))
                    .child(grow().mono().line_height(px(22.)).text_color(ink_code()).pr(px(14.)).child(a.file.clone())),
            )
            .child(div().text_size(px(15.)).line_height(px(24.)).child(sentence.to_owned()))
            .into_any_element()
    }

    fn as_flow(&self, p: &Automation, stale: bool, sentence: &str, view: &AutoView, run: Option<&RunView>, cx: &mut Context<Self>) -> AnyElement {
        let a = self.auto.as_ref().unwrap();
        let nodes = AutomationPage::nodes(p);
        let sample = a.sample.read(cx).text().to_owned();
        let hit = p.matches(&sample, Some(&sample));
        // Word and time of a node in the run (or test) being shown.
        let mark = |i: usize, n: Node| -> (String, String) {
            if let Some(r) = run {
                let m = r.marks.get(i).cloned().unwrap_or_default();
                return (m.word.clone(), if m.word.is_empty() || m.word == "Running" { String::new() } else { took(m.ms) });
            }
            if a.test {
                let w = match n {
                    Node::When => "Matched",
                    Node::If => if hit { "Matched" } else { "Skipped" },
                    _ if !hit => "",
                    Node::Then => "Might block",
                    Node::Do(_) => "Would run",
                };
                return (w.into(), String::new());
            }
            Default::default()
        };
        let showing = run.is_some() || a.test;
        let mut chain = col().items_center();
        for (i, n) in nodes.iter().copied().enumerate() {
            let (word, time) = mark(i, n);
            let reached = !showing || !word.is_empty();
            let (kind, title, value, warn, empty) = match n {
                Node::When => ("When", p.when_text(), String::new(), "", p.when == When::Unset),
                Node::If => match p.cond.as_ref().unwrap() {
                    Cond::Contains(s) => ("If", if matches!(&p.when, When::Event { event, .. } if event == "prompt.before") { "Message contains".into() } else { "Command contains".to_owned() }, s.clone(), "", false),
                    Cond::Matches(s) => ("If", "It matches".into(), s.clone(), "", false),
                    Cond::Paths(g) => ("If", "File is in".into(), g.join(", "), "", false),
                },
                Node::Do(k) => {
                    let s = &p.steps[k];
                    let title = match s.kind.as_str() {
                        "shell" if s.gate => "Check with a script",
                        k => STEPS.iter().find(|x| x.0 == k).map(|x| x.1).unwrap_or("Choose what it does"),
                    };
                    let value = match s.kind.as_str() {
                        "shell" => s.run.trim_start_matches("./").to_owned(),
                        "agent" => s.prompt.clone(),
                        _ => s.message.clone(),
                    };
                    let lost = s.kind == "shell" && !view.missing_script.is_empty() && view.missing_script.ends_with(s.run.trim_start_matches("./").split(' ').next().unwrap_or("-"));
                    ("Do", title.to_owned(), value, if lost { "This script was not found" } else { "" }, s.kind.is_empty())
                }
                Node::Then => ("Then", "Block if the script says no".into(), String::new(), "", false),
            };
            let title = if title.is_empty() { "Choose when it starts".to_owned() } else { title };
            if i > 0 {
                let live = run.is_some_and(|r| r.live) && word == "Running";
                let off = showing && !reached || empty;
                chain = chain.child(self.link(i, n, live, off, !showing, cx));
            }
            let selected = !showing && a.sel == Some(n);
            let dim = !reached;
            chain = chain.child(motion::enter(
                gpui::SharedString::from(format!("node-in-{n:?}")),
                div()
                    .id(("node", i))
                    .tab_index(0)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .min_h(px(64.))
                    .px(px(20.))
                    .py(px(16.))
                    .border_1()
                    .rounded(px(14.))
                    .border_color(if selected { line_3() } else { line_2() })
                    .bg(if dim || empty { surface_0() } else if selected { surface_2() } else { surface_1() })
                    .when(dim || empty, |d| d.border_dashed())
                    .cursor_pointer()
                    .hover(|s| s.border_color(line_3()))
                    .focus_visible(|s| s.border_color(ink_strong()))
                    .child(div().w(px(48.)).flex_none().child(label(kind)))
                    .child(
                        grow().flex().flex_wrap().items_baseline().gap(px(12.)).child(div().text_color(if dim { ink_subtle() } else if empty { ink_muted() } else { ink_strong() }).child(title)).when(!value.is_empty(), |d| {
                            d.child(div().min_w_0().mono().text_color(if dim { ink_subtle() } else { ink_muted() }).child(value))
                        }).when(!warn.is_empty(), |d| d.child(div().w_full().small().child(warn))),
                    )
                    .child(row().flex_none().gap(px(10.)).child(div().small().strong().child(word)).when(!time.is_empty(), |d| d.child(div().num().subtle().child(time))))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(a) = &mut s.auto {
                            a.choose(Some(n), cx);
                            a.clicked = true;
                        }
                        s.menu = Menu::None;
                        cx.notify();
                    })),
                0.,
                8.,
            ));
        }
        let picked = run.map(|r| r.id);
        let past = !view.runs.is_empty();
        col()
            .w_full()
            .max_w(px(560.))
            .mx_auto()
            .when(stale, |d| {
                d.child(row().pb(px(20.)).gap(px(6.)).small().child(select::text("The file has an error. This is the last version that worked.")).child(link("fix", "Fix the file").on_click(cx.listener(|s, _, _, cx| {
                    if let Some(a) = &mut s.auto {
                        a.as_file = true;
                    }
                    cx.notify();
                }))))
            })
            .child(chain)
            .child(div().mt(px(28.)).text_size(px(15.)).line_height(px(24.)).child(select::text(sentence.to_owned())))
            .when(past, |d| {
                d.child(
                    col()
                        .mt(px(36.))
                        .child(row().pb(px(10.)).child(grow().child(label("Recent runs"))).when(a.run.is_some(), |d| {
                            d.child(link("leave", "Back to editing").on_click(cx.listener(|s, _, _, cx| {
                                if let Some(a) = &mut s.auto {
                                    let n = a.parsed().map(|p| if p.steps.is_empty() { Node::When } else { Node::Do(0) });
                                    a.choose(n, cx);
                                }
                                cx.notify();
                            })))
                        }))
                        .children(view.runs.iter().map(|r| {
                            let id = r.id;
                            row()
                                .id(("run", id))
                                .tab_index(0)
                                .min_h(px(44.))
                                .gap(px(12.))
                                .border_t_1()
                                .border_color(line_1())
                                .cursor_pointer()
                                .when(picked == Some(id), |d| d.bg(surface_1()))
                                .hover(|s| s.bg(surface_1()))
                                .focus_visible(|s| s.bg(surface_2()))
                                .child(div().w(px(120.)).flex_none().text_color(if r.word == "Passed" { ink_muted() } else { ink_strong() }).child(r.word.clone()))
                                .child(grow().mono().muted().truncate().child(r.what.clone()))
                                .child(div().w(px(56.)).flex_none().num().subtle().child(if r.live { String::new() } else { took(r.took_ms) }))
                                .child(div().w(px(84.)).flex_none().small().subtle().text_right().child(ago(r.at_ms)))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if let Some(a) = &mut s.auto {
                                        a.choose(None, cx);
                                        a.run = Some(id);
                                    }
                                    cx.notify();
                                }))
                        })),
                )
            })
            .into_any_element()
    }

    /// The line between two nodes, with a `+` while editing and an impulse while running.
    fn link(&self, i: usize, next: Node, live: bool, off: bool, editable: bool, cx: &mut Context<Self>) -> AnyElement {
        let at = match next {
            Node::If => 0,
            Node::Do(k) => k,
            _ => usize::MAX,
        };
        let open = self.shows(Menu::AddStep(i));
        let group = gpui::SharedString::from(format!("link-{i}"));
        let line = div().absolute().left(relative(0.5)).top_0().w(px(1.)).h(px(36.)).bg(if off || live { line_2() } else { ink_strong() });
        div()
            .relative()
            .group(group.clone())
            .w(px(120.))
            .h(px(36.))
            .child(line)
            .when(live && !motion::reduced(), |d| {
                use gpui::{Animation, AnimationExt};
                d.child(div().absolute().left(relative(0.5)).ml(px(-1.)).w(px(3.)).h(px(12.)).rounded(px(2.)).bg(ink_strong()).with_animation(
                    ("impulse", i),
                    Animation::new(std::time::Duration::from_millis(1400)).repeat(),
                    |d, t| d.top(px(t * 26.)).opacity((t * std::f32::consts::PI).sin()),
                ))
            })
            .when(editable, |d| {
                d.child(
                    div()
                        .id(("add", i))
                        .tab_index(0)
                        .absolute()
                        .left(relative(0.5))
                        .ml(px(-12.))
                        .top(px(6.))
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_1()
                        .border_color(line_3())
                        .bg(surface_0())
                        .cursor_pointer()
                        .when(!open, |d| d.opacity(0.).group_hover(group, |s| s.opacity(1.)).focus_visible(|s| s.opacity(1.)))
                        .child(icon("plus", 12.).text_color(ink_strong()))
                        .on_click(cx.listener(move |s, _, _, cx| s.flip(Menu::AddStep(i), cx))),
                )
            })
            .when(open, |d| {
                let mut m = menu().w(px(220.)).children(STEPS.iter().map(|(k, t)| {
                    item(*k, false).child(*t).on_click(cx.listener(move |s, _, _, cx| {
                        s.menu = Menu::None;
                        let n = at.min(s.auto.as_ref().and_then(|a| a.parsed()).map(|p| p.steps.len()).unwrap_or(0));
                        if let Some(a) = &mut s.auto {
                            a.sel = Some(Node::Do(n));
                        }
                        s.change(|t| insert_step(t, n, k), true, cx);
                    }))
                }));
                if self.auto.as_ref().and_then(|a| a.parsed()).is_some_and(|p| p.cond.is_none() && matches!(p.when, When::Event { .. })) {
                    m = m.child(div().my(px(4.)).h(px(1.)).bg(line_1())).child(item("add-if", false).child("Add a condition").on_click(cx.listener(|s, _, _, cx| {
                        s.menu = Menu::None;
                        if let Some(a) = &mut s.auto {
                            a.sel = Some(Node::If);
                        }
                        s.change(|t| edit(t, Section::If, &[("contains", "".into())], &[]), true, cx);
                    })));
                }
                d.child(gpui::deferred(div().absolute().left(px(84.)).top(px(-4.)).child(self.as_menu(Menu::AddStep(i), -6., m, cx))).with_priority(1))
            })
            .into_any_element()
    }

    // ── the fields on the right ──────────────────────────────────────────────

    fn auto_side(&mut self, p: &Automation, view: &AutoView, run: Option<&RunView>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let a = self.auto.as_ref()?;
        let (title, body): (String, AnyElement) = if let Some(r) = run {
            if r.live && r.word == "Waiting for you" {
                let chat = r.session.clone();
                ("Waiting for you".into(), col().gap(px(14.)).child(label("Needs your OK")).child(div().muted().child(select::text("The run waits until you answer. The question is in its chat."))).child(row().child(button("open-run-chat", "Open the chat", true).on_click(cx.listener(move |s, _, w, cx| s.open_chat(&chat, w, cx))))).into_any_element())
            } else {
                (if r.live { "Running".into() } else { format!("Run, {}", ago(r.at_ms).to_lowercase()) }, self.run_facts(r, cx))
            }
        } else if a.test {
            ("Test".into(), self.test_side(p, cx))
        } else {
            match a.sel? {
                Node::When => ("When".into(), self.when_side(p, cx)),
                Node::If => ("If".into(), self.if_side(p, cx)),
                Node::Do(i) => ("Do".into(), self.do_side(p.steps.get(i)?, i, view, cx)),
                Node::Then => (
                    "Then".into(),
                    col()
                        .gap(px(14.))
                        .muted()
                        .child(select::text("When the script answers with code 2, the action stops. Whatever the script prints becomes the reason. You and the model both see it."))
                        .child(select::text("This comes from \"Can block the action\" in the step above."))
                        .into_any_element(),
                ),
            }
        };
        Some(
            col()
                .w(px(380.))
                .h_full()
                .flex_none()
                .bg(surface_0())
                .border_l_1()
                .border_color(line_1())
                .child(bar().child(grow().child(bar_title(title))).child(icon_button("close-side", "close", false).on_click(cx.listener(|s, _, _, cx| {
                    if let Some(a) = &mut s.auto {
                        a.choose(None, cx);
                    }
                    cx.notify();
                }))))
                .child(div().id("side-body").flex_1().min_h_0().overflow_y_scroll().p(px(20.)).child(body))
                .into_any_element(),
        )
    }

    fn run_facts(&self, r: &RunView, cx: &mut Context<Self>) -> AnyElement {
        let mut facts = vec![("Result", r.word.clone()), ("What", r.what.clone())];
        if !r.code.is_empty() {
            facts.push(("Exit code", r.code.clone()));
        }
        if !r.live {
            facts.push(("Time", took(r.took_ms)));
        }
        facts.push(("Event", r.event.clone()));
        let chat = r.session.clone();
        col()
            .gap(px(18.))
            .child(col().gap(px(10.)).children(facts.into_iter().map(|(k, v)| div().flex().gap(px(12.)).child(div().w(px(80.)).flex_none().small().subtle().child(k)).child(grow().mono().child(select::text(v))))))
            .when(!r.said.is_empty(), |d| d.child(col().gap(px(8.)).child(div().small().muted().child("What it said")).child(output(r.said.clone()))))
            .when(!chat.is_empty(), |d| d.child(row().child(link("run-chat", "Open the chat").on_click(cx.listener(move |s, _, w, cx| s.open_chat(&chat, w, cx))))))
            .into_any_element()
    }

    fn test_side(&self, p: &Automation, cx: &mut Context<Self>) -> AnyElement {
        let a = self.auto.as_ref().unwrap();
        let sample = a.sample.read(cx).text().to_owned();
        let hit = p.matches(&sample, Some(&sample));
        let event = matches!(p.when, When::Event { .. });
        let what = match (&p.cond, event) {
            (Some(Cond::Paths(_)), _) => "Example path",
            (_, true) => "Example command",
            _ => "",
        };
        let gate = p.steps.iter().find(|s| s.gate).map(|s| s.run.trim_start_matches("./").to_owned());
        let (title, text) = match (hit, gate) {
            (false, _) => ("The condition does not match", "Nothing would run, and the action would go on.".to_owned()),
            (true, Some(g)) => ("The condition matches", format!("Lumen would run {g} and block the action if it says no.")),
            (true, None) => ("It would run", "All steps would run in order.".to_owned()),
        };
        col()
            .gap(px(18.))
            .child(div().muted().child(select::text("Nothing runs here. Try an example and see which steps it would reach.")))
            .when(!what.is_empty(), |d| d.child(col().gap(px(8.)).child(div().small().muted().child(what)).child(field(false).mono().child(a.sample.clone()))))
            .child(col().border_t_1().border_color(line_1()).pt(px(16.)).gap(px(4.)).child(div().strong().child(title)).child(div().muted().child(text)))
            .into_any_element()
    }

    /// A drop-down that opens in place.
    fn select(&self, id: &'static str, title: &'static str, now: String, options: Vec<(String, String)>, set: fn(&mut Self, &str, &mut Context<Self>), cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.shows(Menu::Pick(id));
        let shown = options.iter().find(|o| o.0 == now).map(|o| o.1.clone()).unwrap_or_else(|| "Choose".into());
        col()
            .gap(px(8.))
            .child(div().small().muted().child(title))
            .child(
                field(open)
                    .id(id)
                    .tab_index(0)
                    .cursor_pointer()
                    .focus_visible(|s| s.border_color(ink_strong()))
                    .child(grow().truncate().child(shown))
                    .child(icon("down", 16.).text_color(ink_muted()))
                    .on_click(cx.listener(move |s, _, _, cx| s.flip(Menu::Pick(id), cx))),
            )
            .when(open, |d| {
                let m = menu().children(options.into_iter().enumerate().map(|(i, (k, t))| {
                    item((id, i), k == now).child(t).on_click(cx.listener(move |s, _, _, cx| {
                        s.menu = Menu::None;
                        set(s, &k, cx);
                    }))
                }));
                d.child(self.as_menu(Menu::Pick(id), -6., m, cx))
            })
    }

    fn edit_box(&self, f: Field, title: &'static str, mono: bool) -> Option<gpui::Div> {
        let e = self.auto.as_ref()?.field(f)?;
        let tall = f == Field::Prompt;
        Some(col().gap(px(8.)).child(div().small().muted().child(title)).child(field(false).when(tall, |d| d.h_auto().min_h(px(84.)).py(px(10.)).items_start()).when(mono, |d| d.mono()).child(e)))
    }

    fn when_side(&self, p: &Automation, cx: &mut Context<Self>) -> AnyElement {
        let kind = match &p.when {
            When::Unset => "",
            When::Event { .. } => "event",
            When::Schedule(_) => "schedule",
            When::Manual => "manual",
        };
        let own = |a: &[(&str, &str)]| a.iter().map(|(k, t)| (k.to_string(), t.to_string())).collect::<Vec<_>>();
        let start = self.select("start", "Starts", kind.into(), own(&[("event", "When something happens"), ("schedule", "On a schedule"), ("manual", "By hand")]), |s, k, cx| {
            let set: Vec<(&str, toml_edit::Value)> = match k {
                "event" => vec![("event", "tool.before".into()), ("tool", "bash".into())],
                "schedule" => vec![("schedule", "0 9 * * 1-5".into())],
                _ => vec![("manual", true.into())],
            };
            s.change(|t| edit(t, Section::When, &set, &["event", "tool", "schedule", "manual"]), true, cx)
        }, cx);
        let mut d = col().gap(px(18.)).children(self.edit_box(Field::Name, "Name", false)).child(start);
        if let When::Event { event, tool } = &p.when {
            let list = EVENTS.iter().map(|e| (format!("{}|{}", e.0, e.1), e.2.to_owned())).collect();
            d = d.child(self.select("event", "Event", format!("{event}|{tool}"), list, |s, k, cx| {
                let (e, t) = k.split_once('|').unwrap_or((k, ""));
                let mut set: Vec<(&str, toml_edit::Value)> = vec![("event", e.into())];
                if !t.is_empty() {
                    set.push(("tool", t.into()));
                }
                s.change(|x| edit(x, Section::When, &set, &["tool"]), true, cx)
            }, cx));
        }
        if let When::Schedule(s) = &p.when {
            let words = Cron::parse(s).map(|c| c.words()).unwrap_or_default();
            d = d.children(self.edit_box(Field::Schedule, "Schedule", true)).child(div().small().subtle().child(format!("{words}. If the computer was asleep, a run less than a day late starts once.")));
        }
        d.into_any_element()
    }

    fn if_side(&self, p: &Automation, cx: &mut Context<Self>) -> AnyElement {
        let kind = match &p.cond {
            Some(Cond::Contains(_)) => "contains",
            Some(Cond::Matches(_)) => "matches",
            _ => "paths",
        };
        let list = [("contains", "Contains the text"), ("matches", "Matches a pattern"), ("paths", "File is in these paths")];
        col()
            .gap(px(18.))
            .child(self.select("cond", "Condition", kind.into(), list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), |s, k, cx| {
                let old = s.auto.as_ref().and_then(|a| a.field(Field::Cond)).map(|e| e.read(cx).text().to_owned()).unwrap_or_default();
                let v: toml_edit::Value = if k == "paths" { [old.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<toml_edit::Array>().into() } else { old.into() };
                s.change(|t| edit(t, Section::If, &[(k, v)], &["contains", "matches", "paths"]), true, cx)
            }, cx))
            .children(self.edit_box(Field::Cond, "Value", true))
            .child(row().child(link("no-if", "Remove the condition").on_click(cx.listener(|s, _, _, cx| {
                if let Some(a) = &mut s.auto {
                    a.sel = Some(Node::When);
                }
                s.change(
                    |t| {
                        let mut d: toml_edit::DocumentMut = t.parse()?;
                        d.remove("if");
                        Ok(d.to_string())
                    },
                    true,
                    cx,
                );
            }))))
            .into_any_element()
    }

    fn do_side(&self, s: &automation::Step, i: usize, view: &AutoView, cx: &mut Context<Self>) -> AnyElement {
        let list = STEPS.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let mut d = col().gap(px(18.)).child(self.select("step", "Step", s.kind.clone(), list, |s, k, cx| {
            if let Some(Node::Do(i)) = s.auto.as_ref().and_then(|a| a.sel) {
                s.change(|t| retype_step(t, i, k), true, cx)
            }
        }, cx));
        let can_gate = self.auto.as_ref().and_then(|a| a.parsed()).is_some_and(|p| matches!(&p.when, When::Event { event, .. } if ["tool.before", "prompt.before", "turn.end"].contains(&event.as_str())));
        let at_end = self.auto.as_ref().and_then(|a| a.parsed()).is_some_and(|p| matches!(&p.when, When::Event { event, .. } if event == "turn.end"));
        let switch = |key: &'static str, on: bool, title: &'static str, about: &'static str, cx: &mut Context<Self>| {
            div().flex().items_start().gap(px(16.)).border_t_1().border_color(line_1()).pt(px(14.)).child(grow().flex().flex_col().gap(px(3.)).child(div().strong().child(title)).child(div().small().subtle().child(about))).child(
                toggle(key, on).on_click(cx.listener(move |s, _, _, cx| s.change(|t| edit(t, Section::Do(i), &[(key, (!on).into())], &[]), true, cx))),
            )
        };
        match s.kind.as_str() {
            "shell" => {
                d = d.children(self.edit_box(Field::Run, "Command or script", true));
                if !view.missing_script.is_empty() {
                    let path = view.missing_script.clone();
                    let name = path.rsplit('/').next().unwrap_or("").to_owned();
                    d = d.child(
                        note().child(div().strong().child(format!("{name} was not found"))).child(div().small().muted().child(if s.gate { "Until it is back, everything this automation matches is blocked." } else { "This step fails until it is back." })).child(
                            row().pt(px(10.)).child(small_button("make-script", "Create the script", false).on_click(cx.listener(move |s, _, _, _| {
                                let text = "#!/bin/sh\n# Code 0 lets the action through, code 2 blocks it. What is printed becomes the reason.\nexit 0\n".into();
                                s.send(Request::SaveFile { path: path.clone(), text });
                            }))),
                        ),
                    );
                }
                d = d.children(self.edit_box(Field::Timeout, "Give up after, seconds", true));
                if can_gate {
                    let (title, about) = if at_end {
                        ("Can send the agent on", "Code 2 gives what the script prints to the agent, which goes on, at most 5 times in a row. Any other code ends the turn.")
                    } else {
                        ("Can block the action", "Code 0 lets it through. Code 2 blocks it. Any other code, a timeout or a missing script blocks it too.")
                    };
                    d = d.child(switch("gate", s.gate, title, about, cx));
                }
                d = d.child(switch("network", s.network, "Network", "The script runs in the sandbox. Without this it cannot reach the network.", cx));
            }
            "agent" => {
                d = d.children(self.edit_box(Field::Prompt, "What to ask", false));
                let modes = Mode::ALL.iter().map(|m| (m.key().to_owned(), m.name().to_owned())).collect();
                let mode = if s.mode.is_empty() { "ask-first".to_owned() } else { s.mode.clone() };
                d = d.child(self.select("step-mode", "Permissions", mode, modes, |s, k, cx| {
                    if let Some(Node::Do(i)) = s.auto.as_ref().and_then(|a| a.sel) {
                        let k = k.to_owned();
                        s.change(|t| edit(t, Section::Do(i), &[("mode", k.into())], &[]), true, cx)
                    }
                }, cx));
                let now = if s.on_permission.is_empty() { "wait" } else { &s.on_permission };
                d = d.child(col().child(div().small().muted().pb(px(8.)).child("If it needs permission")).children([("wait", "Wait for me"), ("skip", "Skip that step"), ("stop", "Stop the run")].map(|(k, t)| {
                    choice(k, now == k, t).py(px(11.)).on_click(cx.listener(move |s, _, _, cx| s.change(|x| edit(x, Section::Do(i), &[("on_permission", k.into())], &[]), true, cx)))
                })));
            }
            "ask" | "notify" => d = d.children(self.edit_box(Field::Message, "Message", false)),
            _ => {}
        }
        d.child(row().child(link("remove-step", "Remove this step").on_click(cx.listener(move |s, _, _, cx| {
            if let Some(a) = &mut s.auto {
                a.sel = None;
            }
            s.change(|t| remove_step(t, i), true, cx)
        }))))
        .into_any_element()
    }
}

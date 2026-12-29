//! Windows over the page: trusting a folder, and the command menu.

use gpui::{AnyElement, AppContext, Context, Focusable, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px};
use lumen_proto::{automation::Automation, *};
use lumen_ui::*;

use crate::shell::{CommandMenu, Page, Panel, Shell, wrap_code};

#[derive(Clone)]
enum Go {
    Chat(String),
    /// A chat, at the row that was found.
    Hit(String, usize),
    NewChat,
    Page(Page),
    Panel(Panel),
    Settings(usize),
    Automation(String),
    File(String),
    Folder(String),
    PickFolder,
    /// An earlier message, back into the field.
    Say(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    All,
    Chats,
    Earlier,
}

struct Entry {
    group: &'static str,
    name: String,
    meta: String,
    go: Go,
}

/// Which child of the scrolling box is row `at`: a heading stands before each group.
pub fn child_of<T: PartialEq>(groups: &[T], at: usize) -> usize {
    if at == 0 { 0 } else { at + groups.iter().take(at + 1).enumerate().filter(|(i, g)| *i == 0 || groups[i - 1] != **g).count() }
}

pub fn dialog(id: &'static str, width: f32, top: f32, body: impl IntoElement) -> AnyElement {
    let body = motion::enter(id, col().relative().min_h_0().child(select::Field("dialog")).child(body), 0., 10.);
    div().absolute().inset_0().flex().justify_center().items_start().pt(px(top)).px(px(20.)).pb(px(40.)).child(col().occlude().w(px(width)).max_h_full().bg(surface_1()).border_1().border_color(line_2()).rounded(px(14.)).child(body)).into_any_element()
}

impl Shell {
    /// The folder to ask about: the one the user wants to see again, or the open one if it has
    /// something new to run.
    pub fn trust_wanted(&self) -> Option<&Project> {
        if self.s.first_run {
            return None;
        }
        self.s.projects.iter().find(|p| p.path == self.review && !p.runs.is_empty()).or_else(|| {
            self.project().filter(|p| match p.trust {
                Trust::New => true,
                Trust::Changed => !self.trust_closed.contains(&p.path),
                _ => false,
            })
        })
    }

    /// Show the list of a folder again.
    pub fn review(&mut self, path: &str, cx: &mut Context<Self>) {
        self.trust_closed.retain(|t| t != path);
        self.review = path.to_owned();
        cx.notify();
    }

    pub fn trust_dialog(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.trust_wanted()?.clone();
        let changed = p.trust == Trust::Changed;
        let (yes, no) = (p.path.clone(), p.path.clone());
        let title = if changed { "This folder changed since you trusted it".to_owned() } else { format!("Trust {}?", p.name) };
        let about = if changed {
            let n = p.changed.len();
            format!("{} in {} changed outside Lumen. What this folder runs waits until you look.", if n == 1 { "One file".into() } else { format!("{n} files") }, p.name)
        } else {
            "This folder holds things that can run on your computer. Nothing on this list runs until you trust it.".into()
        };
        let mut list = col().id("trust-list").flex_1().min_h_0().overflow_y_scroll().px(px(28.)).pb(px(12.)).gap(px(22.));
        if changed {
            list = list.children(p.changed.iter().enumerate().map(|(i, c)| {
                col().flex_none().gap(px(10.)).child(row().gap(px(12.)).child(grow().mono().truncate().child(select::text(c.path.clone()))).child(div().small().muted().child(c.word.clone()))).child(code(("trust-diff", i), wrap_code(&c.diff), false))
            }));
        } else {
            for g in ["Automations", "MCP servers", "Skill commands", "Extensions"] {
                let items: Vec<&Runnable> = p.runs.iter().filter(|r| r.group == g).collect();
                if items.is_empty() {
                    continue;
                }
                list = list.child(col().flex_none().child(div().pb(px(10.)).child(label(format!("{g} · {}", items.len())))).children(items.into_iter().enumerate().map(|(i, r)| {
                    let path = r.path.clone();
                    row()
                        .gap(px(16.))
                        .py(px(11.))
                        .border_t_1()
                        .border_color(line_1())
                        .child(div().w(px(150.)).flex_none().strong().truncate().child(r.name.clone()))
                        .child(grow().mono().muted().truncate().child(select::text(r.what.clone())))
                        .child(link(gpui::SharedString::from(format!("view-{g}-{i}")), if g == "Extensions" { "View folder" } else { "View file" }).on_click(move |_, _, cx| cx.open_with_system(std::path::Path::new(&path))))
                })));
            }
        }
        let foot = if changed { "If you keep them off, checks from this folder block every command they match until you review them." } else { "Instructions from this folder load either way. If any file above changes later, Lumen asks again." };
        Some(dialog(
            "trust-body",
            680.,
            72.,
            col()
                .track_focus(&self.dialog)
                .min_h_0()
                .child(col().flex_none().px(px(28.)).pt(px(28.)).pb(px(20.)).gap(px(8.)).child(div().title().child(select::text(title))).child(div().muted().child(select::text(about))))
                .child(list)
                .child(
                    col()
                        .flex_none()
                        .px(px(28.))
                        .pt(px(20.))
                        .pb(px(28.))
                        .gap(px(18.))
                        .border_t_1()
                        .border_color(line_1())
                        .child(div().small().muted().child(foot))
                        .child(
                            row()
                                .gap(px(8.))
                                .child(button("trust", if changed { "Trust changes" } else { "Trust folder" }, true).on_click(cx.listener(move |s, _, _, cx| {
                                    s.review.clear();
                                    s.trust_closed.retain(|t| *t != yes);
                                    s.send(Request::Trust { path: yes.clone(), yes: true });
                                    cx.notify();
                                })))
                                .child(button("no-trust", if changed { "Keep them off" } else { "Open without them" }, false).on_click(cx.listener(move |s, _, _, cx| {
                                    s.review.clear();
                                    s.trust_closed.push(no.clone());
                                    s.send(Request::Trust { path: no.clone(), yes: false });
                                    cx.notify();
                                }))),
                        ),
                ),
        ))
    }

    /// The command menu with chats only.
    pub fn resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command = None;
        self.toggle_command(&CommandMenu, window, cx);
        self.command_kind = if self.command.is_some() { Kind::Chats } else { Kind::All };
    }

    pub fn toggle_command(&mut self, _: &CommandMenu, window: &mut Window, cx: &mut Context<Self>) {
        self.command_kind = Kind::All;
        if self.command.take().is_some() || self.s.first_run || self.trust_wanted().is_some() {
            return cx.notify();
        }
        let e = cx.new(|cx| {
            let mut e = Editor::line("Search, run a command, or type a folder path", cx);
            e.menu = true;
            e
        });
        let sub = cx.subscribe_in(&e, window, |s: &mut Self, _, ev: &EditorEvent, w, cx| {
            let n = s.entries(cx).len();
            match ev {
                EditorEvent::Changed => {
                    s.command_at = 0;
                    if let Some(text) = s.command.as_ref().map(|e| e.read(cx).text().trim().to_owned()) {
                        s.search_chats(&text);
                    }
                }
                EditorEvent::Up if n > 0 => s.command_at = (s.command_at + n - 1) % n,
                EditorEvent::Down if n > 0 => s.command_at = (s.command_at + 1) % n,
                EditorEvent::Submit => s.run_entry(s.command_at, w, cx),
                EditorEvent::Cancel => s.command = None,
                _ => {}
            }
            let groups: Vec<_> = s.entries(cx).iter().map(|e| e.group).collect();
            s.command_scroll.scroll_to_item(child_of(&groups, s.command_at));
            cx.notify();
        });
        self.subs.push(sub);
        window.focus(&e.focus_handle(cx), cx);
        self.command = Some(e);
        self.command_at = 0;
        self.command_scroll.scroll_to_item(0);
        cx.notify();
    }

    fn entries(&self, cx: &Context<Self>) -> Vec<Entry> {
        let Some(e) = &self.command else { return vec![] };
        let text = e.read(cx).text().trim().to_owned();
        if self.command_kind == Kind::Earlier {
            // All of a message is searched, its first line is shown. Newest first.
            let q = text.to_lowercase();
            let found = self.earlier.iter().rev().filter(|t| t.to_lowercase().contains(&q)).take(30);
            return found.map(|t| Entry { group: "Earlier messages", name: t.lines().next().unwrap_or("").to_owned(), meta: String::new(), go: Go::Say(t.clone()) }).collect();
        }
        if text.starts_with(['~', '/']) {
            return vec![Entry { group: "Folder", name: format!("Open {text}"), meta: String::new(), go: Go::Folder(text) }];
        }
        let mut v = vec![];
        let mut add = |group, name: &str, meta: &str, go| v.push(Entry { group, name: name.into(), meta: meta.into(), go });
        // An archived chat is not listed, only found.
        for c in self.s.sessions.iter().filter(|c| !c.archived || !text.is_empty() || self.command_kind == Kind::Chats) {
            let p = c.project.rsplit('/').next().unwrap_or("");
            let meta = if c.status == Status::Waiting { "Waiting for you".into() } else if c.archived { format!("{p} · archived") } else { p.to_owned() };
            add("Chats", &c.title, &meta, Go::Chat(c.id.clone()));
        }
        // Without a folder there is no chat, so nothing about one either.
        let folder = !self.s.project.is_empty();
        if folder {
            add("Actions", "New chat", "Ctrl+N", Go::NewChat);
        }
        add("Actions", "Open folder…", "", Go::PickFolder);
        if folder {
            add("Actions", "See the context", "", Go::Panel(Panel::Context));
            add("Actions", "Review changes", &self.session().map(|s| match s.changes.len() { 0 => String::new(), 1 => "1 file".into(), n => format!("{n} files") }).unwrap_or_default(), Go::Panel(Panel::Changes));
        }
        add("Actions", "Change permission mode", self.s.default_mode.name(), Go::Settings(1));
        add("Actions", "Connect a model", &self.s.connection.model, Go::Settings(0));
        add("Actions", "Extensions", "", Go::Page(Page::Extensions));
        for p in self.s.projects.iter().filter(|p| p.path != self.s.project) {
            add("Folders", &p.name, &paths::tilde(&p.path), Go::Folder(p.path.clone()));
        }
        for a in &self.s.automations {
            if let Ok(p) = Automation::parse(if a.good.is_empty() { &a.text } else { &a.good }) {
                add("Automations", &p.name, &p.when_text(), Go::Automation(a.path.clone()));
            }
        }
        for i in &self.s.library {
            let when = if !i.globs.is_empty() { format!("For {}", i.globs.join(", ")) } else if i.skill { "Skill".into() } else { "Always".into() };
            add("Instructions", &i.name, &when, Go::File(i.path.clone()));
        }
        if self.command_kind == Kind::Chats {
            v.retain(|e| e.group == "Chats");
        }
        let q = text.to_lowercase();
        v.retain(|e| q.is_empty() || format!("{} {}", e.name, e.meta).to_lowercase().contains(&q));
        // Without a question a few of each are enough.
        let most = if q.is_empty() && self.command_kind != Kind::Chats { 4 } else { 8 };
        let mut n = std::collections::HashMap::new();
        v.retain(|e| {
            let c = n.entry(e.group).or_insert(0);
            *c += 1;
            *c <= if e.group == "Actions" { 8 } else { most }
        });
        // What the words say comes right under the titles.
        if self.found.0 == text && !text.is_empty() {
            let at = v.iter().rposition(|e| e.group == "Chats").map_or(0, |i| i + 1);
            let title = |h: &Hit| if h.archived { format!("{} · archived", h.title) } else { h.title.clone() };
            v.splice(at..at, self.found.1.iter().map(|h| Entry { group: "In chats", name: h.line.clone(), meta: title(h), go: Go::Hit(h.session.clone(), h.row) }));
        }
        v
    }

    fn run_entry(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.entries(cx).into_iter().nth(i) else { return };
        self.command = None;
        match e.go {
            Go::Chat(id) => self.open_chat(&id, window, cx),
            Go::Hit(id, row) => {
                self.open_chat(&id, window, cx);
                self.jump = Some((id, row));
                self.reveal(cx);
            }
            Go::NewChat => self.start_chat(window, cx),
            Go::PickFolder => self.pick_folder(window, cx),
            Go::Say(text) => {
                self.go(Page::Chat, cx);
                self.composer.update(cx, |c, cx| c.set_text(text, cx));
                self.picks_shut = true;
                window.focus(&self.composer.focus_handle(cx), cx);
            }
            Go::Page(p) => self.go(p, cx),
            Go::Panel(p) => {
                self.go(Page::Chat, cx);
                self.panel = p;
            }
            Go::Settings(t) => {
                self.tab = t;
                self.go(Page::Settings, cx);
            }
            Go::Automation(p) => self.open_automation(&p, cx),
            Go::File(p) => self.open_library_file(&p, cx),
            Go::Folder(path) => self.open_folder(path, window, cx),
        }
        if self.page != Page::Chat {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub fn command_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let input = self.command.clone()?;
        let list = self.entries(cx);
        let none = list.is_empty();
        let mut body = col().id("commands").track_scroll(&self.command_scroll).flex_1().min_h_0().overflow_y_scroll().p(px(6.)).gap(px(1.));
        let mut group = "";
        for (i, e) in list.into_iter().enumerate() {
            if e.group != group {
                group = e.group;
                body = body.child(div().flex_none().px(px(12.)).pt(px(10.)).pb(px(6.)).child(label(group)));
            }
            body = body.child(
                item(("entry", i), i == self.command_at)
                    .flex_none()
                    .px(px(12.))
                    .child(grow().truncate().child(e.name))
                    .child(div().small().subtle().max_w(px(260.)).truncate().child(e.meta))
                    .on_click(cx.listener(move |s, _, w, cx| s.run_entry(i, w, cx))),
            );
        }
        Some(dialog(
            "command-body",
            640.,
            120.,
            col()
                .min_h_0()
                .child(
                    row()
                        .flex_none()
                        .h(px(56.))
                        .px(px(18.))
                        .gap(px(12.))
                        .border_b_1()
                        .border_color(line_1())
                        .child(icon("search", 18.).text_color(ink_muted()))
                        .child(grow().text_size(px(15.)).strong().child(input))
                        .child(kbd("Esc")),
                )
                .child(body)
                .when(none, |d| d.child(div().px(px(18.)).pb(px(28.)).muted().child(select::text("Nothing matches. Try a shorter word."))))
                .child(
                    row().flex_none().gap(px(8.)).px(px(18.)).py(px(12.)).border_t_1().border_color(line_1()).small().subtle().child(kbd("↑")).child(kbd("↓")).child(div().mr(px(12.)).child("Move")).child(kbd("Enter")).child("Open"),
                ),
        ))
    }
}

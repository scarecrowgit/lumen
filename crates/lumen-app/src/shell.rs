//! The window: what is open, and the state it got from `lumend`. It decides nothing by itself:
//! a click sends a request, and the next frame shows what came of it.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use futures::{StreamExt, channel::mpsc};
use gpui::{
    Context, Entity, FocusHandle, Focusable, FollowMode, InteractiveElement, IntoElement, ListAlignment, ListState, ParentElement, Render, Styled, Subscription,
    Window, actions, div, prelude::FluentBuilder, px,
};
use lumen_proto::{client, *};
use lumen_ui::*;

use crate::{automation::AutomationPage, first_run::FirstRun};

actions!(lumen, [CommandMenu, NewChat, Quit, Dismiss, Next, Prev, Earlier, Models, FindHere]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Chat,
    Automations,
    Automation,
    Instructions,
    Extensions,
    Extension,
    Settings,
    /// Keys and commands.
    Help,
    /// What `lumen doctor` says.
    Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    None,
    Context,
    Changes,
}

/// At most one menu is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    None,
    Mode,
    Model,
    Effort,
    Turn,
    New,
    Folder,
    Pick(&'static str),
    AddStep(usize),
    /// What can be done with a chat of the list.
    Chat,
}

pub struct Shell {
    tx: client::Sender,
    pub s: Snapshot,
    pub linked: bool,
    pub page: Page,
    pub panel: Panel,
    pub menu: Menu,
    /// Words of the daemon about something that did not work.
    pub error: String,
    pub focus: FocusHandle,

    pub composer: Entity<Editor>,
    pub picked: usize,
    /// Escape closed the `/` or `@` menu; typing opens it again.
    pub picks_shut: bool,
    pub picks_scroll: gpui::ScrollHandle,
    pub list: ListState,
    /// (chat, number of rows) the list was built for.
    pub listed: (String, usize),
    pub folded: std::collections::HashMap<u64, bool>,
    pub ticking: bool,
    pub instead: Entity<Editor>,
    pub cards: crate::cards::Cards,
    pub editing: Option<crate::said::Editing>,
    /// (chat, row) of a rewind that waits for a word about the files.
    pub going_back: Option<(String, usize)>,
    /// The row whose text was just copied.
    pub copied: Option<usize>,

    pub turn: usize,
    pub open_parts: [bool; 5],
    pub not_loaded: bool,
    pub wide: bool,
    pub change: usize,

    /// The chat the menu of the list is about, and where it opened.
    pub chat_menu: (String, gpui::Point<gpui::Pixels>),
    pub renaming: Option<crate::chats::Renaming>,
    /// The chat whose deletion waits for a yes.
    pub deleting: Option<String>,

    pub command: Option<Entity<Editor>>,
    /// What the command menu shows: everything, chats only, or earlier messages.
    pub command_kind: crate::dialogs::Kind,
    /// Going back through earlier messages, and what waits for them.
    pub recall: Option<crate::history::Recall>,
    pub recall_wait: Option<crate::history::Wait>,
    /// Pictures for the next message.
    pub attached: Vec<std::sync::Arc<gpui::Image>>,
    /// Words about lines of the changes, for the next message, and the line being written about.
    pub comments: Vec<crate::comments::Comment>,
    pub commenting: Option<crate::comments::Commenting>,
    /// Give the message field the keys with the next frame.
    pub to_field: bool,
    pub checks: Vec<Check>,
    /// Words about something that was done, above the message field.
    pub notice: String,
    pub earlier: Vec<String>,
    pub open_earlier: bool,
    /// The first of two presses of Escape in an empty field.
    pub escaped: Option<Instant>,
    /// What the daemon found for the words in the command menu.
    pub found: (String, Vec<Hit>),
    /// (chat, row) to scroll to once the chat is there, and the row that was found.
    pub jump: Option<(String, usize)>,
    pub lit: Option<usize>,
    pub finding: Option<crate::find::Finding>,
    pub command_at: usize,
    pub command_scroll: gpui::ScrollHandle,
    /// The keyboard stays here while the trust dialog is open.
    pub dialog: FocusHandle,
    /// The system's folder window is open.
    pub picking: bool,
    pub trust_closed: Vec<String>,
    /// A folder whose list the user asked to see again.
    pub review: String,

    pub filter: usize,
    pub auto: Option<AutomationPage>,
    pub check: Entity<Editor>,
    pub open_file: String,
    pub file: Entity<Editor>,
    /// Text of the file when it was opened or saved.
    pub file_base: String,
    pub file_outside: bool,
    pub more_skills: bool,

    pub extension: String,
    pub ext_fields: Vec<(String, Entity<Editor>)>,
    pub naming: Option<(&'static str, Entity<Editor>)>,

    pub tab: usize,
    pub try_command: Entity<Editor>,
    pub rule_texts: Vec<Entity<Editor>>,
    pub rules: Vec<Rule>,
    /// The daemon's rules as last seen, and what was sent and has not come back yet.
    pub rules_seen: (String, Vec<Rule>),
    pub rules_sent: Vec<Vec<Rule>>,
    pub open_servers: Vec<String>,
    pub endpoint: Entity<Editor>,
    pub key: Entity<Editor>,

    pub find_model: Entity<Editor>,
    pub model_at: usize,
    pub model_scroll: gpui::ScrollHandle,
    pub show_hidden: bool,

    /// Everything that is opening, closing or turning right now, by name.
    glides: RefCell<HashMap<String, motion::Glide>>,
    /// Something of it still moves: another frame is needed.
    moving: Cell<bool>,
    /// The menu of the last frame, and the one that is fading out.
    menu_was: Menu,
    menu_gone: Option<(Menu, Instant)>,
    /// The menu this very press of the mouse has closed: its button must not open it again.
    pressed_shut: Option<Menu>,
    pub panel_last: Panel,
    error_last: String,
    /// Rows that came while the chat was open, and a row just folded or unfolded.
    pub born: HashMap<usize, Instant>,
    pub toggled: Option<(u64, Instant)>,
    /// Left edges of the buttons that open menus.
    pub spots: Rc<RefCell<HashMap<&'static str, f32>>>,

    pub first: FirstRun,
    pub subs: Vec<Subscription>,
}

impl Shell {
    pub fn new(link: (client::Sender, client::Receiver), window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = link;
        let (out, mut frames) = mpsc::unbounded::<Option<Frame>>();
        std::thread::spawn(move || {
            while let Some(f) = rx.next() {
                if out.unbounded_send(Some(f)).is_err() {
                    return;
                }
            }
            let _ = out.unbounded_send(None);
        });
        cx.spawn(async move |this, cx| {
            while let Some(f) = frames.next().await {
                if this.update(cx, |s: &mut Shell, cx| s.frame(f, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        use gpui::AppContext;
        let composer = cx.new(|cx| Editor::message("Ask for a change, / for skills, @ for files", cx));
        let line = |hint: &'static str, cx: &mut Context<Self>| cx.new(|cx| Editor::line(hint, cx));
        let list = ListState::new(0, ListAlignment::Bottom, px(600.));
        list.set_follow_mode(FollowMode::Tail);
        window.focus(&composer.focus_handle(cx), cx);
        let mut me = Shell {
            tx,
            s: Snapshot::default(),
            linked: true,
            page: Page::Chat,
            panel: Panel::None,
            menu: Menu::None,
            error: String::new(),
            focus: cx.focus_handle(),
            composer: composer.clone(),
            picked: 0,
            picks_shut: false,
            picks_scroll: Default::default(),
            list,
            listed: Default::default(),
            folded: Default::default(),
            ticking: false,
            instead: line("For example: only check that it compiles", cx),
            cards: crate::cards::Cards::new(window, cx),
            editing: None,
            going_back: None,
            copied: None,
            turn: 0,
            open_parts: [false; 5],
            not_loaded: false,
            wide: false,
            change: 0,
            chat_menu: Default::default(),
            renaming: None,
            deleting: None,
            command: None,
            command_kind: Default::default(),
            recall: None,
            recall_wait: None,
            attached: vec![],
            comments: vec![],
            commenting: None,
            to_field: false,
            checks: vec![],
            notice: String::new(),
            earlier: vec![],
            open_earlier: false,
            escaped: None,
            found: Default::default(),
            jump: None,
            lit: None,
            finding: None,
            command_at: 0,
            command_scroll: Default::default(),
            dialog: cx.focus_handle(),
            picking: false,
            trust_closed: vec![],
            review: String::new(),
            filter: 0,
            auto: None,
            check: line("src/api.rs", cx),
            open_file: String::new(),
            file: cx.new(Editor::file),
            file_base: String::new(),
            file_outside: false,
            more_skills: false,
            extension: String::new(),
            ext_fields: vec![],
            naming: None,
            tab: 0,
            try_command: line("cargo test --lib", cx),
            rule_texts: vec![],
            rules: vec![],
            rules_seen: Default::default(),
            rules_sent: vec![],
            open_servers: vec![],
            endpoint: line("https://api.anthropic.com", cx),
            key: cx.new(|cx| Editor::secret("Paste a key", cx)),
            find_model: cx.new(|cx| {
                let mut e = Editor::line("Find a model", cx);
                e.menu = true;
                e
            }),
            model_at: 0,
            model_scroll: gpui::ScrollHandle::new(),
            show_hidden: false,
            glides: Default::default(),
            moving: Default::default(),
            menu_was: Menu::None,
            menu_gone: None,
            pressed_shut: None,
            panel_last: Panel::None,
            error_last: String::new(),
            born: Default::default(),
            toggled: None,
            spots: Default::default(),
            first: FirstRun::new(line("~/code/my-project", cx)),
            subs: vec![],
        };
        me.endpoint.update(cx, |e, cx| e.set_text("https://api.anthropic.com", cx));
        composer.update(cx, |e, _| e.keys = true);
        let subs = vec![
            cx.subscribe_in(&composer, window, Self::on_composer),
            cx.subscribe_in(&me.instead, window, |s: &mut Self, _, e: &EditorEvent, _, cx| {
                if *e == EditorEvent::Submit {
                    s.say_instead(cx);
                }
            }),
            cx.subscribe_in(&me.file, window, |s: &mut Self, _, e: &EditorEvent, _, cx| match e {
                EditorEvent::Save => s.save_file(cx),
                _ => cx.notify(),
            }),
            cx.subscribe_in(&me.find_model, window, |s: &mut Self, _, e: &EditorEvent, w, cx| s.on_find_model(e, w, cx)),
            cx.subscribe_in(&me.key, window, |s: &mut Self, _, e: &EditorEvent, _, cx| match e {
                EditorEvent::Submit => s.test_connection(false, cx),
                _ => cx.notify(),
            }),
            cx.subscribe_in(&me.endpoint, window, |s: &mut Self, _, e: &EditorEvent, _, cx| match e {
                EditorEvent::Submit => s.test_connection(false, cx),
                _ => cx.notify(),
            }),
            cx.subscribe_in(&me.first.folder.clone(), window, |s: &mut Self, f, e: &EditorEvent, _, cx| {
                if *e == EditorEvent::Submit {
                    let path = f.read(cx).text().to_owned();
                    s.send(Request::OpenProject { path });
                }
            }),
            cx.observe(&me.check, |_, _, cx| cx.notify()),
            cx.observe(&me.try_command, |_, _, cx| cx.notify()),
        ];
        me.subs = subs;
        me
    }

    pub fn send(&mut self, r: Request) {
        self.error.clear();
        if self.tx.send(&r).is_err() {
            self.linked = false;
        }
    }

    fn frame(&mut self, f: Option<Frame>, cx: &mut Context<Self>) {
        match f {
            None => {
                self.linked = false;
                self.error.clear();
                self.reconnect(cx);
            }
            Some(Frame::Error { message }) => self.error = message,
            Some(Frame::Found { query, hits }) => self.found = (query, hits),
            Some(Frame::History { texts }) => self.history(texts, cx),
            Some(Frame::Status { checks }) => self.checks = checks,
            Some(Frame::Told { message }) => self.notice = message,
            Some(Frame::State { state }) => {
                self.linked = true;
                if state.session.as_ref().map(|s| &s.id) != self.s.session.as_ref().map(|s| &s.id) {
                    (self.turn, self.change) = (0, 0);
                    self.lit = None;
                    self.notice.clear();
                    self.born.clear();
                    select::clear();
                }
                let old = std::mem::replace(&mut self.s, *state);
                self.sync_list(&old);
                self.after_state(cx);
                if old.session.as_ref().map(|s| &s.items) != self.s.session.as_ref().map(|s| &s.items) {
                    self.look(false, cx);
                }
                self.reveal(cx);
            }
        }
        cx.notify();
    }

    /// `lumend` was restarted: find it again and go back to the open chat.
    fn reconnect(&mut self, cx: &mut Context<Self>) {
        let chat = self.s.session.as_ref().map(|s| s.id.clone()).unwrap_or_default();
        let (out, mut done) = mpsc::unbounded();
        std::thread::spawn(move || {
            while !out.is_closed() {
                std::thread::sleep(std::time::Duration::from_millis(500));
                if let Ok(c) = client::connect(&paths::socket()) {
                    let _ = out.unbounded_send(c);
                    return;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let Some((tx, mut rx)) = done.next().await else { return };
            let (out, mut frames) = mpsc::unbounded::<Option<Frame>>();
            std::thread::spawn(move || {
                while let Some(f) = rx.next() {
                    let _ = out.unbounded_send(Some(f));
                }
                let _ = out.unbounded_send(None);
            });
            let _ = this.update(cx, |s: &mut Shell, _| {
                s.tx = tx;
                s.send(Request::OpenSession { session: chat });
            });
            while let Some(f) = frames.next().await {
                if this.update(cx, |s: &mut Shell, cx| s.frame(f, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// It may have been stopped on purpose, so it is started again only when asked. [`reconnect`]
    /// finds it by itself.
    fn start_daemon(&mut self, cx: &mut Context<Self>) {
        let demo = self.s.connection.scripted;
        self.error.clear();
        let start = cx.background_executor().spawn(async move { client::connect_or_start(demo).map(drop).map_err(|e| format!("{e:#}")) });
        cx.spawn(async move |this, cx| {
            if let Err(e) = start.await {
                let _ = this.update(cx, |s: &mut Shell, cx| {
                    s.error = e;
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn after_state(&mut self, cx: &mut Context<Self>) {
        self.start_ticking(cx);
        let c = &self.s.connection;
        // Fields follow the daemon until the user types into them.
        if self.first.endpoint_seen != c.endpoint && !c.endpoint.is_empty() {
            self.first.endpoint_seen = c.endpoint.clone();
            let e = c.endpoint.clone();
            self.endpoint.update(cx, |f, cx| f.set_text(e, cx));
        }
        if let Some(i) = self.known_file(&self.open_file) {
            let disk = i.body.clone().unwrap_or_default();
            if disk != self.file_base {
                let mine = self.file.read(cx).text().to_owned();
                if mine == self.file_base || mine == disk {
                    self.file_base = disk.clone();
                    self.file_outside = false;
                    self.file.update(cx, |f, cx| f.reload(disk, cx));
                } else {
                    self.file_outside = true;
                }
            }
        }
        self.sync_automation(cx);
        self.sync_rules(cx);
        self.sync_hint(cx);
    }

    pub fn session(&self) -> Option<&SessionView> {
        self.s.session.as_ref()
    }
    pub fn session_id(&self) -> String {
        self.session().map(|s| s.id.clone()).unwrap_or_default()
    }
    /// `None` for a chat that has not started: then the request is about new chats.
    pub fn some_session(&self) -> Option<String> {
        Some(self.session_id()).filter(|s| !s.is_empty())
    }
    pub fn project(&self) -> Option<&Project> {
        self.s.projects.iter().find(|p| p.path == self.s.project)
    }
    pub fn project_name(&self) -> String {
        self.project().map(|p| p.name.clone()).unwrap_or_default()
    }

    pub fn go(&mut self, p: Page, cx: &mut Context<Self>) {
        if self.page != p {
            select::clear();
        }
        self.page = p;
        self.menu = Menu::None;
        if p == Page::Settings {
            self.reset_models(cx);
        }
        self.error.clear();
        self.naming = None;
        cx.notify();
    }
    pub fn open_chat(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.send(Request::OpenSession { session: id.to_owned() });
        self.go(Page::Chat, cx);
        window.focus(&self.composer.focus_handle(cx), cx);
    }
    /// A menu's button was clicked.
    pub fn flip(&mut self, m: Menu, cx: &mut Context<Self>) {
        cx.notify();
        if self.pressed_shut.take() == Some(m) {
            return;
        }
        self.menu = if self.menu == m { Menu::None } else { m };
        cx.notify();
    }

    /// Something in a menu was chosen.
    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = Menu::None;
        cx.notify();
    }

    // ── movement ─────────────────────────────────────────────────────────────

    /// The value `key` has on its way to `to`. The first time it is there at once.
    pub fn glide(&self, key: impl Into<String>, to: f32, ms: u64) -> f32 {
        let now = Instant::now();
        let mut all = self.glides.borrow_mut();
        let g = all.entry(key.into()).or_insert_with(|| motion::Glide::at(to));
        g.aim(to, ms, now);
        let (v, moves) = g.value(now);
        if moves {
            self.moving.set(true);
        }
        v
    }
    pub fn turn_of(&self, key: impl std::fmt::Display, open: bool) -> f32 {
        self.glide(format!("arrow-{key}"), if open { 1. } else { 0. }, 180)
    }

    const FADE: Duration = Duration::from_millis(140);

    /// Open, or closed a moment ago and still fading.
    pub fn shows(&self, m: Menu) -> bool {
        self.menu == m || !motion::reduced() && self.menu_gone.is_some_and(|(g, at)| g == m && at.elapsed() < Self::FADE)
    }

    /// Every menu goes through here: it comes in from `y` pixels away, fades out, and closes when
    /// the mouse is pressed anywhere else.
    pub fn as_menu<E: InteractiveElement + Styled + IntoElement + 'static>(&self, m: Menu, y: f32, e: E, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.menu != m {
            self.moving.set(true);
            let gone = self.menu_gone.map(|(_, at)| at.elapsed().as_secs_f32() / Self::FADE.as_secs_f32()).unwrap_or(1.);
            return e.opacity(1. - gone.min(1.)).into_any_element();
        }
        let e = e.on_mouse_down_out(cx.listener(move |s, _, _, cx| {
            if s.menu == m {
                (s.menu, s.pressed_shut) = (Menu::None, Some(m));
                cx.notify();
            }
        }));
        motion::enter(gpui::SharedString::from(format!("menu-{m:?}")), e, 0., y)
    }

    /// Remember where a button stands, for the menu above it.
    pub fn spot(&self, name: &'static str) -> impl IntoElement {
        let spots = self.spots.clone();
        gpui::canvas(
            move |b, _, _| {
                spots.borrow_mut().insert(name, b.origin.x.into());
            },
            |_, _, _, _| (),
        )
        .absolute().inset_0()
    }

    /// What closed since the last frame.
    fn watch(&mut self) {
        if self.menu != self.menu_was {
            self.menu_gone = (self.menu_was != Menu::None).then(|| (self.menu_was, Instant::now()));
            self.menu_was = self.menu;
        }
        if self.panel != Panel::None {
            self.panel_last = self.panel;
        }
        if !self.error.is_empty() && self.linked {
            self.error_last = self.error.clone();
        }
    }

    fn copy(&mut self, _: &lumen_ui::editor::Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = select::selected() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(t));
        }
    }

    fn save(&mut self, _: &lumen_ui::editor::Save, _: &mut Window, cx: &mut Context<Self>) {
        match self.page {
            Page::Automation => self.save_automation(cx),
            Page::Instructions => self.save_file(cx),
            _ => {}
        }
    }

    fn new_chat(&mut self, _: &NewChat, window: &mut Window, cx: &mut Context<Self>) {
        if self.trust_wanted().is_some() {
            return;
        }
        // It would stay over the chat that gets the keys.
        self.command = None;
        self.start_chat(window, cx);
    }
    /// A chat belongs to a folder: without one, ask for it first.
    pub fn start_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.s.project.is_empty() { self.pick_folder(window, cx) } else { self.open_chat("", window, cx) }
    }

    /// The system's own window for picking a folder. Where there is none, a path can be typed.
    pub fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.picking, true) {
            return;
        }
        self.error.clear();
        cx.notify();
        let answer = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Open".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |s: &mut Shell, window, cx| {
                s.picking = false;
                match answer {
                    Ok(Ok(Some(paths))) => {
                        if let Some(p) = paths.first() {
                            s.open_folder(p.display().to_string(), window, cx);
                        }
                    }
                    // Closed without a choice.
                    Ok(Ok(None)) => {}
                    _ => {
                        if !s.s.first_run && s.command.is_none() {
                            s.toggle_command(&CommandMenu, window, cx);
                        }
                        s.error = "The system has no window for picking folders. Type the path instead, like ~/code/app.".into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_folder(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.send(Request::OpenProject { path: path.clone() });
        if self.s.first_run {
            self.first.folder.update(cx, |f, cx| f.set_text(paths::tilde(&path), cx));
            return;
        }
        self.go(Page::Chat, cx);
        window.focus(&self.composer.focus_handle(cx), cx);
    }
    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        self.escape(cx);
    }
    fn earlier_menu(&mut self, _: &Earlier, _: &mut Window, cx: &mut Context<Self>) {
        self.search_earlier(cx);
    }
    fn find_action(&mut self, _: &FindHere, window: &mut Window, cx: &mut Context<Self>) {
        self.find_here(window, cx);
    }
    fn pick_model(&mut self, _: &Models, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Chat && self.command.is_none() && self.trust_wanted().is_none() {
            self.toggle_models(window, cx);
        }
    }
    /// Closes the thing on top; with nothing left to close it stops the running turn.
    /// `false`: there was nothing to do at all.
    pub fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        let mut done = true;
        if self.deleting.take().is_some() || self.commenting.take().is_some() || self.command.take().is_some() || std::mem::replace(&mut self.menu, Menu::None) != Menu::None || self.naming.take().is_some() {
        } else if !self.error.is_empty() {
            self.error.clear();
        } else if self.page == Page::Chat && self.session().is_some_and(|s| s.side.is_some()) {
            self.close_side();
        } else if self.page == Page::Chat && self.finding.take().is_some() {
            self.lit = None;
        } else if matches!(self.page, Page::Help | Page::Status) {
            (self.page, self.to_field) = (Page::Chat, true);
        } else if self.page == Page::Chat && self.panel != Panel::None {
            self.panel = Panel::None;
        } else if !self.open_file.is_empty() && self.page == Page::Instructions && self.file.read(cx).text() == self.file_base {
            self.open_file.clear();
        } else if select::selected().is_some() {
            select::clear();
        } else if self.page == Page::Chat && self.session().is_some_and(|s| matches!(s.status, Status::Working | Status::Waiting)) {
            self.stop_turn(cx);
        } else {
            done = false;
        }
        cx.notify();
        done
    }

    /// Below 1000 px the sidebar is icons only, below 1200 px panels lie over the page.
    pub fn narrow(window: &Window) -> bool {
        window.viewport_size().width < px(1000.)
    }
    pub fn overlay(window: &Window) -> bool {
        window.viewport_size().width < px(1200.)
    }

    fn error_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let text = if !self.linked {
            if self.error.is_empty() { "The background process has stopped. Your chats are saved.".to_owned() } else { self.error.clone() }
        } else {
            self.error_last.clone()
        };
        let shown = self.glide("error", if self.linked && self.error.is_empty() { 0. } else { 1. }, 200);
        if shown < 0.01 {
            return None;
        }
        select::area("error");
        Some(
            div().absolute().bottom(px(8. + 12. * shown)).opacity(shown).left_0().right_0().flex().justify_center().child(
                row()
                    .occlude()
                    .max_w(px(720.))
                    .gap(px(14.))
                    .px(px(16.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(line_3())
                    .bg(surface_1())
                    .body()
                    .child(grow().child(select::text(text)))
                    .when(!self.linked, |d| d.child(small_button("start-daemon", "Start it again", true).on_click(cx.listener(|s, _, _, cx| s.start_daemon(cx)))))
                    .when(self.linked, |d| {
                        d.child(icon_button("error-close", "close", false).on_click(cx.listener(|s, _, _, cx| {
                            s.error.clear();
                            cx.notify();
                        })))
                    }),
            ),
        )
    }
}

use gpui::StatefulInteractiveElement;

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        select::begin("page");
        self.watch();
        self.show_earlier(window, cx);
        // What had the focus may be gone with a closed menu or page; without any, no key works.
        let had = window.focused(cx);
        cx.on_next_frame(window, move |s, window, cx| {
            if s.moving.take() {
                cx.notify();
            }
            if std::mem::take(&mut s.to_field) {
                return window.focus(&s.composer.focus_handle(cx), cx);
            }
            // Something took the focus since: it is not drawn yet, so it only looks lost.
            // The frame that draws it looks again.
            if window.focused(cx) != had {
                return;
            }
            if s.trust_wanted().is_some() {
                if !s.dialog.contains_focused(window, cx) {
                    window.focus(&s.dialog, cx);
                }
            } else if !s.focus.contains_focused(window, cx) {
                let to = if s.page == Page::Chat && !s.s.first_run { s.composer.focus_handle(cx) } else { s.focus.clone() };
                window.focus(&to, cx);
            }
        });
        let base = div()
            .id("lumen")
            .key_context("Lumen")
            .track_focus(&self.focus)
            .relative()
            .flex()
            .size_full()
            .overflow_hidden()
            .bg(surface_0())
            .text_color(ink())
            .font_family(SANS)
            .body()
            .on_action(cx.listener(Self::toggle_command))
            .on_action(cx.listener(Self::new_chat))
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::earlier_menu))
            .on_action(cx.listener(Self::pick_model))
            .on_action(cx.listener(Self::find_action))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::save))
            .capture_any_mouse_down(cx.listener(|s, _, _, _| s.pressed_shut = None))
            .on_action(|_: &Next, w, cx| w.focus_next(cx))
            .on_action(|_: &Prev, w, cx| w.focus_prev(cx));
        if self.s.protocol == 0 {
            return base.items_center().justify_center().child(motion::working("start", div().child("Starting…")));
        }
        if self.s.first_run {
            return base.child(self.first_run(window, cx)).children(self.error_bar(cx)).child(select::Tracker);
        }
        select::area("dialog");
        let trust = self.trust_dialog(cx).map(|d| motion::enter("trust-in", div().absolute().inset_0().child(d), 0., 0.));
        let command = if trust.is_some() { None } else { self.command_menu(cx) }.map(|d| motion::enter("command-in", div().absolute().inset_0().child(d), 0., 0.));
        select::area("page");
        let delete = if trust.is_some() { None } else { self.delete_dialog(cx) }.map(|d| motion::enter("delete-in", div().absolute().inset_0().child(d), 0., 0.));
        let behind = trust.is_some() || command.is_some() || delete.is_some();
        let chat_menu = self.chat_menu_popup(window, cx);
        let page = match self.page {
            Page::Chat => self.chat(window, cx).into_any_element(),
            Page::Automations => self.automations(cx).into_any_element(),
            Page::Automation => self.automation_page(window, cx).into_any_element(),
            Page::Instructions => self.instructions(window, cx).into_any_element(),
            Page::Extensions => self.extensions(cx).into_any_element(),
            Page::Extension => self.extension_page(cx).into_any_element(),
            Page::Settings => self.settings(cx).into_any_element(),
            Page::Help => self.help().into_any_element(),
            Page::Status => self.status().into_any_element(),
        };
        // Another page, automation or extension comes in; the chat moves its own parts.
        let place = match self.page {
            Page::Automation => format!("page-{}", self.auto.as_ref().map(|a| a.path.as_str()).unwrap_or("")),
            Page::Extension => format!("page-{}", self.extension),
            p => format!("page-{p:?}"),
        };
        let page = motion::enter(gpui::SharedString::from(place), div().relative().flex().flex_1().min_w_0().h_full().child(select::Field("page")).child(page), 0., 8.);
        let light = self.glide("behind", if behind { 0.28 } else { 1. }, 180);
        base.child(
            div()
                .flex()
                .size_full()
                .when(light < 1., |d| d.opacity(light))
                .child(self.sidebar(window, cx))
                .child(page),
        )
        .when(behind, |d| {
            d.child(div().id("behind").absolute().inset_0().occlude().on_click(cx.listener(|s, _, _, cx| {
                (s.command, s.deleting) = (None, None);
                cx.notify();
            })))
        })
        .children(trust)
        .children(command)
        .children(delete)
        .children(chat_menu)
        .children(self.error_bar(cx))
        .child(select::Tracker)
    }
}

/// The page frame of lists and settings: 40 px margins, scrolls as a whole.
pub fn page(id: &'static str) -> gpui::Stateful<gpui::Div> {
    col().id(id).flex_1().min_w_0().h_full().overflow_y_scroll().px(px(40.)).pt(px(40.)).pb(px(64.)).gap(px(28.))
}

/// The bar on top of panels and detail pages.
pub fn bar() -> gpui::Div {
    row().flex_none().h(px(56.)).px(px(20.)).gap(px(8.)).border_b_1().border_color(line_1())
}

pub fn bar_title(t: impl Into<gpui::SharedString>) -> gpui::Div {
    div().text_size(px(15.)).font_weight(MEDIUM).strong().truncate().child(select::text(t))
}

/// Column heads and cells of the hairline tables. Widths are shares of the whole.
pub fn head(cells: &[(&str, f32)]) -> gpui::Div {
    row().pb(px(10.)).gap(px(16.)).children(cells.iter().map(|(t, w)| cell(*w).when(*t == "On", |d| d.flex().justify_end()).child(label(t))))
}
pub fn cell(share: f32) -> gpui::Div {
    div().flex_basis(px(0.)).flex_grow(share).min_w_0()
}
pub fn line() -> gpui::Div {
    div().flex().items_start().gap(px(16.)).py(px(13.)).border_t_1().border_color(line_1()).muted()
}

pub fn wrap_code(d: &[DiffLine]) -> Vec<CodeLine> {
    d.iter().map(|l| CodeLine { sign: l.sign, n: l.n, text: l.text.replace('\t', "    ").into() }).collect()
}

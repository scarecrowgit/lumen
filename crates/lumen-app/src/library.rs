//! Instructions and skills: one list, what loads when, and a plain editor.

use gpui::{AppContext, Context, Focusable, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px};
use lumen_proto::{automation::glob_any, *};
use lumen_ui::*;

use crate::shell::{Menu, Shell, bar, bar_title, cell, head, line, page};

impl Shell {
    /// A file of the Instructions page: an instruction, a skill, a command or an agent.
    pub fn known_file(&self, path: &str) -> Option<&LibItem> {
        self.s.library.iter().chain(&self.s.agents).find(|i| i.path == path)
    }

    pub fn save_file(&mut self, cx: &mut Context<Self>) {
        let text = self.file.read(cx).text().to_owned();
        if self.open_file.is_empty() || text == self.file_base {
            return;
        }
        self.file_base = text.clone();
        self.file_outside = false;
        let path = self.open_file.clone();
        self.send(Request::SaveFile { path, text });
        cx.notify();
    }

    fn start_naming(&mut self, what: &'static str, hint: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if what != "extension" && self.keep_file("", cx) {
            return;
        }
        let e = cx.new(|cx| Editor::line(hint, cx));
        window.focus(&e.focus_handle(cx), cx);
        let sub = cx.subscribe_in(&e, window, |s: &mut Self, e, ev: &EditorEvent, w, cx| match ev {
            EditorEvent::Submit => {
                let name = e.read(cx).text().trim().to_owned();
                s.create_named(&name, w, cx);
            }
            EditorEvent::Cancel => {
                s.naming = None;
                cx.notify();
            }
            _ => {}
        });
        self.subs.push(sub);
        self.menu = Menu::None;
        self.naming = Some((what, e));
        cx.notify();
    }

    fn create_named(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((what, _)) = &self.naming else { return };
        let clean: String = name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
        if clean.trim_matches('-').is_empty() {
            self.error = "Give it a name.".into();
            return cx.notify();
        }
        let base = format!("{}/.lumen", self.s.project);
        let (path, text) = match *what {
            "skill" => (format!("{base}/skills/{clean}/SKILL.md"), format!("---\nname: {clean}\ndescription: Say when the agent should open this skill.\n---\n\n1. \n")),
            "extension" => {
                let name = clean;
                self.naming = None;
                return self.send(Request::NewExtension { name });
            }
            _ => (format!("{base}/rules/{clean}.md"), "---\n# Remove this line and the next one to load it always.\npaths: [\"src/**\"]\n---\n\n".to_owned()),
        };
        if self.s.library.iter().any(|i| i.path == path) {
            self.error = "There is already one with this name.".into();
            return cx.notify();
        }
        self.naming = None;
        self.send(Request::SaveFile { path: path.clone(), text: text.clone() });
        self.open_file = path;
        self.file_base = text.clone();
        self.file.update(cx, |f, cx| f.set_text(text, cx));
        // The next thing to do is to write it.
        window.focus(&self.file.focus_handle(cx), cx);
        cx.notify();
    }

    /// The small field for the name of something new.
    pub fn naming_box(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (what, e) = self.naming.as_ref()?;
        Some(
            row()
                .gap(px(10.))
                .child(div().muted().child(format!("Name of the new {what}")))
                .child(field(true).w(px(280.)).child(e.clone()))
                .child(button("create", "Create", false).on_click(cx.listener(|s, _, w, cx| {
                    let name = s.naming.as_ref().map(|n| n.1.read(cx).text().to_owned()).unwrap_or_default();
                    s.create_named(&name, w, cx);
                }))),
        )
    }

    pub fn ask_name(&mut self, what: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.start_naming(what, "short-name", window, cx);
    }

    pub fn instructions(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = !self.open_file.is_empty();
        // The editor takes half the page: only the main columns stay.
        let split = editing;
        let narrow = Self::narrow(window);
        let path = self.check.read(cx).text().trim().trim_start_matches("./").to_owned();
        let loads = |i: &LibItem| i.active && (i.globs.is_empty() || path.is_empty() || glob_any(&i.globs, &path));
        let rules: Vec<&LibItem> = self.s.library.iter().filter(|i| !i.skill).collect();
        let yes = rules.iter().filter(|i| loads(i)).count();
        let items = self.s.library.clone();
        let agents = self.s.agents.clone();
        let mut body = col().gap(px(28.));
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(14.))
                .child(div().muted().child("Check a file path"))
                .child(field(false).w(px(300.)).mono().child(self.check.clone()))
                .when(!path.is_empty(), |d| d.child(div().small().muted().child(select::text(format!("{yes} of {} instructions load for this file. Faded rows do not.", rules.len()))))),
        );
        if self.naming.as_ref().is_some_and(|n| n.0 != "extension") {
            body = body.children(self.naming_box(cx));
        }
        let placed = |p: Place| items.iter().filter(move |i| i.place == p).collect::<Vec<&LibItem>>();
        let groups = [
            (Place::Personal, "Personal", placed(Place::Personal)),
            (Place::Project, "Project", placed(Place::Project)),
            (Place::Extension, "From extensions", placed(Place::Extension)),
            (Place::Extension, "Agents", agents.iter().collect()),
        ];
        for (place, name, all) in groups {
            if all.is_empty() {
                continue;
            }
            let few = place == Place::Personal && !self.more_skills && all.len() > 12;
            let hidden = if few { all.len() - 10 } else { 0 };
            let cols: &[(&str, f32)] =
                if split { &[("Name", 52.), ("Loads", 32.), ("On", 16.)] } else if narrow { &[("Name", 38.), ("Kind", 18.), ("Loads", 22.), ("Size", 12.), ("On", 10.)] } else { &[("Name", 38.), ("Kind", 12.), ("Loads", 18.), ("Size", 10.), ("Last used", 14.), ("On", 8.)] };
            let mut t = col().child(div().pb(px(14.)).text_size(px(15.)).font_weight(MEDIUM).strong().child(name)).child(head(cols));
            for i in all.iter().take(if few { 10 } else { usize::MAX }) {
                let (p, key, on) = (i.path.clone(), i.path.clone(), i.on);
                let when = if !i.globs.is_empty() {
                    row().gap(px(5.)).flex_wrap().child("For").child(div().mono().child(i.globs.join(", ")))
                } else {
                    div().child(loads_when(i))
                };
                let id = gpui::SharedString::from(format!("lib-{}", i.path));
                let selected = self.open_file == i.path;
                t = t.child(
                    line()
                        .id(id.clone())
                        .cursor_pointer()
                        .when(selected, |d| d.bg(surface_1()))
                        .hover(|s| s.bg(surface_1()))
                        .when(!loads(i), |d| d.opacity(0.5))
                        .child(
                            cell(cols[0].1)
                                .child(div().strong().truncate().child(i.name.clone()))
                                .child(div().small().subtle().truncate().child(i.first.clone()))
                                .when(!i.note.is_empty(), |d| d.child(div().pt(px(2.)).small().text_color(ink()).child(i.note.clone()))),
                        )
                        .when(!split, |d| d.child(cell(cols[1].1).child(if i.agent { "Agent" } else if i.command { "Command" } else if i.skill { "Skill" } else { "Instruction" })))
                        .child(cell(if split { 32. } else { cols[2].1 }).child(when))
                        .when(!split, |d| d.child(cell(cols[3].1).child(div().num().child(approx(i.tokens)))).when(!narrow, |d| d.child(cell(14.).child(ago(i.last_used_ms)))))
                        .child(cell(cols[cols.len() - 1].1).flex().justify_end().child(toggle(gpui::SharedString::from(format!("on-{}", i.path)), on).on_click(cx.listener(move |s, _, _, cx| {
                            cx.stop_propagation();
                            s.send(Request::Toggle { key: key.clone(), on: !on });
                        }))))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.open_library_file(&p, cx)
                        })),
                );
            }
            if hidden > 0 {
                t = t.child(div().border_t_1().border_color(line_1()).pt(px(12.)).flex().child(link("more", format!("Show {hidden} more")).on_click(cx.listener(|s, _, _, cx| {
                    s.more_skills = true;
                    cx.notify();
                }))));
            }
            body = body.child(t);
        }
        let empty = items.is_empty() && agents.is_empty();
        let folder = menu_button("folder", self.project_name(), self.menu == Menu::Folder).h(px(40.)).border_color(line_2()).px(px(12.));
        let popup = if self.shows(Menu::New) {
            Some(self.as_menu(
                Menu::New,
                -6.,
                menu()
                    .w(px(320.))
                    .child(two_lines("new-instruction", "Instruction", "Text the model gets always or for some files").on_click(cx.listener(|s, _, w, cx| s.ask_name("instruction", w, cx))))
                    .child(two_lines("new-skill", "Skill", "A guide the model opens when it needs it").on_click(cx.listener(|s, _, w, cx| s.ask_name("skill", w, cx)))),
                cx,
            ))
        } else if self.shows(Menu::Folder) {
            let m = menu().w(px(280.)).children(self.s.projects.iter().enumerate().map(|(n, p)| {
                let path = p.path.clone();
                item(("folder", n), p.path == self.s.project).child(grow().truncate().child(p.name.clone())).on_click(cx.listener(move |s, _, _, cx| {
                    s.close_menu(cx);
                    if s.keep_file("", cx) {
                        return;
                    }
                    s.send(Request::OpenProject { path: path.clone() });
                    s.open_file.clear();
                }))
            }));
            Some(self.as_menu(Menu::Folder, -6., m, cx))
        } else {
            None
        };
        let list = page("instructions")
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(20.))
                    .child(div().flex_1().min_w(px(320.)).display().child("What does Lumen always know?"))
                    .child(
                        row()
                            .relative()
                            .gap(px(8.))
                            .child(folder.on_click(cx.listener(|s, _, _, cx| s.flip(Menu::Folder, cx))))
                            .child(button("new", "New", !editing && !empty).on_click(cx.listener(|s, _, _, cx| s.flip(Menu::New, cx))))
                            .children(popup.map(|p| gpui::deferred(div().absolute().right_0().top(px(48.)).child(p)))),
                    ),
            )
            .map(|d| {
                if empty && self.naming.is_none() {
                    d.child(
                        col()
                            .pt(px(72.))
                            .gap(px(16.))
                            .items_start()
                            .child(div().max_w(px(460.)).text_size(px(15.)).child(select::text("No instructions yet. Write down one habit, and Lumen will follow it in every chat.")))
                            .child(button("first", "Write the first one", true).on_click(cx.listener(|s, _, w, cx| s.ask_name("instruction", w, cx)))),
                    )
                } else {
                    d.child(body)
                }
            });
        let side = editing.then(|| motion::enter(gpui::SharedString::from(format!("file-{}", self.open_file)), div().h_full().child(self.file_panel(cx)), 24., 0.));
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(list)
            .children(side.map(|p| if Self::overlay(window) { div().absolute().top_0().right_0().bottom_0().occlude().child(p) } else { div().h_full().child(p) }))
    }

    fn file_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let i = self.known_file(&self.open_file).cloned();
        let name = i.as_ref().map(|i| i.name.clone()).unwrap_or_else(|| self.open_file.rsplit('/').next().unwrap_or("").to_owned());
        let dirty = self.file.read(cx).text() != self.file_base;
        let unreadable = i.as_ref().filter(|i| i.body.is_none()).map(|i| i.error.clone());
        let when = match &i {
            Some(i) if !i.globs.is_empty() => format!("For {}", i.globs.join(", ")),
            Some(i) if i.skill || i.agent => loads_when(i).into(),
            _ => "Always".into(),
        };
        let fact = |k: &'static str, v: String, mono: bool| row().gap(px(12.)).child(div().w(px(64.)).flex_none().small().subtle().child(k)).child(grow().truncate().when(mono, |d| d.mono()).small().child(select::text(v)));
        let path = self.open_file.clone();
        col()
            .w(px(520.))
            .h_full()
            .flex_none()
            .bg(surface_0())
            .border_l_1()
            .border_color(line_1())
            .child(
                bar()
                    .child(div().min_w_0().child(bar_title(name)))
                    .child(grow().small().muted().child(if dirty { "Unsaved changes" } else { "" }))
                    .child(icon_button("close-file", "close", false).on_click(cx.listener(|s, _, _, cx| {
                        if s.file.read(cx).text() != s.file_base {
                            s.error = "Save or undo the changes first.".into();
                        } else {
                            s.open_file.clear();
                        }
                        cx.notify();
                    }))),
            )
            .child(
                col().flex_none().px(px(20.)).py(px(16.)).gap(px(6.)).border_b_1().border_color(line_1()).child(fact("Path", paths::tilde(&self.open_file), true)).child(fact("Loads", when, false)),
            )
            .when(self.file_outside, |d| {
                d.child(
                    col()
                        .flex_none()
                        .px(px(20.))
                        .py(px(16.))
                        .gap(px(12.))
                        .border_b_1()
                        .border_color(line_1())
                        .child(div().strong().child("This file changed on disk"))
                        .child(div().small().muted().child(select::text("Another program saved it while you were editing. Your text is still here.")))
                        .child(
                            row()
                                .gap(px(8.))
                                .child(small_button("take", "Load the new version", false).on_click(cx.listener(|s, _, _, cx| {
                                    let p = std::mem::take(&mut s.open_file);
                                    s.open_library_file(&p, cx);
                                })))
                                .child(small_button("keep", "Keep mine", false).on_click(cx.listener(|s, _, _, cx| {
                                    let disk = s.known_file(&s.open_file).and_then(|i| i.body.clone()).unwrap_or_default();
                                    (s.file_base, s.file_outside) = (disk, false);
                                    cx.notify();
                                }))),
                        ),
                )
            })
            .map(|d| match unreadable {
                Some(e) => d.child(
                    col()
                        .px(px(20.))
                        .py(px(24.))
                        .gap(px(14.))
                        .child(div().strong().child("This file can't be read"))
                        .child(div().muted().child(select::text("It is not loaded. Fix the owner or the mode of the file; Lumen looks again by itself.")))
                        .child(output(e)),
                ),
                None => d
                    .child(div().flex_1().min_h_0().px(px(20.)).py(px(18.)).flex().mono().line_height(px(22.)).text_color(ink_code()).child(self.file.clone()))
                    .child(
                        row()
                            .flex_none()
                            .gap(px(12.))
                            .px(px(20.))
                            .py(px(14.))
                            .border_t_1()
                            .border_color(line_1())
                            .child(small_button("save", "Save", dirty).when(!dirty, |d| d.opacity(0.4)).on_click(cx.listener(|s, _, _, cx| s.save_file(cx))))
                            .child(kbd("Ctrl+S"))
                            .child(link("external", "Open in editor").on_click(move |_, _, cx| cx.open_with_system(std::path::Path::new(&path))))
                            .child(grow())
                            .when(dirty, |d| {
                                d.child(link("revert", "Undo changes").on_click(cx.listener(|s, _, _, cx| {
                                    let t = s.file_base.clone();
                                    s.file.update(cx, |f, cx| f.set_text(t, cx));
                                    cx.notify();
                                })))
                            }),
                    ),
            })
    }

}

/// When the model gets an item without `paths`.
fn loads_when(i: &LibItem) -> &'static str {
    if i.agent { "For its own task" } else if i.by_user_only { "When you call it" } else if i.skill { "When needed" } else { "Always" }
}

/// A menu row with an explanation under it.
pub fn two_lines(id: &'static str, title: &'static str, about: &'static str) -> gpui::Stateful<gpui::Div> {
    item(id, false).px(px(12.)).py(px(10.)).child(col().flex_1().min_w_0().gap(px(2.)).child(div().strong().child(title)).child(div().small().muted().child(about)))
}

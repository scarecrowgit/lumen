//! Extensions: the list and one extension's page.

use gpui::{AppContext, Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px};
use lumen_proto::*;
use lumen_ui::*;

use crate::{library::two_lines, shell::{Menu, Page, Shell, bar, cell, head, line, page, wrap_code}};

impl Shell {
    pub fn extensions(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.s.extensions.clone();
        let top = div()
            .relative()
            .flex()
            .flex_wrap()
            .items_end()
            .gap(px(20.))
            .child(div().flex_1().min_w(px(320.)).display().child("What have you added?"))
            .child(button("new-extension", "New extension", true).on_click(cx.listener(|s, _, _, cx| s.flip(Menu::New, cx))))
            .when(self.shows(Menu::New), |d| {
                let m = menu()
                        .w(px(340.))
                        .child(two_lines("template", "Start from a template", "Creates a folder with one skill and one automation").on_click(cx.listener(|s, _, w, cx| s.ask_name("extension", w, cx))))
                        .child(two_lines("describe", "Describe it", "Opens a chat where the agent writes the extension").on_click(cx.listener(|s, _, w, cx| {
                            s.open_chat("", w, cx);
                            s.composer.update(cx, |c, cx| {
                                c.set_text("Write a Lumen extension in .lumen/extensions/<name>/ (extension.toml with name and description, then rules/, skills/<name>/SKILL.md, automations/*.toml or mcp.json as needed). It should ", cx)
                            });
                        })));
                d.child(gpui::deferred(div().absolute().right_0().top(px(52.)).child(self.as_menu(Menu::New, -6., m, cx))))
            });
        page("extensions")
            .child(top)
            .when(self.naming.as_ref().is_some_and(|n| n.0 == "extension"), |d| d.children(self.naming_box(cx)))
            .map(|d| {
                if list.is_empty() {
                    return d.child(div().pt(px(72.)).max_w(px(480.)).text_size(px(15.)).child(select::text("No extensions yet. An extension is a folder with skills, tools and automations that belong together.")));
                }
                d.child(col().child(head(&[("Name", 42.), ("Adds", 32.), ("Where", 14.), ("On", 12.)])).children(list.iter().map(|e| {
                    let (path, p2, on) = (e.path.clone(), e.path.clone(), e.on);
                    let note = if let Some((line, _, _)) = &e.error {
                        format!("Error in extension.toml, line {line}.")
                    } else if !e.changed.is_empty() {
                        "Files changed. Waiting for your approval.".into()
                    } else if self.s.servers.iter().any(|s| s.state == "Stopped" && s.name.starts_with(&format!("{}:", e.name))) {
                        "The server stopped. Its tools are not available.".into()
                    } else {
                        String::new()
                    };
                    let locked = e.error.is_some();
                    let ready = e.approved;
                    line()
                        .id(gpui::SharedString::from(format!("ext-{}", e.path)))
                        .cursor_pointer()
                        .hover(|s| s.bg(surface_1()))
                        .child(cell(42.).child(div().strong().child(e.name.clone())).child(div().small().subtle().child(e.about.clone())).when(!note.is_empty(), |d| d.child(div().small().text_color(ink()).child(note))))
                        .child(cell(32.).child(e.adds.clone()))
                        .child(cell(14.).child(if e.place == Place::Personal { "Personal" } else { "Project" }))
                        .child(cell(12.).flex().justify_end().child(toggle(gpui::SharedString::from(format!("ext-on-{}", e.path)), on).when(locked, |d| d.opacity(0.4)).on_click(cx.listener(move |s, _, _, cx| {
                            cx.stop_propagation();
                            if locked || (!on && !ready) {
                                // Its page shows what it runs before it is switched on.
                                s.open_extension(&p2, cx)
                            } else {
                                s.send(Request::Toggle { key: p2.clone(), on: !on })
                            }
                        }))))
                        .on_click(cx.listener(move |s, _, _, cx| s.open_extension(&path, cx)))
                })))
                .child(
                    row()
                        .flex_wrap()
                        .gap(px(5.))
                        .small()
                        .subtle()
                        .child(select::text("An extension is a folder. Put one in"))
                        .child(div().mono().child(select::text(format!("{}/extensions", paths::tilde(paths::config())))))
                        .child("or")
                        .child(div().mono().child(select::text(".lumen/extensions")))
                        .child("and it shows up here."),
                )
            })
    }

    pub fn open_extension(&mut self, path: &str, cx: &mut Context<Self>) {
        self.extension = path.into();
        self.ext_fields = self
            .s
            .extensions
            .iter()
            .find(|e| e.path == path)
            .into_iter()
            .flat_map(|e| e.fields.clone())
            .map(|(k, _, _, v)| {
                let e = cx.new(|cx| {
                    let mut e = Editor::line("", cx);
                    e.set_text(v, cx);
                    e
                });
                self.subs.push(cx.observe(&e, |_, _, cx| cx.notify()));
                (k, e)
            })
            .collect();
        self.go(Page::Extension, cx);
    }

    pub fn extension_page(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(e) = self.s.extensions.iter().find(|e| e.path == self.extension).cloned() else {
            return col().flex_1().p(px(40.)).child(select::text("This extension is no longer there.")).into_any_element();
        };
        let (path, on) = (e.path.clone(), e.on);
        let folder = e.path.clone();
        let section = |t: &'static str| div().flex().gap(px(24.)).child(div().w(px(160.)).flex_none().strong().child(t));
        let card = || col().border_1().border_color(line_3()).rounded(px(14.)).bg(surface_1()).p(px(20.)).gap(px(14.));
        let approve = |p: String, text: &'static str, cx: &mut Context<Self>| {
            row().gap(px(8.)).child(button("approve", text, true).on_click(cx.listener(move |s, _, _, _| s.send(Request::ApproveExtension { path: p.clone() })))).child(
                button("not-now", if text == "Turn on" { "Not now" } else { "Keep it off" }, false).on_click(cx.listener(|s, _, _, cx| s.go(Page::Extensions, cx))),
            )
        };
        let version = if e.version.is_empty() { String::new() } else { format!(" Version {}.", e.version) };
        let locked = e.error.is_some() || !e.approved;
        let mut d = col().w_full().max_w(px(880.)).mx_auto().gap(px(32.)).child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(20.))
                .child(
                    col()
                        .flex_1()
                        .min_w(px(320.))
                        .gap(px(6.))
                        .child(div().title().child(select::text(e.name.clone())))
                        .child(div().muted().child(select::text(format!("{}.{version}", e.about.trim_end_matches('.')))))
                        .child(div().mono().subtle().child(select::text(paths::tilde(&e.path)))),
                )
                .child(
                    row()
                        .gap(px(12.))
                        .child(small_button("open-folder", "Open folder", false).on_click(move |_, _, cx| cx.open_with_system(std::path::Path::new(&folder))))
                        .child(toggle("ext-switch", on).when(locked, |d| d.opacity(0.4)).when(!locked, |d| {
                            d.on_click(cx.listener(move |s, _, _, _| s.send(Request::Toggle { key: path.clone(), on: !on })))
                        })),
                ),
        );
        if let Some((n, message, text)) = &e.error {
            let lines = text.lines().enumerate().skip(n.saturating_sub(3)).take(5).map(|(i, l)| CodeLine { sign: if i + 1 == *n { '-' } else { ' ' }, n: i as u32 + 1, text: l.to_owned().into() });
            d = d.child(
                col()
                    .gap(px(14.))
                    .border_t_1()
                    .border_color(line_1())
                    .pt(px(28.))
                    .child(div().heading().child("extension.toml can't be read"))
                    .child(div().muted().child(select::text(format!("Line {n}: {message}. The extension stays off, everything else works as before."))))
                    .child(code("manifest", lines, false)),
            );
            return self.ext_frame(d, cx).into_any_element();
        }
        if !e.changed.is_empty() {
            d = d.child(
                card()
                    .child(col().gap(px(4.)).child(div().heading().child(select::text("Files changed since you approved them"))).child(div().muted().child(select::text("The extension stays off until you approve the new version. Its checks block the actions they guard."))))
                    .children(e.changed.iter().enumerate().map(|(i, c)| col().gap(px(8.)).child(row().gap(px(10.)).child(grow().mono().child(select::text(c.path.clone()))).child(div().small().muted().child(c.word.clone()))).child(code(("ext-diff", i), wrap_code(&c.diff), false))))
                    .child(approve(e.path.clone(), "Approve changes", cx)),
            );
        } else if !e.approved {
            d = d.child(
                card()
                    .child(col().gap(px(4.)).child(div().heading().child(format!("Turn on {}?", e.name))).child(div().muted().child(select::text("It will run these on your computer, in the sandbox:"))))
                    .child(output(if e.access.is_empty() { "Nothing by itself".to_owned() } else { e.access.iter().map(|(a, b)| format!("{a}   {b}")).collect::<Vec<_>>().join("\n") }).bg(surface_0()).text_color(ink_strong()))
                    .child(approve(e.path.clone(), "Turn on", cx)),
            );
        }
        d = d.child(section("Adds").child(grow().children(e.parts.iter().map(|p| {
            let (key, was) = (p.key.clone(), p.on);
            row()
                .min_h(px(52.))
                .py(px(8.))
                .gap(px(16.))
                .border_t_1()
                .border_color(line_1())
                .child(grow().child(div().strong().child(select::text(p.name.clone()))).child(div().small().subtle().truncate().child(select::text(p.about.clone()))))
                .child(div().w(px(110.)).small().muted().child(p.kind.clone()))
                .child(toggle(gpui::SharedString::from(format!("part-{}", p.key)), was).when(!on, |d| d.opacity(0.4)).when(on, |d| d.on_click(cx.listener(move |s, _, _, _| s.send(Request::Toggle { key: key.clone(), on: !was })))))
        }))));
        d = d.child(section("Can access").child(grow().when(e.access.is_empty(), |d| d.muted().child("Nothing")).children(e.access.iter().map(|(what, why)| {
            div().flex().gap(px(16.)).py(px(12.)).border_t_1().border_color(line_1()).child(grow().child(div().mono().text_color(ink()).child(select::text(what.clone()))).child(div().small().subtle().child(select::text(why.clone())))).child(div().small().muted().child(if e.approved { "Approved" } else { "Not approved" }))
        }))));
        if !self.ext_fields.is_empty() {
            let changed = self.ext_fields.iter().any(|(k, f)| e.fields.iter().any(|x| x.0 == *k && x.3 != f.read(cx).text()));
            let p = e.path.clone();
            d = d.child(section("Settings").child(
                col()
                    .flex_1()
                    .border_t_1()
                    .border_color(line_1())
                    .pt(px(18.))
                    .gap(px(18.))
                    .children(self.ext_fields.iter().zip(&e.fields).map(|((_, f), (_, title, help, _))| {
                        col().gap(px(8.)).child(div().small().muted().child(title.clone())).child(field(false).max_w(px(420.)).mono().child(f.clone())).when(!help.is_empty(), |d| d.child(div().small().subtle().child(help.clone())))
                    }))
                    .child(row().child(button("save-ext", if changed { "Save settings" } else { "Saved" }, changed && e.approved).when(!changed, |d| d.opacity(0.4)).on_click(cx.listener(move |s, _, _, cx| {
                        let values = s.ext_fields.iter().map(|(k, f)| (k.clone(), f.read(cx).text().to_owned())).collect();
                        s.send(Request::SaveExtensionFields { path: p.clone(), values });
                    })))),
            ));
        }
        self.ext_frame(d, cx).into_any_element()
    }

    fn ext_frame(&self, body: gpui::Div, cx: &mut Context<Self>) -> impl IntoElement {
        col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(bar().child(icon_button("back-ext", "back", false).on_click(cx.listener(|s, _, _, cx| s.go(Page::Extensions, cx)))).child(div().muted().child("Extensions")))
            .child(page("extension").h_auto().min_h_0().pt(px(32.)).child(body))
    }
}

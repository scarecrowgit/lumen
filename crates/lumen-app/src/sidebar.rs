//! Navigation and the list of chats, by folder.

use gpui::{Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px};
use lumen_proto::*;
use lumen_ui::*;

use crate::shell::{Page, Shell};

/// `light`: how much of the background of the open one it has, 0 to 1.
fn nav(id: impl Into<gpui::ElementId>, on: bool, light: f32, height: f32) -> gpui::Stateful<gpui::Div> {
    row()
        .id(id)
        .tab_index(0)
        .flex_none()
        .gap(px(12.))
        .h(px(height))
        .px(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(gpui::transparent_black())
        .body()
        .cursor_pointer()
        .text_color(if on { ink_strong() } else { ink_muted() })
        .when(light > 0., |d| d.bg(gpui::Hsla { a: light, ..surface_2() }))
        .when(!on, |d| d.hover(|s| s.bg(surface_1()).text_color(ink())))
        .focus_visible(|s| s.border_color(ink_strong()))
}

impl Shell {
    pub fn sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = Self::narrow(window);
        let waiting = self.s.automations.iter().filter(|a| a.runs.first().is_some_and(|r| r.live && r.word == "Waiting for you")).count();
        let at = |p: &[Page]| p.contains(&self.page);
        let new = at(&[Page::Chat]) && self.session_id().is_empty();
        let links = [
            ("chat", "Chat", Page::Chat, new, 0),
            ("automations", "Automations", Page::Automations, at(&[Page::Automations, Page::Automation]), waiting),
            ("instructions", "Instructions", Page::Instructions, at(&[Page::Instructions]), 0),
            ("extensions", "Extensions", Page::Extensions, at(&[Page::Extensions, Page::Extension]), 0),
        ];
        let link = |(name, text, page, on, n): (&'static str, &'static str, Page, bool, usize), cx: &mut Context<Self>| {
            nav(name, on, self.glide(format!("nav-{name}"), if on { 1. } else { 0. }, 160), 40.)
                .child(icon(name, 18.).text_color(if on { ink_strong() } else { ink_muted() }))
                .when(!narrow, |d| d.child(grow().child(text)))
                .when(n > 0, |d| d.child(div().num().child(n.to_string())))
                .on_click(cx.listener(move |s, _, w, cx| {
                    // From another page "Chat" goes back to the open chat; from a chat it starts a new one.
                    if page == Page::Chat && s.page == Page::Chat { s.start_chat(w, cx) } else { s.go(page, cx) }
                }))
        };
        let mut chats = col().id("chats").flex_1().min_h_0().overflow_y_scroll().gap(px(2.)).mt(px(20.)).pt(px(16.)).border_t_1().border_color(line_1());
        if !narrow {
            for (n, p) in self.s.projects.iter().enumerate() {
                let path = p.path.clone();
                chats = chats.child(
                    row()
                        .flex_none()
                        .h(px(34.))
                        .when(n > 0, |d| d.mt(px(12.)))
                        .pl(px(12.))
                        .pr(px(4.))
                        .child(grow().child(label(&p.name)))
                        .child(icon_button(("new", n), "", false).child(icon("plus", 16.).text_color(ink_muted())).on_click(cx.listener(move |s, _, w, cx| {
                            s.send(Request::OpenProject { path: path.clone() });
                            s.open_chat("", w, cx);
                        }))),
                );
                for c in crate::chats::listed(&self.s.sessions, &p.path).into_iter().take(40) {
                    let on = self.page == Page::Chat && c.id == self.session_id();
                    let id = c.id.clone();
                    let word = match c.status {
                        Status::Waiting => "Waiting",
                        Status::Working => "Working",
                        Status::Interrupted => "Interrupted",
                        Status::Idle => "",
                    };
                    let light = self.glide(format!("nav-{}", c.id), if on { 1. } else { 0. }, 160);
                    let renaming = self.renaming.as_ref().filter(|r| r.chat == c.id).map(|r| r.text.clone());
                    let group = SharedString::from(format!("row-{}", c.id));
                    let (right, more) = (c.id.clone(), c.id.clone());
                    let row = nav(SharedString::from(format!("chat-{}", c.id)), on, light, 34.).group(group.clone()).pr(px(4.));
                    // While its name is typed, a click in it must not open the chat.
                    let row = match renaming {
                        Some(text) => row.child(grow().strong().child(text)),
                        None => row
                            .child(grow().truncate().child(if c.title.is_empty() { "New chat".to_owned() } else { c.title.clone() }))
                            .when(!word.is_empty(), |d| d.child(div().small().subtle().child(word)))
                            .child(
                                // No tooltip: it would lie over the menu the button opens.
                                icon_button(SharedString::from(format!("more-{}", c.id)), "", false)
                                    .min_w(px(28.))
                                    .h(px(28.))
                                    .px(px(5.))
                                    .opacity(0.)
                                    .group_hover(group, |s| s.opacity(1.))
                                    .focus_visible(|s| s.opacity(1.))
                                    .child(icon("more", 16.).text_color(ink_muted()))
                                    .on_click(cx.listener(move |s, e: &gpui::ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        s.open_chat_menu(more.clone(), e.position(), cx);
                                    })),
                            )
                            .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |s, e: &gpui::MouseDownEvent, _, cx| s.open_chat_menu(right.clone(), e.position, cx)))
                            .on_click(cx.listener(move |s, _, w, cx| s.open_chat(&id, w, cx))),
                    };
                    chats = chats.child(motion::enter(SharedString::from(format!("chat-in-{}", c.id)), row, 0., -6.));
                }
            }
            if !self.s.projects.is_empty() {
                chats = chats.child(
                    nav("add-folder", false, 0., 34.)
                        .mt(px(12.))
                        .child(grow().muted().child("Open folder…"))
                        .child(icon("plus", 16.).text_color(ink_muted()))
                        .on_click(cx.listener(|s, _, w, cx| s.pick_folder(w, cx))),
                );
            }
        }
        col()
            .flex_none()
            .w(px(if narrow { 64. } else { 240. }))
            .h_full()
            .bg(surface_0())
            .border_r_1()
            .border_color(line_1())
            .px(px(if narrow { 10. } else { 12. }))
            .pt(px(16.))
            .pb(px(12.))
            .child(
                row()
                    .h(px(32.))
                    .gap(px(10.))
                    .px(px(12.))
                    .child(icon("logo", 20.).text_color(ink_strong()))
                    .when(!narrow, |d| {
                        d.child(grow().text_size(px(15.)).font_weight(MEDIUM).strong().child("Lumen"))
                            .child(icon_button("search", "search", false).mr(px(-8.)).on_click(cx.listener(|s, _, w, cx| s.toggle_command(&crate::shell::CommandMenu, w, cx))))
                    }),
            )
            .child(col().gap(px(2.)).pt(px(20.)).children(links.into_iter().map(|l| link(l, cx)).collect::<Vec<_>>()))
            .child(chats)
            .child(link(("settings", "Settings", Page::Settings, at(&[Page::Settings]), 0), cx))
    }
}

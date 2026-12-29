//! The user's own messages in a chat: copy, edit, go back to, branch from.

use gpui::{AnyElement, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px, relative};
use lumen_proto::*;
use lumen_ui::{Editor, EditorEvent, select, *};

use crate::shell::Shell;

pub struct Editing {
    pub chat: String,
    pub row: usize,
    text: Entity<Editor>,
    /// Its pictures go again with it.
    pictures: Vec<String>,
    /// Put the files back too.
    files: bool,
    _sub: Subscription,
}

impl Shell {
    pub fn said(&mut self, n: usize, text: String, at_ms: u64, cx: &mut Context<Self>) -> AnyElement {
        if self.editing.as_ref().is_some_and(|e| e.row == n) {
            return self.rewrite_box(n, cx);
        }
        let group: SharedString = format!("said-{n}").into();
        let still = self.session().is_some_and(|s| matches!(s.status, Status::Idle | Status::Interrupted) && !s.compacting);
        // The bubble shows the words; the pictures stand above it.
        let (words, names) = lumen_proto::images::split(&text);
        let pictures = crate::attach::sent(&self.session_id(), &names);
        let text = words.clone();
        let done = self.copied == Some(n);
        let tools = row()
            .h(px(30.))
            .pt(px(2.))
            .gap(px(2.))
            .when(at_ms > 0, |d| d.child(div().small().subtle().pr(px(6.)).opacity(0.).group_hover(group.clone(), |s| s.opacity(1.)).child(ago(at_ms))))
            .when(still, |d| {
                d.child(quiet_icon(("fork", n), "fork", "Branch from here", group.clone()).on_click(cx.listener(move |s, _, w, cx| s.fork(n, w, cx))))
                    .child(quiet_icon(("rewind", n), "rewind", "Rewind to here", group.clone()).on_click(cx.listener(move |s, _, w, cx| s.rewind(n, None, w, cx))))
                    .child(quiet_icon(("edit", n), "edit", "Edit and send again", group.clone()).on_click(cx.listener(move |s, _, w, cx| s.edit(n, w, cx))))
            })
            .child(quiet_icon(("copy", n), if done { "check" } else { "copy" }, "Copy", group.clone()).on_click(cx.listener(move |s, _, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(words.clone()));
                s.copied = Some(n);
                cx.notify();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(1400)).await;
                    let _ = this.update(cx, |s, cx| {
                        s.copied.take_if(|c| *c == n);
                        cx.notify();
                    });
                })
                .detach();
            })));
        let ask = self.going_back.as_ref().is_some_and(|g| g.1 == n).then(|| {
            let files = self.touched(n).len();
            row()
                .flex_wrap()
                .justify_end()
                .gap(px(8.))
                .pb(px(6.))
                .child(div().small().muted().child(if files == 1 { "1 file was edited since.".to_owned() } else { format!("{files} files were edited since.") }))
                .child(small_button("files-back", "Undo the edits too", true).on_click(cx.listener(move |s, _, w, cx| s.rewind(n, Some(true), w, cx))))
                .child(small_button("files-stay", "Keep the files", false).on_click(cx.listener(move |s, _, w, cx| s.rewind(n, Some(false), w, cx))))
                .child(link("stay", "Cancel").on_click(cx.listener(move |s, _, _, cx| {
                    s.going_back = None;
                    s.list.remeasure_items(n..n + 1);
                    cx.notify();
                })))
        });
        col()
            .group(group)
            .items_end()
            .children(pictures)
            .when(!text.is_empty(), |d| d.child(div().max_w(relative(0.78)).bg(surface_2()).rounded(px(14.)).px(px(16.)).py(px(11.)).body_lg().line_height(px(23.)).child(select::text(text).before("\n\n"))))
            .child(tools)
            .children(ask)
            .into_any_element()
    }

    /// Files the agent has edited since the message in row `n`.
    fn touched(&self, n: usize) -> Vec<String> {
        let Some(s) = self.session() else { return vec![] };
        let Some(Item::User { turn, .. }) = s.items.get(n) else { return vec![] };
        let mut v: Vec<String> = s.edited.iter().filter(|(_, t)| *turn > 0 && t >= turn).map(|(p, _)| p.clone()).collect();
        v.sort();
        v.dedup();
        v
    }

    fn text_of(&self, n: usize) -> Option<String> {
        match self.session()?.items.get(n)? {
            Item::User { text, .. } => Some(text.clone()),
            _ => None,
        }
    }

    /// The message goes back into the field, in front of what is there.
    fn hand_back(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| {
            let draft = c.text().trim().to_owned();
            c.set_text(if draft.is_empty() || draft == text { text } else { format!("{text}\n\n{draft}") }, cx)
        });
        window.focus(&self.composer.focus_handle(cx), cx);
    }

    fn fork(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text_of(n) else { return };
        self.send(Request::Branch { session: self.session_id(), item: Some(n) });
        self.hand_back(text, window, cx);
    }

    /// `files`: undo the edits made since too. `None`: ask, if there are any.
    pub fn rewind(&mut self, n: usize, files: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text_of(n) else { return };
        cx.notify();
        if files.is_none() && !self.touched(n).is_empty() {
            self.going_back = Some((self.session_id(), n));
            self.list.remeasure_items(n..n + 1);
            // `/rewind` can mean a message that is out of sight, and the question stands under it.
            self.list.pause_following_tail();
            self.list.scroll_to_reveal_item(n);
            return;
        }
        self.going_back = None;
        self.send(Request::Rewind { session: self.session_id(), item: n, files: files.unwrap_or(false), text: None });
        self.list.set_follow_mode(gpui::FollowMode::Tail);
        self.hand_back(text, window, cx);
    }

    fn edit(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        use gpui::AppContext;
        let Some(text) = self.text_of(n) else { return };
        if let Some(e) = self.editing.take() {
            self.list.remeasure_items(e.row..e.row + 1);
        }
        self.going_back = None;
        let (text, pictures) = lumen_proto::images::split(&text);
        let editor = cx.new(|cx| {
            let mut e = Editor::message("", cx);
            e.set_text(text, cx);
            e
        });
        let sub = cx.subscribe_in(&editor, window, move |s: &mut Self, _, ev: &EditorEvent, w, cx| match ev {
            EditorEvent::Changed => {
                s.list.remeasure_items(n..n + 1);
                cx.notify();
            }
            EditorEvent::Submit => s.send_edited(w, cx),
            EditorEvent::Cancel => s.leave_edit(w, cx),
            _ => {}
        });
        window.focus(&editor.focus_handle(cx), cx);
        self.editing = Some(Editing { chat: self.session_id(), row: n, text: editor, pictures, files: true, _sub: sub });
        self.list.remeasure_items(n..n + 1);
        cx.notify();
    }

    fn leave_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = self.editing.take() {
            self.list.remeasure_items(e.row..e.row + 1);
        }
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    fn send_edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = &self.editing else { return };
        let text = lumen_proto::images::join(e.text.read(cx).text(), &e.pictures);
        if text.is_empty() {
            return;
        }
        if self.s.connection.models.is_empty() {
            self.error = "No model is connected. Open Settings and connect one.".into();
            return cx.notify();
        }
        self.send(Request::Rewind { session: e.chat.clone(), item: e.row, files: e.files, text: Some(text) });
        self.leave_edit(window, cx);
        self.list.scroll_to_end();
    }

    fn rewrite_box(&mut self, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let files = self.touched(n).len();
        let e = self.editing.as_ref().unwrap();
        let on = e.files;
        let pictures = crate::attach::sent(&e.chat, &e.pictures).map(|p| p.justify_start().px(px(16.)).pt(px(12.)));
        col()
            .w_full()
            .children(pictures)
            .border_1()
            .border_color(line_3())
            .rounded(px(14.))
            .bg(surface_1())
            .child(div().px(px(16.)).pt(px(12.)).pb(px(4.)).max_h(px(320.)).flex().text_size(px(15.)).line_height(px(23.)).strong().child(e.text.clone()))
            .child(
                row()
                    .gap(px(8.))
                    .pl(px(16.))
                    .pr(px(8.))
                    .py(px(8.))
                    .when(files > 0, |d| {
                        d.child(toggle("edit-files", on).on_click(cx.listener(|s, _, _, cx| {
                            if let Some(e) = &mut s.editing {
                                e.files = !e.files;
                            }
                            cx.notify();
                        })))
                        .child(div().small().muted().child(if files == 1 { "Undo the edits in 1 file".to_owned() } else { format!("Undo the edits in {files} files") }))
                    })
                    .child(grow())
                    .child(small_button("edit-cancel", "Cancel", false).on_click(cx.listener(|s, _, w, cx| s.leave_edit(w, cx))))
                    .child(small_button("edit-send", "Send", true).on_click(cx.listener(|s, _, w, cx| s.send_edited(w, cx)))),
            )
            .into_any_element()
    }
}

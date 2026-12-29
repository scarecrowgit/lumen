//! A chat as a whole, in the list: its menu, its name in place, and the question before it is
//! deleted.

use gpui::{AnyElement, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, Subscription, Window, div, px};
use lumen_proto::*;
use lumen_ui::{Editor, EditorEvent, select, *};

use crate::shell::{Menu, Shell};

pub struct Renaming {
    pub chat: String,
    pub text: Entity<Editor>,
    _subs: [Subscription; 2],
}

/// The chats of a folder as the list shows them: pinned first, archived not at all.
pub fn listed<'a>(all: &'a [SessionMeta], folder: &str) -> Vec<&'a SessionMeta> {
    let mut v: Vec<&SessionMeta> = all.iter().filter(|c| c.project == folder && !c.archived).collect();
    v.sort_by_key(|c| !c.pinned);
    v
}

impl Shell {
    pub fn meta(&self, chat: &str) -> Option<&SessionMeta> {
        self.s.sessions.iter().find(|c| c.id == chat)
    }

    pub fn open_chat_menu(&mut self, chat: String, at: Point<Pixels>, cx: &mut Context<Self>) {
        (self.chat_menu, self.menu) = ((chat, at), Menu::Chat);
        cx.notify();
    }

    pub fn manage(&mut self, session: String, change: ChatChange) {
        self.send(Request::ManageChat { session, change });
    }

    /// The name turns into a field, in the list.
    pub fn rename_in_place(&mut self, chat: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self.meta(&chat).map(|c| c.title.clone()) else { return };
        let text = cx.new(|cx| {
            let mut e = Editor::line("Name this chat", cx);
            e.set_text(title, cx);
            e
        });
        let typed = cx.subscribe_in(&text, window, |s: &mut Self, e, ev: &EditorEvent, w, cx| match ev {
            EditorEvent::Submit => {
                let title = e.read(cx).text().trim().to_owned();
                if let Some(r) = s.renaming.take()
                    && !title.is_empty()
                {
                    s.manage(r.chat, ChatChange::Rename { title });
                }
                w.focus(&s.composer.focus_handle(cx), cx);
                cx.notify();
            }
            EditorEvent::Cancel => {
                s.renaming = None;
                w.focus(&s.composer.focus_handle(cx), cx);
                cx.notify();
            }
            _ => cx.notify(),
        });
        // Anywhere else: the old name stays.
        let left = cx.on_blur(&text.focus_handle(cx), window, |s, _, cx| {
            s.renaming = None;
            cx.notify();
        });
        window.focus(&text.focus_handle(cx), cx);
        self.renaming = Some(Renaming { chat, text, _subs: [typed, left] });
        cx.notify();
    }

    pub fn ask_delete(&mut self, chat: String, window: &mut Window, cx: &mut Context<Self>) {
        self.deleting = Some(chat);
        // Keys must not reach the field under the question.
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn chat_menu_popup(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.shows(Menu::Chat) {
            return None;
        }
        let (id, at) = self.chat_menu.clone();
        let c = self.meta(&id)?.clone();
        let row = |name: &'static str, text: &'static str| item(name, false).child(text);
        let (r, p, a, d) = (id.clone(), id.clone(), id.clone(), id);
        let m = menu()
            .w(px(190.))
            .child(row("chat-rename", "Rename").on_click(cx.listener(move |s, _, w, cx| {
                s.close_menu(cx);
                s.rename_in_place(r.clone(), w, cx);
            })))
            .child(row("chat-pin", if c.pinned { "Unpin" } else { "Pin" }).on_click(cx.listener(move |s, _, _, cx| {
                s.manage(p.clone(), ChatChange::Pin { on: !c.pinned });
                s.close_menu(cx);
            })))
            .child(row("chat-archive", if c.archived { "Bring back" } else { "Archive" }).on_click(cx.listener(move |s, _, _, cx| {
                s.manage(a.clone(), ChatChange::Archive { on: !c.archived });
                s.close_menu(cx);
            })))
            .child(row("chat-delete", "Delete…").on_click(cx.listener(move |s, _, w, cx| {
                s.close_menu(cx);
                s.ask_delete(d.clone(), w, cx);
            })));
        // The whole menu stays inside the window.
        let low = window.viewport_size().height - px(180.);
        Some(div().absolute().left(at.x).top(at.y.min(low)).child(self.as_menu(Menu::Chat, -6., m, cx)).into_any_element())
    }

    pub fn delete_dialog(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.deleting.clone()?;
        let c = self.meta(&id)?.clone();
        let name = if c.title.is_empty() { "New chat".to_owned() } else { c.title };
        let busy = matches!(c.status, Status::Working | Status::Waiting);
        let about = if busy { "It is still running: it is stopped first. " } else { "" };
        Some(crate::dialogs::dialog(
            "delete-body",
            480.,
            140.,
            col()
                .p(px(28.))
                .gap(px(10.))
                .child(div().title().child(select::text("Delete this chat?")))
                .child(div().strong().truncate().child(select::text(name)))
                .child(div().muted().child(select::text(format!("{about}Its history goes for good. Files in your folder stay as they are."))))
                .child(
                    row()
                        .pt(px(14.))
                        .gap(px(8.))
                        .child(button("delete-yes", "Delete chat", true).on_click(cx.listener(move |s, _, _, cx| {
                            s.deleting = None;
                            s.manage(id.clone(), ChatChange::Delete);
                            cx.notify();
                        })))
                        .child(button("delete-no", "Cancel", false).on_click(cx.listener(|s, _, _, cx| {
                            s.deleting = None;
                            cx.notify();
                        }))),
                ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_chats_come_first_and_archived_ones_not_at_all() {
        let c = |id: &str, pinned, archived| SessionMeta { id: id.into(), project: "p".into(), pinned, archived, ..Default::default() };
        let all = [c("3", false, false), c("2", false, true), c("1", true, false)];
        assert_eq!(listed(&all, "p").iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["1", "3"]);
        assert!(listed(&all, "q").is_empty());
    }
}

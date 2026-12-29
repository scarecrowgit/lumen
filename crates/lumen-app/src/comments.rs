//! Words about a line of the changes: written under the line, kept above the message field,
//! sent with the next message.

use gpui::{AnyElement, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Subscription, Window, div, px};
use lumen_proto::*;
use lumen_ui::{Editor, EditorEvent, select, *};

use crate::shell::{Shell, wrap_code};

#[derive(Clone)]
pub struct Comment {
    chat: String,
    file: String,
    line: u32,
    /// The line is one that was taken out: its number counts in the old file.
    removed: bool,
    text: String,
}

/// The field under the clicked line.
pub struct Commenting {
    at: Comment,
    /// Which row of the diff.
    row: usize,
    text: Entity<Editor>,
    _sub: Subscription,
}

fn place(c: &Comment) -> String {
    format!("{} line {}{}", c.file, c.line, if c.removed { " (removed)" } else { "" })
}

/// The message with the comments after it, as file, line and words.
fn written(text: &str, comments: &[Comment]) -> String {
    let lines: Vec<String> = comments.iter().map(|c| format!("- {}: {}", place(c), c.text)).collect();
    if lines.is_empty() {
        return text.to_owned();
    }
    let head = Some(text.to_owned()).filter(|t| !t.is_empty());
    head.into_iter().chain([format!("Comments on the changes:\n{}", lines.join("\n"))]).collect::<Vec<_>>().join("\n\n")
}

impl Shell {
    pub fn has_comments(&self) -> bool {
        let chat = self.session_id();
        self.comments.iter().any(|c| c.chat == chat)
    }

    /// The comments of this chat leave with the message.
    pub fn with_comments(&mut self, text: String) -> String {
        let chat = self.session_id();
        let (mine, other): (Vec<Comment>, Vec<Comment>) = std::mem::take(&mut self.comments).into_iter().partition(|c| c.chat == chat);
        self.comments = other;
        written(&text, &mine)
    }

    fn comment_on(&mut self, at: Comment, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.new(|cx| Editor::line("Comment on this line", cx));
        let sub = cx.subscribe_in(&text, window, |s: &mut Self, _, e: &EditorEvent, w, cx| match e {
            EditorEvent::Submit => s.keep_comment(w, cx),
            EditorEvent::Cancel => {
                s.commenting = None;
                w.focus(&s.composer.focus_handle(cx), cx);
                cx.notify();
            }
            _ => cx.notify(),
        });
        window.focus(&text.focus_handle(cx), cx);
        self.commenting = Some(Commenting { at, row, text, _sub: sub });
        cx.notify();
    }

    fn keep_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut c) = self.commenting.take() else { return };
        c.at.text = c.text.read(cx).text().trim().to_owned();
        if !c.at.text.is_empty() {
            self.comments.push(c.at);
        }
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    /// The diff of one changed file; a click on a line opens a field under it.
    pub fn commented_diff(&self, chat: &str, file: &str, diff: &[DiffLine], cx: &mut Context<Self>) -> AnyElement {
        let open = self.commenting.as_ref().filter(|c| c.at.chat == chat && c.at.file == file);
        let mut rows = code_box("change-diff").flex_none();
        for (n, line) in wrap_code(diff).into_iter().enumerate() {
            let at = Comment { chat: chat.into(), file: file.into(), line: line.n, removed: line.sign == '-', text: String::new() };
            rows = rows.child(code_line(line, false).id(("line", n)).cursor_pointer().hover(|s| s.bg(surface_2())).on_click(cx.listener(move |s, _, w, cx| {
                if !select::active() {
                    s.comment_on(at.clone(), n, w, cx);
                }
            })));
            if let Some(c) = open.filter(|c| c.row == n) {
                rows = rows.child(
                    row()
                        .flex_none()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(6.))
                        .font_family(SANS)
                        .child(field(true).flex_1().min_w_0().child(c.text.clone()))
                        .child(small_button("comment-add", "Add", true).on_click(cx.listener(|s, _, w, cx| s.keep_comment(w, cx)))),
                );
            }
        }
        rows.into_any_element()
    }

    pub fn comment_chips(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chat = self.session_id();
        let mine: Vec<(usize, &Comment)> = self.comments.iter().enumerate().filter(|(_, c)| c.chat == chat).collect();
        (!mine.is_empty()).then(|| {
            let chip = |(n, c): (usize, &Comment)| {
                row()
                    .max_w_full()
                    .gap(px(8.))
                    .pl(px(10.))
                    .pr(px(2.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(line_2())
                    .bg(surface_1())
                    .small()
                    .child(div().flex_none().mono().subtle().child(format!("{}:{}", c.file, c.line)))
                    .child(div().min_w_0().truncate().child(c.text.clone()))
                    .child(icon_button(("remove-comment", n), "close", false).h(px(26.)).min_w(px(26.)).px(px(2.)).on_click(cx.listener(move |s, _, _, cx| {
                        if n < s.comments.len() {
                            s.comments.remove(n);
                        }
                        cx.notify();
                    })))
            };
            div().flex().flex_wrap().gap(px(6.)).children(mine.into_iter().map(chip)).into_any_element()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_follow_the_words_as_file_line_and_text() {
        let c = |line, removed| Comment { chat: "1".into(), file: "app/api.py".into(), line, removed, text: "why?".into() };
        assert_eq!(written("Fix these", &[c(3, false), c(9, true)]), "Fix these\n\nComments on the changes:\n- app/api.py line 3: why?\n- app/api.py line 9 (removed): why?");
        assert_eq!(written("", &[c(3, false)]), "Comments on the changes:\n- app/api.py line 3: why?");
        assert_eq!(written("x", &[]), "x");
    }
}

//! Pictures for the next message: pasted, dropped, or back with a message that had them.

use std::{path::PathBuf, sync::Arc};

use gpui::{AnyElement, ClipboardEntry, Context, Image, ImageFormat, InteractiveElement, IntoElement, ObjectFit, ParentElement, StatefulInteractiveElement, Styled, StyledImage, div, img, px};
use lumen_proto::{images::*, *};
use lumen_ui::*;

use crate::shell::Shell;

fn frame(side: f32) -> gpui::Div {
    div().flex_none().size(px(side)).rounded(px(8.)).border_1().border_color(line_2()).bg(surface_1()).overflow_hidden()
}

/// The pictures of a sent message, from the files beside its chat.
pub fn sent(chat: &str, names: &[String]) -> Option<gpui::Div> {
    let one = |n: &String| frame(96.).child(img(dir(chat).join(n)).size_full().object_fit(ObjectFit::Cover));
    (!names.is_empty()).then(|| row().flex_wrap().justify_end().gap(px(6.)).pb(px(6.)).children(names.iter().map(one)))
}

impl Shell {
    /// Keep a picture for the next message.
    pub fn attach(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let format = match kind(&bytes).map(|k| k.0) {
            Some("image/png") => ImageFormat::Png,
            Some("image/jpeg") => ImageFormat::Jpeg,
            Some("image/gif") => ImageFormat::Gif,
            _ => ImageFormat::Webp,
        };
        if let Some(why) = refused(&bytes) {
            self.error = why.into();
        } else if self.attached.len() >= MOST {
            self.error = format!("A message can have {MOST} pictures at most.");
        } else {
            self.attached.push(Arc::new(Image::from_bytes(format, bytes)));
        }
        cx.notify();
    }

    /// Ctrl+V with a picture, or files copied in a file manager, in the clipboard.
    pub fn paste_picture(&mut self, cx: &mut Context<Self>) {
        for e in cx.read_from_clipboard().map(|c| c.into_entries().collect::<Vec<_>>()).unwrap_or_default() {
            match e {
                ClipboardEntry::Image(i) => self.attach(i.bytes, cx),
                ClipboardEntry::ExternalPaths(p) => self.drop_files(p.paths(), cx),
                ClipboardEntry::String(_) => {}
            }
        }
    }

    pub fn drop_files(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        for p in paths {
            // Not read at all when it is far too big.
            if std::fs::metadata(p).is_ok_and(|m| m.len() > BIG as u64) {
                self.error = "A picture can be 5 MB at most.".into();
            } else if let Ok(bytes) = std::fs::read(p) {
                self.attach(bytes, cx);
            }
        }
        cx.notify();
    }

    /// A message that comes back into the field (rewind, the queue) brings its pictures: the
    /// lines that name them turn back into previews.
    pub fn absorb(&mut self, cx: &mut Context<Self>) {
        let (words, names) = split(self.composer.read(cx).text());
        if names.is_empty() {
            return;
        }
        let chat = self.session_id();
        for n in names {
            match std::fs::read(dir(&chat).join(&n)) {
                Ok(bytes) => self.attach(bytes, cx),
                Err(_) => self.error = "A picture of that message is gone.".into(),
            }
        }
        self.composer.update(cx, |c, cx| c.set_text(words, cx));
    }

    /// The message with what waits to go with it. `None`: there is nothing to send.
    pub fn message(&mut self, session: Option<String>, text: String, now: bool) -> Option<Request> {
        if self.attached.is_empty() {
            return (!text.is_empty()).then_some(Request::Send { session, text, now });
        }
        let images = self.attached.drain(..).map(|i| base64(&i.bytes)).collect();
        Some(Request::SendImages { session, text, now, images })
    }

    pub fn previews(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (!self.attached.is_empty()).then(|| {
            let one = |(n, i): (usize, &Arc<Image>)| {
                let group: gpui::SharedString = format!("attached-{n}").into();
                frame(56.).relative().group(group).child(img(i.clone()).size_full().object_fit(ObjectFit::Cover)).child(
                    icon_button(("remove-picture", n), "close", true).absolute().top(px(2.)).right(px(2.)).min_w(px(22.)).h(px(22.)).px(px(1.)).on_click(cx.listener(move |s, _, _, cx| {
                        cx.stop_propagation();
                        if n < s.attached.len() {
                            s.attached.remove(n);
                        }
                        cx.notify();
                    })),
                )
            };
            row().flex_wrap().gap(px(6.)).px(px(4.)).children(self.attached.iter().enumerate().map(one)).into_any_element()
        })
    }
}

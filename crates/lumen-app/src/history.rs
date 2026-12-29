//! Up and Down through earlier messages of the folder, and Ctrl+R to search them.

use gpui::{Context, Window};
use lumen_proto::*;

use crate::shell::{Page, Shell};

/// Where in the past the field stands.
pub struct Recall {
    list: Vec<String>,
    at: usize,
}

impl Recall {
    fn new(list: Vec<String>) -> Option<Recall> {
        let at = list.len().checked_sub(1)?;
        Some(Recall { list, at })
    }
    /// The field still holds what was put there.
    fn holds(&self, field: &str) -> bool {
        self.list[self.at] == field
    }
    fn older(&mut self) -> &str {
        self.at = self.at.saturating_sub(1);
        &self.list[self.at]
    }
    /// `None`: past the newest, back to the empty field.
    fn newer(&mut self) -> Option<&str> {
        self.at += 1;
        self.list.get(self.at).map(String::as_str)
    }
}

/// What asked for the messages.
#[derive(Clone, Copy, PartialEq)]
pub enum Wait {
    Up,
    Search,
}

impl Shell {
    fn ask_history(&mut self, why: Wait) {
        self.recall_wait = Some(why);
        self.send(Request::History { project: self.s.project.clone() });
    }

    /// Up, on the first line of the field. The one place where its meaning is decided.
    pub fn up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).text().to_owned();
        if self.recall.as_ref().is_some_and(|r| r.holds(&text)) {
            let older = self.recall.as_mut().map(|r| r.older().to_owned()).unwrap_or_default();
            self.put(older, cx);
        } else if text.is_empty() {
            // What waits in the queue comes back first; the past begins with an empty queue.
            match self.session().and_then(|s| s.queue.len().checked_sub(1)) {
                Some(last) => self.take_back(last, window, cx),
                None => self.ask_history(Wait::Up),
            }
        } else {
            self.composer.update(cx, |c, cx| c.step(false, cx));
        }
    }

    pub fn down(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).text().to_owned();
        if !self.recall.as_ref().is_some_and(|r| r.holds(&text)) {
            return self.composer.update(cx, |c, cx| c.step(true, cx));
        }
        match self.recall.as_mut().and_then(|r| r.newer().map(str::to_owned)) {
            Some(newer) => self.put(newer, cx),
            None => {
                self.recall = None;
                self.put(String::new(), cx);
            }
        }
    }

    fn put(&mut self, text: String, cx: &mut Context<Self>) {
        // A message that begins with "/" or "@" opens no menu on the way past.
        self.picks_shut = true;
        self.composer.update(cx, |c, cx| c.set_text(text, cx));
        cx.notify();
    }

    pub fn search_earlier(&mut self, cx: &mut Context<Self>) {
        if self.page == Page::Chat && !self.s.project.is_empty() {
            self.ask_history(Wait::Search);
            cx.notify();
        }
    }

    /// The messages came.
    pub fn history(&mut self, texts: Vec<String>, cx: &mut Context<Self>) {
        match self.recall_wait.take() {
            Some(Wait::Up) if self.composer.read(cx).text().is_empty() => {
                self.recall = Recall::new(texts);
                if let Some(t) = self.recall.as_ref().map(|r| r.list[r.at].clone()) {
                    self.put(t, cx);
                }
            }
            Some(Wait::Search) => {
                self.earlier = texts;
                self.open_earlier = true;
            }
            _ => {}
        }
    }

    /// A menu needs the window, which a frame from the daemon does not bring: it opens with the
    /// next drawing.
    pub fn show_earlier(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.open_earlier) {
            self.command = None;
            self.toggle_command(&crate::shell::CommandMenu, window, cx);
            if self.command.is_some() {
                self.command_kind = crate::dialogs::Kind::Earlier;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn up_goes_back_and_down_returns_to_the_empty_field() {
        assert!(Recall::new(vec![]).is_none());
        let mut r = Recall::new(vec!["a".into(), "b".into()]).unwrap();
        assert!(r.holds("b") && !r.holds("b!"));
        assert_eq!(r.older(), "a");
        assert_eq!(r.older(), "a");
        assert_eq!(r.newer(), Some("b"));
        assert_eq!(r.newer(), None);
    }
}

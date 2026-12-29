//! Choosing a model and its effort: the menu under the message field, and the same list in Settings.

use gpui::{AnyElement, Context, Focusable, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px};
use lumen_proto::*;
use lumen_ui::*;

use crate::shell::{Menu, Page, Shell};

/// A model in the list, and the heading it stands under.
struct Row {
    group: String,
    model: Model,
}

/// "cc/claude-opus" → ("cc", "claude-opus"): endpoints in front of several providers name them so.
fn split(id: &str) -> (&str, &str) {
    id.split_once('/').unwrap_or(("", id))
}

/// Favourites, then the rest by provider, then the hidden ones if asked for. Every word of the
/// question must be somewhere in the name.
fn rows(models: &[Model], ask: &str, hidden: bool) -> Vec<Row> {
    let ask = ask.to_lowercase();
    let found = |m: &&Model| ask.split_whitespace().all(|w| m.id.to_lowercase().contains(w));
    let under = |group: &str, m: &Model| Row { group: group.into(), model: m.clone() };
    let mut out: Vec<Row> = models.iter().filter(|m| m.starred && !m.hidden).filter(found).map(|m| under("Favorites", m)).collect();
    let mut groups: Vec<&str> = vec![];
    for m in models {
        if !groups.contains(&split(&m.id).0) {
            groups.push(split(&m.id).0);
        }
    }
    // Automatic choices and other odd ones say nothing about themselves: real models go first.
    groups.sort_by_key(|g| !models.iter().any(|m| split(&m.id).0 == *g && !m.efforts.is_empty()));
    for g in groups {
        let name = if g.is_empty() { "Models" } else { g };
        out.extend(models.iter().filter(|m| split(&m.id).0 == g && !m.starred && !m.hidden).filter(found).map(|m| under(name, m)));
    }
    if hidden {
        out.extend(models.iter().filter(|m| m.hidden).filter(found).map(|m| under("Hidden", m)));
    }
    out
}

impl Shell {
    /// Settings choose for new chats, the menu for the open one.
    fn chosen(&self) -> (String, String) {
        match self.session().filter(|_| self.page != Page::Settings) {
            Some(s) => (s.model.clone(), s.effort.clone()),
            None => (self.s.connection.model.clone(), self.s.connection.effort.clone()),
        }
    }
    fn chooses_for(&self) -> Option<String> {
        if self.page == Page::Settings { None } else { self.some_session() }
    }

    pub fn takes_effort(&self, model: &str) -> bool {
        self.s.connection.models.iter().any(|m| m.id == model && !m.efforts.is_empty())
    }

    /// How far the menu of `button` stands from the left edge of the message box.
    fn under(&self, button: &'static str, width: f32) -> f32 {
        let s = self.spots.borrow();
        let left = |n| s.get(n).copied().unwrap_or(0.);
        (left(button) - left("box")).clamp(0., (720. - width).max(0.))
    }

    /// One level stronger or weaker, from the field's keys.
    pub fn more_effort(&mut self, by: isize) {
        let (_, now) = self.chosen();
        let levels = self.levels();
        if levels.len() < 2 {
            return;
        }
        let at = levels.iter().position(|e| *e == now).unwrap_or(0) as isize;
        let next = levels[(at + by).clamp(0, levels.len() as isize - 1) as usize].clone();
        if next != now {
            let session = self.chooses_for();
            self.send(Request::SetEffort { session, effort: next });
        }
    }

    pub fn effort_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let effort = self.chosen().1;
        let levels = self.levels();
        let m = menu().left(px(self.under("effort", 220.))).w(px(220.)).children(levels.into_iter().enumerate().map(|(i, e)| {
            let on = e == effort;
            item(("effort-item", i), on).child(div().w(px(12.)).flex_none().children(on.then(|| dot(ink_strong())))).child(effort_name(&e).to_owned()).on_click(cx.listener(move |s, _, w, cx| {
                let session = s.chooses_for();
                s.send(Request::SetEffort { session, effort: e.clone() });
                s.close_menu(cx);
                w.focus(&s.composer.focus_handle(cx), cx);
            }))
        }));
        self.as_menu(Menu::Effort, 6., m, cx)
    }

    /// "Default", then what the chosen model takes.
    fn levels(&self) -> Vec<String> {
        let model = self.chosen().0;
        let takes = self.s.connection.models.iter().find(|m| m.id == model).map(|m| m.efforts.clone()).unwrap_or_default();
        std::iter::once(String::new()).chain(takes).collect()
    }

    pub fn toggle_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flip(Menu::Model, cx);
        if self.menu == Menu::Model {
            self.reset_models(cx);
            window.focus(&self.find_model.focus_handle(cx), cx);
        } else {
            window.focus(&self.composer.focus_handle(cx), cx);
        }
    }

    /// A click on a button takes the focus. In the menu the next key belongs to the search again.
    fn back_to_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu == Menu::Model {
            window.focus(&self.find_model.focus_handle(cx), cx);
        }
    }

    pub fn reset_models(&mut self, cx: &mut Context<Self>) {
        self.find_model.update(cx, |e, cx| e.set_text("", cx));
        self.show_hidden = false;
        let now = self.chosen().0;
        self.model_at = self.model_rows(cx).iter().position(|r| r.model.id == now).unwrap_or(0);
        self.scroll_to_model(cx);
    }

    fn model_rows(&self, cx: &Context<Self>) -> Vec<Row> {
        rows(&self.s.connection.models, self.find_model.read(cx).text(), self.show_hidden)
    }

    /// Headings are children of the scrolling box too.
    fn scroll_to_model(&self, cx: &Context<Self>) {
        let rows = self.model_rows(cx);
        let heads = rows.iter().take(self.model_at + 1).enumerate().filter(|(i, r)| *i == 0 || rows[i - 1].group != r.group).count();
        self.model_scroll.scroll_to_item(if self.model_at == 0 { 0 } else { self.model_at + heads });
    }

    pub fn on_find_model(&mut self, e: &EditorEvent, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.model_rows(cx).len();
        match e {
            EditorEvent::Changed => self.model_at = 0,
            EditorEvent::Up if n > 0 => self.model_at = (self.model_at + n - 1) % n,
            EditorEvent::Down if n > 0 => self.model_at = (self.model_at + 1) % n,
            EditorEvent::Submit => {
                if let Some(r) = self.model_rows(cx).into_iter().nth(self.model_at) {
                    self.choose_model(r.model.id, window, cx);
                }
                return;
            }
            EditorEvent::Cancel if self.menu == Menu::Model => return self.toggle_models(window, cx),
            EditorEvent::Cancel => self.find_model.update(cx, |e, cx| e.set_text("", cx)),
            _ => return,
        }
        self.scroll_to_model(cx);
        cx.notify();
    }

    fn choose_model(&mut self, model: String, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.chooses_for();
        self.send(Request::SetModel { session, model });
        if self.menu == Menu::Model {
            self.close_menu(cx);
            window.focus(&self.composer.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn model_row(&self, i: usize, r: Row, now: &str, cx: &mut Context<Self>) -> AnyElement {
        let Model { id, starred, hidden, .. } = r.model;
        let at = i == self.model_at;
        // Under a provider's heading its name is not repeated.
        let name = if r.group == split(&id).0 { split(&id).1.to_owned() } else { id.clone() };
        let on = id == now;
        let act = |what: &'static str, icon: &'static str, shown: bool, request: Request, cx: &mut Context<Self>| {
            icon_button((what, i), icon, false).size(px(28.)).min_w(px(28.)).px(px(0.)).when(!shown, |d| d.invisible()).on_click(cx.listener(move |s, _, w, cx| {
                cx.stop_propagation();
                s.send(request.clone());
                s.back_to_search(w, cx);
            }))
        };
        let star = act("star", if starred { "starred" } else { "star" }, at || starred, Request::StarModel { model: id.clone(), on: !starred }, cx);
        let hide = act("hide", if hidden { "show" } else { "hide" }, at, Request::HideModel { model: id.clone(), on: !hidden }, cx);
        item(("model", i), at)
            .flex_none()
            .py(px(3.))
            .gap(px(4.))
            .child(div().w(px(12.)).flex_none().children(on.then(|| dot(ink_strong()))))
            .child(grow().truncate().when(on, |d| d.strong()).when(hidden, |d| d.subtle()).child(name))
            .child(star)
            .child(hide)
            .on_mouse_move(cx.listener(move |s, _, _, cx| {
                if s.model_at != i {
                    s.model_at = i;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |s, _, w, cx| s.choose_model(id.clone(), w, cx)))
            .into_any_element()
    }

    /// Headings and rows, and what to say when there are none.
    fn model_list(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let now = self.chosen().0;
        let (mut out, mut group) = (vec![], String::new());
        for (i, r) in self.model_rows(cx).into_iter().enumerate() {
            if r.group != group {
                group = r.group.clone();
                out.push(div().flex_none().px(px(10.)).pt(px(if i == 0 { 6. } else { 14. })).pb(px(6.)).child(label(&group)).into_any_element());
            }
            out.push(self.model_row(i, r, &now, cx));
        }
        if out.is_empty() {
            let words = if self.s.connection.models.is_empty() { "No model is connected. Open Settings." } else { "Nothing matches. Try a shorter word." };
            out.push(div().p(px(12.)).muted().child(words).into_any_element());
        }
        out
    }

    fn hidden_link(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let n = self.s.connection.models.iter().filter(|m| m.hidden).count();
        (n > 0).then(|| {
            link("show-hidden", if self.show_hidden { "Don't show hidden".to_owned() } else { format!("Show hidden · {n}") }).on_click(cx.listener(|s, _, w, cx| {
                s.show_hidden = !s.show_hidden;
                s.model_at = 0;
                s.back_to_search(w, cx);
                cx.notify();
            }))
        })
    }

    /// One button for each level the chosen model takes. `None` for a model without the setting.
    fn effort_row(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let effort = self.chosen().1;
        let levels = Some(self.levels()).filter(|l| l.len() > 1)?;
        Some(row().flex_wrap().gap(px(2.)).children(levels.into_iter().enumerate().map(|(i, e)| {
            let on = e == effort;
            icon_button(("effort", i), "", on).h(px(28.)).px(px(9.)).child(effort_name(&e).to_owned()).on_click(cx.listener(move |s, _, _, _| {
                let session = s.chooses_for();
                s.send(Request::SetEffort { session, effort: e.clone() });
            }))
        })))
    }

    fn find_row(&self) -> gpui::Div {
        row().flex_none().h(px(44.)).px(px(16.)).gap(px(10.)).child(icon("search", 16.).text_color(ink_muted())).child(grow().strong().child(self.find_model.clone()))
    }

    pub fn model_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let list = self.model_list(cx);
        let hidden = self.hidden_link(cx).map(IntoElement::into_any_element);
        let m = menu()
            .left(px(self.under("model", 500.)))
            .w(px(500.))
            .max_h(px(480.))
            .p(px(0.))
            .gap(px(0.))
            .child(self.find_row().border_b_1().border_color(line_1()).children(hidden))
            .child(col().id("models").track_scroll(&self.model_scroll).flex_1().min_h_0().overflow_y_scroll().p(px(6.)).gap(px(1.)).children(list));
        self.as_menu(Menu::Model, 6., m, cx)
    }

    /// Settings: the same list, open.
    pub fn model_settings(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.s.connection.models.is_empty() {
            return div().muted().child(select::text("Connect an endpoint to see its models.")).into_any_element();
        }
        let list = self.model_list(cx);
        let effort = self.effort_row(cx).map(IntoElement::into_any_element);
        let hidden = self.hidden_link(cx).map(IntoElement::into_any_element);
        col()
            .gap(px(14.))
            .children(effort.map(|e| row().gap(px(10.)).child(div().flex_none().small().muted().child("Effort")).child(e)))
            .child(
                col()
                    .border_1()
                    .border_color(line_2())
                    .rounded(px(14.))
                    .child(self.find_row().border_b_1().border_color(line_1()).children(hidden))
                    .child(col().p(px(6.)).gap(px(1.)).children(list)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favourites_first_hidden_last_and_only_when_asked() {
        let m = |id: &str, efforts: bool, starred, hidden| Model { id: id.into(), efforts: if efforts { vec!["low".into()] } else { vec![] }, starred, hidden, ..Default::default() };
        let all = [m("auto/fast", false, false, false), m("cc/opus", true, false, false), m("cc/sonnet", true, true, false), m("cc/old", true, false, true), m("plain", false, false, false)];
        let show = |ask: &str, hidden| rows(&all, ask, hidden).iter().map(|r| format!("{}: {}", r.group, r.model.id)).collect::<Vec<_>>().join(", ");
        assert_eq!(show("", false), "Favorites: cc/sonnet, cc: cc/opus, auto: auto/fast, Models: plain");
        assert_eq!(show("", true), "Favorites: cc/sonnet, cc: cc/opus, auto: auto/fast, Models: plain, Hidden: cc/old");
        assert_eq!(show("OP cc", false), "cc: cc/opus");
        assert_eq!(show("old", false), "");
    }
}

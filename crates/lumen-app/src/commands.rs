//! The `/` commands of the window itself. A command is a row in [`COMMANDS`] and an arm in
//! [`Shell::own_command`]; what it does lives with its feature.

use gpui::{Context, Window};
use lumen_proto::*;

use crate::shell::{Menu, Page, Panel, Shell};

pub struct Command {
    pub name: &'static str,
    /// What may follow the name, as the menu shows it. Empty: nothing, and `/name words` is an
    /// ordinary message.
    pub args: &'static str,
    pub about: &'static str,
}

const fn c(name: &'static str, args: &'static str, about: &'static str) -> Command {
    Command { name, args, about }
}

pub const COMMANDS: &[Command] = &[
    c("/compact", "", "Shorten the chat, keep the originals"),
    c("/branch", "", "Start a new chat with this history"),
    c("/rewind", "", "Take back your last message"),
    c("/context", "", "See what the model sees"),
    c("/usage", "", "See the tokens this chat has used"),
    c("/changes", "", "See the files changed in this chat"),
    c("/new", "", "Start a new chat"),
    c("/style", "[name]", "Choose how the agent writes"),
    c("/init", "[notes]", "Write or improve AGENTS.md"),
    c("/review", "[what]", "Look for bugs in the changes"),
    c("/security-review", "[what]", "Look for security holes in the changes"),
    c("/simplify", "[what]", "Make the changes simpler"),
    c("/plan", "[task]", "Plan before changing anything"),
    c("/btw", "<question>", "Ask on the side, without adding to the chat"),
    c("/goal", "<condition>", "Go on until it is met; clear ends it"),
    c("/loop", "<interval> <text>", "Send it again and again; stop ends it"),
    c("/rename", "<name>", "Name this chat"),
    c("/resume", "", "Find an earlier chat"),
    c("/help", "", "Keys and commands"),
    c("/mode", "[name]", "Choose the permission mode"),
    c("/model", "[name]", "Choose the model"),
    c("/effort", "[level]", "Choose the effort"),
    c("/copy", "[n]", "Copy the last answer, or the n-th last"),
    c("/export", "[file]", "Copy the chat as Markdown, or write a new file"),
    c("/clear", "", "Start a new chat"),
    c("/status", "", "Check jcode, the sandbox and the model"),
    c("/config", "", "Open Settings"),
    c("/permissions", "", "Rules of this folder"),
    c("/mcp", "", "MCP servers"),
    c("/skills", "", "Skills and instructions"),
    c("/memory", "", "Instructions the model is given"),
    c("/hooks", "", "Automations"),
];

/// "/goal all tests pass" → the command and "all tests pass". `None`: a message or a skill.
pub fn parse(text: &str) -> Option<(&'static Command, &str)> {
    let text = text.trim();
    let (name, args) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    COMMANDS.iter().find(|c| c.name == name && (args.is_empty() || !c.args.is_empty())).map(|c| (c, args.trim()))
}

impl Shell {
    /// What can follow a command, as (value, words about it), under a heading.
    pub fn values(&self, name: &str) -> Option<(&'static str, Vec<(String, String)>)> {
        let c = &self.s.connection;
        match name {
            "/style" => Some(("Styles", self.s.styles.iter().map(|s| (s.name.clone(), s.about.clone())).collect())),
            "/mode" => Some(("Modes", Mode::ALL.iter().map(|m| (m.key().to_owned(), m.name().to_owned())).collect())),
            "/model" => Some(("Models", c.models.iter().filter(|m| !m.hidden).map(|m| (m.id.clone(), String::new())).collect())),
            "/effort" => {
                let model = self.session().map(|s| s.model.clone()).unwrap_or_else(|| c.model.clone());
                let efforts = c.models.iter().find(|m| m.id == model).map(|m| m.efforts.clone()).unwrap_or_default();
                let all = std::iter::once(String::new()).chain(efforts);
                Some(("Effort", all.map(|e| (if e.is_empty() { "default".to_owned() } else { e.clone() }, effort_name(&e).to_owned())).collect()))
            }
            _ => None,
        }
    }

    /// The value meant by `args`, or words about why it is not clear.
    fn meant(&mut self, name: &str, args: &str) -> Option<String> {
        let values = self.values(name)?.1;
        let found = choose(&values, args).map(|i| values[i].0.clone());
        if found.is_none() {
            self.error = format!("There is no single choice for {args}. Type {name} and a space to see them.");
        }
        found
    }

    fn open_settings(&mut self, tab: usize, cx: &mut Context<Self>) {
        self.tab = tab;
        self.go(Page::Settings, cx);
    }

    pub fn own_command(&mut self, name: &str, args: &str, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session_id();
        match name {
            "/btw" if args.is_empty() => self.error = "Write the question after it: /btw what did we change?".into(),
            "/btw" => self.send(Request::Btw { session: self.some_session(), question: args.to_owned() }),
            "/goal" => self.goal_command(args, cx),
            "/loop" => self.loop_command(args),
            "/plan" => {
                let session = self.some_session();
                self.list.scroll_to_end();
                if self.attached.is_empty() {
                    self.send(Request::Plan { session, text: args.to_owned() });
                } else if session.is_some() && !args.is_empty() {
                    // With pictures it is an ordinary message, sent once the chat plans.
                    self.send(Request::SetMode { session: session.clone(), mode: Mode::Plan });
                    if let Some(r) = self.message(session, args.to_owned(), false) {
                        self.send(r);
                    }
                } else {
                    self.error = "Pictures go with /plan and its task in a chat that has begun.".into();
                }
            }
            "/rename" if !session.is_empty() && !args.is_empty() => self.manage(session, ChatChange::Rename { title: args.to_owned() }),
            "/rename" if !session.is_empty() => self.rename_in_place(session, window, cx),
            "/compact" if !session.is_empty() => self.send(Request::Compact { session }),
            "/branch" if !session.is_empty() => self.send(Request::Branch { session, item: None }),
            "/rewind" if !session.is_empty() => {
                let last = self.session().and_then(|s| s.items.iter().rposition(|i| matches!(i, Item::User { .. })));
                if let Some(n) = last {
                    self.rewind(n, None, window, cx);
                }
            }
            "/context" => self.panel = Panel::Context,
            "/usage" => {
                self.panel = Panel::Context;
                self.cards.context_scroll.scroll_to_bottom();
            }
            "/changes" => self.panel = Panel::Changes,
            "/new" => self.open_chat("", window, cx),
            "/style" if args.is_empty() => {
                self.tab = crate::settings::STYLE_TAB;
                self.go(Page::Settings, cx);
            }
            "/style" => self.send(Request::SetStyle { name: args.into() }),
            // Texts that the daemon keeps: the window only says the name.
            "/init" | "/review" | "/security-review" | "/simplify" if !self.s.connection.models.is_empty() => {
                self.list.scroll_to_end();
                if let Some(r) = self.message(self.some_session(), format!("{name} {args}").trim().into(), false) {
                    self.send(r);
                }
            }
            "/init" | "/review" | "/security-review" | "/simplify" => self.error = "No model is connected. Open Settings and connect one.".into(),
            "/resume" => self.resume(window, cx),
            "/help" => self.go(Page::Help, cx),
            "/mode" if args.is_empty() => self.flip(Menu::Mode, cx),
            "/mode" => {
                if let Some(m) = self.meant(name, args).and_then(|k| Mode::from_key(&k)) {
                    self.send(Request::SetMode { session: self.some_session(), mode: m });
                }
            }
            "/model" if args.is_empty() => self.toggle_models(window, cx),
            "/model" => {
                if let Some(model) = self.meant(name, args) {
                    self.send(Request::SetModel { session: self.some_session(), model });
                }
            }
            "/effort" if args.is_empty() && self.values(name).is_some_and(|v| v.1.len() > 1) => self.flip(Menu::Effort, cx),
            "/effort" if args.is_empty() => self.error = "This model has no setting for effort.".into(),
            "/effort" => {
                if let Some(e) = self.meant(name, args) {
                    let effort = if e == "default" { String::new() } else { e };
                    self.send(Request::SetEffort { session: self.some_session(), effort });
                }
            }
            "/copy" if !session.is_empty() => {
                let n = if args.is_empty() { Some(1) } else { args.parse().ok() };
                match n.and_then(|n| answer(self.session().map(|s| &s.items[..]).unwrap_or_default(), n)) {
                    Some(text) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                        self.notice = "Copied the answer.".into();
                    }
                    None => self.error = "There is no such answer in this chat.".into(),
                }
            }
            "/export" if !session.is_empty() && !args.is_empty() => self.send(Request::Export { session, file: args.to_owned() }),
            "/export" if !session.is_empty() => {
                let text = self.session().map(|s| lumen_proto::export::markdown(&s.title, &s.items)).unwrap_or_default();
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                self.notice = "Copied the chat as Markdown.".into();
            }
            "/clear" => self.open_chat("", window, cx),
            "/status" => {
                self.checks.clear();
                self.send(Request::Status);
                self.go(Page::Status, cx);
            }
            "/config" => self.open_settings(0, cx),
            "/permissions" => self.open_settings(1, cx),
            "/mcp" => self.open_settings(3, cx),
            "/skills" | "/memory" => self.go(Page::Instructions, cx),
            "/hooks" => self.go(Page::Automations, cx),
            _ => self.error = "There is nothing in this chat yet.".into(),
        }
    }
}

/// Which of the values is meant: by its name, else by how it begins, else by a part of it.
/// `None`: none, or more than one.
fn choose(values: &[(String, String)], asked: &str) -> Option<usize> {
    let q = asked.trim().to_lowercase();
    let by = |f: fn(&str, &str) -> bool| {
        let mut found = values.iter().enumerate().filter(|(_, (v, a))| f(&v.to_lowercase(), &q) || !a.is_empty() && f(&a.to_lowercase(), &q));
        found.next().map(|(i, _)| (i, found.next().is_none()))
    };
    let (i, one) = by(|v, q| v == q).or_else(|| by(|v, q| v.starts_with(q))).or_else(|| by(|v, q| v.contains(q)))?;
    one.then_some(i)
}

/// The n-th answer from the end: the last words of the agent in a turn.
fn answer(items: &[Item], n: usize) -> Option<String> {
    let turns = items.split(|i| matches!(i, Item::User { .. }));
    let answers: Vec<&String> = turns.filter_map(|t| t.iter().rev().find_map(|i| if let Item::Text { text } = i { Some(text) } else { None })).collect();
    answers.iter().rev().nth(n.checked_sub(1)?).map(|t| (*t).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_meant_only_when_it_is_the_only_one() {
        let v: Vec<(String, String)> = [("ask-first", "Ask first"), ("work-in-folder", "Work in folder"), ("cc/opus", ""), ("cc/opus-mini", "")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!((choose(&v, "ask"), choose(&v, "Work in folder"), choose(&v, "cc/opus"), choose(&v, "mini")), (Some(0), Some(1), Some(2), Some(3)));
        assert_eq!((choose(&v, "cc/"), choose(&v, "nothing")), (None, None));
    }

    #[test]
    fn answers_are_counted_from_the_end_by_turns() {
        let user = Item::User { text: "q".into(), turn: 1, at_ms: 0 };
        let say = |t: &str| Item::Text { text: t.into() };
        let items = [user.clone(), say("looking"), say("one"), user.clone(), user, say("two")];
        assert_eq!((answer(&items, 1), answer(&items, 2), answer(&items, 3), answer(&items, 0)), (Some("two".into()), Some("one".into()), None, None));
    }

    #[test]
    fn a_command_without_arguments_is_only_the_bare_word() {
        assert_eq!(parse(" /new ").map(|(c, a)| (c.name, a)), Some(("/new", "")));
        assert!(parse("/new york is a city").is_none());
        assert!(parse("/no-such").is_none());
    }
}

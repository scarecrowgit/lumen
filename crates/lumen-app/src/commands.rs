//! The `/` commands of the window itself. A command is a row in [`COMMANDS`] and an arm in
//! [`Shell::own_command`]; what it does lives with its feature.

use gpui::{Context, Window};
use lumen_proto::*;

use crate::shell::{Page, Panel, Shell};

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
];

/// "/goal all tests pass" → the command and "all tests pass". `None`: a message or a skill.
pub fn parse(text: &str) -> Option<(&'static Command, &str)> {
    let text = text.trim();
    let (name, args) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    COMMANDS.iter().find(|c| c.name == name && (args.is_empty() || !c.args.is_empty())).map(|c| (c, args.trim()))
}

impl Shell {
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
                self.send(Request::Plan { session, text: args.to_owned() });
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
                self.send(Request::Send { session: self.some_session(), text: format!("{name} {args}").trim().into(), now: false });
            }
            "/init" | "/review" | "/security-review" | "/simplify" => self.error = "No model is connected. Open Settings and connect one.".into(),
            "/resume" => self.resume(window, cx),
            "/help" => self.go(crate::shell::Page::Help, cx),
            _ => self.error = "There is nothing in this chat yet.".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_without_arguments_is_only_the_bare_word() {
        assert_eq!(parse(" /new ").map(|(c, a)| (c.name, a)), Some(("/new", "")));
        assert!(parse("/new york is a city").is_none());
        assert!(parse("/no-such").is_none());
    }
}

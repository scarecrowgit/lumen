//! Kinds of helpers from `agents/*.md`: what one is told, and what it may do.
//! The list of its tools only takes away: every call still goes the road every call takes.

use lumen_proto::{LibItem, Model};
use serde_json::{Value, json};

use crate::library::{Library, front};

/// What a kind of agent may call. Names are Lumen's own; `srv__*` stands for a whole server.
#[derive(Debug, Default, PartialEq)]
pub struct Limits {
    only: Option<Vec<String>>,
    never: Vec<String>,
}

pub struct Kind {
    pub name: String,
    pub prompt: String,
    pub model: String,
    pub limits: Limits,
}

impl Limits {
    /// `tools` and `disallowedTools` as written, under Claude Code's names or Lumen's.
    pub fn new(tools: Option<&[String]>, never: &[String]) -> Limits {
        let only = tools.filter(|t| !t.iter().any(|t| t == "*")).map(|t| {
            // `Bash(git *)` would allow less than all of `bash`, which cannot be said: nothing then.
            t.iter().filter(|t| !t.contains('(')).flat_map(|t| named(t)).collect()
        });
        Limits { only, never: never.iter().flat_map(|t| named(t.split('(').next().unwrap_or(""))).collect() }
    }

    pub fn permits(&self, tool: &str) -> bool {
        let hit = |list: &[String]| {
            list.iter().any(|p| match p.strip_suffix('*') {
                Some("") => tool.contains("__"),
                Some(start) => tool.starts_with(start),
                None => p == tool,
            })
        };
        self.only.as_deref().is_none_or(hit) && !hit(&self.never)
    }

    /// It names tools, and none of them is there to be had.
    fn nothing(&self) -> bool {
        self.only.as_ref().is_some_and(Vec::is_empty)
    }
}

fn named(name: &str) -> Vec<String> {
    let clean = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect::<String>();
    let name = name.trim();
    if let Some(rest) = name.strip_prefix("mcp__") {
        return vec![match rest.split_once("__") {
            _ if rest == "*" => "*".to_owned(),
            Some((server, "*")) => format!("{}__*", clean(server)),
            Some((server, tool)) => format!("{}__{}", clean(server), clean(tool)),
            None => format!("{}__*", clean(rest)),
        }];
    }
    let ours: &[&str] = match name.to_ascii_lowercase().as_str() {
        "read" => &["read"],
        "grep" | "glob" | "search" => &["search"],
        "edit" | "multiedit" => &["edit"],
        "write" => &["write"],
        "bash" => &["bash", "job"],
        "job" => &["job"],
        "webfetch" | "web_fetch" => &["web_fetch"],
        "websearch" => &["websearch"],
        "skill" => &["skill"],
        // A server's tool under Lumen's own name.
        _ if name.contains("__") => return vec![name.to_owned()],
        _ => &[],
    };
    ours.iter().map(|s| s.to_string()).collect()
}

/// `a, b(c, d)`: commas outside the brackets part the names.
fn list(values: &[String]) -> Vec<String> {
    let mut out = vec![];
    for v in values {
        let (mut depth, mut from) = (0, 0);
        for (i, c) in v.char_indices().chain([(v.len(), ',')]) {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                ',' if depth == 0 || i == v.len() => {
                    out.extend(Some(v[from..i].trim().to_owned()).filter(|s| !s.is_empty()));
                    from = i + 1;
                }
                _ => {}
            }
        }
    }
    out
}

fn active(lib: &Library) -> impl Iterator<Item = &LibItem> {
    lib.agents.iter().filter(|a| a.active)
}

pub fn find(lib: &Library, name: &str) -> Result<Kind, String> {
    let names = || active(lib).map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
    let a = active(lib).find(|a| a.name == name).ok_or_else(|| format!("There is no kind of agent {name}. There are: {}.", names()))?;
    let (f, body) = front(a.body.as_deref().unwrap_or(""));
    let tools = f.get("tools").map(|v| list(v));
    let never = f.get("disallowedTools").map(|v| list(v)).unwrap_or_default();
    let limits = Limits::new(tools.as_deref(), &never);
    if limits.nothing() {
        return Err(format!("The agent {name} names no tool that exists here."));
    }
    let model = f.get("model").and_then(|v| v.first()).cloned().unwrap_or_default();
    Ok(Kind { name: a.name.clone(), prompt: body.trim().to_owned(), model, limits })
}

/// The `agent` tool learns of the kinds only when there are any.
pub fn describe(tools: &mut [Value], lib: &Library) {
    let kinds: String = active(lib).map(|a| format!("\n- {}: {}", a.name, a.first)).collect();
    if kinds.is_empty() {
        return;
    }
    if let Some(t) = tools.iter_mut().find(|t| t["name"] == "agent") {
        t["parameters"]["properties"]["kind"] = json!({"type": "string", "description": format!("A kind of agent, when one fits the task:{kinds}")});
    }
}

/// The model a kind asks for: a full name, or `opus` and the like for the newest one the endpoint
/// offers, from the chat's provider if it has one. `None`: the chat's own.
pub fn model_for(models: &[Model], wanted: &str, current: &str) -> Option<String> {
    if wanted.is_empty() || wanted == "inherit" {
        return None;
    }
    if models.iter().any(|m| m.id == wanted) {
        return Some(wanted.to_owned());
    }
    let prefix = current.rsplit_once('/').map_or("", |x| x.0);
    let fits = models.iter().filter(|m| !m.hidden && m.id.contains(wanted));
    fits.max_by_key(|m| (m.id.rsplit_once('/').map_or("", |x| x.0) == prefix, m.id.clone())).map(|m| m.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_tools_only_takes_away() {
        let s = |v: &str| list(&[v.to_owned()]);
        let l = Limits::new(Some(&s("Read, Grep, Bash(git diff, log), mcp__notes__*, Agent(x)")), &[]);
        assert!(l.permits("read") && l.permits("search") && l.permits("notes__add_note"));
        assert!(!l.permits("bash") && !l.permits("write") && !l.permits("other__x") && !l.permits("skill"));
        let l = Limits::new(None, &s("Write, Bash(rm *), mcp__*"));
        assert!(l.permits("read") && l.permits("edit") && !l.permits("write") && !l.permits("bash") && !l.permits("job") && !l.permits("a__b"));
        assert!(Limits::new(Some(&s("Nonsense")), &[]).nothing() && !Limits::new(Some(&s("*")), &[]).nothing());
    }

    #[test]
    fn a_short_model_name_finds_the_newest_one() {
        let m = |id: &str| Model { id: id.into(), ..Default::default() };
        let models = [m("cc/claude-opus-5-5"), m("cc/claude-opus-5-6"), m("claude/claude-opus-5-6"), m("cc/claude-sonnet-5-6")];
        let f = |w: &str, c: &str| model_for(&models, w, c);
        assert_eq!(f("opus", "cc/claude-sonnet-5-6").as_deref(), Some("cc/claude-opus-5-6"));
        assert_eq!(f("cc/claude-opus-5-5", "x").as_deref(), Some("cc/claude-opus-5-5"));
        assert_eq!((f("inherit", "x"), f("haiku", "x"), f("", "x")), (None, None, None));
    }
}

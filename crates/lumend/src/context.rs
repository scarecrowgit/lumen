//! What the model sees: building the system prompt, and the account of it that the Context
//! panel shows. Both come from the same list, so the panel cannot disagree with the prompt.

use std::{collections::BTreeMap, fs, path::Path};

use lumen_proto::*;

use crate::{
    core::{Chat, Edit, State, name_of, rel},
    library::{Library, tokens},
    tools, trust,
};

/// Only what the tools do not say themselves.
const BASE: &str = "You are a coding agent. You work in the user's project folder, and paths are relative to it.
Commands run in a sandbox without network. When one needs it, set network: true and say why.
When a tool result says it waits for the user or is still running, end your turn: the answer comes as a new message.";

fn text_of(i: &LibItem) -> String {
    i.full.clone()
}

/// Instructions that always load, as path → text.
pub fn always(lib: &Library) -> BTreeMap<String, String> {
    let style = lib.style.clone();
    lib.items.iter().filter(|i| !i.skill && i.active && i.globs.is_empty()).map(|i| (i.path.clone(), text_of(i))).chain(style).collect()
}

/// The skills the model is told of.
fn skills(lib: &Library) -> impl Iterator<Item = &LibItem> {
    lib.items.iter().filter(|i| i.skill && i.active && !i.by_user_only)
}

fn skill_line(i: &LibItem) -> String {
    format!("- {}: {}\n", i.name, i.first)
}

pub fn system(lib: &Library, project: &str) -> String {
    let mut s = format!("{BASE}\n\nProject folder: {}\n", name_of(project));
    let texts = always(lib);
    for i in lib.items.iter().filter(|i| texts.contains_key(&i.path)) {
        s += &format!("\n<instructions from=\"{}\">\n{}\n</instructions>\n", paths::tilde(&i.path), texts[&i.path].trim());
    }
    if let Some((path, text)) = &lib.style {
        s += &format!("\n<instructions from=\"{}\">\n{text}\n</instructions>\n", paths::tilde(path));
    }
    if skills(lib).next().is_some() {
        s += "\nSkills. Open one with the skill tool when its description fits the task:\n";
        for i in skills(lib) {
            s += &skill_line(i);
        }
    }
    s
}

/// Instructions edited since the model last saw them, as a note for the next message.
pub fn news(old: &BTreeMap<String, String>, now: &BTreeMap<String, String>) -> Option<String> {
    let mut s = String::new();
    for (p, t) in now.iter().filter(|(p, t)| old.get(*p) != Some(t)) {
        s += &format!("<instructions from=\"{}\">\n{}\n</instructions>\n", paths::tilde(p), t.trim());
    }
    for p in old.keys().filter(|p| !now.contains_key(*p)) {
        s += &format!("The instructions from {} no longer apply.\n", paths::tilde(p));
    }
    (!s.is_empty()).then(|| format!("The user's instructions changed. Use these from now on:\n{s}"))
}

/// Rules with `paths` that a file brings in, not sent yet in this chat.
pub fn rules_for<'a>(lib: &'a Library, chat: &Chat, file: &str) -> Vec<(&'a LibItem, String)> {
    lib.items
        .iter()
        .filter(|i| !i.skill && i.active && !i.globs.is_empty() && automation::glob_any(&i.globs, file))
        .filter(|i| !chat.loaded.iter().any(|l| l.path == i.path))
        .map(|i| (i, text_of(i)))
        .collect()
}

/// The account of one turn. `chat` is `None` for a chat that has not started.
pub fn account(st: &State, lib: &Library, project: &str, chat: Option<&Chat>) -> CtxSnapshot {
    let item = |name: String, tokens: u32, why: &str, path: &str| CtxItem { name, tokens, why: why.into(), path: path.into() };
    let short = |i: &LibItem| if i.place == Place::Personal { paths::tilde(&i.path) } else { rel(project, Path::new(&i.path)) };
    let loaded = |p: &str| chat.and_then(|c| c.loaded.iter().find(|l| l.path == p));
    let now = always(lib);

    let mut inst = vec![item("Base prompt".into(), tokens(BASE), "Always", "")];
    let mut not = vec![];
    for i in lib.items.iter().filter(|i| !i.skill) {
        if let Some(t) = now.get(&i.path) {
            let changed = chat.is_some_and(|c| c.jcode != "" && c.sent.get(&i.path).is_some_and(|s| s != t));
            let why = if changed { "Changed. Sent with your next message." } else { "Always" };
            inst.push(item(short(i), tokens(t), why, &i.path));
        } else if let Some(l) = loaded(&i.path) {
            inst.push(item(short(i), l.tokens, &l.why, &i.path));
        } else {
            let why = if !i.error.is_empty() { "This file can't be read" } else if !i.on { "Turned off" } else { "Paths didn't match" };
            not.push(item(short(i), i.tokens, why, &i.path));
        }
    }
    if let Some((path, text)) = &lib.style {
        let changed = chat.is_some_and(|c| !c.jcode.is_empty() && c.sent.get(path) != Some(text));
        let why = if changed { "Changed. Sent with your next message." } else { "Output style" };
        inst.push(item(paths::tilde(path), tokens(text), why, path));
    }
    let count = skills(lib).count();
    let mut sk: Vec<CtxItem> = lib
        .items
        .iter()
        .filter(|i| i.skill)
        .filter_map(|i| loaded(&i.path).map(|l| item(i.name.clone(), l.tokens, &l.why, &i.path)))
        .collect();
    let full = sk.len();
    if count > 0 {
        sk.push(item(format!("{count} descriptions"), skills(lib).map(|i| tokens(&skill_line(i))).sum(), "Always", ""));
    }
    for i in lib.items.iter().filter(|i| i.skill && !i.active) {
        not.push(item(i.name.clone(), i.tokens, if !i.on { "Turned off" } else { "Another skill has this name" }, &i.path));
    }
    for (p, why) in &lib.skipped {
        not.push(item(rel(project, p), 0, why, &p.display().to_string()));
    }

    let mut own = tools::definitions(true);
    crate::agents::describe(&mut own, lib);
    if chat.map_or(st.set.default_mode, |c| c.mode) == Mode::Plan {
        own.push(tools::plan_tool());
    }
    let own_size: u32 = own.iter().map(|t| tokens(&t.to_string())).sum();
    let mut tl = vec![item(format!("{} built-in tools", own.len() + 2), own_size + 900, "Always", "")];
    let mut from_mcp = 0;
    for s in &lib.servers {
        let slot = st.servers.get(&(project.to_owned(), s.name.clone()));
        match slot.and_then(|x| x.server.as_ref()) {
            Some(x) => {
                from_mcp += x.tools.len();
                let size = x.tools.iter().map(|t| tokens(&t.schema.to_string()) + tokens(&t.about)).sum();
                tl.push(item(format!("{}, {} tools", s.name, x.tools.len()), size, "Always", &s.from.display().to_string()));
            }
            None => {
                let why = if st.set.off.contains(&format!("server:{}", s.name)) {
                    "Turned off"
                } else if !s.trusted {
                    "This folder is not trusted"
                } else if slot.is_some_and(|x| x.state == "Stopped") {
                    "The server stopped"
                } else {
                    "Starts with the first message"
                };
                not.push(item(s.name.clone(), 0, why, &s.from.display().to_string()));
            }
        }
    }

    let files: Vec<CtxItem> =
        chat.map(|c| c.files.iter().map(|f| item(f.name.clone(), f.tokens, &f.why, &f.path)).collect()).unwrap_or_default();
    let mut talk = vec![];
    let mut messages = 0;
    if let Some(c) = chat {
        let (mut mine, mut said, mut out) = ((0, 0), (0, 0), (0, 0));
        for i in &c.items {
            let (slot, text) = match i {
                Item::User { text, .. } => (&mut mine, text.as_str()),
                Item::Text { text } | Item::Plan { text } | Item::Question { text, .. } => (&mut said, text.as_str()),
                Item::Tool { verb, detail: Detail::Text { text }, .. } if verb != "Read" => (&mut out, text.as_str()),
                _ => continue,
            };
            *slot = (slot.0 + 1, slot.1 + tokens(text));
        }
        messages = mine.0 + said.0 + out.0;
        for (name, (n, t), why) in [("Command output", out, "Results of tools"), ("Agent replies", said, "Always"), ("Your messages", mine, "Always")] {
            if n > 0 {
                talk.push(item(format!("{name}, {n}"), t, why, ""));
            }
        }
    }
    let plural = |n: usize, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
    let part = |name: &str, sub: String, items: Vec<CtxItem>| CtxPart { name: name.into(), sub, tokens: items.iter().map(|i| i.tokens).sum(), items };
    let n_inst = inst.len() - 1;
    let mut parts = vec![
        part("Instructions", if n_inst == 0 { "Only the base prompt".into() } else { plural(n_inst, "file") }, inst),
        part("Skills", match (count, full) { (0, _) => "None".into(), (n, 0) => plural(n, "description"), (n, f) => format!("{}, {f} loaded in full", plural(n, "description")) }, sk),
        part("Tools", if from_mcp > 0 { format!("{} built-in, {from_mcp} from MCP", own.len() + 2) } else { format!("{} built-in", own.len() + 2) }, tl),
        part("Files", if files.is_empty() { "None yet".into() } else { plural(files.len(), "file") }, files),
        part("Conversation", if messages == 0 { "Nothing yet".into() } else { plural(messages, "message") }, talk),
    ];
    let sum: u32 = parts.iter().map(|p| p.tokens).sum();
    let usage = chat.and_then(|c| c.live.usage);
    let model = chat.map(|c| &c.model).filter(|m| !m.is_empty()).unwrap_or(&st.conn.model);
    let fits = st.model(model).map(|m| m.context).filter(|n| *n > 0).unwrap_or(200_000);
    let (total, window) = usage.unwrap_or((sum, fits));
    if total > sum && usage.is_some() {
        // The provider counts more than the pieces add up to: calls, wrappers, its own estimate.
        let rest = total - sum;
        parts[4].tokens += rest;
        parts[4].items.push(item("Everything else".into(), rest, "Tool calls and formatting", ""));
    }
    CtxSnapshot {
        label: chat.map(|c| c.turn_label.clone()).unwrap_or_default(),
        total: total.max(if usage.is_some() { 0 } else { sum }),
        window,
        counted: usage.is_some(),
        parts,
        not_loaded: not,
    }
}

fn changes(project: &str, edits: &[Edit], turn: u32) -> Vec<FileChange> {
    let mut out: Vec<FileChange> = vec![];
    let mut seen = vec![];
    for e in edits {
        if seen.contains(&&e.path) {
            continue;
        }
        seen.push(&e.path);
        let last = edits.iter().rfind(|x| x.path == e.path).unwrap_or(e);
        let diff = trust::diff(e.before.as_deref().unwrap_or(""), &last.after, 2);
        if diff.is_empty() {
            continue;
        }
        let (added, removed) = trust::count(&diff);
        out.push(FileChange {
            path: rel(project, &e.path),
            added,
            removed,
            diff,
            foreign: fs::read_to_string(&e.path).ok().as_deref() != Some(&last.after),
            this_turn: last.turn == turn,
        });
    }
    out
}

fn guards(st: &State, project: &str) -> Vec<(String, String, String)> {
    let Some(k) = st.projects.get(project) else { return vec![] };
    let mut v = crate::library::guards_off(&k.lib);
    if k.trust == Trust::Changed {
        // These do guard: they block everything they match until the change is reviewed.
        v.retain(|(_, p, _)| !p.starts_with(project));
    }
    v
}

pub fn view(st: &State, c: &Chat) -> SessionView {
    let mut context = c.context.clone();
    let lib = st.projects.get(&c.project).map(|k| &k.lib);
    if let Some(lib) = lib {
        // The newest entry is always the present state, so an edited file shows up at once.
        let now = account(st, lib, &c.project, Some(c));
        match context.first_mut() {
            Some(f) if f.label == now.label => *f = now,
            _ => context.insert(0, now),
        }
    }
    SessionView {
        id: c.id.clone(),
        title: c.title.clone(),
        project: c.project.clone(),
        mode: c.mode,
        model: if c.model.is_empty() { st.conn.model.clone() } else { c.model.clone() },
        effort: c.effort.clone(),
        status: c.status,
        items: c.items.clone(),
        queue: c.queue.clone(),
        context,
        compacting: c.live.compacting,
        changes: changes(&c.project, &c.edits, c.turn),
        edited: c.edits.iter().map(|e| (rel(&c.project, &e.path), e.turn)).collect(),
        rewound: c.past.as_ref().map(|p| p.note.clone()).unwrap_or_default(),
        guards_off: guards(st, &c.project),
        side: st.sides.get(&c.id).cloned(),
        goal: c.goal.clone(),
        repeat: c.repeat.clone(),
        usage: c.spent.clone(),
        suggestion: c.live.suggestion.clone(),
    }
}

/// The new-chat screen: nothing sent yet, but the Context panel already tells what will be.
pub fn fresh(st: &State, project: &str) -> SessionView {
    let lib = &st.projects[project].lib;
    SessionView {
        title: "New chat".into(),
        project: project.into(),
        mode: st.set.default_mode,
        model: st.conn.model.clone(),
        effort: st.conn.effort.clone(),
        context: vec![account(st, lib, project, None)],
        guards_off: guards(st, project),
        side: st.sides.get(project).cloned(),
        ..Default::default()
    }
}

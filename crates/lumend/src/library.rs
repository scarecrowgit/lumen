//! Instructions, skills, automations, extensions and MCP servers, read from their files.
//!
//! [`load`] reads everything for one project. It is cheap enough to run on a timer: that is
//! how an edit in another program shows up in the window.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use lumen_proto::{
    AutoView, ExtPart, ExtView, LibItem, Place, Runnable, Style,
    automation::{Automation, When, glob_any},
    paths,
};

use crate::settings::Settings;

/// Rough but steady: four bytes a token for English, about right for code.
pub fn tokens(text: &str) -> u32 {
    text.len().div_ceil(4) as u32
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServerDef {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub network: bool,
    /// Over HTTP instead of a command.
    pub url: String,
    pub headers: BTreeMap<String, String>,
    /// Why it cannot be started at all.
    pub problem: String,
    pub from: PathBuf,
    /// Runs only when the folder (or extension) it came from is trusted.
    pub trusted: bool,
}

impl ServerDef {
    /// What it is, for the user: the command, or the address and the variables that go to it.
    pub fn line(&self) -> String {
        if self.url.is_empty() {
            return format!("{} {}", self.command, self.args.join(" ")).trim().to_owned();
        }
        let mut names: Vec<&str> = vec![];
        for v in self.headers.values().chain([&self.url]) {
            names.extend(v.split("${").skip(1).filter_map(|p| p.split(['}', ':']).next()));
        }
        names.sort();
        names.dedup();
        let sends = if names.is_empty() { String::new() } else { format!("  (sends {})", names.iter().map(|n| format!("${n}")).collect::<Vec<_>>().join(", ")) };
        format!("{}{sends}", self.url)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    pub items: Vec<LibItem>,
    pub autos: Vec<AutoView>,
    pub extensions: Vec<ExtView>,
    pub servers: Vec<ServerDef>,
    pub styles: Vec<Style>,
    /// The chosen style: (path, text). It goes wherever an instruction that always loads goes.
    pub style: Option<(String, String)>,
    /// Kinds of helpers for the `agent` tool. Not among `items`: they are never instructions.
    pub agents: Vec<LibItem>,
    /// Files that were found but not loaded: (path, why).
    pub skipped: Vec<(PathBuf, String)>,
    /// `mcp.json` files with an error, and the error.
    pub broken: Vec<(PathBuf, String)>,
}

/// Front matter: `key: value`, `key: [a, b]`, and `key:` followed by `- a` lines.
pub fn front(text: &str) -> (BTreeMap<String, Vec<String>>, &str) {
    let mut out = BTreeMap::new();
    let Some(rest) = text.strip_prefix("---\n") else { return (out, text) };
    let Some(end) = rest.find("\n---") else { return (out, text) };
    let body = rest[end + 4..].trim_start_matches('\n');
    let clean = |s: &str| s.trim().trim_matches(['"', '\'']).to_owned();
    let mut last = String::new();
    for l in rest[..end].lines() {
        if let Some(v) = l.trim_start().strip_prefix("- ")
            && !last.is_empty()
        {
            out.entry(last.clone()).or_insert_with(Vec::new).push(clean(v));
        } else if let Some((k, v)) = l.split_once(':')
            && !l.starts_with([' ', '\t'])
        {
            last = k.trim().to_owned();
            let v = v.trim();
            let list = match v.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
                Some(v) => v.split(',').map(clean).filter(|s| !s.is_empty()).collect(),
                None if v.is_empty() || v == "|" || v == ">" => vec![],
                None => vec![clean(v)],
            };
            out.insert(last.clone(), list);
        } else if l.starts_with([' ', '\t']) && !last.is_empty() {
            // A folded value: `description: >` and indented lines.
            let e = out.entry(last.clone()).or_insert_with(Vec::new);
            match e.first_mut() {
                Some(s) => {
                    s.push(' ');
                    s.push_str(l.trim());
                }
                None => e.push(clean(l)),
            }
        }
    }
    (out, body)
}

/// One value of the front matter as it is written: `[file] [format]` is not a list.
fn raw(text: &str, key: &str) -> String {
    let head = text.strip_prefix("---\n").and_then(|r| r.split_once("\n---")).map_or("", |x| x.0);
    let line = head.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':'));
    let v = line.unwrap_or("").trim();
    v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\''))).unwrap_or(v).to_owned()
}

fn first_line(body: &str) -> String {
    body.lines().map(|l| l.trim_start_matches(['#', '-', '*', ' '])).find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(140).collect()
}

/// Read a file of instructions. `fence` is the project for files that come from it: neither a
/// link nor an `@` line there may bring in something from outside, such as a key.
fn read_fenced(p: &Path, fence: Option<&Path>) -> std::io::Result<String> {
    let real = fs::canonicalize(p)?;
    let secret = |p: &Path| p.file_name().is_some_and(|n| crate::policy::is_secret(&n.to_string_lossy()));
    let out = fence.is_some_and(|f| fs::canonicalize(f).map(|f| !real.starts_with(f)).unwrap_or(true));
    if out || secret(&real) || secret(p) {
        return Err(std::io::Error::other(if out { "It leads outside the project folder" } else { "It looks like a file with keys" }));
    }
    fs::read_to_string(real)
}

/// `@file` inside instructions brings the file in, a few levels deep: on a line of its own it
/// stands for the file, inside a sentence the file follows the line. HTML comments on lines of
/// their own are notes for people and are left out. Neither happens inside code.
fn expand(text: &str, dir: &Path, depth: usize, fence: Option<&Path>) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut code, mut comment, mut at) = (false, false, 0);
    let bring = |name: &str| {
        let p = if name.starts_with("~/") { paths::untilde(name) } else { dir.join(name) };
        let t = read_fenced(&p, fence).ok()?;
        Some(expand(&t, p.parent().unwrap_or(dir), depth - 1, fence) + "\n")
    };
    for whole in text.split_inclusive('\n') {
        at += whole.len();
        let mut line = whole;
        if comment {
            let Some(i) = line.find("-->") else { continue };
            (comment, line) = (false, &line[i + 3..]);
            if line.trim().is_empty() {
                continue;
            }
        }
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            code = !code;
        } else if !code && let Some(t) = t.strip_prefix("<!--") {
            match t.find("-->") {
                Some(i) if t[i + 3..].trim().is_empty() => continue,
                Some(i) => line = &t[i + 3..],
                // Left open for good, it is not a comment.
                None if text[at..].contains("-->") => {
                    comment = true;
                    continue;
                }
                None => {}
            }
        } else if !code && depth > 0 {
            if let Some(name) = line.trim().strip_prefix('@').filter(|n| !n.is_empty() && !n.contains(char::is_whitespace))
                && let Some(t) = bring(name)
            {
                out += &t;
                continue;
            }
            out += line;
            for name in mentioned(line) {
                if let Some(t) = bring(&name) {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out += &t;
                }
            }
            continue;
        }
        out += line;
    }
    out
}

/// The `@names` within a sentence; `\ ` is a space in a name, and backticks keep it as text.
fn mentioned(line: &str) -> Vec<String> {
    let line = line.replace("\\ ", "\u{1}");
    let plain = line.split('`').step_by(2);
    let words = plain.flat_map(str::split_whitespace).filter_map(|w| w.strip_prefix('@'));
    words.map(|w| w.trim_end_matches(['.', ',', ';', ':', ')', '!', '?']).replace('\u{1}', " ")).filter(|w| !w.is_empty()).collect()
}

fn sorted(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    v.sort();
    v
}

/// `*.md` below `dir`, as (file, "sub:name").
fn md_tree(dir: &Path, under: &str, depth: usize, out: &mut Vec<(PathBuf, String)>) {
    for p in sorted(dir) {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if p.is_dir() {
            if depth > 0 && !p.is_symlink() {
                md_tree(&p, &format!("{under}{name}:"), depth - 1, out);
            }
        } else if let Some(n) = name.strip_suffix(".md") {
            out.push((p, format!("{under}{n}")));
        }
    }
}

fn with_ext(dir: &Path, ext: &str) -> Vec<PathBuf> {
    sorted(dir).into_iter().filter(|p| p.extension().is_some_and(|e| e == ext)).collect()
}

struct Loader<'a> {
    set: &'a Settings,
    used: &'a BTreeMap<String, u64>,
    project: Option<PathBuf>,
    lib: Library,
}

impl Loader<'_> {
    /// Files from the project are fenced in, the user's own are not.
    fn fence(&self, p: &Path) -> Option<PathBuf> {
        self.project.clone().filter(|d| p.starts_with(d))
    }

    fn on(&self, key: &str) -> bool {
        !self.set.off.contains(key)
    }

    fn instruction(&mut self, path: &Path, place: Place, prefix: &str, scope: Option<String>, enabled: bool) {
        let key = path.display().to_string();
        let mut it = LibItem {
            place,
            name: format!("{prefix}{}", path.file_name().unwrap_or_default().to_string_lossy()),
            path: key.clone(),
            on: enabled && self.on(&key),
            last_used_ms: self.used.get(&key).copied().unwrap_or(0),
            ..Default::default()
        };
        if !prefix.is_empty() {
            it.name = it.name.trim_end_matches(".md").to_owned();
        }
        let fence = self.fence(path);
        match read_fenced(path, fence.as_deref()) {
            Ok(text) => {
                let (f, body) = front(&text);
                it.globs = f.get("paths").cloned().unwrap_or_default();
                it.globs.extend(scope);
                it.full = expand(body, path.parent().unwrap(), 4, fence.as_deref());
                it.first = first_line(&it.full);
                it.tokens = tokens(&it.full);
                it.active = it.on;
                if it.globs.is_empty() && text.lines().count() > 200 {
                    it.note = "Over 200 lines, sent with every request.".into();
                }
                it.body = Some(text);
            }
            Err(e) => {
                it.note = "This file can't be read.".into();
                it.error = e.to_string();
            }
        }
        self.lib.items.push(it);
    }

    /// The files of one folder. `AGENTS.md` wins over `CLAUDE.md` and `.claude/CLAUDE.md`, and they
    /// are reported; `CLAUDE.local.md`, the user's own notes, comes after either.
    fn agents(&mut self, dir: &Path, place: Place, scope: Option<String>) {
        let a = dir.join("AGENTS.md");
        // The personal folder is Lumen's own: nothing of Claude Code's is looked for in it.
        let mut others: Vec<PathBuf> = match place {
            Place::Project => vec![dir.join("CLAUDE.md"), dir.join(".claude/CLAUDE.md")],
            _ => vec![],
        };
        others.retain(|c| c.exists() && fs::canonicalize(c).ok() != fs::canonicalize(&a).ok());
        if a.exists() {
            self.instruction(&a, place, "", scope.clone(), true);
            for c in others {
                let name = c.strip_prefix(dir).unwrap_or(&c).display().to_string();
                self.lib.skipped.push((c, format!("{name} skipped, AGENTS.md is used here")));
            }
        } else {
            for c in others {
                self.instruction(&c, place, "", scope.clone(), true);
            }
        }
        let local = dir.join("CLAUDE.local.md");
        if place == Place::Project && local.exists() {
            self.instruction(&local, place, "", scope, true);
        }
    }

    fn skills(&mut self, dir: &Path, place: Place, prefix: &str, enabled: bool) {
        for d in sorted(dir) {
            let path = d.join("SKILL.md");
            if !path.exists() {
                continue;
            }
            let name = format!("{prefix}{}", d.file_name().unwrap_or_default().to_string_lossy());
            self.skill(path, place, prefix, name, false, enabled);
        }
    }

    /// The older form of a skill: one file, called only by the user. `sub/x.md` is `/sub:x`.
    fn commands(&mut self, dir: &Path, place: Place, prefix: &str, enabled: bool) {
        let mut files = vec![];
        md_tree(dir, "", 3, &mut files);
        for (path, name) in files {
            self.skill(path, place, prefix, format!("{prefix}{name}"), true, enabled);
        }
    }

    fn skill(&mut self, path: PathBuf, place: Place, prefix: &str, name: String, command: bool, enabled: bool) {
        let key = path.display().to_string();
        let mut it = LibItem {
            place,
            skill: true,
            command,
            by_user_only: command,
            path: key.clone(),
            on: enabled && self.on(&key),
            last_used_ms: self.used.get(&key).copied().unwrap_or(0),
            ..Default::default()
        };
        match read_fenced(&path, self.fence(&path).as_deref()) {
            Ok(text) => {
                let (f, body) = front(&text);
                let one = |k: &str| f.get(k).and_then(|v| v.first()).cloned();
                it.name = match one("name").filter(|_| !command) {
                    Some(n) => format!("{prefix}{n}"),
                    None => name,
                };
                it.first = one("description").unwrap_or_else(|| first_line(body));
                it.hint = raw(&text, "argument-hint");
                it.by_user_only |= one("disable-model-invocation").is_some_and(|v| v == "true");
                it.by_model_only = one("user-invocable").is_some_and(|v| v == "false");
                it.tokens = tokens(body);
                it.active = it.on;
                it.body = Some(text);
            }
            Err(e) => {
                it.name = name;
                it.note = "This file can't be read.".into();
                it.error = e.to_string();
            }
        }
        // The first folder in the search order wins; the rest stay visible with a note.
        if let Some(win) = self.lib.items.iter_mut().find(|x| x.skill && x.name == it.name) {
            let whose = |p| if p == Place::Personal { "a personal skill" } else { "a project skill" };
            win.note = format!("Same name as {}. This one is used.", whose(it.place));
            it.active = false;
            it.note = format!("Not used here. {} has this name.", if win.place == Place::Personal { "A personal skill" } else { "A project skill" });
        }
        self.lib.items.push(it);
    }

    fn styles_in(&mut self, dir: &Path) {
        for path in with_ext(dir, "md") {
            let Ok(text) = read_fenced(&path, self.fence(&path).as_deref()) else {
                self.lib.skipped.push((path, "This file can't be read".into()));
                continue;
            };
            let (f, body) = front(&text);
            let one = |k: &str| f.get(k).and_then(|v| v.first()).cloned();
            let name = one("name").unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
            // The project's own wins over the personal one of the same name.
            if self.lib.styles.iter().any(|s| s.name == name) {
                continue;
            }
            let path = path.display().to_string();
            if name == self.set.style {
                self.lib.style = Some((path.clone(), body.trim().to_owned()));
            }
            self.lib.styles.push(Style { name, about: one("description").unwrap_or_else(|| first_line(body)), path });
        }
    }

    fn agents_in(&mut self, dir: &Path, place: Place, prefix: &str, enabled: bool) {
        let mut files = vec![];
        md_tree(dir, "", 3, &mut files);
        for (path, _) in files {
            let key = path.display().to_string();
            let file = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let mut it = LibItem {
                place,
                agent: true,
                path: key.clone(),
                on: enabled && self.on(&key),
                last_used_ms: self.used.get(&key).copied().unwrap_or(0),
                ..Default::default()
            };
            match read_fenced(&path, self.fence(&path).as_deref()) {
                Ok(text) => {
                    let (f, body) = front(&text);
                    let one = |k: &str| f.get(k).and_then(|v| v.first()).cloned();
                    it.name = format!("{prefix}{}", one("name").unwrap_or(file));
                    it.first = one("description").unwrap_or_else(|| first_line(body));
                    it.tokens = tokens(body);
                    it.active = it.on;
                    it.body = Some(text);
                }
                Err(e) => {
                    it.name = format!("{prefix}{file}");
                    it.note = "This file can't be read.".into();
                    it.error = e.to_string();
                }
            }
            // As with skills, the first folder wins.
            if let Some(win) = self.lib.agents.iter_mut().find(|x| x.name == it.name) {
                win.note = "Another agent has this name. This one is used.".into();
                it.active = false;
                it.note = "Not used here. Another agent has this name.".into();
            }
            self.lib.agents.push(it);
        }
    }

    fn automations(&mut self, dir: &Path, place: Place, trusted: bool) {
        for path in with_ext(dir, "toml") {
            let text = fs::read_to_string(&path).unwrap_or_default();
            let parsed = Automation::parse(&text);
            let mut v = AutoView {
                path: path.display().to_string(),
                place,
                enabled: parsed.as_ref().is_ok_and(|a| a.enabled),
                trusted,
                good: if parsed.is_ok() { text.clone() } else { String::new() },
                text,
                ..Default::default()
            };
            if let Ok(a) = &parsed {
                v.missing_script = a
                    .steps
                    .iter()
                    .filter_map(|s| script_of(&path, &s.run))
                    .find(|p| !p.exists())
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
            }
            self.lib.autos.push(v);
        }
    }

    fn servers(&mut self, file: &Path, prefix: &str, trusted: bool) {
        let Ok(text) = fs::read_to_string(file) else { return };
        let v = match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(v) => v,
            Err(e) => {
                self.lib.skipped.push((file.to_owned(), "This file has an error in its JSON".into()));
                self.lib.broken.push((file.to_owned(), format!("Its servers are off until this is fixed: {e}")));
                return;
            }
        };
        for (name, s) in v["mcpServers"].as_object().into_iter().flatten() {
            let name = format!("{prefix}{name}");
            if self.lib.servers.iter().any(|x| x.name == name) {
                continue;
            }
            let text = |k: &str| s[k].as_str().unwrap_or("").to_owned();
            let map = |k: &str| s[k].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect();
            let (url, kind) = (text("url"), text("type"));
            let problem = match kind.as_str() {
                "http" | "streamable-http" if !url.is_empty() => "",
                "" | "stdio" if url.is_empty() => "",
                "" => "It has a \"url\" but no \"type\": add \"type\": \"http\".",
                "http" | "streamable-http" => "It has no \"url\".",
                _ => "Only servers over stdio and http are supported.",
            };
            let http = !url.is_empty() && problem.is_empty();
            self.lib.servers.push(ServerDef {
                name,
                command: if http { String::new() } else { text("command") },
                args: s["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(str::to_owned)).collect(),
                env: map("env"),
                // Talking to a server over HTTP is the network.
                network: http || s["network"].as_bool().unwrap_or(false),
                url,
                headers: map("headers"),
                problem: problem.into(),
                from: file.to_owned(),
                trusted,
            });
        }
    }

    fn extension(&mut self, dir: &Path, place: Place, folder_trusted: bool) {
        let manifest = dir.join("extension.toml");
        let Ok(text) = fs::read_to_string(&manifest) else { return };
        let key = dir.display().to_string();
        let folder = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut v = ExtView { name: folder, path: key.clone(), place, ..Default::default() };
        let doc = match text.parse::<toml_edit::DocumentMut>() {
            Ok(d) => d,
            Err(e) => {
                let line = e.span().map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1).unwrap_or(1);
                v.about = "Lumen can't read its description yet.".into();
                v.adds = "Unknown".into();
                v.error = Some((line, e.message().lines().next().unwrap_or("").to_owned(), text));
                self.lib.extensions.push(v);
                return;
            }
        };
        let s = |k: &str| doc.get(k).and_then(|i| i.as_str()).unwrap_or("").to_owned();
        if !s("name").is_empty() {
            v.name = s("name");
        }
        (v.about, v.version) = (s("description"), s("version"));
        for (k, f) in doc.get("settings").and_then(|t| t.as_table_like()).into_iter().flat_map(|t| t.iter()) {
            let g = |n: &str| f.get(n).and_then(|i| i.as_str()).unwrap_or("").to_owned();
            let saved = self.set.values.get(&key).and_then(|m| m.get(k)).cloned();
            v.fields.push((k.to_owned(), if g("title").is_empty() { k.to_owned() } else { g("title") }, g("help"), saved.unwrap_or(g("default"))));
        }
        let files = runnable_files(dir);
        let approved = crate::trust::read(dir);
        v.approved = files.is_empty() || approved.as_ref() == Some(&files);
        if let (Some(old), false) = (&approved, v.approved) {
            v.changed = crate::trust::changes(old, &files);
        }
        v.on = self.set.extensions.contains(&key) && v.approved;
        // An extension inside a project comes with the project's files: it needs both.
        let live = v.on && folder_trusted;
        let part = |l: &Self, name: String, about: String, kind: &str, k: String| ExtPart { name, about, kind: kind.into(), on: v.on && l.on(&k), key: k };
        let mut parts = vec![];
        let from = (self.lib.items.len(), self.lib.autos.len(), self.lib.servers.len());
        let prefix = format!("{}:", v.name);
        for p in with_ext(&dir.join("rules"), "md") {
            self.instruction(&p, Place::Extension, &prefix, None, v.on);
        }
        self.skills(&dir.join("skills"), Place::Extension, &prefix, v.on);
        self.commands(&dir.join("commands"), Place::Extension, &prefix, v.on);
        let agents_from = self.lib.agents.len();
        self.agents_in(&dir.join("agents"), Place::Extension, &prefix, v.on);
        self.automations(&dir.join("automations"), Place::Extension, live);
        self.servers(&dir.join("mcp.json"), &prefix, live);
        for i in &self.lib.items[from.0..] {
            let kind = if i.command { "Command" } else if i.skill { "Skill" } else { "Instruction" };
            parts.push(part(self, i.name.trim_start_matches(&prefix).into(), i.first.clone(), kind, i.path.clone()));
        }
        for a in &self.lib.agents[agents_from..] {
            parts.push(part(self, a.name.trim_start_matches(&prefix).into(), a.first.clone(), "Agent", a.path.clone()));
        }
        for a in &self.lib.autos[from.1..] {
            if let Ok(p) = Automation::parse(&a.text) {
                parts.push(ExtPart { name: p.name.clone(), about: p.when_text(), kind: "Automation".into(), on: v.on && p.enabled, key: a.path.clone() });
                for st in p.steps.iter().filter(|s| s.kind == "shell") {
                    v.access.push((st.run.clone(), format!("Runs: {}", p.when_text().to_lowercase())));
                }
            }
        }
        for s in &self.lib.servers[from.2..] {
            let short = s.name.trim_start_matches(&prefix).to_owned();
            parts.push(part(self, short.clone(), "Tools for the agent".into(), "MCP server", format!("server:{}", s.name)));
            v.access.push((s.line(), format!("MCP server {short}{}", if s.network { ", with network" } else { "" })));
        }
        let count = |k: &str, one: &str, many: &str| match parts.iter().filter(|p| p.kind == k).count() {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {many}")),
        };
        v.adds = [
            count("Instruction", "instruction", "instructions"),
            count("Skill", "skill", "skills"),
            count("Command", "command", "commands"),
            count("Agent", "agent", "agents"),
            count("Automation", "automation", "automations"),
            count("MCP server", "server", "servers"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        if v.adds.is_empty() {
            v.adds = "Nothing yet".into();
        }
        v.parts = parts;
        self.lib.extensions.push(v);
    }
}

/// The script a step runs, when it is a file next to the automation (`./check.sh --flag`).
pub fn script_of(automation: &Path, run: &str) -> Option<PathBuf> {
    let first = run.split_whitespace().next()?.strip_prefix("./")?;
    Some(automation.parent()?.join(first))
}

/// The text of a file for the trust record. Anything that is not clean text goes in as a hash
/// of its bytes, so no change can look like no change.
fn print_of(p: &Path) -> String {
    match fs::read(p) {
        Ok(b) => String::from_utf8(b).unwrap_or_else(|e| {
            use sha2::Digest;
            let b = e.into_bytes();
            format!("binary, {} bytes, sha256 {:x}\n", b.len(), sha2::Sha256::digest(&b))
        }),
        Err(e) => format!("unreadable: {e}\n"),
    }
}

fn walk(dir: &Path, base: &Path, out: &mut BTreeMap<String, String>, depth: usize) {
    for p in sorted(dir) {
        if p.is_dir() {
            if depth > 0 {
                walk(&p, base, out, depth - 1);
            }
        } else {
            let rel = p.strip_prefix(base).unwrap_or(&p).display().to_string();
            out.insert(rel, print_of(&p));
        }
    }
}
/// Files of a folder that can run something, with their text. This is what trust is tied to.
pub fn runnable_files(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    walk(&dir.join("automations"), dir, &mut out, 4);
    for f in ["mcp.json", "extension.toml"] {
        if let Ok(t) = fs::read_to_string(dir.join(f)) {
            out.insert(f.into(), t);
        }
    }
    // Code an extension ships (a server, helper scripts) can sit anywhere in its folder.
    if dir.join("extension.toml").exists() {
        walk(dir, dir, &mut out, 4);
        out.retain(|k, t| !(k.ends_with(".md") && (k.starts_with("rules/") || k.starts_with("skills/") || k.starts_with("commands/") || k.starts_with("agents/")) && crate::invoke::commands_in(t).is_empty()));
        let harmless = out.len() == 1;
        if harmless {
            out.clear();
        }
    }
    out
}

/// Skill and command files of a project with !`command` lines, as (file, is a skill).
fn injecting(project: &Path) -> Vec<(PathBuf, bool)> {
    let mut out = vec![];
    for d in [".lumen", ".claude"] {
        out.extend(sorted(&project.join(d).join("skills")).into_iter().map(|p| (p.join("SKILL.md"), true)));
        let mut md = vec![];
        md_tree(&project.join(d).join("commands"), "", 3, &mut md);
        out.extend(md.into_iter().map(|(p, _)| (p, false)));
    }
    out.retain(|(p, _)| read_fenced(p, Some(project)).is_ok_and(|t| !crate::invoke::commands_in(&t).is_empty()));
    out
}

/// The same for a whole project: `.lumen/` and `.mcp.json`.
pub fn project_files(project: &Path) -> BTreeMap<String, String> {
    let l = project.join(".lumen");
    let mut out: BTreeMap<String, String> = runnable_files(&l).into_iter().map(|(k, v)| (format!(".lumen/{k}"), v)).collect();
    for e in sorted(&l.join("extensions")) {
        let name = e.file_name().unwrap_or_default().to_string_lossy().into_owned();
        out.extend(runnable_files(&e).into_iter().map(|(k, v)| (format!(".lumen/extensions/{name}/{k}"), v)));
    }
    if let Ok(t) = fs::read_to_string(project.join(".mcp.json")) {
        out.insert(".mcp.json".into(), t);
    }
    // Code of the project's own MCP servers.
    for f in [l.join("mcp.json"), project.join(".mcp.json")] {
        let v: serde_json::Value = fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        for s in v["mcpServers"].as_object().into_iter().flat_map(|m| m.values()) {
            for a in s["args"].as_array().into_iter().flatten().chain([&s["command"]]) {
                named(f.parent().unwrap(), a.as_str().unwrap_or(""), project, &mut out);
            }
        }
    }
    // Skills and commands that run a command when they are called, with the files beside them.
    for (file, skill) in injecting(project) {
        let mut add = |p: &Path| {
            let rel = p.strip_prefix(project).unwrap_or(p).display().to_string();
            out.insert(rel, print_of(p));
        };
        add(&file);
        if skill {
            let dir = file.parent().unwrap_or(project);
            let mut beside = BTreeMap::new();
            walk(dir, project, &mut beside, 3);
            out.extend(beside);
        }
        let dir = file.parent().unwrap_or(project).display().to_string();
        for (_, line) in crate::invoke::commands_in(&fs::read_to_string(&file).unwrap_or_default()) {
            for w in line.replace("${CLAUDE_PROJECT_DIR}", ".").replace("${CLAUDE_SKILL_DIR}", &dir).split_whitespace() {
                named(project, w, project, &mut out);
            }
        }
    }
    // Scripts an automation runs from elsewhere in the project (`scripts/check.sh`).
    for a in with_ext(&l.join("automations"), "toml") {
        let Ok(p) = Automation::parse(&fs::read_to_string(&a).unwrap_or_default()) else { continue };
        for w in p.steps.iter().filter(|s| s.kind == "shell").flat_map(|s| s.run.split_whitespace()) {
            // `./x` as the first word is next to the automation, everywhere else in the project.
            named(project, w, project, &mut out);
            named(a.parent().unwrap(), w, project, &mut out);
        }
    }
    out
}

/// Record a file that a command names, if there is one inside the project.
fn named(dir: &Path, word: &str, project: &Path, out: &mut BTreeMap<String, String>) {
    let word = word.trim_matches(['"', '\'']);
    let p = dir.join(word);
    if !word.is_empty()
        && p.is_file()
        && let (Ok(real), Ok(root)) = (fs::canonicalize(&p), fs::canonicalize(project))
        && let Ok(rel) = real.strip_prefix(root)
    {
        out.insert(rel.display().to_string(), print_of(&real));
    }
}

/// Folders below the root with instructions of their own.
fn nested(dir: &Path, base: &Path, depth: usize, out: &mut Vec<(PathBuf, String)>) {
    for p in sorted(dir) {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !p.is_dir() || p.is_symlink() || name.starts_with('.') || matches!(&*name, "node_modules" | "target" | "dist" | "vendor") {
            continue;
        }
        if ["AGENTS.md", "CLAUDE.md", "CLAUDE.local.md", ".claude/CLAUDE.md"].iter().any(|f| p.join(f).exists()) {
            out.push((p.clone(), format!("{}/**", p.strip_prefix(base).unwrap_or(&p).display())));
        }
        if depth > 0 {
            nested(&p, base, depth - 1, out);
        }
    }
}

pub fn load(project: Option<&Path>, trusted: bool, set: &Settings, used: &BTreeMap<String, u64>) -> Library {
    let mut l = Loader { set, used, project: project.map(Path::to_owned), lib: Library::default() };
    let (cfg, claude) = (paths::config(), paths::claude());
    if cfg.join("AGENTS.md").exists() {
        l.agents(&cfg, Place::Personal, None);
    } else if claude.join("CLAUDE.md").exists() {
        l.instruction(&claude.join("CLAUDE.md"), Place::Personal, "", None, true);
    }
    for d in [cfg.join("rules"), claude.join("rules")] {
        for p in with_ext(&d, "md") {
            l.instruction(&p, Place::Personal, "", None, true);
        }
    }
    if let Some(p) = project {
        l.agents(p, Place::Project, None);
        for d in [p.join(".lumen/rules"), p.join(".claude/rules")] {
            for f in with_ext(&d, "md") {
                l.instruction(&f, Place::Project, "", None, true);
            }
        }
        let mut deep = vec![];
        nested(p, p, 3, &mut deep);
        for (d, glob) in deep {
            l.agents(&d, Place::Project, Some(glob));
        }
        for d in [p.join(".lumen/skills"), p.join(".claude/skills")] {
            l.skills(&d, Place::Project, "", true);
        }
        l.automations(&p.join(".lumen/automations"), Place::Project, trusted);
        l.servers(&p.join(".lumen/mcp.json"), "", trusted);
        l.servers(&p.join(".mcp.json"), "", trusted);
    }
    for d in [cfg.join("skills"), claude.join("skills")] {
        l.skills(&d, Place::Personal, "", true);
    }
    if let Some(p) = project {
        for d in [p.join(".lumen/agents"), p.join(".claude/agents")] {
            l.agents_in(&d, Place::Project, "", true);
        }
    }
    for d in [cfg.join("agents"), claude.join("agents")] {
        l.agents_in(&d, Place::Personal, "", true);
    }
    if let Some(p) = project {
        for d in [p.join(".lumen/output-styles"), p.join(".claude/output-styles")] {
            l.styles_in(&d);
        }
    }
    for d in [cfg.join("output-styles"), claude.join("output-styles")] {
        l.styles_in(&d);
    }
    // Commands come after every skill: a skill of the same name wins.
    if let Some(p) = project {
        for d in [p.join(".lumen/commands"), p.join(".claude/commands")] {
            l.commands(&d, Place::Project, "", true);
        }
    }
    for d in [cfg.join("commands"), claude.join("commands")] {
        l.commands(&d, Place::Personal, "", true);
    }
    l.automations(&cfg.join("automations"), Place::Personal, true);
    l.servers(&cfg.join("mcp.json"), "", true);
    if let Some(p) = project {
        for e in sorted(&p.join(".lumen/extensions")) {
            l.extension(&e, Place::Project, trusted);
        }
    }
    for e in sorted(&cfg.join("extensions")) {
        l.extension(&e, Place::Personal, true);
    }
    let mut lib = l.lib;
    if let Some(p) = project {
        for i in lib.items.iter_mut().filter(|i| i.note.is_empty() && !i.globs.is_empty() && i.on) {
            if !any_match(p, p, &i.globs, 6) {
                i.note = "No files match this path.".into();
            }
        }
    }
    lib
}

fn any_match(dir: &Path, base: &Path, globs: &[String], depth: usize) -> bool {
    sorted(dir).into_iter().any(|p| {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if p.is_dir() {
            depth > 0 && !p.is_symlink() && !matches!(&*name, ".git" | "node_modules" | "target") && any_match(&p, base, globs, depth - 1)
        } else {
            glob_any(globs, &p.strip_prefix(base).unwrap_or(&p).display().to_string())
        }
    })
}

/// What can run from a project, for the trust window.
pub fn runnables(project: &Path) -> Vec<Runnable> {
    let mut out = vec![];
    let rel = |p: &str| Path::new(p).strip_prefix(project).map(|p| p.display().to_string()).unwrap_or(p.into());
    let mut l = Loader { set: &Settings::default(), used: &BTreeMap::new(), project: Some(project.to_owned()), lib: Library::default() };
    l.automations(&project.join(".lumen/automations"), Place::Project, false);
    l.servers(&project.join(".lumen/mcp.json"), "", false);
    l.servers(&project.join(".mcp.json"), "", false);
    for a in &l.lib.autos {
        let r = |name: String, what: String| Runnable { group: "Automations".into(), name, what, path: a.path.clone() };
        out.push(match Automation::parse(&a.text) {
            Ok(p) => {
                let what: Vec<String> = p
                    .steps
                    .iter()
                    .map(|s| match s.kind.as_str() {
                        "shell" => format!("{}{}", s.run, if s.network { "  (network)" } else { "" }),
                        "agent" => format!("agent: {}", s.prompt),
                        k => k.to_owned(),
                    })
                    .collect();
                r(p.name, what.join(" · "))
            }
            Err(e) => r(rel(&a.path), format!("error on line {}", e.line)),
        });
    }
    for s in &l.lib.servers {
        out.push(Runnable {
            group: "MCP servers".into(),
            name: s.name.clone(),
            what: s.line(),
            path: s.from.display().to_string(),
        });
    }
    for (file, _) in injecting(project) {
        let lines: Vec<String> = crate::invoke::commands_in(&fs::read_to_string(&file).unwrap_or_default()).into_iter().map(|c| c.1).collect();
        let short = file.strip_prefix(project).unwrap_or(&file).display().to_string();
        out.push(Runnable { group: "Skill commands".into(), name: short, what: lines.join(" · "), path: file.display().to_string() });
    }
    for e in sorted(&project.join(".lumen/extensions")).into_iter().filter(|e| e.join("extension.toml").exists()) {
        l.extension(&e, Place::Project, false);
        if let Some(v) = l.lib.extensions.last() {
            out.push(Runnable { group: "Extensions".into(), name: v.name.clone(), what: v.adds.clone(), path: v.path.clone() });
        }
    }
    out
}

/// Checks that ought to watch this chat but do not, with the reason.
pub fn guards_off(lib: &Library) -> Vec<(String, String, String)> {
    lib.autos
        .iter()
        // An extension that is simply off guards nothing and promises nothing.
        .filter(|a| a.place != Place::Extension || a.trusted)
        .filter_map(|a| {
            let src = if a.good.is_empty() { &a.text } else { &a.good };
            let (name, gate) = match Automation::parse(src) {
                Ok(p) => (p.name.clone(), p.has_gate()),
                // Broken from the start: nothing better to go by than the words in it.
                Err(_) => {
                    let name = src.lines().find_map(|l| l.strip_prefix("name = ")).unwrap_or("A check").trim_matches('"').to_owned();
                    (name, src.contains("gate = true"))
                }
            };
            if !gate {
                return None;
            }
            let why = if a.good.is_empty() {
                "Its file has an error."
            } else if !a.trusted {
                "This folder's files are not trusted yet."
            } else if !a.enabled {
                "It was turned off."
            } else {
                return None;
            };
            Some((name, a.path.clone(), why.into()))
        })
        .collect()
}

/// Automations that react to this event now.
pub fn listening<'a>(lib: &'a Library, event: &str, tool: &str) -> Vec<(&'a AutoView, Automation)> {
    lib.autos
        .iter()
        .filter(|a| a.trusted && a.enabled && !a.good.is_empty())
        .filter_map(|a| Some((a, Automation::parse(&a.good).ok()?)))
        .filter(|(_, p)| match &p.when {
            When::Event { event: e, tool: t } => e == event && same_tool(t, tool),
            _ => false,
        })
        .collect()
}

/// `edit` in an automation means both ways of changing a file.
pub fn same_tool(wanted: &str, tool: &str) -> bool {
    wanted.is_empty() || wanted == tool || wanted == "edit" && tool == "write"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter() {
        let (f, b) = front("---\nname: x\npaths: [\"src/**\", b]\n---\n\nBody\n");
        assert_eq!((f["name"][0].as_str(), f["paths"].len(), b), ("x", 2, "Body\n"));
        let (f, _) = front("---\npaths:\n  - \"a/**\"\n  - b\ndescription: >\n  one\n  two\n---\nz");
        assert_eq!(f["paths"], ["a/**", "b"]);
        assert_eq!(f["description"], ["one two"]);
        assert_eq!(front("no front").1, "no front");
    }

    #[test]
    fn imports_and_comments_leave_code_alone() {
        let d = std::env::temp_dir().join(format!("lumen-mem-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("a.md"), "A").unwrap();
        fs::write(d.join("b c.md"), "BC").unwrap();
        let e = |t: &str| expand(t, &d, 4, None);
        assert_eq!(e("@a.md\n"), "A\n");
        assert_eq!(e("See @a.md, and @b\\ c.md."), "See @a.md, and @b\\ c.md.\nA\nBC\n");
        assert_eq!(e("`@a.md` @nothing\n```\n@a.md\n<!-- kept -->\n```\n"), "`@a.md` @nothing\n```\n@a.md\n<!-- kept -->\n```\n");
        assert_eq!(e("x\n<!-- one -->\n<!--\ntwo\n--> after\n<!-- end --> tail\ny <!-- inline -->\n<!-- open\n"), "x\n after\n tail\ny <!-- inline -->\n<!-- open\n");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn scripts_next_to_the_file() {
        let p = Path::new("/a/.lumen/automations/g.toml");
        assert_eq!(script_of(p, "./c.sh --x"), Some("/a/.lumen/automations/c.sh".into()));
        assert_eq!(script_of(p, "cargo fmt"), None);
    }

    #[test]
    fn commands_are_named_by_their_folders() {
        let d = std::env::temp_dir().join(format!("lumen-cmds-{}", std::process::id()));
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join("a.md"), "x").unwrap();
        fs::write(d.join("sub/x.md"), "x").unwrap();
        fs::write(d.join("sub/no.txt"), "x").unwrap();
        let mut out = vec![];
        md_tree(&d, "", 3, &mut out);
        assert_eq!(out.into_iter().map(|x| x.1).collect::<Vec<_>>(), ["a", "sub:x"]);
        assert_eq!(raw("---\nargument-hint: [file] [format]\n---\n", "argument-hint"), "[file] [format]");
        assert_eq!(raw("---\nargument-hint: \"[n]\"\n---\n", "argument-hint"), "[n]");
        fs::remove_dir_all(d).unwrap();
    }
}

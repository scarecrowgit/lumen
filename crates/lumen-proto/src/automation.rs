//! The automation file: `[when]`, `[if]`, `[[do]]`. Parsing, plain words, a cron matcher, and
//! edits that keep the user's comments.

use anyhow::{Context, Result};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum When {
    /// Nothing chosen yet.
    Unset,
    Event { event: String, tool: String },
    Schedule(String),
    Manual,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cond {
    Contains(String),
    Matches(String),
    Paths(Vec<String>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    /// shell | agent | ask | notify, or empty while it is being written.
    pub kind: String,
    pub run: String,
    pub timeout: u64,
    pub gate: bool,
    pub network: bool,
    pub prompt: String,
    pub mode: String,
    pub on_permission: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Automation {
    pub name: String,
    pub enabled: bool,
    pub folder: String,
    pub when: When,
    pub cond: Option<Cond>,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileError {
    pub line: usize,
    pub message: String,
}

pub const EVENTS: [(&str, &str, &str); 14] = [
    ("tool.before", "bash", "Before a command runs"),
    ("tool.after", "edit", "After a file is edited"),
    ("tool.before", "", "Before any tool runs"),
    ("tool.after", "", "After any tool runs"),
    ("prompt.before", "", "Before a message is sent"),
    ("turn.end", "", "When a turn ends"),
    ("session.start", "", "When a session starts"),
    ("session.end", "", "When Lumen stops"),
    ("tool.failed", "", "When a tool fails"),
    ("permission.asked", "", "When it asks for permission"),
    ("compact.before", "", "Before a chat is compacted"),
    ("compact.after", "", "After a chat is compacted"),
    ("agent.start", "", "When a second agent starts"),
    ("agent.end", "", "When a second agent ends"),
];

pub const STEPS: [(&str, &str); 4] =
    [("shell", "Run a command"), ("agent", "Ask the agent"), ("ask", "Ask me"), ("notify", "Notify me")];

fn line_of(text: &str, at: usize) -> usize {
    text[..at.min(text.len())].bytes().filter(|b| *b == b'\n').count() + 1
}

impl Automation {
    pub fn parse(text: &str) -> Result<Automation, FileError> {
        let doc = text.parse::<toml_edit::Document<String>>().map_err(|e| FileError {
            line: e.span().map(|s| line_of(text, s.start)).unwrap_or(1),
            message: human(e.message()),
        })?;
        let bad = |item: Option<&Item>, message: String| FileError {
            line: item.and_then(|i| i.span()).map(|s| line_of(text, s.start)).unwrap_or(1),
            message,
        };
        let str_of = |t: &Table, k: &str| -> Result<String, FileError> {
            match t.get(k) {
                None => Ok(String::new()),
                Some(i) => i.as_str().map(str::to_owned).ok_or_else(|| bad(Some(i), format!("{k} needs quotes around its text"))),
            }
        };
        let bool_of = |t: &Table, k: &str, or: bool| -> Result<bool, FileError> {
            match t.get(k) {
                None => Ok(or),
                Some(i) => i.as_bool().ok_or_else(|| bad(Some(i), format!("{k} is true or false"))),
            }
        };
        let sub = |k: &str| -> Result<Option<&Table>, FileError> {
            match doc.get(k) {
                None => Ok(None),
                Some(i) => i.as_table().map(Some).ok_or_else(|| bad(Some(i), format!("{k} is a section: [{k}]"))),
            }
        };
        let root = doc.as_table();
        let name = str_of(root, "name")?;
        let mut when = When::Unset;
        if let Some(t) = sub("when")? {
            let (event, tool, schedule) = (str_of(t, "event")?, str_of(t, "tool")?, str_of(t, "schedule")?);
            if !event.is_empty() {
                if !EVENTS.iter().any(|e| e.0 == event) {
                    return Err(bad(t.get("event"), format!("there is no event {event}")));
                }
                const TOOLS: [&str; 10] = ["read", "search", "write", "edit", "bash", "job", "web_fetch", "ask_user", "agent", "skill"];
                // A misspelt tool would be a check that never checks.
                if !tool.is_empty() && !tool.contains("__") && !TOOLS.contains(&tool.as_str()) {
                    return Err(bad(t.get("tool"), format!("there is no tool {tool}")));
                }
                when = When::Event { event, tool };
            } else if !schedule.is_empty() {
                Cron::parse(&schedule).map_err(|e| bad(t.get("schedule"), e.to_string()))?;
                when = When::Schedule(schedule);
            } else if bool_of(t, "manual", false)? {
                when = When::Manual;
            }
        }
        let mut cond = None;
        if let Some(t) = sub("if")? {
            if let Some(i) = t.get("paths") {
                let list = i.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect::<Vec<_>>());
                let list = list.ok_or_else(|| bad(Some(i), "paths is a list: [\"src/**\"]".into()))?;
                if let Some(g) = list.iter().find(|g| globset::Glob::new(g).is_err()) {
                    return Err(bad(Some(i), format!("{g} is not a valid path pattern")));
                }
                cond = Some(Cond::Paths(list));
            } else if t.contains_key("matches") {
                let re = str_of(t, "matches")?;
                regex::Regex::new(&re).map_err(|_| bad(t.get("matches"), "this pattern is not valid".into()))?;
                cond = Some(Cond::Matches(re));
            } else if t.contains_key("contains") {
                cond = Some(Cond::Contains(str_of(t, "contains")?));
            }
        }
        let mut steps = vec![];
        if let Some(i) = doc.get("do") {
            let list = i.as_array_of_tables().ok_or_else(|| bad(Some(i), "do is a list of steps: [[do]]".into()))?;
            for t in list.iter() {
                let kind = str_of(t, "type")?;
                if !kind.is_empty() && !STEPS.iter().any(|s| s.0 == kind) {
                    return Err(bad(t.get("type"), format!("there is no step type {kind}")));
                }
                let timeout = match t.get("timeout") {
                    None => 30,
                    Some(i) => i
                        .as_integer()
                        .and_then(|n| u64::try_from(n).ok())
                        .ok_or_else(|| bad(Some(i), "timeout needs a number, like 5".into()))?,
                };
                let gate = bool_of(t, "gate", false)?;
                if gate {
                    let ok = kind == "shell"
                        && matches!(&when, When::Event { event, .. } if ["tool.before", "prompt.before", "turn.end"].contains(&event.as_str()));
                    if !ok {
                        return Err(bad(t.get("gate"), "only a command before a tool or a message, or when a turn ends, can block".into()));
                    }
                }
                let mode = str_of(t, "mode")?;
                if !mode.is_empty() && crate::Mode::from_key(&mode).is_none() {
                    return Err(bad(t.get("mode"), format!("there is no mode {mode}")));
                }
                steps.push(Step {
                    kind,
                    run: str_of(t, "run")?,
                    timeout,
                    gate,
                    network: bool_of(t, "network", false)?,
                    prompt: str_of(t, "prompt")?,
                    mode,
                    on_permission: str_of(t, "on_permission")?,
                    message: str_of(t, "message")?,
                });
            }
        }
        Ok(Automation {
            name: if name.is_empty() { "Untitled".into() } else { name },
            enabled: bool_of(root, "enabled", true)?,
            folder: str_of(root, "folder")?,
            when,
            cond,
            steps,
        })
    }

    pub fn has_gate(&self) -> bool {
        self.steps.iter().any(|s| s.gate)
    }

    pub fn complete(&self) -> bool {
        self.when != When::Unset
            && !self.steps.is_empty()
            && self.steps.iter().all(|s| match s.kind.as_str() {
                "shell" => !s.run.trim().is_empty(),
                "agent" => !s.prompt.trim().is_empty(),
                "ask" | "notify" => true,
                _ => false,
            })
    }

    /// Does the condition hold for this subject (a command, a message) and path?
    pub fn matches(&self, subject: &str, path: Option<&str>) -> bool {
        match &self.cond {
            None => true,
            Some(Cond::Contains(s)) => subject.contains(s.as_str()),
            Some(Cond::Matches(re)) => regex::Regex::new(re).is_ok_and(|r| r.is_match(subject)),
            Some(Cond::Paths(globs)) => path.is_some_and(|p| glob_any(globs, p)),
        }
    }

    pub fn when_text(&self) -> String {
        match &self.when {
            When::Unset => String::new(),
            When::Manual => "By hand".into(),
            When::Schedule(s) => Cron::parse(s).map(|c| c.words()).unwrap_or_else(|_| s.clone()),
            When::Event { event, tool } => EVENTS
                .iter()
                .find(|e| e.0 == event && e.1 == tool)
                .map(|e| e.2.to_owned())
                .unwrap_or_else(|| format!("{event} · {tool}")),
        }
    }

    /// The whole automation as one plain sentence.
    pub fn sentence(&self) -> String {
        let verbs: Vec<String> = self
            .steps
            .iter()
            .filter_map(|s| match s.kind.as_str() {
                "shell" => Some(format!("run {}", match s.run.trim_start_matches("./") { "" => "a command", r => r })),
                "agent" => Some(format!("ask the agent: \"{}\"", s.prompt)),
                "ask" => Some(format!("ask you: \"{}\"", s.message)),
                "notify" => Some("notify you".into()),
                _ => None,
            })
            .collect();
        if self.when == When::Unset || verbs.is_empty() {
            return "Choose when it starts and what it does. This line will say it back in plain words.".into();
        }
        let open = match (&self.when, &self.cond) {
            (When::Manual, _) => "When you start it".to_owned(),
            (When::Event { event, tool }, Some(Cond::Contains(s))) if event == "tool.before" && tool == "bash" => {
                format!("Before any command containing \"{s}\"")
            }
            (_, cond) => {
                let when = self.when_text().replace(" · ", " at ");
                match cond {
                    None => when,
                    Some(Cond::Contains(s)) => format!("{when}, if it contains {s}"),
                    Some(Cond::Matches(s)) => format!("{when}, if it matches {s}"),
                    Some(Cond::Paths(p)) => format!("{when}, if it is in {}", p.join(", ")),
                }
            }
        };
        let verbs = verbs.join(", then ");
        let dot = if verbs.ends_with('"') { "" } else { "." };
        let gate = match (&self.when, self.has_gate()) {
            (When::Event { event, .. }, true) if event == "prompt.before" => " If it fails, the message is not sent.",
            (When::Event { event, .. }, true) if event == "turn.end" => " If it ends with code 2, the agent goes on with its words.",
            (_, true) => " If it fails, the command is blocked.",
            _ => "",
        };
        format!("{open}, {verbs}{dot}{gate}")
    }
}

fn human(m: &str) -> String {
    let m = m.lines().next().unwrap_or("").trim();
    if m.contains("invalid basic string") || m.contains("unterminated") {
        "a quote is not closed".into()
    } else if m.contains("string values must be quoted") || m.contains("expected") && m.contains("value") {
        "the value needs quotes around its text, or a number".into()
    } else {
        m.to_owned()
    }
}

pub fn glob_any(globs: &[String], path: &str) -> bool {
    globs.iter().any(|g| {
        globset::GlobBuilder::new(g).literal_separator(true).build().is_ok_and(|g| g.compile_matcher().is_match(path))
    })
}

// ── edits ────────────────────────────────────────────────────────────────────

/// Where a key lives: the top of the file, `[when]`, `[if]`, or step N.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Top,
    When,
    If,
    Do(usize),
}

/// Set and remove keys in one section, leaving every comment and all other lines alone.
pub fn edit(text: &str, section: Section, set: &[(&str, Value)], remove: &[&str]) -> Result<String> {
    let mut doc: DocumentMut = text.parse().context("the file has an error")?;
    let t: &mut Table = match section {
        Section::Top => doc.as_table_mut(),
        Section::When => doc.entry("when").or_insert(Item::Table(Table::new())).as_table_mut().context("[when]")?,
        Section::If => doc.entry("if").or_insert(Item::Table(Table::new())).as_table_mut().context("[if]")?,
        Section::Do(n) => {
            doc.get_mut("do").and_then(|d| d.as_array_of_tables_mut()).and_then(|a| a.get_mut(n)).context("no such step")?
        }
    };
    for k in remove {
        if !set.iter().any(|(s, _)| s == k) {
            t.remove(k);
        }
    }
    for (k, v) in set {
        match t.get_mut(k).and_then(|i| i.as_value_mut()) {
            Some(old) => {
                let decor = old.decor().clone();
                *old = v.clone();
                *old.decor_mut() = decor;
            }
            None => {
                t.insert(k, Item::Value(v.clone()));
            }
        }
    }
    Ok(doc.to_string())
}

fn blank(kind: &str) -> Table {
    let mut t = Table::new();
    t.insert("type", toml_edit::value(kind));
    match kind {
        "shell" => {
            t.insert("run", toml_edit::value(""));
            t.insert("timeout", toml_edit::value(30));
        }
        "agent" => {
            t.insert("prompt", toml_edit::value(""));
            t.insert("mode", toml_edit::value("ask-first"));
            t.insert("on_permission", toml_edit::value("wait"));
        }
        _ => {
            t.insert("message", toml_edit::value(""));
        }
    }
    t.decor_mut().set_prefix("\n");
    t
}

pub fn insert_step(text: &str, at: usize, kind: &str) -> Result<String> {
    let mut doc: DocumentMut = text.parse().context("the file has an error")?;
    let old: Vec<Table> =
        doc.get("do").and_then(|d| d.as_array_of_tables()).map(|a| a.iter().cloned().collect()).unwrap_or_default();
    let mut all = old;
    all.insert(at.min(all.len()), blank(kind));
    put_steps(&mut doc, all);
    Ok(doc.to_string())
}

pub fn remove_step(text: &str, at: usize) -> Result<String> {
    let mut doc: DocumentMut = text.parse().context("the file has an error")?;
    let mut all: Vec<Table> =
        doc.get("do").and_then(|d| d.as_array_of_tables()).map(|a| a.iter().cloned().collect()).unwrap_or_default();
    if at < all.len() {
        all.remove(at);
    }
    put_steps(&mut doc, all);
    Ok(doc.to_string())
}

fn put_steps(doc: &mut DocumentMut, steps: Vec<Table>) {
    doc.remove("do");
    if steps.is_empty() {
        return;
    }
    let mut a = ArrayOfTables::new();
    for mut t in steps {
        // Let the printer place it in list order instead of its old line.
        t.set_position(None);
        a.push(t);
    }
    doc.insert("do", Item::ArrayOfTables(a));
}

/// Change a step's type, keeping only what the new type understands.
pub fn retype_step(text: &str, at: usize, kind: &str) -> Result<String> {
    let b = blank(kind);
    let set: Vec<(&str, Value)> = b.iter().filter_map(|(k, v)| Some((k, v.as_value()?.clone()))).collect();
    edit(text, Section::Do(at), &set, &["run", "timeout", "gate", "network", "prompt", "mode", "on_permission", "message"])
}

// ── cron ─────────────────────────────────────────────────────────────────────

/// Five fields: minute hour day month weekday. `*`, lists, ranges and `*/n`.
#[derive(Clone, Debug, PartialEq)]
pub struct Cron {
    text: String,
    sets: [Vec<u32>; 5],
    any_day: bool,
    any_weekday: bool,
}

impl Cron {
    pub fn parse(s: &str) -> Result<Cron> {
        let f: Vec<&str> = s.split_whitespace().collect();
        anyhow::ensure!(f.len() == 5, "a schedule has five parts, like 0 9 * * 1-5");
        const LIMITS: [(u32, u32); 5] = [(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)];
        let mut sets: [Vec<u32>; 5] = Default::default();
        for (i, field) in f.iter().enumerate() {
            let (lo, hi) = LIMITS[i];
            for part in field.split(',') {
                let (range, step) = match part.split_once('/') {
                    Some((r, s)) => (r, s.parse::<u32>().ok().filter(|n| *n > 0).context("the step after / is a number")?),
                    None => (part, 1),
                };
                let (a, b) = if range == "*" {
                    (lo, hi)
                } else if let Some((a, b)) = range.split_once('-') {
                    (a.parse()?, b.parse()?)
                } else {
                    let n: u32 = range.parse().with_context(|| format!("{range} is not a number"))?;
                    (n, if part.contains('/') { hi } else { n })
                };
                anyhow::ensure!(lo <= a && a <= b && b <= hi, "{range} is out of range");
                sets[i].extend((a..=b).step_by(step as usize));
            }
        }
        // 7 is Sunday too.
        if sets[4].contains(&7) {
            sets[4].push(0);
        }
        Ok(Cron { text: f.join(" "), sets, any_day: f[2] == "*", any_weekday: f[4] == "*" })
    }

    pub fn hits(&self, minute: u32, hour: u32, day: u32, month: u32, weekday: u32) -> bool {
        let (d, w) = (self.sets[2].contains(&day), self.sets[4].contains(&weekday));
        // Classic cron: when both day fields are restricted, either one is enough.
        let day_ok = if self.any_day || self.any_weekday { d && w } else { d || w };
        self.sets[0].contains(&minute) && self.sets[1].contains(&hour) && self.sets[3].contains(&month) && day_ok
    }

    pub fn words(&self) -> String {
        let f: Vec<&str> = self.text.split(' ').collect();
        let (Ok(m), Ok(h)) = (f[0].parse::<u32>(), f[1].parse::<u32>()) else { return format!("At {}", self.text) };
        if f[2] != "*" || f[3] != "*" {
            return format!("At {}", self.text);
        }
        const DAYS: [&str; 8] =
            ["Sundays", "Mondays", "Tuesdays", "Wednesdays", "Thursdays", "Fridays", "Saturdays", "Sundays"];
        let day = match f[4] {
            "*" => "Every day".to_owned(),
            "1-5" => "Weekdays".into(),
            "6,0" | "0,6" | "6-7" => "Weekends".into(),
            d => d.parse::<usize>().ok().and_then(|n| DAYS.get(n)).map(|s| s.to_string()).unwrap_or(format!("Days {d}")),
        };
        format!("{day} · {h:02}:{m:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUARD: &str = "# Stops rm -rf outside this folder\nname = \"Guard rm\"\nenabled = true\n\n[when]\nevent = \"tool.before\"\ntool = \"bash\"\n\n[if]\ncontains = \"rm -rf\"\n\n[[do]]\ntype = \"shell\"\nrun = \"./check-rm.sh\"\ntimeout = 5   # seconds\ngate = true\n";

    #[test]
    fn guard_reads_back_in_plain_words() {
        let a = Automation::parse(GUARD).unwrap();
        assert!(a.has_gate() && a.complete());
        assert_eq!(a.when_text(), "Before a command runs");
        assert_eq!(a.sentence(), "Before any command containing \"rm -rf\", run check-rm.sh. If it fails, the command is blocked.");
        assert!(a.matches("rm -rf ../data", None));
        assert!(!a.matches("rm -r x", None));
    }

    #[test]
    fn edits_keep_comments() {
        let t = edit(GUARD, Section::Do(0), &[("timeout", 9.into())], &[]).unwrap();
        assert!(t.contains("timeout = 9   # seconds"), "{t}");
        assert!(t.starts_with("# Stops rm -rf outside this folder"));
        let t = edit(&t, Section::When, &[("schedule", "0 9 * * 1-5".into())], &["event", "tool"]).unwrap();
        assert!(!t.contains("event ="), "{t}");
        // A gate makes no sense on a schedule: the file says so instead of silently not blocking.
        assert!(Automation::parse(&t).unwrap_err().message.contains("can block"));
        let end = Automation::parse("[when]\nevent = \"turn.end\"\n[[do]]\ntype = \"shell\"\nrun = \"make check\"\ngate = true\n").unwrap();
        assert!(end.sentence().ends_with("the agent goes on with its words."), "{}", end.sentence());
    }

    #[test]
    fn steps_can_be_added_and_removed() {
        let t = insert_step(GUARD, 1, "notify").unwrap();
        let a = Automation::parse(&t).unwrap();
        assert_eq!(a.steps.iter().map(|s| s.kind.as_str()).collect::<Vec<_>>(), ["shell", "notify"]);
        assert!(t.starts_with("# Stops"));
        let first = insert_step(&t, 0, "ask").unwrap();
        assert_eq!(Automation::parse(&first).unwrap().steps[0].kind, "ask", "{first}");
        let t = remove_step(&t, 0).unwrap();
        assert_eq!(Automation::parse(&t).unwrap().steps.len(), 1);
    }

    #[test]
    fn errors_name_the_line() {
        let e = Automation::parse(&GUARD.replace("timeout = 5", "timeout = \"five\"")).unwrap_err();
        assert_eq!((e.line, e.message.as_str()), (15, "timeout needs a number, like 5"));
        assert_eq!(Automation::parse(&GUARD.replace("timeout = 5", "timeout = five")).unwrap_err().line, 15);
        assert_eq!(Automation::parse("name = \"x\n").unwrap_err().line, 1);
        assert_eq!(Automation::parse(&GUARD.replace("\"bash\"", "\"shell\"")).unwrap_err().message, "there is no tool shell");
        let bad = GUARD.replace("contains = \"rm -rf\"", "paths = [\"src/[\"]");
        assert!(Automation::parse(&bad).unwrap_err().message.contains("not a valid path"));
    }

    #[test]
    fn cron() {
        let c = Cron::parse("0 9 * * 1-5").unwrap();
        assert_eq!(c.words(), "Weekdays · 09:00");
        assert!(c.hits(0, 9, 22, 12, 2) && !c.hits(0, 9, 26, 12, 6) && !c.hits(1, 9, 22, 12, 2));
        assert_eq!(Cron::parse("30 10 * * 1").unwrap().words(), "Mondays · 10:30");
        assert!(Cron::parse("*/15 * * * *").unwrap().hits(45, 3, 1, 1, 0));
        assert!(Cron::parse("0 0 13 * 5").unwrap().hits(0, 0, 13, 1, 2), "either day field");
        assert!(Cron::parse("61 * * * *").is_err() && Cron::parse("* * *").is_err());
    }

    #[test]
    fn globs_stop_at_slashes() {
        let g = |g: &str, p: &str| glob_any(&[g.to_owned()], p);
        assert!(g("src/**/*.rs", "src/api.rs") && g("src/**/*.rs", "src/a/b.rs"));
        assert!(!g("*.rs", "src/api.rs") && !g("src/**/*.rs", "tests/a.rs"));
    }
}

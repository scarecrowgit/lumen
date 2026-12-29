//! What the window and `lumend` say to each other, plus the automation file format, which
//! both sides need. No GPUI and no engine here.
//!
//! Protocol: a Unix socket, one JSON object per line. The client sends [`Request`]s. The
//! daemon answers with [`Frame`]s: a full [`Snapshot`] whenever something changed, so a
//! window that reconnects needs nothing but the next frame.

pub mod automation;
pub mod client;
pub mod export;
pub mod images;
pub mod paths;

use serde::{Deserialize, Serialize};

pub const PROTOCOL: u32 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    #[default]
    AskFirst,
    WorkInFolder,
    RunOnItsOwn,
    /// Nothing is changed until the user agrees to a plan.
    Plan,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::AskFirst, Mode::WorkInFolder, Mode::RunOnItsOwn, Mode::Plan];
    pub fn name(self) -> &'static str {
        match self {
            Mode::AskFirst => "Ask first",
            Mode::WorkInFolder => "Work in folder",
            Mode::RunOnItsOwn => "Run on its own",
            Mode::Plan => "Plan",
        }
    }
    pub fn about(self) -> &'static str {
        match self {
            Mode::AskFirst => "Reads freely. Asks before edits and commands.",
            Mode::WorkInFolder => {
                "Edits files and runs commands in this folder. Asks for network access or anything outside."
            }
            Mode::RunOnItsOwn => "Also uses the network without asking. Still asks before leaving this folder.",
            Mode::Plan => "Reads and thinks. Changes nothing until you agree to its plan.",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Mode::AskFirst => "ask-first",
            Mode::WorkInFolder => "work-in-folder",
            Mode::RunOnItsOwn => "run-on-its-own",
            Mode::Plan => "plan",
        }
    }
    pub fn from_key(s: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.key() == s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleDecision {
    Allow,
    Ask,
    Block,
}

impl RuleDecision {
    pub fn name(self) -> &'static str {
        match self {
            RuleDecision::Allow => "Allow",
            RuleDecision::Ask => "Ask",
            RuleDecision::Block => "Block",
        }
    }
    pub fn next(self) -> Self {
        match self {
            RuleDecision::Allow => RuleDecision::Ask,
            RuleDecision::Ask => RuleDecision::Block,
            RuleDecision::Block => RuleDecision::Allow,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleAction {
    Command,
    Network,
    Edit,
    Tool,
}

impl RuleAction {
    pub fn name(self) -> &'static str {
        match self {
            RuleAction::Command => "Run a command",
            RuleAction::Network => "Use the network",
            RuleAction::Edit => "Edit a file",
            RuleAction::Tool => "Use a tool",
        }
    }
}

/// One permission rule. Lives in the personal settings, never in the project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub folder: String,
    pub action: RuleAction,
    pub matches: String,
    pub decision: RuleDecision,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ConnState {
    #[default]
    None,
    Checking,
    Connected {
        models: usize,
    },
    Rejected,
    Unreachable {
        detail: String,
    },
    /// jcode itself did not start.
    EngineFailed {
        detail: String,
    },
}

/// A model an endpoint offers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Model {
    pub id: String,
    /// Levels of effort it takes, weakest first. Empty: it has no such setting.
    pub efforts: Vec<String>,
    /// Tokens that fit into its context. 0: the endpoint did not say.
    pub context: u32,
    pub starred: bool,
    pub hidden: bool,
}

/// "xhigh" → "Extra high". Nothing set is "Default": the provider decides.
pub fn effort_name(e: &str) -> &str {
    match e {
        "" => "Default",
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra high",
        "max" => "Max",
        other => other,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    pub endpoint: String,
    pub has_key: bool,
    pub key_from: String,
    pub state: ConnState,
    pub models: Vec<Model>,
    /// For new chats.
    pub model: String,
    pub effort: String,
    /// The scripted model of `lumen --demo`: no real AI behind it.
    pub scripted: bool,
    /// Name of a key found in the environment.
    pub found_env: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub path: String,
    pub name: String,
    pub trust: Trust,
    pub runs: Vec<Runnable>,
    pub changed: Vec<ChangedFile>,
    /// "CLAUDE.md · 1 file" and friends, for the first run.
    pub instructions: usize,
    pub instruction_name: String,
    pub skills: usize,
    pub servers: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trust {
    /// There is nothing in the folder that could run.
    #[default]
    Nothing,
    /// Not decided yet: ask.
    New,
    Trusted,
    /// Trusted before, but the files changed since.
    Changed,
    /// The user chose to open it without them.
    Declined,
}

/// Something in a folder that can run on this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Runnable {
    pub group: String,
    pub name: String,
    pub what: String,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    pub word: String,
    pub diff: Vec<DiffLine>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    /// ' ', '+' or '-'.
    pub sign: char,
    pub n: u32,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Idle,
    Working,
    Waiting,
    Interrupted,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    pub project: String,
    pub status: Status,
    /// Stands on top of its folder.
    #[serde(default)]
    pub pinned: bool,
    /// Out of the list; search still finds it.
    #[serde(default)]
    pub archived: bool,
    /// When something last happened in it, Unix milliseconds.
    #[serde(default)]
    pub updated_ms: u64,
}

/// What the user does with a chat as a whole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum ChatChange {
    Rename { title: String },
    Pin { on: bool },
    Archive { on: bool },
    /// For good, with its files in Lumen's data folder.
    Delete,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    #[default]
    Running,
    Done,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Detail {
    None,
    Text { text: String },
    Diff { lines: Vec<DiffLine> },
    Steps { steps: Vec<String> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskState {
    Pending,
    Allowed,
    Denied,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "item", rename_all = "snake_case")]
pub enum Item {
    User {
        text: String,
        /// The turn it began: edits from this turn on came after it. 0: not known.
        #[serde(default)]
        turn: u32,
        /// Unix milliseconds; 0: not known.
        #[serde(default)]
        at_ms: u64,
    },
    Text {
        text: String,
    },
    Tool {
        id: u64,
        verb: String,
        /// Monospaced: a path or a command.
        target: String,
        /// "+12 −4"
        count: String,
        /// "network", "outside sandbox"
        tag: String,
        state: RunState,
        /// Unix milliseconds; the window counts up from it while the tool runs.
        started_ms: u64,
        took_ms: u64,
        detail: Detail,
        /// A command that outlived its turn: job number.
        job: Option<u32>,
    },
    Automation {
        name: String,
        path: String,
        word: String,
        took_ms: u64,
    },
    Blocked {
        target: String,
        reason: String,
        by_name: String,
        by_path: String,
    },
    Ask {
        id: u64,
        title: String,
        body: String,
        diff: Vec<DiffLine>,
        why: String,
        /// Extra line for running outside the sandbox.
        warning: String,
        /// Text of the middle button; empty when there must not be one.
        always: String,
        once: bool,
        state: AskState,
    },
    Note {
        text: String,
    },
    /// The plan made in plan mode, in Markdown.
    Plan {
        text: String,
    },
    /// A question of the agent's with choices. The answer is the next message.
    Question {
        text: String,
        options: Vec<Choice>,
        multiple: bool,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    pub about: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CtxItem {
    pub name: String,
    pub tokens: u32,
    pub why: String,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CtxPart {
    pub name: String,
    pub sub: String,
    pub tokens: u32,
    pub items: Vec<CtxItem>,
}

/// What the model saw in one turn.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CtxSnapshot {
    pub label: String,
    pub total: u32,
    pub window: u32,
    /// The total comes from the provider, not from an estimate.
    pub counted: bool,
    /// Always five: Instructions, Skills, Tools, Files, Conversation.
    pub parts: Vec<CtxPart>,
    pub not_loaded: Vec<CtxItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    pub diff: Vec<DiffLine>,
    /// Changed by someone else after the agent's edit.
    pub foreign: bool,
    pub this_turn: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionView {
    pub id: String,
    pub title: String,
    pub project: String,
    pub mode: Mode,
    pub model: String,
    pub effort: String,
    pub status: Status,
    pub items: Vec<Item>,
    pub queue: Vec<String>,
    /// Newest first. For a new chat: what the first message will carry.
    pub context: Vec<CtxSnapshot>,
    pub compacting: bool,
    pub changes: Vec<FileChange>,
    /// Edits the agent made: (path, turn).
    pub edited: Vec<(String, u32)>,
    /// What a rewind took back, in words, as long as it can be undone. Else empty.
    pub rewound: String,
    /// Checks that should guard this chat but cannot: (name, path, why).
    pub guards_off: Vec<(String, String, String)>,
    #[serde(default)]
    pub side: Option<Side>,
    #[serde(default)]
    pub goal: Option<Goal>,
    #[serde(default)]
    pub repeat: Option<Repeat>,
    /// A likely next message, shown as the field's hint. Empty: none.
    #[serde(default)]
    pub suggestion: String,
    /// Tokens the chat has used, by model: subagents and side questions too.
    #[serde(default)]
    pub usage: Vec<Spent>,
}

/// As the provider counted them. No prices: they are not known here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spent {
    pub model: String,
    /// Input that was not read from a cache.
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Repeat {
    pub text: String,
    /// As it was asked for: "5m".
    pub every: String,
    pub every_s: u64,
    pub next_ms: u64,
    pub until_ms: u64,
    /// The turn it was set in: a rewind past it ends it.
    pub since: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Goal {
    pub condition: String,
    /// Turns that have worked on it.
    pub turns: u32,
    /// What the last check said was missing.
    pub reason: String,
    pub checking: bool,
    /// The turn it was set in: a rewind past it ends it.
    pub since: u32,
}

/// A side question and its answer. Not part of the chat and not saved.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Side {
    pub id: u64,
    pub question: String,
    pub answer: String,
    pub done: bool,
    pub error: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    #[default]
    Personal,
    Project,
    Extension,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibItem {
    pub place: Place,
    pub name: String,
    pub first: String,
    pub skill: bool,
    /// Globs; empty means "Always" (or "When needed" for a skill).
    pub globs: Vec<String>,
    pub tokens: u32,
    pub last_used_ms: u64,
    pub on: bool,
    /// Loaded in principle: not shadowed, readable, switched on.
    pub active: bool,
    pub note: String,
    pub path: String,
    /// `None` when the file cannot be read; then `error` says why.
    pub body: Option<String>,
    pub error: String,
    /// A file of `commands/`: a skill that only the user calls.
    #[serde(default)]
    pub command: bool,
    /// The model is not told of it and cannot open it.
    #[serde(default)]
    pub by_user_only: bool,
    /// Not in the `/` menu; `/name` does not open it.
    #[serde(default)]
    pub by_model_only: bool,
    /// A file of `agents/`: a kind of helper.
    #[serde(default)]
    pub agent: bool,
    /// What may follow `/name`, as the menu shows it.
    #[serde(default)]
    pub hint: String,
    /// The text for the model: without front matter, `@file` lines filled in. For the daemon only.
    #[serde(skip)]
    pub full: String,
}

/// A way of writing the user can pick, from `output-styles/*.md`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Style {
    pub name: String,
    pub about: String,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub word: String,
    pub ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunView {
    pub id: u64,
    pub path: String,
    pub word: String,
    pub what: String,
    pub at_ms: u64,
    pub took_ms: u64,
    pub event: String,
    pub code: String,
    pub said: String,
    /// One per node of the chain, in the order the window draws them.
    pub marks: Vec<Mark>,
    pub live: bool,
    pub session: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoView {
    pub path: String,
    pub place: Place,
    pub text: String,
    /// The last version without errors; what is really in force.
    pub good: String,
    pub enabled: bool,
    /// Files are trusted, so it may run.
    pub trusted: bool,
    pub missing_script: String,
    pub runs: Vec<RunView>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtPart {
    pub name: String,
    pub about: String,
    pub kind: String,
    pub on: bool,
    pub key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtView {
    pub name: String,
    pub about: String,
    pub version: String,
    pub path: String,
    pub place: Place,
    pub adds: String,
    pub on: bool,
    /// Its runnable files were approved in their present state.
    pub approved: bool,
    /// Approved once, and the files changed since.
    pub changed: Vec<ChangedFile>,
    pub parts: Vec<ExtPart>,
    /// (what, why)
    pub access: Vec<(String, String)>,
    /// (key, title, help, value)
    pub fields: Vec<(String, String, String, String)>,
    /// (line, message, file text) of a broken manifest.
    pub error: Option<(usize, String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerView {
    pub name: String,
    pub command: String,
    pub from: String,
    pub on: bool,
    pub network: bool,
    /// "Running", "Stopped", "Starting", "Off", "Needs trust"
    pub state: String,
    pub error: String,
    pub tools: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sandbox {
    pub ok: bool,
    pub detail: String,
}

/// Everything a window shows. `session` depends on what the client opened.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub protocol: u32,
    pub first_run: bool,
    pub connection: Connection,
    pub sandbox: Sandbox,
    pub settings_path: String,
    pub default_mode: Mode,
    #[serde(default)]
    pub suggest: bool,
    pub rules: Vec<Rule>,
    pub projects: Vec<Project>,
    /// The project the client works in.
    pub project: String,
    pub sessions: Vec<SessionMeta>,
    pub session: Option<SessionView>,
    pub library: Vec<LibItem>,
    /// Kinds of helpers, shown beside the instructions.
    #[serde(default)]
    pub agents: Vec<LibItem>,
    #[serde(default)]
    pub styles: Vec<Style>,
    /// The chosen one. Empty: none, and nothing about style is sent.
    #[serde(default)]
    pub style: String,
    pub automations: Vec<AutoView>,
    pub extensions: Vec<ExtView>,
    pub servers: Vec<ServerView>,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "req", rename_all = "snake_case")]
pub enum Request {
    Hello { protocol: u32 },
    /// Check an endpoint and keep it if it answers. An empty key keeps the stored one.
    Connect { endpoint: String, key: String, use_env: bool },
    /// Without a session: for new chats.
    SetModel { session: Option<String>, model: String },
    /// An empty `effort` leaves it to the provider.
    SetEffort { session: Option<String>, effort: String },
    StarModel { model: String, on: bool },
    HideModel { model: String, on: bool },
    FinishFirstRun { mode: Mode },
    OpenProject { path: String },
    Trust { path: String, yes: bool },
    StopTrusting { path: String },
    /// An empty `session` is the new-chat screen.
    OpenSession { session: String },
    Send { session: Option<String>, text: String, now: bool },
    /// Put the chat into plan mode and, with `text`, send it. Without a session: a new chat in plan mode.
    Plan { session: Option<String>, text: String },
    /// `!command`: the user's own command, run in the sandbox. No turn: the model sees it with the
    /// next message.
    Shell { session: Option<String>, command: String },
    /// `/btw`: a question on the side. The chat does not change, also while it works.
    Btw { session: Option<String>, question: String },
    CloseSide { session: Option<String> },
    /// `/goal`: go on turn after turn until the condition is met. `None` ends it.
    Goal { session: Option<String>, condition: Option<String> },
    /// `/loop 5m words`: send the words again and again while the chat is idle. An empty
    /// `every` ends it.
    Loop { session: Option<String>, every: String, text: String },
    /// Drop the queued message number `at`, if it still says `text`.
    Unqueue { session: String, at: usize, text: String },
    /// "Suggest the next message", off until asked for: it costs tokens.
    SetSuggest { on: bool },
    Stop { session: String },
    StopJob { session: String, job: u32 },
    Answer { session: String, ask: u64, answer: Answer },
    SetMode { session: Option<String>, mode: Mode },
    Compact { session: String },
    /// A new chat with the same history: all of it, or what came before the row `item`.
    Branch { session: String, #[serde(default)] item: Option<usize> },
    /// Take back the message in the row `item` and everything after it; with `files`, the agent's
    /// edits since then too. `text` is sent in its place.
    Rewind { session: String, item: usize, files: bool, text: Option<String> },
    UndoRewind { session: String },
    UndoFile { session: String, path: String },
    UndoTurn { session: String },
    ManageChat { session: String, change: ChatChange },
    /// An empty chat in the client's folder, to be set up before its first message. What is
    /// `None` is as for any new chat.
    NewChat { mode: Option<Mode>, model: Option<String>, effort: Option<String> },
    /// [`Request::Send`] with pictures, each in base64.
    SendImages { session: Option<String>, text: String, now: bool, images: Vec<String> },
    /// Look for words in all chats. Answered with [`Frame::Found`] to the one who asked.
    Search { text: String },
    /// What the user has said in the chats of a folder. Answered with [`Frame::History`].
    History { project: String },
    /// What `lumen doctor` checks. Answered with [`Frame::Status`].
    Status,
    /// Write a chat as Markdown into a new file of its project. Answered with [`Frame::Told`].
    Export { session: String, file: String },
    /// Switch an instruction, skill, extension part or server on or off.
    Toggle { key: String, on: bool },
    ApproveExtension { path: String },
    NewExtension { name: String },
    /// Write a file the library or the automations list already shows (or a new one there).
    SaveFile { path: String, text: String },
    RunAutomation { path: String },
    RestartServer { name: String },
    SetRules { rules: Vec<Rule> },
    SetDefaultMode { mode: Mode },
    /// An empty `name` for none.
    SetStyle { name: String },
    SaveExtensionFields { path: String, values: Vec<(String, String)> },
    /// Stop the daemon: saves, ends jcode and running commands.
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Allow,
    Always,
    Deny,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub ok: bool,
    pub what: String,
    pub more: String,
}

/// A line of a chat that holds what was looked for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hit {
    pub session: String,
    pub title: String,
    pub project: String,
    /// The row of the chat.
    pub row: usize,
    pub line: String,
    pub archived: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "frame", rename_all = "snake_case")]
pub enum Frame {
    State { state: Box<Snapshot> },
    Found { query: String, hits: Vec<Hit> },
    /// Oldest first.
    History { texts: Vec<String> },
    Status { checks: Vec<Check> },
    /// What was done, in words.
    Told { message: String },
    /// The request could not be carried out; plain words for the user.
    Error { message: String },
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// "2m ago", "3h ago", "Yesterday", "5 days ago".
pub fn ago(ms: u64) -> String {
    if ms == 0 {
        return "Never".into();
    }
    let s = now_ms().saturating_sub(ms) / 1000;
    match s {
        0..60 => "Just now".into(),
        60..3600 => format!("{}m ago", s / 60),
        3600..86400 => format!("{}h ago", s / 3600),
        86400..172800 => "Yesterday".into(),
        _ => format!("{} days ago", s / 86400),
    }
}

/// The tag of the command rows the user ran with `!`.
pub const BY_USER: &str = "by you";

/// "0.3s", "8.2s", "2:14".
pub fn took(ms: u64) -> String {
    if ms < 60_000 {
        format!("{}.{}s", ms / 1000, ms % 1000 / 100)
    } else {
        format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
    }
}

/// "≈3.1k"
pub fn approx(tokens: u32) -> String {
    if tokens == 0 { "0".into() } else { format!("≈{}", kilo(tokens)) }
}

pub fn kilo(tokens: u32) -> String {
    if tokens < 100 { tokens.to_string() } else { format!("{:.1}k", tokens as f32 / 1000.) }
}

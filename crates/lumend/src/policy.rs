//! Who decides whether an action may happen. Pure functions: no files, no state.
//!
//! Order: `Block` rule → gate automations (run by the caller) → `Ask` rule → `Allow` rule →
//! mode. A few actions are asked about whatever the rules say.

use lumen_proto::{Mode, Rule, RuleAction, RuleDecision, automation::glob_any};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// `path` is relative to the project when `inside`.
    Read { path: String, inside: bool, secret: bool },
    Edit { path: String, inside: bool, secret: bool, own: bool },
    Command { command: String, network: bool, outside: bool },
    Fetch { host: String },
    Tool { name: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Allow,
    Ask {
        why: String,
        /// What "Always allow …" would save. `None`: no such button.
        always: Option<(RuleAction, String)>,
        /// Only "Allow once": nothing about this answer is remembered.
        once: bool,
    },
    Block { reason: String },
}

// ── commands ─────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parsed {
    /// Simple commands of the line, each split into words.
    pub parts: Vec<Vec<String>>,
    /// Redirection to a file, substitution, or something this parser does not follow.
    pub tricky: bool,
}

/// Split a shell line into its simple commands. Anything unusual sets `tricky`, which makes
/// the line ask: the parser never has to be right about exotic syntax, only honest.
pub fn parse_command(line: &str) -> Parsed {
    let mut out = Parsed::default();
    let (mut words, mut word, mut open): (Vec<String>, String, bool) = (vec![], String::new(), false);
    let mut it = line.chars().peekable();
    macro_rules! end_word {
        () => {
            if open {
                words.push(std::mem::take(&mut word));
                #[allow(unused_assignments)]
                {
                    open = false;
                }
            }
        };
    }
    macro_rules! end_part {
        () => {
            end_word!();
            if !words.is_empty() {
                out.parts.push(std::mem::take(&mut words));
            }
        };
    }
    while let Some(c) = it.next() {
        match c {
            '\'' => {
                open = true;
                loop {
                    match it.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => {
                            out.tricky = true;
                            break;
                        }
                    }
                }
            }
            '"' => {
                open = true;
                loop {
                    match it.next() {
                        Some('"') => break,
                        Some('\\') => word.extend(it.next()),
                        Some(c) => {
                            if c == '`' || c == '$' && it.peek() == Some(&'(') {
                                out.tricky = true;
                            }
                            word.push(c)
                        }
                        None => {
                            out.tricky = true;
                            break;
                        }
                    }
                }
            }
            '\\' => {
                if let Some(c) = it.next() {
                    if c != '\n' {
                        word.push(c);
                        open = true;
                    }
                }
            }
            ' ' | '\t' => {
                end_word!();
            }
            '#' if !open => {
                // A comment: up to the end of the line.
                for c in it.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
                end_part!();
            }
            '\n' | ';' | '|' | '&' => {
                // `2>&1` and `&>file` arrive here through '>' below.
                end_part!();
                while it.peek().is_some_and(|n| matches!(n, '|' | '&' | ';')) {
                    it.next();
                }
            }
            '>' => {
                // `2>&1`, `>&2`, `>/dev/null` move output around without writing a file.
                let fd = open && word.chars().all(|c| c.is_ascii_digit());
                if fd {
                    word.clear();
                    open = false;
                } else {
                    end_word!();
                }
                let rest: String = it.clone().collect();
                let skip = [("&1", 2), ("&2", 2), ("/dev/null", 9), (" /dev/null", 10)]
                    .iter()
                    .find(|(s, n)| rest.starts_with(s) && rest[*n..].chars().next().is_none_or(|c| " \t\n;|&".contains(c)))
                    .map(|(_, n)| *n);
                match skip {
                    Some(n) => {
                        for _ in 0..n {
                            it.next();
                        }
                    }
                    None => out.tricky = true,
                }
            }
            '`' | '(' | ')' | '{' | '}' | '<' => {
                out.tricky = true;
                word.push(c);
                open = true;
            }
            '$' => {
                if it.peek().is_some_and(|n| *n == '(' || *n == '{' || *n == '\'') {
                    out.tricky = true;
                }
                word.push(c);
                open = true;
            }
            c => {
                word.push(c);
                open = true;
            }
        }
    }
    end_part!();
    // `FOO=1 cmd` runs cmd with a changed environment (PATH, LD_PRELOAD …); shell keywords and
    // command runners hide the real command.
    for p in &out.parts {
        let first = p[0].as_str();
        let assigns = first.split_once('=').is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_'));
        const WRAPPERS: [&str; 22] = [
            "if", "for", "while", "case", "function", "eval", "exec", "source", ".", "sh", "bash", "zsh", "env", "xargs",
            "sudo", "doas", "time", "nohup", "timeout", "command", "builtin", "!",
        ];
        if assigns || WRAPPERS.contains(&first) {
            out.tricky = true;
        }
    }
    out
}

/// `cargo test` matches `cargo test --lib`, not `cargo testing`.
fn word_prefix(words: &[String], rule: &str) -> bool {
    let r: Vec<&str> = rule.split_whitespace().collect();
    !r.is_empty() && r.len() <= words.len() && r.iter().zip(words).all(|(a, b)| a == b)
}

fn basename(w: &str) -> &str {
    w.rsplit('/').next().unwrap_or(w)
}

/// Does any part of the line run something the rule names? Used for Block, so it looks
/// deeper than Allow does: into wrappers, assignments and full paths.
fn mentions(p: &Parsed, line: &str, rule: &str) -> bool {
    let r: Vec<&str> = rule.split_whitespace().collect();
    if r.is_empty() {
        return false;
    }
    // The words in order, with options (and an option's value) allowed between them:
    // `git -C . push` and `nice git push` are both `git push`.
    let follows = |w: &[String]| {
        let mut at = 0;
        r[1..].iter().all(|want| {
            loop {
                match w.get(at) {
                    Some(x) if x == want => {
                        at += 1;
                        return true;
                    }
                    Some(x) if x.starts_with('-') || at > 0 && w[at - 1].starts_with('-') => at += 1,
                    _ => return false,
                }
            }
        })
    };
    p.parts.iter().any(|w| (0..w.len()).any(|i| basename(&w[i]) == r[0] && follows(&w[i + 1..]))) || (p.tricky && line.contains(rule))
}

/// What "Always allow" remembers: the program, its flags and the first plain word after them.
/// "cargo test" for `cargo test --lib`, but `python3 -m unittest` and not all of `python3`.
fn short(words: &[String]) -> Option<String> {
    let n = words.iter().skip(1).position(|w| !w.starts_with('-')).map(|i| i + 2);
    // Only flags, or a program alone: remember the line as it is.
    let part = &words[..n.unwrap_or(words.len()).min(words.len())];
    // A rule is matched by plain words, so one with spaces inside could never match; and inline
    // code (`python3 -c "…"`) is not a permission worth keeping.
    let plain = part.iter().all(|w| !w.is_empty() && !w.contains(char::is_whitespace));
    (plain && part.len() <= 4 && !part.iter().skip(1).any(|w| w == "-c" || w == "-e")).then(|| part.join(" "))
}

/// `EVIL.com.:443` is `evil.com`.
pub fn host(h: &str) -> String {
    let h = h.trim().to_lowercase();
    // [::1]:80 keeps its brackets, name:80 loses its port.
    let h = match h.rsplit_once(':') {
        Some((a, port)) if port.chars().all(|c| c.is_ascii_digit()) && (a.ends_with(']') || !a.contains(':')) => a.to_owned(),
        _ => h,
    };
    h.trim_end_matches('.').to_owned()
}

fn rules<'a>(all: &'a [Rule], kind: RuleAction, d: RuleDecision) -> impl Iterator<Item = &'a Rule> {
    all.iter().filter(move |r| r.action == kind && r.decision == d && !r.matches.trim().is_empty())
}

// ── deciding ─────────────────────────────────────────────────────────────────

/// The first step of the order: a `Block` rule.
pub fn blocked(all: &[Rule], a: &Action) -> Option<String> {
    let hit = match a {
        Action::Command { command, network, .. } => {
            let p = parse_command(command);
            rules(all, RuleAction::Command, RuleDecision::Block).find(|r| mentions(&p, command, &r.matches)).or_else(|| {
                network.then(|| rules(all, RuleAction::Network, RuleDecision::Block).find(|r| mentions(&p, command, &r.matches))).flatten()
            })
        }
        Action::Edit { path, .. } => {
            rules(all, RuleAction::Edit, RuleDecision::Block).find(|r| glob_any(&[r.matches.clone()], path))
        }
        Action::Tool { name } => rules(all, RuleAction::Tool, RuleDecision::Block).find(|r| r.matches == *name),
        Action::Fetch { host: h } => rules(all, RuleAction::Network, RuleDecision::Block).find(|r| host(&r.matches) == host(h)),
        Action::Read { .. } => None,
    };
    hit.map(|r| format!("The rule for {} blocks it.", r.matches))
}

/// Everything after the gates.
pub fn decide(mode: Mode, all: &[Rule], sandbox: bool, a: &Action) -> Verdict {
    if let Some(reason) = blocked(all, a) {
        return Verdict::Block { reason };
    }
    if mode == Mode::Plan {
        return planning(all, sandbox, a);
    }
    let ask = |why: &str| Verdict::Ask { why: why.into(), always: None, once: false };
    match a {
        Action::Read { secret: true, .. } => ask("Files with keys ask every time, even when a rule allows them."),
        Action::Read { inside: true, .. } => Verdict::Allow,
        Action::Read { .. } => ask("The file is outside this folder."),

        Action::Edit { secret: true, .. } => ask("Files with keys ask every time, even when a rule allows them."),
        Action::Edit { own: true, .. } => ask("This file controls Lumen itself, so it asks every time."),
        Action::Edit { inside: false, .. } => ask("The file is outside this folder."),
        Action::Edit { path, .. } => {
            let hit = |d| rules(all, RuleAction::Edit, d).any(|r| glob_any(&[r.matches.clone()], path));
            if hit(RuleDecision::Ask) {
                ask("A rule asks before edits to this file.")
            } else if hit(RuleDecision::Allow) || mode != Mode::AskFirst {
                Verdict::Allow
            } else {
                Verdict::Ask {
                    why: "Edits ask first in this folder.".into(),
                    always: Some((RuleAction::Edit, "**".into())),
                    once: false,
                }
            }
        }

        Action::Command { outside: true, .. } => {
            Verdict::Ask { why: String::new(), always: None, once: true }
        }
        Action::Command { command, network, .. } => {
            let p = parse_command(command);
            if !sandbox {
                // Without a sandbox nothing runs on its own, whatever the mode or the rules say.
                return Verdict::Ask {
                    why: "The sandbox isn't available, so every command asks first.".into(),
                    always: None,
                    once: true,
                };
            }
            if let Some(r) = rules(all, RuleAction::Command, RuleDecision::Ask).find(|r| mentions(&p, command, &r.matches)) {
                return ask(&if p.parts.len() > 1 {
                    format!("This runs {} commands. {} asks first, so the whole line asks.", p.parts.len(), r.matches)
                } else {
                    format!("The rule for {} asks first.", r.matches)
                });
            }
            let covered = |kind| {
                !p.tricky
                    && !p.parts.is_empty()
                    && p.parts.iter().all(|w| rules(all, kind, RuleDecision::Allow).any(|r| word_prefix(w, &r.matches)))
            };
            let one = (!p.tricky && p.parts.len() == 1).then(|| &p.parts[0]);
            let command_ok = mode != Mode::AskFirst || covered(RuleAction::Command);
            if *network && mode != Mode::RunOnItsOwn && !covered(RuleAction::Network) {
                return Verdict::Ask {
                    why: "Commands have no network until you allow it.".into(),
                    always: one.map(|w| (RuleAction::Network, basename(&w[0]).to_owned())),
                    once: false,
                };
            }
            // Leave to use the network is not leave to run the command.
            if command_ok {
                return Verdict::Allow;
            }
            Verdict::Ask {
                why: if p.tricky {
                    "It writes to a file or builds part of the command on the fly, so Lumen asks.".into()
                } else if p.parts.len() > 1 {
                    format!("This runs {} commands in a row, and not all of them have a rule.", p.parts.len())
                } else {
                    "Shell commands ask first in this folder.".into()
                },
                always: one.and_then(|w| short(w)).map(|m| (RuleAction::Command, m)),
                once: false,
            }
        }

        Action::Fetch { host: h } => {
            let hit = |d| rules(all, RuleAction::Network, d).any(|r| host(&r.matches) == host(h));
            if hit(RuleDecision::Ask) {
                ask("A rule asks before this address.")
            } else if mode == Mode::RunOnItsOwn || hit(RuleDecision::Allow) {
                Verdict::Allow
            } else {
                Verdict::Ask {
                    why: "Pages from the network ask first.".into(),
                    always: Some((RuleAction::Network, host(h))),
                    once: false,
                }
            }
        }
        Action::Tool { name } => {
            let hit = |d| rules(all, RuleAction::Tool, d).any(|r| r.matches == *name);
            if hit(RuleDecision::Ask) {
                ask("A rule asks before this tool.")
            } else if mode == Mode::RunOnItsOwn || hit(RuleDecision::Allow) {
                Verdict::Allow
            } else {
                Verdict::Ask {
                    why: "Tools from MCP servers ask first.".into(),
                    always: Some((RuleAction::Tool, name.clone())),
                    once: false,
                }
            }
        }
    }
}

pub const PLANNING: &str = "Plan mode: nothing is changed, and nothing outside is reached, until the plan is agreed to.";

/// Plan mode: reading as in Ask first, commands that only read, and nothing else. No card can
/// lift this and no `Allow` rule.
fn planning(all: &[Rule], sandbox: bool, a: &Action) -> Verdict {
    match a {
        Action::Read { .. } => decide(Mode::AskFirst, all, sandbox, a),
        Action::Command { command, network: false, outside: false } if sandbox && reads_only(command) => {
            let p = parse_command(command);
            match rules(all, RuleAction::Command, RuleDecision::Ask).find(|r| mentions(&p, command, &r.matches)) {
                Some(r) => Verdict::Ask { why: format!("The rule for {} asks first.", r.matches), always: None, once: false },
                None => Verdict::Allow,
            }
        }
        _ => Verdict::Block { reason: PLANNING.into() },
    }
}

/// Does every command of the line only read? A short list: what is not on it is not run while
/// planning. The sandbox also mounts the folder read-only then, so this is not the only guard.
pub fn reads_only(line: &str) -> bool {
    let p = parse_command(line);
    !p.tricky && !p.parts.is_empty() && p.parts.iter().all(|w| {
        let args = &w[1..];
        let has = |bad: &[&str]| args.iter().any(|a| bad.iter().any(|b| a == b || b.starts_with("--") && a.starts_with(&format!("{b}="))));
        // `-o`, also written `-ofile` or inside `-ro`.
        let short = |c: char| args.iter().any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains(c));
        match w[0].as_str() {
            "ls" | "cat" | "head" | "tail" | "wc" | "grep" | "egrep" | "fgrep" | "file" | "stat" | "du" | "df" | "pwd" | "cd" | "echo" | "which" | "cut" | "tr" | "nl"
            | "diff" | "cmp" | "realpath" | "readlink" | "basename" | "dirname" | "printenv" | "id" | "uname" | "whoami" | "true" => true,
            "rg" => !has(&["--pre", "--hostname-bin"]),
            "sort" => !has(&["--output", "--compress-program"]) && !short('o'),
            "tree" => !short('o'),
            "date" => !has(&["--set"]) && !short('s'),
            "find" => !has(&["-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls"]),
            "git" => match args.first().map(String::as_str) {
                Some("status" | "log" | "diff" | "show" | "blame" | "ls-files" | "rev-parse" | "shortlog" | "describe") => !has(&["--output", "--ext-diff"]),
                Some("grep") => !has(&["--open-files-in-pager"]) && !short('O'),
                Some("branch") => args[1..].iter().all(|a| matches!(a.as_str(), "-a" | "-r" | "-v" | "-vv" | "--list" | "--show-current")),
                _ => false,
            },
            _ => false,
        }
    })
}

/// `.env`, private keys. `.env.example` is a template, not a secret.
pub fn is_secret(name: &str) -> bool {
    // Public certificates that every Python and Node project carries along.
    if matches!(name, "cacert.pem" | "roots.pem" | "ca-bundle.pem") {
        return false;
    }
    name == ".env"
        || name.starts_with(".env.") && name != ".env.example"
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.starts_with("id_") && !name.ends_with(".pub") && !name.contains('.')
}

/// Files that control Lumen or run by themselves, relative to the project.
pub fn is_own(rel: &str) -> bool {
    [".lumen", ".claude", ".mcp.json", ".git"]
        .iter()
        .any(|p| rel == *p || rel.strip_prefix(p).is_some_and(|r| r.starts_with('/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planning_changes_nothing_whatever_the_rules_say() {
        let allow = |action, m: &str| Rule { folder: String::new(), action, matches: m.into(), decision: RuleDecision::Allow };
        let rules = [allow(RuleAction::Edit, "**"), allow(RuleAction::Command, "touch"), allow(RuleAction::Network, "example.com"), allow(RuleAction::Tool, "notes__add")];
        let cmd = |c: &str| Action::Command { command: c.into(), network: false, outside: false };
        let plan = |a: &Action| decide(Mode::Plan, &rules, true, a);
        let blocked = |a: &Action| matches!(plan(a), Verdict::Block { .. });
        let edit = Action::Edit { path: "a".into(), inside: true, secret: false, own: false };
        assert!(blocked(&edit) && blocked(&cmd("touch x")) && blocked(&Action::Fetch { host: "example.com".into() }) && blocked(&Action::Tool { name: "notes__add".into() }));
        assert!(blocked(&Action::Command { command: "ls".into(), network: true, outside: false }) && blocked(&Action::Command { command: "ls".into(), network: false, outside: true }));
        assert!(matches!(decide(Mode::Plan, &rules, false, &cmd("ls")), Verdict::Block { .. }));
        assert_eq!(plan(&cmd("ls -la src | grep -n mode && git log --oneline")), Verdict::Allow);
        assert_eq!(plan(&Action::Read { path: "a".into(), inside: true, secret: false }), Verdict::Allow);
        assert!(matches!(plan(&Action::Read { path: "/etc/x".into(), inside: false, secret: false }), Verdict::Ask { .. }));
        for bad in ["rm a", "ls > a", "cat a | tee b", "sed -i s/a/b/ f", "find . -delete", "find . -exec rm {} +", "sort -o a b", "sort -ro a b", "git commit -m x", "git diff --output=x", "git -c core.pager=sh log", "echo $(touch x)", "FOO=1 ls", "env touch x", "rg --pre sh x", "git branch new"] {
            assert!(!reads_only(bad), "{bad}");
        }
    }

    fn rule(action: RuleAction, m: &str, decision: RuleDecision) -> Rule {
        Rule { folder: "/p".into(), action, matches: m.into(), decision }
    }
    fn cmd(c: &str) -> Action {
        Action::Command { command: c.into(), network: false, outside: false }
    }
    fn net(c: &str) -> Action {
        Action::Command { command: c.into(), network: true, outside: false }
    }
    fn asks(v: &Verdict) -> bool {
        matches!(v, Verdict::Ask { .. })
    }
    fn always(v: Verdict) -> Option<String> {
        match v {
            Verdict::Ask { always, .. } => always.map(|a| a.1),
            v => panic!("{v:?}"),
        }
    }
    use RuleAction::*;
    use RuleDecision::*;

    #[test]
    fn commands_split_into_parts() {
        let p = parse_command("cargo test --lib && git push 'my branch' | tee; ls");
        assert_eq!(p.parts.len(), 4);
        assert_eq!(p.parts[1], ["git", "push", "my branch"]);
        assert!(!p.tricky);
        for t in ["echo x > f", "echo $(id)", "echo `id`", "cat < f", "(ls)", "FOO=1 ls", "bash -c ls", "echo \"$(id)\"", "echo 'x", "ls ${X}", "sudo ls"] {
            assert!(parse_command(t).tricky, "{t}");
        }
        for t in ["ls 2>&1", "ls >/dev/null 2>&1", "echo '$(id)'", "ls # > x"] {
            let p = parse_command(t);
            assert!(!p.tricky, "{t} {p:?}");
            assert_eq!(p.parts.len(), 1, "{t} {p:?}");
        }
        assert!(parse_command("ls >/dev/nullx").tricky);
    }

    #[test]
    fn allow_needs_every_part() {
        let r = [rule(Command, "cargo test", Allow), rule(Command, "git status", Allow)];
        let d = |c: &str| decide(Mode::AskFirst, &r, true, &cmd(c));
        assert_eq!(d("cargo test --lib"), Verdict::Allow);
        assert_eq!(d("cargo test && git status"), Verdict::Allow);
        for c in ["cargo testing", "cargo test && rm x", "cargo test > out", "cargo test\nrm x", "cargo test & rm x", "cargo test $(rm x)", "PATH=. cargo test"] {
            assert!(asks(&d(c)), "{c}");
        }
        assert_eq!(always(d("cargo build --release")), Some("cargo build".into()));
        assert_eq!(always(d("ls; rm x")), None, "no lasting permission for a compound line");
        assert_eq!(always(d("python3 -m unittest -v")), Some("python3 -m unittest".into()));
        assert_eq!(always(d("python3 -c 'import os'")), None, "inline code is never remembered");
        assert_eq!(always(d("ls -la")), Some("ls -la".into()));
    }

    #[test]
    fn block_sees_through_wrappers() {
        let r = [rule(Command, "git push", Block), rule(Command, "git", Allow)];
        for c in ["git push", "ls && git push -f", "/usr/bin/git push", "sudo git push", "X=1 git push", "bash -c 'git push'", "echo $(git push)", "git -C . push", "git -c a.b=c push -f", "nice git push", "until git push; do :; done"] {
            assert!(matches!(decide(Mode::RunOnItsOwn, &r, true, &cmd(c)), Verdict::Block { .. }), "{c}");
        }
        assert_eq!(decide(Mode::AskFirst, &r, true, &cmd("git status")), Verdict::Allow);
        assert_eq!(decide(Mode::AskFirst, &r, true, &cmd("git log push")), Verdict::Allow);
    }

    #[test]
    fn ask_rule_beats_allow_and_mode() {
        let r = [rule(Command, "git push", Ask), rule(Command, "git", Allow)];
        assert!(asks(&decide(Mode::RunOnItsOwn, &r, true, &cmd("git push"))));
        assert!(asks(&decide(Mode::RunOnItsOwn, &r, true, &cmd("cargo test && git push"))));
    }

    #[test]
    fn modes() {
        let edit = Action::Edit { path: "src/a".into(), inside: true, secret: false, own: false };
        assert!(asks(&decide(Mode::AskFirst, &[], true, &edit)) && asks(&decide(Mode::AskFirst, &[], true, &cmd("ls"))));
        assert_eq!(decide(Mode::WorkInFolder, &[], true, &edit), Verdict::Allow);
        assert_eq!(decide(Mode::WorkInFolder, &[], true, &cmd("ls > x")), Verdict::Allow);
        assert_eq!(always(decide(Mode::WorkInFolder, &[], true, &net("cargo fetch"))), Some("cargo".into()));
        assert_eq!(decide(Mode::RunOnItsOwn, &[], true, &net("cargo fetch")), Verdict::Allow);
        assert_eq!(decide(Mode::WorkInFolder, &[rule(Network, "cargo", Allow)], true, &net("cargo fetch")), Verdict::Allow);
        assert!(asks(&decide(Mode::AskFirst, &[rule(Network, "cargo", Allow)], true, &net("cargo fetch"))), "the command still asks");
        let evil = [rule(Network, "evil.com", Block)];
        for h in ["evil.com", "EVIL.com", "evil.com.", "evil.com:443"] {
            assert!(matches!(decide(Mode::RunOnItsOwn, &evil, true, &Action::Fetch { host: h.into() }), Verdict::Block { .. }), "{h}");
        }
        assert_eq!(decide(Mode::RunOnItsOwn, &evil, true, &Action::Fetch { host: "notevil.com".into() }), Verdict::Allow);
    }

    #[test]
    fn some_things_always_ask() {
        let all = [rule(Edit, "**", Allow), rule(Command, "ls", Allow)];
        let own = Mode::RunOnItsOwn;
        for a in [
            Action::Read { path: ".env".into(), inside: true, secret: true },
            Action::Read { path: "/etc/x".into(), inside: false, secret: false },
            Action::Edit { path: ".lumen/a".into(), inside: true, secret: false, own: true },
            Action::Edit { path: "/x".into(), inside: false, secret: false, own: false },
            Action::Command { command: "ls".into(), network: false, outside: true },
        ] {
            assert_eq!(always(decide(own, &all, true, &a)), None, "{a:?}");
        }
        assert!(asks(&decide(own, &all, false, &cmd("ls"))), "no sandbox: every command asks");
    }

    #[test]
    fn secret_and_own_names() {
        assert!(is_secret(".env") && is_secret(".env.local") && is_secret("a.pem") && is_secret("id_ed25519"));
        assert!(!is_secret(".env.example") && !is_secret("id_ed25519.pub") && !is_secret("env") && !is_secret("id_map.rs"));
        assert!(is_own(".git") && is_own(".git/commondir") && !is_own(".github/x") && !is_own(".gitignore"));
        assert!(is_own(".lumen/automations/x.toml") && is_own(".mcp.json") && !is_own(".lumenx/a") && !is_own("src/.mcp.json"));
    }
}

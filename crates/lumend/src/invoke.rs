//! A skill or command the user calls with `/name words`: the words go into its placeholders,
//! and its !`command` lines run before it is sent.

use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use lumen_proto::*;

use crate::{
    automations::{self, Stop},
    core::Core,
    policy::{self, Action, Verdict},
    sandbox, tools, trust,
};

/// Arguments split like a shell would: quotes keep words together.
pub fn words(s: &str) -> Vec<String> {
    let (mut out, mut word, mut open) = (vec![], String::new(), false);
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '\'' | '"' => {
                open = true;
                while let Some(x) = it.next().filter(|x| *x != c) {
                    match x {
                        '\\' if c == '"' => word.extend(it.next()),
                        x => word.push(x),
                    }
                }
            }
            '\\' => {
                open = true;
                word.extend(it.next());
            }
            c if c.is_whitespace() => {
                if std::mem::take(&mut open) {
                    out.push(std::mem::take(&mut word));
                }
            }
            c => {
                open = true;
                word.push(c);
            }
        }
    }
    if open {
        out.push(word);
    }
    out
}

/// `$ARGUMENTS`, `$ARGUMENTS[N]`, `$N`, `\$N` and `${CLAUDE_…}`, in one pass: what is put in is
/// not looked at again. → (text, whether a placeholder got some of the words)
pub fn fill(text: &str, args: &str, dir: &Path, project: &str) -> (String, bool) {
    let list = words(args);
    let dir = dir.display().to_string();
    let (mut out, mut used, mut rest) = (String::with_capacity(text.len()), false, text);
    // The number at the start of `s` and how long it is.
    let number = |s: &str| {
        let n = s.bytes().take_while(u8::is_ascii_digit).count();
        Some((s[..n].parse::<usize>().ok()?, n))
    };
    while let Some(at) = rest.find('$') {
        let (head, tail) = rest.split_at(at);
        let after = &tail[1..];
        let token = after.starts_with("ARGUMENTS") || number(after).is_some();
        // One backslash before a placeholder keeps it as written; two do not.
        if token && head.ends_with('\\') && !head.ends_with("\\\\") {
            out += &head[..head.len() - 1];
            out.push('$');
            rest = after;
            continue;
        }
        out += head;
        let indexed = |n: usize| list.get(n).map(String::as_str);
        let (put, len): (Option<&str>, usize) = if after.starts_with("{CLAUDE_SKILL_DIR}") {
            (Some(&dir), "{CLAUDE_SKILL_DIR}".len())
        } else if after.starts_with("{CLAUDE_PROJECT_DIR}") {
            (Some(project), "{CLAUDE_PROJECT_DIR}".len())
        } else if let Some(more) = after.strip_prefix("ARGUMENTS") {
            match more.strip_prefix('[').and_then(number).filter(|(_, len)| more[1 + len..].starts_with(']')) {
                Some((n, len)) => {
                    let v = indexed(n);
                    used |= v.is_some();
                    (v, "ARGUMENTS[]".len() + len)
                }
                None => {
                    used |= !args.is_empty();
                    (Some(args), "ARGUMENTS".len())
                }
            }
        } else if let Some((n, len)) = number(after) {
            let v = indexed(n);
            used |= v.is_some();
            (v, len)
        } else {
            (None, 0)
        };
        match put {
            Some(v) => out += v,
            // A placeholder without its argument stays as written.
            None => out += &tail[..1 + len],
        }
        rest = &after[len..];
    }
    out += rest;
    (out, used)
}

/// The !`command` lines and ```` ```! ```` blocks of a skill: (where in the text, the command).
/// Inside an ordinary code block they are only an example.
pub fn commands_in(text: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let mut out = vec![];
    // The open block: where it began and, for ```!, the lines so far.
    let mut block: Option<(usize, Option<String>)> = None;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let t = line.trim();
        match &mut block {
            Some((from, lines)) if t.starts_with("```") => {
                if let Some(l) = lines.take() {
                    out.push((*from..at + line.trim_end_matches('\n').len(), l.trim().to_owned()));
                }
                block = None;
            }
            Some((_, lines)) => {
                if let Some(l) = lines {
                    *l += line;
                }
            }
            None if t.starts_with("```") => block = Some((at, t.starts_with("```!").then(String::new))),
            None => {
                let mut from = 0;
                while let Some(i) = line[from..].find("!`").map(|i| i + from) {
                    let body = &line[i + 2..];
                    let Some(end) = body.find('`') else { break };
                    if line[..i].chars().next_back().is_none_or(char::is_whitespace) && !body[..end].trim().is_empty() {
                        out.push((at + i..at + i + 3 + end, body[..end].to_owned()));
                    }
                    from = i + 3 + end;
                }
            }
        }
        at += line.len();
    }
    out
}

/// Commands that come with the program. Their texts reach the model only when called; a skill or
/// command of the user's with the same name takes their place.
const BUILT_IN: [(&str, &str); 4] = [
    ("init", include_str!("../commands/init.md")),
    ("review", include_str!("../commands/review.md")),
    ("security-review", include_str!("../commands/security-review.md")),
    ("simplify", include_str!("../commands/simplify.md")),
];

fn built_in(name: &str, args: &str) -> Option<String> {
    let text = BUILT_IN.iter().find(|c| c.0 == name)?.1;
    let more = if args.is_empty() { String::new() } else { format!("\n\nThe user adds: {args}") };
    Some(format!("Skill {name}, built in:\n{}{more}", text.trim_end()))
}

/// What `/name words` sends instead. `None`: there is no such skill, so it is a plain message.
pub fn user(core: &Arc<Core>, chat: &str, name: &str, args: &str, stops: u64) -> Option<Result<String, Stop>> {
    let found = core.with_quiet(|st| {
        let project = st.chats.get(chat)?.project.clone();
        let i = st.lib(&project).items.into_iter().find(|i| i.skill && i.active && !i.by_model_only && i.name == name)?;
        Some((project, i))
    });
    let Some((project, i)) = found else { return built_in(name, args).map(Ok) };
    let file = Path::new(&i.path);
    let dir = file.parent()?;
    let body = crate::library::front(i.body.as_deref()?).1;
    let found = commands_in(body);
    let stop = |reason: String| Stop { reason, name: i.name.clone(), path: i.path.clone() };
    if !found.is_empty() && !may_run(core, &i, &project) {
        return Some(Err(stop("It runs commands, and this folder's files are not trusted yet.".into())));
    }
    let (mut out, mut used, mut from) = (String::new(), false, 0);
    for (range, command) in found {
        let (text, u) = fill(&body[from..range.start], args, dir, &project);
        out += &text;
        let (command, c) = fill(&command, args, dir, &project);
        used |= u | c;
        match run(core, chat, &project, dir, &command, stops) {
            Ok(said) => out += &said,
            Err(Failed::Check(b)) => return Some(Err(b)),
            Err(Failed::Said(why)) => return Some(Err(stop(format!("`{command}` {why}")))),
        }
        from = range.end;
    }
    let (text, u) = fill(&body[from..], args, dir, &project);
    out += &text;
    used |= u;
    tools::note_skill(core, chat, &i, &out, &format!("You asked with /{name}"));
    let mut sent = format!("Skill {name}, from {}:\n{out}", dir.display());
    if !used {
        sent += &format!("\n\n{}", if args.is_empty() { "Do what this skill describes." } else { args });
    }
    Some(Ok(sent))
}

/// The user's own files may run commands; a project's and an extension's only as they were trusted.
fn may_run(core: &Core, i: &LibItem, project: &str) -> bool {
    let trusted = || core.st.lock().unwrap().projects.get(project).is_some_and(|k| k.trust == Trust::Trusted);
    let approved = |root: &Path| {
        let rel = Path::new(&i.path).strip_prefix(root).ok().map(|p| p.display().to_string());
        rel.is_some_and(|rel| trust::read(root).and_then(|mut f| f.remove(&rel)) == i.body)
    };
    match i.place {
        Place::Personal => true,
        Place::Project => trusted() && approved(Path::new(project)),
        Place::Extension => {
            let root = Path::new(&i.path).ancestors().find(|d| d.join("extension.toml").exists());
            root.is_some_and(|d| approved(d) && (!d.starts_with(project) || trusted()))
        }
    }
}

enum Failed {
    /// The user's check said no.
    Check(Stop),
    Said(String),
}

/// How long one command may take.
const LIMIT: Duration = Duration::from_secs(120);

/// One command of a skill: in the sandbox, without network and without a question.
fn run(core: &Arc<Core>, chat: &str, project: &str, dir: &Path, command: &str, stops: u64) -> Result<String, Failed> {
    let (rules, ok) = {
        let st = core.st.lock().unwrap();
        (st.set.rules_for(project), st.sandbox.ok)
    };
    if !ok {
        return Err(Failed::Said("did not run: the sandbox isn't available.".into()));
    }
    let action = Action::Command { command: command.into(), network: false, outside: false };
    // The most permissive mode: what still says no here is a rule.
    match policy::decide(Mode::RunOnItsOwn, &rules, true, &action) {
        Verdict::Allow => {}
        Verdict::Block { reason } => return Err(Failed::Said(format!("did not run. {reason}"))),
        Verdict::Ask { why, .. } => return Err(Failed::Said(format!("did not run: a command inside a skill cannot ask. {why}"))),
    }
    automations::gate(core, project, chat, "tool.before", "bash", command, None).map_err(Failed::Check)?;
    let said = |e: String| Failed::Said(format!("did not run. {e}"));
    let env = vec![("CLAUDE_SKILL_DIR".to_owned(), dir.display().to_string()), ("CLAUDE_PROJECT_DIR".into(), project.to_owned())];
    let line = format!("exec 2>&1\n{command}");
    let job = sandbox::Job { project: Path::new(project), line: &line, network: false, show: vec![dir.to_owned()], clean_home: true, env };
    let mut cmd = sandbox::command(&job).map_err(|e| said(format!("{e:#}")))?;
    let path = paths::data().join("out").join(format!("skill-{}.txt", core.with(|st| st.id())));
    let file = fs::File::create(&path).map_err(|e| said(e.to_string()))?;
    let mut child = cmd.stdout(file).spawn().map_err(|e| said(e.to_string()))?;
    let until = Instant::now() + LIMIT;
    let code = loop {
        if let Some(st) = child.try_wait().map_err(|e| said(e.to_string()))? {
            break Ok(st.code());
        }
        let stopped = tools_stopped(core, chat, stops);
        if stopped || Instant::now() > until {
            // SAFETY: kill(2) on the group created for this child, which is not reaped yet.
            unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
            let _ = child.wait();
            break Err(if stopped { "was stopped." } else { "did not finish in 2 minutes." });
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    sandbox::git_guard(Path::new(project));
    let out = fs::read(&path).map(|b| String::from_utf8_lossy(&b).trim_end().to_owned()).unwrap_or_default();
    let _ = fs::remove_file(&path);
    let out = tools::cut(&out, 30_000);
    match code {
        Ok(Some(0)) => Ok(out),
        Ok(c) => Err(Failed::Said(format!("failed (code {}). {}", c.unwrap_or(-1), tools::cut(&out, 2000)).trim().to_owned())),
        Err(why) => Err(Failed::Said(why.into())),
    }
}

fn tools_stopped(core: &Core, chat: &str, stops: u64) -> bool {
    crate::turn::stops(core, chat) != stops
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_go_where_they_are_asked_for() {
        assert_eq!(words(r#""hello world" second 'a "b"' c\ d """#), ["hello world", "second", r#"a "b""#, "c d", ""]);
        let f = |t: &str, a: &str| fill(t, a, Path::new("/s"), "/p");
        assert_eq!(f("$0|$1|$2|$ARGUMENTS[1]|$ARGUMENTS", "\"x y\" z"), ("x y|z|$2|z|\"x y\" z".into(), true));
        assert_eq!(f(r"costs \$1.00, \\$0, \$x $HOME ${CLAUDE_SKILL_DIR} ${CLAUDE_PROJECT_DIR}", "a"), (r"costs $1.00, \\a, \$x $HOME /s /p".into(), true));
        // What is put in is not expanded again.
        assert_eq!(f("say $0", "'$ARGUMENTS'"), ("say $ARGUMENTS".into(), true));
        assert_eq!(f("no place", "words"), ("no place".into(), false));
        assert_eq!(f("$3 only", "one"), ("$3 only".into(), false));
        assert_eq!(f("[$ARGUMENTS]", ""), ("[]".into(), false));
    }

    #[test]
    fn commands_are_found_where_they_would_run() {
        let text = "Diff: !`git diff`\nnot KEY=!`x` here\n```\n!`example`\n```\n```!\nls\npwd\n```\n!`a` and !`b`\n";
        let found = commands_in(text);
        assert_eq!(found.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["git diff", "ls\npwd", "a", "b"]);
        assert_eq!(&text[found[0].0.clone()], "!`git diff`");
        assert_eq!(&text[found[1].0.clone()], "```!\nls\npwd\n```");
    }
}

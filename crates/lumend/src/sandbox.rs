//! Commands run through bubblewrap. What a command can see is listed in [`command`].
//!
//! If bubblewrap does not start, nothing runs: there is no quiet way around it.

use std::{
    ffi::OsString,
    fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result};
use lumen_proto::{Sandbox, paths};

use crate::policy::is_secret;

pub struct Job<'a> {
    pub project: &'a Path,
    pub line: &'a str,
    pub network: bool,
    /// Extra read-only folders: an automation's or an extension's own.
    pub show: Vec<PathBuf>,
    /// Checks get an empty home. The project's own one is writable for the model, and a
    /// `~/.jqrc` planted there could change what a check sees.
    pub clean_home: bool,
    pub env: Vec<(String, String)>,
}

fn bwrap() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LUMEN_BWRAP") {
        return Some(p.into());
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join("bwrap")).find(|p| p.is_file())
}

/// Run a real command in it once: a bwrap that exists may still be refused by the kernel.
pub fn check() -> Sandbox {
    let dir = paths::data().join("sandbox-check");
    if let Err(e) = fs::create_dir_all(&dir) {
        return Sandbox { ok: false, detail: e.to_string() };
    }
    let job = Job { project: &dir, line: "echo ok", network: false, show: vec![], clean_home: true, env: vec![] };
    match command(&job).and_then(|mut c| c.output().context("bubblewrap did not start")) {
        Ok(o) if o.status.success() && o.stdout.starts_with(b"ok") => Sandbox { ok: true, detail: String::new() },
        Ok(o) => Sandbox { ok: false, detail: String::from_utf8_lossy(&o.stderr).trim().to_owned() },
        Err(e) => Sandbox { ok: false, detail: format!("{e:#}") },
    }
}

/// Entries of the user's PATH that exist inside: system folders, and profile links resolved
/// into the Nix store (`~/.nix-profile/bin` is under the hidden home).
fn path_var() -> OsString {
    let mut out: Vec<PathBuf> = vec![];
    for d in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let visible = |p: &Path| ["/nix/store", "/run/current-system", "/usr", "/bin", "/sbin"].iter().any(|r| p.starts_with(r));
        let d = if visible(&d) { Some(d) } else { fs::canonicalize(&d).ok().filter(|p| visible(p)) };
        if let Some(d) = d
            && !out.contains(&d)
        {
            out.push(d);
        }
    }
    std::env::join_paths(out).unwrap_or_default()
}

/// Secrets inside the project. No folder is skipped: a command may move `web/` with its `.env`
/// into `target/`. `left` bounds the work; when it runs out the answer is an error, never a
/// list that may be short.
fn secrets(dir: &Path, left: &mut u32, out: &mut Vec<PathBuf>) -> Result<()> {
    let Ok(list) = fs::read_dir(dir) else { return Ok(()) };
    for e in list.flatten() {
        *left = left.checked_sub(1).context("The folder has too many files to look for keys in it")?;
        let name = e.file_name();
        let name = name.to_string_lossy();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            secrets(&e.path(), left, out)?;
        } else if is_secret(&name) {
            // A link is followed: hiding the link would leave its target readable.
            if let Ok(real) = fs::canonicalize(e.path())
                && real.is_file()
            {
                out.push(real);
            }
        }
    }
    Ok(())
}

/// Lumen's own files where they really are: the folders may be links into a dotfiles
/// repository, which may itself be the open project.
pub fn own_places() -> Vec<PathBuf> {
    let c = paths::config();
    let inside = ["automations", "extensions", "rules", "skills", "commands", "agents", "output-styles", "settings.toml", "AGENTS.md", "mcp.json"].map(|n| c.join(n));
    let claude = paths::claude();
    let mut v: Vec<PathBuf> =
        [c, claude.join("skills"), claude.join("commands"), claude.join("agents"), claude.join("output-styles"), claude.join("rules"), claude.join("CLAUDE.md"), claude].into_iter().chain(inside).filter_map(|p| fs::canonicalize(p).ok()).collect();
    v.sort();
    v.dedup();
    v
}

/// Files that make git run something of the model's choosing when the user next calls it.
/// Those that exist are read-only in the sandbox. Those that do not cannot be held shut from
/// inside, so this looks for new ones and moves them out of git's way. Returns what it found.
pub fn git_guard(project: &Path) -> Vec<String> {
    let git = project.join(".git");
    let mut found = vec![];
    // The main `.git` of a repository never has these; a worktree's private folder does, and
    // that one lies elsewhere.
    let worktrees = fs::read_to_string(git.join("config")).unwrap_or_default().to_lowercase().contains("worktreeconfig");
    for n in ["commondir", "config.worktree"] {
        let p = git.join(n);
        if git.is_dir() && p.symlink_metadata().is_ok() && !(n == "config.worktree" && worktrees) {
            let to = git.join(format!("{n}.blocked-by-lumen"));
            if fs::rename(&p, &to).is_ok() || fs::remove_file(&p).is_ok() {
                found.push(format!(".git/{n}"));
            }
        }
    }
    found
}

/// `config` and `hooks` of submodules.
fn module_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
        let p = e.path();
        if p.join("HEAD").is_file() {
            out.extend([p.join("config"), p.join("hooks")]);
        }
        if depth > 0 {
            module_files(&p, depth - 1, out);
        }
    }
}

/// The main `.git` folder of a worktree (`.git` is then a file: `gitdir: /main/.git/worktrees/x`).
fn worktree_git(project: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(project.join(".git")).ok()?;
    let dir = PathBuf::from(text.strip_prefix("gitdir:")?.trim());
    let main = dir.parent()?.parent()?;
    // Only the real thing: a planted `.git` file must not open some other folder.
    (main.file_name()? == ".git" && main.join("HEAD").is_file() && dir.join("gitdir").is_file()
        && fs::read_to_string(dir.join("gitdir")).ok()?.trim() == project.join(".git").to_str()?)
    .then(|| main.to_owned())
}

/// A folder's own home: caches of cargo and npm live there, not in the real home.
fn project_home(project: &Path) -> PathBuf {
    let name: String =
        project.to_string_lossy().chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect();
    paths::data().join("homes").join(name)
}

pub fn command(job: &Job) -> Result<Command> {
    command_with(job, false)
}

/// `read_only`: the project cannot be written, its `.git` neither.
pub fn command_with(job: &Job, read_only_project: bool) -> Result<Command> {
    let bind = if read_only_project { "--ro-bind" } else { "--bind" };
    let bwrap = bwrap().context("bubblewrap (bwrap) is not installed")?;
    let project = fs::canonicalize(job.project).with_context(|| format!("no folder {}", job.project.display()))?;
    let home = paths::home();
    let phome = project_home(&project);
    fs::create_dir_all(&phome)?;
    // Shown in place of secrets: a file nobody can read.
    let blank = paths::data().join("hidden");
    if !blank.exists() {
        fs::write(&blank, "")?;
        fs::set_permissions(&blank, fs::Permissions::from_mode(0o000))?;
    }

    let mut c = Command::new(bwrap);
    c.args(["--unshare-all", "--die-with-parent", "--new-session", "--clearenv"]);
    if job.network {
        c.arg("--share-net");
    }
    for p in ["/nix/store", "/run/current-system", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc"] {
        c.args(["--ro-bind-try", p, p]);
    }
    if job.network
        && let Ok(real) = fs::canonicalize("/etc/resolv.conf")
        && !real.starts_with("/etc")
    {
        c.arg("--ro-bind-try").arg(&real).arg(&real);
    }
    c.args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    match job.clean_home {
        true => c.arg("--tmpfs").arg(&home),
        false => c.arg("--bind").arg(&phome).arg(&home),
    };
    c.arg("--ro-bind-try").arg(home.join(".gitconfig")).arg(home.join(".gitconfig"));
    c.arg(bind).arg(&project).arg(&project);
    let mut read_only = vec![".lumen", ".claude", ".mcp.json"];
    let mut frozen: Vec<PathBuf> = vec![];
    match worktree_git(&project) {
        // Commits of a worktree land in the main repository's `.git`.
        Some(git) => {
            c.arg(bind).arg(&git).arg(&git);
            frozen.extend([git.join("hooks"), git.join("config"), git.join("config.worktree")]);
            // `gitdir: …` could be pointed at a folder of the model's own.
            read_only.push(".git");
        }
        None => {
            let git = project.join(".git");
            if git.is_dir() && !git.is_symlink() {
                // A mount of its own: it cannot be renamed away with its read-only parts.
                c.arg(bind).arg(&git).arg(&git);
                module_files(&git.join("modules"), 3, &mut frozen);
            }
            read_only.extend([".git/hooks", ".git/config", ".git/config.worktree"]);
        }
    }
    frozen.extend(own_places().into_iter().filter(|p| p.starts_with(&project)));
    frozen.extend(read_only.iter().map(|n| project.join(n)));
    for p in frozen {
        // A link is protected at its far end: that is the place that would change.
        if let Ok(real) = fs::canonicalize(&p) {
            c.arg("--ro-bind").arg(&real).arg(&real);
        }
    }
    for dir in &job.show {
        c.arg("--ro-bind-try").arg(dir).arg(dir);
    }
    let mut hidden = vec![];
    secrets(&project, &mut 1_500_000, &mut hidden)?;
    for s in hidden.iter().filter(|s| s.starts_with(&project)) {
        c.arg("--ro-bind").arg(&blank).arg(s);
    }
    c.arg("--chdir").arg(&project);
    c.arg("--setenv").arg("PATH").arg(path_var());
    c.arg("--setenv").arg("HOME").arg(&home);
    for k in ["LANG", "LC_ALL", "TZ", "TERM", "USER", "LOCALE_ARCHIVE", "TZDIR"] {
        if let Some(v) = std::env::var_os(k) {
            c.arg("--setenv").arg(k).arg(v);
        }
    }
    for f in ["/etc/ssl/certs/ca-certificates.crt"] {
        c.args(["--setenv", "SSL_CERT_FILE", f, "--setenv", "NIX_SSL_CERT_FILE", f]);
    }
    for (k, v) in &job.env {
        c.arg("--setenv").arg(k).arg(v);
    }
    c.args(["--", "sh", "-c"]).arg(job.line);
    c.stdin(Stdio::null()).process_group(0);
    plain_signals(&mut c);
    Ok(c)
}

/// `lumend` blocks SIGTERM and friends for itself; what it starts must get them as usual.
pub fn plain_signals(c: &mut Command) {
    // SAFETY: sigemptyset and sigprocmask are async-signal-safe, which is all that is allowed
    // between fork and exec.
    unsafe {
        c.pre_exec(|| {
            let mut set = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            Ok(())
        });
    }
}

/// Outside the sandbox: only after an "Allow once".
pub fn outside(project: &Path, line: &str) -> Command {
    let mut c = Command::new("sh");
    c.arg("-c").arg(line).current_dir(project).stdin(Stdio::null()).process_group(0);
    plain_signals(&mut c);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One sandbox run per claim of the spec. Needs `bwrap`; without it the test fails loudly
    /// rather than passing for nothing.
    #[test]
    fn a_command_cannot_reach_what_it_should_not() {
        let base = std::env::temp_dir().join(format!("lumen-sbx-{}", std::process::id()));
        // SAFETY: the only test in this binary that touches the environment does it first.
        unsafe { std::env::set_var("LUMEN_HOME", &base) };
        let p = base.join("project");
        for d in [".lumen", ".git/hooks", "sub"] {
            fs::create_dir_all(p.join(d)).unwrap();
        }
        fs::create_dir_all(paths::data()).unwrap();
        for (f, t) in [(".env", "K=topsecret"), ("sub/.env.local", "K=topsecret"), (".env.example", "K=sample"), (".lumen/a.toml", "x"), (".git/config", "c")] {
            fs::write(p.join(f), t).unwrap();
        }
        let run = |line: &str, network: bool| {
            let j = Job { project: &p, line, network, show: vec![], clean_home: false, env: vec![] };
            let o = command(&j).unwrap().output().unwrap();
            (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
        };
        assert_eq!(run("echo hi", false), (true, "hi\n".into()));
        assert!(run("echo x > new && cat new", false).0 && p.join("new").exists());
        for bad in [
            "cat .env", "cat sub/.env.local", "rm -f .env", "mv .env e2", "echo z > .lumen/a.toml", "echo z > .lumen/new",
            "mv .lumen gone", "echo z > .git/config", "echo z > .git/hooks/pre-commit", "exec 3<>/dev/tcp/1.1.1.1/53",
            "cat /run/user/*/bus", "ls /run/user", "ls /nix/var/nix/daemon-socket",
        ] {
            let bad = bad.replace("exec 3", "bash -c 'exec 3").replace("/53", "/53'");
            let (ok, out) = run(&bad, false);
            assert!(!ok && !out.contains("topsecret"), "{bad}: {out}");
        }
        // Moving the folder around a secret or around git's settings.
        for (line, look) in [("mkdir -p target && mv sub target/sub", "cat target/sub/.env.local"), ("true", "mv .git old && echo moved")] {
            run(line, false);
            let (ok, out) = run(look, false);
            assert!(!ok && !out.contains("topsecret") && !out.contains("moved"), "{look}: {out}");
        }
        run("printf /tmp/x > .git/commondir", false);
        assert_eq!(git_guard(&p), [".git/commondir"]);
        assert!(!p.join(".git/commondir").exists());
        run("echo planted > ~/.jqrc", false);
        assert_eq!(run("cat ~/.jqrc", false).1, "planted\n", "caches of a project last");
        let j = Job { project: &p, line: "ls -A ~ | grep -c jqrc", network: false, show: vec![], clean_home: true, env: vec![] };
        assert_eq!(command(&j).unwrap().output().unwrap().stdout, b"0\n", "but a check starts clean");
        assert!(run("cat .env.example", false).1.contains("sample"));
        assert_eq!(fs::read_to_string(p.join(".env")).unwrap(), "K=topsecret");
        assert_eq!(fs::read_to_string(p.join(".lumen/a.toml")).unwrap(), "x");
        run("rm ~/.jqrc", false);
        let (_, home) = run("ls -A ~ | grep -v '^\\(tmp\\|\\.gitconfig\\)$' | head", false);
        assert_eq!(home, "", "the real home is not there");
        let (_, env) = run("env", false);
        assert!(!env.contains("LUMEN_HOME") && !env.contains("SSH_"), "{env}");
        let (_, procs) = run("ls /proc | grep -c '^[0-9]'", false);
        assert!(procs.trim().parse::<u32>().unwrap() < 8, "own process list");
        fs::remove_dir_all(&base).unwrap();
    }
}

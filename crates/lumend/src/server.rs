//! The socket: one thread reads a client's requests, another sends it the state.

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::{UnixListener, UnixStream}},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use lumen_proto::*;

use crate::{automations, core::Core, manage, turn};

#[derive(Default)]
struct View {
    project: String,
    chat: String,
}

pub fn serve(core: Arc<Core>) -> Result<()> {
    let dir = paths::runtime();
    fs::create_dir_all(&dir)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    let path = paths::socket();
    // One daemon per home. The lock is held for as long as the process lives.
    let lock = fs::File::create(dir.join("lumend.lock"))?;
    lock.try_lock().map_err(|_| anyhow::anyhow!("lumend is already running"))?;
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).with_context(|| format!("cannot open {}", path.display()))?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    println!("lumend listens on {}", path.display());
    for s in listener.incoming().flatten() {
        let core = core.clone();
        std::thread::spawn(move || client(core, s));
    }
    drop(lock);
    Ok(())
}

fn client(core: Arc<Core>, s: UnixStream) {
    let Ok(out) = s.try_clone() else { return };
    let out = Arc::new(Mutex::new(out));
    let first = core.st.lock().unwrap().set.recent.first().map(|p| p.display().to_string()).unwrap_or_default();
    let view = Arc::new(Mutex::new(View { project: first, chat: String::new() }));
    let gone = Arc::new(AtomicBool::new(false));
    {
        let (core, out, view, gone) = (core.clone(), out.clone(), view.clone(), gone.clone());
        std::thread::spawn(move || {
            let (mut seen, mut last) = (u64::MAX, vec![]);
            while !gone.load(Ordering::Relaxed) {
                {
                    let t = core.tick.lock().unwrap();
                    let (t, _) = core.changed.wait_timeout_while(t, Duration::from_secs(2), |t| *t == seen).unwrap();
                    seen = *t;
                }
                let (p, c) = {
                    let v = view.lock().unwrap();
                    (v.project.clone(), v.chat.clone())
                };
                let Ok(line) = serde_json::to_vec(&Frame::State { state: Box::new(core.snapshot(&p, &c)) }) else { continue };
                if line != last {
                    if write(&out, &line).is_err() {
                        break;
                    }
                    last = line;
                }
                // A fast stream of words becomes at most 30 frames a second.
                std::thread::sleep(Duration::from_millis(33));
            }
        });
    }
    for line in BufReader::new(s).lines().map_while(Result::ok) {
        let r = match serde_json::from_str::<Request>(&line) {
            Ok(r) => r,
            Err(e) => {
                fail(&out, &format!("lumend did not understand the window: {e}"));
                continue;
            }
        };
        let (core, out, view) = (core.clone(), out.clone(), view.clone());
        // Questions whose answer is for this client alone, and takes a look at much.
        if let Request::Search { text } = &r {
            let (text, out) = (text.clone(), out.clone());
            std::thread::spawn(move || {
                let hits = crate::search::find(&core, &text);
                reply(&out, &Frame::Found { query: text, hits });
            });
            continue;
        }
        if let Request::History { project } = &r {
            reply(&out, &Frame::History { texts: crate::history::said(&core, project) });
            continue;
        }
        if matches!(r, Request::Status) {
            let out = out.clone();
            std::thread::spawn(move || reply(&out, &Frame::Status { checks: crate::status::checks(&core) }));
            continue;
        }
        if let Request::Export { session, file } = &r {
            match crate::export::write(&core, session, file) {
                Ok(name) => reply(&out, &Frame::Told { message: format!("Written to {name}") }),
                Err(e) => fail(&out, &format!("{e:#}")),
            }
            continue;
        }
        let slow = matches!(r, Request::Connect { .. } | Request::Compact { .. } | Request::Branch { .. } | Request::Rewind { .. } | Request::UndoRewind { .. } | Request::RestartServer { .. });
        let go = move || {
            if let Err(e) = handle(&core, &view, r) {
                fail(&out, &format!("{e:#}"));
            }
            core.bump();
        };
        // Order matters for everything else: "open the chat" then "send".
        if slow { drop(std::thread::spawn(go)) } else { go() }
    }
    gone.store(true, Ordering::Relaxed);
    core.bump();
}

fn write(out: &Mutex<UnixStream>, line: &[u8]) -> std::io::Result<()> {
    let mut o = out.lock().unwrap();
    o.write_all(line)?;
    o.write_all(b"\n")
}

fn fail(out: &Mutex<UnixStream>, message: &str) {
    reply(out, &Frame::Error { message: message.into() });
}

fn reply(out: &Mutex<UnixStream>, frame: &Frame) {
    if let Ok(l) = serde_json::to_vec(frame) {
        let _ = write(out, &l);
    }
}

/// A message of the user, to a chat or to a new one.
fn send(core: &Arc<Core>, view: &Mutex<View>, session: Option<String>, text: String, now: bool, images: &[String]) -> Result<()> {
    let id = match session.filter(|s| !s.is_empty()) {
        Some(s) => s,
        None => new_chat(core, view, &text)?,
    };
    manage::wake(core, &id);
    let text = crate::images::keep(core, &id, &text, images)?;
    turn::send(core, &id, &text, now)
}

fn handle(core: &Arc<Core>, view: &Mutex<View>, r: Request) -> Result<()> {
    match r {
        Request::Hello { protocol } => {
            if protocol != PROTOCOL {
                bail!("This window speaks protocol {protocol}, lumend speaks {PROTOCOL}. Restart lumend after an update.");
            }
            Ok(())
        }
        Request::Connect { endpoint, key, use_env } => core.connect(&endpoint, &key, use_env),
        Request::SetModel { session, model } => {
            match session.filter(|s| !s.is_empty()) {
                Some(s) => {
                    core.with(|st| {
                        let had = st.chats.get(&s).map(|c| c.effort.clone()).unwrap_or_default();
                        let effort = st.fit(&model, &had);
                        if let Some(c) = st.chats.get_mut(&s) {
                            (c.model, c.effort) = (model, effort);
                        }
                    });
                    turn::tune(core, &s, None)?;
                }
                None => {
                    core.with(|st| {
                        st.conn.effort = st.fit(&model, &st.conn.effort);
                        st.set.effort = st.conn.effort.clone();
                        st.set.model = model.clone();
                        st.conn.model = model;
                    });
                    core.save_settings()?;
                }
            }
            Ok(())
        }
        Request::SetEffort { session, effort } => match session.filter(|s| !s.is_empty()) {
            Some(s) => {
                core.with(|st| {
                    let model = st.chats.get(&s).map(|c| c.model.clone()).unwrap_or_default();
                    let effort = st.fit(&model, &effort);
                    if let Some(c) = st.chats.get_mut(&s) {
                        c.effort = effort;
                    }
                });
                turn::tune(core, &s, None)
            }
            None => {
                core.with(|st| {
                    st.conn.effort = st.fit(&st.conn.model, &effort);
                    st.set.effort = st.conn.effort.clone();
                });
                core.save_settings()
            }
        },
        Request::StarModel { model, on } => {
            core.with(|st| {
                if on {
                    st.set.starred_models.insert(model.clone());
                    // A favourite that cannot be seen makes no sense.
                    st.set.hidden_models.remove(&model);
                } else {
                    st.set.starred_models.remove(&model);
                }
                st.mark();
            });
            core.save_settings()
        }
        Request::HideModel { model, on } => {
            core.with(|st| {
                if on {
                    st.set.hidden_models.insert(model.clone());
                    st.set.starred_models.remove(&model);
                } else {
                    st.set.hidden_models.remove(&model);
                }
                st.mark();
            });
            core.save_settings()
        }
        Request::FinishFirstRun { mode } => {
            core.with(|st| (st.set.ready, st.set.default_mode) = (true, mode));
            core.save_settings()
        }
        Request::OpenProject { path } => {
            let p = core.open_project(&path)?;
            *view.lock().unwrap() = View { project: p, chat: String::new() };
            Ok(())
        }
        Request::Trust { path, yes } => core.trust(&path, yes),
        Request::StopTrusting { path } => {
            crate::trust::forget(std::path::Path::new(&path));
            core.with(|st| {
                st.set.declined.insert(path.clone().into());
                st.servers.retain(|(p, _), _| *p != path);
            });
            core.save_settings()?;
            core.refresh();
            Ok(())
        }
        Request::OpenSession { session } => {
            let project = core.st.lock().unwrap().chats.get(&session).map(|c| c.project.clone());
            let mut v = view.lock().unwrap();
            if let Some(p) = project {
                v.project = p;
            }
            v.chat = session;
            Ok(())
        }
        Request::Send { session, text, now } => send(core, view, session, text, now, &[]),
        Request::SendImages { session, text, now, images } => send(core, view, session, text, now, &images),
        Request::Plan { session, text } => {
            let id = match session.filter(|s| !s.is_empty()) {
                Some(s) => s,
                // No task yet: as the mode menu does on a new chat.
                None if text.trim().is_empty() => {
                    core.with(|st| st.set.default_mode = Mode::Plan);
                    return core.save_settings();
                }
                None => new_chat(core, view, &text)?,
            };
            core.chat(&id, |c| c.mode = Mode::Plan);
            // Pictures named with `@` go along, as with any message.
            let text = crate::images::keep(core, &id, &text, &[])?;
            turn::send(core, &id, &text, false)
        }
        Request::Shell { session, command } => {
            let id = match session.filter(|s| !s.is_empty()) {
                Some(s) => s,
                None => new_chat(core, view, &format!("!{command}"))?,
            };
            crate::shell::run(core, &id, &command)
        }
        Request::Btw { session, question } => {
            let project = view.lock().unwrap().project.clone();
            crate::side::btw(core, session.filter(|s| !s.is_empty()), &project, &question);
            Ok(())
        }
        Request::CloseSide { session } => {
            let project = view.lock().unwrap().project.clone();
            let key = session.filter(|s| !s.is_empty()).unwrap_or(project);
            core.with(|st| drop(st.sides.remove(&key)));
            Ok(())
        }
        Request::Goal { session, condition } => {
            let condition = condition.map(|c| c.trim().to_owned()).filter(|c| !c.is_empty());
            let id = match (session.filter(|s| !s.is_empty()), &condition) {
                (Some(s), _) => s,
                (None, Some(c)) => new_chat(core, view, c)?,
                (None, None) => return Ok(()),
            };
            match condition {
                Some(c) => crate::goal::set(core, &id, &c),
                None => {
                    crate::goal::clear(core, &id);
                    Ok(())
                }
            }
        }
        Request::Loop { session, every, text } => {
            let id = match (session.filter(|s| !s.is_empty()), every.is_empty()) {
                (Some(s), _) => s,
                (None, true) => return Ok(()),
                (None, false) => {
                    crate::repeat::interval(&every)?;
                    new_chat(core, view, &text)?
                }
            };
            crate::repeat::set(core, &id, &every, &text)
        }
        Request::Unqueue { session, at, text } => {
            let gone = core.chat(&session, |c| (c.queue.get(at) == Some(&text)).then(|| c.queue.remove(at))).flatten();
            gone.map(drop).context("That message has been sent already")
        }
        Request::SetSuggest { on } => {
            core.with(|st| {
                st.set.suggest = on;
                if !on {
                    st.chats.values_mut().for_each(|c| c.live.suggestion.clear());
                }
            });
            core.save_settings()
        }
        Request::Stop { session } => {
            turn::stop(core, &session);
            Ok(())
        }
        Request::StopJob { session, job } => {
            let j = core.chat(&session, |c| c.live.jobs.get(&job).cloned()).flatten().context("It has already ended")?;
            crate::tools::kill(&j);
            Ok(())
        }
        Request::Answer { session, ask, answer } => core.answer(&session, ask, answer),
        Request::SetMode { session, mode } => {
            match session.filter(|s| !s.is_empty()) {
                Some(s) => drop(core.chat(&s, |c| c.mode = mode)),
                None => {
                    core.with(|st| st.set.default_mode = mode);
                    core.save_settings()?;
                }
            }
            Ok(())
        }
        Request::Compact { session } => turn::compact(core, &session),
        Request::Rewind { session, item, files, text } => turn::rewind(core, &session, item, files, text),
        Request::UndoRewind { session } => turn::undo_rewind(core, &session),
        Request::Branch { session, item } => {
            let id = turn::branch(core, &session, item)?;
            view.lock().unwrap().chat = id;
            Ok(())
        }
        Request::UndoFile { session, path } => core.undo(&session, Some(&path)),
        Request::UndoTurn { session } => core.undo(&session, None),
        Request::NewChat { mode, model, effort } => {
            let project = view.lock().unwrap().project.clone();
            if project.is_empty() {
                bail!("Pick a folder first");
            }
            let id = manage::new_chat(core, project, mode, model, effort);
            view.lock().unwrap().chat = id;
            Ok(())
        }
        // Answered before it gets here.
        Request::Search { .. } | Request::History { .. } | Request::Status | Request::Export { .. } => Ok(()),
        Request::ManageChat { session, change } => manage::change(core, &session, change),
        Request::Toggle { key, on } => core.toggle(&key, on),
        Request::ApproveExtension { path } => core.approve_extension(&path),
        Request::NewExtension { name } => core.new_extension(&name).map(drop),
        Request::SaveFile { path, text } => core.save_file(&path, &text),
        Request::RunAutomation { path } => automations::run_now(core, &path, "by hand"),
        Request::RestartServer { name } => {
            let project = view.lock().unwrap().project.clone();
            core.with(|st| st.servers.remove(&(project.clone(), name)));
            core.start_servers(&project);
            Ok(())
        }
        Request::SetRules { rules } => {
            let project = view.lock().unwrap().project.clone();
            core.with(|st| {
                st.set.rules.retain(|r| r.folder != project);
                st.set.rules.extend(rules.into_iter().map(|r| Rule { folder: project.clone(), ..r }));
            });
            core.save_settings()
        }
        Request::SetStyle { name } => {
            let project = view.lock().unwrap().project.clone();
            core.set_style(&project, &name)
        }
        Request::SetDefaultMode { mode } => {
            core.with(|st| st.set.default_mode = mode);
            core.save_settings()
        }
        Request::Quit => {
            // The same way out as on SIGTERM.
            // SAFETY: a signal to this very process, which waits for it in `goodbye`.
            unsafe { libc::kill(std::process::id() as i32, libc::SIGTERM) };
            Ok(())
        }
        Request::SaveExtensionFields { path, values } => {
            core.with(|st| st.set.values.insert(path, values.into_iter().collect()));
            core.save_settings()?;
            core.refresh();
            Ok(())
        }
    }
}

/// The chat a first message begins, in the view's folder.
fn new_chat(core: &Arc<Core>, view: &Mutex<View>, text: &str) -> Result<String> {
    let project = view.lock().unwrap().project.clone();
    if project.is_empty() {
        bail!("Pick a folder first");
    }
    let mode = core.st.lock().unwrap().set.default_mode;
    let id = turn::create(core, turn::New { project, title: if text.trim().is_empty() { "Picture".to_owned() } else { turn::title_of(text) }, mode, from_auto: false, on_permission: String::new() });
    view.lock().unwrap().chat = id.clone();
    Ok(id)
}

//! `!command`: a command the user runs by their own hand. The same sandbox as the agent's `bash`
//! and no card; `Block` rules and checks still count, and the network is there only where the
//! chat's mode would give it without asking. The model reads it with the next message.

use std::{path::Path, sync::Arc};

use anyhow::{Context, Result, bail};
use lumen_proto::*;

use crate::{automations, core::Core, policy, sandbox, tools, turn};

pub fn run(core: &Arc<Core>, chat: &str, line: &str) -> Result<()> {
    let line = line.trim().to_owned();
    if line.is_empty() {
        return Ok(());
    }
    let (project, mode, stops) = core.chat(chat, |c| (c.project.clone(), c.mode, c.live.stops)).context("The chat is gone")?;
    let (sandboxed, rules) = {
        let st = core.st.lock().unwrap();
        (st.sandbox.ok, st.set.rules_for(&project))
    };
    if !sandboxed {
        bail!("The sandbox isn't available, so nothing ran");
    }
    let network = mode == Mode::RunOnItsOwn;
    let action = policy::Action::Command { command: line.clone(), network, outside: false };
    if let Some(reason) = policy::blocked(&rules, &action) {
        core.chat(chat, |c| c.items.push(Item::Blocked { target: line, reason, by_name: String::new(), by_path: String::new() }));
        return Ok(());
    }
    let (core, chat) = (core.clone(), chat.to_owned());
    std::thread::spawn(move || {
        if let Err(e) = go(&core, &chat, &project, &line, network, stops) {
            core.chat(&chat, |c| c.items.push(Item::Note { text: format!("{e:#}") }));
        }
        core.save();
    });
    Ok(())
}

fn go(core: &Arc<Core>, chat: &str, project: &str, line: &str, network: bool, stops: u64) -> Result<()> {
    if let Err(b) = automations::gate(core, project, chat, "tool.before", "bash", line, None) {
        core.chat(chat, |c| c.items.push(Item::Blocked { target: line.into(), reason: b.reason, by_name: b.name, by_path: b.path }));
        return Ok(());
    }
    // Stop or a rewind while the check ran: it must not start now.
    if turn::stops(core, chat) != stops {
        return Ok(());
    }
    let job = sandbox::Job { project: Path::new(project), line, network, show: vec![], clean_home: false, env: vec![] };
    let cmd = sandbox::command(&job).context("The sandbox did not start, so nothing ran")?;
    let id = core.with(|st| st.id());
    core.chat(chat, |c| {
        c.items.push(Item::Tool {
            id,
            verb: "Running".into(),
            target: line.into(),
            count: String::new(),
            tag: BY_USER.into(),
            state: RunState::Running,
            started_ms: now_ms(),
            took_ms: 0,
            detail: Detail::None,
            job: None,
        })
    });
    let ran = tools::run_job(core, chat, stops, project, id, cmd, line, |_| {});
    let (ok, out) = match &ran {
        Ok((code, out)) => {
            let mut out = tools::cut(out, 6000);
            if let Some(c) = code.filter(|c| *c != 0) {
                out += &format!("\n[exit code {c}]");
            }
            (*code == Some(0), out)
        }
        Err(e) => (false, e.clone()),
    };
    core.chat(chat, |c| {
        if let Some(Item::Tool { verb, state, started_ms, took_ms, detail, job, .. }) = tools::find(&mut c.items, id) {
            if *state == RunState::Running {
                *state = if ok { RunState::Done } else { RunState::Failed };
            }
            (*verb, *took_ms, *job, *detail) = ("Ran".into(), now_ms().saturating_sub(*started_ms), None, Detail::Text { text: out.trim().to_owned() });
        }
    });
    automations::fire(core, project, chat, "tool.after", "bash", line, None);
    Ok(())
}

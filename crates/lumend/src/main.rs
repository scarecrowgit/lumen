//! `lumend`: runs in the background and owns the chats. `--demo` uses the scripted model.

use std::time::Duration;

use lumend::{automations, core::Core, demo, repeat, server};

/// Block the signals before any thread exists, so that only [`goodbye`] receives them.
fn hold_signals() -> libc::sigset_t {
    // SAFETY: the set is initialised by sigemptyset before use.
    unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, s);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    }
}

/// On a polite signal: save, end jcode and what the chats still run, then leave.
fn goodbye(core: &std::sync::Arc<Core>, set: libc::sigset_t) -> ! {
    let mut got = 0;
    // SAFETY: `set` was filled in by hold_signals.
    unsafe { libc::sigwait(&set, &mut got) };
    let jobs: Vec<_> = core.with_quiet(|st| st.chats.values().flat_map(|c| c.live.jobs.values().cloned()).collect());
    for j in jobs {
        lumend::tools::kill(&j);
    }
    // `session.end`, for the chats used since the start. It gets four seconds: a window that
    // replaces this daemon waits five.
    let ran: Vec<String> = core.with_quiet(|st| st.chats.values().filter(|c| c.live.begun).map(|c| c.id.clone()).collect());
    let (done, wait) = std::sync::mpsc::channel();
    let c = core.clone();
    std::thread::spawn(move || {
        ran.iter().for_each(|id| lumend::automations::session_end(&c, id));
        let _ = done.send(());
    });
    let _ = wait.recv_timeout(Duration::from_secs(4));
    core.save();
    lumend::engine::end_leftovers();
    std::process::exit(0)
}

fn main() -> anyhow::Result<()> {
    let signals = hold_signals();
    let scripted = if std::env::args().any(|a| a == "--demo") { Some(demo::serve()?) } else { None };
    let core = Core::new(scripted.clone())?;
    if let Some((url, key)) = scripted {
        // The model list also marks the connection as working.
        core.connect(&url, &key, false)?;
    } else if !core.st.lock().unwrap().set.endpoint.is_empty() {
        let c = core.clone();
        std::thread::spawn(move || {
            let endpoint = c.st.lock().unwrap().set.endpoint.clone();
            let _ = c.connect(&endpoint, "", false);
        });
    }
    let c = core.clone();
    std::thread::spawn(move || goodbye(&c, signals));
    let c = core.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(8));
            c.retry();
        }
    });
    let c = core.clone();
    std::thread::spawn(move || {
        for n in 0u64.. {
            std::thread::sleep(Duration::from_secs(1));
            c.save();
            repeat::tick(&c);
            if n % 2 == 0 {
                c.refresh();
                c.watch_servers();
            }
            if n % 5 == 0 {
                automations::clock(&c);
            }
        }
    });
    server::serve(core)
}

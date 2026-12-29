//! `lumen` opens the window. `lumen run "…"` asks from a terminal. `lumen doctor` checks the
//! machine. `lumen --demo` plays with a sample project and a scripted model.

mod attach;
mod automation;
mod cards;
mod chat;
mod chats;
mod cli;
mod commands;
mod comments;
mod dialogs;
mod extensions;
mod find;
mod first_run;
mod help;
mod history;
mod library;
mod models;
mod panels;
mod said;
mod settings;
mod shell;
mod sidebar;

use gpui::{AppContext, KeyBinding, WindowOptions, px, size};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let demo = args.iter().any(|a| a == "--demo");
    if demo && std::env::var_os("LUMEN_HOME").is_none() {
        let home = lumen_proto::paths::data().with_file_name("lumen-demo");
        // SAFETY: the first thing main does; no other thread exists yet.
        unsafe { std::env::set_var("LUMEN_HOME", home) };
    }
    let rest: Vec<String> = args.into_iter().filter(|a| a != "--demo").collect();
    if let Some(code) = cli::main(&rest, demo) {
        std::process::exit(code);
    }
    let link = match lumen_proto::client::connect_or_start(demo) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("lumen: {e:#}");
            std::process::exit(1);
        }
    };
    gpui_platform::application().with_assets(lumen_ui::Assets).run(move |cx| {
        lumen_ui::init(cx);
        // The package brings Geist along; without it the system's fonts are searched.
        if let Some(dir) = std::env::var_os("LUMEN_FONTS") {
            let fonts: Vec<_> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|f| f.path().extension().is_some_and(|e| e == "ttf" || e == "otf"))
                .filter_map(|f| std::fs::read(f.path()).ok().map(std::borrow::Cow::Owned))
                .collect();
            if let Err(e) = cx.text_system().add_fonts(fonts) {
                eprintln!("lumen: fonts: {e:#}");
            }
        }
        cx.bind_keys([
            KeyBinding::new("ctrl-k", shell::CommandMenu, None),
            KeyBinding::new("ctrl-r", shell::Earlier, Some("Lumen")),
            KeyBinding::new("ctrl-f", shell::FindHere, Some("Lumen")),
            KeyBinding::new("alt-p", shell::Models, Some("Lumen")),
            KeyBinding::new("ctrl-n", shell::NewChat, None),
            KeyBinding::new("ctrl-q", shell::Quit, None),
            KeyBinding::new("escape", shell::Dismiss, Some("Lumen")),
            KeyBinding::new("ctrl-c", lumen_ui::editor::Copy, Some("Lumen")),
            KeyBinding::new("ctrl-s", lumen_ui::editor::Save, Some("Lumen")),
            KeyBinding::new("ctrl-insert", lumen_ui::editor::Copy, None),
            KeyBinding::new("tab", shell::Next, Some("Lumen")),
            KeyBinding::new("shift-tab", shell::Prev, Some("Lumen")),
        ]);
        cx.on_action(|_: &shell::Quit, cx| cx.quit());
        let options = WindowOptions {
            window_bounds: Some(gpui::WindowBounds::centered(None, size(px(1440.), px(900.)), cx)),
            window_min_size: Some(size(px(720.), px(480.))),
            app_id: Some("lumen".into()),
            titlebar: Some(gpui::TitlebarOptions { title: Some("Lumen".into()), ..Default::default() }),
            ..Default::default()
        };
        let opened = cx.open_window(options, |window, cx| cx.new(|cx| shell::Shell::new(link, window, cx)));
        if let Err(e) = opened {
            eprintln!("lumen: cannot open a window: {e:#}");
            cx.quit();
        }
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    });
}

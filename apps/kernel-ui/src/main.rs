//! Kernel by Quarter: the window.
//!
//! `kernel --repos [FOLDER]` shows all repositories of a folder in one table: the folder shown last time without one.
//! `kernel [FOLDER or FILE] [--line N] [--review [BEFORE..AFTER]]` opens a folder, or a file in its project, or the review
//! of two versions of it. The ELF of a Cortex-M, or a folder with one and a text called `crash` or `fault`, opens the page
//! about crashes. The models and every engine call's contract live in `apps/kernel`;
//! this program draws them with GPUI.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// A chip that runs the code of a small program, shared with the tests of the command line.
#[cfg(test)]
#[path = "../../kernel-cli/tests/jobs_c/chip.rs"]
mod chip_stand_in;
mod crashes;
mod cwork;
mod debugging;
mod diff;
mod editor;
mod emulator;
mod filejobs;
mod find_code;
mod flash;
mod linux;
mod markdown;
mod mend;
mod overview;
mod panels;
mod pins;
mod prefs;
mod preset;
#[cfg(all(test, unix))]
mod qol;
#[cfg(test)]
mod realfw;
mod release;
#[cfg(test)]
mod rows4;
#[cfg(test)]
mod rows_b;
mod servers;
mod size;
mod state;
mod talk;
mod term_view;
mod told;
mod tray;
mod trials;
mod view;
mod viewer;
mod welcome;
mod when;
mod whole;
mod windows_keys;
mod workspace;

use std::path::PathBuf;

use gpui::{
    Action, App, KeyBinding, Menu, MenuItem, SharedString, WindowOptions, actions, prelude::*, px, size,
};

use quarter_compat::keymap::{Binding, Preset};
use state::Kernel;

/// One command by its id, such as "file.save". Keys, menus and Find anything all end here.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = kernel, no_json)]
pub struct Run(pub SharedString);

actions!(kernel, [Quit]);

/// The bindings of a preset, with the few that Kernel adds to every one.
pub fn keys(cx: &App) -> Vec<Binding> {
    let set = quarter_kit::prefs(cx);
    let preset = match set.choice("keys") {
        "vscode" => Preset::VsCode,
        "jetbrains" => Preset::JetBrains,
        _ => Preset::Kernel,
    };
    let mut k = keys_of(preset);
    // A person's own keys come first, and free the keys they take from any other command.
    for (command, keys) in set.own_keys() {
        k.retain(|b| b.command != command && (keys.is_empty() || b.keys != keys));
        if !keys.is_empty() {
            k.insert(0, Binding { keys, command, when: None });
        }
    }
    k
}

/// What a set of keys has before a person changes any.
pub fn keys_of(preset: Preset) -> Vec<Binding> {
    let mut k = quarter_compat::keymap::bindings(preset);
    let m = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };
    // JetBrains has keys of its own for what follows, so these come before Kernel's.
    if preset == Preset::JetBrains {
        let mac = cfg!(target_os = "macos");
        for (keys, command) in [
            (if mac { "cmd-b" } else { "ctrl-b" }, "edit.go-to-definition"), ("alt-f7", "edit.find-references"), ("shift-f6", "edit.rename"), ("alt-enter", "edit.fix"),
            (if mac { "ctrl-d" } else { "shift-f9" }, "debug.start"), (if mac { "cmd-alt-r" } else { "f9" }, "debug.start"), (if mac { "cmd-f2" } else { "ctrl-f2" }, "debug.stop"),
            (if mac { "cmd-f8" } else { "ctrl-f8" }, "debug.breakpoint"), ("f8", "debug.over"), ("f7", "debug.into"), ("shift-f8", "debug.out"), ("alt-f9", "debug.to-line"),
            ("f2", "edit.next-problem"), ("shift-f2", "edit.previous-problem"),
        ] {
            if !k.iter().any(|b| b.keys == keys) {
                k.push(Binding { keys: keys.into(), command: command.into(), when: None });
            }
        }
    }
    for (keys, command) in [("f5".to_string(), "debug.start"), ("shift-f5".into(), "debug.stop"), ("f9".into(), "debug.breakpoint"), ("f10".into(), "debug.over"), ("f11".into(), "debug.into"), ("shift-f11".into(), "debug.out"), ("ctrl-f5".into(), "view.refresh"), ("f12".into(), "edit.go-to-definition"), ("shift-f12".into(), "edit.find-references"), ("f2".into(), "edit.rename"), (format!("{m}-."), "edit.fix"), ("shift-alt-f".into(), "edit.format"), ("ctrl-shift-y".into(), "view.history"), ("ctrl-space".into(), "edit.complete"), ("alt-enter".into(), "agent.comment"), (format!("{m}-shift-w"), "view.why"), (format!("{m}-o"), "folder.open"), (format!("{m}-e"), "file.report"), (format!("{m}-shift-s"), "checkpoint.take"), (format!("{m}-shift-c"), "file.copy-result"), (format!("{m}-q"), "app.quit"), (format!("{m}-k"), "palette.commands"), (format!("{m}-,"), "app.settings")] {
        if !k.iter().any(|b| b.keys == keys || b.command == command) {
            k.push(Binding { keys, command: command.into(), when: None });
        }
    }
    // Common to the editors and terminals that people come from. A key that the set already uses stays as it is there.
    for (keys, command, when) in [
        ("f8".to_string(), "edit.next-problem", None), ("shift-f8".into(), "edit.previous-problem", None),
        ("ctrl-tab".into(), "tab.next", None), ("ctrl-shift-tab".into(), "tab.previous", None),
        (format!("{m}-shift-t"), "file.reopen-tab", None), ("ctrl-~".into(), "view.new-terminal", None),
        (format!("{m}-="), "view.text-larger", None), (format!("{m}-+"), "view.text-larger", None), (format!("{m}--"), "view.text-smaller", None), (format!("{m}-0"), "view.text-normal", None),
        (format!("{m}-]"), "edit.indent", Some("editor")), (format!("{m}-["), "edit.outdent", Some("editor")), ("alt-shift-up".into(), "edit.duplicate-line-up", Some("editor")),
    ] {
        if !k.iter().any(|b| b.keys == keys) {
            k.push(Binding { keys, command: command.into(), when: when.map(Into::into) });
        }
    }
    // While a terminal has the keyboard these are about terminals, as in Windows Terminal and VS Code.
    for (keys, command) in [
        ("ctrl-tab".to_string(), "terminal.next"), ("ctrl-shift-tab".into(), "terminal.previous"), ("ctrl-pagedown".into(), "terminal.next"), ("ctrl-pageup".into(), "terminal.previous"),
        (if m == "cmd" { "cmd-t" } else { "ctrl-shift-t" }.into(), "view.new-terminal"), (if m == "cmd" { "cmd-f" } else { "ctrl-shift-f" }.into(), "terminal.find"),
    ] {
        k.push(Binding { keys, command: command.into(), when: Some("terminal".into()) });
    }
    // The older keys of the clipboard, which many hands and some keyboards use.
    if !cfg!(target_os = "macos") {
        for (keys, command) in [("ctrl-insert", "edit.copy"), ("shift-insert", "edit.paste"), ("shift-delete", "edit.cut")] {
            k.push(Binding { keys: keys.into(), command: command.into(), when: Some("editor".into()) });
        }
    }
    // The preview of a Markdown file, from its source or from itself. A terminal keeps this key for pasting.
    let preview = format!("{m}-shift-v");
    if !k.iter().any(|b| b.keys == preview) {
        for place in ["editor", "markdown"] {
            k.push(Binding { keys: preview.clone(), command: "view.markdown".into(), when: Some(place.into()) });
        }
    }
    // Ctrl+Shift+A finds a command, also where another key opens the commands already, when nothing else has it.
    let action = format!("{m}-shift-a");
    if !k.iter().any(|b| b.keys == action) {
        k.push(Binding { keys: action, command: "palette.commands".into(), when: None });
    }
    k
}

pub fn bind(keys: &[Binding], cx: &mut App) {
    cx.clear_key_bindings();
    // Escape has no binding: the find box and the programs in a terminal see it first, and the window last.
    let mut all = vec![];
    for b in keys {
        let place = b.when.clone().unwrap_or_else(|| if matches!(b.command.as_str(), "edit.complete" | "edit.go-to-definition" | "edit.find-references" | "agent.comment") { "editor" } else { "Kernel" }.into());
        // `load` refuses a key it does not know, where `new` would stop the program.
        match KeyBinding::load(&b.keys, Box::new(Run(b.command.clone().into())), gpui::KeyBindingContextPredicate::parse(&place).ok().map(Into::into), false, None, cx) {
            Ok(k) => all.push(k),
            Err(e) => eprintln!("kernel: the key {} is not one this system has: {e:?}", b.keys),
        }
    }
    // A text box edits its own text, also when it stands inside the editor.
    for place in ["Input", "Area"] {
        for m in ["cmd", "ctrl"] {
            for k in ["a", "c", "v", "x", "z", "shift-z", "y"] {
                if let Ok(b) = KeyBinding::load(&format!("{m}-{k}"), Box::new(gpui::NoAction), gpui::KeyBindingContextPredicate::parse(place).ok().map(Into::into), false, None, cx) {
                    all.push(b);
                }
            }
        }
        // Enter with Shift or Ctrl in the box of Find is the box's, and opens no line in the text behind it.
        for k in ["ctrl-insert", "shift-insert", "shift-delete", "shift-enter", "ctrl-enter", "cmd-enter", "ctrl-shift-enter"] {
            if let Ok(b) = KeyBinding::load(k, Box::new(gpui::NoAction), gpui::KeyBindingContextPredicate::parse(place).ok().map(Into::into), false, None, cx) {
                all.push(b);
            }
        }
    }
    // The keys of the file editor (copy, paste, cut, undo, select all, find) belong to the program in a terminal while that has
    // the keyboard: a paste there went into the open file, and Ctrl+C stopped nothing. The terminal
    // pastes and copies by itself, see `TermView::key`. Ctrl+E goes to the end of the line in a shell.
    // So does every other plain Ctrl and a letter: Ctrl+R in a shell searches what was typed before, and here it ran the task;
    // Ctrl+W deletes a word, and here it closed a tab. Ctrl+P and Ctrl+I stay Kernel's, as in VS Code.
    let shells = |k: &str| k.strip_prefix("ctrl-").is_some_and(|l| l.len() == 1 && l.as_bytes()[0].is_ascii_lowercase() && !matches!(l, "p" | "i"));
    let own = |k: &str| keys.iter().any(|b| b.keys == k && b.when.as_deref() == Some("terminal"));
    // Ctrl+Shift+C copies in a terminal, as in most of them, and not the result of a page behind it.
    let theirs = keys.iter().filter(|b| b.when.is_none() && !own(&b.keys) && (b.command.starts_with("edit.") || b.command.starts_with("go.") || b.command == "file.copy-result" || shells(&b.keys))).map(|b| b.keys.as_str());
    for key in theirs {
        if let Ok(b) = KeyBinding::load(key, Box::new(gpui::NoAction), gpui::KeyBindingContextPredicate::parse("terminal").ok().map(Into::into), false, None, cx) {
            all.push(b);
        }
    }
    cx.bind_keys(all);
}

fn main() {
    quarter_kit::timing::start();
    env_logger::init();
    if let Some(d) = state::config_dir() {
        // Which folders may run what they bring (docs/kernel-trust.md).
        kernel::trust::set_settings(&d);
        quarter_kit::crash::watch(d, "Kernel", env!("CARGO_PKG_VERSION"));
    }
    // `kernel PATH [--line N]`: another app or the desktop hands over a folder, or a file to open in its project.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // Started from the Start menu while a window waits beside the clock: that one comes back, and no second one opens.
    if args.is_empty() && tray::wake() {
        return;
    }
    // `kernel --repos FOLDER`: the start page with every repository of that folder in one table.
    // Without a folder it is the one shown last time.
    let repos = kernel::project::repos_flag(&args).map(|f| f.or_else(state::last_table));
    let folder = args.first().filter(|a| *a != "--repos").map(PathBuf::from);
    let bare = args.is_empty();
    // `kernel PATH --agent`: the window of a second agent, which starts the agent as it opens.
    let agent = args.iter().any(|a| a == "--agent");
    let line = args.windows(2).find(|w| w[0] == "--line").and_then(|w| w[1].to_str()?.parse().ok());
    // `--review`, or `--review v1.4.0..v1.5.0`: the review of two versions comes first.
    let review = args.iter().position(|a| a == "--review").map(|i| args.get(i + 1).map(|a| a.to_string_lossy().into_owned()).filter(|a| !a.starts_with("--")).unwrap_or_default());
    gpui_platform::application().with_assets(quarter_kit::Assets(&[])).run(move |cx: &mut App| {
        if let Err(e) = quarter_kit::load_fonts(cx) {
            eprintln!("kernel: the fonts did not load: {e}");
        }
        state::bring_old_settings();
        // Sign in, in the settings: optional, and only to an account service on this computer for now.
        quarter_kit::signin::enable("kernel");
        quarter_kit::settings::init("Kernel", kernel::prefs::PAGES, cx);
        quarter_kit::status::set_app_version(env!("CARGO_PKG_VERSION"));
        bind(&keys(cx), cx);
        let item = |title: &'static str, id: &'static str| MenuItem::action(title, Run(id.into()));
        cx.on_action(|_: &Quit, cx: &mut App| state::quit(cx));
        cx.set_menus([
            Menu::new("Kernel").items([item("About Kernel", "help.about"), item("Settings…", "app.settings"), MenuItem::action("Quit Kernel", Quit)]),
            Menu::new("File").items([item("Open Folder…", "folder.open"), item("Open Recent…", "folder.recent"), item("Find File…", "file.quick-open"), item("Analyze a Hard Fault…", "file.crash"), item("Save", "file.save"), item("Save All", "file.save-all"), item("Save Report…", "file.report"), item("Export to Excel…", "file.excel"), item("Close Tab", "file.close-tab")]),
            Menu::new("Edit").items([item("Undo", "edit.undo"), item("Redo", "edit.redo"), item("Cut", "edit.cut"), item("Copy", "edit.copy"), item("Paste", "edit.paste"), item("Find…", "edit.find"), item("Search in All Files…", "search.files")]),
            Menu::new("View").items([item("Files", "view.files"), item("Changes", "view.changes"), item("Review Two Versions…", "review.versions"), item("Coding agent", "view.agent"), item("Terminal", "view.terminal"), item("Commands", "palette.commands")]),
            Menu::new("Run").items([item("Run", "task.run"), item("Upload and Watch", "task.upload"), item("Run With No Board", "task.emulate"), item("Build", "task.build"), item("Test", "task.test"), item("Test the Failed Ones", "test.failed"), item("Debug", "debug.start"), item("Breakpoint in This Line", "debug.breakpoint"), item("Take a Checkpoint", "checkpoint.take")]),
        ]);
        // Tests, builds and programs under the debugger end with Kernel.
        cx.on_app_quit(|_| {
            // A chip first, as its server may be one of those that end here.
            let words = kernel::chip_debug::let_all_go();
            for words in &words {
                eprintln!("Kernel: {words}");
            }
            // The window is gone, and who sees the terminal? So the next one says it.
            if let Some(d) = state::config_dir() {
                debugging::keep_words(&d, &words);
            }
            quarter_cdev::proc::end_all();
            async {}
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                state::quit(cx);
            }
        })
        .detach();
        // Started with nothing to open: the folder that was open last comes back.
        let folder = folder.or_else(|| state::start_folder(bare, cx));
        let bounds = quarter_kit::place::window_bounds("Kernel", size(px(1360.), px(860.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(bounds),
                window_min_size: Some(size(px(900.), px(560.))),
                ..quarter_kit::window_options("Kernel", "quarter.kernel")
            },
            move |window, cx| {
                cx.new(|cx| {
                    quarter_kit::place::remember("Kernel", window, cx);
                    let mut k = Kernel::new(folder, line, review, window, cx);
                    if agent {
                        cx.defer_in(window, |k: &mut Kernel, window, cx| k.start_agent(window, cx));
                    }
                    if let Some(d) = repos.flatten() {
                        k.survey(d, cx);
                    }
                    k
                })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(test)]
mod save_tests {
    /// Every save dialog of this app starts where the kit says (next to the open file, then where the last file was used) and
    /// what it writes goes through the kit for its ending: one helper for all apps, in crates/kit/src/save.rs.
    #[test]
    fn every_save_dialog_starts_where_the_kit_says_and_adds_its_ending() {
        for (name, src) in [("whole.rs", include_str!("whole.rs"))] {
            let src = src.split("#[cfg(test)]").next().unwrap();
            assert_eq!(src.matches("prompt_for_new_path(").count(), src.matches("quarter_kit::save::dir(").count(), "{name}: a dialog starts somewhere else");
            assert!(src.contains("quarter_kit::save::with_extension(") || src.contains("quarter_kit::save::with_one_of(") || src.contains("with_type(") || src.contains("with_end("), "{name}: no ending is added");
        }
    }
}

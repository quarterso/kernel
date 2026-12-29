//! Keys as Windows gives them to Kernel. There is no Windows window in these tests, so each press is built here from gpui's
//! code for Windows (rev 66c3bc7, crates/gpui_platform_windows/src) and fed to the window as that code would:
//!
//! - A key goes down in `handle_keydown_msg` (events.rs 448-473), called from the message loop before TranslateMessage
//!   (platform.rs 619-623 and 1216-1223). Only a press that nothing took goes on to TranslateMessage.
//! - The modifiers are what GetKeyState says (`current_modifiers`, events.rs 1922-1930). AltGr holds Ctrl and Alt both.
//! - The key is the key's own letter, made small (`get_key_from_vkey`, keyboard.rs 162-172). Shift stays in the modifiers for
//!   a letter and is folded into the key only for digits and signs (`get_keystroke_key`, keyboard.rs 148-160).
//! - The character is what ToUnicode makes with the keys held, control characters left out. `prefer_character_input` is
//!   set when that differs from what the key makes alone (`process_key`, events.rs 1784-1858).
//! - What TranslateMessage then makes, WM_CHAR, goes to the text field that has the keyboard, and only to a text field
//!   (`handle_char_msg`, events.rs 492-499, which leaves control characters out, 1567-1572).
//!
//! So Ctrl+Shift+C is the key `c` with Ctrl and Shift and no character, exactly what `simulate_keystrokes("ctrl-shift-c")`
//! makes. AltGr+Q on a German keyboard is the key `q` with Ctrl and Alt and the character `@`.
//!
//! Where each test runs. The rule by itself runs everywhere. The window tests with `cat -v` run on Linux only: they use the
//! keys of Linux and Windows (Ctrl+Alt+S, Ctrl+Shift+C), and a Mac has Cmd there. On Linux the AltGr rule of Windows is
//! turned on by hand for the tests that are about Windows. The test of the person's shell runs on Windows only.

/// Presses as gpui's code for Windows builds them, for the tests of Linux and of Windows.
#[cfg(all(test, any(target_os = "linux", windows)))]
#[allow(dead_code)] // The test of Windows uses only some of these.
mod keys {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Entity, EntityInputHandler, KeyDownEvent, Keystroke, Modifiers, PlatformInput, VisualTestContext};

    use crate::editor::Editor;
    use crate::term_view::TermView;

    pub fn held(control: bool, alt: bool, shift: bool) -> Modifiers {
        Modifiers { control, alt, shift, ..Default::default() }
    }

    /// A key down as `parse_normal_key` (events.rs 1762-1782) makes it.
    pub fn windows(modifiers: Modifiers, key: &str, character: Option<&str>, prefer_character_input: bool) -> KeyDownEvent {
        let keystroke = Keystroke { modifiers, key: key.into(), key_char: character.map(Into::into) };
        KeyDownEvent { keystroke, is_held: false, prefer_character_input }
    }

    /// Presses as Windows does: the key down, and when nothing took it, its character to the text field that has the keyboard.
    /// A terminal is no text field to Windows, so it gets no WM_CHAR.
    pub fn press(cx: &mut VisualTestContext, e: KeyDownEvent, field: Option<&Entity<Editor>>) {
        let character = e.keystroke.key_char.clone();
        let left = cx.update(|w, cx| w.dispatch_event(PlatformInput::KeyDown(e), cx)).propagate;
        if let (true, Some(c), Some(f)) = (left, character, field) {
            f.update_in(cx, |f, w, cx| f.replace_text_in_range(None, &c, w, cx));
        }
        cx.run_until_parked();
    }

    /// The commands that keys started.
    pub fn commands(cx: &mut VisualTestContext) -> Rc<RefCell<Vec<String>>> {
        let ran = Rc::new(RefCell::new(Vec::new()));
        let to = ran.clone();
        cx.update(|_, cx| {
            cx.observe_keystrokes(move |e, _, _| {
                if let Some(r) = e.action.as_deref().and_then(|a| a.as_any().downcast_ref::<crate::Run>()) {
                    to.borrow_mut().push(r.0.to_string());
                }
            })
            .detach()
        });
        ran
    }

    pub fn until(cx: &mut VisualTestContext, view: &Entity<TermView>, what: &str, ok: impl Fn(&str) -> bool) {
        for _ in 0..400 {
            cx.run_until_parked();
            if view.read_with(cx, |v, _| ok(&v.screen_text())) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{what} never came: {:?}", view.read_with(cx, |v, _| v.screen_text()));
    }

    /// Lets the program and the window settle for about a second, with no key pressed.
    pub fn settle(cx: &mut VisualTestContext) {
        for _ in 0..20 {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        cx.run_until_parked();
    }
}

/// The rule by itself, with what a system could send that is broken or odd. It needs no window, so it runs on every system.
#[cfg(test)]
mod rule {
    use gpui::{Keystroke, Modifiers};

    use crate::term_view::altgr_text;

    fn held(control: bool, alt: bool, shift: bool) -> Modifiers {
        Modifiers { control, alt, shift, ..Default::default() }
    }

    #[test]
    fn what_altgr_made() {
        let k = |m: Modifiers, key: &str, made: Option<&str>| Keystroke { modifiers: m, key: key.into(), key_char: made.map(Into::into) };
        let altgr = held(true, true, false);
        assert_eq!(altgr_text(&k(altgr, "q", Some("@"))), Some("@"));
        assert_eq!(altgr_text(&k(held(true, true, true), "s", Some("Ś"))), Some("Ś"));
        // Two characters, as a dead key that does not join the next one gives.
        assert_eq!(altgr_text(&k(altgr, "e", Some("´e"))), Some("´e"));
        let long = "x".repeat(10_000);
        assert_eq!(altgr_text(&k(altgr, "x", Some(&long))).map(str::len), Some(10_000));
        // No letter made, or the key's own: a command.
        assert_eq!(altgr_text(&k(altgr, "s", None)), None);
        assert_eq!(altgr_text(&k(altgr, "s", Some(""))), None);
        assert_eq!(altgr_text(&k(altgr, "q", Some("q"))), None);
        // A control character is no letter, also one hidden after a letter.
        assert_eq!(altgr_text(&k(altgr, "c", Some("\u{3}"))), None);
        assert_eq!(altgr_text(&k(altgr, "c", Some("a\u{1b}"))), None);
        // Not Ctrl and Alt together.
        assert_eq!(altgr_text(&k(held(true, false, false), "q", Some("@"))), None);
        assert_eq!(altgr_text(&k(held(false, true, true), "s", Some("S"))), None);
        assert_eq!(altgr_text(&k(held(false, false, true), "2", Some("@"))), None);
        // The Windows key or Cmd make it a command of the system or of Kernel.
        assert_eq!(altgr_text(&k(Modifiers { platform: true, ..altgr }, "q", Some("@"))), None);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::path::PathBuf;

    use gpui::{Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext};

    use super::keys::*;
    use crate::filejobs::hands::*;
    use crate::state::Kernel;
    use crate::term_view::{TermView, altgr_as_on_windows};
    use crate::workspace::Below;

    /// notes.txt open in the editor, and `cat -v` in a terminal that has the keyboard: it shows every byte it gets.
    fn terminal<'a>(cx: &'a mut TestAppContext, tag: &str) -> (PathBuf, Entity<Kernel>, Entity<TermView>, &'a mut VisualTestContext) {
        let dir = project(tag);
        let (k, cx) = open(cx, &dir);
        cx.executor().allow_parking();
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        k.update_in(cx, |k, w, cx| k.open_file(&dir.join("notes.txt"), w, cx));
        cx.run_until_parked();
        k.update_in(cx, |k, w, cx| k.run_line("Keys", "stty raw -echo; echo ready; cat -v", w, cx));
        let view = k.read_with(cx, |k, _| k.project.as_ref().unwrap().terms.last().unwrap().view.clone());
        until(cx, &view, "the program", |s| s.contains("ready"));
        assert!(cx.update(|w, cx| view.read(cx).focus.is_focused(w)), "the terminal has the keyboard");
        (dir, k, view, cx)
    }

    /// The letters that AltGr makes on a German and a Polish keyboard go to the program, and start no command of Kernel. Kernel
    /// has Ctrl+Alt+S for Save all, and on a Polish keyboard AltGr+S is ś.
    #[gpui::test]
    fn altgr_letters_go_to_the_program_in_a_terminal(cx: &mut TestAppContext) {
        altgr_as_on_windows(true);
        let (dir, _k, view, cx) = terminal(cx, "win-altgr-term");
        let ran = commands(cx);
        let altgr = held(true, true, false);
        for (m, key, made) in [(altgr, "q", "@"), (altgr, "7", "{"), (altgr, "ß", "\\"), (altgr, "s", "ś"), (held(true, true, true), "s", "Ś")] {
            press(cx, windows(m, key, Some(made), true), None);
        }
        // cat -v shows the two bytes of ś, C5 9B, as M-E and M-^[, and those of Ś, C5 9A, as M-E and M-^Z.
        until(cx, &view, "@, {, \\, ś and Ś", |s| s.replace('\n', "").contains("@{\\M-EM-^[M-EM-^Z"));
        assert_eq!(*ran.borrow(), Vec::<String>::new(), "a letter of AltGr started a command");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Ctrl+Alt where no letter was made stays Kernel's, or the shell's: Save all, and Alt with Ctrl+Q for the program.
    #[gpui::test]
    fn ctrl_alt_without_a_letter_is_still_a_command_in_a_terminal(cx: &mut TestAppContext) {
        altgr_as_on_windows(true);
        let (dir, _k, view, cx) = terminal(cx, "win-ctrlalt-term");
        let ran = commands(cx);
        press(cx, windows(held(true, true, false), "s", None, false), None);
        assert_eq!(*ran.borrow(), vec!["file.save-all".to_string()]);
        press(cx, windows(held(true, true, false), "q", None, false), None);
        // Escape and Ctrl+Q, as xterm sends Ctrl+Alt+Q.
        until(cx, &view, "Escape and Ctrl+Q", |s| s.contains("^[^Q"));
        assert_eq!(ran.borrow().len(), 1, "{:?}", ran.borrow());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Off Windows, Ctrl+Alt is no AltGr, also when the system gives a character with it. Linux gives the letter of the layout:
    /// with only a Russian layout Ctrl+Alt+S is the key `s` with the character `с`. That is Save all, and types nothing.
    #[gpui::test]
    fn ctrl_alt_with_a_letter_is_a_command_off_windows(cx: &mut TestAppContext) {
        altgr_as_on_windows(false);
        let (dir, _k, view, cx) = terminal(cx, "linux-ctrlalt-letter");
        let ran = commands(cx);
        press(cx, windows(held(true, true, false), "s", Some("с"), false), None);
        assert_eq!(*ran.borrow(), vec!["file.save-all".to_string()], "screen: {:?}", view.read_with(cx, |v, _| v.screen_text()));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A terminal that is not on screen takes no letters of AltGr. With Problems in its place the keyboard goes to the window
    /// (`quarter_kit::keep_focus`), and a terminal that is given the keyboard while it is hidden gets no letter either.
    #[gpui::test]
    fn a_hidden_terminal_takes_no_altgr_letters(cx: &mut TestAppContext) {
        altgr_as_on_windows(true);
        let (dir, k, view, cx) = terminal(cx, "win-altgr-hidden");
        let shown = k.read_with(cx, |k, _| k.below);
        k.update(cx, |k, cx| {
            k.below = Some(Below::Problems);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.update(|w, cx| k.read(cx).focus.is_focused(w)), "the window has the keyboard, not the hidden terminal");
        let altgr = held(true, true, false);
        press(cx, windows(altgr, "q", Some("@"), true), None);
        view.update_in(cx, |v, w, cx| w.focus(&v.focus.clone(), cx));
        press(cx, windows(altgr, "q", Some("@"), true), None);
        settle(cx);
        k.update(cx, |k, cx| {
            k.below = shown;
            cx.notify();
        });
        view.update_in(cx, |v, w, cx| w.focus(&v.focus.clone(), cx));
        cx.run_until_parked();
        press(cx, windows(altgr, "7", Some("{"), true), None);
        until(cx, &view, "{", |s| s.contains('{'));
        assert!(!view.read_with(cx, |v, _| v.screen_text()).contains('@'), "the hidden terminal got @: {:?}", view.read_with(cx, |v, _| v.screen_text()));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Ctrl+Shift+C as Windows gives it copies what is selected in a terminal.
    #[gpui::test]
    fn ctrl_shift_c_as_windows_gives_it_copies_in_a_terminal(cx: &mut TestAppContext) {
        let (dir, _k, view, cx) = terminal(cx, "win-copy-term");
        let row = view.read_with(cx, |v, _| v.screen_text()).lines().position(|l| l.trim() == "ready").expect("a line that says ready");
        let position = view.read_with(cx, |v, _| v.cell_center(row, 2)).expect("the screen was drawn");
        cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into())));
        cx.simulate_event(MouseDownEvent { button: MouseButton::Left, position, modifiers: Modifiers::none(), click_count: 2, first_mouse: false });
        cx.simulate_event(MouseUpEvent { button: MouseButton::Left, position, modifiers: Modifiers::none(), click_count: 2 });
        press(cx, windows(held(true, false, true), "c", None, false), None);
        assert_eq!(cx.update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text())).as_deref(), Some("ready"));
        assert!(view.read_with(cx, |v, _| v.is_running()), "the copy stopped the program");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// In the editor AltGr+S types ś and saves nothing, and Ctrl+Alt+S, which makes no letter, saves all.
    #[gpui::test]
    fn altgr_types_in_the_editor_and_ctrl_alt_s_still_saves_all(cx: &mut TestAppContext) {
        altgr_as_on_windows(true);
        let (dir, k, _view, cx) = terminal(cx, "win-altgr-editor");
        let e = k.read_with(cx, |k, _| k.editor().expect("notes.txt is open").clone());
        e.update_in(cx, |e, w, cx| w.focus(&e.focus.clone(), cx));
        cx.run_until_parked();
        let ran = commands(cx);
        press(cx, windows(held(true, true, false), "s", Some("ś"), true), Some(&e));
        press(cx, windows(held(true, true, false), "l", Some("ł"), true), Some(&e));
        assert_eq!(e.read_with(cx, |e, _| e.buffer.text().to_string()), "śłnotes\n");
        assert_eq!(*ran.borrow(), Vec::<String>::new(), "a letter of AltGr started a command");
        press(cx, windows(held(true, true, false), "s", None, false), Some(&e));
        assert_eq!(*ran.borrow(), vec!["file.save-all".to_string()]);
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(dir.join("notes.txt")).unwrap(), "śłnotes\n", "Save all wrote the file");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

/// On Windows itself: the person's own shell in a console of Windows (ConPTY), and the Windows build of gpui's key matching
/// (keystroke.rs 100-110) and of Kernel. Ctrl+Shift+C did not copy on Windows. The window is still
/// gpui's test window, so the keyboard mapper and the clipboard of Windows are not in this test.
#[cfg(all(test, windows))]
mod on_windows {
    use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext};

    use super::keys::*;
    use crate::filejobs::hands::*;
    use crate::term_view::TermView;

    /// Types plain text as Windows gives it: each key with its own character and no modifier, and Enter with none.
    fn typed(cx: &mut VisualTestContext, text: &str) {
        for c in text.chars() {
            let key = if c == ' ' { "space".to_string() } else { c.to_string() };
            press(cx, windows(Modifiers::none(), &key, Some(&c.to_string()), false), None);
        }
        press(cx, windows(Modifiers::none(), "enter", None, false), None);
    }

    /// the maintainer's steps: a terminal, `echo ready`, a double click on the word, a pause, and Ctrl+Shift+C. A console of Windows
    /// draws its screen again on its own, with codes that clear lines (ESC [K and ESC [2J). alacritty_terminal drops a
    /// selection on any line that is cleared (term/mod.rs 1657, 1773, 1786 and 1803), so a selection can be gone before the key.
    #[gpui::test]
    fn ctrl_shift_c_copies_a_word_from_the_persons_shell(cx: &mut TestAppContext) {
        let dir = project("win-copy-shell");
        let (k, cx) = open(cx, &dir);
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        k.update_in(cx, |k, w, cx| k.new_terminal(w, cx));
        cx.run_until_parked();
        let view: gpui::Entity<TermView> = k.read_with(cx, |k, _| k.project.as_ref().unwrap().terms.last().unwrap().view.clone());
        until(cx, &view, "a prompt", |s| s.contains('>'));
        typed(cx, "echo ready");
        until(cx, &view, "the word", |s| s.lines().any(|l| l.trim() == "ready"));
        settle(cx);
        let row = view.read_with(cx, |v, _| v.screen_text()).lines().position(|l| l.trim() == "ready").expect("a line that says ready");
        let position = view.read_with(cx, |v, _| v.cell_center(row, 2)).expect("the screen was drawn");
        cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into())));
        cx.simulate_event(MouseDownEvent { button: MouseButton::Left, position, modifiers: Modifiers::none(), click_count: 2, first_mouse: false });
        cx.simulate_event(MouseUpEvent { button: MouseButton::Left, position, modifiers: Modifiers::none(), click_count: 2 });
        // A person takes a moment to reach for the keys.
        settle(cx);
        press(cx, windows(held(true, false, true), "c", None, false), None);
        let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text()));
        assert_eq!(copied.as_deref(), Some("ready"), "\"before\" means nothing was selected any more. Screen: {:?}", view.read_with(cx, |v, _| v.screen_text()));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

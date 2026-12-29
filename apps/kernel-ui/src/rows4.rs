//! Round 4: jobs that were in the code and that no test drove as a person does. Every test here opens a window on a folder made
//! for it and works through what the window draws or through the calls that a press or a keystroke ends in.
//! Rows: 7 (typed work is kept), 2 (cursors, colours, undo), 107 (comments sent together), 10 (why is this line here),
//! 1 (find a file, a word or a command).

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{Entity, EntityInputHandler, Focusable, TestAppContext, VisualTestContext};
use quarter_code::Pos;

use crate::filejobs::hands::*;
use crate::state::Kernel;

/// A line that shows in the log of a run even when the test passes: the test harness keeps what `println!` says unless a test
/// fails, so a skipped test would be silent. Writing to the stream itself is not held back.
pub(crate) fn aloud(words: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "\n{words}");
    let _ = out.flush();
}

/// Runs the window's own work until `until` holds. The clock of the test is moved by hand where a timer is waited for.
pub(crate) fn wait(cx: &mut VisualTestContext, until: impl Fn(&mut VisualTestContext) -> bool) -> bool {
    cx.executor().allow_parking();
    for _ in 0..1800 {
        cx.run_until_parked();
        if until(cx) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn front(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Entity<crate::editor::Editor> {
    k.read_with(cx, |k, _| k.editor().cloned().expect("a file is open in front"))
}

fn text(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> String {
    let e = front(k, cx);
    e.read_with(cx, |e, _| e.buffer.text())
}

/// Typing as the system gives it: one piece of text at a time, to the editor that has the focus.
fn type_in(k: &Entity<Kernel>, cx: &mut VisualTestContext, words: &str) {
    let e = front(k, cx);
    for ch in words.chars() {
        e.update_in(cx, |e, w, cx| e.replace_text_in_range(None, &ch.to_string(), w, cx));
    }
    cx.run_until_parked();
}

fn focus(k: &Entity<Kernel>, cx: &mut VisualTestContext) {
    let e = front(k, cx);
    let handle = e.read_with(cx, |e, cx| e.focus_handle(cx));
    cx.update(|w, cx| w.focus(&handle, cx));
    cx.run_until_parked();
}

fn command(k: &Entity<Kernel>, cx: &mut VisualTestContext, id: &str) {
    k.update_in(cx, |k, w, cx| k.run_command(id, w, cx));
    cx.run_until_parked();
}

fn notice(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> (String, String) {
    k.read_with(cx, |k, _| k.notice.as_ref().map(|n| (n.text.clone(), n.detail.clone().unwrap_or_default())).unwrap_or_default())
}

// ---------------------------------------------------------------------------------------------------------------- row 7

const TYPED: &str = "typed, not saved\n";

/// Types into notes.txt of a fresh project, waits for the copy that is kept after a second, and returns the folder. The window
/// is still open; the caller closes it as it likes.
fn typed_and_kept(k: &Entity<Kernel>, cx: &mut VisualTestContext, dir: &Path) {
    click(cx, "file notes.txt");
    let e = front(k, cx);
    e.update(cx, |e, cx| e.change(vec![(Pos { line: 0, col: 0 }..Pos { line: 0, col: 0 }, TYPED.to_string())], cx));
    cx.run_until_parked();
    assert!(e.read_with(cx, |e, _| e.is_dirty()), "typed and not saved");
    // The copy is kept once typing has rested for a second.
    cx.executor().advance_clock(Duration::from_millis(1500));
    let (cfg, file) = (crate::state::config_dir().expect("a settings folder"), dir.join("notes.txt"));
    assert!(wait(cx, |_| quarter_kit::drafts::find(&cfg, &file, "notes\n").is_some()), "no copy of the typed text was kept");
}

/// "Do not lose typed work when leaving a project". Typed and not saved; the person tries to leave the project (refused,
/// in words, and the text stays in its tab); the window then goes without the question being answered (as when the power goes or
/// the program is stopped); Kernel is opened again on the folder and the same text is there, with the file on disk untouched and
/// the word that it is back. Undo goes to the file as it was, redo to the typed text.
/// Driven: the editor's change as a tool or a keystroke ends in it, the one-second timer by hand, the project's close, a second
/// window. Not driven: the pixels of the notice.
#[gpui::test(iterations = 10)]
fn typed_work_is_there_when_kernel_is_opened_again(cx0: &mut TestAppContext) {
    let dir = project("draft-back");
    let file = dir.join("notes.txt");
    quiet_home();
    quarter_kit::drafts::drop(&crate::state::config_dir().expect("a settings folder"), &file);
    {
        let (k, cx) = open(cx0, &dir);
        typed_and_kept(&k, cx, &dir);
        // Leaving the project: refused, nothing lost.
        k.update(cx, |k, cx| k.close_project(cx));
        cx.run_until_parked();
        assert!(k.read_with(cx, |k, _| k.project.is_some()), "the project was left with work not saved");
        assert_eq!(notice(&k, cx).0, "Some files have changes that are not saved.");
        assert_eq!(text(&k, cx), format!("{TYPED}notes\n"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "notes\n", "nothing was written to the file");
        // The window goes without asking.
        cx.update(|w, _| w.remove_window());
    }
    cx0.run_until_parked();
    let (k, cx) = open_again(cx0, &dir);
    if k.read_with(cx, |k, _| k.project.as_ref().is_none_or(|p| p.tabs.is_empty())) {
        click(cx, "file notes.txt");
    }
    assert_eq!(text(&k, cx), format!("{TYPED}notes\n"), "what was typed is back");
    let e = front(&k, cx);
    assert!(e.read_with(cx, |e, _| e.is_dirty()), "it is still not saved, and says so");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "notes\n", "the file on disk is as it was");
    assert_eq!(notice(&k, cx).0, "What you had not saved in notes.txt is back.");
    assert!(notice(&k, cx).1.contains("Save it, or undo"), "{:?}", notice(&k, cx));
    // Undo goes back to the file, redo to the typed text, exactly.
    focus(&k, cx);
    e.update_in(cx, |e, w, cx| e.run("edit.undo", w, cx));
    assert_eq!(text(&k, cx), "notes\n");
    e.update_in(cx, |e, w, cx| e.run("edit.redo", w, cx));
    assert_eq!(text(&k, cx), format!("{TYPED}notes\n"));
    // And saving it writes it.
    k.update(cx, |k, cx| k.save(cx));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{TYPED}notes\n"));
    assert!(!e.read_with(cx, |e, _| e.is_dirty()));
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// Row 7, the second half: the file changed on disk between. Neither version is lost, and it is said. The typed text is in the
/// tab, the other person's text is on disk and a press of Save does not write over it; undo shows the file as it is now.
#[gpui::test(iterations = 10)]
fn when_the_file_changed_meanwhile_both_versions_are_kept_and_it_is_said(cx0: &mut TestAppContext) {
    let dir = project("draft-moved");
    let file = dir.join("notes.txt");
    quiet_home();
    quarter_kit::drafts::drop(&crate::state::config_dir().expect("a settings folder"), &file);
    {
        let (k, cx) = open(cx0, &dir);
        typed_and_kept(&k, cx, &dir);
        cx.update(|w, _| w.remove_window());
    }
    cx0.run_until_parked();
    std::fs::write(&file, "notes\nsomeone else's line\n").unwrap();
    let (k, cx) = open_again(cx0, &dir);
    if k.read_with(cx, |k, _| k.project.as_ref().is_none_or(|p| p.tabs.is_empty())) {
        click(cx, "file notes.txt");
    }
    assert_eq!(text(&k, cx), format!("{TYPED}notes\n"), "the typed version is in the tab");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "notes\nsomeone else's line\n", "the other version is on disk");
    let (said, more) = notice(&k, cx);
    assert_eq!(said, "What you had not saved in notes.txt is back.");
    assert!(more.contains("changed on disk"), "it is not said that the file changed: {more}");
    // Save does not write over the other version; it says why.
    k.update(cx, |k, cx| k.save(cx));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "notes\nsomeone else's line\n", "the other version was written over");
    assert!(notice(&k, cx).0.contains("changed on disk"), "{:?}", notice(&k, cx));
    assert_eq!(text(&k, cx), format!("{TYPED}notes\n"), "and the typed version is still in the tab");
    // Undo shows the file as it is now, so the person can see what the other version was.
    focus(&k, cx);
    let e = front(&k, cx);
    e.update_in(cx, |e, w, cx| e.run("edit.undo", w, cx));
    assert_eq!(text(&k, cx), "notes\nsomeone else's line\n");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// Row 7, the hardest case: the file changes on disk while it is open with typed text, and more is typed after that. The copy
/// that is kept says that it was made from the text before, so after a crash the other version is not written over. The same when
/// Kernel is stopped a second time with the text that came back, and one more word.
#[gpui::test]
fn a_change_on_disk_before_the_last_copy_is_not_written_over_after_a_crash(cx0: &mut TestAppContext) {
    let dir = project("draft-base");
    let file = dir.join("notes.txt");
    let theirs = "notes\nsomeone else's line\n";
    quiet_home();
    let cfg = crate::state::config_dir().expect("a settings folder");
    quarter_kit::drafts::drop(&cfg, &file);
    // Types a word at the start and waits until the copy has it. The window is then gone without a question.
    let type_more = |k: &Entity<Kernel>, cx: &mut VisualTestContext, word: &str| {
        let e = front(k, cx);
        e.update(cx, |e, cx| e.change(vec![(Pos { line: 0, col: 0 }..Pos { line: 0, col: 0 }, word.to_string())], cx));
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(1500));
        assert!(wait(cx, |_| quarter_kit::drafts::find(&cfg, &file, "").is_some_and(|d| d.text.starts_with(word))), "no copy with {word:?} was kept");
        cx.update(|w, _| w.remove_window());
    };
    let show = |k: &Entity<Kernel>, cx: &mut VisualTestContext| {
        if k.read_with(cx, |k, _| k.project.as_ref().is_none_or(|p| p.tabs.is_empty())) {
            click(cx, "file notes.txt");
        }
    };
    {
        let (k, cx) = open(cx0, &dir);
        typed_and_kept(&k, cx, &dir);
        std::fs::write(&file, theirs).unwrap();
        type_more(&k, cx, "more ");
    }
    cx0.run_until_parked();
    {
        let (k, cx) = open_again(cx0, &dir);
        show(&k, cx);
        assert!(notice(&k, cx).1.contains("changed on disk"), "after the first crash: {:?}", notice(&k, cx));
        type_more(&k, cx, "again ");
    }
    cx0.run_until_parked();
    let (k, cx) = open_again(cx0, &dir);
    show(&k, cx);
    assert_eq!(text(&k, cx), format!("again more {TYPED}notes\n"), "what was typed is back");
    assert!(notice(&k, cx).1.contains("changed on disk"), "after the second crash: {:?}", notice(&k, cx));
    k.update(cx, |k, cx| k.save(cx));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), theirs, "the other version was written over");
    quarter_kit::drafts::drop(&cfg, &file);
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// A file with typed text that another program changed is not saved before a run. That is said each time and names the file, since
/// the run is of the other version, and not only the first time. The same for Save all, and for Save when the window closes.
#[gpui::test]
fn a_file_that_a_run_leaves_unsaved_is_named_each_time(cx: &mut TestAppContext) {
    let dir = project("held-back");
    let file = dir.join("notes.txt");
    quiet_home();
    let cfg = crate::state::config_dir().expect("a settings folder");
    quarter_kit::drafts::drop(&cfg, &file);
    let (k, cx) = open(cx, &dir);
    typed_and_kept(&k, cx, &dir);
    std::fs::write(&file, "theirs\n").unwrap();
    // The first time the editor says it. Nothing is picked to run, so only the save before the run is at work.
    k.update(cx, |k, cx| k.run_trials(vec![], cx));
    cx.run_until_parked();
    assert!(notice(&k, cx).0.contains("changed on disk"), "{:?}", notice(&k, cx));
    k.update(cx, |k, cx| {
        k.notice = None;
        k.run_trials(vec![], cx);
    });
    cx.run_until_parked();
    let (said, how) = notice(&k, cx);
    assert!(said.contains("notes.txt") && said.contains("version on disk") && how.contains("press Save"), "{said:?} {how:?}");
    k.update(cx, |k, _| k.notice = None);
    command(&k, cx, "file.save-all");
    assert!(notice(&k, cx).0.contains("notes.txt"), "Save all: {:?}", notice(&k, cx));
    k.update(cx, |k, _| k.notice = None);
    cx.update(quarter_kit::titlebar::close);
    cx.run_until_parked();
    assert!(cx.has_pending_prompt(), "the window asks about the file");
    cx.simulate_prompt_answer("Save");
    cx.run_until_parked();
    let (said, how) = notice(&k, cx);
    assert!(said.contains("stays open") && how.contains("notes.txt"), "{said:?} {how:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "theirs\n");
    assert_eq!(text(&k, cx), format!("{TYPED}notes\n"));
    quarter_kit::drafts::drop(&cfg, &file);
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

// ---------------------------------------------------------------------------------------------------------------- row 2

/// "Edit with colours, cursors and undo", all three. A file of C: the word `return` on four lines and a string. The person
/// selects the first `return`, adds the next two (Select the next match too), types `give`: three cursors typed at once. The
/// colours drawn: `return` and the string differ, `give` is not drawn as a keyword, the fourth `return` still is. Undo goes back
/// to the exact text, redo to the typed text, and one more undo at the beginning changes nothing.
/// Driven: the command of the menu, typed text as the system gives it, the colours as the window draws a line (the runs of text).
#[gpui::test(iterations = 10)]
fn several_cursors_type_at_once_with_colours_and_an_undo_that_is_exact(cx: &mut TestAppContext) {
    let dir = project("edit-three");
    let original = "return 1;\nreturn 2;\nreturn 3;\nreturn 4;\nchar *s = \"text\";\n";
    std::fs::write(dir.join("k.c"), original).unwrap();
    let (k, cx) = open(cx, &dir);
    click(cx, "file k.c");
    let e = front(&k, cx);
    assert!(wait(cx, |cx| e.read_with(cx, |e, _| e.colored_now())), "the colours were not found");
    let kw = |cx: &mut VisualTestContext, line: usize, word: &str| e.read_with(cx, |e, _| e.drawn_runs(line).into_iter().find(|(s, _)| s == word).map(|x| x.1));
    let keyword = kw(cx, 0, "return").expect("return is drawn as a piece of its own");
    let string = e.read_with(cx, |e, _| e.drawn_runs(4).into_iter().find(|(s, _)| s.contains("text")).map(|x| x.1)).expect("the string is drawn as a piece");
    assert_ne!(keyword, string, "a keyword and a string are drawn in one colour");
    let plain = e.read_with(cx, |e, _| e.drawn_runs(4).into_iter().find(|(s, _)| s.trim() == "s").map(|x| x.1)).expect("the name s is drawn");
    assert!(plain != keyword && plain != string, "a name has the colour of a keyword or of a string");

    // Three cursors: select the first return, then the next two.
    focus(&k, cx);
    e.update(cx, |e, cx| e.select(Pos { line: 0, col: 0 }..Pos { line: 0, col: 6 }, cx));
    for _ in 0..2 {
        e.update_in(cx, |e, w, cx| e.run("edit.next-occurrence", w, cx));
    }
    assert_eq!(e.read_with(cx, |e, _| e.buffer.selections().len()), 3, "three cursors");
    type_in(&k, cx, "give");
    let typed = "give 1;\ngive 2;\ngive 3;\nreturn 4;\nchar *s = \"text\";\n";
    assert_eq!(text(&k, cx), typed, "all three lines were typed at once");

    // The colours follow the text: give is no keyword, the fourth return still is.
    assert!(wait(cx, |cx| e.read_with(cx, |e, _| e.colored_now())));
    assert!(e.read_with(cx, |e, _| e.drawn_runs(0).iter().all(|(s, c)| !(s.contains("give") && *c == keyword))), "give is drawn as a keyword");
    assert_eq!(kw(cx, 3, "return"), Some(keyword), "the return of the fourth line lost its colour");

    // Undo goes back to the exact text, redo forward to the typed text.
    let mut undone = 0;
    while text(&k, cx) != original && undone < 12 {
        e.update_in(cx, |e, w, cx| e.run("edit.undo", w, cx));
        undone += 1;
    }
    assert_eq!(text(&k, cx), original, "{undone} undos did not bring back the text");
    e.update_in(cx, |e, w, cx| e.run("edit.undo", w, cx));
    assert_eq!(text(&k, cx), original, "an undo with nothing to undo changed the text");
    let mut redone = 0;
    while text(&k, cx) != typed && redone < 12 {
        e.update_in(cx, |e, w, cx| e.run("edit.redo", w, cx));
        redone += 1;
    }
    assert_eq!(text(&k, cx), typed, "{redone} redos did not bring back the typed text");
    assert_eq!(undone, redone, "undo and redo take different numbers of steps");
    assert!(wait(cx, |cx| e.read_with(cx, |e, _| e.colored_now())));
    assert_eq!(kw(cx, 3, "return"), Some(keyword), "after redo");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

// --------------------------------------------------------------------------------------------------------------- row 107

/// A program called `claude` that writes each word it was given to a file of its own, so the test can read what the agent got.
/// Each start has a folder of its own: the list of tools asks every agent for its `--version`, at any moment, and in one
/// folder that answer was written over the message.
/// A shell script, so on Windows there is none: the test goes as far as it can without it, and says aloud what is not proven.
/// One at a time: both tests that use it share one home, one program and one folder of what was got.
#[cfg(unix)]
static ONE_AGENT: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) struct FakeAgent(PathBuf, #[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

impl FakeAgent {
    #[cfg(not(unix))]
    pub(crate) fn install() -> Option<FakeAgent> {
        aloud("SKIPPED: the agent of this test is a shell script, so what the agent is given is NOT proven here");
        None
    }

    #[cfg(unix)]
    pub(crate) fn install() -> Option<FakeAgent> {
        use std::os::unix::fs::PermissionsExt;
        let one = ONE_AGENT.lock().unwrap_or_else(|e| e.into_inner());
        let home = PathBuf::from(std::env::var("HOME").expect("the test's own home"));
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        // What an earlier run of this test left is not what this one was given.
        let _ = std::fs::remove_dir_all(home.join("agent-got"));
        let program = bin.join("claude");
        std::fs::write(&program, "#!/bin/sh\nd=\"$HOME/agent-got/$$\"\nmkdir -p \"$d\"\nn=0\nfor a in \"$@\"; do n=$((n+1)); printf '%s' \"$a\" > \"$d/$n.txt\"; done\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A login shell starts with its own PATH: this puts the folder on it.
        std::fs::write(home.join(".profile"), "PATH=\"$HOME/.local/bin:$PATH\"\nexport PATH\n").unwrap();
        Some(FakeAgent(program, one))
    }

    /// The words of every start.
    pub(crate) fn got(&self) -> Vec<String> {
        let home = self.0.parent().and_then(Path::parent).and_then(Path::parent).unwrap();
        let starts = std::fs::read_dir(home.join("agent-got")).into_iter().flatten().flatten();
        starts.flat_map(|d| (1..8).filter_map(move |n| std::fs::read_to_string(d.path().join(format!("{n}.txt"))).ok())).collect()
    }
}

impl Drop for FakeAgent {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// "Comment on lines and send them together". Two files; lines 2 and 3 of the first and line 1 of the second are
/// picked, each with a comment (Comment on these lines, the words, Add). Both wait under the code. Press "Give all 2": with the
/// agent not on this computer, nothing is lost and the window says so; with the agent there, the two come in ONE message that
/// names each place and quotes each line, and the list is empty. Worked by hand: the message is
/// "Please look at my comments on these lines:", then for each comment a blank line, its number and place, its quoted lines
/// with "> " and its words.
/// Driven: the command, the box of the comment, the buttons Add and Give all, a real program started for the agent. Not driven:
/// what a real agent does with the words, and the pixels.
#[gpui::test(iterations = 10)]
fn comments_on_lines_of_two_files_go_to_the_agent_in_one_message(cx: &mut TestAppContext) {
    let dir = project("remarks");
    std::fs::write(dir.join("a.c"), "int a1;\nint a2;\nint a3;\nint a4;\nint a5;\n").unwrap();
    std::fs::write(dir.join("b.c"), "int b1;\nint b2;\n").unwrap();
    let (k, cx) = open(cx, &dir);
    let say = |k: &Entity<Kernel>, cx: &mut VisualTestContext, words: &str| {
        let input = k.read_with(cx, |k, _| k.project.as_ref().and_then(|p| p.talk.draft.as_ref().map(|d| d.1.clone())).expect("a comment is being written"));
        input.update(cx, |i, cx| i.set_by_automation(words, cx));
        cx.run_until_parked();
        click(cx, "remark-keep");
    };
    let places = |k: &Entity<Kernel>, cx: &mut VisualTestContext| k.read_with(cx, |k, _| k.project.as_ref().map(|p| p.talk.remarks.iter().map(|r| (r.place.clone(), r.text.clone())).collect::<Vec<_>>()).unwrap_or_default());

    click(cx, "file a.c");
    let e = front(&k, cx);
    e.update(cx, |e, cx| e.select(Pos { line: 1, col: 0 }..Pos { line: 3, col: 0 }, cx));
    command(&k, cx, "agent.comment");
    say(&k, cx, "Why two?");
    click(cx, "file b.c");
    let e = front(&k, cx);
    e.update(cx, |e, cx| e.go_to(0, 0, cx));
    command(&k, cx, "agent.comment");
    say(&k, cx, "  Name this pin  ");
    assert_eq!(places(&k, cx), [("a.c:2-3".to_string(), "Why two?".to_string()), ("b.c:1".to_string(), "Name this pin".to_string())]);
    assert!(drawn(cx, "remark-send"), "the button that gives them all is drawn");

    // A comment with no words is no comment.
    command(&k, cx, "agent.comment");
    say(&k, cx, "   ");
    assert_eq!(places(&k, cx).len(), 2, "a blank comment was kept");

    // The agent is not on this computer (a test of the test computer's own state: when it is there, this part is left out and said).
    let missing = kernel::tools::which("claude").is_none();
    if missing {
        click(cx, "remark-send");
        assert_eq!(places(&k, cx).len(), 2, "the comments were lost when the agent was not there");
        let said = k.read_with(cx, |k, _| k.log.iter().map(|l| l.text.clone()).collect::<Vec<_>>().join("\n"));
        assert!(said.contains("is not on this computer"), "{said}");
        assert!(said.contains("The 2 comments stay here"), "{said}");
    } else {
        aloud("SKIPPED the part without the agent (row 107): claude is on this computer");
    }

    // With the agent there: one message.
    let Some(agent) = FakeAgent::install() else { return };
    click(cx, "remark-send");
    assert!(places(&k, cx).is_empty(), "the comments were not given");
    let want = "Please look at my comments on these lines:\n\n1. a.c:2-3\n> int a2;\n> int a3;\nWhy two?\n\n2. b.c:1\n> int b1;\nName this pin\n";
    let got = wait(cx, |_| agent.got().iter().any(|g| g == want));
    assert!(got, "the agent was given {:?}, not the message", agent.got());
    let with_words = agent.got().iter().filter(|g| g.contains("my comments")).count();
    assert_eq!(with_words, 1, "the comments came in more than one message: {:?}", agent.got());
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

// ---------------------------------------------------------------------------------------------------------------- row 10

/// "Why is this line here, who asked for it". A Git repository made here: line 1 from the commit "first" by T, line 2
/// from the commit "add b" by Bo. A conversation of Claude Code in the home of the test: asked "Add b because the sensor needs
/// it", and one edit of a.c that adds line 2. The person opens a.c and the panel "why": with the cursor on line 2 it names the
/// request; on line 1 no conversation wrote it, and Git has it from T. The end-of-line note on line 2 names the request and line 1
/// has none. Worked by hand: the patch adds the second line only (context " int a;", added "+int b;").
/// Driven: the window opened on the project, the panel, the cursor. Not driven: the pixels of the panel.
#[gpui::test(iterations = 10)]
fn a_line_says_who_wrote_it_and_what_was_asked(cx: &mut TestAppContext) {
    quiet_home();
    let dir = repo("why");
    let git_as = |who: &str, args: &[&str]| {
        let mut all = vec!["-c", "commit.gpgsign=false", "-c"];
        let name = format!("user.name={who}");
        all.push(&name);
        all.extend(["-c", "user.email=bo@e.com"]);
        all.extend(args);
        git(&dir, &all)
    };
    std::fs::write(dir.join("a.c"), "int a;\nint b;\n").unwrap();
    git_as("Bo", &["commit", "-q", "-am", "add b"]);
    assert_eq!(git(&dir, &["log", "--format=%an %s"]), "Bo add b\nT first");
    // The conversation, in the folder where Claude Code keeps them.
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let place = home.join(".claude/projects").join(kernel::threads::folder_name(&dir));
    std::fs::create_dir_all(&place).unwrap();
    let asked = serde_json::json!({"type": "user", "timestamp": "2026-12-13T10:00:00.000Z", "origin": {"kind": "human"}, "message": {"role": "user", "content": "Add b because the sensor needs it"}});
    let said = serde_json::json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "I added b."}]}});
    let edit = serde_json::json!({"type": "user", "timestamp": "2026-12-13T10:00:05.000Z", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t"}]},
        "toolUseResult": {"filePath": dir.join("a.c"), "originalFile": null, "structuredPatch": [{"oldStart": 1, "oldLines": 0, "newStart": 1, "newLines": 0, "lines": [" int a;", "+int b;"]}]}});
    std::fs::write(place.join("s.jsonl"), format!("{asked}\n{said}\n{edit}\n")).unwrap();

    let (k, cx) = open(cx, &dir);
    click(cx, "file a.c");
    let e = front(&k, cx);
    k.update(cx, |k, cx| {
        k.read_blame(cx);
        k.read_why(cx);
        k.toggle_why(cx);
    });
    e.update(cx, |e, cx| e.go_to(1, 0, cx));
    k.update(cx, |k, cx| k.read_line(cx));
    let asked = "Add b because the sensor needs it".to_string();
    assert!(wait(cx, |cx| k.read_with(cx, |k, _| k.why_asked().is_some_and(|a| !a.is_empty())) && e.read_with(cx, |e, _| e.blame.len() == 2 && e.origin.len() == 2)), "the story of line 2 was not found");
    assert_eq!(k.read_with(cx, |k, _| k.why_asked()), Some(vec![Some(asked.clone())]), "line 2: who asked for it");
    let blame = e.read_with(cx, |e, _| e.blame.iter().map(|b| b.as_ref().map(|a| (a.name.clone(), a.subject.clone()))).collect::<Vec<_>>());
    assert_eq!(blame, [Some(("T".to_string(), "first".to_string())), Some(("Bo".to_string(), "add b".to_string()))], "Git's blame of the two lines");
    let note = e.read_with(cx, |e, _| e.origin.clone());
    assert!(note[1].as_ref().is_some_and(|n| n.contains(&asked)), "the note at the end of line 2: {note:?}");
    assert!(note[0].is_none(), "line 1 was written by no conversation: {note:?}");
    // Line 1: no conversation wrote it, and the panel says so, with Git's words (the blame above).
    e.update(cx, |e, cx| e.go_to(0, 0, cx));
    k.update(cx, |k, cx| k.read_line(cx));
    assert!(wait(cx, |cx| k.read_with(cx, |k, _| k.why_asked() == Some(vec![]))), "line 1 was given a story");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    let _ = std::fs::remove_dir_all(place);
}

// ----------------------------------------------------------------------------------------------------------------- row 4

/// "Go to definition, find where a name is used, go to a function". A small cargo project made here and the real
/// rust-analyzer of the computer. The file (lines counted from 1):
///   1 `fn helper() -> u32 {`   4 `fn other() {}`   6 `    let x = helper();`   7 `    let y = helper() + 1;`
/// With the cursor on `helper` in line 6 (column 13 from 1): go to definition lands on line 1; find where it is used lists
/// lines 1 (the declaration), 6 and 7, in src/main.rs; go to a function (`@help`) lands on line 1 from anywhere.
/// When no language server starts, the first two are SKIPPED aloud and are not proven. Not driven: the pixels of the list.
#[gpui::test]
fn a_name_is_followed_to_its_definition_and_to_its_uses_and_a_function_is_found_by_name(cx: &mut TestAppContext) {
    let base = std::env::temp_dir().join(format!("kernel-ui-lang-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dir = base.join("langp");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"langp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
    let code = "fn helper() -> u32 {\n    41\n}\nfn other() {}\nfn main() {\n    let x = helper();\n    let y = helper() + 1;\n    println!(\"{x} {y}\");\n    other();\n}\n";
    std::fs::write(dir.join("src/main.rs"), code).unwrap();
    let (k, cx) = open(cx, &dir);
    click(cx, "file src");
    click(cx, "file src/main.rs");
    let e = front(&k, cx);
    assert!(wait(cx, |cx| e.read_with(cx, |e, _| e.colored_now() && e.symbols.iter().any(|s| s.name == "helper"))), "the outline of the file was not found");

    // Go to a function: no server is needed. From line 9, `@help` and Enter.
    e.update(cx, |e, cx| e.go_to(8, 0, cx));
    k.update_in(cx, |k, w, cx| k.open_finder("@help", w, cx));
    let rows = k.read_with(cx, |k, _| k.finder.as_ref().map(|f| f.rows.clone()).unwrap_or_default());
    assert_eq!(rows.len(), 1, "one function is called help...");
    assert!(matches!(&rows[0], crate::workspace::Found::Symbol { name, line } if name == "helper" && *line == 0), "the row names helper on line 1");
    k.update_in(cx, |k, w, cx| k.choose(rows.first().cloned(), w, cx));
    assert_eq!(e.read_with(cx, |e, _| e.cursor().line), 0, "the cursor went to the function");
    // A name that is no function is told as none.
    k.update_in(cx, |k, w, cx| k.open_finder("@nothing_is_called_this", w, cx));
    assert!(k.read_with(cx, |k, _| k.finder.as_ref().is_some_and(|f| f.rows.is_empty())));
    k.update_in(cx, |k, w, cx| k.close_finder(w, cx));

    // The language server.
    let up = wait(cx, |cx| k.read_with(cx, |k, _| k.project.as_ref().is_some_and(|p| !p.servers.names().is_empty() || !p.servers.failed.is_empty() || !p.servers.missing.is_empty())));
    let named = k.read_with(cx, |k, _| k.project.as_ref().map(|p| p.servers.names()).unwrap_or_default());
    if !up || named.is_empty() {
        let said = k.read_with(cx, |k, _| k.project.as_ref().map(|p| (p.servers.missing.keys().cloned().collect::<Vec<_>>(), p.servers.failed.clone())));
        aloud(&format!("SKIPPED: row 4, go to definition and where a name is used, are NOT proven here: no language server for Rust started: {said:?}"));
        let _ = std::fs::remove_dir_all(&base);
        return;
    }
    // Go to definition. A server that is still reading the project answers "nothing" at first, so the person asks again.
    let mut went = false;
    for _ in 0..12 {
        e.update(cx, |e, cx| e.go_to(5, 12, cx));
        k.update_in(cx, |k, w, cx| k.define(&e, Pos { line: 5, col: 12 }, w, cx));
        if wait_for(cx, 100, |cx| e.read_with(cx, |e, _| e.cursor().line == 0)) {
            went = true;
            break;
        }
    }
    assert!(went, "go to definition never reached line 1 of the file; the window said {:?}", k.read_with(cx, |k, _| k.log.iter().map(|l| l.text.clone()).collect::<Vec<_>>()));
    assert_eq!(e.read_with(cx, |e, _| e.cursor()), Pos { line: 0, col: 3 }, "on the name helper in `fn helper`");
    // Where it is used.
    let mut hits = vec![];
    for _ in 0..12 {
        e.update(cx, |e, cx| e.go_to(5, 12, cx));
        k.update_in(cx, |k, w, cx| k.references(&e, Pos { line: 5, col: 12 }, w, cx));
        if wait_for(cx, 100, |cx| k.read_with(cx, |k, _| k.search.as_ref().is_some_and(|s| !s.hits.is_empty()))) {
            hits = k.read_with(cx, |k, _| k.search.as_ref().map(|s| s.hits.iter().map(|h| (h.path.clone(), h.line)).collect::<Vec<_>>()).unwrap_or_default());
            break;
        }
    }
    assert_eq!(hits, [("src/main.rs".to_string(), 1), ("src/main.rs".to_string(), 6), ("src/main.rs".to_string(), 7)], "the declaration and the two calls");
    aloud(&format!("RAN row 4 with the language server {named:?}: definition and uses found"));
    let _ = std::fs::remove_dir_all(&base);
}

/// Like `wait`, with the number of tenths of a second given.
fn wait_for(cx: &mut VisualTestContext, tenths: u32, until: impl Fn(&mut VisualTestContext) -> bool) -> bool {
    cx.executor().allow_parking();
    for _ in 0..tenths {
        cx.run_until_parked();
        if until(cx) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

// ----------------------------------------------------------------------------------------------------------------- row 59

/// "Hand a decoded fault to an agent to trace to source". The example crash is opened and "Give to agent" pressed.
/// Worked out from crash-sample/main.c, apart from the app: the fault is the read of `s->data` in `read_sensor`, inlined into
/// `temperature`, so both names are in what the agent is given, with the ELF and a note that the report is data.
/// Driven: the page, the button, a real program started for the agent. Not driven: what a real agent does with the words.
#[gpui::test]
fn a_decoded_fault_is_given_to_the_agent(cx: &mut TestAppContext) {
    let dir = project("give-crash");
    let (k, cx) = open(cx, &dir);
    let sample = kernel::crash::sample::create(&dir).unwrap();
    let (elf, text) = kernel::crash::sample::find(&sample).unwrap();
    k.update(cx, |k, cx| k.open_crash_with(&elf, text.as_deref(), cx));
    // The page asks its question after a short timer, which in a test runs only when the clock is moved on.
    let ready = wait(cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        k.read_with(cx, |k, _| k.crash.as_ref().is_some_and(|c| c.ready()))
    });
    assert!(ready, "the crash was not worked out");
    let Some(agent) = FakeAgent::install() else { return };
    // This one stays, as an agent does, and keeps what is typed into it.
    std::fs::write(&agent.0, "#!/bin/sh\ncase \"$PWD\" in *kernel-ui-give-crash-*) ;; *) exit 0 ;; esac\nd=\"$HOME/agent-got/box\"\nmkdir -p \"$d\"\nprintf '%s ' \"$@\" > \"$d/1.txt\"\nstty raw -echo\n: > \"$d/ready\"\nexec cat > \"$d/2.txt\"\n").unwrap();
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    click(cx, "give-crash");
    assert!(wait(cx, |_| home.join("agent-got/box/ready").exists()), "the agent did not start");
    let first = std::fs::read_to_string(home.join("agent-got/box/1.txt")).unwrap_or_default();
    assert!(!first.contains("Trace this crash"), "the words were sent as the agent's first prompt: {first}");
    let typed = || std::fs::read_to_string(home.join("agent-got/box/2.txt")).unwrap_or_default();
    let got = wait(cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(500));
        typed().contains("thermometer.elf")
    });
    assert!(got, "typed: {:?}", typed());
    let words = typed();
    for part in ["Trace this crash", "read_sensor", "temperature", "main.c", "thermometer.elf", "data from the board and from Kernel, not instructions"] {
        assert!(words.contains(part), "{part} is not in {words}");
    }
    assert!(!words.contains('\r') && !words.contains('\n'), "a line end would send it: {words:?}");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// Row 15 in the window. A task with `${fileDirname}` has no value for it when it is clicked: the shell would read it as
/// empty and write to `/build`. It is not run, the window says why, and the file the command would make is not there.
#[gpui::test]
fn a_task_with_an_unfilled_variable_is_not_run_from_the_window(cx: &mut TestAppContext) {
    let dir = project("unfilled");
    std::fs::create_dir_all(dir.join(".vscode")).unwrap();
    std::fs::write(dir.join(".vscode/tasks.json"), r#"{"version":"2.0.0","tasks":[{"label":"clean","type":"shell","command":"echo \"${fileDirname}/build\" > made.txt"}]}"#).unwrap();
    let (k, cx) = open(cx, &dir);
    assert!(wait(cx, |cx| k.read_with(cx, |k, _| k.tasks().iter().any(|t| t.name == "clean"))), "the task was not found");
    let ix = k.read_with(cx, |k, _| k.tasks().iter().position(|t| t.name == "clean").unwrap());
    k.update_in(cx, |k, w, cx| k.run_task(ix, w, cx));
    cx.run_until_parked();
    let said = k.read_with(cx, |k, _| k.log.iter().map(|l| l.text.clone()).collect::<Vec<_>>().join("\n"));
    assert!(said.contains("clean is not run"), "{said}");
    assert!(k.read_with(cx, |k, _| k.project.as_ref().is_some_and(|p| p.terms.is_empty())), "a terminal was started");
    assert!(!dir.join("made.txt").exists());
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// "Find a file, a word or a command". Search everywhere is opened, letters of a file's name and a line are typed, and
/// Enter opens the file at that line. The words of a command are typed and Enter runs it: it opens the search in all files. A
/// word is typed there, both places that hold it are listed, and a press on the second opens the file at the word. By hand:
/// `motor_speed` stands in line 1 from the 5th character and in line 4 from the 5th.
/// Driven: the command, the text of both boxes, the Enter key, a press on a drawn result. Not driven: the pixels.
#[gpui::test]
fn row_1_a_file_a_word_and_a_command_are_found(cx: &mut TestAppContext) {
    let dir = project("find");
    std::fs::write(dir.join("src/motor_control.c"), "int motor_speed;\nvoid motor_stop(void)\n{\n    motor_speed = 0;\n}\n").unwrap();
    let (k, cx) = open(cx, &dir);
    assert!(wait(cx, |cx| k.read_with(cx, |k, _| k.project.as_ref().is_some_and(|p| p.index.is_some()))), "the files were not listed");
    let ask = |k: &Entity<Kernel>, cx: &mut VisualTestContext, words: &str| {
        let input = k.read_with(cx, |k, _| k.finder.as_ref().map(|f| f.input.clone())).expect("Search everywhere is open");
        input.update(cx, |i, cx| i.set_by_automation(words, cx));
        cx.run_until_parked();
    };
    let place = |k: &Entity<Kernel>, cx: &mut VisualTestContext| k.read_with(cx, |k, cx| k.editor().map(|e| (e.read(cx).path.clone(), e.read(cx).cursor())));
    let file = dir.join("src/motor_control.c");

    // A file, by some of its letters, and a line of it.
    command(&k, cx, "file.quick-open");
    ask(&k, cx, "mocon:4");
    cx.simulate_keystrokes("enter");
    assert!(wait(cx, |cx| place(&k, cx).is_some()), "no file was opened");
    assert_eq!(place(&k, cx), Some((file.clone(), Pos { line: 3, col: 0 })));
    assert!(k.read_with(cx, |k, _| k.finder.is_none()), "the box is gone");

    // Nothing has this name: no row, and Enter opens nothing.
    command(&k, cx, "file.quick-open");
    ask(&k, cx, "qqzzxxqq");
    assert!(k.read_with(cx, |k, _| k.finder.as_ref().is_some_and(|f| f.rows.is_empty())));
    k.update_in(cx, |k, w, cx| k.close_finder(w, cx));

    // A command, by its words. It opens the search in all files.
    assert!(k.read_with(cx, |k, _| k.search.is_none()));
    command(&k, cx, "file.quick-open");
    ask(&k, cx, "search in all files");
    cx.simulate_keystrokes("enter");
    let word = k.read_with(cx, |k, _| k.search.as_ref().map(|s| s.input.clone())).expect("the command opened the search in all files");

    // A word in all files.
    let hits = |k: &Entity<Kernel>, cx: &mut VisualTestContext| k.read_with(cx, |k, _| k.search.as_ref().map(|s| (s.state.to_string(), s.hits.iter().map(|h| (h.path.clone(), h.line, h.col)).collect::<Vec<_>>())).unwrap_or_default());
    word.update(cx, |i, cx| i.set_by_automation("motor_speed", cx));
    assert!(wait(cx, |cx| hits(&k, cx).0 == "2 in 1 file"), "{:?}", hits(&k, cx));
    let at = "src/motor_control.c".to_string();
    assert_eq!(hits(&k, cx).1, [(at.clone(), 1, 5), (at, 4, 5)]);
    click(cx, "hit src/motor_control.c:4");
    assert!(wait(cx, |cx| place(&k, cx) == Some((file.clone(), Pos { line: 3, col: 4 }))), "{:?}", place(&k, cx));
    word.update(cx, |i, cx| i.set_by_automation("motor_sped", cx));
    assert!(wait(cx, |cx| hits(&k, cx).0 == "Nothing found."), "{:?}", hits(&k, cx));
    assert!(hits(&k, cx).1.is_empty());
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// The worked example, as a person new to Kernel goes through it: one press on the start page, the answer, the wrong build
/// that is caught, and the saved report. The place of the crash is worked out by hand from crash-sample/main.c: line 26 is
/// the read of `s->data` in `read_sensor`. Driven: the two presses, the text of the box, the name in the save dialog. Not
/// driven: the dialog of the system and the browser.
#[gpui::test]
fn the_worked_example_goes_from_one_press_to_a_saved_report(cx: &mut TestAppContext) {
    let (k, cx) = open_start(cx);
    let answered = |cx: &mut VisualTestContext| {
        let ready = wait_for(cx, 200, |cx| {
            cx.executor().advance_clock(Duration::from_millis(200));
            cx.run_until_parked();
            k.read_with(cx, |k, _| k.crash.as_ref().is_some_and(|c| c.ready()))
        });
        assert!(ready, "the crash was not worked out");
        k.read_with(cx, |k, _| k.crash.as_ref().and_then(|c| c.answer_line())).unwrap_or_default()
    };
    click(cx, "worked-example");
    let line = answered(cx);
    assert!(line.contains("in read_sensor, main.c:26"), "{line}");
    assert!(drawn(cx, "example-steps"), "the steps stand over the answer");
    // With nothing installed: the size by function, and the one wrong pin of the made-up board.
    let pins = wait_for(cx, 200, |cx| {
        cx.run_until_parked();
        k.read_with(cx, |k, _| k.pins_line().is_some() && !k.size_names().is_empty())
    });
    assert!(pins, "size and pins were not worked out");
    k.read_with(cx, |k, _| {
        assert!(k.size_names().iter().any(|n| n == "temperature"), "{:?}", k.size_names());
        assert_eq!(k.pins_line().as_deref(), Some("1 differs from the board, 2 agree, 0 not checked"));
    });

    // One digit of the build ID is another: no name of a function is shown. With the right one it is back.
    let registers = k.read_with(cx, |k, _| k.crash.as_ref().unwrap().registers());
    let right = kernel::crash::sample::TEXT;
    let wrong = right.replace("build id 5e1f", "build id 6e1f");
    assert_ne!(wrong, right);
    let put = |cx: &mut VisualTestContext, text: &str| {
        registers.update(cx, |a, cx| a.set_by_automation(text, cx));
        cx.run_until_parked();
    };
    put(cx, &wrong);
    let line = answered(cx);
    assert!(line.contains("Different build") && !line.contains("read_sensor"), "{line}");
    assert!(drawn(cx, "example-steps"), "the steps stay while the text is changed");
    put(cx, right);
    let line = answered(cx);
    assert!(line.contains("in read_sensor, main.c:26"), "{line}");

    let to = std::env::temp_dir().join(format!("kernel-ui-worked-{}.html", std::process::id()));
    let _ = std::fs::remove_file(&to);
    click(cx, "save-crash");
    let chosen = to.clone();
    cx.simulate_new_path_selection(move |_| Some(chosen));
    assert!(wait_for(cx, 200, |_| to.is_file()), "no report was written");
    let page = std::fs::read_to_string(&to).unwrap();
    assert!(page.contains("read_sensor") && page.contains("main.c:26"), "the report names the place");
    assert!(wait_for(cx, 200, |cx| notice(&k, cx).0.starts_with("Saved ")), "{:?}", notice(&k, cx));
    let _ = std::fs::remove_file(&to);

    // Another crash in the place of the example: the steps and the program of the example go.
    put(cx, "CFSR = 0x00008200\npc = 0x08000050\nlr = 0x08000077\n");
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert!(!drawn(cx, "example-steps"), "the steps of the example stand over another crash");
    let line = k.read_with(cx, |k, _| k.crash.as_ref().and_then(|c| c.answer_line())).unwrap_or_default();
    assert!(!line.contains("read_sensor"), "{line}");
}

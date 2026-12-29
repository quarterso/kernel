//! Real programs in a real pseudoterminal.
#![cfg(target_os = "linux")]

mod common;
use common::{config, sh, start};

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use quarter_term::*;

#[test]
fn output_and_exit_codes() {
    let s = sh("printf 'hello\\nworld'");
    let (code, screen) = s.finish();
    assert_eq!(code, Some(0));
    assert_eq!(screen.text(), "hello\nworld");
    assert_eq!(screen.cursor, Some(Cursor { row: 1, col: 5, shape: CursorShape::Block }));
    assert_eq!((screen.cols, screen.rows, screen.cells.len(), screen.cells[0].len()), (80, 24, 24, 80));
    assert!(!s.term.is_running());
    assert_eq!(s.term.process_id(), None);

    assert_eq!(sh("exit 7").finish().0, Some(7));
    assert_eq!(sh("kill -9 $$").finish().0, None);
}

/// The end of a short program must not overtake its output, however often the window looks.
#[test]
fn the_last_output_is_never_lost() {
    for n in 0..60 {
        let s = sh(&format!("seq 1 2000; echo last {n}"));
        let (code, screen) = s.finish();
        assert_eq!(code, Some(0));
        assert_eq!(screen.row_text(22), format!("last {n}"));
        assert_eq!(screen.row_text(21), "2000");
    }
}

#[test]
fn the_environment() {
    let mut c = config("sh", &["-c", "echo $TERM $COLORTERM $TERM_PROGRAM $MINE; stty size; pwd"]);
    c.env = vec![("MINE".into(), "a b".into())];
    c.cwd = Some("/usr".into());
    (c.cols, c.rows) = (100, 30);
    assert_eq!(start(c).finish().1.text(), "xterm-256color truecolor Kernel a b\n30 100\n/usr");
}

#[test]
fn colours_and_styles() {
    let s = sh("printf '\\033[31mr\\033[1;4;92mg\\033[0;3;9;38;5;200mi\\033[0;2;7;48;2;1;2;3mt\\033[0;8mh\\033[0mp'");
    let row = s.finish().1.cells.remove(0);
    let d = Cell::default();
    assert_eq!(row[0], Cell { text: 'r', fg: Color::Indexed(1), ..d.clone() });
    assert_eq!(row[1], Cell { text: 'g', fg: Color::Indexed(10), bold: true, underline: true, ..d.clone() });
    assert_eq!(row[2], Cell { text: 'i', fg: Color::Indexed(200), italic: true, strike: true, ..d.clone() });
    assert_eq!(row[3], Cell { text: 't', bg: Color::Rgb(1, 2, 3), dim: true, inverse: true, ..d.clone() });
    assert_eq!(row[4], Cell { text: 'h', hidden: true, ..d.clone() });
    assert_eq!(row[5], Cell { text: 'p', ..d.clone() });
    assert_eq!(row[6], d);
}

#[test]
fn a_program_can_change_a_colour() {
    let s = sh("printf '\\033]4;1;#102030\\007\\033[31mx'");
    assert_eq!(s.finish().1.cells[0][0].fg, Color::Rgb(0x10, 0x20, 0x30));
}

#[test]
fn unicode_and_wide_characters() {
    let s = sh("printf '日本e\u{301}🎉x\\n'; printf '%79s日' a");
    let screen = s.finish().1;
    let row = &screen.cells[0];
    let shape: Vec<_> = row[..9].iter().map(|c| (c.text, c.wide, c.wide_spacer)).collect();
    let (w, n) = (|c| (c, true, false), |c| (c, false, false));
    let spacer = (' ', false, true);
    assert_eq!(shape, [w('日'), spacer, w('本'), spacer, n('e'), w('🎉'), spacer, n('x'), n(' ')]);
    assert_eq!(row[4].combining, "\u{301}");
    assert_eq!(screen.row_text(0), "日本e\u{301}🎉x");
    // One column is not enough for a wide character, so it goes to the next row.
    assert_eq!(screen.row_text(1), format!("{:>79}", "a"));
    assert_eq!(screen.row_text(2), "日");
}

#[test]
fn resizing_reaches_the_child() {
    let s = sh("trap 'stty size' WINCH; echo ready; while :; do sleep 0.02; done");
    s.until_text("ready");
    s.term.resize(100, 40, 8, 16);
    let screen = s.until_text("40 100");
    assert_eq!((screen.cols, screen.rows), (100, 40));
    // Nonsense sizes are held to what a terminal can be.
    s.term.resize(0, 0, 0, 0);
    s.until("the smallest", |x| (x.cols, x.rows) == (2, 1));
    s.term.resize(u16::MAX, u16::MAX, u16::MAX, u16::MAX);
    s.until("the largest", |x| (x.cols, x.rows) == (2000, 2000));
    s.term.resize(80, 24, 8, 16);
    s.until_text("24 80");
    assert!(s.term.is_running());
}

#[test]
fn narrowing_wraps_and_widening_joins() {
    let s = sh("printf abcdefghij; read x");
    s.until_text("abcdefghij");
    s.term.resize(4, 5, 0, 0);
    // The line with the cursor keeps its place, so the rows above it are now history.
    assert_eq!(s.term.snapshot().text(), "ij");
    s.term.scroll(2);
    assert_eq!(s.term.snapshot().text(), "abcd\nefgh\nij");
    s.term.resize(20, 5, 0, 0);
    assert_eq!(s.term.snapshot().text(), "abcdefghij");
}

#[test]
fn the_alternate_screen() {
    let s = sh("printf 'before'; printf '\\033[?1049h\\033[H\\033[?25lfull'; read x; printf '\\033[?1049l\\033[?25h'");
    let screen = s.until_text("full");
    assert!(screen.alt_screen);
    assert_eq!((screen.text().as_str(), screen.cursor, screen.history), ("full", None, 0));
    s.term.clear();
    assert_eq!(s.term.snapshot().text(), "full");
    s.term.key(&KeyPress::new(Key::Enter));
    let screen = s.finish().1;
    assert!(!screen.alt_screen);
    assert_eq!(screen.text(), "before");
    assert!(screen.cursor.is_some());
}

/// Puts the terminal in raw mode and prints the next bytes it gets as hex.
fn bytes_after(modes: &str, count: usize) -> common::Session {
    let s = sh(&format!("stty raw -echo; printf '{modes}ready\\r\\n'; head -c {count} | od -An -tx1 -v -w64"));
    s.until_text("ready");
    s
}

#[test]
fn keys_follow_the_mode_the_program_set() {
    let s = bytes_after("", 6);
    assert!(s.term.key(&KeyPress::new(Key::Up)));
    s.term.write(b"abc");
    assert_eq!(s.finish().1.row_text(1), " 1b 5b 41 61 62 63");

    let s = bytes_after("\\033[?1h", 3);
    s.term.key(&KeyPress::new(Key::Up));
    assert_eq!(s.finish().1.row_text(1), " 1b 4f 41");
}

#[test]
fn a_paste_is_marked_when_asked() {
    let s = bytes_after("\\033[?2004h", 15);
    s.term.paste("a\nb");
    assert_eq!(s.finish().1.row_text(1), " 1b 5b 32 30 30 7e 61 0d 62 1b 5b 32 30 31 7e");
}

#[test]
fn the_mouse_belongs_to_the_program_only_when_it_asks() {
    let click = MouseEvent {
        action: MouseAction::Press,
        button: MouseButton::Left,
        row: 2,
        col: 4,
        shift: false,
        ctrl: false,
        alt: false,
    };
    let s = bytes_after("", 1);
    assert!(!s.term.wants_mouse());
    assert!(!s.term.mouse(&click));

    let s = bytes_after("\\033[?1003h\\033[?1006h", 20);
    assert!(s.term.wants_mouse());
    let moved = MouseEvent { action: MouseAction::Move, ..click };
    assert!(s.term.mouse(&click));
    assert!(s.term.mouse(&moved));
    // The same cell again: claimed, but not sent twice.
    assert!(s.term.mouse(&moved));
    s.term.write(b"!!");
    // ESC [ < 0 ; 5 ; 3 M, then ESC [ < 3 2 ; 5 ; 3 M, then the first mark.
    assert_eq!(
        s.finish().1.row_text(1),
        " 1b 5b 3c 30 3b 35 3b 33 4d 1b 5b 3c 33 32 3b 35 3b 33 4d 21"
    );
}

#[test]
fn the_wheel_moves_a_full_screen_program() {
    let s = bytes_after("\\033[?1049h", 6);
    s.term.scroll(-2);
    assert_eq!(s.finish().1.row_text(1), " 1b 5b 42 1b 5b 42");
}

#[test]
fn focus_is_reported_when_asked() {
    let s = bytes_after("\\033[?1004h", 6);
    s.term.focus(true);
    s.term.focus(false);
    assert_eq!(s.finish().1.row_text(1), " 1b 5b 49 1b 5b 4f");
}

#[test]
fn questions_from_the_program() {
    // Where is the cursor? It is in the second row, first column.
    let s = sh("stty raw -echo; printf 'ready\\r\\n\\033[6n'; head -c 6 | od -An -tx1 -v");
    assert_eq!(s.finish().1.row_text(1), " 1b 5b 32 3b 31 52");

    // What is the background? Vim asks this to choose a light or dark theme.
    let s = sh("stty raw -echo; echo ready; head -c 1 >/dev/null; printf '\\033]11;?\\007'; head -c 24 | tail -c 23 | head -c 22; echo");
    s.until_text("ready");
    let grey = (0x1e, 0x20, 0x22);
    s.term.set_colors(TermColors { foreground: (0, 0, 0), background: grey, cursor: (0, 0, 0), ansi: [(0, 0, 0); 16] });
    s.term.write(b"g");
    s.until_text("]11;rgb:1e1e/2020/2222");
}

#[test]
fn title_bell_and_clipboard() {
    // "aGkgw6k=" is "hi é" in base64. The question mark asks to read the clipboard.
    let s = sh("printf '\\033]0;my\\001 title\\007\\007\\033]52;c;aGkgw6k=\\007\\033]52;c;?\\007'; read x");
    s.until("the events", |_| s.saw(&TermEvent::Clipboard("hi é".into())));
    s.until("the events", |_| s.saw(&TermEvent::Bell) && s.saw(&TermEvent::Title("my title".into())));
    assert_eq!(s.term.snapshot().title, "my title");
    assert_eq!(s.term.snapshot().text(), "", "the clipboard must not be given away");
}

#[test]
fn scrolling_back() {
    let s = sh("seq 1 100; read x");
    s.until("all lines", |x| x.row_text(22) == "100");
    let bottom = s.term.snapshot();
    assert_eq!((bottom.history, bottom.display_offset, bottom.row_text(0)), (77, 0, "78".into()));
    s.term.scroll(10);
    let up = s.term.snapshot();
    assert_eq!((up.display_offset, up.row_text(0), up.cursor), (10, "68".into(), None));
    s.term.scroll(i32::MAX);
    assert_eq!(s.term.snapshot().row_text(0), "1");
    s.term.scroll(i32::MIN);
    assert_eq!(s.term.snapshot().display_offset, 0);
    s.term.scroll(3);
    s.term.scroll_to_bottom();
    assert_eq!(s.term.snapshot(), bottom);
    // Typing goes back to the bottom.
    s.term.scroll(3);
    s.term.key(&KeyPress::new(Key::Char('x')));
    assert_eq!(s.term.snapshot().display_offset, 0);
}

#[test]
fn searching_history_and_screen() {
    let s = sh("seq 1 100; echo Straße STRASSE 100; read x");
    s.until_text("STRASSE");
    let at = |line: i32, a: usize, b: usize| Match { start_line: line, start_col: a, end_line: line, end_col: b };
    // Row 23 has the cursor, 22 the words, 21 the number 100, so number n is on line n - 79.
    assert_eq!(s.term.search("100"), [at(21, 0, 3), at(22, 15, 18)]);
    assert_eq!(s.term.search("11"), [at(11 - 79, 0, 2)]);
    assert_eq!(s.term.search("strasse"), [at(22, 7, 14)]);
    assert_eq!(s.term.search("Strasse"), []);
    assert_eq!(s.term.search("1.0"), [], "the query is plain text, not a pattern");
    assert_eq!(s.term.search(""), []);

    s.term.scroll_to_line(11 - 79);
    let view = s.term.snapshot();
    let row = (11 - 79 + view.display_offset as i32) as usize;
    assert_eq!(view.row_text(row), "11");
    s.term.select_match(&at(21, 0, 3));
    assert_eq!((s.term.selected_text().as_deref(), s.term.snapshot().text().contains("STRASSE")), (Some("100"), true));
    s.term.select_match(&at(11 - 79, 0, 2));
    assert_eq!(s.term.selected_text().as_deref(), Some("11"));
    assert!(s.term.snapshot().text().lines().any(|l| l == "11"), "it is on the screen");
    s.term.select_match(&at(-5000, 0, 2));
    assert_eq!(s.term.selected_text().as_deref(), Some("11"), "a line that is gone selects nothing else");
    s.term.scroll_to_line(i32::MIN);
    assert_eq!(s.term.snapshot().row_text(0), "1");
    s.term.scroll_to_line(i32::MAX);
    assert_eq!(s.term.snapshot().display_offset, 0);
}

fn small(script: &str, cols: u16) -> common::Session {
    start(TermConfig { cols, rows: 10, ..config("sh", &["-c", script]) })
}

#[test]
fn search_and_links_see_through_wrapping() {
    let s = small("echo 'go to https://a.b/long/path end'; echo 日本", 12);
    let screen = s.finish().1;
    assert_eq!(screen.text(), "go to https:\n//a.b/long/p\nath end\n日本");
    let found = s.term.search("LONG/PATH".to_lowercase().as_str());
    assert_eq!(found, [Match { start_line: 1, start_col: 6, end_line: 2, end_col: 3 }]);
    let found = s.term.search("本");
    assert_eq!(found, [Match { start_line: 3, start_col: 2, end_line: 3, end_col: 4 }]);

    let target = LinkTarget::Url("https://a.b/long/path".into());
    for (row, range) in [(0, 6..12), (1, 0..12), (2, 0..3)] {
        assert_eq!(s.term.links(row), [Link { range, target: target.clone() }], "row {row}");
    }
    assert_eq!(s.term.links(3), []);
    assert_eq!(s.term.links(usize::MAX), []);
}

#[test]
fn links_after_wide_characters_and_marked_links() {
    let s = sh("printf '日 src/main.rs:12:4\\n'; printf 'x\\033]8;;https://q.r/\\007docs\\033]8;;\\007 \\033]8;;javascript:1\\007bad\\033]8;;\\007'");
    s.finish();
    let file = LinkTarget::File { path: "src/main.rs".into(), line: Some(12), col: Some(4) };
    assert_eq!(s.term.links(0), [Link { range: 3..19, target: file }]);
    assert_eq!(s.term.links(1), [Link { range: 1..5, target: LinkTarget::Url("https://q.r/".into()) }]);
}

#[test]
fn selecting_and_copying() {
    let s = small("printf 'one two  \\na\\tb日c\\nabcdefghijklmnop\\nend'", 12);
    s.finish();
    let t = &s.term;
    let text = |from: (usize, usize), to: Option<(usize, usize)>, kind| {
        t.selection_start(from.0, from.1, kind);
        if let Some((row, col)) = to {
            t.selection_update(row, col);
        }
        t.selected_text()
    };
    use SelectionKind::*;
    let is = |s: &str| Some(s.to_string());
    assert_eq!(t.selected_text(), None);
    assert_eq!(text((0, 4), None, Simple), None);
    assert_eq!(text((0, 4), Some((0, 6)), Simple), is("two"));
    assert_eq!(text((0, 6), Some((0, 4)), Simple), is("two"), "backwards");
    assert_eq!(text((0, 5), None, Word), is("two"));
    assert_eq!(text((0, 0), Some((1, 8)), Simple), is("one two\na\tb"));
    assert_eq!(text((1, 10), Some((1, 11)), Simple), is("日c"), "half of a wide character is all of it");
    assert_eq!(text((2, 1), Some((4, 2)), Simple), is("bcdefghijklmnop\nend"), "wrapped rows are one line");
    assert_eq!(text((3, 0), None, Line), is("abcdefghijklmnop"));
    assert_eq!(text((0, 0), Some((2, 1)), Block), is("on\na\nab"));
    assert_eq!(text((0, 0), Some((usize::MAX, usize::MAX)), Simple), is("one two\na\tb日c\nabcdefghijklmnop\nend"));

    t.selection_start(0, 1, Simple);
    t.selection_update(0, 2);
    let row = &t.snapshot().cells[0];
    assert_eq!(row[..4].iter().map(|c| c.selected).collect::<Vec<_>>(), [false, true, true, false]);
    t.selection_clear();
    assert!(t.snapshot().cells.iter().flatten().all(|c| !c.selected));
}

#[test]
fn clearing_keeps_the_prompt() {
    let s = sh("seq 1 100; printf 'prompt> '; read x; echo got $x");
    s.until_text("prompt>");
    s.term.clear();
    let screen = s.term.snapshot();
    assert_eq!((screen.text().as_str(), screen.history), ("prompt>", 0));
    assert_eq!(screen.cursor.map(|c| (c.row, c.col)), Some((0, 8)));
    s.term.write(b"hi\r");
    assert_eq!(s.finish().1.text(), "prompt> hi\ngot hi");
}

#[test]
fn the_working_folder_follows_the_shell() {
    let s = sh("cd /usr/share; echo there; read x");
    s.until_text("there");
    assert_eq!(s.term.working_folder(), Some("/usr/share".into()));
    s.term.key(&KeyPress::new(Key::Enter));
    s.finish();
    assert_eq!(s.term.working_folder(), None);
}

#[test]
fn changes_come_at_most_120_times_a_second() {
    let s = sh("yes");
    s.until("output", |x| x.row_text(0) == "y");
    let count = || s.events.lock().unwrap().iter().filter(|e| **e == TermEvent::Changed).count();
    let (before, begun) = (count(), Instant::now());
    std::thread::sleep(Duration::from_secs(1));
    let (seen, seconds) = (count() - before, begun.elapsed().as_secs_f64());
    assert!(seen as f64 <= 120.0 * seconds + 2.0, "{seen} in {seconds} s");
    assert!(seen >= 10, "only {seen} in {seconds} s");
}

#[test]
fn killing() {
    let s = sh("echo up; sleep 100");
    s.until_text("up");
    assert!(s.term.is_running());
    s.term.kill();
    assert_eq!(s.finish().0, None);
    assert!(!s.term.is_running());
    // All of this is too late and must do nothing.
    s.term.kill();
    s.term.write(b"x");
    s.term.paste("x");
    s.term.resize(10, 10, 1, 1);
    assert_eq!(s.term.snapshot().cols, 10);
}

#[test]
fn dropping_from_inside_the_event_function() {
    let slot: Arc<Mutex<Option<Terminal>>> = Arc::default();
    let (mine, (send, receive)) = (slot.clone(), mpsc::channel());
    let term = Terminal::spawn(config("sh", &["-c", "read x; echo out; sleep 100"]), move |_| {
        if let Some(term) = mine.lock().unwrap().take() {
            // Any call is allowed here, also while the program writes.
            send.send(term.process_id()).unwrap();
            term.snapshot();
            drop(term);
        }
    });
    let mut guard = slot.lock().unwrap();
    guard.insert(term.unwrap()).write(b"\r");
    drop(guard);
    let pid = receive.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
    let begun = Instant::now();
    while std::path::Path::new(&format!("/proc/{pid}")).exists() {
        assert!(begun.elapsed() < Duration::from_secs(10), "the child outlived its terminal");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn mistakes_in_the_configuration() {
    let fail = |c: TermConfig| Terminal::spawn(c, |_| {}).err().expect("must fail");
    assert_eq!(
        fail(config("no-such-program", &[])),
        "could not start no-such-program: Failed to spawn command 'no-such-program': No such file or directory (os error 2)"
    );
    assert_eq!(fail(config(" ", &[])), "the program name is empty");
    assert_eq!(fail(config("sh", &["a\0b"])), "an argument has a zero byte in it: \"a\\0b\"");
    let sh = config("sh", &[]);
    let folder = TermConfig { cwd: Some("/no/such".into()), ..sh.clone() };
    assert_eq!(fail(folder), "the folder /no/such does not exist");
    let name = TermConfig { env: vec![("A=B".into(), "c".into())], ..sh };
    assert_eq!(fail(name), "\"A=B\" is not a name an environment variable can have");
}

#[test]
fn the_persons_shell() {
    let s = start(TermConfig::default());
    s.term.write(b"echo $((6*7))x; exit 3\r");
    let (code, screen) = s.finish();
    assert_eq!(code, Some(3));
    assert!(screen.text().contains("42x"), "{}", screen.text());
}

/// Noise, broken UTF-8 and cut-off or absurd escapes: nothing may stop the session. The noise
/// holds questions the terminal answers, so the echo of those answers is turned off.
#[test]
fn hostile_output() {
    let s = sh(
        "stty -echo; head -c 3000000 /dev/urandom; \
         printf '\\033[999999999;999999999H\\033[99999999999999@\\033[65535L\\033[65535M\\033[999999S\\033[999999T'; \
         printf '\\033[5;2r\\033[;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;m\\033]8;;\\007\\033[?9999h\\033P+q\\033\\\\'; \
         printf '\\377\\376\\355\\240\\200'; printf '\\033c\\033[?1049l\\033]0;\\007'; echo fine; exit 5",
    );
    let (code, screen) = s.finish();
    assert_eq!(code, Some(5));
    assert_eq!(screen.text(), "fine");
}

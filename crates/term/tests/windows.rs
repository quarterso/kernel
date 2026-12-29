//! Real programs in a Windows console.
#![cfg(windows)]

mod common;
use common::{config, start};

use std::time::{Duration, Instant};

use quarter_term::*;

/// In a plain folder: cmd complains when it is started in a network one, as it is from WSL.
fn cmd(line: &str) -> TermConfig {
    TermConfig { cwd: Some(r"C:\Windows".into()), ..config("cmd", &["/c", line]) }
}

#[test]
fn output_exit_code_and_the_last_line() {
    for n in 0..5 {
        let s = start(cmd("for /l %i in (1,1,300) do @echo line %i"));
        let text = s.finish().1.text();
        assert_eq!(text.lines().last(), Some("line 300"), "run {n}");
    }
    let s = start(cmd("echo hello& exit 4"));
    let (code, screen) = s.finish();
    assert_eq!((code, screen.row_text(0).as_str()), (Some(4), "hello"));
}

/// The terminal of a task is started so. Its line often has a path with a space in it.
#[test]
fn a_line_with_quotes_reaches_cmd_as_it_stands() {
    let line = r#""C:\Windows\System32\cmd.exe" /d /c echo one& echo "a  b""#;
    let s = start(TermConfig { cwd: Some(r"C:\Windows".into()), ..config("cmd.exe", &["/d", "/s", "/c", line]) });
    let (code, screen) = s.finish();
    assert_eq!((code, screen.row_text(0).as_str(), screen.row_text(1).as_str()), (Some(0), "one", "\"a  b\""));
}

#[test]
fn the_environment_and_folder() {
    let mut c = cmd("echo %TERM% %TERM_PROGRAM% %MINE%& cd");
    c.env = vec![("MINE".into(), "a b".into())];
    // This gives \\?\C:\Windows, which cmd refuses to start in as it is.
    c.cwd = Some(std::path::Path::new(r"C:\Windows").canonicalize().unwrap());
    let screen = start(c).finish().1;
    assert_eq!(screen.row_text(0), "xterm-256color Kernel a b");
    assert_eq!(screen.row_text(1).to_lowercase(), r"c:\windows");
}

#[test]
fn the_persons_shell_takes_keys_and_resizes() {
    let s = start(TermConfig { cols: 100, rows: 30, ..TermConfig::default() });
    s.until("a prompt", |x| x.text().contains('>'));
    s.term.resize(120, 40, 8, 16);
    s.term.write(b"echo (6*7)\r");
    s.until("the answer", |x| (0..x.rows).any(|r| x.row_text(r) == "42"));
    for c in "exit 5".chars() {
        assert!(s.term.key(&KeyPress::new(Key::Char(c))));
    }
    s.term.key(&KeyPress::new(Key::Enter));
    assert_eq!(s.finish().0, Some(5));
}

#[test]
fn killing_and_dropping_are_quick() {
    let s = start(config("ping", &["-n", "100", "127.0.0.1"]));
    s.until_text("127.0.0.1");
    s.term.kill();
    assert_eq!(s.finish().0, None);

    let s = start(config("ping", &["-n", "100", "127.0.0.1"]));
    s.until_text("127.0.0.1");
    let begun = Instant::now();
    drop(s);
    assert!(begun.elapsed() < Duration::from_millis(1500), "{:?}", begun.elapsed());
}

#[test]
fn mistakes_in_the_configuration() {
    let fail = |c: TermConfig| Terminal::spawn(c, |_| {}).err().expect("must fail");
    assert_eq!(
        fail(config("no-such-program", &[])),
        "could not start no-such-program: no such program on the PATH"
    );
}

/// How many pings with this count are running.
fn pings(count: &str) -> usize {
    let ask = format!("@(Get-CimInstance Win32_Process -Filter \"Name='ping.exe'\" | ? CommandLine -match ' {count} ').Count");
    let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &ask]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

#[test]
fn programs_started_by_the_shell_end_with_the_session() {
    let s = start(cmd("start /b ping -n 9871 127.0.0.1 & ping -n 9871 127.0.0.1"));
    let begun = Instant::now();
    while pings("9871") < 2 {
        assert!(begun.elapsed() < Duration::from_secs(15), "two pings never came");
    }
    drop(s);
    let begun = Instant::now();
    while pings("9871") > 0 {
        assert!(begun.elapsed() < Duration::from_secs(8), "ping still runs");
    }
}

#[test]
fn dropping_while_output_pours() {
    for _ in 0..5 {
        let s = start(cmd("for /l %i in (1,1,9000000) do @echo a long line of output %i"));
        s.until_text("line of output 30");
        let begun = Instant::now();
        drop(s);
        assert!(begun.elapsed() < Duration::from_millis(900), "{:?}", begun.elapsed());
    }
}

#[test]
fn ctrl_c_stops_a_program_and_editing_keys_edit() {
    let s = start(TermConfig { cwd: Some(r"C:\Windows".into()), cols: 100, ..config("cmd", &["/q", "/k", "prompt $G"]) });
    s.until("a prompt", |x| x.text().contains('>'));
    s.term.write(b"ping -n 9872 127.0.0.1\r");
    s.until_text("Reply from");
    s.term.key(&KeyPress::new(Key::Char('c')).ctrl());
    s.until_text("Control-C");
    let press = |k: Key| assert!(s.term.key(&KeyPress::new(k)));
    for c in "eho Xab日é".chars() {
        press(Key::Char(c));
    }
    press(Key::Home);
    press(Key::Right);
    press(Key::Char('c'));
    for _ in 0..3 {
        press(Key::Right);
    }
    press(Key::Delete);
    press(Key::End);
    press(Key::Char('q'));
    press(Key::Backspace);
    press(Key::Enter);
    s.until("the edited line", |x| (0..x.rows).any(|r| x.row_text(r) == "ab日é"));
    press(Key::Up);
    s.until("the line again", |x| x.text().matches("echo ab日é").count() == 2);
}

#[test]
fn alt_gr_types_its_sign() {
    let s = start(TermConfig { cwd: Some(r"C:\Windows".into()), ..config("cmd", &["/q", "/k", "prompt $G"]) });
    s.until("a prompt", |x| x.text().contains('>'));
    for c in "echo ".chars() {
        s.term.key(&KeyPress::new(Key::Char(c)));
    }
    // Windows reports AltGr as Ctrl and Alt together.
    for c in "@{[]}\\|~€ł".chars().filter(|c| *c != '|') {
        s.term.key(&KeyPress::new(Key::Char(c)).ctrl().alt());
    }
    s.term.key(&KeyPress::new(Key::Enter));
    s.until("the signs", |x| (0..x.rows).any(|r| x.row_text(r) == "@{[]}\\~€ł"));
}

#[test]
fn a_program_named_from_the_project_folder() {
    let dir = std::env::temp_dir().join(format!("quarter term {}", std::process::id()));
    std::fs::create_dir_all(dir.join("tools")).unwrap();
    std::fs::copy(r"C:\Windows\System32\whoami.exe", dir.join(r"tools\me.exe")).unwrap();
    std::fs::write(dir.join(r"tools\hi.cmd"), "@echo hi %1\r\n").unwrap();
    for (program, args, want) in [("./tools/me", vec![], "\\"), (r"tools\hi", vec!["a b"], "hi \"a b\"")] {
        let s = start(TermConfig { cwd: Some(dir.clone()), ..config(program, &args) });
        let (code, screen) = s.finish();
        assert_eq!(code, Some(0), "{}", screen.text());
        assert!(screen.text().contains(want), "{}", screen.text());
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Ctrl+Shift+C did not copy in Kernel's terminal on Windows. Kernel copies what is selected, so a
/// selection must last until the key. The console of Windows (ConPTY) draws its screen again by itself, with codes that clear
/// lines (ESC [K, ESC [2J), and alacritty_terminal drops a selection on every line that is cleared (term/mod.rs 1657, 1773,
/// 1786, 1803). Each step says which repaint took it: a pause, a key typed at the prompt, or a taller panel.
#[test]
fn a_selection_lasts_through_the_consoles_own_repaints() {
    let s = start(TermConfig { cols: 100, rows: 30, ..TermConfig::default() });
    s.until("a prompt", |x| x.text().contains('>'));
    s.term.write(b"echo ready\r");
    let screen = s.until("the word", |x| (0..x.rows).any(|r| x.row_text(r).trim() == "ready"));
    let row = (0..screen.rows).find(|r| screen.row_text(*r).trim() == "ready").unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    s.term.selection_start(row, 2, SelectionKind::Word);
    assert_eq!(s.term.selected_text().as_deref(), Some("ready"), "the double click");
    std::thread::sleep(Duration::from_millis(2000));
    assert_eq!(s.term.selected_text().as_deref(), Some("ready"), "two seconds with no key: the console cleared the line");
    assert!(s.term.key(&KeyPress::new(Key::Char('x'))));
    s.until("the x at the prompt", |x| x.text().lines().any(|l| l.trim_end().ends_with('x')));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(s.term.selected_text().as_deref(), Some("ready"), "a key typed at the prompt: the console cleared the word's line");
    s.term.resize(100, 40, 8, 16);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(s.term.selected_text().as_deref(), Some("ready"), "a taller panel with the same width: the console drew the screen again");
}

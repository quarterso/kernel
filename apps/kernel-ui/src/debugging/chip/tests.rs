//! The chip in the window, driven as a person does it: F5, the steps, a watch, Stop. The chip is the one of
//! `apps/kernel-cli/tests/jobs_c/chip.rs`, which runs the machine code of a small program behind a GDB server made here. No
//! real board was tried. Without arm-none-eabi-gcc these tests say so aloud, and what they are for is not proven.
//!
//! The lines of a.c: 8 `int sum = a + b;`  9 `return sum;`  13 `count = add(count, by);`  14 `mode = ON;`
//! 18 `int loops = 0;`  20 `tick(2);`  24 Reset_Handler. Line 3 declares count and has no code.

use std::thread::JoinHandle;
use std::time::Instant;

use gpui::{TestAppContext, VisualTestContext};

use super::*;
use crate::chip_stand_in::{self as stand_in, Chip as StandIn};
use crate::filejobs::hands::*;

/// The project with its program, and the chip that has it.
fn board(tag: &str) -> Option<(PathBuf, StandIn)> {
    let dir = project(tag);
    let c = stand_in::build(&dir);
    if c.is_none() {
        crate::rows4::aloud("SKIPPED: a chip in the window is NOT proven here: the tools of arm-none-eabi are missing");
    }
    Some((dir, c?))
}

fn debugged<T>(k: &Entity<Kernel>, cx: &mut VisualTestContext, read: impl FnOnce(&Debugging) -> T) -> T {
    k.read_with(cx, |k, _| read(&k.project.as_ref().expect("a project").debug))
}

fn until(k: &Entity<Kernel>, cx: &mut VisualTestContext, what: &str, is: impl Fn(&Debugging) -> bool) {
    cx.executor().allow_parking();
    for _ in 0..1000 {
        cx.run_until_parked();
        if debugged(k, cx, &is) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let said = k.read_with(cx, |k, _| (k.notice.as_ref().map(|n| n.text.clone()), k.project.as_ref().and_then(|p| p.debug.said.clone())));
    panic!("never came: {what}; the window said {said:?}");
}

fn press(k: &Entity<Kernel>, cx: &mut VisualTestContext, id: &str) {
    k.update_in(cx, |k, w, cx| k.debug_command(id, w, cx));
    cx.run_until_parked();
}

/// Types the address into its field.
fn give(k: &Entity<Kernel>, cx: &mut VisualTestContext, server: &str) {
    let i = debugged(k, cx, |d| d.server.clone()).expect("the field for the address");
    i.update(cx, |i, cx| i.set_by_automation(server, cx));
    cx.run_until_parked();
}

/// Types this into the field of the values and presses Enter. Gives what stands in the field then, and what the window said.
fn enter(k: &Entity<Kernel>, cx: &mut VisualTestContext, text: &str) -> (String, String) {
    let i = debugged(k, cx, |d| d.ask.clone()).expect("the field for a value");
    k.update(cx, |k, _| k.notice = None);
    i.update(cx, |i, cx| {
        i.set_by_automation(text, cx);
        cx.emit(InputEvent::Enter { shift: false });
    });
    cx.run_until_parked();
    (i.read_with(cx, |i, _| i.text().to_string()), k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone())).unwrap_or_default())
}

/// A project with a program that lies in the repository, and a server that takes a connection and never answers. Needs no
/// compiler.
fn hangs(tag: &str) -> (PathBuf, std::net::TcpListener, String) {
    let dir = project(tag);
    std::fs::write(dir.join("fw.elf"), include_bytes!("../../../../kernel/crash-sample/gcc-thermometer.elf")).unwrap();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap().to_string();
    (dir, l, at)
}

/// Stop again and again, before anything else can happen in the window.
fn stop_at_once(k: &Entity<Kernel>, cx: &mut VisualTestContext, times: usize) {
    k.update_in(cx, |k, w, cx| (0..times).for_each(|_| k.debug_command("debug.stop", w, cx)));
}

/// It stands at a line of a function, and its values were read.
fn at(d: &Debugging, function: &str, line: u32) -> bool {
    d.live.as_ref().is_some_and(|l| l.stop.as_ref().is_some_and(|s| s.2 == line as usize) && l.look.as_ref().and_then(|x| x.frames.first()).is_some_and(|f| f.function == function && f.line == line))
}

/// The value beside the name in the middle of the panel. Empty: none is known.
fn value(d: &Debugging, name: &str) -> Option<String> {
    d.live.as_ref()?.look.as_ref()?.rows.iter().find(|r| r.name == name).map(|r| r.value.clone())
}

fn watched(d: &Debugging, name: &str) -> Option<Result<String, String>> {
    d.live.as_ref()?.look.as_ref()?.watches.iter().find(|w| w.0 == name).map(|w| w.1.clone().map(|v| v.value))
}

fn said(d: &Debugging) -> (String, bool) {
    d.said.clone().unwrap_or_default()
}

/// Opens a.c with breakpoints at these lines, and presses F5 with the address of the chip.
fn begin<'a>(cx: &'a mut TestAppContext, dir: &Path, c: &StandIn, lines: &[usize], watches: &[&str]) -> (Entity<Kernel>, &'a mut VisualTestContext, JoinHandle<StandIn>) {
    let (server, chip) = c.clone().serve();
    let (k, cx) = open(cx, dir);
    click(cx, "file a.c");
    let e = k.read_with(cx, |k, _| k.editor().cloned().expect("a.c is open"));
    k.update(cx, |k, cx| lines.iter().for_each(|l| k.turn_dot(&e, l - 1, cx)));
    k.update(cx, |k, cx| watches.iter().for_each(|w| _ = k.watch(w.to_string(), cx)));
    give(&k, cx, &server);
    press(&k, cx, "debug.start");
    (k, cx, chip)
}

fn first_stop(k: &Entity<Kernel>, cx: &mut VisualTestContext) {
    until(k, cx, "the first stop", |d| at(d, "Reset_Handler", 24));
}

fn dot(k: &Entity<Kernel>, cx: &mut VisualTestContext, line: usize) -> Option<Dot> {
    k.read_with(cx, |k, cx| k.editor().and_then(|e| e.read(cx).dots.iter().find(|d| d.0 == line - 1).map(|d| d.1)))
}

/// The chip as it was left. The thread of the session has to be gone for that, and it is not waited for without an end.
fn left(chip: JoinHandle<StandIn>) -> StandIn {
    let from = Instant::now();
    while !chip.is_finished() {
        assert!(from.elapsed() < Duration::from_secs(10), "the session still holds the chip");
        std::thread::sleep(Duration::from_millis(20));
    }
    chip.join().unwrap()
}

fn clean(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// Needs no compiler: the program is one that lies in the repository.
#[gpui::test]
fn f5_on_a_program_for_a_chip_starts_nothing_here_and_asks_for_the_address(cx0: &mut TestAppContext) {
    let dir = project("chip-asks");
    std::fs::write(dir.join("fw.elf"), include_bytes!("../../../../kernel/crash-sample/gcc-thermometer.elf")).unwrap();
    {
        let (k, cx) = open(cx0, &dir);
        press(&k, cx, "debug.start");
        until(&k, cx, "the question", |d| said(d).0.contains("does not run on this computer"));
        assert!(debugged(&k, cx, |d| d.live.is_none() && d.output.is_empty() && d.program.as_deref() == Some(dir.join("fw.elf").as_path())));
        for id in ["chip address", "chip connect", "chip target", "chip probe"] {
            assert!(drawn(cx, id), "{id}");
        }
        give(&k, cx, "my probe");
        press(&k, cx, "debug.start");
        until(&k, cx, "a word on the address", |d| said(d).0.contains("is no address"));
        // Nobody listens there, and that is what it says. Enter in the field is F5.
        give(&k, cx, "127.0.0.1:1");
        let focus = debugged(&k, cx, |d| d.server.clone()).unwrap().read_with(cx, |i, _| i.focus.clone());
        cx.update(|w, cx| w.focus(&focus, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        until(&k, cx, "the end", |d| d.live.is_none() && said(d).0.contains("No GDB server answers"));
        cx.update(|w, _| w.remove_window());
    }
    cx0.run_until_parked();
    // The project remembers the address, and shows it before anything is built.
    let (k, cx) = open_again(cx0, &dir);
    let i = debugged(&k, cx, |d| d.server.clone()).unwrap();
    assert_eq!(i.read_with(cx, |i, _| i.text().to_string()), "127.0.0.1:1");
    assert!(debugged(&k, cx, Debugging::for_a_chip));
    clean(&dir);
}

/// Enter in the field for the address is F5, also right after the project was opened, when F5 was not pressed yet.
#[gpui::test]
fn enter_in_the_address_is_f5_as_soon_as_the_project_is_open(cx0: &mut TestAppContext) {
    let dir = project("chip-enter");
    std::fs::write(dir.join("fw.elf"), include_bytes!("../../../../kernel/crash-sample/gcc-thermometer.elf")).unwrap();
    {
        let (k, cx) = open(cx0, &dir);
        press(&k, cx, "debug.start");
        until(&k, cx, "the question", |d| said(d).0.contains("does not run on this computer"));
        // Nobody listens there.
        give(&k, cx, "127.0.0.1:1");
        k.update(cx, |k, cx| k.keep_debug(cx));
        cx.update(|w, _| w.remove_window());
    }
    cx0.run_until_parked();
    let (k, cx) = open_again(cx0, &dir);
    k.update(cx, |k, cx| {
        k.below = Some(Below::Debug);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(drawn(cx, "chip address") && debugged(&k, cx, |d| d.said.is_none()));
    let focus = debugged(&k, cx, |d| d.server.clone()).unwrap().read_with(cx, |i, _| i.focus.clone());
    cx.update(|w, cx| w.focus(&focus, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    until(&k, cx, "the end", |d| d.live.is_none() && said(d).0.contains("No GDB server answers"));
    clean(&dir);
}

#[gpui::test]
fn the_server_of_a_probe_waits_for_trust(cx: &mut TestAppContext) {
    let dir = project("chip-trust");
    let (k, cx) = open_untrusted(cx, &dir);
    k.update_in(cx, |k, w, cx| k.start_probe(w, cx));
    cx.run_until_parked();
    assert!(debugged(&k, cx, |d| d.starting.is_none() && d.probe.is_none() && d.said.is_none()));
    assert!(k.read_with(cx, |k, _| k.notice.as_ref().is_some_and(|n| n.text.contains(kernel::trust::ASK))));
    clean(&dir);
}

/// Rows 37, 38, 39, 41, 43 and 52 in the window, on the chip that is made here.
#[gpui::test]
fn a_chip_is_debugged_in_the_window_from_the_first_stop_to_the_last(cx: &mut TestAppContext) {
    let Some((dir, c)) = board("chip-whole") else { return };
    let (k, cx, chip) = begin(cx, &dir, &c, &[18, 3], &["count"]);
    first_stop(&k, cx);
    // Which program, and that it is the one in the chip.
    let about = k.read_with(cx, |k, _| k.project.as_ref().unwrap().debug.live.as_ref().unwrap().chip().unwrap().about.clone()).unwrap();
    assert_eq!((about.program.as_path(), about.doubt.as_deref()), (dir.join("a.elf").as_path(), None));
    let when = crate::when::label(&chrono::DateTime::<chrono::Local>::from(about.built.unwrap()).to_rfc3339());
    assert!(drawn(cx, &format!("chip about: a.elf, built {when}, through the server at {}", about.server)));
    assert!(!drawn(cx, "chip doubt"));
    // The line without code keeps a hollow dot, and says why.
    assert!(dot(&k, cx, 18) == Some(Dot::On) && dot(&k, cx, 3) == Some(Dot::Hollow));
    assert!(drawn(cx, "point why a.c:3: no code here"));

    press(&k, cx, "debug.start");
    until(&k, cx, "the breakpoint in main", |d| at(d, "main", 18));
    press(&k, cx, "debug.over");
    until(&k, cx, "line 20", |d| at(d, "main", 20));
    press(&k, cx, "debug.into");
    until(&k, cx, "tick", |d| at(d, "tick", 13));
    press(&k, cx, "debug.into");
    until(&k, cx, "add", |d| at(d, "add", 8));
    assert_eq!(debugged(&k, cx, |d| (value(d, "a"), value(d, "b"))), (Some("0".into()), Some("2".into())));
    assert!(drawn(cx, "value b: 2") && drawn(cx, "watch count: 0"));
    let calls = debugged(&k, cx, |d| d.live.as_ref().unwrap().look.as_ref().unwrap().frames.iter().map(|f| (f.function.clone(), f.line)).collect::<Vec<_>>());
    assert_eq!(calls, [("add".to_string(), 8), ("tick".into(), 13), ("main".into(), 20), ("Reset_Handler".into(), 24)]);
    let halt = k.read_with(cx, |k, cx| k.editor().and_then(|e| e.read(cx).halt.as_ref().map(|h| h.0)));
    assert_eq!(halt, Some(7), "the editor stands at line 8");
    // Another call has its own values.
    k.update(cx, |k, cx| k.look(Some(1), None, cx));
    until(&k, cx, "the call of tick", |d| value(d, "by").as_deref() == Some("2") && value(d, "a").is_none());
    press(&k, cx, "debug.over");
    until(&k, cx, "line 9 with the sum", |d| at(d, "add", 9) && value(d, "sum").as_deref() == Some("2"));
    // The values are worth nothing while it runs, and the registers are of the place where it stands.
    let pc = debugged(&k, cx, |d| d.registers.as_ref().and_then(|r| r.got.as_ref().ok()?.pc()?.number)).expect("a program counter");
    assert!((0x0800_0000..0x0800_1000).contains(&pc), "{pc:#x}");
    // Set while it stands: the program goes on with it.
    k.update(cx, |k, cx| k.watch("sum = 7".into(), cx));
    until(&k, cx, "the sum that was set", |d| value(d, "sum").as_deref() == Some("7"));
    press(&k, cx, "debug.out");
    until(&k, cx, "back in tick", |d| at(d, "tick", 13));
    press(&k, cx, "debug.over");
    until(&k, cx, "line 14 with the count", |d| at(d, "tick", 14) && watched(d, "count") == Some(Ok("7".into())));

    // The pointer rests on mode in line 14, and its value stands there.
    let e = k.read_with(cx, |k, _| k.editor().cloned().expect("a.c is open"));
    let card = |cx: &mut VisualTestContext| e.read_with(cx, |e, _| e.card_text().map(String::from));
    assert!(k.update(cx, |k, cx| k.value_at(&e, Pos { line: 13, col: 5 }, cx)));
    let from = Instant::now();
    while card(cx).is_none() && from.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    assert!(card(cx).is_some_and(|c| c.contains("mode = ")), "the value under the pointer");

    // While it runs nothing old is on the screen. A pause brings it back within a second.
    press(&k, cx, "debug.start");
    until(&k, cx, "that it runs", |d| d.live.as_ref().is_some_and(|l| l.stop.is_none()));
    assert_eq!(card(cx), None, "the value of the stop before");
    assert!(debugged(&k, cx, |d| d.registers.is_none() && d.live.as_ref().unwrap().look.is_none()));
    assert!(!drawn(cx, "watch count: 7") && drawn(cx, "debug says: a.elf runs on the chip"));
    std::thread::sleep(Duration::from_millis(200));
    let from = Instant::now();
    press(&k, cx, "debug.pause");
    until(&k, cx, "the pause", |d| d.live.as_ref().is_some_and(|l| l.stop.as_ref().is_some_and(|s| s.0 == "paused")));
    assert!(from.elapsed() < Duration::from_secs(1), "{:?}", from.elapsed());

    // Reset and halt: it stands at the first instruction.
    click(cx, "chip reset");
    until(&k, cx, "the first instruction", |d| at(d, "Reset_Handler", 24));
    let pc = debugged(&k, cx, |d| d.registers.as_ref().and_then(|r| r.got.as_ref().ok()?.pc()?.number));
    assert_eq!(pc, Some(u64::from(c.entry)));

    press(&k, cx, "debug.stop");
    until(&k, cx, "the end", |d| d.live.is_none());
    let (words, good) = debugged(&k, cx, said);
    assert!(good && words.contains("told to let the chip run on"), "{words}");
    assert!(dot(&k, cx, 3) == Some(Dot::On), "without a chip it is not known whether a line has code");
    let after = left(chip);
    assert!(after.left && after.resumed && after.points.is_empty(), "nothing is left in the chip, and it runs on");
    clean(&dir);
}

#[gpui::test]
fn another_program_on_the_chip_is_refused_in_the_window(cx: &mut TestAppContext) {
    let Some((dir, mut c)) = board("chip-other") else { return };
    *c.mem.get_mut(&(stand_in::address(&dir, "tick") + 2)).unwrap() ^= 1;
    let (k, cx, chip) = begin(cx, &dir, &c, &[18], &[]);
    until(&k, cx, "the refusal", |d| d.live.is_none() && said(d).0.contains("does not have a.elf in it"));
    assert!(debugged(&k, cx, |d| !d.stood && !said(d).1), "it was never shown as standing");
    assert!(left(chip).left);
    clean(&dir);
}

#[gpui::test]
fn a_chip_that_was_not_compared_has_the_doubt_on_the_screen_all_the_time(cx: &mut TestAppContext) {
    let Some((dir, c)) = board("chip-doubt") else { return };
    let (k, cx, chip) = begin(cx, &dir, &StandIn { zeros: true, ..c }, &[20], &[]);
    first_stop(&k, cx);
    assert!(drawn(cx, "chip doubt"));
    press(&k, cx, "debug.start");
    until(&k, cx, "line 20", |d| at(d, "main", 20));
    assert!(drawn(cx, "chip doubt"));
    k.update(cx, |k, cx| { let e = k.editor().cloned().unwrap(); k.turn_dot(&e, 19, cx) });
    press(&k, cx, "debug.start");
    until(&k, cx, "that it runs", |d| d.live.as_ref().is_some_and(|l| l.stop.is_none()));
    assert!(drawn(cx, "chip doubt"), "also while it runs");
    press(&k, cx, "debug.stop");
    until(&k, cx, "the end", |d| d.live.is_none());
    assert!(!drawn(cx, "chip doubt") && left(chip).left);
    clean(&dir);
}

#[gpui::test]
fn a_value_that_cannot_be_read_is_words_on_the_screen(cx: &mut TestAppContext) {
    let Some((dir, c)) = board("chip-words") else { return };
    let count = stand_in::address(&dir, "count");
    let (k, cx, chip) = begin(cx, &dir, &StandIn { dark: vec![(count, count + 4)], ..c }, &[14], &["count"]);
    first_stop(&k, cx);
    press(&k, cx, "debug.start");
    until(&k, cx, "line 14", |d| at(d, "tick", 14));
    let why = debugged(&k, cx, |d| watched(d, "count")).expect("the watch").expect_err("no value");
    assert!(why.contains("could not be read"), "{why}");
    assert!(drawn(cx, &format!("watch count: {why}")));
    drop(k.update(cx, |k, _| k.project.take()));
    assert!(left(chip).left);
    clean(&dir);
}

/// What is drawn of a local without a value, from a stop made here: no number, and the reason.
#[test]
fn a_local_without_a_value_is_a_row_without_one() {
    use kernel::chip_debug::Local;
    let gone = "x has no place here: the compiler has optimized it away";
    let now = Sight { locals: vec![Local { name: "x".into(), argument: false, worth: Err(gone.into()) }], ..Sight::default() };
    let look = look_of(&now, None, &HashSet::new());
    let row = look.rows.iter().find(|r| r.name == "x").unwrap();
    assert_eq!((row.value.as_str(), row.kind.as_str(), row.changed), ("", gone, false));
    assert!(look.plain.is_empty(), "nothing stands beside the line in the editor");
}

#[gpui::test]
fn a_breakpoint_that_the_chip_refuses_stays_hollow(cx: &mut TestAppContext) {
    let Some((dir, c)) = board("chip-hollow") else { return };
    let (k, cx, chip) = begin(cx, &dir, &StandIn { room: (1, 0), ..c }, &[14, 20], &[]);
    first_stop(&k, cx);
    assert!(dot(&k, cx, 14) == Some(Dot::On) && dot(&k, cx, 20) == Some(Dot::Hollow));
    let why = debugged(&k, cx, |d| d.points.values().flatten().find(|q| q.line == 20).unwrap().why.clone());
    assert!(why.contains("did not take it"), "{why}");
    assert!(drawn(cx, &format!("point why a.c:20: {why}")));
    // A condition that Kernel does not understand. The breakpoint is not set without it, and there is room for the other one.
    k.update(cx, |k, cx| k.change_point(&dir.join("a.c"), 14, |q| q.when = "by = 3".into(), cx));
    until(&k, cx, "room for line 20", |d| d.points.values().flatten().any(|q| q.line == 20 && !q.nowhere));
    assert!(dot(&k, cx, 14) == Some(Dot::Hollow) && dot(&k, cx, 20) == Some(Dot::On));
    press(&k, cx, "debug.start");
    until(&k, cx, "line 20", |d| at(d, "main", 20));
    press(&k, cx, "debug.stop");
    until(&k, cx, "the end", |d| d.live.is_none());
    left(chip);
    clean(&dir);
}

/// A condition holds the breakpoint back until it is true, and a value whose change stops the chip does so.
#[gpui::test]
fn a_condition_and_a_guarded_value_stop_the_chip_in_the_window(cx: &mut TestAppContext) {
    let Some((dir, c)) = board("chip-when") else { return };
    let (k, cx, chip) = begin(cx, &dir, &c, &[14], &["count"]);
    first_stop(&k, cx);
    k.update(cx, |k, cx| k.change_point(&dir.join("a.c"), 14, |q| q.when = "count == 4".into(), cx));
    until(&k, cx, "the breakpoint with its condition", |d| d.points.values().flatten().any(|q| q.line == 14 && !q.nowhere));
    press(&k, cx, "debug.start");
    until(&k, cx, "line 14", |d| at(d, "tick", 14));
    assert_eq!(debugged(&k, cx, |d| watched(d, "count")), Some(Ok("4".into())), "it went on where count was 2");
    click(cx, "guard count: off");
    assert!(drawn(cx, "guard count: on"));
    press(&k, cx, "debug.start");
    until(&k, cx, "the change of count", |d| d.live.as_ref().and_then(|l| l.stop.as_ref()).is_some_and(|s| s.0 == "count was 4 and is 6 now"));
    press(&k, cx, "debug.stop");
    until(&k, cx, "the end", |d| d.live.is_none());
    let left = left(chip);
    assert!(left.left && left.watches.is_empty() && left.points.is_empty());
    clean(&dir);
}

/// The server says that it set a breakpoint itself, and it is not there: it is not drawn as one that is.
#[gpui::test]
fn a_breakpoint_that_only_the_server_speaks_of_stays_hollow(cx: &mut TestAppContext) {
    let Some((dir, c)) = board("chip-soft") else { return };
    let (k, cx, chip) = begin(cx, &dir, &StandIn { room: (1, 0), soft: true, ..c }, &[14, 20], &[]);
    first_stop(&k, cx);
    assert!(dot(&k, cx, 14) == Some(Dot::On) && dot(&k, cx, 20) == Some(Dot::Hollow));
    assert!(drawn(cx, &format!("point why a.c:20: {}", kernel::chip_debug::UNSEEN)));
    press(&k, cx, "debug.stop");
    until(&k, cx, "the end", |d| d.live.is_none());
    left(chip);
    clean(&dir);
}

#[gpui::test]
fn a_connection_that_breaks_is_one_sentence_in_the_window(cx: &mut TestAppContext) {
    let Some((dir, c)) = board("chip-pull") else { return };
    let (k, cx, chip) = begin(cx, &dir, &c, &[], &["count"]);
    first_stop(&k, cx);
    press(&k, cx, "debug.start");
    until(&k, cx, "that it runs", |d| d.live.as_ref().is_some_and(|l| l.stop.is_none()));
    stand_in::pull(&c.wire);
    until(&k, cx, "the end", |d| d.live.is_none());
    let (words, good) = debugged(&k, cx, said);
    assert!(!good && words.contains("was lost") && words.contains("Whether the chip runs or stands is not known"), "{words}");
    left(chip);
    clean(&dir);
}

/// The server does not let go of the chip, and the person has opened another folder in the meantime: it is said there.
#[gpui::test]
fn a_chip_that_stays_behind_is_said_in_the_next_folder(cx: &mut TestAppContext) {
    let Some((dir, c)) = board("chip-behind") else { return };
    let (k, cx, chip) = begin(cx, &dir, &StandIn { keeps: true, ..c }, &[], &[]);
    first_stop(&k, cx);
    let other = dir.parent().unwrap().join("other");
    std::fs::create_dir_all(&other).unwrap();
    k.update(cx, |k, cx| k.open_folder(&other, cx));
    let from = Instant::now();
    let words = loop {
        cx.run_until_parked();
        let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone())).filter(|t| t.contains("stands still"));
        if let Some(t) = said {
            break t;
        }
        assert!(from.elapsed() < Duration::from_secs(20), "the window never said that the chip stands still");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(words.contains("reset the chip"), "{words}");
    assert!(debugged(&k, cx, |d| d.live.is_none() && d.said.is_none()), "the other project debugs nothing");
    assert!(!left(chip).left);
    clean(&dir);
}

/// What a chip said last while Kernel was closing is shown by the next window, once.
#[gpui::test]
fn the_last_words_of_a_chip_wait_for_the_next_start(cx: &mut TestAppContext) {
    let dir = project("chip-last-words");
    let (k, cx) = open(cx, &dir);
    let kept = dir.join("kept");
    keep_words(&kept, &[]);
    assert!(!kept.exists(), "nothing was said");
    keep_words(&kept, &["The chip stands still.".into()]);
    keep_words(&kept, &["Reset it.".into()]);
    let seen = |k: &mut Kernel| {
        k.notice = None;
        k.say_kept_words(&kept);
        k.notice.as_ref().map(|n| (n.detail.clone().unwrap_or_default(), n.good))
    };
    assert_eq!(k.update(cx, |k, _| (seen(k), seen(k))), (Some(("The chip stands still. Reset it.".to_string(), false)), None));
    clean(&dir);
}

/// Two breakpoints in files of one name. The folders before it tell them apart, and only there.
#[test]
fn the_panel_tells_two_files_of_one_name_apart() {
    let mut d = Debugging::default();
    for f in ["/w/boot/src/init.c", "/w/app/src/init.c", "/w/app/src/main.c"] {
        d.points.insert(f.into(), vec![]);
    }
    let long = Path::new("boot").join("src").join("init.c");
    assert_eq!((Path::new(&d.named(Path::new("/w/boot/src/init.c"))), d.named(Path::new("/w/app/src/main.c")).as_str()), (long.as_path(), "main.c"));
}

/// The project was opened through a link, and the compiler wrote down where that leads to. It is one file, with a short name.
#[cfg(unix)]
#[test]
fn a_file_that_is_reached_through_a_link_has_a_short_name() {
    let dir = project("chip-link");
    let link = dir.with_file_name("link");
    std::os::unix::fs::symlink(&dir, &link).unwrap();
    let mut d = Debugging::default();
    d.points.insert(link.join("src/main.c"), vec![]);
    assert_eq!([&link, &dir].map(|f| d.named(&f.join("src/main.c"))), ["main.c", "main.c"]);
    clean(&dir);
}

/// The window is closed while the chip runs with a breakpoint in it: the thread ends, and the chip is let go without it.
#[gpui::test]
fn a_window_that_closes_lets_the_chip_go(cx0: &mut TestAppContext) {
    let Some((dir, c)) = board("chip-close") else { return };
    let chip = {
        // Line 18 has code that runs once. Behind it the breakpoint stays in the chip and stops nothing.
        let (k, cx, chip) = begin(cx0, &dir, &c, &[18], &[]);
        first_stop(&k, cx);
        press(&k, cx, "debug.start");
        until(&k, cx, "the breakpoint in main", |d| at(d, "main", 18));
        press(&k, cx, "debug.start");
        until(&k, cx, "that it runs", |d| d.live.as_ref().is_some_and(|l| l.stop.is_none()));
        // The window hears that it runs a moment before the breakpoint is in the chip.
        std::thread::sleep(Duration::from_millis(300));
        cx.update(|w, _| w.remove_window());
        chip
    };
    // `k` above was the last to hold what the window showed, and that is freed by the next update, whatever it is.
    cx0.update(|_| {});
    cx0.run_until_parked();
    let after = left(chip);
    assert_eq!(after.held, 1, "it ran with the breakpoint in it until the end of the session stopped it");
    assert!(after.left && after.resumed && after.points.is_empty());
    clean(&dir);
}

/// The chip was typed wrong and is typed anew: the server for the wrong one is ended before another is started. While a session
/// lasts, and for the same chip, it stays. The server is a program that only sleeps. No real probe was tried.
#[gpui::test]
fn the_server_of_a_probe_is_used_again_only_for_the_same_chip(cx: &mut TestAppContext) {
    let (dir, _listens, server) = hangs("chip-target");
    let (k, cx) = open(cx, &dir);
    let chip = |cx: &mut VisualTestContext, name: &str| {
        let i = debugged(&k, cx, |d| d.target.clone()).expect("the field for the chip");
        i.update(cx, |i, cx| i.set_by_automation(name, cx));
    };
    let start = |cx: &mut VisualTestContext| k.update_in(cx, |k, w, cx| k.start_probe(w, cx));
    let held = |cx: &mut VisualTestContext| debugged(&k, cx, |d| d.probe.as_ref().map(|p| p.group.child.id()));
    let runs = |id: u32| Command::new("sh").args(["-c", &format!("kill -0 {id}")]).stderr(Stdio::null()).status().unwrap().success();

    let ready = kernel::probes::Ready { program: "sleep".into(), words: vec!["600".into()], folder: "/".into(), server: "127.0.0.1:1".into() };
    let probe = Probe::start(&ready, "stm32f1x".into()).unwrap();
    let id = probe.group.child.id();
    k.update(cx, |k, _| k.project.as_mut().unwrap().debug.probe = Some(probe));
    give(&k, cx, &server);
    chip(cx, "stm32f1x");
    start(cx);
    until(&k, cx, "a session", |d| d.live.is_some());
    assert!(held(cx) == Some(id) && runs(id), "the same chip: the server is used again");

    // This name is refused before any probe is looked for, so the test starts no server of a probe that is plugged in here.
    chip(cx, "another chip");
    start(cx);
    cx.run_until_parked();
    assert!(held(cx) == Some(id) && runs(id), "a session keeps its server");
    stop_at_once(&k, cx, 2);
    assert!(debugged(&k, cx, |d| d.live.is_none()));

    start(cx);
    assert!(debugged(&k, cx, |d| d.starting.is_some()) && runs(id), "the window does not wait for the end of the server");
    until(&k, cx, "a start for the other chip", |d| said(d).0.contains("Write the chip as the server calls it"));
    assert!(held(cx).is_none() && !runs(id), "the server for the chip before has ended");
    clean(&dir);
}

#[gpui::test]
fn a_value_typed_before_the_chip_is_reached_stays_in_the_field(cx: &mut TestAppContext) {
    let (dir, _listens, server) = hangs("chip-early");
    let (k, cx) = open(cx, &dir);
    give(&k, cx, &server);
    press(&k, cx, "debug.start");
    until(&k, cx, "a session", |d| d.live.is_some());
    let (field, words) = enter(&k, cx, "count = 0");
    assert!(field == "count = 0" && words.contains("Nothing was set"), "{field:?} {words:?}");
    clean(&dir);
}

#[gpui::test]
fn a_value_typed_while_the_chip_runs_stays_in_the_field_until_it_stands(cx: &mut TestAppContext) {
    let Some((dir, c)) = board("chip-typed") else { return };
    let (k, cx, chip) = begin(cx, &dir, &c, &[], &["count"]);
    first_stop(&k, cx);
    press(&k, cx, "debug.start");
    until(&k, cx, "that it runs", |d| d.live.as_ref().is_some_and(|l| l.stop.is_none()));
    let (field, words) = enter(&k, cx, "count = 0");
    assert!(field == "count = 0" && words.contains("Nothing was set"), "{field:?} {words:?}");
    press(&k, cx, "debug.pause");
    until(&k, cx, "the pause", |d| d.live.as_ref().is_some_and(|l| l.look.is_some()));
    assert_eq!(enter(&k, cx, "count = 0").0, "", "it was taken");
    until(&k, cx, "the count that was set", |d| watched(d, "count") == Some(Ok("0".into())));
    press(&k, cx, "debug.stop");
    until(&k, cx, "the end", |d| d.live.is_none());
    left(chip);
    clean(&dir);
}

/// Stop, pressed again before the server could answer. The doubt stands until the answer comes, also after a third press.
#[gpui::test]
fn a_second_stop_leaves_no_doubt_once_the_chip_was_let_go(cx: &mut TestAppContext) {
    let Some((dir, c)) = board("chip-twice") else { return };
    let (k, cx, chip) = begin(cx, &dir, &c, &[], &[]);
    first_stop(&k, cx);
    stop_at_once(&k, cx, 3);
    assert_eq!(debugged(&k, cx, |d| (d.live.is_none(), said(d))), (true, (DOUBT.to_string(), false)));
    until(&k, cx, "the last words of the session", |d| said(d).0 != DOUBT);
    let (words, good) = debugged(&k, cx, said);
    assert!(good && words.contains("was let go"), "{words}");
    let after = left(chip);
    assert!(after.left && after.resumed);
    clean(&dir);
}

/// The second Stop does not wait for a server that hangs. What became of the connection is said when it is known.
#[gpui::test]
fn a_second_stop_gets_out_of_a_server_that_hangs(cx: &mut TestAppContext) {
    let (dir, _listens, server) = hangs("chip-hangs");
    let (k, cx) = open(cx, &dir);
    give(&k, cx, &server);
    press(&k, cx, "debug.start");
    until(&k, cx, "a session", |d| d.live.is_some());
    stop_at_once(&k, cx, 1);
    assert!(debugged(&k, cx, |d| d.live.is_some()), "the first press waits for the server");
    stop_at_once(&k, cx, 1);
    assert_eq!(debugged(&k, cx, |d| (d.live.is_none(), said(d))), (true, (DOUBT.to_string(), false)));
    until(&k, cx, "the last words of the session", |d| said(d).0 != DOUBT);
    assert!(debugged(&k, cx, |d| !said(d).1 && said(d).0.contains("may stand still")));
    clean(&dir);
}

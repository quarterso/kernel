//! The session that the window of Kernel debugs a chip with, against the chip that `jobs_c/chip.rs` makes. What must come out is
//! worked out by hand from the lines of `CODE`. No real chip was tried.
//!
//! The lines: 8 `int sum = a + b;`  9 `return sum;`  13 `count = add(count, by);`  14 `mode = ON;`  18 `int loops = 0;`
//! 20 `tick(2);`  21 `loops = loops + 1;`  24 Reset_Handler. Line 3 declares count and has no code.

#[path = "jobs_c/chip.rs"]
mod chip;
#[path = "jobs_c/common.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chip::Chip;
use common::Project;
use kernel::chip_debug::{About, ChipEvent, Local, Order, Placed, Request, Rule, Session, Sight, UNSEEN, Worth};

fn board(name: &str) -> Option<(Project, Chip)> {
    let p = Project::new(name, &[]);
    let c = chip::build(&p.root)?;
    Some((p, c))
}

/// A person in front of the window: gives orders and waits for what comes.
struct Seat {
    s: Session,
    events: Receiver<ChipEvent>,
    chip: JoinHandle<Chip>,
}

impl Seat {
    fn begin(root: &Path, c: &Chip, lines: &[u32], watches: &[&str]) -> Seat {
        Seat::at(root, c, lines.iter().map(|l| (root.join("a.c"), *l)).collect(), watches)
    }

    /// The same with breakpoints in any file.
    fn at(root: &Path, c: &Chip, points: Vec<(PathBuf, u32)>, watches: &[&str]) -> Seat {
        let (server, chip) = c.clone().serve();
        let (send, events) = channel();
        let request = Request { elf: root.join("a.elf"), root: root.into(), server, patience: Duration::ZERO, points, watches: watches.iter().map(|w| w.to_string()).collect() };
        Seat { s: Session::start(request, move |e| _ = send.send(e)), events, chip }
    }

    /// The first event that is wanted. The end of the session is an error when it was not waited for.
    fn wait<T>(&self, what: &str, mut want: impl FnMut(&ChipEvent) -> Option<T>) -> T {
        loop {
            let e = self.events.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|e| panic!("{what} did not come: {e}"));
            if let Some(t) = want(&e) {
                return t;
            }
            if let ChipEvent::Ended { words, .. } = &e {
                panic!("{what} did not come, the session ended: {words}");
            }
        }
    }

    fn connected(&self) -> About {
        self.wait("the connection", |e| if let ChipEvent::Connected(a) = e { Some(a.clone()) } else { None })
    }

    fn placed(&self) -> Vec<Placed> {
        self.wait("the breakpoints", |e| if let ChipEvent::Points(p) = e { Some(p.clone()) } else { None })
    }

    fn stands(&self) -> (String, Sight) {
        self.wait("a stop", |e| if let ChipEvent::Stands(w, s) = e { Some((w.clone(), s.clone())) } else { None })
    }

    fn runs(&self) {
        self.wait("that it runs", |e| matches!(e, ChipEvent::Runs).then_some(()));
    }

    fn seen(&self) -> Sight {
        self.wait("a look", |e| if let ChipEvent::Seen(s) = e { Some(s.clone()) } else { None })
    }

    fn ended(&self) -> (String, bool) {
        self.wait("the end", |e| if let ChipEvent::Ended { words, good } = e { Some((words.clone(), *good)) } else { None })
    }

    /// Gives an order, and says where the core stands afterwards.
    fn step(&self, o: Order) -> Sight {
        self.s.order(o);
        self.stands().1
    }

    /// One answer to a question about a name.
    fn asked(&self, ask: impl FnOnce(kernel::chip_debug::Answer) -> Order) -> Result<Worth, String> {
        let (send, got) = channel();
        self.s.order(ask(Box::new(move |v| _ = send.send(v))));
        got.recv_timeout(Duration::from_secs(20)).expect("an answer")
    }

    /// Lets the chip go, and gives it as it was left.
    fn leave(self) -> (String, bool, Chip) {
        self.s.leave();
        let (words, good) = self.ended();
        assert!(self.s.left(Duration::from_secs(5)), "the thread has ended");
        drop(self.s);
        (words, good, self.chip.join().unwrap())
    }
}

/// Function and line of the innermost call.
fn at(s: &Sight) -> (&str, u32) {
    s.calls.first().map_or(("nowhere", 0), |c| (c.function.as_str(), c.line))
}

fn local<'a>(s: &'a Sight, name: &str) -> &'a str {
    match s.locals.iter().find(|l| l.name == name) {
        Some(Local { worth: Ok(w), .. }) => &w.value,
        Some(Local { worth: Err(e), .. }) => e,
        None => "not there",
    }
}

fn watched<'a>(s: &'a Sight, name: &str) -> &'a str {
    match s.watches.iter().find(|w| w.0 == name) {
        Some((_, Ok(w))) => &w.value,
        Some((_, Err(e))) => e,
        None => "not there",
    }
}

#[test]
fn a_whole_session_shows_what_was_worked_out_by_hand() {
    let Some((p, c)) = board("ses-whole") else { return };
    let t = Seat::begin(&p.root, &c, &[18, 3], &["count", "spot", "nobody"]);
    let about = t.connected();
    assert_eq!((about.doubt.as_deref(), about.program.as_path()), (None, p.root.join("a.elf").as_path()));
    assert!(about.built.is_some());
    let placed = t.placed();
    assert_eq!((placed[0].line, placed[0].why.as_deref()), (18, None));
    assert_eq!((placed[1].line, placed[1].why.as_deref()), (3, Some("no code here")));
    // Nothing has run yet: it stands where it was found.
    let (_, first) = t.stands();
    assert_eq!((first.calls[0].function.as_str(), first.calls[0].pc), ("Reset_Handler", c.entry));
    assert_eq!(first.registers.iter().find(|r| r.0 == "pc").unwrap().1, Some(c.entry));
    t.s.order(Order::Go);
    t.runs();
    let (why, s) = t.stands();
    assert_eq!((why.as_str(), at(&s)), ("at a breakpoint", ("main", 18)));
    assert_eq!(at(&t.step(Order::Over)), ("main", 20));
    assert_eq!(at(&t.step(Order::Into)), ("tick", 13));
    let s = t.step(Order::Into);
    assert_eq!((at(&s), local(&s, "a"), local(&s, "b"), watched(&s, "count")), (("add", 8), "0", "2", "0"));
    assert_eq!(s.calls.iter().map(|c| (c.function.as_str(), c.line)).collect::<Vec<_>>(), [("add", 8), ("tick", 13), ("main", 20), ("Reset_Handler", 24)]);
    assert!(s.calls.iter().all(|c| c.path == p.root.join("a.c")) && s.end.is_none(), "{s:?}");
    assert_eq!(watched(&s, "spot"), "{x = 3, y = -4}");
    // A name that is not there has no value, and says it.
    assert!(watched(&s, "nobody").contains("there is no variable nobody"), "{s:?}");
    // The caller has its own values. What r0 held there is not known any more.
    t.s.order(Order::Look { call: Some(1), watches: vec!["count".into()] });
    let up = t.seen();
    assert_eq!((up.call, local(&up, "by"), local(&up, "a")), (1, "2", "not there"));
    assert_eq!(up.registers.iter().find(|r| r.0 == "r0").unwrap().1, None);
    let s = t.step(Order::Over);
    assert_eq!((at(&s), local(&s, "sum")), (("add", 9), "2"));
    assert_eq!(t.asked(|a| Order::Value("sum".into(), a)), Ok(Worth { value: "2".into(), kind: "int".into() }));
    // What is set in the chip is what the program goes on with.
    assert_eq!(t.asked(|a| Order::Set("sum".into(), "7".into(), a)).map(|w| w.value), Ok("7".into()));
    assert!(t.asked(|a| Order::Set("sum".into(), "seven".into(), a)).unwrap_err().contains("no value of its type"));
    assert_eq!(at(&t.step(Order::Out)), ("tick", 13));
    let s = t.step(Order::Over);
    assert_eq!((at(&s), watched(&s, "count")), (("tick", 14), "7"));
    // A reset leaves it at the first instruction. From there it runs to a line that was named once. The RAM keeps its 7.
    let s = t.step(Order::Reset);
    assert_eq!(s.calls[0].pc, c.entry);
    t.s.order(Order::Points(vec![]));
    assert!(t.placed().is_empty());
    t.s.order(Order::To(p.root.join("a.c"), 14));
    let (why, s) = t.stands();
    assert_eq!((why.as_str(), at(&s), watched(&s, "count")), ("at the line you chose", ("tick", 14), "9"));
    let (words, good, after) = t.leave();
    assert!(good && words.contains("told to let the chip run on"), "{words}");
    assert!(after.left && after.points.is_empty(), "nothing is left in the chip");
}

/// tick(2) adds 2 to count each time, and mode is OFF until line 14 ran once. So line 14 stops at the second time, with count 4.
/// Line 21 was passed once by then, with loops 0 and count 2.
#[test]
fn a_breakpoint_stops_by_its_condition_and_one_that_writes_goes_on() {
    let Some((p, c)) = board("ses-rules") else { return };
    let t = Seat::begin(&p.root, &c, &[14, 21], &["count"]);
    let rule = |line, when: &str, write: &str| Rule { path: p.root.join("a.c"), line, when: when.into(), write: write.into() };
    t.s.order(Order::Rules(vec![rule(14, "count >= 2 && mode == ON", ""), rule(21, "", "loops {loops}, count {count}")]));
    t.stands();
    t.s.order(Order::Go);
    let mut said = vec![];
    let (why, s) = t.wait("the second time", |e| match e {
        ChipEvent::Said(l) => {
            said.push(l.clone());
            None
        }
        ChipEvent::Stands(w, s) => Some((w.clone(), s.clone())),
        _ => None,
    });
    assert_eq!((why.as_str(), at(&s), watched(&s, "count")), ("at a breakpoint", ("tick", 14), "4"));
    assert!(said.contains(&"loops 0, count 2".to_string()), "{said:?}");
    // A condition that cannot be worked out stops, and is no silent pass.
    t.s.order(Order::Rules(vec![rule(14, "nobody == 1", ""), rule(21, "count < 0", "")]));
    t.s.order(Order::Go);
    let mut said = vec![];
    let s = t.wait("the third time", |e| match e {
        ChipEvent::Said(l) => {
            said.push(l.clone());
            None
        }
        ChipEvent::Stands(_, s) => Some(s.clone()),
        _ => None,
    });
    assert_eq!((at(&s), watched(&s, "count")), (("tick", 14), "6"));
    assert!(said.iter().any(|l| l.contains("could not be worked out") && l.contains("nobody")), "{said:?}");
    assert!(t.leave().2.points.is_empty());
}

#[test]
fn a_value_whose_change_stops_the_chip_is_told_with_both_values() {
    let Some((p, c)) = board("ses-guard") else { return };
    let t = Seat::begin(&p.root, &c, &[], &["count"]);
    t.stands();
    t.s.order(Order::Guards(vec!["count".into(), "nobody".into()]));
    let refused = t.wait("the refusal", |e| if let ChipEvent::Refused(w) = e { Some(w.clone()) } else { None });
    assert!(refused.contains("nobody"), "{refused}");
    for now in ["count was 0 and is 2 now", "count was 2 and is 4 now"] {
        t.s.order(Order::Go);
        assert_eq!(t.stands().0, now);
    }
    t.s.order(Order::Guards(vec![]));
    t.s.order(Order::To(p.root.join("a.c"), 21));
    assert_eq!(at(&t.stands().1), ("main", 21));
    assert!(t.leave().2.watches.is_empty());
}

/// Line 14 writes 3 into mode each time, so only the first time changes it. The core stops behind that instruction, which is the
/// first one of line 15: the breakpoint there counts also when the value is the same.
#[test]
fn a_value_that_is_written_again_does_not_hide_the_breakpoint_behind_it() {
    let Some((p, c)) = board("ses-guard-point") else { return };
    let t = Seat::begin(&p.root, &c, &[15], &["count"]);
    t.stands();
    t.s.order(Order::Guards(vec!["mode".into()]));
    t.s.order(Order::Go);
    let (why, s) = t.stands();
    assert_eq!((why.as_str(), at(&s), watched(&s, "count")), ("mode was OFF (0) and is ON (3) now", ("tick", 15), "2"));
    t.s.order(Order::Go);
    let (why, s) = t.stands();
    assert_eq!((why.as_str(), at(&s), watched(&s, "count")), ("at a breakpoint", ("tick", 15), "4"));
    // One that cannot be watched is named, so that the window takes its sign away.
    t.s.order(Order::Guards(vec!["nobody".into()]));
    assert_eq!(t.wait("which one", |e| if let ChipEvent::Unguarded(n) = e { Some(n.clone()) } else { None }), "nobody");
    assert!(t.leave().2.watches.is_empty());
}

/// The core stands at the first instruction of `tick`, as if that were the handler of the fault, and had saved the registers of
/// `main` on the main stack, or on the stack of a task that PSP names.
#[test]
fn a_fault_is_given_as_the_page_of_a_crash_reads_it() {
    use kernel::crash::read::{Reg, read};
    let Some((p, c)) = board("ses-fault") else { return };
    let (tick, main) = (chip::address(&p.root, "tick"), chip::address(&p.root, "main"));
    for (exc, saved) in [(0xffff_fff9u32, 0x2000_0f00u32), (0xffff_fffd, 0x2000_0800)] {
        let mut c = c.clone();
        (c.r[13], c.r[14], c.r[15]) = (0x2000_0f00, exc, tick);
        for (i, v) in [1, 2, 3, 4, 12, 0xffff_ffff, main, 0x0100_0000u32].iter().enumerate() {
            c.put(saved + 4 * i as u32, &v.to_le_bytes());
        }
        for (at, v) in [(0xe000_ed04u32, 3u32), (0xe000_ed28, 0x8200), (0xe000_ed2c, 0x4000_0000), (0xe000_ed34, 0), (0xe000_ed38, 0x6000_0000), (0xe000_edf8, 0x2000_0800), (0xe000_edfc, 0x0100_0000)] {
            c.put(at, &v.to_le_bytes());
        }
        let t = Seat::begin(&p.root, &c, &[], &[]);
        let (_, s) = t.stands();
        assert_eq!(s.calls.iter().map(|c| c.function.as_str()).collect::<Vec<_>>(), ["tick", "main"], "{s:?}");
        let text = s.fault.expect("a fault");
        let crash = read(&text);
        assert!(text.starts_with("HardFault") && crash.saved && crash.unused.is_empty(), "{text}\n{:?}", crash.unused);
        assert_eq!([Reg::Pc, Reg::Cfsr, Reg::Hfsr, Reg::Bfar, Reg::ExcReturn, Reg::R(0), Reg::R(12)].map(|r| crash.get(r)), [Some(main), Some(0x8200), Some(0x4000_0000), Some(0x6000_0000), Some(exc), Some(1), Some(12)]);
        assert_eq!(crash.stack.first().and_then(|w| w.at), Some(saved));
        // The setting that stops the core at faults is what it was before.
        let after = t.leave().2;
        assert_eq!((0..4).map(|i| after.mem[&(0xe000_edfc + i)]).collect::<Vec<_>>(), [0, 0, 0, 1]);
    }
    // In no handler there is no fault.
    let t = Seat::begin(&p.root, &c, &[], &[]);
    assert_eq!(t.stands().1.fault, None);
    // This program has no RTOS, and that is said.
    let (send, got) = channel();
    t.s.order(Order::Tasks(Box::new(move |v| _ = send.send(v))));
    assert!(got.recv_timeout(Duration::from_secs(20)).expect("an answer").is_err());
    t.leave();
}

#[test]
fn a_pause_stops_a_run_and_a_step_within_a_second() {
    let Some((p, c)) = board("ses-pause") else { return };
    let t = Seat::begin(&p.root, &c, &[], &["count"]);
    t.stands();
    // main never comes back, so the step over it has no end either.
    for o in [Order::Go, Order::Over] {
        t.s.order(o);
        t.runs();
        std::thread::sleep(Duration::from_millis(300));
        let from = Instant::now();
        t.s.pause();
        let (why, s) = t.stands();
        assert!(from.elapsed() < Duration::from_secs(1), "{:?}", from.elapsed());
        assert_eq!((why.as_str(), s.calls.last().unwrap().function.as_str()), ("paused", "Reset_Handler"));
        t.s.order(Order::Reset);
        t.stands();
    }
    // A breakpoint that is set while it runs stops it, and nobody has to press Go for that.
    t.s.order(Order::Go);
    t.runs();
    std::thread::sleep(Duration::from_millis(200));
    // A value is not read while it runs.
    assert!(t.asked(|a| Order::Value("count".into(), a)).unwrap_err().contains("the chip runs"));
    t.s.order(Order::Points(vec![(p.root.join("a.c"), 14)]));
    assert_eq!(t.placed()[0].why, None);
    let (why, s) = t.stands();
    assert_eq!((why.as_str(), at(&s)), ("at a breakpoint", ("tick", 14)));
    assert!(t.leave().2.left);
}

#[test]
fn another_build_is_refused_and_the_chip_is_let_go() {
    let Some((p, c)) = board("ses-other") else { return };
    let mut near = c.clone();
    *near.mem.get_mut(&(chip::address(&p.root, "tick") + 2)).unwrap() ^= 1;
    let t = Seat::begin(&p.root, &near, &[18], &[]);
    // Anything before the end would be a line or a value of the wrong program.
    let first = t.events.recv_timeout(Duration::from_secs(20)).unwrap();
    let (words, good) = match first {
        ChipEvent::Ended { words, good } => (words, good),
        other => panic!("{other:?}"),
    };
    assert!(!good && words.contains("the chip does not have a.elf in it") && words.contains("asked to let the chip run on"), "{words}");
    let after = t.chip.join().unwrap();
    assert!(after.left && after.resumed && after.r[15] == c.entry);
    // The last byte of the flash image is one of the first values of spot. The code is right, and the doubt is said.
    let mut data = c.clone();
    let end = 0x0800_0000 + std::fs::metadata(p.root.join("a.bin")).unwrap().len() as u32 - 1;
    *data.mem.get_mut(&end).unwrap() ^= 1;
    let t = Seat::begin(&p.root, &data, &[], &[]);
    let doubt = t.connected().doubt.expect("a doubt");
    assert!(doubt.contains("first values"), "{doubt}");
    assert!(t.leave().2.left);
}

#[test]
fn a_chip_whose_program_cannot_be_read_is_debugged_with_a_doubt() {
    let Some((p, c)) = board("ses-blind") else { return };
    let zeros = Chip { zeros: true, ..c.clone() };
    let dark = Chip { dark: vec![(0x0800_0000, 0x0800_1000)], ..c.clone() };
    for (c, why) in [(zeros, "only zeros"), (dark, "could not be read")] {
        let t = Seat::begin(&p.root, &c, &[20], &["count"]);
        let doubt = t.connected().doubt.expect("a doubt");
        assert!(doubt.contains(why), "{doubt}");
        t.stands();
        t.s.order(Order::Go);
        assert_eq!(at(&t.stands().1), ("main", 20));
        // Over a call, which is found in the code of the ELF.
        let s = t.step(Order::Over);
        assert_eq!((at(&s), watched(&s, "count")), (("main", 21), "2"));
        assert!(t.leave().2.left);
    }
}

#[test]
fn what_cannot_be_read_is_words_and_no_number() {
    let Some((p, c)) = board("ses-words") else { return };
    let count = chip::address(&p.root, "count");
    let mut c = Chip { dark: vec![(count, count + 4)], ..c };
    let t = Seat::begin(&p.root, &c, &[14], &["count"]);
    t.stands();
    t.s.order(Order::Go);
    let (_, s) = t.stands();
    assert_eq!((at(&s), local(&s, "by")), (("tick", 14), "2"));
    assert!(s.watches[0].1.as_ref().is_err_and(|e| e.contains("could not be read")), "{s:?}");
    t.leave();
    // At the first instruction of add its arguments have no place yet, and what lies there is something else.
    c.r[15] = chip::address(&p.root, "add");
    let t = Seat::begin(&p.root, &c, &[], &[]);
    let (_, s) = t.stands();
    assert_eq!(s.calls[0].function, "add");
    assert!(s.locals.iter().any(|l| l.name == "a") && s.locals.iter().all(|l| l.worth.as_ref().is_err_and(|e| e.contains("no value yet"))), "{s:?}");
    t.leave();
}

/// A core that stands before a function has made room for its variables: what is written there now is lost, or it belongs to
/// somebody else. So it is refused, with the words that stand in the place of the value.
#[test]
fn a_variable_without_a_place_yet_is_not_set() {
    let Some((p, mut c)) = board("ses-early") else { return };
    c.r[15] = chip::address(&p.root, "add");
    let t = Seat::begin(&p.root, &c, &[], &[]);
    let (_, s) = t.stands();
    let why = t.asked(|a| Order::Set("a".into(), "5".into(), a)).expect_err("a has no place yet");
    assert!(why.contains("no value yet"), "{why}");
    assert_eq!(local(&s, "a"), why);
    // A variable with a place of its own is set there all the same.
    assert_eq!(t.asked(|a| Order::Set("count".into(), "5".into(), a)).map(|w| w.value), Ok("5".into()));
    let count = chip::address(&p.root, "count");
    let after = t.leave().2;
    c.put(count, &[5, 0, 0, 0]);
    assert!(after.mem == c.mem, "nothing else was written");
}

/// An interrupt came at the first instruction of add(1, 2). Before the handler began, the core put r0 to r3, r12, lr, pc and xpsr
/// of add on the stack, so all of them are known. Reset_Handler waits for add, which may have used them since.
#[test]
fn a_function_that_an_interrupt_cut_short_has_its_registers() {
    if !chip::tools() {
        return;
    }
    let code = "volatile int count = 1;\nvoid SysTick_Handler(void)\n{\n    count = 5;\n}\n__attribute__((noinline, noclone)) int add(int a, int b)\n{\n    return a + b;\n}\nvoid Reset_Handler(void)\n{\n    for (;;) count = add(count, count);\n}\n";
    let p = Project::new("ses-cut", &[("a.c", code), ("a.ld", chip::LINK)]);
    chip::run("arm-none-eabi-gcc", &["-mcpu=cortex-m0", "-mthumb", "-g", "-Os", "-ffreestanding", "-nostdlib", "-Wl,--build-id=none", "-T", "a.ld", "a.c", "-o", "a.elf"], &p.root);
    let mut c = chip::loaded(&p.root);
    // The only BL of Reset_Handler is the call of add, and lr is the address behind it.
    let half = |at: u32| u32::from(c.mem[&at]) | u32::from(c.mem[&(at + 1)]) << 8;
    let back = (c.entry..).step_by(2).find(|at| half(*at) >> 11 == 0b11110).unwrap() + 5;
    c.put(0x2000_0f00, &[1, 2, 3, 4, 12, back, chip::address(&p.root, "add"), 1 << 24].map(u32::to_le_bytes).concat());
    (c.r[0], c.r[13], c.r[14], c.r[15]) = (99, 0x2000_0f00, 0xffff_fff9, chip::address(&p.root, "SysTick_Handler"));
    let t = Seat::begin(&p.root, &c, &[], &[]);
    let (_, s) = t.stands();
    assert_eq!(s.calls.iter().map(|c| c.function.as_str()).collect::<Vec<_>>(), ["SysTick_Handler", "add", "Reset_Handler"], "{s:?}");
    let held = |s: &Sight| ["r0", "r1", "r12", "lr"].map(|n| s.registers.iter().find(|r| r.0 == n).unwrap().1);
    t.s.order(Order::Look { call: Some(1), watches: vec![] });
    let cut = t.seen();
    assert_eq!((cut.call, held(&cut)), (1, [Some(1), Some(2), Some(12), Some(back)]));
    assert_eq!((local(&cut, "a"), local(&cut, "b")), ("1", "2"));
    t.s.order(Order::Look { call: Some(2), watches: vec![] });
    let waits = t.seen();
    assert_eq!((waits.call, held(&waits)), (2, [None; 4]));
    t.leave();
}

/// Two folders, each with a makefile that compiles its own `src/init.c`, make one program. Both files have code in line 4.
#[test]
fn a_stop_is_in_the_file_of_its_own_folder() {
    if !chip::tools() {
        return;
    }
    let boot = "void app(void);\nvoid Reset_Handler(void)\n{\n    app();\n}\n";
    let app = "volatile int count = 1;\nvoid app(void)\n{\n    count = 2;\n    for (;;) {\n        count = count + 1;\n    }\n}\n";
    let p = Project::new("ses-twins", &[("boot/src/init.c", boot), ("app/src/init.c", app), ("a.ld", chip::LINK)]);
    let flags = ["-mcpu=cortex-m0", "-mthumb", "-g", "-O0", "-ffreestanding", "-nostdlib"];
    for folder in ["boot", "app"] {
        chip::run("arm-none-eabi-gcc", &[&flags[..], &["-c", "src/init.c", "-o", "init.o"]].concat(), &p.root.join(folder));
    }
    chip::run("arm-none-eabi-gcc", &[&flags[..], &["-Wl,--build-id=none", "-T", "a.ld", "boot/init.o", "app/init.o", "-o", "a.elf"]].concat(), &p.root);
    let files = ["boot", "app"].map(|f| p.root.join(f).join("src/init.c"));
    let t = Seat::at(&p.root, &chip::loaded(&p.root), files.iter().map(|f| (f.clone(), 4)).collect(), &[]);
    let names = t.connected().names;
    assert_eq!(files.each_ref().map(|f| names.get(f).map(String::as_str)), [Some("boot/src/init.c"), Some("app/src/init.c")]);
    let placed = t.placed();
    assert!(placed.iter().all(|x| x.why.is_none()), "{placed:?}");
    t.stands();
    for (file, function) in files.iter().zip(["Reset_Handler", "app"]) {
        t.s.order(Order::Go);
        let (_, s) = t.stands();
        assert_eq!((at(&s), &s.calls[0].path), ((function, 4), file));
    }
    assert!(t.leave().2.left);
}

#[test]
fn a_breakpoint_that_the_chip_does_not_take_says_why() {
    let Some((p, c)) = board("ses-room") else { return };
    let t = Seat::begin(&p.root, &Chip { room: (1, 0), ..c.clone() }, &[14, 20], &[]);
    let placed = t.placed();
    assert_eq!(placed[0].why, None);
    assert!(placed[1].why.as_deref().is_some_and(|w| w.contains("did not take it") && w.contains("holds 1")), "{placed:?}");
    t.stands();
    // It is not in the way of the other one.
    t.s.order(Order::Go);
    assert_eq!(at(&t.stands().1), ("tick", 14));
    assert!(t.leave().2.most == 1);
}

/// OpenOCD says yes to a breakpoint of its own in the flash, which is not there then. It is not shown as set, and says why.
#[test]
fn a_breakpoint_that_only_the_server_speaks_of_is_not_shown_as_set() {
    let Some((p, c)) = board("ses-soft") else { return };
    let t = Seat::begin(&p.root, &Chip { room: (1, 0), soft: true, ..c }, &[14, 20], &[]);
    let placed = t.placed();
    assert_eq!((placed[0].why.as_deref(), placed[1].why.as_deref()), (None, Some(UNSEEN)));
    t.stands();
    t.s.order(Order::Go);
    assert_eq!(at(&t.stands().1), ("tick", 14));
    t.leave();
}

/// The one comparator holds line 14 of tick. A run to line 20 and the step over tick(2) need it for themselves, and then the
/// server only says that it set the breakpoint. The step stops there all the same.
#[test]
fn a_breakpoint_that_was_taken_is_not_lost_when_a_step_needs_its_comparator() {
    let Some((p, c)) = board("ses-lost") else { return };
    let chip = Chip { room: (1, 0), soft: true, ..c };
    // The next stop, and whether it was said on the way that the core was taken step by step.
    let next = |t: &Seat| {
        let mut slow = false;
        let (why, s) = t.wait("a stop", |e| match e {
            ChipEvent::Said(w) => {
                slow |= w.contains("step by step");
                None
            }
            ChipEvent::Stands(w, s) => Some((w.clone(), s.clone())),
            _ => None,
        });
        (why, at(&s).1, slow)
    };
    let t = Seat::begin(&p.root, &chip, &[14], &[]);
    assert_eq!(t.placed()[0].why, None);
    // It is said before a step crawls, and not behind it.
    t.wait("a word on what a step costs now", |e| matches!(e, ChipEvent::Said(w) if w.contains("instruction by instruction")).then_some(()));
    t.stands();
    t.s.order(Order::To(p.root.join("a.c"), 20));
    assert_eq!(next(&t), ("at the line you chose".into(), 20, true));
    t.s.order(Order::Over);
    let (why, s) = t.stands();
    assert_eq!((why.as_str(), at(&s)), ("at a breakpoint", ("tick", 14)));
    assert!(t.leave().2.points.is_empty());
    // One that was shown as not seen from the beginning makes no run slow.
    let t = Seat::begin(&p.root, &chip, &[14, 20], &[]);
    assert_eq!(t.placed()[1].why.as_deref(), Some(UNSEEN));
    t.stands();
    t.s.order(Order::Go);
    assert_eq!(next(&t), ("at a breakpoint".into(), 14, false));
    t.leave();
    // No comparator at all: the line that a run goes to is not passed either.
    let t = Seat::begin(&p.root, &Chip { room: (0, 0), ..chip }, &[], &[]);
    t.stands();
    t.s.order(Order::To(p.root.join("a.c"), 20));
    assert_eq!(next(&t), ("at the line you chose".into(), 20, true));
    t.leave();
}

#[test]
fn a_connection_that_breaks_ends_the_session_in_words() {
    let Some((p, c)) = board("ses-pull") else { return };
    for runs in [true, false] {
        let t = Seat::begin(&p.root, &c, &[], &[]);
        t.stands();
        if runs {
            t.s.order(Order::Go);
            t.runs();
            std::thread::sleep(Duration::from_millis(200));
        }
        chip::pull(&c.wire);
        let (words, good) = t.ended();
        assert!(!good && words.contains("was lost") && words.contains("is not known"), "{words}");
        assert!(t.s.left(Duration::from_secs(5)));
        t.chip.join().unwrap();
    }
    // No server at all.
    let (send, events) = channel();
    let _s = Session::start(Request { elf: p.root.join("a.elf"), root: p.root.clone(), server: "127.0.0.1:1".into(), patience: Duration::ZERO, points: vec![], watches: vec![] }, move |e| _ = send.send(e));
    let ChipEvent::Ended { words, good } = events.recv_timeout(Duration::from_secs(20)).unwrap() else { panic!("something else than the end") };
    assert!(!good && words.contains("No GDB server answers"), "{words}");
}

#[test]
fn a_chip_that_runs_is_let_go_or_it_is_said_that_it_stands() {
    let Some((p, c)) = board("ses-leave") else { return };
    for keeps in [false, true] {
        let t = Seat::begin(&p.root, &Chip { keeps, ..c.clone() }, &[], &[]);
        t.stands();
        t.s.order(Order::Go);
        t.runs();
        std::thread::sleep(Duration::from_millis(200));
        let from = Instant::now();
        let (words, good, after) = t.leave();
        assert!(from.elapsed() < Duration::from_secs(2), "{:?}", from.elapsed());
        // A server can take the end of the debugging and leave the core standing, so it is told to let it run on before that.
        assert_eq!((good, after.left, after.resumed), (!keeps, !keeps, !keeps), "{words}");
        assert!(words.contains(if keeps { "stands still" } else { "let the chip run on" }), "{words}");
    }
}

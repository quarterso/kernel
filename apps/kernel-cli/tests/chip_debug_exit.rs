//! Rows 37 to 43, 49 and 50: `chip-debug` against the chip that `jobs_c/chip.rs` makes: it runs the machine code
//! that arm-none-eabi-gcc built, instruction by instruction, and is asked through the remote protocol of GDB.
//! What must come out is worked out by hand from the lines of `CODE`. `gdb_qemu.rs` tries the same on QEMU. No real chip was
//! tried.

#[path = "jobs_c/chip.rs"]
mod chip;
#[path = "jobs_c/common.rs"]
mod common;
use chip::Chip;
use common::{Project, run};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

/// The project, built, and a chip that has it and stands at its first instruction. None without a compiler for the chip.
fn board(name: &str) -> Option<(Project, Chip)> {
    let p = Project::new(name, &[]);
    let c = chip::build(&p.root)?;
    Some((p, c))
}

fn debug(p: &Project, c: &Chip, more: &[&str], script: &str) -> (i32, String, Chip) {
    let (server, chip) = c.clone().serve();
    let (code, out) = p.cli(&[&["chip-debug", "a.elf", "--server", server.as_str(), "--do", script][..], more].concat());
    // When Kernel gives up before it speaks to this chip, the chip would wait for a caller for ever.
    drop(TcpStream::connect(&server));
    (code, out, chip.join().unwrap())
}

/// The texts stand in the answer, one behind the other.
fn follows(out: &str, texts: &[&str]) {
    let mut rest = out;
    for t in texts {
        let at = rest.find(t).unwrap_or_else(|| panic!("\"{t}\" is not there, or not in its place:\n{out}"));
        rest = &rest[at + t.len()..];
    }
}

#[test]
fn row_37_code_is_stepped_line_by_line_on_the_chip() {
    let Some((p, c)) = board("dbg37") else { return };
    let (code, out, after) = debug(&p, &c, &[], "break main; run; over; step; step; over; print sum; over; over; over; print count; over; print mode");
    assert_eq!(code, 0, "{out}");
    // 18 is the first line of main, 20 calls tick, whose first line is 13; that calls add, whose lines are 8, 9 and 10.
    follows(&out, &["a.elf stands at Reset_Handler", "Breakpoint: main, a.c:18", "Stopped: main, a.c:20", "Stopped: tick, a.c:13", "Stopped: add, a.c:8", "Stopped: add, a.c:9", "sum = 2", "Stopped: add, a.c:10", "Stopped: tick, a.c:13", "Stopped: tick, a.c:14", "count = 2", "Stopped: tick, a.c:15", "mode = ON (3)"]);
    assert!(after.points.is_empty() && after.watches.is_empty(), "nothing is left in the chip");
    // Time is over in a step that never ends: that is said, and what comes behind it is not run.
    let (code, out, _) = debug(&p, &c, &["--seconds", "1"], "over; print count");
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("nothing stopped the core in this time") && !out.contains("count ="), "{out}");
}

#[test]
fn row_38_the_debugger_connects_to_the_server_of_a_probe() {
    let Some((p, c)) = board("dbg38") else { return };
    let (code, out, after) = debug(&p, &c, &[], "registers; leave");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(&format!("pc  {:#010x}", c.entry)) && out.contains("sp  0x20001000"), "{out}");
    assert_eq!(after.r[15], c.entry, "to connect changes nothing");
    // Another build is on the chip: every line would be a wrong one.
    let mut other = c.clone();
    let b = other.mem.get_mut(&c.entry).unwrap();
    *b ^= 1;
    let (code, out, _) = debug(&p, &other, &[], "where");
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("another build is on the chip") && !out.contains("#0"), "{out}");
    // The same main, and another function further on: the lines there are not to be trusted, and it is no pass.
    let mut near = c.clone();
    let symbols = run("arm-none-eabi-nm", &["a.elf"], &p.root);
    let tick = symbols.lines().find(|l| l.ends_with(" tick")).and_then(|l| u32::from_str_radix(l.split(' ').next()?, 16).ok()).unwrap() & !1;
    *near.mem.get_mut(&(tick + 2)).unwrap() ^= 1;
    let (code, out, _) = debug(&p, &near, &[], "registers");
    assert!(code == 5 && out.contains("whether the chip has this build"), "{out}");
    // A core that runs on behind the reset is not read as one that stands.
    let mut runs = c.clone();
    runs.put(0xe000_edf0, &0x0001_0001u32.to_le_bytes());
    let (code, out, _) = debug(&p, &runs, &[], "reset; print count");
    assert!(code == 5 && out.contains("is not halted") && !out.contains("count ="), "{out}");
    // Memory that comes as zeros proves nothing.
    let mut blind = c.clone();
    blind.mem.iter_mut().filter(|x| *x.0 < 0x2000_0000).for_each(|x| *x.1 = 0);
    let (code, out, _) = debug(&p, &blind, &[], "registers");
    assert_eq!(code, 5, "{out}");
    // No server, a command that is not known, no debug information: nothing is begun.
    assert_eq!(p.cli(&["chip-debug", "a.elf", "--server", "127.0.0.1:1", "--do", "where"]).0, 2);
    assert_eq!(debug(&p, &c, &[], "where; jump main").0, 2);
    run("arm-none-eabi-objcopy", &["--strip-debug", "a.elf", "bare.elf"], &p.root);
    let (code, out) = p.cli(&["chip-debug", "bare.elf", "--server", "127.0.0.1:1", "--do", "where"]);
    assert!(code == 2 && out.contains("build it with -g"), "{out}");
}

#[test]
fn row_39_breakpoints_and_steps_over_into_and_out() {
    let Some((p, c)) = board("dbg39") else { return };
    let (code, out, _) = debug(&p, &c, &[], "break a.c:14; run; print count; delete a.c:14; break add; run; out; out; over; over; step; delete add; run 1");
    assert_eq!(code, 0, "{out}");
    // Behind the end of tick stands line 21. From there over comes to 20 and, with a stop in add, into add again.
    follows(&out, &["Breakpoint a.c:14: tick, a.c:14", "Breakpoint: tick, a.c:14", "count = 2", "Breakpoint add: add, a.c:8", "Breakpoint: add, a.c:8", "Stopped: tick, a.c:13", "Stopped: main, a.c:21", "Stopped: main, a.c:20", "Breakpoint: add, a.c:8", "Stopped: add, a.c:9", "Stopped by Kernel, the time was over"]);
    // A line without code stands for the next one; a place that is not there is refused.
    let (code, out, _) = debug(&p, &c, &[], "break a.c:16; break nowhere; run");
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("Breakpoint a.c:16: main, a.c:1") && out.contains("no function nowhere") && !out.contains("Breakpoint: "), "{out}");
}

#[test]
fn row_40_comparators_watchpoints_and_more_breakpoints_than_the_chip_has() {
    let Some((p, c)) = board("dbg40") else { return };
    let (code, out, _) = debug(&p, &c, &[], "watch count; run; run; unwatch count; watch count read; run; unwatch count; watch spot.y; run 1");
    assert_eq!(code, 0, "{out}");
    follows(&out, &["Watch count at 0x2000", "now 0", "Watch count: 0 -> 2: tick, a.c:1", "Watch count: 2 -> 4: tick, a.c:1", "Watch count: used, still 4: tick, a.c:13", "Watch spot.y at 0x2000", "now -4", "Stopped by Kernel"]);
    // Three breakpoints in a chip with room for one, and a watch in a chip without room: found all the same, and said.
    let small = Chip { room: (1, 0), ..c.clone() };
    let (code, out, after) = debug(&p, &small, &[], "break main; break tick; break add; run; run; run; delete main; delete tick; delete add; watch mode; run");
    assert_eq!(code, 0, "{out}");
    follows(&out, &["Breakpoint: main, a.c:18", "Breakpoint: tick, a.c:13", "Breakpoint: add, a.c:8", "Watch mode: OFF (0) -> ON (3): tick, a.c:1", "Note: The chip had no comparator free"]);
    assert!(after.most <= 1 && after.points.is_empty());
    // The same in a chip without any comparator, with breakpoints that Kernel writes into the flash: the core runs, and the
    // chip here cannot step over a BKPT, so it had the instruction itself back each time.
    let none = Chip { room: (0, 0), ..c.clone() };
    let (code, out, after) = debug(&p, &none, &["--flash-breakpoints"], "break main; break tick; break add; run; run; run; delete add; run; print count; over; print count");
    assert_eq!(code, 0, "{out}");
    follows(&out, &["Breakpoint: main, a.c:18", "Breakpoint: tick, a.c:13", "Breakpoint: add, a.c:8", "Breakpoint: tick, a.c:13", "count = 2", "Stopped: tick, a.c:14", "count = 4", "written into its flash and taken out again"]);
    assert!(!out.contains("step by step") && after.erased >= 1024, "{out}");
    assert!(c.mem.iter().filter(|x| *x.0 < 0x2000_0000).all(|x| after.mem.get(x.0) == Some(x.1)), "the flash is as it was");
    // One that a run began with stays in the flash for the next run: more stops elsewhere cost no more sectors.
    let one = Chip { room: (1, 0), ..c.clone() };
    let (code, out, after) = debug(&p, &one, &["--flash-breakpoints"], "break main; break tick; run 1");
    assert!(code == 0 && out.contains("Breakpoint: main, a.c:18") && after.most == 1 && after.erased == 2048, "{out}");
    assert_eq!(debug(&p, &c, &["--flash-breakpoints", "--core", "m4=a.elf@127.0.0.1:1"], "where").0, 2);
    // That a value is only read cannot be seen without a comparator.
    let (code, out, _) = debug(&p, &small, &[], "watch count read; run");
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("no comparator free to see that count is read"), "{out}");
}

#[test]
fn row_41_variables_are_shown_and_set_while_the_core_stands_still() {
    let Some((p, c)) = board("dbg41") else { return };
    let (code, out, after) = debug(&p, &c, &[], "break add; run; locals; set a = 10; out; over; print count; print spot; print spot.y; set spot.y = -7; print spot; set mode = OFF; expect mode = OFF; expect count = 12; set count = 0x10; print count");
    assert_eq!(code, 0, "{out}");
    // 10 + 2, as the program itself works it out with the value that was set.
    follows(&out, &["a = 0\n", "b = 2\n", "a = 10", "count = 12", "spot = {x = 3, y = -4}", "spot.y = -4", "spot.y = -7", "spot = {x = 3, y = -7}", "mode = OFF (0)", "PASS mode = OFF (0)", "PASS count = 12", "count = 16\ncount = 16"]);
    assert_eq!(after.r[13] & 3, 0);
    let (code, out, _) = debug(&p, &c, &[], "expect spot.x = 4; expect spot.x = 3");
    assert_eq!(code, 3, "{out}");
    follows(&out, &["FAIL spot.x = 3, expected 4", "PASS spot.x = 3"]);
    // Too large for its type, no variable, no such field: nothing is written.
    for bad in ["set spot.x = 32768", "set nothing = 1", "print spot.z", "print by"] {
        let (code, out, after) = debug(&p, &c, &[], bad);
        assert_eq!(code, 5, "{bad}: {out}");
        assert!(after.mem == c.mem, "{bad}");
    }
}

#[test]
fn row_42_values_are_watched_while_the_program_runs() {
    let Some((p, c)) = board("dbg42") else { return };
    let (code, out, after) = debug(&p, &c, &[], "live count 1; print count");
    assert_eq!(code, 0, "{out}");
    let seen: Vec<i64> = out.lines().filter_map(|l| l.split_once(" s  count = ")?.1.parse().ok()).collect();
    assert!(seen.len() >= 3 && seen[0] == 0 && seen.windows(2).all(|w| w[1] > w[0] && w[1] % 2 == 0), "{out}");
    let end: i64 = out.lines().find_map(|l| l.strip_prefix("count = ")?.parse().ok()).unwrap();
    assert!(end >= *seen.last().unwrap() && out.contains("live halts the core for a moment"), "{out}");
    assert!(after.points.is_empty());
    // A breakpoint still stops it. A variable of a call has no place that stays.
    let (code, out, _) = debug(&p, &c, &[], "break a.c:14; live count 5; print count");
    assert_eq!(code, 0, "{out}");
    follows(&out, &["count = 0", "Breakpoint: tick, a.c:14", "count = 2"]);
    let (code, out, _) = debug(&p, &c, &[], "break add; run; live sum 1");
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("no fixed place"), "{out}");
}

/// The Tcl port of OpenOCD beside a chip: `read_memory ADDRESS WIDTH COUNT`, each text with 0x1a at its end.
fn tcl(bus: Arc<Mutex<HashMap<u32, u8>>>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
    std::thread::spawn(move || {
        let mut s = l.accept().unwrap().0;
        let (mut ask, mut one) = (vec![], [0u8]);
        while s.read_exact(&mut one).is_ok() {
            if one[0] != 0x1a {
                ask.push(one[0]);
                continue;
            }
            let text = String::from_utf8(std::mem::take(&mut ask)).unwrap();
            let words: Vec<&str> = text.split(' ').collect();
            assert_eq!((words[0], words.len()), ("read_memory", 4), "{text}");
            let from = u32::from_str_radix(words[1].trim_start_matches("0x"), 16).unwrap();
            let (bytes, count): (u32, u32) = (words[2].parse::<u32>().unwrap() / 8, words[3].parse().unwrap());
            let mem = bus.lock().unwrap().clone();
            let word = |k: u32| (0..bytes).fold(0u32, |v, b| v | u32::from(mem[&(from + k * bytes + b)]) << (8 * b));
            let said = (0..count).map(|k| format!("{:#x}", word(k))).collect::<Vec<_>>().join(" ");
            let _ = s.write_all(format!("{said}\x1a").as_bytes());
        }
    });
    at
}

#[test]
fn row_42_values_are_read_while_the_core_runs_and_is_not_stopped() {
    let Some((p, mut c)) = board("dbg42run") else { return };
    // Each test of its own chip: the bus belongs to one of them.
    let ask = |c: &mut Chip, script: &str| {
        let bus = Arc::new(Mutex::new(c.mem.clone()));
        c.bus = Some(bus.clone());
        let port = tcl(bus);
        debug(&p, c, &["--memory", &port], script)
    };
    let (code, out, after) = ask(&mut c, "live count 1; print count");
    assert_eq!(code, 0, "{out}");
    let seen: Vec<i64> = out.lines().filter_map(|l| l.split_once(" s  count = ")?.1.parse().ok()).collect();
    // It counts up by two, and by much more between two looks. One stop, at the end, for all of them.
    assert!(seen.len() >= 4 && seen[0] == 0 && seen.windows(2).all(|w| w[1] > w[0] && w[1] % 2 == 0), "{out}");
    let end: i64 = out.lines().find_map(|l| l.strip_prefix("count = ")?.parse().ok()).unwrap();
    assert!(end >= *seen.last().unwrap() && out.contains("looks while the core ran") && !out.contains("halts the core"), "{out}");
    assert_eq!(after.halts, 1, "{out}");
    // Without the second port the core is stopped for each look: that is what the first way costs.
    let (_, out, after) = debug(&p, &Chip { bus: None, ..c.clone() }, &[], "live count 1");
    assert!(after.halts > 1 && out.contains("halts the core for a moment"), "{out}");
    // A breakpoint still stops it. A struct is read as it lies in the memory.
    let (code, out, after) = ask(&mut c, "live spot 1; break a.c:14; live count 5; print count");
    assert_eq!(code, 0, "{out}");
    follows(&out, &["spot = {x = 3, y = -4}", "Breakpoint: tick, a.c:14"]);
    assert_eq!(after.halts, 1, "only at the end of the first live: {out}");
    // The port of another chip is found before anything runs.
    let mut other = c.mem.clone();
    other.iter_mut().filter(|x| *x.0 >= 0x2000_0000).for_each(|x| *x.1 ^= 0x55);
    let port = tcl(Arc::new(Mutex::new(other)));
    let (code, out, after) = debug(&p, &c, &["--memory", &port], "live count 1");
    assert!(code == 5 && out.contains("it is of another core or chip") && after.r[15] == c.entry, "{out}");
}

#[test]
fn row_43_the_calls_that_led_here_and_a_frame_of_them() {
    let Some((p, c)) = board("dbg43") else { return };
    let (code, out, _) = debug(&p, &c, &[], "break add; run; run; where; print a; frame 1; print by; frame 2; print loops; frame 0; print b");
    assert_eq!(code, 0, "{out}");
    // The second time: count is 2, and main has gone round once.
    follows(&out, &["#0 add, a.c:8 at 0x0800", "#1 tick, a.c:13 at 0x0800", "#2 main, a.c:20 at 0x0800", "#3 Reset_Handler, a.c:24 at 0x0800", "a = 2", "#1 tick, a.c:13", "by = 2", "#2 main, a.c:20", "loops = 1", "#0 add, a.c:8", "b = 2"]);
    assert!(!out.contains("#4") && !out.contains("The list ends"), "{out}");
    let (code, out, _) = debug(&p, &c, &[], "frame 9");
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("there is no frame 9, only 1"), "{out}");
}

#[test]
fn row_49_two_cores_are_debugged_at_once() {
    let Some((p, c)) = board("dbg49") else { return };
    let (second, chip) = c.clone().serve();
    let more = format!("m4=a.elf@{second}");
    let (code, out, _) = debug(&p, &c, &["--core", &more], "break a.c:14; m4: set count = 100; all: run; print count; m4: where; m4: break add; m4: run; all: print spot.x");
    let m4 = chip.join().unwrap();
    assert_eq!(code, 0, "{out}");
    follows(&out, &["[main] a.elf stands at Reset_Handler", "[m4] a.elf stands at Reset_Handler", "[m4] count = 100", "[main] Breakpoint: tick, a.c:14", "[m4] Stopped with the others: ", "[main] count = 2", "[m4] #0 ", "[m4] Breakpoint: add, a.c:8", "[main] spot.x = 3", "[m4] spot.x = 3"]);
    assert!(m4.points.is_empty() && m4.r[15] != c.entry, "the second core ran too");
    assert_eq!(debug(&p, &c, &[], "m7: run").0, 2, "a core that is not there");
}

#[test]
fn row_50_the_debugger_is_scripted_and_acts_on_halt_reset_and_download() {
    let Some((p, c)) = board("dbg50") else { return };
    p.put("t.dbg", "# what is done each time\non halt print count\non reset set count = 50\non download print spot.x\n\ndownload a.elf\nbreak a.c:14\nrun\nrun\nreset\nrun\nexpect count = 52\n");
    let (server, chip) = c.clone().serve();
    let (code, out) = p.cli(&["chip-debug", "a.elf", "--server", &server, "--script", "t.dbg", "--yes"]);
    let after = chip.join().unwrap();
    assert_eq!(code, 0, "{out}");
    follows(&out, &["Download a.elf: ", "spot.x = 3", "Breakpoint: tick, a.c:14", "count = 2\n", "Breakpoint: tick, a.c:14", "count = 4\n", "Reset: Reset_Handler", "count = 50\n", "Breakpoint: tick, a.c:14", "count = 52\n", "PASS count = 52"]);
    assert_eq!(after.erased, 1024);
    // Without a yes nothing is written, and nothing before it is done either.
    let (code, out, after) = debug(&p, &c, &[], "run 1; download a.elf");
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("add --yes") && after.erased == 0 && after.r[15] == c.entry, "{out}");
    assert_eq!(debug(&p, &c, &[], "on fire run").0, 2);
}

/// A program of its own, and a chip that stands at the first instruction of one of its functions.
fn small(name: &str, code: &str, level: &str, function: &str) -> Option<(Project, Chip)> {
    if !chip::tools() {
        return None;
    }
    let p = Project::new(name, &[("a.c", code), ("a.ld", chip::LINK)]);
    chip::run("arm-none-eabi-gcc", &["-mcpu=cortex-m0", "-mthumb", "-g", level, "-ffreestanding", "-nostdlib", "-Wl,--build-id=none", "-T", "a.ld", "a.c", "-o", "a.elf"], &p.root);
    let mut c = chip::loaded(&p.root);
    c.r[15] = chip::address(&p.root, function);
    Some((p, c))
}

/// add(1, 2) at its first instruction. The arguments are in r0 and r1, and the stack below, where they are going to be, holds 0.
#[test]
fn a_variable_without_a_place_yet_is_no_pass_and_no_fail() {
    let Some((p, c)) = board("dbgearly") else { return };
    let mut early = Chip { entry: chip::address(&p.root, "add"), ..c.clone() };
    early.reset();
    (early.r[0], early.r[1]) = (1, 2);
    let judged = |out: &str| out.contains("PASS") || out.contains("FAIL");
    for cmd in ["expect b = 0", "expect b = 2", "expect sum = 0", "print b", "set b = 5", "watch b", "live b 1"] {
        let (code, out, after) = debug(&p, &early, &[], &format!("{cmd}; registers"));
        assert_eq!(code, 5, "{cmd}: {out}");
        assert!(out.contains(&format!("Not checked: {cmd}: it has no value yet")) && !judged(&out) && !out.contains("r0 "), "{cmd}: {out}");
        assert!(after.mem == early.mem && after.r == early.r, "{cmd}: nothing was written");
    }
    let (code, out, _) = debug(&p, &early, &[], "locals");
    assert_eq!(code, 0, "{out}");
    assert!(["a", "b", "sum"].iter().all(|n| out.contains(&format!("{n} = (it has no value yet"))), "{out}");
    // A variable with an address of its own is there, and the arguments are one step further on.
    let (code, out, _) = debug(&p, &early, &[], "expect count = 0; step; expect a = 1; expect b = 2");
    assert_eq!(code, 0, "{out}");
    follows(&out, &["PASS count = 0", "Stopped: add, a.c:8", "PASS a = 1", "PASS b = 2"]);
    // The same behind a hook. Line 7 is the { of add, so its breakpoint is at the first instruction.
    let (code, out, _) = debug(&p, &early, &[], "on reset expect b = 0; reset; registers");
    assert!(code == 5 && out.contains("on reset expect b = 0: it has no value yet") && !judged(&out) && !out.contains("r0 "), "{code} {out}");
    for cmd in ["expect b = 0", "print b", "set b = 5"] {
        let (code, out, _) = debug(&p, &c, &[], &format!("on halt {cmd}; break a.c:7; run; registers"));
        assert!(code == 5 && out.contains(&format!("on halt {cmd}: it has no value yet")) && !judged(&out) && !out.contains("r0 "), "{code} {out}");
    }
}

/// At the first instruction of a function some values are there already: a fifth argument, which the caller put on the stack, and
/// an argument that stays in its register. A variable with a register of its own has nothing in it yet.
#[test]
fn a_value_that_is_there_at_the_first_instruction_is_not_refused() {
    let five = "int five(int a, int b, int c, int d, int e)\n{\n    register int held asm(\"r5\") = a;\n    return held + b + c + d + e;\n}\nvolatile int sum;\nvoid Reset_Handler(void)\n{\n    for (;;) sum = five(1, 2, 3, 4, 5);\n}\n";
    let Some((p, mut c)) = small("dbgfive", five, "-O0", "five") else { return };
    c.r[13] = 0x2000_0f00;
    c.put(0x2000_0f00, &[5, 0, 0, 0]);
    let (code, out, _) = debug(&p, &c, &[], "expect e = 5");
    assert!(code == 0 && out.contains("PASS e = 5"), "{code} {out}");
    let (code, out, _) = debug(&p, &c, &[], "expect held = 0");
    assert!(code == 5 && out.contains("it has no value yet") && !out.contains("PASS"), "{code} {out}");
    // The body of add is one instruction, which writes the sum over a: from there on nobody knows a.
    let add = "volatile int count;\n__attribute__((noinline, noclone)) int add(int a, int b)\n{\n    return a + b;\n}\nvoid Reset_Handler(void)\n{\n    for (;;) count = add(count, count);\n}\n";
    let Some((p, mut c)) = small("dbgregs", add, "-Os", "add") else { return };
    (c.r[0], c.r[1]) = (1, 2);
    let (code, out, _) = debug(&p, &c, &[], "expect a = 1; expect b = 2");
    assert_eq!(code, 0, "{out}");
    follows(&out, &["PASS a = 1", "PASS b = 2"]);
    let (code, out, _) = debug(&p, &c, &[], "instruction; expect a = 1");
    assert!(code == 5 && out.contains("Not checked: expect a = 1: ") && !out.contains("PASS") && !out.contains("FAIL"), "{code} {out}");
}

/// Compiles `src/init.c` in boot and in app, with the names of both folders cut off for the ELF, and links them with `more`.
fn twins(p: &Project, more: &[&str]) {
    let flags = ["-mcpu=cortex-m0", "-mthumb", "-g", "-O0", "-ffreestanding", "-nostdlib"];
    for folder in ["boot", "app"] {
        let at = p.root.join(folder);
        let map = format!("-fdebug-prefix-map={}=.", at.display());
        chip::run("arm-none-eabi-gcc", &[&flags[..], &[map.as_str(), "-c", "src/init.c", "-o", "init.o"]].concat(), &at);
    }
    chip::run("arm-none-eabi-gcc", &[&flags[..], &["-Wl,--build-id=none", "-T", "a.ld", "boot/init.o", "app/init.o", "-o", "a.elf"], more].concat(), &p.root);
}

/// The beginning of the doubt about a file that two parts of the program name alike.
const DOUBT: &str = "Note: More than one part of the program was compiled from";

/// Two folders with a `src/init.c` each, and their names cut off for the ELF. The doubt is said with the first line that is shown,
/// and at the terminal right behind it.
#[test]
fn a_line_that_can_be_one_of_another_file_is_said_with_the_line() {
    if !chip::tools() {
        return;
    }
    let boot = "void app(void);\nvoid Reset_Handler(void)\n{\n    app();\n}\n";
    let app = "volatile int count = 1;\nvoid app(void)\n{\n    count = 2;\n    for (;;) {\n        count = count + 1;\n    }\n}\n";
    let p = Project::new("dbgtwins", &[("boot/src/init.c", boot), ("app/src/init.c", app), ("a.ld", chip::LINK)]);
    twins(&p, &[]);
    let c = chip::loaded(&p.root);
    for script in ["registers", "where", "frame 0", "reset"] {
        let (code, out, _) = debug(&p, &c, &[], script);
        assert!(code == 0 && out.contains(DOUBT), "{script}: {code} {out}");
    }
    let (server, chip) = c.serve();
    let mut k = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["chip-debug", "a.elf", "--server", server.as_str()]).current_dir(&p.root).env("XDG_CONFIG_HOME", p.base.join("config")).env("APPDATA", p.base.join("config")).env("HOME", &p.base).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    k.stdin.take().unwrap().write_all(b"break app\nregisters\n").unwrap();
    let out = String::from_utf8_lossy(&k.wait_with_output().unwrap().stdout).into_owned();
    chip.join().unwrap();
    follows(&out, &["stands at Reset_Handler", DOUBT, "Breakpoint app: ", "r0 "]);
    assert_eq!(out.matches(DOUBT).count(), 1, "{out}");
}

/// The core stands in a file that only one part of the program has, so the first line has no doubt. `where`, `frame` and `reset`
/// each come to a line of `init.c`, and each has to say it by itself.
#[test]
fn each_command_that_shows_a_doubtful_line_says_so() {
    if !chip::tools() {
        return;
    }
    let boot = "void leaf(void);\nvoid app(void);\nvoid Reset_Handler(void)\n{\n    leaf();\n    app();\n}\n";
    let app = "volatile int count = 1;\nvoid app(void)\n{\n    for (;;) count = count + 1;\n}\n";
    let p = Project::new("dbgleaf", &[("boot/src/init.c", boot), ("app/src/init.c", app), ("leaf.c", "void leaf(void)\n{\n}\n"), ("a.ld", chip::LINK)]);
    twins(&p, &["leaf.c"]);
    let mut c = chip::loaded(&p.root);
    // At the first instruction of leaf, which Reset_Handler has called: its first BL is that call, and lr is the address behind it.
    let half = |at: u32| u32::from(c.mem[&at]) | u32::from(c.mem[&(at + 1)]) << 8;
    let call = (c.entry..).step_by(2).find(|at| half(*at) >> 11 == 0b11110).unwrap();
    (c.r[7], c.r[13], c.r[14], c.r[15]) = (0x2000_0f00, 0x2000_0f00, call + 5, chip::address(&p.root, "leaf"));
    let (code, out, _) = debug(&p, &c, &[], "frame 0; registers");
    assert!(code == 0 && out.contains("#0 leaf, leaf.c:") && !out.contains("Note: "), "{code} {out}");
    for (script, line) in [("where", "#1 Reset_Handler, init.c:5"), ("frame 1", "#1 Reset_Handler, init.c:5"), ("reset", "Reset: Reset_Handler, init.c:")] {
        let (code, out, _) = debug(&p, &c, &[], script);
        assert_eq!((code, out.matches(DOUBT).count()), (0, 1), "{script}: {out}");
        follows(&out, &["a.elf stands at leaf, leaf.c:", line, DOUBT]);
    }
}

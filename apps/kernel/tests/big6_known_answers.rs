//! More answers of Kernel held against a second way to the same number, and changes that must or must not matter.
//!
//! - Tasks: a processor that is stepped through time, one tick after the other, from the moment at which all tasks are released
//!   together. Kernel solves an equation instead. And two worked examples of Burns and Wellings, "Real-Time Systems and
//!   Programming Languages", the chapter on scheduling, response time analysis: process sets C and D.
//! - Coverage: a table of what each test run reached, counted cell by cell.
//! - Loop timing and interrupt latency: traces that are made from known times.
//! - Crash: the bits of SFSR by their place in Arm DDI 0553 (Armv8-M), and those of EXC_RETURN as CMSIS names them in
//!   core_cm33.h.
//! - Stack: whether a ring of calls is reached, by following the calls from each function until nothing new is found.
//! - Size: the sections as `size -A` printed them (*.sections), for a map of LLVM lld, which names no memories.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use kernel::crash::bits::{self, Arch};
use kernel::crash::look;
use kernel::crash::read::read;
use kernel::stack_budget::{self, Graph};
use kernel::{budget, coverage, irq_latency, limits, loop_timing, size, tasks};
use serde_json::Value;

/// A folder of the test's own.
struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Place {
        let d = std::env::temp_dir().join(format!("kernel-big6-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Place(d)
    }

    fn bytes(&self, name: &str, bytes: &[u8]) -> String {
        let p = self.0.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, bytes).unwrap();
        p.display().to_string()
    }

    fn put(&self, name: &str, text: &str) -> String {
        self.bytes(name, text.as_bytes())
    }

    fn at(&self, name: &str) -> String {
        self.0.join(name).display().to_string()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn windows(text: &str) -> String {
    text.replace('\n', "\r\n")
}

/// Numbers that look like chance and are the same on every computer (a linear congruential generator).
struct Chance(u64);

impl Chance {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n
    }
}

/// The rows of an answer in JSON, as what was checked, the answer and its number. And the exit code.
fn rows((out, err, code): (String, String, i32)) -> (Vec<(String, String, Option<f64>)>, i32) {
    let all: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    let list = all["rows"].as_array().unwrap();
    (list.iter().map(|r| (r["what"].as_str().unwrap().to_string(), r["answer"].as_str().unwrap().to_string(), r["value"].as_f64())).collect(), code)
}

/// The answer and the number of the one row with this name.
fn row<'a>(all: &'a [(String, String, Option<f64>)], what: &str) -> (&'a str, Option<f64>) {
    let r = all.iter().find(|r| r.0 == what).unwrap_or_else(|| panic!("no row {what}: {all:?}"));
    (r.1.as_str(), r.2)
}

// ---- tasks ---------------------------------------------------------------------------------------------------------

/// Run time and period of tasks in ticks, the most urgent first. The tick at which the first run of task `i` ends when all are
/// released at 0, or None when it has not ended at its next release.
fn first_end(set: &[(u64, u64)], i: usize) -> Option<u64> {
    let mut left = vec![0u64; i + 1];
    for now in 0..set[i].1 {
        for (l, (run, period)) in left.iter_mut().zip(set) {
            if now % *period == 0 {
                *l += *run;
            }
        }
        let first = left.iter().position(|l| *l > 0).unwrap();
        left[first] -= 1;
        if first == i && left[i] == 0 {
            return Some(now + 1);
        }
    }
    None
}

#[test]
fn a_processor_stepped_through_time_ends_each_task_when_the_answer_says() {
    let p = Place::new("tasks-steps");
    let (mut fits, mut late) = (0, 0);
    for seed in 1..=40 {
        let mut chance = Chance(seed);
        let set: Vec<(u64, u64)> = (0..4).map(|_| {
            let period = 8 + chance.below(53);
            (2 + chance.below(period / 3), period)
        }).collect();
        let ends: Vec<Option<u64>> = (0..set.len()).map(|i| first_end(&set, i)).collect();
        let higher = chance.below(2) == 0;
        let turn = chance.below(4) as usize;
        // A tick is 100 us, and each time is written in another unit.
        let mut time = |ticks: u64| match chance.below(3) {
            0 => format!("{} us", ticks * 100),
            1 => format!("{}.{} ms", ticks / 10, ticks % 10),
            _ => format!("{} ns", ticks * 100_000),
        };
        let mut says = |less: u64| {
            let mut lines: Vec<String> = vec![];
            for (i, (run, period)) in set.iter().enumerate() {
                let deadline = ends[i].map_or(String::new(), |r| format!(" deadline {}", time(r - less)));
                let priority = if higher { 40 - 7 * i } else { 3 + 7 * i };
                lines.push(format!("task t{i} period {} run {}{deadline} priority {priority}\n", time(*period), time(*run)));
            }
            lines.rotate_left(turn);
            let order = if higher { "higher" } else { "lower" };
            rows(tasks::cli(&args(&[&p.put("tasks.txt", &format!("priority {order}-number-wins\n{}end\n", lines.concat())), "--json"])))
        };
        let (at, code) = says(0);
        let (under, _) = says(1);
        for (i, end) in ends.iter().enumerate() {
            let name = format!("Task t{i}");
            match end {
                Some(r) => {
                    assert_eq!(row(&at, &name), ("PASS", Some((r * 100_000_000) as f64)), "seed {seed}, {set:?}: exactly at the deadline");
                    assert_eq!(row(&under, &name).0, "FAIL", "seed {seed}, {set:?}, t{i}: one tick over");
                }
                None => assert_eq!(row(&at, &name).0, "FAIL", "seed {seed}, {set:?}, t{i}: not done at its next release"),
            }
        }
        let good = ends.iter().all(Option::is_some);
        assert_eq!(code, if good { 0 } else { 3 }, "seed {seed}, {set:?}");
        *(if good { &mut fits } else { &mut late }) += 1;
    }
    assert!(fits >= 5 && late >= 5, "{fits} sets that fit and {late} that do not");
}

const SET_D: &str = "priority higher-number-wins\ntask a period 7 ms run 3 ms priority 3\ntask b period 12 ms run 3 ms priority 2\ntask c period 20 ms run 5 ms priority 1\nend\n";

/// Process set D has the response times 3, 6 and 20, and process set C (a load of exactly 100 %) has 80, 15 and 5.
#[test]
fn the_worked_examples_of_burns_and_wellings_come_out() {
    let p = Place::new("tasks-book");
    let says = |text: &str| tasks::cli(&args(&[&p.put("tasks.txt", text), "--json"]));
    let ms = |v: f64| ("PASS", Some(v * 1e9));
    let others = [
        SET_D.to_string(),
        windows(SET_D),
        // The lower number wins, the last task stands first, and the times are in other units.
        "priority lower-number-wins\ntask c priority 9 run 5000 us period 0.02 s\ntask b priority 5 run 3000000 ns period 12000 us\ntask a priority 1 run 3ms period 7ms\nend\n".to_string(),
    ];
    for text in &others {
        let (all, code) = rows(says(text));
        assert_eq!((row(&all, "Task a"), row(&all, "Task b"), row(&all, "Task c"), code), (ms(3.), ms(6.), ms(20.), 0), "{text}");
    }
    let (all, code) = rows(says("priority higher-number-wins\ntask a period 80 ms run 40 ms priority 1\ntask b period 40 ms run 10 ms priority 2\ntask c period 20 ms run 5 ms priority 3\nend\n"));
    assert_eq!((row(&all, "Task a"), row(&all, "Task b"), row(&all, "Task c"), code), (ms(80.), ms(15.), ms(5.), 0));

    // Task c ends exactly at its deadline, so one nanosecond more anywhere is too much.
    for (from, to) in [("run 5 ms", "run 5.000001 ms"), ("period 7 ms run 3 ms", "period 7 ms run 3.000001 ms"), ("run 5 ms", "run 5 ms deadline 19.999999 ms"), ("run 5 ms", "run 5 ms blocking 1 ns")] {
        let text = SET_D.replace(from, to);
        assert_ne!(text, SET_D);
        assert_eq!(says(&text).2, 3, "{to}");
    }
    // A file that is cut anywhere.
    for n in 0..SET_D.len() - 1 {
        assert_eq!(says(&SET_D[..n]).2, 2, "cut after {n} bytes");
    }
}

/// H and L share a lock that does not pass on a priority. H has to wait for L, so a run of H is moved back, and then two runs
/// of H lie closer together than its period. M, between the two, is held up by both of them.
#[test]
fn a_task_between_two_users_of_a_lock_without_inheritance_does_not_pass_too_early() {
    // In ms. L is released at 0 and has the lock for all of its 4 ms. H is released at 1 and at 11, runs 3 and needs the lock
    // for the first of them. M is released at 4 and runs 5.
    let (mut h, mut m, mut l, mut now, released) = (0, 0, 4, 0, 4);
    let end = loop {
        if now == 1 || now == 11 {
            h += 3;
        }
        if now == released {
            m = 5;
        }
        // H is the most urgent, but it cannot begin while L has the lock.
        if h > 0 && l == 0 {
            h -= 1;
        } else if m > 0 {
            m -= 1;
            if m == 0 {
                break now + 1;
            }
        } else if l > 0 {
            l -= 1;
        }
        now += 1;
    };
    assert_eq!(end - released, 11);
    // So M can take 11 ms, and its deadline is after 10 ms.
    let p = Place::new("tasks-lock");
    let text = "priority higher-number-wins\ntask H period 10 ms run 3 ms priority 3\ntask M period 20 ms run 5 ms deadline 10 ms priority 2\ntask L period 50 ms run 4 ms priority 1\nlock m inheritance no: H 1 ms, L 4 ms\nend\n";
    let (all, code) = rows(tasks::cli(&args(&[&p.put("tasks.txt", text), "--json"])));
    assert_ne!(code, 0);
    assert_ne!(row(&all, "Task H").0, "PASS", "{all:?}");
    assert_ne!(row(&all, "Task M").0, "PASS", "M can take 11 ms and has 10 ms: {all:?}");
    // With a deadline after 11 ms it ends exactly there.
    let (all, _) = rows(tasks::cli(&args(&[&p.put("tasks.txt", &text.replace("deadline 10 ms", "deadline 11 ms")), "--json"])));
    assert_eq!(row(&all, "Task M"), ("PASS", Some(11e9)));
    // Here S = 6 + 6 + 3 x 1 = 15 is over the period 11 of M, and its second run can take 11 ms, not 15 - 6 = 9.
    let text = "priority higher-number-wins\ntask H period 5 ms run 1 ms priority 2\ntask M period 11 ms run 6 ms deadline 10 ms priority 2\ntask L period 100 ms run 6 ms priority 1\nlock m inheritance no: H 1 ms, L 6 ms\nend\n";
    let (all, _) = rows(tasks::cli(&args(&[&p.put("tasks.txt", text), "--json"])));
    assert_ne!(row(&all, "Task M").0, "PASS", "{all:?}");
}

/// Notepad and Windows PowerShell put a mark (U+FEFF) before the first letter of a UTF-8 file. The size budget, the stack budget
/// and the file of `limits` are read with it.
#[test]
fn a_task_file_that_begins_with_the_mark_of_utf_8_is_read() {
    let p = Place::new("tasks-mark");
    let (_, err, code) = tasks::cli(&args(&[&p.put("tasks.txt", &format!("\u{feff}{SET_D}"))]));
    assert_eq!((code, err.as_str()), (0, ""));
}

// ---- coverage ------------------------------------------------------------------------------------------------------

const KINDS: [&str; 3] = ["lines", "branches", "functions"];
/// How many lines, branches and functions each of the two files has.
const MANY: [usize; 3] = [30, 20, 8];

/// One record of an lcov file, from the hits of each line, branch and function.
fn record(file: usize, hits: &[Vec<u64>; 3]) -> String {
    let mut t = format!("SF:src/{}.c\n", ["a", "b"][file]);
    for (k, h) in hits[2].iter().enumerate() {
        t += &format!("FN:{},fn{k}\nFNDA:{h},fn{k}\n", 10 * k + 1);
    }
    for (k, h) in hits[1].iter().enumerate() {
        t += &format!("BRDA:{},0,{},{}\n", k / 2 + 1, k % 2, if *h == 0 { "-".to_string() } else { h.to_string() });
    }
    for (k, h) in hits[0].iter().enumerate() {
        t += &format!("DA:{},{h}\n", k + 1);
    }
    for (name, kind) in [("FN", 2), ("BR", 1), ("L", 0)] {
        t += &format!("{name}F:{}\n{name}H:{}\n", hits[kind].len(), hits[kind].iter().filter(|h| **h > 0).count());
    }
    t + "end_of_record\n"
}

#[test]
fn what_any_test_run_reached_is_counted_once_and_a_limit_holds_to_a_thousandth() {
    let p = Place::new("coverage");
    let mut chance = Chance(5);
    // Of each kind the first is never reached, and the second one always.
    let mut hits = |n: usize| (0..n).map(|k| match k { 0 => 0, 1 => 1, _ if chance.below(100) < 70 => 0, _ => 1 + chance.below(9) }).collect::<Vec<u64>>();
    let runs: Vec<[[Vec<u64>; 3]; 2]> = (0..3).map(|_| [MANY.map(&mut hits), MANY.map(&mut hits)]).collect();
    let records: Vec<String> = runs.iter().flat_map(|r| [record(0, &r[0]), record(1, &r[1])]).collect();
    // Reached by any of the runs, cell by cell.
    let reached = |file: usize, kind: usize| (0..MANY[kind]).filter(|k| runs.iter().any(|r| r[file][kind][*k] > 0)).count();
    let mut shares: Vec<(String, usize, usize)> = vec![];
    for (kind, name) in KINDS.iter().enumerate() {
        let (a, b) = (reached(0, kind), reached(1, kind));
        assert!(a > 1 && b > 1, "more than one is reached");
        shares.push((format!("src/a.c {name}"), a, MANY[kind]));
        shares.push((format!("src/b.c {name}"), b, MANY[kind]));
        shares.push((format!("* {name}"), a + b, 2 * MANY[kind]));
    }
    // The share in thousandths of a percent, cut down. One thousandth more is over it.
    let rules = |more: Option<usize>| -> String {
        shares.iter().enumerate().map(|(i, (what, hit, of))| {
            let milli = hit * 100_000 / of + usize::from(more == Some(i));
            format!("{what} >= {}.{:03} %\n", milli / 1000, milli % 1000)
        }).collect()
    };
    let says = |info: &str, rules: &str| coverage::cli(&args(&[&p.put("cov.info", info), "--limits", &p.put("coverage.txt", rules), "--json"]));
    let back = records.iter().rev().cloned().collect::<String>();
    for info in [records.concat(), windows(&records.concat()), back] {
        let (all, code) = rows(says(&info, &rules(None)));
        assert_eq!((all.len(), code), (shares.len(), 0), "{all:?}");
    }
    for i in 0..shares.len() {
        let (all, code) = rows(says(&records.concat(), &rules(Some(i))));
        assert_eq!(code, 3);
        for (k, r) in all.iter().enumerate() {
            assert_eq!(r.1, if k == i { "FAIL" } else { "PASS" }, "limit {i}: {r:?}");
        }
    }

    // A lost line, and a file that is cut at any place in its last record.
    let easy = "* lines >= 1 %\n";
    let whole = records.concat();
    assert_eq!(says(&whole, easy).2, 0);
    let at = whole.find("\nDA:7,").unwrap() + 1;
    let line = whole[at..].find('\n').unwrap() + 1;
    assert_eq!(says(&(whole[..at].to_string() + &whole[at + line..]), easy).2, 2, "a line is lost");
    let last = whole.len() - records[5].len();
    for n in (last + 1..whole.len() - 1).step_by(5) {
        assert_eq!(says(&whole[..n], easy).2, 2, "cut after {n} bytes");
    }
}

/// See `a_task_file_that_begins_with_the_mark_of_utf_8_is_read`: the same for the limits and for the tracefile.
#[test]
fn coverage_files_that_begin_with_the_mark_of_utf_8_are_read() {
    let p = Place::new("coverage-mark");
    let (info, rules) = ("SF:src/a.c\nDA:1,1\nDA:2,1\nLF:2\nLH:2\nend_of_record\n", "* lines >= 80 %\n");
    let marked = |t: &str| format!("\u{feff}{t}");
    let code = |info: &str, rules: &str| coverage::cli(&args(&[&p.put("cov.info", info), "--limits", &p.put("coverage.txt", rules)])).2;
    assert_eq!(code(info, rules), 0);
    assert_eq!((code(info, &marked(rules)), code(&marked(info), rules)), (0, 0), "the limits with the mark, and the tracefile with it");
}

// ---- timing --------------------------------------------------------------------------------------------------------

/// Nanoseconds in another unit, exactly.
fn in_unit(ns: u64, unit: &str) -> String {
    match unit {
        "ms" => format!("{}.{:06}", ns / 1_000_000, ns % 1_000_000),
        "us" => format!("{}.{:03}", ns / 1000, ns % 1000),
        _ => ns.to_string(),
    }
}

#[test]
fn the_worst_run_and_the_jitter_of_a_loop_are_those_it_was_made_with() {
    let p = Place::new("loop");
    let mut chance = Chance(9);
    // Start and end in ns. A start is up to 40 us late, and a run takes 100 to 300 us of its 1 ms.
    let runs: Vec<(u64, u64)> = (0..60).map(|i| {
        let start = 5_000_000 + 1_000_000 * i + chance.below(40_001);
        (start, start + 100_000 + chance.below(200_001))
    }).collect();
    let worst = runs.iter().map(|r| r.1 - r.0).max().unwrap();
    let jitter = runs.windows(2).map(|w| (w[1].0 - w[0].0).abs_diff(1_000_000)).max().unwrap();
    assert!(jitter > 1);
    let table = |head: &str, unit: &str| runs.iter().fold(format!("{head}\n"), |t, r| t + &format!("{},{}\n", in_unit(r.0, unit), in_unit(r.1, unit)));
    let code = |text: &str, run: u64, change: u64| loop_timing::cli(&args(&[&p.put("trace.csv", text), "--period", "1 ms", "--max-run", &format!("{run} ns"), "--max-jitter", &format!("{change} ns")])).2;

    let us = table("start_us,end_us", "us");
    let turned = runs.iter().fold("core,end [ns],start [ns]\n".to_string(), |t, r| t + &format!("0,{},{}\n", r.1, r.0));
    for text in [&us, &windows(&us), &table("start (ms),end (ms)", "ms"), &turned] {
        assert_eq!(code(text, worst, jitter), 0, "exactly at both limits: {}", text.lines().next().unwrap());
        assert_eq!((code(text, worst - 1, jitter), code(text, worst, jitter - 1)), (3, 3), "one nanosecond over: {}", text.lines().next().unwrap());
    }

    // With room to spare, what is wrong in one place must still be seen. The changes are in the row of run 30.
    let change = |to: &str| {
        let mut lines: Vec<&str> = us.lines().collect();
        lines[31] = to;
        lines.join("\n") + "\n"
    };
    let (start, end) = (in_unit(runs[30].0, "us"), in_unit(runs[30].1, "us"));
    assert_eq!(code(&us, 400_000, 100_000), 0);
    for (what, text, want) in [
        ("a run is not in the trace", change(""), 3),
        ("a run has no end", change(&format!("{start},")), 3),
        ("a run is too long", change(&format!("{start},{}", in_unit(runs[30].0 + 400_001, "us"))), 3),
        ("a run has no start", change(&format!(",{end}")), 2),
        ("a word stands for a number", change(&format!("{start},nan")), 2),
        ("a comma stands for the point", change(&format!("{},{}", start.replace('.', ","), end.replace('.', ","))), 2),
        ("no unit", table("start,end", "us"), 2),
        ("the last line is cut", us[..us.len() - 2].to_string(), 2),
    ] {
        assert_eq!(code(&text, 400_000, 100_000), want, "{what}");
    }
}

/// An event each millisecond, and the pin of the handler as many nanoseconds later as `late` says. The rows are only changes.
fn capture(late: &[u64], lost: Option<usize>) -> String {
    let mut t = "time_ns,irq,pin\n0,0,0\n".to_string();
    for (i, after) in late.iter().enumerate() {
        let at = 1_000_000 * (i as u64 + 1);
        t += &format!("{at},1,0\n");
        if lost != Some(i) {
            t += &format!("{},1,1\n", at + after);
        }
        t += &format!("{},0,0\n", at + 100_000);
    }
    t
}

/// An edge is known to one sample. A time between two edges is off by up to one, and the difference of two times by up to two.
#[test]
fn an_interrupt_latency_passes_and_fails_a_sample_away_from_its_limit() {
    let p = Place::new("latency");
    let mut chance = Chance(3);
    let late: Vec<u64> = (0..120).map(|_| 2000 + chance.below(900)).collect();
    // In picoseconds, with a sample of 10 ns.
    let (worst, best, sample) = (1000 * late.iter().max().unwrap(), 1000 * late.iter().min().unwrap(), 10_000);
    let jitter = worst - best;
    assert!(jitter > 2 * sample);
    let says = |text: &str, max: u64, change: u64| rows(irq_latency::cli(&args(&[&p.put("irq.csv", text), "--event", "irq:rise", "--response", "pin", "--sample", "10 ns", "--max", &format!("{max} ps"), "--max-jitter", &format!("{change} ps"), "--json"])));
    let good = capture(&late, None);
    let wide = 1_000_000_000;
    for (max, want) in [(worst + sample, "PASS"), (worst + sample - 1, "Not checked"), (worst, "Not checked"), (worst - sample + 1, "Not checked"), (worst - sample, "FAIL")] {
        assert_eq!(row(&says(&good, max, wide).0, "Longest latency").0, want, "{max} ps for {worst} ps");
    }
    for (max, want) in [(jitter + 2 * sample, "PASS"), (jitter + 2 * sample - 1, "Not checked"), (jitter - 2 * sample + 1, "Not checked"), (jitter - 2 * sample, "FAIL")] {
        assert_eq!(row(&says(&good, wide, max).0, "Jitter").0, want, "{max} ps for {jitter} ps");
    }
    assert_eq!(says(&good, worst + sample, jitter + 2 * sample).1, 0);
    assert_eq!(says(&windows(&good), worst + sample, jitter + 2 * sample).1, 0);

    // One event that was not answered, one answer that came late, and fewer than 100 events.
    assert_eq!(says(&capture(&late, Some(60)), wide, wide).1, 3);
    let mut slow = late.clone();
    slow[60] = 5000;
    assert_eq!(says(&capture(&slow, None), 4_000_000, wide).1, 3);
    assert_eq!((says(&capture(&late[..100], None), wide, wide).1, says(&capture(&late[..99], None), wide, wide).1), (0, 5));
}

// ---- crash, Armv8-M ------------------------------------------------------------------------------------------------

/// Arm DDI 0553, the description of SFSR.
const SFSR: [&str; 8] = ["INVEP", "INVIS", "INVER", "AUVIOL", "INVTRAN", "LSPERR", "SFARVALID", "LSERR"];

#[test]
fn every_value_of_the_secure_fault_register_is_read_by_the_place_of_its_bits() {
    for v in 1u32..=0xff {
        let on = |bit: u32| v >> bit & 1 == 1;
        let want: BTreeSet<&str> = (0..8).filter(|b| on(*b)).map(|b| SFSR[b as usize]).collect();
        let a = look(&read(&format!("SFSR 0x{v:08x}\nSFAR 0x30000010\n")), None, Some(Arch::V8Main), &[]);
        assert_eq!(a.bits.iter().map(|b| b.name).collect::<BTreeSet<_>>(), want, "{v:#x}");
        // SFAR has the address of an attribution unit violation, and counts only with SFARVALID.
        let sure = a.addresses.iter().find(|f| f.name == "SFAR").unwrap().sure;
        if !on(6) {
            assert_eq!(sure, Some(false), "{v:#x}");
        } else if on(3) {
            assert_eq!(sure, Some(true), "{v:#x}");
        } else if !on(5) {
            assert_ne!(sure, Some(true), "{v:#x}");
        }
    }
}

/// core_cm33.h: EXC_RETURN_S 0x40, DCRS 0x20, FTYPE 0x10, MODE 0x08, SPSEL 0x04 and ES 0x01, below ones.
#[test]
fn every_exc_return_of_a_cortex_m33_says_the_stack_the_mode_and_the_frame() {
    let mut seen = 0;
    for low in (0u32..0x80).filter(|v| v & 2 == 0) {
        let on = |bit: u32| low & bit != 0;
        // A handler always runs on the main stack.
        if !on(0x08) && on(0x04) {
            continue;
        }
        let v = 0xffff_ff80 | low;
        let t = bits::exc_return(v, Some(Arch::V8Main)).unwrap();
        assert_eq!((t.contains("from thread mode"), t.contains("from handler mode")), (on(0x08), !on(0x08)), "{v:#x}: {t}");
        assert_eq!((t.contains("(PSP)"), t.contains("(MSP)")), (on(0x04), !on(0x04)), "{v:#x}: {t}");
        assert_eq!(t.contains("floating-point"), !on(0x10), "{v:#x}: {t}");
        assert_eq!((t.contains("the secure stack"), t.contains("the non-secure stack")), (on(0x40), !on(0x40)), "{v:#x}: {t}");
        seen += 1;
    }
    assert_eq!(seen, 48);
    // What the ports of FreeRTOS for the Cortex-M33 start a task with, on the non-secure and on the secure side.
    for (v, side) in [(0xffff_ffbc, "the non-secure stack"), (0xffff_fffd, "the secure stack")] {
        let t = bits::exc_return(v, Some(Arch::V8Main)).unwrap();
        assert!(t.contains("from thread mode") && t.contains("(PSP)") && !t.contains("floating-point") && t.contains(side), "{t}");
    }
}

// ---- stack ---------------------------------------------------------------------------------------------------------

/// Every function that `from` gets to by one call or more.
fn called(calls: &[(usize, usize)], from: usize) -> BTreeSet<usize> {
    let (mut found, mut open) = (BTreeSet::new(), vec![from]);
    while let Some(f) = open.pop() {
        open.extend(calls.iter().filter(|c| c.0 == f && found.insert(c.1)).map(|c| c.1));
    }
    found
}

#[test]
fn a_ring_of_calls_matters_only_where_the_task_gets_to_it() {
    const N: usize = 7;
    let (mut rings, mut none) = (0, 0);
    for seed in 1..=60 {
        let mut chance = Chance(seed);
        let frames: Vec<u64> = (0..N).map(|_| 8 * (1 + chance.below(20))).collect();
        let calls: Vec<(usize, usize)> = (0..N * N).map(|i| (i / N, i % N)).filter(|_| chance.below(100) < 14).collect();
        let nodes: String = frames.iter().enumerate().map(|(i, n)| format!("node: {{ title: \"f{i}\" label: \"f{i}\\nu.c:1:1\\n{n} bytes (static)\" }}\n")).collect();
        let edges: String = calls.iter().map(|(a, b)| format!("edge: {{ sourcename: \"f{a}\" targetname: \"f{b}\" }}\n")).collect();
        let mut g = Graph::default();
        g.add(&(edges + &nodes));
        let word = |limit: String| stack_budget::check(&stack_budget::parse(&format!("task a entry f0 limit {limit}")).unwrap(), Some(&g))[0].word();

        let mut below = called(&calls, 0);
        below.insert(0);
        if below.iter().any(|f| called(&calls, *f).contains(f)) {
            rings += 1;
            assert_eq!(word("1000000 kB".into()), "Not checked", "seed {seed}: {calls:?}");
            assert_eq!(word(format!("{} B", frames[0] - 1)), "FAIL", "seed {seed}: f0 alone is over");
            continue;
        }
        none += 1;
        // The need of a function is its frame and the largest need below it. After N rounds each chain without a ring is in it.
        let mut need = frames.clone();
        for _ in 0..N {
            need = (0..N).map(|f| frames[f] + calls.iter().filter(|c| c.0 == f).map(|c| need[c.1]).max().unwrap_or(0)).collect();
        }
        assert_eq!((word(format!("{} B", need[0])), word(format!("{} B", need[0] - 1))), ("PASS", "FAIL"), "seed {seed}: {calls:?}");
    }
    assert!(rings >= 10 && none >= 10, "{rings} with a ring and {none} without");
}

// ---- size ----------------------------------------------------------------------------------------------------------

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data").join(name)
}

/// The sizes of these sections added up, as `size -A` printed them.
fn sections(file: &str, names: &[&str]) -> i64 {
    let text = std::fs::read_to_string(data(file)).unwrap();
    names.iter().map(|n| {
        let line = text.lines().find(|l| l.split_whitespace().next() == Some(*n)).unwrap();
        line.split_whitespace().nth(1).unwrap().parse::<i64>().unwrap()
    }).sum()
}

#[test]
fn a_build_of_lld_is_held_by_the_sums_of_its_sections() {
    let build = |v: &str| size::read_files(&data(&format!("lld-arm-{v}.elf")), Some(&data(&format!("lld-arm-{v}.map"))), None, "").unwrap();
    let (before, now) = (build("v1"), build("v2"));
    let code = |now: &size::Size, before: Option<&size::Size>, line: String| budget::report(&budget::check(&budget::parse(&line).unwrap(), now, before)).exit_code();
    // Code, constants and the first values of .fast and .data are in the flash. The RAM has .fast and .data too.
    let (flash, ram) = ([".boot", ".text", ".rodata", ".fast", ".data"], [".fast", ".data", ".bss", ".stack"]);
    let (f1, r1) = (sections("lld-arm-v1.sections", &flash), sections("lld-arm-v1.sections", &ram));
    let (f2, r2) = (sections("lld-arm-v2.sections", &flash), sections("lld-arm-v2.sections", &ram));

    // No gap in the RAM: in lld-arm-v1.map .bss begins where .data ends, at 0x20000028, and .stack where .bss ends, at 0x200000f4.
    assert_eq!((code(&before, None, format!("RAM used <= {r1} B")), code(&before, None, format!("RAM used <= {} B", r1 - 1))), (0, 3));
    // .rodata ends at 0x080001c5, and .fast is stored at 0x080001c8. A limit between the sum and the sum with these 3 bytes is
    // not decided, as this map names no memories.
    let gap = 0x0800_01c8 - 0x0800_01c5;
    for (limit, want) in [(f1 + gap, 0), (f1 + gap - 1, 5), (f1, 5), (f1 - 1, 3)] {
        assert_eq!(code(&before, None, format!("FLASH used <= {limit} B")), want, "FLASH used <= {limit} B");
    }
    for line in ["RAM used <= 99 %", "FLASH free >= 1 B", "CCM used <= 1 MiB"] {
        assert_eq!(code(&before, None, line.into()), 5, "{line}");
    }

    // The flash got smaller, and the RAM larger.
    assert!(f2 < f1 && r2 > r1);
    for (name, grown) in [("FLASH", f2 - f1), ("RAM", r2 - r1)] {
        let line = |most: i64| format!("grow {name} <= {most} B");
        assert_eq!((code(&now, Some(&before), line(grown)), code(&now, Some(&before), line(grown - 1))), (0, 3), "{name} {grown}");
        assert_eq!(code(&now, None, line(1_000_000)), 5, "{name} without a build before");
    }
}

/// As the linker of IAR and that of Arm (armclang, Keil) write it, cut down to a few lines. Neither is read, and it is said.
#[test]
fn a_map_of_iar_or_armclang_gives_no_answer() {
    let p = Place::new("other-maps");
    let iar = "###############################################################################\n#\n# IAR ELF Linker V9.40.1.364/W64 for ARM\n#\n###############################################################################\n\n*******************************************************************************\n*** PLACEMENT SUMMARY\n***\n\n\"A0\":  place at address 0x800'0000 { ro section .intvec };\n\"P1\":  place in [from 0x800'0000 to 0x800'ffff] { ro };\n\n  Section            Kind         Address    Size  Object\n  -------            ----         -------    ----  ------\n  .intvec            ro code   0x800'0000     0x8  startup.o [1]\n  .text              ro code   0x800'0008   0x18d  main.o [1]\n";
    let arm = "Component: Arm Compiler for Embedded 6.21 Tool: armlink [5ec1fa00]\n\n==============================================================================\n\nMemory Map of the image\n\n  Image Entry point : 0x08000009\n\n  Load Region LR_IROM1 (Base: 0x08000000, Size: 0x000001f8, Max: 0x00010000, ABSOLUTE)\n\n    Execution Region ER_IROM1 (Exec base: 0x08000000, Load base: 0x08000000, Size: 0x000001d0, Max: 0x00010000, ABSOLUTE)\n\n    Exec Addr    Load Addr    Size         Type   Attr      Idx    E Section Name        Object\n\n    0x08000000   0x08000000   0x00000008   Data   RO            3    RESET               startup.o\n    0x08000008   0x08000008   0x0000018d   Code   RO           11    .text               main.o\n";
    let elf = data("gnu-i386-v1.elf").display().to_string();
    let rules = p.put("size-budget.txt", "FLASH used <= 480 KiB\nRAM used <= 90 %\n");
    for (who, map) in [("IAR", iar), ("Keil", arm)] {
        for text in [map.to_string(), windows(map)] {
            let (out, err, code) = budget::cli(&args(&[&elf, "--map", &p.put("fw.map", &text), "--budget", &rules]));
            assert_eq!((out.as_str(), code), ("", 2), "{who}: {err}");
            assert!(err.contains(who), "{err}");
        }
    }
}

// ---- UTF-16 --------------------------------------------------------------------------------------------------------

/// The text in UTF-16, with or without the mark at its beginning.
fn wide(text: &str, big: bool, mark: bool) -> Vec<u8> {
    let units = mark.then_some(0xfeffu16).into_iter().chain(text.encode_utf16());
    units.flat_map(|u| if big { u.to_be_bytes() } else { u.to_le_bytes() }).collect()
}

/// `>` in Windows PowerShell writes UTF-16. Each file here is good and passes, and none may pass when one of them is in UTF-16
/// and is not read.
#[test]
fn a_file_in_utf_16_is_never_a_pass() {
    type Go = fn(&Place) -> i32;
    let map = std::fs::read_to_string(data("gnu-i386-v1.map")).unwrap();
    let cases: [(&str, Vec<(&str, &str)>, Go); 6] = [
        ("tasks", vec![("tasks.txt", SET_D)], |p| tasks::cli(&[p.at("tasks.txt")]).2),
        ("coverage", vec![("cov.info", "SF:src/a.c\nDA:1,1\nend_of_record\n"), ("coverage.txt", "* lines >= 80 %\n")], |p| coverage::cli(&args(&[&p.at("cov.info"), "--limits", &p.at("coverage.txt")])).2),
        ("loop", vec![("trace.csv", "start_us,end_us\n0,210\n1000,1190\n2002,2200\n")], |p| loop_timing::cli(&args(&[&p.at("trace.csv"), "--period", "1ms", "--max-jitter", "2us"])).2),
        ("limits", vec![("limits.txt", "speed boot <= 1.2 s\n"), ("runs.csv", "name,value,unit\nboot,1.1,s\nboot,1150,ms\n")], |p| limits::cli(&args(&[&p.at("limits.txt"), "--measurements", &p.at("runs.csv")])).2),
        ("stack", vec![("ci/u.ci", "graph: { title: \"u.c\"\nnode: { title: \"run\" label: \"run\\nu.c:1:1\\n24 bytes (static)\" }\n}\n"), ("stack-budget.txt", "task a entry run limit 24 B\n")], |p| stack_budget::cli(&args(&["--ci", &p.at("ci"), "--budget", &p.at("stack-budget.txt")])).2),
        ("size", vec![("fw.map", map.as_str()), ("size-budget.txt", "FLASH used <= 507 B\nRAM free >= 6848 B\n")], |p| budget::cli(&args(&[&data("gnu-i386-v1.elf").display().to_string(), "--map", &p.at("fw.map"), "--budget", &p.at("size-budget.txt")])).2),
    ];
    for (what, files, go) in &cases {
        let p = Place::new(&format!("wide-{what}"));
        for (name, text) in files {
            p.put(name, text);
        }
        assert_eq!(go(&p), 0, "{what} in UTF-8");
        for (name, text) in files {
            for (big, mark) in [(false, true), (true, true), (false, false), (true, false)] {
                p.bytes(name, &wide(text, big, mark));
                assert_ne!(go(&p), 0, "{what}: {name} in UTF-16, high byte first {big}, with its mark {mark}");
            }
            p.put(name, text);
        }
    }
}

//! Row 68, interrupt latency and jitter from a capture, and row 61, a fault that comes only now and then. The captures are
//! written here, with times that were chosen by hand: 100 events, 100 us apart, each answered after 2 us but the one at
//! 5.7 ms, which takes 5 us. So the longest is 5 us, the jitter 3 us and the mean (99 x 2 + 5) / 100 = 2.03 us.
#![cfg(unix)]

#[path = "jobs_c/common.rs"]
mod common;
use common::Project;

fn capture(late: &str, skip: Option<usize>) -> String {
    let mut t = String::from("time (us),irq,pin\n");
    for n in 0..100 {
        let at = 100 * n;
        let after = if n == 57 { late } else { "2" };
        let up = after.parse::<f64>().unwrap() + at as f64;
        t += &format!("{at},0,0\n{},1,0\n", at as f64 + 0.0);
        if skip != Some(n) {
            t += &format!("{up},1,1\n{},0,0\n", at + 20);
        } else {
            t += &format!("{},0,0\n", at + 20);
        }
    }
    t + "10000,0,0\n"
}

#[test]
fn row_68_interrupt_latency_and_jitter_from_a_capture() {
    let p = Project::new("latency", &[("a.csv", &capture("5", None)), ("lost.csv", &capture("5", Some(9)))]);
    let go = |file: &str, more: &[&str]| p.cli(&[&["irq-latency", file, "--event", "irq:rise", "--response", "pin"][..], more].concat());
    let (code, out) = go("a.csv", &["--sample", "100ns", "--max", "5.2us", "--max-jitter", "3.2us"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("shortest 2 us, mean 2.03 us, longest 5 us (the event at 5.7 ms)") && out.contains("Jitter: 3 us") && out.contains("100 of 100 events"), "{out}");
    // Over a limit by more than a sample fails, each limit by itself.
    let (code, out) = go("a.csv", &["--sample", "100ns", "--max", "4us", "--max-jitter", "4us"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("FAIL        Longest latency: 5 us, at most 4 us") && out.contains("PASS        Jitter"), "{out}");
    let (code, out) = go("a.csv", &["--sample", "100ns", "--max", "6us", "--max-jitter", "2us"]);
    assert!(code == 3 && out.contains("FAIL        Jitter"), "{out}");
    // One sample decides, the sample time is not known, too few events, no limit: none of them is a pass.
    for more in [&["--sample", "100ns", "--max", "5us", "--max-jitter", "4us"][..], &["--max", "9us", "--max-jitter", "9us"], &["--sample", "100ns", "--max", "9us", "--max-jitter", "9us", "--events", "101"], &["--sample", "100ns", "--max", "9us"]] {
        let (code, out) = go("a.csv", more);
        assert_eq!(code, 5, "{more:?}: {out}");
    }
    // An event that was not answered before the next one.
    let (code, out) = go("lost.csv", &["--sample", "100ns", "--max", "9us", "--max-jitter", "9us"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("99 of 100 events") && out.contains("the events at 900 us"), "{out}");
    // Samples at an even step tell their own time: edges at 3 and 5 ms.
    p.put("even.csv", "time_ms,irq,pin\n0,1,1\n1,1,1\n2,1,1\n3,0,1\n4,0,1\n5,0,0\n6,0,0\n");
    let args = |file: &'static str| ["irq-latency", file, "--event", "irq:fall", "--response", "pin:fall", "--max", "3ms", "--max-jitter", "2ms", "--events", "1"];
    // One event has no jitter, also when one is enough for the latency.
    let (code, out) = p.cli(&args("even.csv"));
    assert!(code == 5 && out.contains("PASS        Longest latency") && out.contains("Not checked Jitter"), "{out}");
    p.put("two.csv", "time_ms,irq,pin\n0,1,1\n1,1,1\n2,1,1\n3,0,1\n4,0,1\n5,0,0\n6,0,0\n7,1,1\n8,1,1\n9,0,1\n10,0,1\n11,0,0\n12,0,0\n");
    let (code, out) = p.cli(&args("two.csv"));
    assert!(code == 0 && out.contains("Sample time: 1 ms") && out.contains("longest 2 ms"), "{out}");
    // A finer sample time that is typed does not make these rows finer: 2 ms can be 3 ms.
    let (code, out) = p.cli(&["irq-latency", "even.csv", "--event", "irq:fall", "--response", "pin:fall", "--sample", "1ns", "--max", "2.5ms", "--max-jitter", "2ms", "--events", "1"]);
    assert!(code == 5 && out.contains("Sample time: 1 ms"), "{out}");
    // One sample a microsecond, an event every 20 us and its answer 2 us behind it. Without the samples from 30 to 49 us an
    // event is not seen, and a pass would speak of it.
    let rows = |hole: bool| (0..200).filter(|t| !hole || !(30..50).contains(t)).fold("time_us,irq,pin\n".to_string(), |a, t| a + &format!("{t},{},{}\n", u8::from(t % 20 >= 5 && t % 20 < 15), u8::from(t % 20 >= 7 && t % 20 < 15)));
    for (hole, want) in [(false, 0), (true, 5)] {
        p.put("clocked.csv", &rows(hole));
        let (code, out) = p.cli(&["irq-latency", "clocked.csv", "--event", "irq:rise", "--response", "pin", "--sample", "1us", "--max", "5us", "--max-jitter", "3us", "--events", "5"]);
        assert_eq!(code, want, "{out}");
        assert!(!hole || out.contains("no sample from 29.0 µs to 50.0 µs") && !out.contains("PASS"), "{out}");
    }
    assert_eq!(p.cli(&["irq-latency", "even.csv", "--event", "irq:rise", "--response", "pin"]).0, 2, "no such edge");
    assert_eq!(p.cli(&["irq-latency", "even.csv", "--event", "irq", "--response", "irq"]).0, 2);
}

#[test]
fn row_61_a_fault_that_comes_now_and_then_is_brought_back() {
    // It fails for the seeds 3, 10 and 17: those that leave 3 when they are divided by 7.
    let p = Project::new("soak", &[("t.sh", "echo \"seed $SEED\"\ntest $((SEED % 7)) -ne 3 || { echo 'queue is full'; exit 4; }\n")]);
    let args = ["soak", "--runs", "20", "--seed-env", "SEED", "--keep", "logs", "--", "sh", "t.sh"];
    assert_eq!(p.cli(&args).0, 2, "not trusted");
    assert!(!p.root.join("logs").exists());
    p.trust();
    let (code, out) = p.cli(&args);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("20 runs in") && out.contains(", 3 failed\n") && out.contains("15.00 % of the runs"), "{out}");
    assert!(out.contains("run 3 with seed 3: ") && out.contains("run 10 with seed 10: ") && out.contains("run 17 with seed 17: ") && out.contains("  | queue is full\n"), "{out}");
    assert!(out.contains("Reproduced: with SEED=3 it failed 10 of 10 times more"), "{out}");
    assert_eq!(p.read("logs/run-10.log"), "seed 10\nqueue is full\n");
    assert_eq!(std::fs::read_dir(p.root.join("logs")).unwrap().count(), 3);
    assert_eq!(p.cli(&args).0, 2, "the kept logs are not written over");
    // That seed alone, before the repair and behind it. Without a failure nothing is said to be gone.
    let seed = ["soak", "--runs", "5", "--seed-env", "SEED", "--seed", "3", "--", "sh", "t.sh"];
    let (code, out) = p.cli(&seed);
    assert!(code == 3 && out.contains(", 5 failed"), "{out}");
    p.put("t.sh", "exit 0\n");
    let (code, out) = p.cli(&seed);
    assert!(code == 5 && out.contains("does not say that it is gone"), "{out}");
    // One seed is not all of them, however often it runs.
    let (code, out) = p.cli(&["soak", "--runs", "299", "--max-rate", "1%", "--seed-env", "SEED", "--seed", "3", "--", "sh", "t.sh"]);
    assert!(code == 5 && out.contains("the same seed") && !out.contains("PASS"), "{out}");
    // 299 runs without a failure are the fewest for 1 %.
    let (code, out) = p.cli(&["soak", "--runs", "298", "--max-rate", "1%", "--", "sh", "t.sh"]);
    assert!(code == 5 && out.contains("it takes 299 runs"), "{out}");
    let (code, out) = p.cli(&["soak", "--runs", "299", "--max-rate", "1%", "--", "sh", "t.sh"]);
    assert!(code == 0 && out.contains("PASS"), "{out}");
    // It fails once and never again: the seed does not decide it, and that is said.
    p.put("t.sh", "test -e seen || { touch seen; exit 1; }\n");
    let (code, out) = p.cli(&["soak", "--runs", "3", "--seed-env", "SEED", "--", "sh", "t.sh"]);
    assert!(code == 3 && out.contains("Not reproduced: with SEED=1"), "{out}");
    // A run that hangs is ended, with what it started; and a text can be the failure.
    p.put("t.sh", "sleep 60 & wait\n");
    let began = std::time::Instant::now();
    let (code, out) = p.cli(&["soak", "--runs", "1", "--time-limit", "1", "--", "sh", "t.sh"]);
    assert!(code == 3 && out.contains("it hung: more than 1 s") && began.elapsed().as_secs() < 30, "{out}");
    p.put("t.sh", "echo HardFault\n");
    let (code, out) = p.cli(&["soak", "--runs", "9", "--failures", "2", "--fail-text", "HardFault", "--", "sh", "t.sh"]);
    assert!(code == 3 && out.contains("2 runs in") && out.contains("it printed \"HardFault\""), "{out}");
}

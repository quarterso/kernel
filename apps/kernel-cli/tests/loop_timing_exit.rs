//! `kernel-cli loop-timing` as a program. Hand sums (made up trace, times in microseconds, period 1 ms = 1000 us):
//! starts 0, 1000, 2002, 3000 and ends 210, 1190, 2200, 3300 give run times 210, 190, 198, 300 (worst 300 at line 5, 700 us
//! to spare of the period) and start-to-start times 1000, 1002, 998, so the jitter is 2 us (the largest |d - 1000|).
//! A trace with starts 0, 1000, 3000 has one interval of 2000 us: 2 periods, so one run is missing.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const GOOD: &str = "start_us,end_us\n0,210\n1000,1190\n2002,2200\n3000,3300\n";

fn file(tag: &str, text: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("kernel-cli-loop-{}-{}-{tag}.csv", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, text).unwrap();
    p
}

fn lt(tag: &str, text: &str, args: &[&str]) -> (Option<i32>, String, String) {
    let p = file(tag, text);
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("loop-timing").arg(&p).args(args).output().unwrap();
    let _ = std::fs::remove_file(&p);
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_hand_sums_hold_and_the_edges_pass_and_fail() {
    let (code, out, err) = lt("a", GOOD, &["--period", "1ms", "--max-jitter", "2us", "--max-run", "300us"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("300 us, line 5") && out.contains("700 us to spare of the period 1 ms"), "{out}");
    assert!(out.contains("Jitter of the start: 2 us") && out.contains("0 ps to spare of 2 us"), "{out}");
    assert!(out.contains("0 ps to spare of 300 us") && out.contains("All 6 checks PASS."), "{out}");
    // One nanosecond under the jitter and one microsecond under the longest run fail, by that much.
    let (code, out, _) = lt("b", GOOD, &["--period", "1ms", "--max-jitter", "1999ns", "--max-run", "299us"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("1 ns over 1.999 us") && out.contains("1 us over 299 us"), "{out}");
    // A run as long as the period passes; one picosecond longer fails.
    let (code, out, _) = lt("c", "start_us,end_us\n0,1000\n1000,1500\n", &["--period", "1ms", "--max-jitter", "1us"]);
    assert_eq!(code, Some(0), "{out}");
    let (code, out, _) = lt("d", "start_us,end_us\n0,1000.000001\n1000,1500\n", &["--period", "1ms", "--max-jitter", "1us"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("1 ps over the period 1 ms"), "{out}");
}

#[test]
fn a_gap_an_overlap_and_an_unfinished_run_are_seen_and_said() {
    let (code, out, _) = lt("gap", "start_us,end_us\n0,100\n1000,1100\n3000,3100\n", &["--period", "1ms", "--max-jitter", "5us"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("1 gap, about 1 runs; the first before line 4, 2 ms long"), "{out}");
    assert!(out.contains("the trace alone cannot tell"), "{out}");
    assert!(out.contains("PASS        Jitter of the start: 0 ps"), "a gap is left out of the jitter: {out}");
    let (code, out, _) = lt("over", "start_us,end_us\n0,1200\n1000,1100\n2000,2100\n", &["--period", "1ms", "--max-jitter", "5us"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("Overlapping runs: 1, the first at line 3") && out.contains("FAIL        Worst run time against the period: 1.2 ms"), "{out}");
    let (code, out, _) = lt("open", "start_us,end_us\n0,100\n1000,1100\n2000,\n", &["--period", "1ms", "--max-jitter", "5us"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("Runs not finished: 1, the first at line 4"), "{out}");
    // An unfinished run that has run longer than the period by the end of the trace fails on its run time, as "at least".
    let (code, out, _) = lt("long", "start_us,end_us\n0,\n1000,1100\n", &["--period", "1ms"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("at least 1.1 ms, line 2") && out.contains("100 us over the period 1 ms"), "{out}");
}

#[test]
fn what_is_not_given_is_not_checked_never_passed() {
    // No jitter limit: shown, not checked.
    let (code, out, _) = lt("nolim", GOOD, &["--period", "1ms"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked") && out.contains("No --max-jitter was given. It is 2 us"), "{out}");
    // One row has no interval at all.
    let (code, out, _) = lt("one", "start_us,end_us\n0,100\n", &["--period", "1ms", "--max-jitter", "1us"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("no interval to measure"), "{out}");
}

#[test]
fn the_unit_comes_from_the_heading_or_the_option_and_is_never_guessed() {
    let ms = "start (ms),end (ms)\n0,0.21\n1,1.19\n2.002,2.2\n";
    let (code, out, _) = lt("ms", ms, &["--period", "1ms", "--max-jitter", "2us"]);
    assert_eq!(code, Some(0), "{out}");
    let (code, out, _) = lt("opt", "start,end\n0,210\n1000,1190\n", &["--unit", "us", "--period", "1ms", "--max-jitter", "1us"]);
    assert_eq!(code, Some(0), "{out}");
    let (code, _, err) = lt("none", "start,end\n0,210\n1000,1190\n", &["--period", "1ms"]);
    assert_eq!(code, Some(2));
    assert!(err.contains("unit of the trace is not named"), "{err}");
    let (code, _, err) = lt("clash", GOOD, &["--unit", "ms", "--period", "1ms"]);
    assert_eq!(code, Some(2));
    assert!(err.contains("headings say us and --unit says ms"), "{err}");
}

#[test]
fn bad_input_is_refused_with_its_line() {
    let ok = ["--period", "1ms", "--max-jitter", "1us"];
    for (text, args, want) in [
        ("", &ok[..], "is empty"),
        ("start_us,end_us\n", &ok[..], "no rows"),
        ("start_us,end_us\n0,100\n1000,1100", &ok[..], "no line end"),
        ("start_us,end_us\n0,NaN\n", &ok[..], "line 2"),
        ("start_us,end_us\n0,abc\n", &ok[..], "line 2"),
        ("start_us,end_us\n-5,100\n", &ok[..], "negative"),
        ("start_us,end_us\n0,100\n1000,1100\n900,1000\n", &ok[..], "line 4"),
        ("start_us,end_us\n0,100\n0,100\n", &ok[..], "line 3"),
        ("start_us,end_us\n0,100\n1000,900\n", &ok[..], "ends before it starts"),
        ("start_us,end_us\n0,1,5\n", &ok[..], "3 cells"),
        ("start_us,end_us\n0,1.5e400\n", &ok[..], "line 2"),
        ("start_us,end_us\n0,0.0000001\n", &ok[..], "finer digits"),
        ("start_us,end_ms\n0,1\n", &ok[..], "do not name the same unit"),
        ("start_us,start_us\n0,1\n", &ok[..], "there twice"),
        ("when,end_us\n0,1\n", &ok[..], "no column for the start"),
        (GOOD, &["--period", "1"][..], "no unit"),
        (GOOD, &["--period", "0ms"][..], "not above zero"),
        (GOOD, &["--period", "1ms", "--nope"][..], "not an option"),
        (GOOD, &["--period", "1ms", "--max-jitter", "x"][..], "--max-jitter"),
        (GOOD, &[][..], "--period is needed"),
    ] {
        let (code, out, err) = lt("bad", text, args);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{text:?} {args:?}: {err}");
        assert!(err.contains(want), "{text:?} {args:?}: wanted {want:?}, got {err}");
    }
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["loop-timing", "/no/such/file.csv", "--period", "1ms"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn json_has_the_answers() {
    let (code, out, _) = lt("json", GOOD, &["--period", "1ms", "--max-jitter", "2us", "--json"]);
    assert_eq!(code, Some(0), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["exit"], 0);
    assert_eq!(v["rows"][0]["answer"], "PASS");
    assert_eq!(v["rows"][0]["value"], 300_000_000.0);
}

/// The run of line 4 starts at 2000 us, where the trace ends: it is seen for 0 us. The 100 us of the other two are no worst case.
#[test]
fn the_worst_run_is_not_known_while_a_run_has_no_end() {
    let limits = ["--period", "1ms", "--max-jitter", "5us", "--max-run", "150us"];
    let (code, out, _) = lt("noend", "start_us,end_us\n0,100\n1000,1100\n2000,\n", &limits);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("Not checked Worst run time against the period") && out.contains("Not checked Worst run time against --max-run"), "{out}");
    assert!(!out.contains("PASS        Worst run time"), "{out}");
    let (code, out, _) = lt("end", "start_us,end_us\n0,100\n1000,1100\n2000,2100\n", &limits);
    assert_eq!(code, Some(0), "{out}");
}

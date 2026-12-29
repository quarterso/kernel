//! `kernel-cli battery ... --states` as a program: where the charge goes. The trace of battery_exit.rs (time 0, 2, 2.5, 3, 10 s;
//! current 1, 1, 21, 1, 1 mA; 20 mA s in all) with `tx` from 2 s to 3 s and `idle` the rest. By hand: tx is 5.5 + 5.5 = 11 mA s,
//! 11/20 = 55 % of the charge, 1 s, and 11 x 3 V = 33 mJ; idle is 2 + 7 = 9 mA s, 45 %, 9 s, 27 mJ. Idle adds 9 / 10 s = 0.9 mA
//! to the average of 2 mA.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const T1: &str = "time (s),current (mA)\n0,1\n2,1\n2.5,21\n3,1\n10,1\n";
const RANGES: &str = "state,start (s),end (s)\nidle,0,2\ntx,2,3\nidle,3,10\n";

fn file(tag: &str, text: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("kernel-cli-states-{}-{}-{tag}.csv", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, text).unwrap();
    p
}

fn states(trace: &str, ranges: Option<&str>, args: &[&str]) -> (Option<i32>, String, String) {
    let t = file("trace", trace);
    let r = ranges.map(|r| file("ranges", r));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kernel-cli"));
    cmd.arg("battery").arg(&t);
    if let Some(r) = &r {
        cmd.arg("--states").arg(r);
    }
    let out = cmd.args(args).output().unwrap();
    let _ = std::fs::remove_file(&t);
    if let Some(r) = r {
        let _ = std::fs::remove_file(r);
    }
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_states_come_biggest_first_with_charge_share_time_and_energy() {
    let (code, out, err) = states(T1, Some(RANGES), &["--voltage", "3V"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    let (tx, idle) = (out.find("state tx").expect("tx"), out.find("state idle").expect("idle"));
    assert!(tx < idle, "the biggest first: {out}");
    assert!(out.contains("state tx: 55 % of the charge; 11 mA s (0.00305556 mAh); 1 s in the state, 33 mJ"), "{out}");
    assert!(out.contains("state idle: 45 % of the charge; 9 mA s (0.0025 mAh); 9 s in the state, 27 mJ"), "{out}");
    // Without a voltage there is no energy, and that is said.
    let (code, out, _) = states(T1, Some(RANGES), &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(!out.contains(" mJ") && out.contains("no --voltage"), "{out}");
}

#[test]
fn a_state_column_gives_the_same_numbers() {
    let col = "time (s),current (mA),state\n0,1,idle\n2,1,tx\n2.5,21,tx\n3,1,idle\n10,1,idle\n";
    let (code, out, err) = states(col, None, &["--state-col", "state", "--voltage", "3V"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("state tx: 55 % of the charge; 11 mA s") && out.contains("state idle: 45 % of the charge; 9 mA s"), "{out}");
}

#[test]
fn limits_pass_at_the_edge_fail_just_past_it_and_unknown_states_are_not_checked() {
    let (code, out, _) = states(T1, Some(RANGES), &["--limit", "tx <= 55%", "--limit", "idle <= 0.9mA"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        State tx, share of the charge: 55 %. 0 % to spare of 55 %") && out.contains("State idle, current added: 0.9 mA"), "{out}");
    let (code, out, _) = states(T1, Some(RANGES), &["--limit", "idle <= 900uA", "--limit", "tx <= 54.9%"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        State tx, share of the charge: 55 %. 0.1 % over 54.9 %") && out.contains("PASS        State idle, current added"), "{out}");
    let (code, out, _) = states(T1, Some(RANGES), &["--limit", "idle <= 899uA"]);
    assert_eq!(code, Some(3), "{out}");
    let (code, out, _) = states(T1, Some(RANGES), &["--limit", "sleep <= 10%"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked") && out.contains("This trace has no state sleep (it has tx, idle)") && !out.contains("PASS"), "{out}");
}

#[test]
fn time_no_range_covers_is_shown_and_not_dropped() {
    let (code, out, _) = states(T1, Some("state,start (s),end (s)\ntx,2,3\n"), &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("state (no state): 45 % of the charge; 9 mA s (0.0025 mAh); 9 s in the state"), "{out}");
    // Two ranges of one state add up; ranges given in another order and another unit read the same.
    let (code, out, _) = states(T1, Some("state,start (ms),end (ms)\nidle,3000,10000\ntx,2000,3000\nidle,0,2000\n"), &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("state idle: 45 % of the charge; 9 mA s"), "{out}");
}

#[test]
fn bad_states_are_refused() {
    let cases: Vec<(&str, Vec<&str>, &str)> = vec![
        ("state,start (s),end (s)\na,0,5\nb,4,6\n", vec![], "line 3: this range starts before the range of line 2 ends"),
        ("state,start (s),end (s)\na,0,11\n", vec![], "not inside the trace"),
        ("state,start (s),end (s)\na,-1,5\n", vec![], "not inside the trace"),
        ("state,start (s),end (s)\na,5,5\n", vec![], "ends at or before its start"),
        ("state,start (s),end (s)\na,6,5\n", vec![], "ends at or before its start"),
        ("state,start,end\na,0,5\n", vec![], "time unit is not named"),
        ("state,start (s),end (ms)\na,0,5\n", vec![], "do not name the same unit"),
        ("state,start (s),end (s)\na,0,x\n", vec![], "line 2"),
        ("state,start (s),end (s)\n,0,5\n", vec![], "the state is empty"),
        ("state,start (s),end (s)\n", vec![], "no rows"),
        ("state,start (s),end (s)\na,0,5", vec![], "no line end"),
        ("state,start (s),end (s)\na,0,5\n", vec!["--limit", "a < 5%"], "write it as NAME <= 30%"),
        ("state,start (s),end (s)\na,0,5\n", vec!["--limit", "a <= 5"], "not %, A, mA, uA or nA"),
        ("state,start (s),end (s)\na,0,5\n", vec!["--limit", "a <= -5%"], "below zero"),
        ("state,start (s),end (s)\na,0,5\n", vec!["--limit", "a <= 5%", "--limit", "a <= 6%"], "has a limit of this kind already"),
        ("state,start (s),end (s)\na,0,5\n", vec!["--limit", " <= 5%"], "write it as"),
        ("state,start (s),end (s)\na,0,5\n", vec!["--voltage", "3"], "needs a unit"),
        ("state,start (s),end (s)\na,0,5\n", vec!["--voltage", "0V"], "not above zero"),
    ];
    for (ranges, args, want) in cases {
        let (code, out, err) = states(T1, Some(ranges), &args);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{ranges:?} {args:?}: {err}");
        assert!(err.contains(want), "{ranges:?} {args:?}: wanted {want:?}, got {err}");
    }
    let col = "time (s),current (mA),state\n0,1,a\n10,1,a\n";
    let (code, _, err) = states(col, Some("state,start (s),end (s)\na,0,5\n"), &["--state-col", "state"]);
    assert_eq!((code, err.contains("two ways")), (Some(2), true), "{err}");
    // A state column that is empty in a row, or missing; and limits and a voltage with no states.
    let (code, _, err) = states("time (s),current (mA),state\n0,1,\n10,1,a\n", None, &["--state-col", "state"]);
    assert_eq!((code, err.contains("the state is empty")), (Some(2), true), "{err}");
    let (code, _, err) = states(T1, None, &["--state-col", "state"]);
    assert_eq!((code, err.contains("there is no column state")), (Some(2), true), "{err}");
    let (code, _, err) = states(T1, None, &["--limit", "a <= 5%"]);
    assert_eq!((code, err.contains("nothing is asked for") || err.contains("for the states")), (Some(2), true), "{err}");
}

/// With 2 s of samples missing nobody knows the whole charge, so neither a share nor a current added is judged.
#[test]
fn a_trace_with_missing_samples_leaves_every_limit_open() {
    let trace = |hole: bool| (0..=1000).filter(|i| !hole || !(401..600).contains(i)).fold("time (s),current (mA)\n".to_string(), |a, i| a + &format!("{:.2},2\n", f64::from(i) / 100.0));
    let limits = ["--limit", "tx <= 11%", "--limit", "idle <= 2mA"];
    let (code, out, _) = states(&trace(false), Some(RANGES), &limits);
    assert_eq!(code, Some(0), "{out}");
    let (code, out, _) = states(&trace(true), Some(RANGES), &limits);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("no sample from 4 s to 6 s") && !out.contains("PASS"), "{out}");
}

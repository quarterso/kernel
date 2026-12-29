//! `kernel-cli battery` as a program, on a made-up trace, with hand sums worked a second way (python on paper):
//! time 0, 2, 2.5, 3, 10 s and current 1, 1, 21, 1, 1 mA. Trapezoids: [0,2] 1 x 2 = 2; [2,2.5] (1+21)/2 x 0.5 = 5.5;
//! [2.5,3] 5.5; [3,10] 1 x 7 = 7; total 20 mA s in 10 s: 2 mA on average. 100 mAh at 80 % is 80 mAh usable: 40 h exactly.
//! With 1.5 %/year self discharge: 100 x 0.015 / 8766 = 0.000171116 mA, total 2.000171116 mA, 80 / that = 39.99658 h.
//! A cycle of 4 s: two whole cycles, [0,8]: 2 + 5.5 + 5.5 + 5 = 18 mA s in 8 s = 2.25 mA, 80 / 2.25 = 35.5556 h.
//! A ramp 0 mA at 0 s to 4 mA at 4 s, cycle 3 s: the current at 3 s is read on the line, 3 mA: 3 x 3 / 2 = 4.5 mA s, 1.5 mA;
//! 10 mAh at 100 % gives 6.6667 h.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

pub const T1: &str = "time (s),current (mA)\n0,1\n2,1\n2.5,21\n3,1\n10,1\n";

fn file(tag: &str, text: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("kernel-cli-battery-{}-{}-{tag}.csv", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, text).unwrap();
    p
}

fn bat(tag: &str, text: &str, args: &[&str]) -> (Option<i32>, String, String) {
    let p = file(tag, text);
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("battery").arg(&p).args(args).output().unwrap();
    let _ = std::fs::remove_file(&p);
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

const BASE: [&str; 6] = ["--capacity", "100mAh", "--derate", "80%", "--self-discharge", "0%/year"];

fn with<'a>(more: &[&'a str]) -> Vec<&'a str> {
    let mut v: Vec<&str> = BASE.to_vec();
    v.extend_from_slice(more);
    v
}

#[test]
fn the_hand_sums_hold_and_the_edge_passes_and_just_past_it_fails() {
    let (code, out, err) = bat("a", T1, &with(&["--cycle", "10s", "--life", "40h"]));
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("average current of the cycles: 2 mA") && out.contains("usable capacity: 80 mAh"), "{out}");
    assert!(out.contains("PASS        Battery life: 40 h. 0 h more than the 40 h that is required"), "{out}");
    let (code, out, _) = bat("b", T1, &with(&["--cycle", "10s", "--life", "40.01h"]));
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Battery life: 40 h. 0.01 h short of the 40.01 h that is required"), "{out}");
}

#[test]
fn self_discharge_and_whole_cycles_are_worked_out() {
    let (code, out, _) = bat("sd", T1, &["--capacity", "100mAh", "--derate", "80%", "--self-discharge", "1.5%/year", "--cycle", "10s", "--life", "40h"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("self discharge: 0.000171116 mA") && out.contains("total current: 2.00017 mA"), "{out}");
    assert!(out.contains("Battery life: 39.9966 h") && out.contains("short of the 40 h"), "{out}");
    // A cycle of 4 s: two whole cycles, and the 2 s left over are said to be left out.
    let (code, out, _) = bat("c4", T1, &with(&["--cycle", "4s", "--life", "35h"]));
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("duty cycles used: 2 of 4 s; the last 2 s of the trace is not a whole cycle and was left out"), "{out}");
    assert!(out.contains("average current of the cycles: 2.25 mA") && out.contains("Battery life: 35.5556 h"), "{out}");
    // The cut of a cycle lies between two samples: the current there is read on the line.
    let (code, out, _) = bat("ramp", "time (s),current (mA)\n0,0\n4,4\n", &["--capacity", "10mAh", "--derate", "100%", "--self-discharge", "0%/year", "--cycle", "3s", "--life", "6h"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("average current of the cycles: 1.5 mA") && out.contains("Battery life: 6.66667 h"), "{out}");
    // Longer lives are said in days and years.
    let (code, out, _) = bat("days", "time (s),current (mA)\n0,0.5\n10,0.5\n", &["--capacity", "1000mAh", "--derate", "100%", "--self-discharge", "0%/year", "--cycle", "10s", "--life", "1y"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("Battery life: 83.3333 d") && out.contains("short of the 365.25 d that is required"), "{out}");
}

#[test]
fn a_trace_that_does_not_cover_a_cycle_is_not_checked_never_passed() {
    for (extra, want) in [
        (vec!["--life", "1h"], "Name the length of one cycle with --cycle"),
        (vec!["--cycle", "11s", "--life", "1h"], "does not cover a whole cycle"),
        (vec!["--cycle", "10s"], "No --life was given. The life is 40 h"),
    ] {
        let (code, out, _) = bat("nc", T1, &with(&extra));
        assert_eq!(code, Some(5), "{out}");
        assert!(out.contains("Not checked") && out.contains(want) && !out.contains("PASS"), "{extra:?}: {out}");
    }
    let (code, out, _) = bat("zero", "time (s),current (mA)\n0,0\n10,0\n", &with(&["--cycle", "10s", "--life", "1h"]));
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("no draw"), "{out}");
}

#[test]
fn units_come_from_the_headings_or_the_options_never_guessed() {
    let ua = "time (ms),current (uA)\n0,1000\n2000,1000\n2500,21000\n3000,1000\n10000,1000\n";
    let (code, out, _) = bat("ua", ua, &with(&["--cycle", "10s", "--life", "40h"]));
    assert_eq!(code, Some(0), "{out}");
    let (code, out, _) = bat("opt", "time,current\n0,1\n10,1\n", &with(&["--cycle", "10s", "--life", "1h", "--time-unit", "s", "--current-unit", "mA"]));
    assert_eq!(code, Some(0), "{out}");
    let (code, _, err) = bat("none", "time,current (mA)\n0,1\n10,1\n", &with(&["--cycle", "10s"]));
    assert_eq!(code, Some(2));
    assert!(err.contains("unit of time is not named"), "{err}");
    let (code, _, err) = bat("none2", "time (s),current\n0,1\n10,1\n", &with(&["--cycle", "10s"]));
    assert_eq!(code, Some(2));
    assert!(err.contains("unit of current is not named"), "{err}");
    let (code, _, err) = bat("clash", T1, &with(&["--time-unit", "ms"]));
    assert_eq!(code, Some(2));
    assert!(err.contains("heading time (s) says s and --time-unit says ms"), "{err}");
}

#[test]
fn bad_input_is_refused_with_its_line_or_its_option() {
    let full = with(&["--cycle", "10s", "--life", "40h"]);
    let cases: Vec<(&str, Vec<&str>, &str)> = vec![
        (T1, vec![], "nothing is asked for"),
        (T1, vec!["--capacity", "100mAh"], "--derate, --self-discharge are also needed"),
        (T1, vec!["--capacity", "100", "--derate", "80%", "--self-discharge", "0%/year"], "needs a unit"),
        (T1, vec!["--capacity", "0mAh", "--derate", "80%", "--self-discharge", "0%/year"], "not above zero"),
        (T1, vec!["--capacity", "100mAh", "--derate", "80", "--self-discharge", "0%/year"], "needs a % sign"),
        (T1, vec!["--capacity", "100mAh", "--derate", "0%", "--self-discharge", "0%/year"], "above 0 %"),
        (T1, vec!["--capacity", "100mAh", "--derate", "120%", "--self-discharge", "0%/year"], "at most 100"),
        (T1, vec!["--capacity", "100mAh", "--derate", "80%", "--self-discharge", "2%"], "needs a time"),
        (T1, vec!["--capacity", "100mAh", "--derate", "80%", "--self-discharge", "2%/decade"], "not year, month or day"),
        (T1, vec!["--capacity", "100mAh", "--derate", "80%", "--self-discharge", "-2%/year"], "between 0 %"),
        (T1, with(&["--life", "5"]), "needs a unit"),
        (T1, with(&["--cycle", "10"]), "no unit"),
        (T1, with(&["--cycle", "0s"]), "not above zero"),
        (T1, with(&["--voltage", "3V"]), "for the states"),
        ("time (s),current (mA)\n0,1\n10,-1\n", full.clone(), "line 3: the current is below zero"),
        ("time (s),current (mA)\n0,1\n10,NaN\n", full.clone(), "line 3"),
        ("time (s),current (mA)\n0,1\n10,abc\n", full.clone(), "line 3"),
        ("time (s),current (mA)\n0,1\n5,1\n5,2\n", full.clone(), "line 4: this time is not after"),
        ("time (s),current (mA)\n10,1\n5,1\n", full.clone(), "line 3"),
        ("time (s),current (mA)\n0,1\n", full.clone(), "two samples at least"),
        ("time (s),current (mA)\n0,1\n10,1", full.clone(), "no line end"),
        ("time (s),current (mA)\n0,1\n10,1,5\n", full.clone(), "3 cells"),
        ("time (s),current (mA)\n0,1,5\n10,1\n", full.clone(), "3 cells"),
        ("time (s),current (mA)\n0,1\n1e999,1\n", full.clone(), "line 3"),
        ("time (s),current (mA)\n0,1e999\n10,1\n", full.clone(), "line 2"),
        ("", full.clone(), "is empty"),
        (T1, with(&["--nope"]), "not an option"),
        (T1, with(&["--time-unit", "days"]), "heading"),
    ];
    for (text, args, want) in cases {
        let (code, out, err) = bat("bad", text, &args);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{text:?} {args:?}: {err}");
        assert!(err.contains(want), "{text:?} {args:?}: wanted {want:?}, got {err}");
    }
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["battery", "/no/such.csv", "--capacity", "1mAh"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn json_has_the_answers() {
    let (code, out, _) = bat("json", T1, &with(&["--cycle", "10s", "--life", "40h", "--json"]));
    assert_eq!(code, Some(0), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((v["exit"].as_i64(), v["rows"][0]["answer"].as_str(), v["rows"][0]["value"].as_f64()), (Some(0), Some("PASS"), Some(40.0)));
}

/// One sample every 10 ms for 10 s at one current, without those between 4 s and 6 s.
fn holed(ma: f64) -> String {
    (0..=1000).filter(|i| !(401..600).contains(i)).fold("time (s),current (mA)\n".to_string(), |a, i| a + &format!("{:.2},{ma}\n", f64::from(i) / 100.0))
}

/// 2 mA all the time is 40 h of 80 mAh, and the line over the hole made it a PASS. With nothing drawn in the 2 s of the hole
/// it is 16 mA s in 10 s, 1.6 mA and 50 h: a life of 60 h is out of reach whatever the board did, one of 40 or 45 h is not known.
#[test]
fn a_trace_with_missing_samples_never_passes_and_fails_when_what_was_seen_is_too_much() {
    let whole = (0..=1000).fold("time (s),current (mA)\n".to_string(), |a, i| a + &format!("{:.2},2\n", f64::from(i) / 100.0));
    let (code, out, _) = bat("whole", &whole, &with(&["--cycle", "10s", "--life", "39h"]));
    assert_eq!(code, Some(0), "{out}");
    for life in ["39h", "45h"] {
        let (code, out, _) = bat("hole", &holed(2.0), &with(&["--cycle", "10s", "--life", life]));
        assert_eq!(code, Some(5), "{life}: {out}");
        assert!(out.contains("no sample from 4 s to 6 s") && !out.contains("PASS"), "{life}: {out}");
    }
    let (code, out, _) = bat("hole-fail", &holed(2.0), &with(&["--cycle", "10s", "--life", "60h"]));
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Battery life: at most 50 h"), "{out}");
    // The hole reaches to the end of the cycle that is used.
    let (code, out, _) = bat("hole-end", &holed(2.0), &with(&["--cycle", "6s", "--life", "1h"]));
    assert_eq!(code, Some(5), "{out}");
    // It lies in the part that is left over, and nothing is taken from that.
    let long: String = (0..=1000).filter(|i| !(901..950).contains(i)).fold("time (s),current (mA)\n".to_string(), |a, i| a + &format!("{:.2},2\n", f64::from(i) / 100.0));
    let (code, out, _) = bat("hole-left-over", &long, &with(&["--cycle", "8s", "--life", "39h"]));
    assert_eq!(code, Some(0), "{out}");
}

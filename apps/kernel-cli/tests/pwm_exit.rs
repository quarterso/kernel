//! `kernel-cli pwm-check` as a program, with made-up settings and limits. Hand sums (exact fractions in python3, apart from the code):
//! - 72 MHz timer, 3600 counts a period: 72e6 / 3600 = 20 kHz, period 50 us (50000000 ps), one count 125000/9 ps = 13.8889 ns.
//!   Dead time 200 ns is 200 / 50000 = 0.4 % of the period. At 5 % duty the pulse is 0.05 x 50 us = 2.5 us less 0.2 us = 2.3 us;
//!   at 95 % the low side is 0.05 x 50 us less 0.2 us = 2.3 us. 3600 steps are 11.8138 bits: more than 2^11 = 2048, less than 2^12 = 4096.
//! - 48 MHz timer, 1000 counts: 48 kHz, period 62500000/3 ps = 20.8333 us. Dead time 100 ns is 100e-9 x 48e3 = 0.0048 = 0.48 % exactly
//!   although the period is not a whole number of picoseconds. At 10 % duty the pulse is 5950000/3 ps = 1983333.33 ps (1.98333 us),
//!   1/3 ps above 1.983333 us and 2/3 ps below 1.983334 us.

use std::process::Command;

fn pwm(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("pwm-check").args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

const A: [&str; 4] = ["--timer-clock", "72MHz", "--period-counts", "3600"];
const B: [&str; 4] = ["--timer-clock", "48MHz", "--period-counts", "1000"];

fn with(base: &[&str], extra: &[&str]) -> (Option<i32>, String, String) {
    let mut a = base.to_vec();
    a.extend_from_slice(extra);
    pwm(&a)
}

#[test]
fn the_hand_sums_hold_and_every_limit_passes_exactly_at_its_edge() {
    let all = ["--dead-time", "200ns", "--duty-min", "5%", "--duty-max", "95%", "--duty-steps", "3600", "--min-frequency", "20kHz", "--max-frequency", "20kHz", "--min-dead-time", "200ns", "--max-dead-time", "200ns", "--max-dead-time-share", "0.4%", "--min-pulse", "2.3us", "--min-resolution-bits", "11"];
    let (code, out, err) = with(&A, &all);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("PWM frequency: 20 kHz") && out.contains("PWM period: 50 us") && out.contains("one count: about 13.8889 ns"), "{out}");
    assert!(out.contains("PASS        PWM frequency >= 20 kHz: 20 kHz. Exactly at the limit"), "{out}");
    assert!(out.contains("PASS        PWM frequency <= 20 kHz: 20 kHz. Exactly at the limit"), "{out}");
    assert!(out.contains("PASS        Dead time >= 200 ns: 200 ns. Exactly at the limit") && out.contains("PASS        Dead time <= 200 ns: 200 ns. Exactly at the limit"), "{out}");
    assert!(out.contains("PASS        Dead time share of the period <= 0.4 %: 0.4 %. Exactly at the limit"), "{out}");
    assert!(out.contains("PASS        High side pulse at --duty-min >= 2.3 us: 2.3 us. Exactly at the limit"), "{out}");
    assert!(out.contains("PASS        Low side pulse at --duty-max >= 2.3 us: 2.3 us. Exactly at the limit"), "{out}");
    assert!(out.contains("PASS        Duty resolution >= 11 bits: 3600 steps, 11.8138 bits. 1552 steps to spare of 2048"), "{out}");
    assert!(out.contains("All 8 checks PASS."), "{out}");
}

#[test]
fn one_step_past_each_edge_fails_by_that_step() {
    // The least values, one step above what the settings give.
    let least = ["--dead-time", "200ns", "--duty-min", "5%", "--duty-max", "95%", "--duty-steps", "3600", "--min-frequency", "20.000001kHz", "--min-dead-time", "200.001ns", "--min-pulse", "2.300001us", "--min-resolution-bits", "12"];
    let (code, out, _) = with(&A, &least);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        PWM frequency >= 20.000001 kHz: 20 kHz. 1 mHz under"), "{out}");
    assert!(out.contains("FAIL        Dead time >= 200.001 ns: 200 ns. 1 ps under"), "{out}");
    assert!(out.contains("FAIL        High side pulse at --duty-min >= 2.300001 us: 2.3 us. 1 ps under"), "{out}");
    assert!(out.contains("FAIL        Low side pulse at --duty-max >= 2.300001 us: 2.3 us. 1 ps under"), "{out}");
    assert!(out.contains("FAIL        Duty resolution >= 12 bits: 3600 steps, 11.8138 bits. 496 steps short of 4096"), "{out}");
    assert!(out.contains("5 FAILED"), "{out}");
    // The most values, one step below what the settings give.
    let most = ["--dead-time", "200ns", "--max-frequency", "19.999999kHz", "--max-dead-time", "199.999ns", "--max-dead-time-share", "0.399999%"];
    let (code, out, _) = with(&A, &most);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        PWM frequency <= 19.999999 kHz: 20 kHz. 1 mHz over"), "{out}");
    assert!(out.contains("FAIL        Dead time <= 199.999 ns: 200 ns. 1 ps over"), "{out}");
    assert!(out.contains("FAIL        Dead time share of the period <= 0.399999 %") && out.contains("0.000001 percentage points over"), "{out}");
    assert!(out.contains("3 FAILED"), "{out}");
    // The resolution passes with exactly 2^12 steps.
    let (code, out, _) = with(&A, &["--duty-steps", "4096", "--min-resolution-bits", "12"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Exactly at the limit"), "{out}");
}

#[test]
fn a_period_that_is_not_a_whole_number_of_picoseconds_is_compared_exactly() {
    let (code, out, _) = with(&B, &["--dead-time", "100ns", "--max-dead-time-share", "0.48%", "--min-frequency", "48kHz"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PWM period: about 20.8333 us") && out.contains("Dead time share of the period <= 0.48 %: 0.48 %. Exactly at the limit"), "{out}");
    let (code, out, _) = with(&B, &["--dead-time", "100ns", "--max-dead-time-share", "0.479999%"]);
    assert_eq!(code, Some(3), "{out}");
    let (code, out, _) = with(&B, &["--dead-time", "100ns", "--duty-min", "10%", "--min-pulse", "1.983333us"]);
    assert_eq!(code, Some(5), "the low side needs --duty-max: {out}");
    assert!(out.contains("PASS        High side pulse at --duty-min >= 1.983333 us: about 1.98333 us. About 0.333333 ps to spare"), "{out}");
    let (code, out, _) = with(&B, &["--dead-time", "100ns", "--duty-min", "10%", "--duty-max", "90%", "--min-pulse", "1.983334us"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        High side pulse at --duty-min >= 1.983334 us: about 1.98333 us. About 0.666667 ps under"), "{out}");
}

#[test]
fn what_is_not_given_is_not_checked_and_a_failure_beats_it() {
    let (code, out, _) = with(&A, &["--min-pulse", "1us"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("--duty-min was not given") && out.contains("--duty-max was not given"), "{out}");
    let (code, out, _) = with(&A, &["--duty-min", "5%", "--duty-max", "95%", "--min-pulse", "1us"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("--dead-time was not given"), "{out}");
    let (code, out, _) = with(&A, &["--min-dead-time", "100ns", "--max-dead-time-share", "1%"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("No --dead-time was given"), "{out}");
    let (code, out, _) = with(&A, &["--min-resolution-bits", "10"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("No --duty-steps was given"), "{out}");
    // A failed limit beside a Not checked one ends with 3.
    let (code, out, _) = with(&A, &["--min-resolution-bits", "10", "--min-frequency", "30kHz"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("1 FAILED") && out.contains("1 Not checked"), "{out}");
    // A dead time of zero is allowed when it is typed, and then fails a minimum.
    let (code, out, _) = with(&A, &["--dead-time", "0ns", "--min-dead-time", "1ns"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Dead time >= 1 ns: 0 ps. 1 ns under"), "{out}");
    // The dead time can take the whole pulse: negative is shown and fails.
    let (code, out, _) = with(&A, &["--dead-time", "3us", "--duty-min", "5%", "--duty-max", "95%", "--min-pulse", "1ps"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        High side pulse at --duty-min >= 1 ps: -500 ns. 500.001 ns under"), "{out}");
}

#[test]
fn the_json_has_the_rows_and_the_exit() {
    let (code, out, _) = with(&A, &["--min-frequency", "20kHz", "--json"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("\"exit\": 0") && out.contains("\"what\": \"PWM frequency >= 20 kHz\"") && out.contains("\"PWM frequency\": \"20 kHz\""), "{out}");
}

#[test]
fn bad_input_is_refused_with_the_reason() {
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec![], "--timer-clock is needed"),
        (vec!["--timer-clock", "72MHz"], "--period-counts is needed"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600"], "no limit was given"),
        (vec!["--timer-clock", "72", "--period-counts", "3600", "--min-frequency", "1kHz"], "has no unit"),
        (vec!["--timer-clock", "0Hz", "--period-counts", "3600", "--min-frequency", "1kHz"], "is not above zero"),
        (vec!["--timer-clock", "-72MHz", "--period-counts", "3600", "--min-frequency", "1kHz"], "is not above zero"),
        (vec!["--timer-clock", "nanMHz", "--period-counts", "3600", "--min-frequency", "1kHz"], "is not a frequency"),
        (vec!["--timer-clock", "7,2MHz", "--period-counts", "3600", "--min-frequency", "1kHz"], "the frequency unit ,2MHz is not known"),
        (vec!["--timer-clock", "200GHz", "--period-counts", "3600", "--min-frequency", "1kHz"], "is above 100 GHz"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "0", "--min-frequency", "1kHz"], "is not between 1 and"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "4294967297", "--min-frequency", "1kHz"], "is not between 1 and"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "36.5", "--min-frequency", "1kHz"], "finer digits"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "abc", "--min-frequency", "1kHz"], "is not a number"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--dead-time", "200", "--min-dead-time", "1ns"], "has no unit"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--dead-time", "-1ns", "--min-dead-time", "1ns"], "is not above zero"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--dead-time", "2s", "--min-dead-time", "1ns"], "is above 1 s"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--dead-time", "2,5us", "--min-dead-time", "1ns"], "is not known"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--dead-time", "infns", "--min-dead-time", "1ns"], "is not a time"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--duty-min", "5", "--min-pulse", "1us"], "must be a number with %"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--duty-min", "101%", "--min-pulse", "1us"], "is not between 0% and 100%"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--duty-max", "-1%", "--min-pulse", "1us"], "is not between 0% and 100%"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--duty-min", "60%", "--duty-max", "40%", "--min-pulse", "1us"], "--duty-min is above --duty-max"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--duty-steps", "1", "--min-resolution-bits", "1"], "is not between 2 and"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--min-frequency", "20kHz", "--max-frequency", "10kHz"], "--min-frequency is above --max-frequency"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--min-dead-time", "300ns", "--max-dead-time", "200ns"], "--min-dead-time is above --max-dead-time"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--min-dead-time", "0ns"], "is not above zero"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--min-pulse", "0ns"], "is not above zero"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--min-resolution-bits", "0"], "is not between 1 and 32"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--min-resolution-bits", "33"], "is not between 1 and 32"),
        (vec!["--timer-clock", "72MHz", "--period-counts", "3600", "--max-dead-time-share", "101%"], "is not between 0% and 100%"),
        (vec!["--timer-clock", "72MHz", "--timer-clock", "48MHz", "--period-counts", "3600", "--min-frequency", "1kHz"], "is given twice"),
        (vec!["72MHz"], "is not an option"),
        (vec!["--vendor", "x"], "is not an option of this command"),
    ];
    for (args, want) in cases {
        let (code, out, err) = pwm(&args);
        assert_eq!(code, Some(2), "{args:?}: {out} {err}");
        assert!(out.is_empty() && err.contains(want), "{args:?} wants {want}: {err}");
    }
}

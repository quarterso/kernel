//! `kernel-cli fixed-point` as a program, on made-up laws and inputs. The numbers below come from a separate small python3
//! simulator (exact fractions and integers, written apart from the Rust), not from the code under test:
//! A. y = 0.5 x in 16 bits with 15 fractional bits (coefficient 16384), 32-bit accumulator, nearest, saturate; samples 0.25 and
//!    0.00001: x_q = 8192 and 0 (0.32768 rounds to 0), y_q = 4096 and 0; the first is exact, the second is off by 0.5 x 0.00001 =
//!    0.000005 (line 3), RMS sqrt(25e-12 / 2) = 3.5355e-6. The largest sum is the rounding half 16384 plus 16384 x 8192 = 134234112
//!    of 2^31 = 2147483648: 3.99982 bits; 134234112 x 8 fits, x 16 does not.
//! B. y = 0.5 x in 8 bits with 7 fractional bits, 12-bit accumulator (range -2048 to 2047), samples 0.9, 0.1, 0.9: x_q 115, 13, 115;
//!    the first and third sums are 64 + 64 x 115 = 7424 (the largest, -1.85798 bits), which overflow twice (first at line 2).
//!    Saturated they give 2047 and y_q 15, 7, 15 (largest error 0.3328125 at line 2); wrapped, 7424 - 4096 = 3328 is -768 and y_q is -6.
//! C. y = 1.5 x in 8 bits, 6 coefficient fractional bits (coefficient 96): the sum for 0.9 is 32 + 96 x 115 = 11072, shifted by 6
//!    is 173, which does not fit 8 bits (127 at most): one output overflow.
//! D. y[n] = 0.5 x[n] + 0.25 x[n-1] + 0.5 y[n-1] (b 0.5,0.25, a -0.5) on six samples of 0.3 (x_q 9830): rounding to nearest gives
//!    y_q 4915, 9830, 12288, 13517, 14131, 14438 with largest error 1.2207e-5 (line 3); floor gives 4915, 9830, 12287, 13516,
//!    14130, 14437 with largest error 4.27246e-5 (line 7).
//! E. A sample of 1.5 in 16 bits with 15 fractional bits does not fit: it is counted, saturated to 32767, and the output is
//!    0.5 against 0.75.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

fn file(tag: &str, text: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("kernel-cli-fx-{}-{}-{tag}.csv", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, text).unwrap();
    p
}

fn fx(csv: &str, args: &[&str]) -> (Option<i32>, String, String) {
    let p = file("in", csv);
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("fixed-point").arg(&p).args(args).output().unwrap();
    let _ = std::fs::remove_file(&p);
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

const Q15: [&str; 12] = ["--word", "16", "--frac", "15", "--coef-frac", "15", "--acc-bits", "32", "--round", "nearest", "--overflow", "saturate"];
const IN_A: &str = "x\n0.25\n0.00001\n";
const IN_B: &str = "x\n0.9\n0.1\n0.9\n";
const EIGHT: [&str; 12] = ["--word", "8", "--frac", "7", "--coef-frac", "7", "--acc-bits", "32", "--round", "nearest", "--overflow", "saturate"];
const SMALL: [&str; 12] = ["--word", "8", "--frac", "7", "--coef-frac", "7", "--acc-bits", "12", "--round", "nearest", "--overflow", "saturate"];

fn with(base: &[&str], extra: &[&str]) -> Vec<String> {
    base.iter().chain(extra.iter()).map(|s| (*s).to_string()).collect()
}

fn run(csv: &str, base: &[&str], extra: &[&str]) -> (Option<i32>, String, String) {
    let all = with(base, extra);
    let refs: Vec<&str> = all.iter().map(String::as_str).collect();
    fx(csv, &refs)
}

#[test]
fn a_gain_in_q15_the_error_is_the_hand_sum_and_the_edge_passes_exactly() {
    let (code, out, err) = run(IN_A, &Q15, &["--b", "0.5", "--max-error", "0.000005", "--max-rms", "0.0000036", "--min-headroom-bits", "3"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("PASS        Largest error against the float reference: 0.000005, line 3. Exactly at the limit"), "{out}");
    assert!(out.contains("PASS        RMS error against the float reference"), "{out}");
    assert!(out.contains("Headroom of the accumulator >= 3 bits: 3.99982 bits (the largest sum is 134234112 of 2147483648)"), "{out}");
    assert!(out.contains("Overflow of the accumulator: none") && out.contains("Overflow of the output word: none"), "{out}");
    assert!(out.contains("samples: 2") && out.contains("All 6 checks PASS."), "{out}");
    // One step past the edge fails, by that step.
    let (code, out, _) = run(IN_A, &Q15, &["--b", "0.5", "--max-error", "0.0000049999", "--max-rms", "0.0000035", "--min-headroom-bits", "4"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Largest error against the float reference") && out.contains("over 0.0000049999"), "{out}");
    assert!(out.contains("FAIL        RMS error against the float reference"), "{out}");
    assert!(out.contains("FAIL        Headroom of the accumulator >= 4 bits") && out.contains("4 bits are asked for"), "{out}");
    // Nothing asked: shown, Not checked.
    let (code, out, _) = run(IN_A, &Q15, &["--b", "0.5"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("No --max-error was given. It is 0.000005, line 3") && out.contains("No --min-headroom-bits was given. It is 3.99982 bits"), "{out}");
    assert!(out.contains("No --max-rms was given"), "{out}");
}

#[test]
fn an_accumulator_that_overflows_is_counted_saturated_or_wrapped() {
    let (code, out, _) = run(IN_B, &SMALL, &["--b", "0.5", "--max-error", "0.5", "--max-rms", "0.5", "--min-headroom-bits", "0"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Overflow of the accumulator: 2 times, the first at line 2"), "{out}");
    assert!(out.contains("PASS        Overflow of the output word: none"), "{out}");
    assert!(out.contains("-1.85798 bits (the largest sum is 7424 of 2048)"), "{out}");
    assert!(out.contains("FAIL        Headroom of the accumulator >= 0 bits") && out.contains("The accumulator overflowed"), "{out}");
    // Saturated: the largest error is 0.3328125 on line 2. Wrapped: 0.496875.
    assert!(out.contains("PASS        Largest error against the float reference: 0.33281") && out.contains(", line 2"), "{out}");
    let wrap: Vec<&str> = SMALL.iter().map(|s| if *s == "saturate" { "wrap" } else { *s }).collect();
    let (code, out, _) = run(IN_B, &wrap, &["--b", "0.5", "--max-error", "0.5", "--max-rms", "0.5"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("Overflow of the accumulator: 2 times, the first at line 2") && out.contains("0.496875, line 2"), "{out}");
}

#[test]
fn an_error_after_an_overflow_passes_exactly_at_its_binary_edge() {
    // 0.9921875 = 127/128: the sum is 64 + 64 x 127 = 8192, over 2047, saturated to 2047; y_q = 2047 >> 7 = 15 = 0.1171875 and the
    // reference is 0.49609375, so the error is -0.37890625 = -97/256, exact in binary (and its RMS over one sample too).
    let (code, out, _) = run("x\n0.9921875\n", &SMALL, &["--b", "0.5", "--max-error", "0.37890625", "--max-rms", "0.37890625", "--min-headroom-bits", "0"]);
    assert_eq!(code, Some(3), "the overflow still fails: {out}");
    assert!(out.contains("PASS        Largest error against the float reference: 0.378906, line 2. Exactly at the limit"), "{out}");
    assert!(out.contains("PASS        RMS error against the float reference: 0.378906. Exactly at the limit"), "{out}");
    let (code, out, _) = run("x\n0.9921875\n", &SMALL, &["--b", "0.5", "--max-error", "0.37890624", "--max-rms", "0.37890624", "--min-headroom-bits", "0"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Largest error against the float reference") && out.contains("FAIL        RMS error against the float reference"), "{out}");
}

#[test]
fn an_output_that_does_not_fit_and_an_input_that_does_not_fit_are_counted() {
    let (code, out, _) = run("x\n0.9\n", &["--word", "8", "--frac", "7", "--coef-frac", "6", "--acc-bits", "32", "--round", "nearest", "--overflow", "saturate"], &["--b", "1.5", "--max-error", "1", "--max-rms", "1", "--min-headroom-bits", "10"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Overflow of the output word: 1 time, the first at line 2"), "{out}");
    assert!(out.contains("PASS        Overflow of the accumulator: none") && out.contains("PASS        Headroom of the accumulator >= 10 bits"), "{out}");
    let (code, out, _) = run("x\n1.5\n0.5\n", &Q15, &["--b", "0.5", "--max-error", "1", "--max-rms", "1", "--min-headroom-bits", "1"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Samples that do not fit the input word: 1 time, the first at line 2"), "{out}");
    // 0.9921875 is the largest sample that 8 bits with 7 fractional bits hold. 1.0 does not fit (127 at most), -1.0 does.
    let (code, out, _) = run("x\n0.9921875\n-1.0\n", &EIGHT, &["--b", "0.5", "--max-error", "1", "--max-rms", "1", "--min-headroom-bits", "1"]);
    assert_eq!(code, Some(0), "{out}");
    let (code, out, _) = run("x\n1.0\n", &EIGHT, &["--b", "0.5", "--max-error", "1", "--max-rms", "1", "--min-headroom-bits", "1"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("Samples that do not fit the input word: 1 time"), "{out}");
}

#[test]
fn rounding_to_nearest_and_floor_differ_as_the_hand_sums_say() {
    let csv = "x\n0.3\n0.3\n0.3\n0.3\n0.3\n0.3\n";
    let law = ["--b", "0.5,0.25", "--a", "-0.5", "--max-rms", "1", "--min-headroom-bits", "2"];
    let (code, out, _) = run(csv, &Q15, &[&law[..], &["--max-error", "0.00002"][..]].concat());
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Largest error against the float reference: 0.000012207, line 3"), "{out}");
    let floor: Vec<&str> = Q15.iter().map(|s| if *s == "nearest" { "floor" } else { *s }).collect();
    let (code, out, _) = run(csv, &floor, &[&law[..], &["--max-error", "0.00002"][..]].concat());
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Largest error against the float reference: 0.0000427246") && out.contains(", line 7"), "{out}");
    // The mean error says that floor leans down: -5.086e-6 against -2.543e-5.
    assert!(out.contains("mean error: -0.0000254313"), "{out}");
}

#[test]
fn the_format_and_the_coefficient_steps_are_said() {
    let (code, out, _) = run(IN_A, &Q15, &["--b", "0.3", "--max-error", "1", "--max-rms", "1", "--min-headroom-bits", "1"]);
    assert_eq!(code, Some(0), "{out}");
    // 0.3 x 32768 = 9830.4 is 9830, which is 0.29998779296875: off by 0.00001220703125.
    assert!(out.contains("worst coefficient step: b0 is off by 0.000012207"), "{out}");
    assert!(out.contains("signals Q0.15 in 16 bits, coefficients with 15 fractional bits, accumulator 32 bits, nearest rounding, saturate on overflow"), "{out}");
    let (code, out, _) = run(IN_A, &Q15, &["--b", "0.5", "--max-error", "1", "--max-rms", "1", "--min-headroom-bits", "1", "--json"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("\"exit\": 0") && out.contains("\"what\": \"Overflow of the accumulator\"") && out.contains("\"mean error\""), "{out}");
}

#[test]
fn a_signal_that_never_leaves_zero_has_no_headroom_to_measure() {
    let (code, out, _) = run("x\n0\n0\n", &["--word", "16", "--frac", "15", "--coef-frac", "15", "--acc-bits", "32", "--round", "floor", "--overflow", "saturate"], &["--b", "0.5", "--max-error", "1", "--max-rms", "1", "--min-headroom-bits", "1"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("The sum never left zero"), "{out}");
}

#[test]
fn bad_input_is_refused_with_the_reason() {
    let base = ["--b", "0.5"];
    for missing in ["--word", "--frac", "--coef-frac", "--acc-bits", "--round", "--overflow"] {
        let mut a = with(&Q15, &base);
        let i = a.iter().position(|s| s == missing).unwrap();
        a.drain(i..i + 2);
        let refs: Vec<&str> = a.iter().map(String::as_str).collect();
        let (code, out, err) = fx(IN_A, &refs);
        assert_eq!(code, Some(2), "{missing}: {out}");
        assert!(out.is_empty() && err.contains(&format!("{missing} is needed")), "{missing}: {err}");
    }
    let (code, _, err) = fx(IN_A, &Q15);
    assert_eq!((code, err.contains("--b is needed")), (Some(2), true), "{err}");
    let q = |from: &str, to: &str| -> Vec<String> { Q15.iter().map(|s| if *s == from { to.to_string() } else { (*s).to_string() }).collect() };
    let cases: Vec<(Vec<String>, &str, &str)> = vec![
        (q("nearest", "up"), "0.5", "write floor or nearest"),
        (q("saturate", "clip"), "0.5", "write saturate or wrap"),
        (q("16", "1"), "0.5", "is not between 2 and 32"),
        (q("16", "33"), "0.5", "is not between 2 and 32"),
        (q("16", "16.5"), "0.5", "finer digits"),
        (q("16", "abc"), "0.5", "is not a number"),
        (q("32", "15"), "0.5", "is not between 16 and 64"),
        (q("32", "65"), "0.5", "is not between 16 and 64"),
        (q("0.5", "0.5"), "2.0", "does not fit a word of 16 bits with 15 fractional bits"),
        (q("0.5", "0.5"), "-1.0001", "does not fit a word of 16 bits with 15 fractional bits"),
        (q("0.5", "0.5"), "nan", "is not a number"),
        (q("0.5", "0.5"), "inf", "is not a number"),
        (q("0.5", "0.5"), "0.5,,0.2", "is not a number"),
        (q("0.5", "0.5"), "0,5", "does not fit a word of 16 bits"),
        (q("0.5", "0.5"), "0.1,0.1,0.1,0.1,0.1,0.1,0.1,0.1,0.1,0.1,0.1,0.1,0.1,0.1,0.1,0.1,0.1", "more than 16 coefficients"),
    ];
    for (base_args, b, want) in cases {
        let mut a = base_args.clone();
        a.push("--b".into());
        a.push(b.into());
        let refs: Vec<&str> = a.iter().map(String::as_str).collect();
        let (code, out, err) = fx(IN_A, &refs);
        assert_eq!(code, Some(2), "{b} {base_args:?}: {out} {err}");
        assert!(out.is_empty() && err.contains(want), "{b} {base_args:?} wants {want}: {err}");
    }
    // A coefficient of -1.0 fits (the lowest value), and 0.999969482421875 is the highest.
    assert_eq!(run(IN_A, &Q15, &["--b", "-1.0,0.999969482421875", "--max-error", "10", "--max-rms", "10", "--min-headroom-bits", "0"]).0, Some(0));
    // The input file.
    for (csv, want) in [
        ("x\n0.25\n0.5", "no line end"),
        ("", "is empty"),
        ("x\n", "a heading and no rows"),
        ("x,y\n1,2\n", "several columns (x, y)"),
        ("x\n0.25\nabc\n", "line 3"),
        ("x\n0.25\nnan\n", "is not a number"),
        ("x\n0.25\ninf\n", "is not a number"),
        ("x\n0.25\n\"1\"\n", "quotes are not read"),
        ("x\n0,25\n", "2 cells"),
        ("x\n\n\n", "a heading and no rows"),
        ("x\n0.25\n1e999\n", "is not a number"),
    ] {
        let (code, out, err) = run(csv, &Q15, &["--b", "0.5"]);
        assert_eq!(code, Some(2), "{csv:?}: {out}");
        assert!(out.is_empty() && err.contains(want), "{csv:?} wants {want}: {err}");
    }
    let (code, _, err) = run("x,y\n1,2\n", &Q15, &["--b", "0.5", "--col", "z"]);
    assert_eq!((code, err.contains("there is no column z")), (Some(2), true), "{err}");
    let (code, out, _) = run("x,y\n0.25,9\n", &Q15, &["--b", "0.5", "--col", "x", "--max-error", "1", "--max-rms", "1", "--min-headroom-bits", "1"]);
    assert_eq!(code, Some(0), "{out}");
    // Limits.
    for (extra, want) in [
        (["--max-error", "0"], "not above zero"),
        (["--max-error", "-1"], "not above zero"),
        (["--max-error", "abc"], "is not a number"),
        (["--max-rms", "0"], "not above zero"),
        (["--min-headroom-bits", "65"], "is not between 0 and 64"),
        (["--min-headroom-bits", "-1"], "is not between 0 and 64"),
        (["--min-headroom-bits", "2.5"], "finer digits"),
        (["--no-such", "1"], "is not an option of this command"),
    ] {
        let (code, out, err) = run(IN_A, &Q15, &[&["--b", "0.5"][..], &extra[..]].concat());
        assert_eq!(code, Some(2), "{extra:?}: {out}");
        assert!(out.is_empty() && err.contains(want), "{extra:?} wants {want}: {err}");
    }
    // An unstable law: the reference grows by 1.5 a step and passes 1e150 before 900 samples.
    let long = format!("x\n{}", "0.5\n".repeat(900));
    let (code, _, err) = run(&long, &["--word", "16", "--frac", "15", "--coef-frac", "14", "--acc-bits", "32", "--round", "nearest", "--overflow", "saturate"], &["--b", "1.0", "--a", "-1.5"]);
    assert_eq!((code, err.contains("the float reference is not a usable number")), (Some(2), true), "{err}");
    // No file, and two files.
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("fixed-point").args(Q15).args(["--b", "0.5"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("1 file needed, 0 given"));
}

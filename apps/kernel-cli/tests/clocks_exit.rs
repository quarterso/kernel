//! `kernel-cli clocks` as a program. Hand sums, worked out with exact fractions in python3 (apart from the code), all made up:
//! - A 12 MHz clock, 16 samples a bit, an integer divider: baud = 12e6 / (16 x R) = 750000 / R. For 38400 the ideal R is 19.53125;
//!   R = 19 gives 39473.68 baud (+2.79605 %), R = 20 gives 37500 baud: -900 / 38400 = -2.34375 % exactly. The best register is 20 (0x14).
//! - A 16 MHz clock, 16 samples a bit, 4 fractional bits: ideal R = 138.8889; 139 gives 115107.91 baud (-0.0799361 %) and
//!   138 gives 115942.03 (+0.644 %). The best is 139 (0x8b), the divider 139/16 = 8.6875.
//! - The tree 8 MHz / 8 x 336 / 4 = 1 MHz, 336 MHz, 84 MHz. Against 80 MHz it is +4 / 80 = +5 % exactly; against 84 MHz, 0.
//!   At 84 MHz, 16 samples, an integer divider and 115200 baud: ideal 45.5729, R = 46 gives 114130.43 baud (-0.928442 %), R = 45 +1.273 %.
//! - 10 MHz / 3 = 3.3333 MHz against 3 MHz: +11.1111 %.

use std::process::Command;

fn ck(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("clocks").args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

const UART: [&str; 8] = ["--input", "12MHz", "--baud", "38400", "--oversampling", "16", "--frac-bits", "0"];

fn uart(extra: &[&str]) -> (Option<i32>, String, String) {
    let mut a = UART.to_vec();
    a.extend_from_slice(extra);
    ck(&a)
}

#[test]
fn the_best_register_is_found_and_its_error_is_the_hand_sum() {
    let (code, out, err) = uart(&["--max-baud-error", "2.5%", "--reg-min", "1", "--reg-max", "65535"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("divider register: 20 (0x14) = 20 with 0 fractional bits"), "{out}");
    assert!(out.contains("Baud rate error: 37500 baud against 38400, -2.34375 %. 0.15625 percentage points to spare of 2.5 %"), "{out}");
    assert!(out.contains("PASS        Divider register in the range of the manual: 20 (0x14), range 1 to 65535"), "{out}");
    assert!(out.contains("All 2 checks PASS."), "{out}");
    // 16 MHz with 4 fractional bits: register 139, divider 8.6875.
    let (code, out, _) = ck(&["--input", "16MHz", "--baud", "115200", "--oversampling", "16", "--frac-bits", "4", "--max-baud-error", "0.1%", "--reg-min", "16", "--reg-max", "65535"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("divider register: 139 (0x8b) = 8.6875 with 4 fractional bits"), "{out}");
    assert!(out.contains("115108 baud against 115200, -0.0799361 %"), "{out}");
}

#[test]
fn an_error_exactly_at_the_limit_passes_and_one_step_past_it_fails() {
    let (code, out, _) = uart(&["--max-baud-error", "2.34375%", "--reg-min", "1", "--reg-max", "65535"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("-2.34375 %. Exactly at the limit"), "{out}");
    let (code, out, _) = uart(&["--max-baud-error", "2.34374%", "--reg-min", "1", "--reg-max", "65535"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Baud rate error: 37500 baud against 38400, -2.34375 %") && out.contains("percentage points over 2.34374 %"), "{out}");
    // 0.07993605 is the error of register 139.
    let sixteen = |m: &'static str| ck(&["--input", "16MHz", "--baud", "115200", "--oversampling", "16", "--frac-bits", "4", "--max-baud-error", m, "--reg-min", "1", "--reg-max", "65535"]).0;
    assert_eq!(sixteen("0.07994%"), Some(0));
    assert_eq!(sixteen("0.07993%"), Some(3));
}

#[test]
fn a_register_that_is_typed_is_held_against_the_error_and_the_range() {
    let (code, out, _) = uart(&["--divider-reg", "19", "--max-baud-error", "5%", "--reg-min", "1", "--reg-max", "65535"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("39473.7 baud against 38400, +2.79605 %"), "{out}");
    let (code, out, _) = uart(&["--divider-reg", "0x14", "--max-baud-error", "2.5%", "--reg-min", "20", "--reg-max", "20"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("20 (0x14), range 20 to 20"), "{out}");
    let (code, out, _) = uart(&["--divider-reg", "20", "--max-baud-error", "2.5%", "--reg-min", "21", "--reg-max", "100"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Divider register in the range of the manual") && out.contains("The register is outside the range that was typed"), "{out}");
    let (code, out, _) = uart(&["--divider-reg", "20", "--max-baud-error", "2.5%", "--reg-min", "1", "--reg-max", "19"]);
    assert_eq!(code, Some(3), "{out}");
    // A register range that cuts off the second candidate limits the choice, and it is said.
    let (code, out, _) = uart(&["--max-baud-error", "5%", "--reg-min", "1", "--reg-max", "19"]);
    assert_eq!(code, Some(0), "register 19 is inside the range and inside 5 %: {out}");
    assert!(out.contains("divider register: 19 (0x13)") && out.contains("The register range limited the choice."), "{out}");
}

#[test]
fn the_clock_tree_is_held_against_its_target_exactly() {
    let tree = ["--input", "8MHz", "--step", "/8", "--step", "*336", "--step", "/4", "--target", "80MHz"];
    let t = |extra: &[&str]| {
        let mut a = tree.to_vec();
        a.extend_from_slice(extra);
        ck(&a)
    };
    let (code, out, err) = t(&["--max-error", "5%"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("after step 1 (/8): 1 MHz") && out.contains("after step 2 (*336): 336 MHz") && out.contains("after step 3 (/4): 84 MHz"), "{out}");
    assert!(out.contains("84 MHz against 80 MHz, +5 %. Exactly at the limit"), "{out}");
    let (code, out, _) = t(&["--max-error", "4.999999%"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("0.000001 percentage points over 4.999999 %"), "{out}");
    let (code, out, _) = t(&["--max-error", "5.000001%"]);
    assert_eq!(code, Some(0), "{out}");
    // No limit: shown, not checked.
    let (code, out, _) = t(&[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("No --max-error was given. The error is +5 %"), "{out}");
    // The end of the tree on the target.
    let (code, out, _) = ck(&["--input", "8MHz", "--step", "/8", "--step", "*336", "--step", "/4", "--target", "84MHz", "--max-error", "0%"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("84 MHz against 84 MHz, 0 %. Exactly at the limit"), "{out}");
    // Decimals in a step are read exactly. A clock that is not a whole number of millihertz is "about".
    let (code, out, _) = ck(&["--input", "10MHz", "--step", "/2.5", "--step", "*3", "--target", "12MHz", "--max-error", "0%"]);
    assert_eq!(code, Some(0), "10 / 2.5 x 3 = 12: {out}");
    let (code, out, _) = ck(&["--input", "10MHz", "--step", "/3", "--target", "3MHz", "--max-error", "12%"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("after step 1 (/3): about 3333330 Hz") && out.contains("+11.1111 %"), "{out}");
    let (code, _, _) = ck(&["--input", "10MHz", "--step", "/3", "--target", "3MHz", "--max-error", "11%"]);
    assert_eq!(code, Some(3));
}

#[test]
fn the_tree_feeds_the_uart() {
    let args = ["--input", "8MHz", "--step", "/8", "--step", "*336", "--step", "/4", "--baud", "115200", "--oversampling", "16", "--frac-bits", "0", "--reg-min", "1", "--reg-max", "65535"];
    let mut a = args.to_vec();
    a.extend_from_slice(&["--max-baud-error", "1%"]);
    let (code, out, _) = ck(&a);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("divider register: 46 (0x2e)") && out.contains("114130 baud against 115200, -0.928442 %"), "{out}");
    let mut a = args.to_vec();
    a.extend_from_slice(&["--max-baud-error", "0.9%"]);
    assert_eq!(ck(&a).0, Some(3));
}

#[test]
fn what_is_not_given_is_not_checked_and_a_failure_beats_it() {
    let (code, out, _) = uart(&["--max-baud-error", "2.5%"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("The range was not given: type --reg-min and --reg-max from the manual"), "{out}");
    let (code, out, _) = uart(&["--reg-min", "1", "--reg-max", "65535"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("No --max-baud-error was given. The error is -2.34375 %"), "{out}");
    let (code, out, _) = uart(&["--max-baud-error", "1%"]);
    assert_eq!(code, Some(3), "{out}");
    // Only one of the two ends of the range is not a range.
    let (code, out, _) = uart(&["--max-baud-error", "5%", "--reg-min", "1"]);
    assert_eq!(code, Some(5), "{out}");
    // Steps and nothing to hold them against.
    let (code, out, _) = ck(&["--input", "8MHz", "--step", "/2"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("No --target was given. It is 4 MHz"), "{out}");
}

#[test]
fn the_json_has_the_rows_and_the_exit() {
    let (code, out, _) = uart(&["--max-baud-error", "2.5%", "--reg-min", "1", "--reg-max", "65535", "--json"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("\"exit\": 0") && out.contains("\"what\": \"Baud rate error\"") && out.contains("\"divider register\""), "{out}");
}

#[test]
fn bad_input_is_refused_with_the_reason() {
    let many = "/2";
    let mut seventeen = vec!["--input", "8MHz", "--target", "1MHz"];
    for _ in 0..17 {
        seventeen.extend_from_slice(&["--step", many]);
    }
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec![], "--input is needed"),
        (vec!["--input", "8"], "has no unit"),
        (vec!["--input", "0Hz", "--target", "1Hz"], "is not above zero"),
        (vec!["--input", "-5MHz", "--target", "1Hz"], "is not above zero"),
        (vec!["--input", "nanMHz", "--target", "1Hz"], "is not a frequency"),
        (vec!["--input", "infMHz", "--target", "1Hz"], "is not a frequency"),
        (vec!["--input", "8,5MHz", "--target", "1Hz"], "the frequency unit ,5MHz is not known"),
        (vec!["--input", "8MHz", "--target", "1Hz", "--step", "/2", "--step", "5"], "a step starts with / or *"),
        (vec!["--input", "200GHz", "--target", "1Hz"], "is above 100 GHz"),
        (vec!["--input", "8MHz"], "nothing to check"),
        (vec!["--input", "8MHz", "--step", "/0"], "not above zero"),
        (vec!["--input", "8MHz", "--step", "*-3"], "not above zero"),
        (vec!["--input", "8MHz", "--step", "/abc"], "is not a number"),
        (vec!["--input", "8MHz", "--step", "/1.0005"], "finer digits"),
        (vec!["--input", "8MHz", "--step", "*"], "is not a number"),
        (vec!["--input", "8MHz", "--step", "*1e13"], "is above 1000000000"),
        (seventeen, "more than 16 steps"),
        (vec!["--input", "8MHz", "--target", "1MHz", "--max-error", "5"], "must be a number with %"),
        (vec!["--input", "8MHz", "--target", "1MHz", "--max-error", "-1%"], "is negative"),
        (vec!["--input", "8MHz", "--target", "1MHz", "--max-error", "1,5%"], "must be a number with %"),
        (vec!["--input", "8MHz", "--max-error", "5%", "--step", "/2"], "there is no --target"),
        (vec!["--input", "8MHz", "--baud", "115200", "--frac-bits", "0"], "--oversampling is needed"),
        (vec!["--input", "8MHz", "--baud", "115200", "--oversampling", "16"], "--frac-bits is needed"),
        (vec!["--input", "8MHz", "--baud", "0", "--oversampling", "16", "--frac-bits", "0"], "is not between 1 and"),
        (vec!["--input", "8MHz", "--baud", "-9600", "--oversampling", "16", "--frac-bits", "0"], "is not between 1 and"),
        (vec!["--input", "8MHz", "--baud", "9600.5", "--oversampling", "16", "--frac-bits", "0"], "finer digits"),
        (vec!["--input", "8MHz", "--baud", "fast", "--oversampling", "16", "--frac-bits", "0"], "write the baud as a number"),
        (vec!["--input", "8MHz", "--baud", "nan", "--oversampling", "16", "--frac-bits", "0"], "write the baud as a number"),
        (vec!["--input", "8MHz", "--baud", "9600", "--oversampling", "0", "--frac-bits", "0"], "is not between 1 and 1024"),
        (vec!["--input", "8MHz", "--baud", "9600", "--oversampling", "16.5", "--frac-bits", "0"], "finer digits"),
        (vec!["--input", "8MHz", "--baud", "9600", "--oversampling", "abc", "--frac-bits", "0"], "is not a number"),
        (vec!["--input", "8MHz", "--baud", "9600", "--oversampling", "16", "--frac-bits", "17"], "is not between 0 and 16"),
        (vec!["--input", "8MHz", "--baud", "9600", "--oversampling", "16", "--frac-bits", "0", "--divider-reg", "0"], "is not between 1 and"),
        (vec!["--input", "8MHz", "--baud", "9600", "--oversampling", "16", "--frac-bits", "0", "--divider-reg", "0x"], "is not a whole number"),
        (vec!["--input", "8MHz", "--baud", "9600", "--oversampling", "16", "--frac-bits", "0", "--divider-reg", "1.5"], "finer digits"),
        (vec!["--input", "8MHz", "--baud", "9600", "--oversampling", "16", "--frac-bits", "0", "--reg-min", "10", "--reg-max", "5"], "is above --reg-max"),
        (vec!["--input", "8MHz", "--step", "/2", "--oversampling", "16"], "there is no --baud"),
        (vec!["--input", "8MHz", "--input", "9MHz", "--target", "1MHz"], "is given twice"),
        (vec!["8MHz"], "is not an option"),
        (vec!["--chip", "stm32"], "is not an option of this command"),
    ];
    for (args, want) in cases {
        let (code, out, err) = ck(&args);
        assert_eq!(code, Some(2), "{args:?}: {out} {err}");
        assert!(out.is_empty() && err.contains(want), "{args:?} wants {want}: {err}");
    }
}

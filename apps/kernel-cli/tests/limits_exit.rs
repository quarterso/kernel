//! `kernel-cli limits` as a program. Sizes are those of the real build gnu-i386-v1 (`crates/elf-size/tests/data`): FLASH used 507 B,
//! RAM used 1344 B of 8 KB (8192 B), so RAM free is 8192 - 1344 = 6848 B (hand sums, the same as its `.usage` file).
//! Speeds are made up: boot_time has runs 1.1 s, 1.2 s and 900 ms (the worst is 1.2 s, on line 3 of the file); loop_rate has runs
//! 950 Hz and 1.0 kHz (the worst is 950 Hz). A limit of 1.199999999 s is 1 ns under the worst run (1.2 - 1.199999999 = 1e-9 s);
//! a limit of 950.001 Hz is 1 mHz above the worst run.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const MEAS: &str = "name,value,unit\nboot_time,1.1,s\nboot_time,1.2,s\nboot_time,900,ms\nloop_rate,950,Hz\nloop_rate,1.0,kHz\n";
const LIMITS: &str = "# made-up limits\nFLASH used <= 507 B\nRAM free >= 6848 B\nspeed boot_time <= 1.2 s\nspeed loop_rate >= 900 Hz\n";

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data").join(name)
}

fn file(tag: &str, text: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("kernel-cli-limits-{}-{}-{tag}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, text).unwrap();
    p
}

/// `limits` on `text`, with the build and its map when `build` is set, and the measurements when they are given.
fn lim(text: &str, build: bool, meas: Option<&str>, extra: &[&str]) -> (Option<i32>, String, String) {
    let l = file("limits", text);
    let m = meas.map(|m| file("meas", m));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kernel-cli"));
    cmd.arg("limits").arg(&l);
    if build {
        cmd.arg("--elf").arg(data("gnu-i386-v1.elf")).arg("--map").arg(data("gnu-i386-v1.map"));
    }
    if let Some(m) = &m {
        cmd.arg("--measurements").arg(m);
    }
    let out = cmd.args(extra).output().unwrap();
    let _ = std::fs::remove_file(l);
    if let Some(m) = m {
        let _ = std::fs::remove_file(m);
    }
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_hand_sums_hold_and_every_limit_passes_exactly_at_its_edge() {
    let (code, out, err) = lim(LIMITS, true, Some(MEAS), &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("FLASH used <= 507 B: 507 B. Exactly at the limit"), "{out}");
    assert!(out.contains("RAM free >= 6848 B: 6.69 KiB (6848 B)") && out.contains("Exactly at the limit"), "{out}");
    assert!(out.contains("speed boot_time <= 1.2 s: 1.2 s (the worst of 3 runs, line 3). Exactly at the limit"), "{out}");
    assert!(out.contains("speed loop_rate >= 900 Hz: 950 Hz (the worst of 2 runs, line 5). 50 Hz to spare"), "{out}");
    assert!(out.contains("All 4 checks PASS."), "{out}");
}

#[test]
fn one_step_past_the_edge_fails_by_that_step() {
    let past = "FLASH used <= 506 B\nRAM free >= 6849 B\nspeed boot_time <= 1.199999999 s\nspeed loop_rate >= 950.001 Hz\n";
    let (code, out, _) = lim(past, true, Some(MEAS), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        FLASH used <= 506 B") && out.contains("Over by 1 B"), "{out}");
    assert!(out.contains("FAIL        RAM free >= 6849 B") && out.contains("Short by 1 B"), "{out}");
    assert!(out.contains("FAIL        speed boot_time <= 1.199999999 s") && out.contains("1 ns over the limit"), "{out}");
    assert!(out.contains("FAIL        speed loop_rate >= 950.001 Hz") && out.contains("1 mHz under the limit"), "{out}");
    assert!(out.contains("4 FAILED"), "{out}");
}

#[test]
fn what_is_not_given_is_not_checked_and_a_failure_beats_it() {
    let (code, out, _) = lim("speed boot_time <= 2 s\n", false, None, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked") && out.contains("No --measurements file was given"), "{out}");
    // A name that is not in the file.
    let (code, out, _) = lim("speed boot_up <= 2 s\n", false, Some(MEAS), &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("no measurement named boot_up") && out.contains("It has: boot_time, loop_rate"), "{out}");
    // A size in percent without the map is Not checked, and a failed speed beside it still ends with 3.
    let (code, out, _) = lim("RAM used <= 90 %\nspeed boot_time <= 1 s\n", false, Some(MEAS), &["--elf", data("gnu-i386-v1.elf").to_str().unwrap()]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("Not checked") && out.contains("FAIL        speed boot_time <= 1 s"), "{out}");
    // The slowest run counts, not the last one or the mean: 900 ms last, 1.2 s worst.
    let (code, out, _) = lim("speed boot_time <= 1.1 s\n", false, Some(MEAS), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("100 ms over the limit"), "{out}");
}

#[test]
fn names_that_no_limit_uses_are_said_and_the_json_has_the_exit() {
    let (code, out, _) = lim("speed boot_time <= 1.2 s\n", false, Some(MEAS), &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Measured, and held against no limit: loop_rate."), "{out}");
    let (code, out, _) = lim("speed boot_time <= 1.2 s\n", false, Some(MEAS), &["--json"]);
    assert_eq!(code, Some(0));
    assert!(out.contains("\"exit\": 0") && out.contains("\"answer\": \"PASS\"") && out.contains("\"what\": \"speed boot_time <= 1.2 s\""), "{out}");
}

#[test]
fn bad_limits_are_refused_with_their_line() {
    for (text, want) in [
        ("speed boot_time <= 1.2\n", "has no unit"),
        ("speed boot_time <= 1.2 min\n", "the unit min is not known"),
        ("speed boot_time <= 1,2 s\n", "is not known"),
        ("speed boot_time <= 0 s\n", "not above zero"),
        ("speed boot_time <= -1 s\n", "not above zero"),
        ("speed boot_time <= 1.2 s\nspeed  boot_time <=  1.2 s\n", "line 2"),
        ("speed boot_time 1.2 s\n", "use <= or >="),
        ("speed <= 1.2 s\n", "write one name after speed"),
        ("speed boot time <= 1.2 s\n", "write one name after speed"),
        ("speed boot_time <= nan s\n", "is not a number"),
        ("speed boot_time <= inf s\n", "is not a number"),
        ("speed boot_time <= 1.2 s", "no line end"),
        ("bogus line\n", "use <= or >="),
        ("# only a comment\n", "has no limits"),
        ("speed boot_time <= 1.0000000000001 s\n", "finer digits"),
        ("speed boot_time <= 1 s\nspeed fast <= 1 furlong\n", "line 2"),
    ] {
        let (code, out, err) = lim(text, false, Some(MEAS), &[]);
        assert_eq!(code, Some(2), "{text:?}: {out} {err}");
        assert!(out.is_empty() && err.contains(want), "{text:?} wants {want}: {err}");
    }
    let (code, _, err) = lim("", false, Some(MEAS), &[]);
    assert_eq!((code, err.contains("is empty")), (Some(2), true), "{err}");
}

#[test]
fn bad_measurements_and_mixed_inputs_are_refused() {
    let one = "speed boot_time <= 2 s\n";
    for (meas, want) in [
        ("name,value,unit\nboot_time,fast,s\n", "line 2"),
        ("name,value,unit\nboot_time,nan,s\n", "is not a number"),
        ("name,value,unit\nboot_time,-1,s\n", "not above zero"),
        ("name,value,unit\nboot_time,0,s\n", "not above zero"),
        ("name,value,unit\nboot_time,1\n", "line 2: 2 cells"),
        ("name,value,unit\nboot_time,1,5,s\n", "line 2: 4 cells"),
        ("name,value,unit\nboot_time,,s\n", "a cell is empty"),
        ("name,value,unit\nboot_time,1,\n", "a cell is empty"),
        ("name,value,unit\nboot_time,1,min\n", "the unit min is not known"),
        ("name,value\nboot_time,1\n", "the heading must be name,value,unit"),
        ("name,value,unit\nboot_time,1,s", "no line end"),
        ("name,value,unit\n", "a heading and no rows"),
        ("name,value,unit\nboot_time,1,s\nboot_time,10,Hz\n", "a frequency here and a time on an earlier line"),
        ("name,value,unit\nboot_time,1.0000000000001,s\n", "finer digits"),
    ] {
        let (code, out, err) = lim(one, false, Some(meas), &[]);
        assert_eq!(code, Some(2), "{meas:?}: {out} {err}");
        assert!(out.is_empty() && err.contains(want), "{meas:?} wants {want}: {err}");
    }
    // A limit in a time and a measurement in a frequency.
    let (code, _, err) = lim(one, false, Some("name,value,unit\nboot_time,10,Hz\n"), &[]);
    assert_eq!(code, Some(2));
    assert!(err.contains("is a limit in time and the measurements of boot_time are frequency"), "{err}");
    // A size limit with no build.
    let (code, _, err) = lim("FLASH used <= 1 KiB\n", false, None, &[]);
    assert_eq!(code, Some(2));
    assert!(err.contains("give --elf"), "{err}");
    // A build given where the file has no size limit, and measurements where it has no speed limit.
    let (code, _, err) = lim(one, true, Some(MEAS), &[]);
    assert_eq!(code, Some(2));
    assert!(err.contains("has no size limit"), "{err}");
    let (code, _, err) = lim("FLASH used <= 1 KiB\n", true, Some(MEAS), &[]);
    assert_eq!(code, Some(2));
    assert!(err.contains("has no speed limit"), "{err}");
    // A file that is not there, and the same option twice.
    let (code, _, err) = lim(one, false, None, &["--measurements", "/no/such/file.csv"]);
    assert_eq!(code, Some(2));
    assert!(err.contains("cannot be read"), "{err}");
    let (code, _, err) = lim(one, false, Some(MEAS), &["--measurements", "/no/such/file.csv"]);
    assert_eq!(code, Some(2));
    assert!(err.contains("is given twice"), "{err}");
}

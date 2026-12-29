//! The commands of `apps/kernel/examples/field/README.md`, run as written, so that what a person tries is what the tests ran.
//! Hand sums: limits: FLASH 507 B of 600 B, RAM free 8192 - 1344 = 6848 B of 6 KiB (6144 B) and .bss 256 B pass, boot_time has the
//! worst run 1.2 s against 1.0 s (200 ms over: exit 3) and loop_rate 950 Hz against 900 Hz passes. link-check: the script fits the
//! real map, FLASH is 507 B used (65029 B free of 64 KiB, 60 KiB asked), RAM 1344 B. clocks: 8 MHz / 8 x 336 / 4 = 84 MHz, error 0;
//! 84 MHz / (16 x 46) = 114130 baud, -0.928 %. fixed-point: a step of 0.5 through 0.1 x[n] + 0.1 x[n-1] + 0.8 y[n-1] has
//! its largest error 2.56e-5 and 2.116 bits of headroom. rollback: counter 3 with a security fix reuses the 3 of 1.2.0 (exit 3).
//! trace: REQ-2's test fails and REQ-3's code file is not there (exit 3). hexview: DE AD BE EF is at 0x08000010 (exit 1).

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn ex(name: &str) -> String {
    root().join("apps/kernel/examples/field").join(name).display().to_string()
}

fn elf(name: &str) -> String {
    root().join("crates/elf-size/tests/data").join(name).display().to_string()
}

fn run(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn limits_fails_the_build_on_the_slow_boot() {
    let (limits, measurements, e, m) = (ex("limits.txt"), ex("measurements.csv"), elf("gnu-i386-v1.elf"), elf("gnu-i386-v1.map"));
    let (code, out, err) = run(&["limits", limits.as_str(), "--elf", e.as_str(), "--map", m.as_str(), "--measurements", measurements.as_str()]);
    assert_eq!((code, err.as_str()), (Some(3), ""), "{out}");
    assert!(out.contains("PASS        FLASH used <= 600 B: 507 B") && out.contains("PASS        .bss <= 300 B"), "{out}");
    assert!(out.contains("FAIL        speed boot_time <= 1.0 s: 1.2 s (the worst of 3 runs, line 3). 200 ms over the limit"), "{out}");
    assert!(out.contains("PASS        speed loop_rate >= 900 Hz"), "{out}");
}

#[test]
fn link_check_passes_the_script_against_the_real_map() {
    let (script, m) = (ex("firmware.ld"), elf("gnu-i386-v1.map"));
    let (code, out, err) = run(&["link-check", script.as_str(), "--map", m.as_str(), "--min-free", "FLASH=60KiB"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("Every section of the map is in a memory: 7 sections with a size") && out.contains("65029 B free"), "{out}");
    assert!(out.contains("Free space in FLASH >= 60 KiB") || out.contains("Free space in FLASH >= 61440 B"), "{out}");
}

#[test]
fn clocks_pass_the_tree_and_the_baud() {
    let (code, out, err) = run(&["clocks", "--input", "8MHz", "--step", "/8", "--step", "*336", "--step", "/4", "--target", "84MHz", "--max-error", "0.1%", "--baud", "115200", "--oversampling", "16", "--frac-bits", "0", "--max-baud-error", "1%", "--reg-min", "1", "--reg-max", "65535"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("114130 baud against 115200, -0.928442 %") && out.contains("All 3 checks PASS."), "{out}");
}

#[test]
fn fixed_point_passes_and_a_smaller_accumulator_is_caught() {
    let step = ex("step.csv");
    let base = ["fixed-point", step.as_str(), "--b", "0.1,0.1", "--a", "-0.8", "--word", "16", "--frac", "15", "--coef-frac", "15", "--round", "nearest", "--overflow", "saturate", "--max-error", "0.0001", "--max-rms", "0.0001", "--min-headroom-bits", "2"];
    let mut ok = base.to_vec();
    ok.extend(["--acc-bits", "32"]);
    let (code, out, err) = run(&ok);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("All 6 checks PASS.") && out.contains("2.11601 bits"), "{out}");
    let mut small = base.to_vec();
    small.extend(["--acc-bits", "30"]);
    let (code, out, _) = run(&small);
    assert_eq!(code, Some(3), "no overflow at 30 bits, but only 0.1 bits of headroom: {out}");
    assert!(out.contains("PASS        Overflow of the accumulator: none") && out.contains("FAIL        Headroom of the accumulator >= 2 bits"), "{out}");
    let mut tiny = base.to_vec();
    tiny.extend(["--acc-bits", "29"]);
    let (code, out, _) = run(&tiny);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Overflow of the accumulator"), "{out}");
}

#[test]
fn pwm_check_passes_the_settings() {
    let (code, out, err) = run(&["pwm-check", "--timer-clock", "72MHz", "--period-counts", "3600", "--dead-time", "200ns", "--duty-min", "5%", "--duty-max", "95%", "--duty-steps", "3600", "--min-frequency", "15kHz", "--max-frequency", "25kHz", "--min-dead-time", "150ns", "--min-pulse", "300ns", "--min-resolution-bits", "10"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("All 6 checks PASS.") && out.contains("PWM frequency: 20 kHz"), "{out}");
}

#[test]
fn rollback_refuses_a_reused_counter_with_a_security_fix() {
    let rec = ex("rollback-record.csv");
    let (code, out, _) = run(&["rollback", rec.as_str()]);
    assert_eq!(code, Some(0), "{out}");
    let (code, out, _) = run(&["rollback", rec.as_str(), "--release", "2.0.0", "--counter", "3", "--security-fix", "yes"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        New release 2.0.0 (counter 3, security fix yes): counter 3 is the one of 1.2.0"), "{out}");
    let (code, out, _) = run(&["rollback", rec.as_str(), "--release", "2.0.0", "--counter", "4", "--security-fix", "yes"]);
    assert_eq!(code, Some(0), "{out}");
}

#[test]
fn trace_finds_the_failed_test_and_the_missing_code_file() {
    let (reqs, links, results, list) = (ex("trace/requirements.csv"), ex("trace/links.csv"), ex("trace/results.csv"), ex("trace/tests.txt"));
    let (code, out, err) = run(&["trace", reqs.as_str(), "--links", links.as_str(), "--results", results.as_str(), "--tests-list", list.as_str()]);
    assert_eq!((code, err.as_str()), (Some(3), ""), "{out}");
    assert!(out.contains("PASS        Requirement REQ-1") && out.contains("FAIL        Requirement REQ-2: line 3: tests/test_brake.c::test_feed failed"), "{out}");
    assert!(out.contains("FAIL        Requirement REQ-3: line 4: no code is linked; no test is linked"), "{out}");
    assert!(out.to_lowercase().contains("the file src/log.c is not there"), "{out}");
}

#[test]
fn hexview_finds_the_bytes_in_the_hex_the_srec_and_the_binary() {
    let (hex, srec, bin) = (ex("demo.hex"), ex("demo.srec"), ex("demo.bin"));
    let (code, out, err) = run(&["hexview", hex.as_str(), "--find", "DE AD BE EF", "--dump", "0x08000008", "--length", "32"]);
    assert_eq!((code, err.as_str()), (Some(1), ""), "{out}");
    assert!(out.contains("found DE AD BE EF: 1 at 0x08000010") && out.contains("0x08000008: 08 09 0a 0b 0c 0d 0e 0f de ad be ef"), "{out}");
    let (code, out, _) = run(&["hexview", srec.as_str(), "--find", "DE AD BE EF"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("found DE AD BE EF: 1 at 0x08000010") && out.contains("header: HDR"), "{out}");
    let (code, out, _) = run(&["hexview", bin.as_str(), "--base", "0x08000000", "--find-text", "Kernel"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("found text \"Kernel\": 1 at 0x08000017") && out.contains("address range: 0x08000000 to 0x0800001f"), "{out}");
}

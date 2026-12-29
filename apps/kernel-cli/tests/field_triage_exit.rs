//! `kernel-cli field-triage` as a program, on made-up device reports. Hand sums for the made-up CSV (8 reports, 6 devices):
//! - fault 0x8001abc (written 0x08001ABC, 0x8001abc and 0X08001abc: one fault): devices D1, D2, D3 = 3; reports 3; versions 1.2.0 and 1.3.0;
//!   first 2026-11-01T10:00:00Z in 1.2.0, last 2026-11-20T09:00:00Z in 1.3.0; 1.2.0 is the oldest version of the file, so it is "present since".
//! - fault WDT_RESET (also wdt_reset): devices D1, D4 = 2; reports 2; version 1.3.0 only: "new in 1.3.0".
//! - fault 0x20000010: device D5 twice = 1 device, 2 reports, version 1.10.0 (which is newer than 1.3.0 as a number, older as text).
//! - fault 17: device D6, 1 report, 1.10.0.
//! The order: 3 devices, 2 devices, 1 device with 2 reports, 1 device with 1 report.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const CSV: &str = "device,firmware,time,fault_code,message
D1,1.2.0,2026-11-01T10:00:00Z,0x08001ABC,\"hard fault, bus error\"
D2,1.2.0,2026-11-02T10:00:00Z,0x8001abc,again
D3,1.3.0,2026-11-20T09:00:00Z,0X08001abc,
D1,1.3.0,2026-12-01T09:30:00Z,WDT_RESET,watchdog
D4,1.3.0,2026-12-02T09:30:00Z,wdt_reset,watchdog
D5,1.10.0,2026-12-03T00:00:00Z,0x20000010,stack overflow
D5,1.10.0,2026-12-04T00:00:00Z,0x20000010,stack overflow again
D6,1.10.0,2026-12-05T00:00:00Z,17,assert 17
";

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-cli-ft-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(d: &Path, name: &str, text: &str) -> String {
    std::fs::write(d.join(name), text).unwrap();
    d.join(name).display().to_string()
}

fn ft(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("field-triage").args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn faults_are_grouped_counted_and_ordered_by_devices() {
    let d = dir();
    let f = put(&d, "reports.csv", CSV);
    let (code, out, err) = ft(&[f.as_str()]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("1. Fault 0x8001abc: 3 devices, 3 reports, versions 1.2.0, 1.3.0; first seen 2026-11-01T10:00:00Z (1.2.0), last seen 2026-11-20T09:00:00Z (1.3.0); present since the oldest version in the file (1.2.0). Text of the first report: hard fault, bus error"), "{out}");
    assert!(out.contains("2. Fault WDT_RESET: 2 devices, 2 reports, version 1.3.0; first seen 2026-12-01T09:30:00Z (1.3.0), last seen 2026-12-02T09:30:00Z (1.3.0); new in 1.3.0. Text of the first report: watchdog"), "{out}");
    assert!(out.contains("3. Fault 0x20000010: 1 device, 2 reports, version 1.10.0;") && out.contains("new in 1.10.0. Text of the first report: stack overflow"), "{out}");
    assert!(out.contains("4. Fault 17: 1 device, 1 report, version 1.10.0;"), "{out}");
    assert!(out.contains("reports read: 8") && out.contains("devices: 6") && out.contains("faults: 4") && out.contains("versions: 3 (compared as numbers)") && out.contains("times: with a zone"), "{out}");
    assert!(out.contains("PASS        Rows read: all 8 of 8") && out.contains("All 1 check PASS."), "{out}");
    // The limit: exactly at it passes, one past it fails.
    let (code, out, _) = ft(&[f.as_str(), "--fail-above", "3"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        Faults over the limit: none: the largest touches 3 devices. Exactly at the limit"), "{out}");
    let (code, out, _) = ft(&[f.as_str(), "--fail-above", "2"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Fault 0x8001abc: 3 devices. Limit 2, 1 over") && !out.contains("FAIL        Fault WDT_RESET"), "{out}");
    // --top cuts the list and says so.
    let (_, out, _) = ft(&[f.as_str(), "--top", "2"]);
    assert!(out.contains("2. Fault WDT_RESET") && !out.contains("3. Fault") && out.contains("... and 2 more faults"), "{out}");
    // json has all of them.
    let (_, json, _) = ft(&[f.as_str(), "--top", "1", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let faults = v["faults"].as_array().unwrap();
    assert_eq!(faults.len(), 4);
    assert_eq!((faults[0]["fault"].as_str(), faults[0]["devices"].as_u64(), faults[0]["reports"].as_u64()), (Some("0x8001abc"), Some(3), Some(3)));
    assert_eq!(faults[0]["since_oldest_version_in_file"], true);
    assert_eq!(faults[1]["new_in"], "1.3.0");
    assert_eq!(faults[2]["new_in"], "1.10.0");
    assert_eq!(faults[0]["first"]["line"], 2);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn rows_that_cannot_be_read_are_told_by_line_and_make_the_answer_not_checked() {
    let d = dir();
    let bad = format!(
        "{CSV}D7,1.3.0,not-a-time,0x1,x\nD8,1.3.0,2026-12-01T00:00:00Z,,x\nD9,1.3.0,2026-12-01T00:00:00Z\n,1.3.0,2026-12-01T00:00:00Z,0x1,x\nD1,1.3.0,2026-12-01T09:30:00Z,0xZZ,x\nD6,1.10.0,2026-12-05T00:00:00Z,17,assert 17\nD2,1.3.0,1764583200,0x1,epoch seconds\n"
    );
    let f = put(&d, "bad.csv", &bad);
    let (code, out, _) = ft(&[f.as_str()]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked Rows read. 7 of 15 rows could not be read and are not in the counts: line 10 (the time \"not-a-time\" is not ISO 8601"), "{out}");
    assert!(out.contains("line 11 (the fault is empty)") && out.contains("line 12 (3 cells, the heading has 5)") && out.contains("line 13 (the device is empty)"), "{out}");
    assert!(out.contains("line 14 (the fault \"0xZZ\" starts with 0x and is not a hex number") && out.contains("line 15 (the same row as line 9)") && out.contains("line 16 (the time \"1764583200\" is not ISO 8601"), "{out}");
    // The good rows are still counted, as before.
    assert!(out.contains("reports read: 8") && out.contains("1. Fault 0x8001abc: 3 devices"), "{out}");
    let (_, json, _) = ft(&[f.as_str(), "--json"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["bad_rows"].as_array().unwrap().len(), 7);
    assert_eq!(v["bad_rows"][0]["line"], 10);
    // A limit that is crossed still fails when a row was not read.
    let (code, _, _) = ft(&[f.as_str(), "--fail-above", "1"]);
    assert_eq!(code, Some(3));
    let _ = std::fs::remove_dir_all(&d);
}

/// The row that was not read can be the fourth device of the fault. A row that is there twice hides nothing.
#[test]
fn a_limit_is_not_held_by_a_file_with_a_row_that_was_not_read() {
    let d = dir();
    let f = put(&d, "lost.csv", &format!("{CSV}D7,1.3.0,not-a-time,0x8001abc,x\n"));
    let (code, out, _) = ft(&[f.as_str(), "--fail-above", "3"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked Faults over the limit") && !out.contains("PASS        Faults over the limit"), "{out}");
    let f = put(&d, "twice.csv", &format!("{CSV}D6,1.10.0,2026-12-05T00:00:00Z,17,assert 17\n"));
    let (code, out, _) = ft(&[f.as_str(), "--fail-above", "3"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("PASS        Faults over the limit"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn json_lines_with_other_names_and_numbers_are_read() {
    let d = dir();
    let text = "{\"Device\": \"A1\", \"fw\": \"v2.0.1\", \"timestamp\": \"2026-12-01 08:00:00\", \"crash_address\": 134217744, \"msg\": \"x\"}\n\
{\"device_id\": \"A2\", \"firmware_version\": \"v2.0.1\", \"ts\": \"2026-12-01T09:00:00\", \"fault\": \"0x08000010\"}\n\
{\"device\": \"A3\", \"version\": \"v1.9.0\", \"time\": \"2026-12-02 08:00:00.250\", \"code\": \"134217744\"}\n\
\n\
{\"device\": \"A4\", \"version\": \"v2.0.1\", \"time\": \"2026-12-03 08:00:00\", \"fault\": 7, \"code\": 8}\n\
[1, 2]\n\
{\"device\": \"A5\", \"version\": \"v2.0.1\", \"time\": \"2026-12-03 08:00:00\"\n\
{\"device\": \"A6\", \"version\": true, \"time\": \"2026-12-03 08:00:00\", \"fault\": 1}\n\
{\"device\": \"A7\", \"version\": \"v2.0.1\", \"time\": \"2026-12-03 08:00:00\"}\n";
    let f = put(&d, "r.jsonl", text);
    let (code, out, _) = ft(&[f.as_str()]);
    assert_eq!(code, Some(5), "{out}");
    // 134217744 is 0x8000010 as a number, but a number in a fault is its digits: it is not the same text as 0x08000010.
    assert!(out.contains("Fault 134217744: 2 devices, 2 reports, versions v1.9.0, v2.0.1;") && out.contains("present since the oldest version in the file (v1.9.0)"), "{out}");
    assert!(out.contains("Fault 0x8000010: 1 device, 1 report, version v2.0.1;"), "{out}");
    assert!(out.contains("times: with no zone, taken as they stand"), "{out}");
    assert!(out.contains("line 5 (two keys could be the fault)") && out.contains("line 6 (not a JSON object)") && out.contains("line 7 (not JSON:") && out.contains("line 8 (the firmware version is not a string or a number)") && out.contains("line 9 (there is no fault (one of"), "{out}");
    assert!(out.contains("5 of 8 rows could not be read"), "{out}");
    // The version v1.9.0 is older than v2.0.1 as a number; the first report of the fault with 2 devices is A3 at 2026-12-02 08:00:00.250.
    assert!(out.contains("first seen 2026-12-01 08:00:00 (v2.0.1), last seen 2026-12-02 08:00:00.250 (v1.9.0)"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn bad_input_is_refused_with_a_reason() {
    let d = dir();
    let ok = put(&d, "ok.csv", CSV);
    let empty = put(&d, "empty.csv", "");
    let head_only = put(&d, "head.csv", "device,firmware,time,fault_code\n");
    let no_time = put(&d, "notime.csv", "device,firmware,fault_code\nD1,1.0,0x1\n");
    let two_fault = put(&d, "two.csv", "device,firmware,time,fault,code\nD1,1.0,2026-12-01T00:00:00Z,0x1,2\n");
    let no_dev = put(&d, "nodev.csv", "name,firmware,time,fault\nD1,1.0,2026-12-01T00:00:00Z,0x1\n");
    let cut = put(&d, "cut.csv", "device,firmware,time,fault\nD1,1.0,2026-12-01T00:00:00Z,0x1");
    let mixed = put(&d, "mixed.csv", "device,firmware,time,fault\nD1,1.0,2026-12-01T00:00:00Z,0x1\nD2,1.0,2026-12-01 00:00:00,0x1\n");
    let weird = put(&d, "reports.dat", CSV);
    let nothing = put(&d, "nothing.jsonl", "\n\n");
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec![], "1 file needed, 0 given"),
        (vec![ok.as_str(), weird.as_str()], "1 file needed, 2 given"),
        (vec!["/no/such/file.csv"], "cannot be read"),
        (vec![empty.as_str()], "is empty"),
        (vec![head_only.as_str()], "a heading and no rows"),
        (vec![no_time.as_str()], "no column for the time"),
        (vec![two_fault.as_str()], "more than one column could be the fault code or crash address (fault, code)"),
        (vec![no_dev.as_str()], "no column for the device"),
        (vec![cut.as_str()], "the last line has no line end"),
        (vec![mixed.as_str()], "some times have a zone and some have none"),
        (vec![weird.as_str()], "write --format csv or --format jsonl"),
        (vec![weird.as_str(), "--format", "xml"], "--format xml: write csv or jsonl"),
        (vec![ok.as_str(), "--fail-above", "abc"], "--fail-above: \"abc\" is not a whole number"),
        (vec![ok.as_str(), "--fail-above", "-1"], "is not a whole number"),
        (vec![ok.as_str(), "--top", "0"], "--top: \"0\" is not a whole number above 0"),
        (vec![ok.as_str(), "--wat"], "not an option of this command"),
        (vec![ok.as_str(), "--top"], "--top needs a value"),
        (vec![nothing.as_str()], "a heading and no rows"),
    ];
    for (args, why) in cases {
        let (code, out, err) = ft(&args);
        assert_eq!(code, Some(2), "{args:?}: {err}");
        assert!(err.contains(why) && out.is_empty(), "{args:?}: {err}");
    }
    // The zone-less file with a format named on the command line is read.
    let (code, out, _) = ft(&[weird.as_str(), "--format", "csv"]);
    assert_eq!(code, Some(0), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

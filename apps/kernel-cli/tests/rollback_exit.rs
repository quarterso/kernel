//! `kernel-cli rollback` as a program, on a made-up record. The rules by hand, for the record
//! 1.0.0 (counter 1), 1.1.0 (2, security fix), 1.1.1 (2, none), 1.2.0 (3, security fix): each counter is held against the highest counter above it.
//! 2 is above 1 (pass); 2 is the highest so far and 1.1.1 has no security fix (pass, a reused counter is fine); 3 is above 2 (pass).
//! A release 1.2.1 with counter 2 is below 3 (fail). A release 1.3.0 with counter 3 and a security fix reuses the 3 of 1.2.0 (fail);
//! 1.3.1 with counter 3 and no fix passes. The highest counter of the record is 3, held by 1.2.0.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const HEAD: &str = "release,counter,security_fix\n";
const REC: &str = "release,counter,security_fix\n1.0.0,1,no\n1.1.0,2,yes\n1.1.1,2,no\n1.2.0,3,yes\n";

fn path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("kernel-cli-rb-{}-{}-{tag}.csv", std::process::id(), N.fetch_add(1, Ordering::SeqCst)))
}

fn rb(record: &str, args: &[&str]) -> (Option<i32>, String, String, String) {
    let p = path("rec");
    std::fs::write(&p, record).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("rollback").arg(&p).args(args).output().unwrap();
    let after = std::fs::read_to_string(&p).unwrap_or_default();
    let _ = std::fs::remove_file(&p);
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned(), after)
}

#[test]
fn a_good_history_passes_and_a_reused_counter_without_a_fix_is_fine() {
    let (code, out, err, _) = rb(REC, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("PASS        Release 1.0.0 (counter 1, security fix no): line 2: the first release"), "{out}");
    assert!(out.contains("PASS        Release 1.1.0 (counter 2, security fix yes): line 3: counter 2 is above 1 of 1.0.0"), "{out}");
    assert!(out.contains("PASS        Release 1.1.1 (counter 2, security fix no): line 4: counter 2 is the one of 1.1.0. A reused counter is fine without a security fix"), "{out}");
    assert!(out.contains("PASS        Release 1.2.0 (counter 3, security fix yes): line 5: counter 3 is above 2 of 1.1.0"), "{out}");
    assert!(out.contains("releases: 4 in the record") && out.contains("highest counter: 3, release 1.2.0") && out.contains("All 4 checks PASS."), "{out}");
}

#[test]
fn a_lower_counter_and_a_reused_one_with_a_security_fix_fail() {
    let rec = format!("{REC}1.2.1,2,no\n1.3.0,3,yes\n1.3.1,3,no\n");
    let (code, out, _, _) = rb(&rec, &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Release 1.2.1 (counter 2, security fix no): line 6: counter 2 is lower than 3 of 1.2.0. A device that took 1.2.0 refuses this release"), "{out}");
    assert!(out.contains("FAIL        Release 1.3.0 (counter 3, security fix yes): line 7: counter 3 is the one of 1.2.0. This release has a security fix and reuses a counter"), "{out}");
    assert!(out.contains("PASS        Release 1.3.1 (counter 3, security fix no): line 8: counter 3 is the one of 1.2.0"), "{out}");
    assert!(out.contains("2 FAILED") && out.contains("highest counter: 3, release 1.2.0"), "{out}");
    // A lower counter with a security fix fails too, and a counter that is lower than an earlier one but not the one before it.
    let rec = "release,counter,security_fix\na,5,no\nb,9,no\nc,6,yes\n";
    let (code, out, _, _) = rb(rec, &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Release c (counter 6, security fix yes): line 4: counter 6 is lower than 9 of b"), "{out}");
    // Counter 0 is a counter: b reuses it without a fix (pass), c is above it (pass).
    let (code, out, _, _) = rb("release,counter,security_fix\na,0,yes\nb,0,no\nc,1,yes\n", &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("line 3: counter 0 is the one of a"), "{out}");
}

#[test]
fn a_new_release_is_held_against_the_record_and_written_only_with_add_and_only_when_all_passes() {
    let (code, out, _, after) = rb(REC, &["--release", "2.0.0", "--counter", "4", "--security-fix", "yes"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        New release 2.0.0 (counter 4, security fix yes): counter 4 is above 3 of 1.2.0"), "{out}");
    assert!(out.contains("releases: 4 in the record, and 1 new") && out.contains("highest counter: 4, release 2.0.0"), "{out}");
    assert_eq!(after, REC, "without --add nothing is written");
    let (code, out, _, after) = rb(REC, &["--release", "2.0.0", "--counter", "4", "--security-fix", "yes", "--add"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("added: yes, 2.0.0,4,yes"), "{out}");
    assert_eq!(after, format!("{REC}2.0.0,4,yes\n"));
    // The same counter with a security fix fails and writes nothing; without a fix it passes.
    let (code, out, _, after) = rb(REC, &["--release", "2.0.0", "--counter", "3", "--security-fix", "yes", "--add"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        New release 2.0.0 (counter 3, security fix yes)") && out.contains("added: no: something failed, so nothing was written"), "{out}");
    assert_eq!(after, REC);
    let (code, out, _, after) = rb(REC, &["--release", "2.0.0", "--counter", "3", "--security-fix", "no", "--add"]);
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(after, format!("{REC}2.0.0,3,no\n"));
    let (code, out, _, after) = rb(REC, &["--release", "2.0.0", "--counter", "2", "--security-fix", "no", "--add"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("counter 2 is lower than 3 of 1.2.0"), "{out}");
    assert_eq!(after, REC);
    // A record that already fails is not added to.
    let bad = format!("{REC}1.2.1,2,no\n");
    let (code, out, _, after) = rb(&bad, &["--release", "2.0.0", "--counter", "9", "--security-fix", "no", "--add"]);
    assert_eq!(code, Some(3), "{out}");
    assert_eq!(after, bad);
}

#[test]
fn a_record_that_is_not_there_is_made_by_the_first_add() {
    let p = path("new");
    let run = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("rollback").arg(&p).args(args).output().unwrap();
    let out = run(&["--release", "1.0.0", "--counter", "1", "--security-fix", "no"]);
    assert_eq!(out.status.code(), Some(2), "without --add a record that is not there is an error");
    assert!(String::from_utf8_lossy(&out.stderr).contains("it is not there"));
    assert!(!p.exists());
    let out = run(&["--release", "1.0.0", "--counter", "1", "--security-fix", "no", "--add"]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(std::fs::read_to_string(&p).unwrap(), format!("{HEAD}1.0.0,1,no\n"));
    let out = run(&["--release", "1.1.0", "--counter", "2", "--security-fix", "yes", "--add"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&p).unwrap(), format!("{HEAD}1.0.0,1,no\n1.1.0,2,yes\n"));
    let out = run(&["--release", "1.1.1", "--counter", "1", "--security-fix", "no", "--add"]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(std::fs::read_to_string(&p).unwrap(), format!("{HEAD}1.0.0,1,no\n1.1.0,2,yes\n"), "a lower counter is not written");
    let _ = std::fs::remove_file(&p);
}

#[test]
fn the_counter_of_the_device_has_a_largest_value() {
    let (code, out, _, _) = rb(REC, &["--max-counter", "3"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("counts left: 0"), "{out}");
    let (code, out, _, _) = rb(REC, &["--max-counter", "10", "--release", "2.0.0", "--counter", "4", "--security-fix", "no"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("counts left: 6"), "{out}");
    let (code, out, _, _) = rb(REC, &["--max-counter", "3", "--release", "2.0.0", "--counter", "4", "--security-fix", "no"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        New release 2.0.0 (counter 4, security fix no) fits the counter of the device: counter 4 is above 3"), "{out}");
    let (code, out, _, _) = rb(REC, &["--max-counter", "2"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("Release 1.2.0 (counter 3, security fix yes) fits the counter of the device"), "{out}");
}

#[test]
fn the_json_has_the_rows_and_the_exit() {
    let (code, out, _, _) = rb(REC, &["--json"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("\"exit\": 0") && out.contains("\"what\": \"Release 1.2.0 (counter 3, security fix yes)\"") && out.contains("\"highest counter\""), "{out}");
}

#[test]
fn bad_input_is_refused_with_the_reason() {
    let long = "x".repeat(65);
    let cases: Vec<(String, Vec<&str>, &str)> = vec![
        ("release,counter\n1.0.0,1\n".into(), vec![], "the heading must be release,counter,security_fix"),
        ("release,counter,security_fix,date\n1.0.0,1,no,x\n".into(), vec![], "the heading must be release,counter,security_fix"),
        (format!("{HEAD}1.0.0,abc,no\n"), vec![], "line 2: counter"),
        (format!("{HEAD}1.0.0,-1,no\n"), vec![], "is not a whole number from 0 to 2^63"),
        (format!("{HEAD}1.0.0,1.5,no\n"), vec![], "finer digits"),
        (format!("{HEAD}1.0.0,1,5,no\n"), vec![], "4 cells"),
        (format!("{HEAD}1.0.0,,no\n"), vec![], "is not a number"),
        (format!("{HEAD}1.0.0,1e30,no\n"), vec![], "is not a whole number from 0 to 2^63"),
        (format!("{HEAD}1.0.0,nan,no\n"), vec![], "is not a number"),
        (format!("{HEAD}1.0.0,1,maybe\n"), vec![], "must be yes or no"),
        (format!("{HEAD}1.0.0,1,\n"), vec![], "must be yes or no"),
        (format!("{HEAD},1,no\n"), vec![], "is not a release name"),
        (format!("{HEAD}1.0 0,1,no\n"), vec![], "is not a release name"),
        (format!("{HEAD}a/b,1,no\n"), vec![], "is not a release name"),
        (format!("{HEAD}{long},1,no\n"), vec![], "is not a release name"),
        (format!("{HEAD}1.0.0,1,no\n1.0.0,2,yes\n"), vec![], "the release 1.0.0 is already in line 2"),
        (format!("{HEAD}1.0.0,1,no"), vec![], "no line end"),
        (HEAD.to_string(), vec![], "a heading and no rows"),
        (String::new(), vec![], "is empty"),
        (REC.to_string(), vec!["--release", "2.0.0"], "--counter is needed with --release"),
        (REC.to_string(), vec!["--release", "2.0.0", "--counter", "4"], "--security-fix is needed with --release"),
        (REC.to_string(), vec!["--counter", "4"], "go with --release"),
        (REC.to_string(), vec!["--security-fix", "yes"], "go with --release"),
        (REC.to_string(), vec!["--add"], "go with --release"),
        (REC.to_string(), vec!["--release", "1.1.0", "--counter", "4", "--security-fix", "no"], "is already in the record, in line 3"),
        (REC.to_string(), vec!["--release", "2.0.0", "--counter", "4", "--security-fix", "maybe"], "must be yes or no"),
        (REC.to_string(), vec!["--release", "2.0.0", "--counter", "-1", "--security-fix", "no"], "is not a whole number from 0 to 2^63"),
        (REC.to_string(), vec!["--release", "2.0.0", "--counter", "x", "--security-fix", "no"], "is not a number"),
        (REC.to_string(), vec!["--release", "a b", "--counter", "4", "--security-fix", "no"], "is not a release name"),
        (REC.to_string(), vec!["--max-counter", "abc"], "is not a number"),
        (REC.to_string(), vec!["--no-such"], "is not an option of this command"),
    ];
    for (record, args, want) in cases {
        let (code, out, err, _) = rb(&record, &args);
        assert_eq!(code, Some(2), "{record:?} {args:?}: {out} {err}");
        assert!(out.is_empty() && err.contains(want), "{record:?} {args:?} wants {want}: {err}");
    }
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("rollback").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("1 file needed, 0 given"));
}

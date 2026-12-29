//! `kernel-cli coverage` as a program, on a made-up lcov file. Hand counts:
//! src/a.c has lines 3, 4, 5, 10 with hits 5, 5, 0, 0: 2 of 4 (50 %); functions main (5 hits) and helper (0): 1 of 2; branches
//! (4,0,0) 5 hits, (4,0,1) 0, (5,0,0) not taken: 1 of 3 (33.33 %). src/b.c has 3 lines with 1 hit each: 3 of 3, no function, no branch.
//! All together: lines 5 of 7 = 71.428 % (written 71.42), functions 1 of 2, branches 1 of 3.
//! A second record of src/a.c with hits 0, 0, 1, 2 on the same lines is added to the first: every line has a hit (4 of 4), both
//! functions (main 5, helper 2: 2 of 2), and the three branches (5, 1, 1): 3 of 3. Then all together: lines 7 of 7.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::process::Command;

static N: AtomicUsize = AtomicUsize::new(0);

const A: &str = "TN:\nSF:src/a.c\nFN:3,main\nFN:10,helper\nFNDA:5,main\nFNDA:0,helper\nFNF:2\nFNH:1\nDA:3,5\nDA:4,5\nDA:5,0\nDA:10,0\nLF:4\nLH:2\nBRDA:4,0,0,5\nBRDA:4,0,1,0\nBRDA:5,0,0,-\nBRF:3\nBRH:1\nend_of_record\n";
const B: &str = "TN:\nSF:src/b.c\nDA:1,1\nDA:2,1\nDA:3,1\nLF:3\nLH:3\nend_of_record\n";
const A2: &str = "TN:\nSF:src/a.c\nFN:3,main\nFN:10,helper\nFNDA:0,main\nFNDA:2,helper\nFNF:2\nFNH:1\nDA:3,0\nDA:4,0\nDA:5,1\nDA:10,2\nLF:4\nLH:2\nBRDA:4,0,0,-\nBRDA:4,0,1,1\nBRDA:5,0,0,1\nBRF:3\nBRH:2\nend_of_record\n";

fn file(tag: &str, text: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("kernel-cli-cov-{}-{}-{tag}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, text).unwrap();
    p
}

fn cov(info: &str, limits: Option<&str>, extra: &[&str]) -> (Option<i32>, String, String) {
    let i = file("info", info);
    let l = limits.map(|l| file("limits", l));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kernel-cli"));
    cmd.arg("coverage").arg(&i);
    if let Some(l) = &l {
        cmd.arg("--limits").arg(l);
    }
    let out = cmd.args(extra).output().unwrap();
    let _ = std::fs::remove_file(i);
    if let Some(l) = l {
        let _ = std::fs::remove_file(l);
    }
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_counts_of_each_file_and_of_all_are_the_hand_counts() {
    let (code, out, err) = cov(&format!("{A}{B}"), None, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("all files: lines 5/7 (71.42 %), functions 1/2 (50.00 %), branches 1/3 (33.33 %)"), "{out}");
    assert!(out.contains("src/a.c: lines 2/4 (50.00 %), functions 1/2 (50.00 %), branches 1/3 (33.33 %)"), "{out}");
    assert!(out.contains("src/b.c: lines 3/3 (100.00 %), functions none, branches none") && out.contains("No limits were set"), "{out}");
}

#[test]
fn records_of_one_file_are_merged_by_adding_hits() {
    let (code, out, _) = cov(&format!("{A}{B}{A2}"), None, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("src/a.c: lines 4/4 (100.00 %), functions 2/2 (100.00 %), branches 3/3 (100.00 %)"), "{out}");
    assert!(out.contains("all files: lines 7/7 (100.00 %), functions 2/2 (100.00 %), branches 3/3 (100.00 %)"), "{out}");
    // Hits that add up past 64 bits are refused.
    let big = "SF:x.c\nDA:1,18446744073709551615\nend_of_record\nSF:x.c\nDA:1,1\nend_of_record\n";
    let (code, _, err) = cov(big, None, &[]);
    assert_eq!(code, Some(2));
    assert!(err.contains("more than a 64-bit number"), "{err}");
}

#[test]
fn limits_pass_at_the_edge_fail_just_past_it_and_missing_things_are_not_checked() {
    let info = format!("{A}{B}");
    let (code, out, _) = cov(&info, Some("* lines >= 71.42 %\nsrc/a.c lines >= 50 %\na.c lines >= 50%\n* branches >= 33.33 %\n"), &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        * lines >= 71.42 % (limit line 1): 5 of 7, 71.42 %. ") && out.contains("PASS        src/a.c lines >= 50 % (limit line 2): 2 of 4, 50.00 %. 0 points to spare of 50 %"), "{out}");
    assert!(out.contains("PASS        a.c lines >= 50 % (limit line 3)") && out.contains("All 4 checks PASS."), "{out}");
    let (code, out, _) = cov(&info, Some("* lines >= 71.43 %\nsrc/a.c lines >= 50.01 %\n"), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        * lines >= 71.43 % (limit line 1): 5 of 7, 71.42 %. ") && out.contains("points under 71.43 %"), "{out}");
    assert!(out.contains("FAIL        src/a.c lines >= 50.01 % (limit line 2): 2 of 4, 50.00 %. 0.01 points under 50.01 %"), "{out}");
    let (code, out, _) = cov(&info, Some("src/b.c branches >= 50 %\nsrc/zzz.c lines >= 10 %\nsrc/b.c functions >= 1 %\n"), &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("The data has no branches of src/b.c: was branch coverage turned on?") && out.contains("The coverage data has no file src/zzz.c") && out.contains("The data has no functions of src/b.c") && !out.contains("PASS"), "{out}");
    // No branch data at all: the total has nothing to take a percent of.
    let (code, out, _) = cov(B, Some("* branches >= 10 %\n"), &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("The data has no branches of any file"), "{out}");
    // The name of a file that fits two is refused.
    let (code, _, err) = cov(&format!("{A}{}", A.replace("src/a.c", "lib/a.c")), Some("a.c lines >= 1 %\n"), &[]);
    assert_eq!(code, Some(2));
    assert!(err.contains("fits more than one file (lib/a.c, src/a.c)"), "{err}");
    // A full path names it even then.
    let (code, out, _) = cov(&format!("{A}{}", A.replace("src/a.c", "lib/a.c")), Some("lib/a.c lines >= 50 %\n"), &[]);
    assert_eq!(code, Some(0), "{out}");
}

#[test]
fn a_cut_or_damaged_file_is_refused_and_never_counted() {
    let both = format!("{A}{B}");
    let cut = both[..both.len() - "end_of_record\n".len()].to_string();
    let cases: Vec<(String, &str)> = vec![
        (String::new(), "is empty"),
        ("TN:\n".to_string(), "no record in it"),
        (cut, "has no end_of_record. The file is cut off"),
        (A.replace("DA:10,0\n", "DA:10,\n"), "line 12: the hits of DA \"\" is not a whole number"),
        (A.replace("SF:src/a.c\n", ""), "outside a record"),
        (A.replace("SF:src/a.c", "SF:"), "SF has no file name"),
        (format!("SF:a.c\n{A}"), "a new SF"),
        (format!("{A}end_of_record\n"), "end_of_record with no SF"),
        (A.replace("LF:4", "LF:5"), "LF says 5, but the record of src/a.c adds up to 4"),
        (A.replace("LH:2", "LH:3"), "LH says 3"),
        (A.replace("FNH:1", "FNH:2"), "FNH says 2"),
        (A.replace("BRF:3", "BRF:4"), "BRF says 4"),
        (A.replace("BRH:1", "BRH:0"), "BRH says 0"),
        (A.replace("DA:3,5", "DA:3,x"), "the hits of DA \"x\""),
        (A.replace("DA:3,5", "DA:3,-1"), "not a whole number"),
        (A.replace("DA:3,5", "DA:3,1.5"), "not a whole number"),
        (A.replace("DA:3,5", "DA:0,5"), "line number of 0"),
        (A.replace("DA:3,5", "DA:3"), "DA needs a line and hits"),
        (A.replace("BRDA:4,0,0,5", "BRDA:4,0,0,NaN"), "taken of BRDA"),
        (A.replace("BRDA:4,0,0,5", "BRDA:4,0,0"), "BRDA needs"),
        (A.replace("FNDA:5,main", "FNDA:5,nope"), "has no FN line"),
        (A.replace("FN:3,main", "FN:x,main"), "the line of FN"),
        (A.replace("DA:3,5\n", "XX:1\nDA:3,5\n"), "is not a key that this reads"),
        (A.replace("LF:4", "LF:4\nLF:4"), "LF is there twice"),
        (A.replace("FNF:2", "FNL:0,3,5"), "is not a key that this reads"),
    ];
    for (text, want) in &cases {
        let (code, out, err) = cov(text, None, &[]);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{text:?}: {err}");
        assert!(err.contains(want), "{text:?}: wanted {want:?}, got {err}");
    }
    assert_eq!(cov(A, None, &["--nope"]).0, Some(2));
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["coverage", "/no/such/lcov.info"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn bad_limits_are_refused_with_their_line() {
    let cases: Vec<(&str, &str)> = vec![
        ("", "is empty"),
        ("# nothing\n", "no limit in it"),
        ("* lines 80 %\n", "line 1: write a limit as"),
        ("* lines >= 80\n", "needs a % sign"),
        ("* lines >= NaN %\n", "line 1"),
        ("* lines >= 101 %\n", "between 0 and 100"),
        ("* lines >= -1 %\n", "between 0 and 100"),
        ("* lines >= 80,5 %\n", "line 1"),
        ("* cover >= 80 %\n", "write a limit as"),
        ("lines >= 80 %\n", "write a limit as"),
        ("* lines >= 80 %\n* lines >= 90 %\n", "line 2: * lines has a limit already (line 1)"),
        ("src/a.c >= 80 %\n", "write a limit as"),
    ];
    for (text, want) in cases {
        let (code, out, err) = cov(&format!("{A}{B}"), Some(text), &[]);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{text:?}: {err}");
        assert!(err.contains(want), "{text:?}: wanted {want:?}, got {err}");
    }
    let i = file("info", A);
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("coverage").arg(&i).args(["--limits", "/no/such/limits.txt"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let _ = std::fs::remove_file(i);
}

#[test]
fn json_has_the_answers() {
    let (code, out, _) = cov(&format!("{A}{B}"), Some("* lines >= 71.43 %\n"), &["--json"]);
    assert_eq!(code, Some(3), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((v["exit"].as_i64(), v["rows"][0]["answer"].as_str()), (Some(3), Some("FAIL")));
}

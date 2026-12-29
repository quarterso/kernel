//! `kernel-cli rule-class` and `kernel-cli deviations` as programs, on a made-up report of five findings and a made-up rule table
//! (no rule text of any standard is in this file, and the table is not one).
//! Hand sums. The table: nullPointer mandatory; `misra-c2012-1*` advisory; `misra-c2012-17.*` required (the longer star wins for
//! misra-c2012-17.2); misra-c2012-17.7 advisory (the exact line wins over the star); unusedVariable advisory.
//! The five findings: nullPointer, misra-c2012-17.7, misra-c2012-17.2, unusedVariable and weirdRule (no class).
//! - rule-class: mandatory FAILS, required FAILS, the two advisory ones PASS, weirdRule is Not checked: 2 FAILED, 1 Not checked, 2 PASS; exit 3.
//!   By class: 1 mandatory, 1 required, 2 advisory, 1 with no class.
//! - deviations: a record for the mandatory rule FAILS by itself and its finding FAILS; the required finding that a record covers PASSES.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

fn xml(items: &[(&str, &str, u32)]) -> String {
    let mut s = String::from("<?xml version=\"1.0\"?>\n<results version=\"2\">\n<cppcheck version=\"2.99-made-up\"/>\n<errors>\n");
    for (id, file, line) in items {
        s += &format!("<error id=\"{id}\" severity=\"style\" msg=\"made-up text of {id}\"><location file=\"{file}\" line=\"{line}\"/></error>\n");
    }
    s += "</errors>\n</results>\n";
    s
}

const TABLE: &str = "# made-up table, not from a standard\nnullPointer mandatory\nmisra-c2012-1* advisory\nmisra-c2012-17.* required\nmisra-c2012-17.7 advisory\nunusedVariable advisory\n";
const FIVE: [(&str, &str, u32); 5] = [("nullPointer", "src/motor.c", 88), ("misra-c2012-17.7", "src/pid.c", 31), ("misra-c2012-17.2", "src/pid.c", 50), ("unusedVariable", "src/board.c", 12), ("weirdRule", "src/x.c", 1)];

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-cli-rl-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(d: &Path, name: &str, text: &str) -> String {
    std::fs::write(d.join(name), text).unwrap();
    d.join(name).display().to_string()
}

fn cmd(name: &str, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg(name).args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn each_finding_gets_the_class_of_its_rule_and_a_rule_with_no_class_is_not_checked() {
    let d = dir();
    let r = put(&d, "r.xml", &xml(&FIVE));
    let c = put(&d, "c.txt", TABLE);
    let (code, out, err) = cmd("rule-class", &["--classes", &c, "--report", &r]);
    assert_eq!((code, err.as_str()), (Some(3), ""), "{out}");
    assert!(out.contains("FAIL        Rule nullPointer (mandatory): 1 finding: src/motor.c:88. A mandatory rule has no finding allowed"), "{out}");
    assert!(out.contains("PASS        Rule misra-c2012-17.7 (advisory): 1 finding: src/pid.c:31. Advisory: counted, not a failure"), "the exact line wins over the star: {out}");
    assert!(out.contains("FAIL        Rule misra-c2012-17.2 (required): 1 finding: src/pid.c:50"), "the longer star wins: {out}");
    assert!(out.contains("PASS        Rule unusedVariable (advisory)"), "{out}");
    assert!(out.contains("Not checked Rule weirdRule (no class). No class is typed for the rule weirdRule"), "{out}");
    assert!(out.contains("by class: 1 mandatory, 1 required, 2 advisory, 1 with no class"), "{out}");
    assert!(out.contains("2 FAILED:") && out.contains("1 Not checked:") && out.contains("2 PASS."), "{out}");
    // Only advisory findings: exit 0. With one rule that has no class: exit 5.
    let adv = put(&d, "adv.xml", &xml(&[FIVE[1], FIVE[3]]));
    let (code, out, _) = cmd("rule-class", &["--classes", &c, "--report", &adv]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("All 2 checks PASS."), "{out}");
    let adv2 = put(&d, "adv2.xml", &xml(&[FIVE[1], FIVE[4]]));
    let (code, _, _) = cmd("rule-class", &["--classes", &c, "--report", &adv2]);
    assert_eq!(code, Some(5));
    // Many findings of one rule are one line, with the first five places and a count.
    let many: Vec<(&str, &str, u32)> = (1..=7).map(|i| ("nullPointer", "src/m.c", i)).collect();
    let big = put(&d, "big.xml", &xml(&many));
    let (_, out, _) = cmd("rule-class", &["--classes", &c, "--report", &big]);
    assert!(out.contains("7 findings: src/m.c:1, src/m.c:2, src/m.c:3, src/m.c:4, src/m.c:5, and 2 more"), "{out}");
    // A whole report with no finding passes; a cut one does not.
    let none = put(&d, "none.xml", &xml(&[]));
    assert_eq!(cmd("rule-class", &["--classes", &c, "--report", &none]).0, Some(0));
    let cut = put(&d, "cut.xml", &xml(&[FIVE[1]]).replace("</results>\n", ""));
    let (code, out, _) = cmd("rule-class", &["--classes", &c, "--report", &cut]);
    assert_eq!(code, Some(5), "{out}");
    // json
    let (_, out, _) = cmd("rule-class", &["--classes", &c, "--report", &r, "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let rules = v["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 5);
    assert_eq!(rules[0]["class"], "mandatory");
    assert!(rules[4]["class"].is_null());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_deviation_covers_a_required_finding_and_never_a_mandatory_one() {
    let d = dir();
    let r = put(&d, "r.xml", &xml(&FIVE));
    let c = put(&d, "c.txt", TABLE);
    let rec = put(&d, "rec.txt", "# made-up deviations\nmisra-c2012-17.2 | src/pid.c:50 | the return value is checked in the macro | none, the call cannot fail | A. Person | 2026-12-01\nnullPointer | * | p is set by the loader | high | B. Person | 2026-12-02\noldRule | src/gone.c | the file was removed | none | C. Person | 2026-11-30\nweirdRule | src/x.c | odd | low | D. Person | 2026-12-03\n");
    let (code, out, err) = cmd("deviations", &["--classes", &c, "--records", &rec, "--report", &r]);
    assert_eq!((code, err.as_str()), (Some(3), ""), "{out}");
    assert!(out.contains("FAIL        Deviation in line 3 (nullPointer at every file): by B. Person on 2026-12-02. A mandatory rule cannot be deviated"), "{out}");
    assert!(out.contains("FAIL        Rule nullPointer (mandatory)") && out.contains("it cannot be deviated"), "{out}");
    assert!(out.contains("PASS        Rule misra-c2012-17.2 (required): 1 finding: src/pid.c:50. 1 covered by a deviation (line 2 by A. Person on 2026-12-01)"), "{out}");
    assert!(out.contains("Not checked Deviation in line 5 (weirdRule at src/x.c). The rule weirdRule has no class in the classes file"), "{out}");
    assert!(out.contains("Not checked Deviation in line 4 (oldRule at src/gone.c). The rule oldRule has no class"), "{out}");
    assert!(out.contains("Old deviation, line 4: oldRule src/gone.c matches no finding of this report"), "{out}");
    assert!(!out.contains("Old deviation, line 2"), "{out}");
    assert!(out.contains("deviations: 4 written, 1 findings covered, 1 old") || out.contains("deviations: 4 written, 2 findings covered, 1 old"), "{out}");
    // A required rule with two findings: only the one place is covered.
    let two = put(&d, "two.xml", &xml(&[("misra-c2012-17.2", "src/pid.c", 50), ("misra-c2012-17.2", "src/pid.c", 60)]));
    let (code, out, _) = cmd("deviations", &["--classes", &c, "--records", &rec, "--report", &two]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Rule misra-c2012-17.2 (required): 2 findings: src/pid.c:50, src/pid.c:60. 1 with no deviation: src/pid.c:60; 1 covered by a deviation (line 2 by A. Person on 2026-12-01)"), "{out}");
    // A record for a file and no line covers both; a record for another file covers neither.
    let rec2 = put(&d, "rec2.txt", "misra-c2012-17.2 | ./src/pid.c | the same reason | none | A. Person | 2026-12-01\n");
    let (code, out, _) = cmd("deviations", &["--classes", &c, "--records", &rec2, "--report", &two]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("All 1 check PASS."), "{out}");
    let rec3 = put(&d, "rec3.txt", "misra-c2012-17.2 | src/other.c | the same reason | none | A. Person | 2026-12-01\n");
    let (code, out, _) = cmd("deviations", &["--classes", &c, "--records", &rec3, "--report", &two]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("2 with no deviation") || out.contains("2 findings") && out.contains("with no deviation: src/pid.c:50, src/pid.c:60"), "{out}");
    // A record for the required rule that matches nothing, with every finding passing: told, exit 1.
    let ok = put(&d, "ok.xml", &xml(&[FIVE[3]]));
    let (code, out, _) = cmd("deviations", &["--classes", &c, "--records", &rec3, "--report", &ok]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("Old deviation, line 1: misra-c2012-17.2 src/other.c matches no finding") && out.contains("All 1 check PASS."), "{out}");
    // A mandatory rule is not deviated even when nothing is found.
    let man = put(&d, "man.txt", "nullPointer | src/m.c | reason | impact | who | 2026-01-01\n");
    let (code, out, _) = cmd("deviations", &["--classes", &c, "--records", &man, "--report", &ok]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("A mandatory rule cannot be deviated"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_tool_that_is_missing_is_not_checked_here_too() {
    let d = dir();
    let c = put(&d, "c.txt", TABLE);
    let bin = d.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["rule-class", "--classes", &c, "--run", "cppcheck", "src"]).env("PATH", &bin).output().unwrap();
    assert_eq!(out.status.code(), Some(5), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(String::from_utf8_lossy(&out.stdout).contains("is not installed"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn bad_classes_and_records_are_refused_with_their_line() {
    let d = dir();
    let r = put(&d, "r.xml", &xml(&[FIVE[3]]));
    let c = put(&d, "c.txt", TABLE);
    let bad_class: Vec<(&str, &str)> = vec![
        ("nullPointer severe\n", "line 1: the class severe is not known"),
        ("nullPointer\n", "line 1: write RULE CLASS, two words, not 1"),
        ("a mandatory extra\n", "line 1: write RULE CLASS, two words, not 3"),
        ("a mandatory\na advisory\n", "line 2: the rule a is in line 1 already"),
        ("* advisory\n", "a rule of only * would hold"),
        ("a mandatory", "the last line has no line end"),
        ("# only a comment\n", "no rule has a class"),
    ];
    for (i, (text, why)) in bad_class.into_iter().enumerate() {
        let f = put(&d, &format!("bad{i}.txt"), text);
        let (code, out, err) = cmd("rule-class", &["--classes", &f, "--report", &r]);
        assert_eq!(code, Some(2), "{text:?}: {err}");
        assert!(err.contains(why) && out.is_empty(), "{text:?}: {err}");
    }
    let empty = put(&d, "empty.txt", "");
    assert!(cmd("rule-class", &["--classes", &empty, "--report", &r]).2.contains("is empty"));
    let bad_rec: Vec<(&str, &str)> = vec![
        ("a | b | c | d | e\n", "line 1: write RULE | WHERE | REASON | SAFETY IMPACT | WHO | DATE, six fields between |, not 5"),
        ("a | b | c | d | e | f | g\n", "not 7"),
        ("a | b | | d | e | 2026-01-01\n", "the reason is empty"),
        ("a | b | c | | e | 2026-01-01\n", "the safety impact is empty"),
        ("a | b | c | d | | 2026-01-01\n", "the who is empty"),
        ("a | b | c | d | e | 2026-02-30\n", "the date 2026-02-30 is not a day"),
        ("a | b | c | d | e | 2026-1-5\n", "2026-1-5"),
        ("a | b | c | d | e | 05/01/2026\n", "the date 05/01/2026 is not a day"),
        ("a* | b | c | d | e | 2026-01-01\n", "must be one rule exactly"),
        ("a b | b | c | d | e | 2026-01-01\n", "must be one rule exactly"),
        ("a | b | c | d | e | 2026-01-01\na | ./b | c | d | e | 2026-01-02\n", "line 2: the same rule and place are in line 1 already"),
        ("a | b | c | d | e | 2026-01-01", "the last line has no line end"),
        ("# nothing\n", "no deviation is written"),
    ];
    for (i, (text, why)) in bad_rec.into_iter().enumerate() {
        let f = put(&d, &format!("rec{i}.txt"), text);
        let (code, out, err) = cmd("deviations", &["--classes", &c, "--records", &f, "--report", &r]);
        assert_eq!(code, Some(2), "{text:?}: {err}");
        assert!(err.contains(why) && out.is_empty(), "{text:?}: {err}");
    }
    let rec = put(&d, "ok.txt", "a | b | c | d | e | 2026-01-01\n");
    let cases: Vec<(&str, Vec<&str>, &str)> = vec![
        ("rule-class", vec!["--report", &r], "--classes is needed"),
        ("deviations", vec!["--classes", &c, "--report", &r], "--records is needed"),
        ("deviations", vec!["--records", &rec, "--report", &r], "--classes is needed"),
        ("rule-class", vec!["--classes", &c], "--report FILE or --run TOOL is needed"),
        ("rule-class", vec!["--classes", &c, "--report", &r, "--records", &rec], "rule-class has no --records"),
        ("rule-class", vec!["--classes", "/no/such", "--report", &r], "cannot be read"),
    ];
    for (name, args, why) in cases {
        let (code, _, err) = cmd(name, &args);
        assert_eq!(code, Some(2), "{name} {args:?}: {err}");
        assert!(err.contains(why), "{name} {args:?}: {err}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

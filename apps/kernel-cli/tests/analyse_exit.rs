#![cfg(unix)]
//! `kernel-cli analyse` as a program, on made-up reports of cppcheck (XML version 2) and clang-tidy (text), and on small made-up programs
//! called cppcheck and clang-tidy that stand alone on PATH. Nothing here is a real tool's output.
//! Hand sums: the report has 3 findings (nullPointer at src/motor.c:88, unusedVariable at src/board.c:12, a rule at src/pid.c:31).
//! - Nothing triaged: 3 FAILED. With one open, one false alarm and one marked fixed that is still reported: 2 FAIL and 1 PASS.
//! - All three false alarms with a reason: "All 3 checks PASS", exit 0.
//! - The last report had the first two (the first one 8 lines higher): 1 new. A finding is the same when rule, file and text are the same.
//! - The clang-tidy text has 3 lines that look like findings, two of them the same line twice: 2 findings.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const A: (&str, &str, u32, &str) = ("nullPointer", "src/motor.c", 88, "Null pointer dereference: p");
const B: (&str, &str, u32, &str) = ("unusedVariable", "src/board.c", 12, "Unused variable: x &amp; y");
const C: (&str, &str, u32, &str) = ("misra-c2012-17.7", "src/pid.c", 31, "The value returned is not used");

fn xml(items: &[(&str, &str, u32, &str)]) -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<results version=\"2\">\n    <cppcheck version=\"2.99-made-up\"/>\n    <errors>\n");
    for (id, file, line, msg) in items {
        s += &format!("        <error id=\"{id}\" severity=\"style\" msg=\"{msg}\" verbose=\"{msg}\">\n            <location file=\"{file}\" line=\"{line}\" column=\"5\"/>\n        </error>\n");
    }
    s += "    </errors>\n</results>\n";
    s
}

const TIDY: &str = "src/a.c:10:5: warning: variable 'x' is not initialized [cppcoreguidelines-init-variables]
   10 |     int x;
      |         ^
src/a.c:10:5: warning: variable 'x' is not initialized [cppcoreguidelines-init-variables]
src/b.c:4:1: error: use of undeclared identifier 'q' [clang-diagnostic-error]
src/b.c:4:1: note: did you mean 'p'?
2 warnings generated.
";

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-cli-an-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(d: &Path, name: &str, text: &str) -> String {
    std::fs::write(d.join(name), text).unwrap();
    d.join(name).display().to_string()
}

fn an(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("analyse").args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn every_finding_with_no_triage_fails() {
    let d = dir();
    let r = put(&d, "r.xml", &xml(&[A, B, C]));
    let (code, out, err) = an(&["--report", &r]);
    assert_eq!((code, err.as_str()), (Some(3), ""), "{out}");
    assert!(out.contains("FAIL        Finding nullPointer at src/motor.c:88: Null pointer dereference: p. Not triaged: it has no line in the triage file"), "{out}");
    assert!(out.contains("Unused variable: x & y"), "the entity is read: {out}");
    assert!(out.contains("findings: 3") && out.contains("tool: cppcheck 2.99-made-up") && out.contains("triage: 3 untriaged, 0 open, 0 false alarm, 0 marked fixed but still reported"), "{out}");
    assert!(out.contains("3 FAILED:"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn triage_decides_each_finding() {
    let d = dir();
    let r = put(&d, "r.xml", &xml(&[A, B, C]));
    let t = put(&d, "t.txt", "# made-up triage\nopen nullPointer src/motor.c:88\nfalse-alarm unusedVariable src/board.c -- the interrupt reads it, the tool cannot see that\nfixed misra-c2012-17.7 src/pid.c:31 -- fixed in an earlier change\n");
    let (code, out, _) = an(&["--report", &r, "--triage", &t]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Finding nullPointer at src/motor.c:88: Null pointer dereference: p. Open (triage line 2)"), "{out}");
    assert!(out.contains("PASS        Finding unusedVariable at src/board.c:12: Unused variable: x & y. False alarm: the interrupt reads it, the tool cannot see that"), "{out}");
    assert!(out.contains("FAIL        Finding misra-c2012-17.7 at src/pid.c:31") && out.contains("Marked fixed in triage line 4, and the report still has it"), "{out}");
    assert!(out.contains("2 FAILED") && out.contains("1 PASS."), "{out}");
    // All three false alarms with a reason: one with its line, one for the whole file, one with a path that ends the same way.
    let t = put(&d, "t2.txt", "false-alarm nullPointer ./src/motor.c:88 -- p is set by the loader before this runs\nfalse-alarm unusedVariable board.c -- read in an interrupt\nfalse-alarm misra-c2012-17.7 src/pid.c -- the value is checked by the caller\n");
    let (code, out, _) = an(&["--report", &r, "--triage", &t]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("All 3 checks PASS."), "{out}");
    // A line number that is not the finding's line does not hold for it.
    let t = put(&d, "t3.txt", "false-alarm nullPointer src/motor.c:89 -- another line\nfalse-alarm unusedVariable src/board.c -- r\nfalse-alarm misra-c2012-17.7 src/pid.c -- r\n");
    let (code, out, _) = an(&["--report", &r, "--triage", &t]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Finding nullPointer at src/motor.c:88") && out.contains("Old triage line 1: false-alarm nullPointer src/motor.c:89 matches no finding"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_triage_line_that_matches_nothing_is_told_and_a_fixed_one_is_not() {
    let d = dir();
    let r = put(&d, "r.xml", &xml(&[A]));
    let t = put(&d, "t.txt", "false-alarm nullPointer src/motor.c -- r\nfalse-alarm oldRule src/gone.c:5 -- the file was deleted\nfixed alsoOld src/gone.c:9 -- fixed\n");
    let (code, out, _) = an(&["--report", &r, "--triage", &t]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("Old triage line 2: false-alarm oldRule src/gone.c:5 matches no finding") && !out.contains("Old triage line 3"), "{out}");
    assert!(out.contains("All 1 check PASS."), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_finding_that_the_last_report_did_not_have_is_new() {
    let d = dir();
    let last = put(&d, "last.xml", &xml(&[("nullPointer", "src/motor.c", 80, "Null pointer dereference: p"), B, ("goneRule", "src/x.c", 1, "Gone")]));
    let now = put(&d, "now.xml", &xml(&[A, B, C, ("unusedVariable", "src/board.c", 40, "Unused variable: x &amp; y")]));
    let (code, out, _) = an(&["--report", &now, "--last", &last, "--json"]);
    assert_eq!(code, Some(3), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let f = v["findings"].as_array().unwrap();
    let new: Vec<(&str, u64)> = f.iter().filter(|x| x["new"] == true).map(|x| (x["rule"].as_str().unwrap(), x["line"].as_u64().unwrap())).collect();
    // The moved nullPointer is not new. One unusedVariable was in the last report, the second one is new. misra is new.
    assert_eq!(new, vec![("misra-c2012-17.7", 31), ("unusedVariable", 40)], "{out}");
    assert_eq!(v["facts"]["new since the last report"], "2");
    assert_eq!(v["facts"]["in the last report and gone now"], "1");
    let (_, text, _) = an(&["--report", &now, "--last", &last]);
    assert!(text.contains("Not triaged: it has no line in the triage file; new since the last report"), "{text}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_report_that_was_cut_is_never_a_pass() {
    let d = dir();
    let whole = xml(&[A, B]);
    let cut = whole.replace("    </errors>\n</results>\n", "");
    let r = put(&d, "cut.xml", &cut);
    let t = put(&d, "t.txt", "false-alarm nullPointer src/motor.c -- r\nfalse-alarm unusedVariable src/board.c -- r\n");
    let (code, out, _) = an(&["--report", &r, "--triage", &t]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked Report. The report ends before </results>: it was cut off, so findings may be missing"), "{out}");
    // The findings that were read still count: an untriaged one fails.
    let (code, out, _) = an(&["--report", &r]);
    assert_eq!(code, Some(3), "{out}");
    // Cut inside a tag.
    let mid = &whole[..whole.find("src/board.c").unwrap() + 8];
    let r2 = put(&d, "mid.xml", mid);
    let (code, out, _) = an(&["--report", &r2]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("it was cut off"), "{out}");
    // A cut last report: what is new is not known.
    let now = put(&d, "now.xml", &whole);
    let (code, out, _) = an(&["--report", &now, "--last", &r, "--triage", &t]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked New findings. The last report is cut off"), "{out}");
    // No finding in a whole report passes; no finding in a cut one does not.
    let none = put(&d, "none.xml", &xml(&[]));
    let (code, out, _) = an(&["--report", &none]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        Findings: none in the whole report of cppcheck 2.99-made-up"), "{out}");
    let none_cut = put(&d, "nonecut.xml", &xml(&[]).replace("</results>\n", ""));
    let (code, out, _) = an(&["--report", &none_cut]);
    assert_eq!(code, Some(5), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn clang_tidy_text_is_read_and_a_line_that_is_not_a_finding_is_not() {
    let d = dir();
    let r = put(&d, "tidy.txt", TIDY);
    let (code, out, _) = an(&["--report", &r]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("findings: 2") && out.contains("tool: clang-tidy"), "{out}");
    assert!(out.contains("Finding cppcoreguidelines-init-variables at src/a.c:10: variable 'x' is not initialized."), "{out}");
    assert!(out.contains("Finding clang-diagnostic-error at src/b.c:4: use of undeclared identifier 'q'."), "{out}");
    assert!(!out.contains("did you mean"), "a note is not a finding: {out}");
    let t = put(&d, "t.txt", "false-alarm cppcoreguidelines-init-variables src/a.c:10 -- set by the macro\nfalse-alarm clang-diagnostic-error src/b.c -- a test file of the tool\n");
    let (code, out, _) = an(&["--report", &r, "--triage", &t]);
    assert_eq!(code, Some(0), "{out}");
    // A line with no check name has the rule (none).
    let r2 = put(&d, "tidy2.txt", "src/c.c:1:1: warning: something odd\n1 warning generated.\n");
    let (_, out, _) = an(&["--report", &r2]);
    assert!(out.contains("Finding (none) at src/c.c:1: something odd"), "{out}");
    // Whole and clean: the summary line says the tool got to its end.
    let clean = put(&d, "clean.txt", "5 warnings generated.\nSuppressed 5 warnings (5 in non-user code).\n");
    let (code, out, _) = an(&["--report", &clean]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        Findings: none in the whole report of clang-tidy"), "{out}");
    // Text with no finding and no summary is not known to be a report; text with no end of line may be cut.
    let junk = put(&d, "junk.txt", "hello\nworld\n");
    let (code, out, _) = an(&["--report", &junk]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("it is not known that this is a whole clang-tidy report"), "{out}");
    let cut = put(&d, "cut.txt", "src/a.c:10:5: warning: x is bad [bugprone-x]\n3 warnings gener");
    let (code, out, _) = an(&["--report", &cut]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.to_lowercase().contains("the last line has no line end"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

fn script(bin: &Path, name: &str, body: &str) {
    let p = bin.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn run_with(bin: &Path, cwd: &Path, args: &[&str], log: &Path) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("analyse").args(args).env("PATH", bin).env("ARGLOG", log).current_dir(cwd).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn a_tool_on_path_is_run_with_an_argument_list_and_never_a_shell() {
    let d = dir();
    let bin = d.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = d.join("args.log");
    let body = format!("printf '%s\\n' \"$@\" > \"$ARGLOG\"\nprintf '%s\\n' {} >&2\n", ["'<?xml version=\"1.0\"?>'", "'<results version=\"2\">'", "'<cppcheck version=\"9.9\"/>'", "'<errors>'", "'<error id=\"nullPointer\" severity=\"error\" msg=\"Null pointer dereference: p\">'", "'<location file=\"src/motor.c\" line=\"88\"/>'", "'</error>'", "'</errors>'", "'</results>'"].join(" "));
    script(&bin, "cppcheck", &body);
    let t = put(&d, "t.txt", "open nullPointer src/motor.c:88\n");
    let weird = "--suppress=a b;touch PWNED $(echo hi)";
    let (code, out, err) = run_with(&bin, &d, &["--run", "cppcheck", "src", "my dir", "--triage", &t, "--", "--enable=all", weird], &log);
    assert_eq!((code, err.as_str()), (Some(3), ""), "{out}");
    assert!(out.contains("tool: cppcheck 9.9") && out.contains("source: cppcheck run on src my dir") && out.contains("Open (triage line 1)"), "{out}");
    let args = std::fs::read_to_string(&log).unwrap();
    assert_eq!(args.lines().collect::<Vec<_>>(), vec!["--xml", "--xml-version=2", "--enable=all", weird, "src", "my dir"], "{args}");
    assert!(!d.join("PWNED").exists() && !d.join("hi").exists(), "a shell ran the argument");
    // clang-tidy: text on standard output, exit 0.
    script(&bin, "clang-tidy", "printf '%s\\n' 'src/a.c:3:1: warning: odd [bugprone-odd]' '1 warning generated.'\n");
    let (code, out, _) = run_with(&bin, &d, &["--run", "clang-tidy", "src/a.c", "--json"], &log);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("\"bugprone-odd\""), "{out}");
    // A clean clang-tidy run writes nothing, and exit 0 says it ended.
    script(&bin, "clang-tidy", "exit 0\n");
    let (code, out, _) = run_with(&bin, &d, &["--run", "clang-tidy", "src/a.c"], &log);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        Findings: none in the whole report of clang-tidy"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_tool_that_is_missing_or_does_not_run_is_not_checked_and_never_a_pass() {
    let d = dir();
    let bin = d.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = d.join("args.log");
    // Not installed.
    let (code, out, _) = run_with(&bin, &d, &["--run", "cppcheck", "src"], &log);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked Analysis. Cppcheck is not installed (it is not on PATH), so nothing was analysed"), "{out}");
    let (code, out, _) = run_with(&bin, &d, &["--run", "clang-tidy", "src"], &log);
    assert_eq!(code, Some(5), "{out}");
    // A file on PATH that is not executable is not the tool.
    std::fs::write(bin.join("cppcheck"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(bin.join("cppcheck"), std::fs::Permissions::from_mode(0o644)).unwrap();
    let (code, out, _) = run_with(&bin, &d, &["--run", "cppcheck", "src"], &log);
    assert_eq!(code, Some(5), "{out}");
    // cppcheck with no XML, clang-tidy that cannot read its database, a killed tool, a cut XML.
    script(&bin, "cppcheck", "printf '%s\\n' 'cppcheck: error: no such file' >&2\nexit 1\n");
    let (code, out, _) = run_with(&bin, &d, &["--run", "cppcheck", "src"], &log);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.to_lowercase().contains("cppcheck gave no xml report (exit 1): cppcheck: error: no such file"), "{out}");
    script(&bin, "clang-tidy", "printf '%s\\n' 'Error while trying to load a compilation database' >&2\nexit 1\n");
    let (code, out, _) = run_with(&bin, &d, &["--run", "clang-tidy", "src"], &log);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.to_lowercase().contains("clang-tidy ended with exit 1 and no finding that explains it: error while trying to load a compilation database"), "{out}");
    // A file that is not in the database is passed over with exit 0: nothing was looked at.
    script(&bin, "clang-tidy", "printf '%s\\n' 'Skipping /p/src/b.c. Compile command not found.' >&2\nexit 0\n");
    let (code, out, _) = run_with(&bin, &d, &["--run", "clang-tidy", "src/b.c"], &log);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("did not look at every file: Skipping /p/src/b.c.") && !out.contains("PASS "), "{out}");
    script(&bin, "clang-tidy", "exit 139\n");
    let (code, out, _) = run_with(&bin, &d, &["--run", "clang-tidy", "src"], &log);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.to_lowercase().contains("clang-tidy ended with exit 139"), "{out}");
    script(&bin, "cppcheck", "printf '%s\\n' '<results version=\"2\">' '<errors>' >&2\nexit 0\n");
    let (code, out, _) = run_with(&bin, &d, &["--run", "cppcheck", "src"], &log);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("it was cut off") && out.contains("(cppcheck exit 0)"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn add_new_writes_an_open_line_for_each_finding_the_file_lacks() {
    let d = dir();
    let r = put(&d, "r.xml", &xml(&[A, B, C]));
    let t = d.join("triage.txt").display().to_string();
    let (code, out, _) = an(&["--report", &r, "--triage", &t, "--add-new"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("--add-new: 3 open lines were added to"), "{out}");
    assert_eq!(std::fs::read_to_string(&t).unwrap(), "open nullPointer src/motor.c:88\nopen unusedVariable src/board.c:12\nopen misra-c2012-17.7 src/pid.c:31\n");
    // The file is read next time: the findings are open, and nothing is added twice.
    let (code, out, _) = an(&["--report", &r, "--triage", &t, "--add-new"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("Open (triage line 2)") && out.contains("every finding has a line in"), "{out}");
    assert_eq!(std::fs::read_to_string(&t).unwrap().lines().count(), 3);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn bad_input_is_refused_with_a_reason() {
    let d = dir();
    let r = put(&d, "r.xml", &xml(&[A]));
    let v1 = put(&d, "v1.xml", "<?xml version=\"1.0\"?>\n<results version=\"1\">\n</results>\n");
    let nores = put(&d, "nores.xml", "<?xml version=\"1.0\"?>\n<other/>\n");
    let empty = put(&d, "empty.txt", "");
    let t_state = put(&d, "t1.txt", "maybe nullPointer src/a.c -- r\n");
    let t_noreason = put(&d, "t2.txt", "false-alarm nullPointer src/a.c\n");
    let t_dup = put(&d, "t3.txt", "open nullPointer src/a.c:3\nopen nullPointer ./src/a.c:3\n");
    let t_words = put(&d, "t4.txt", "open nullPointer\n");
    let t_cut = put(&d, "t5.txt", "open nullPointer src/a.c:3");
    let t_emptyreason = put(&d, "t6.txt", "false-alarm nullPointer src/a.c --\n");
    let missing = d.join("missing.txt").display().to_string();
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec![], "--report FILE or --run TOOL is needed"),
        (vec!["--report", &r, "--run", "cppcheck", "src"], "give --report or --run, not both"),
        (vec!["--run", "cppcheck"], "--run needs the PATHs to analyse"),
        (vec!["--run", "gcc", "src"], "--run gcc: write cppcheck or clang-tidy"),
        (vec!["--report", &r, "stray.c"], "PATHs go with --run"),
        (vec!["--report", &r, "--", "--enable=all"], "a saved report is not run"),
        (vec!["--report", &r, "--format", "gcc"], "--format gcc: write cppcheck or clang-tidy"),
        (vec!["--report", &v1], "only version 2 is read"),
        (vec!["--report", &nores], "no <results> element"),
        (vec!["--report", &empty], "is empty"),
        (vec!["--report", &r, "--format", "clang-tidy", "--triage", &t_state], "the state maybe is not known"),
        (vec!["--report", &r, "--triage", &t_state], "the state maybe is not known"),
        (vec!["--report", &r, "--triage", &t_noreason], "a false-alarm needs its reason"),
        (vec!["--report", &r, "--triage", &t_emptyreason], "a false-alarm needs its reason"),
        (vec!["--report", &r, "--triage", &t_dup], "the same finding is in line 1 already"),
        (vec!["--report", &r, "--triage", &t_words], "write STATE RULE FILE"),
        (vec!["--report", &r, "--triage", &t_cut], "the last line has no line end"),
        (vec!["--report", &r, "--triage", &missing], "no such file. Make it with --add-new"),
        (vec!["--report", &r, "--add-new"], "--add-new needs --triage FILE"),
        (vec!["--report", &r, "--last", &missing], "cannot be read"),
        (vec!["--report", &r, "--wat"], "not an option of this command"),
        (vec!["--report", &r, "--triage"], "--triage needs a value"),
        (vec!["--report", &r, "--triage", &t_words, "--triage", &t_words], "--triage is given twice"),
    ];
    for (args, why) in cases {
        let (code, out, err) = an(&args);
        assert_eq!(code, Some(2), "{args:?}: {err} {out}");
        assert!(err.contains(why), "{args:?}: {err}");
        assert!(out.is_empty(), "{args:?}: {out}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// clang-tidy text has no end marker. A saved report that was cut between two lines looks whole, so without a sign of its end it is no PASS.
#[test]
fn a_saved_clang_tidy_text_with_no_sign_of_its_end_is_not_checked() {
    let d = dir();
    let one = "src/a.c:10:5: warning: x is bad [bugprone-x]\n";
    let t = put(&d, "t.txt", "false-alarm bugprone-x src/a.c:10 -- looked at, it cannot happen\n");
    let r = put(&d, "no-end.txt", one);
    let (code, out, _) = an(&["--report", &r, "--triage", &t]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("end of the report"), "{out}");
    for end in ["end of the report\n", "1 warning generated.\n"] {
        let r = put(&d, "end.txt", &format!("{one}{end}"));
        let (code, out, _) = an(&["--report", &r, "--triage", &t]);
        assert_eq!(code, Some(0), "{out}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

// The count stands first, as with `> r.txt 2>&1`: one of two findings is not a whole report.
#[test]
fn a_clang_tidy_text_with_fewer_findings_than_it_counts_is_not_whole() {
    let d = dir();
    let one = "src/a.c:10:5: warning: x is bad [bugprone-x]\n";
    let two = "src/a.c:12:5: warning: y is bad [bugprone-y]\n";
    let t = put(&d, "t.txt", "false-alarm bugprone-x src/a.c:10 -- looked at\nfalse-alarm bugprone-y src/a.c:12 -- looked at\n");
    let cut = put(&d, "cut.txt", &format!("2 warnings generated.\n{one}"));
    let (code, out, _) = an(&["--report", &cut, "--triage", &t]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("may be cut short"), "{out}");
    let whole = put(&d, "whole.txt", &format!("2 warnings generated.\n{one}{two}"));
    let (code, out, _) = an(&["--report", &whole, "--triage", &t]);
    assert_eq!(code, Some(0), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

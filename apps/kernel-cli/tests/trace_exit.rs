//! `kernel-cli trace` as a program, on a made-up project (two requirements, a code file with two functions, a test file with two tests).
//! By hand: with every link good there are 2 requirement lines and 1 line of tests with no requirement, so "All 3 checks PASS."
//! A name is found only as a whole word: `brake_of` is inside `brake_off` and is not found, nor is `off_in_10ms` in `test_off_in_10ms`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const BRAKE_C: &str = "/* made-up code */\nvoid brake_off(void) {}\nint watchdog_feed(void) { return 0; }\n";
const TEST_C: &str = "/* made-up tests */\nvoid test_off_in_10ms(void) {}\nvoid test_feed(void) {}\n";
const REQS: &str = "id,text\nREQ-1,Brake off within 10 ms of a fault\nREQ-2,Watchdog fed by the main loop only\n";
const LINKS: &str = "requirement,kind,target\nREQ-1,code,src/brake.c::brake_off\nREQ-1,test,tests/test_brake.c::test_off_in_10ms\nREQ-2,code,src/brake.c::watchdog_feed\nREQ-2,test,tests/test_brake.c::test_feed\n";
const LIST: &str = "# the tests that exist\ntest_off_in_10ms\n\ntest_feed\n";

fn project(extra: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kernel-cli-tr-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    for (rel, text) in [("src/brake.c", BRAKE_C), ("tests/test_brake.c", TEST_C)].iter().chain(extra.iter()) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

fn tr(dir: &Path, reqs: &str, links: &str, args: &[&str]) -> (Option<i32>, String, String) {
    std::fs::write(dir.join("requirements.csv"), reqs).unwrap();
    std::fs::write(dir.join("links.csv"), links).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("trace").arg(dir.join("requirements.csv")).arg("--links").arg(dir.join("links.csv")).args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn with_list(dir: &Path) -> String {
    std::fs::write(dir.join("tests.txt"), LIST).unwrap();
    dir.join("tests.txt").display().to_string()
}

fn with_results(dir: &Path, text: &str) -> String {
    std::fs::write(dir.join("results.csv"), text).unwrap();
    dir.join("results.csv").display().to_string()
}

#[test]
fn every_requirement_linked_to_code_and_to_a_test_passes() {
    let dir = project(&[]);
    let list = with_list(&dir);
    let (code, out, err) = tr(&dir, REQS, LINKS, &["--tests-list", list.as_str()]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("PASS        Requirement REQ-1: line 2: code src/brake.c::brake_off; test tests/test_brake.c::test_off_in_10ms"), "{out}");
    assert!(out.contains("PASS        Requirement REQ-2: line 3: code src/brake.c::watchdog_feed; test tests/test_brake.c::test_feed"), "{out}");
    assert!(out.contains("PASS        Tests with no requirement: none of 2 tests") && out.contains("All 3 checks PASS."), "{out}");
    assert!(out.contains("requirements: 2") && out.contains("links: 4 (2 code, 2 test)"), "{out}");
    assert!(out.contains("No --results file: the links are checked, and not whether the tests pass."), "{out}");
    // Without a list of the tests, the tests with no requirement are not known.
    let (code, out, _) = tr(&dir, REQS, LINKS, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Tests with no requirement. Neither --tests-list nor --results was given"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_link_and_a_requirement_with_no_links_fail() {
    let dir = project(&[]);
    let list = with_list(&dir);
    let no_test = "requirement,kind,target\nREQ-1,code,src/brake.c::brake_off\nREQ-1,test,tests/test_brake.c::test_off_in_10ms\nREQ-2,code,src/brake.c::watchdog_feed\n";
    let (code, out, _) = tr(&dir, REQS, no_test, &["--tests-list", list.as_str()]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Requirement REQ-2: line 3: no test is linked"), "{out}");
    assert!(out.contains("FAIL        Tests with no requirement: 1 of 2 tests: test_feed"), "{out}");
    let (code, out, _) = tr(&dir, &format!("{REQS}REQ-3,Nothing is linked to this\n"), LINKS, &["--tests-list", list.as_str()]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Requirement REQ-3: line 4: no code is linked; no test is linked"), "{out}");
    let no_code = "requirement,kind,target\nREQ-1,test,tests/test_brake.c::test_off_in_10ms\nREQ-2,code,src/brake.c::watchdog_feed\nREQ-2,test,tests/test_brake.c::test_feed\n";
    let (code, out, _) = tr(&dir, REQS, no_code, &["--tests-list", list.as_str()]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Requirement REQ-1: line 2: no code is linked"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_dangling_link_fails_and_counts_as_no_link() {
    let dir = project(&[]);
    let list = with_list(&dir);
    for (target, why) in [
        ("src/gone.c::brake_off", "the file src/gone.c is not there"),
        ("src/brake.c::brake_on", "the name brake_on is not in src/brake.c"),
        ("src/brake.c::brake_of", "the name brake_of is not in src/brake.c"),
        ("src/brake.c::rake_off", "the name rake_off is not in src/brake.c"),
        ("src", "src is not a file"),
    ] {
        let links = format!("requirement,kind,target\nREQ-1,code,{target}\nREQ-1,test,tests/test_brake.c::test_off_in_10ms\nREQ-2,code,src/brake.c::watchdog_feed\nREQ-2,test,tests/test_brake.c::test_feed\n");
        let (code, out, _) = tr(&dir, REQS, &links, &["--tests-list", list.as_str()]);
        assert_eq!(code, Some(3), "{target}: {out}");
        assert!(out.contains("FAIL        Link in line 2 of links.csv: ") && out.to_lowercase().contains(&why.to_lowercase()), "{target}: {out}");
        assert!(out.contains("FAIL        Requirement REQ-1: line 2: no code is linked"), "{target}: {out}");
    }
    // A link to a requirement that is not in the file.
    let links = format!("{LINKS}REQ-9,test,tests/test_brake.c::test_feed\n");
    let (code, out, _) = tr(&dir, REQS, &links, &["--tests-list", list.as_str()]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Link in line 6 of links.csv: REQ-9 to tests/test_brake.c::test_feed. The requirement REQ-9 is not in requirements.csv"), "{out}");
    // A file with no name is found when the file is there; a path from --root works.
    let links = "requirement,kind,target\nREQ-1,code,src/brake.c\nREQ-1,test,tests/test_brake.c::test_off_in_10ms\nREQ-2,code,src/brake.c::watchdog_feed\nREQ-2,test,tests/test_brake.c::test_feed\n";
    let sub = dir.join("docs");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("links.csv"), links).unwrap();
    std::fs::write(dir.join("requirements.csv"), REQS).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("trace").arg(dir.join("requirements.csv")).arg("--links").arg(sub.join("links.csv")).arg("--root").arg(&dir).arg("--tests-list").arg(&list).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stdout));
    // Without --root the targets are read from the folder of the links file, which has no src.
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("trace").arg(dir.join("requirements.csv")).arg("--links").arg(sub.join("links.csv")).arg("--tests-list").arg(&list).output().unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", String::from_utf8_lossy(&out.stdout));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tests_with_no_requirement_are_told_from_the_list_and_from_the_results() {
    let dir = project(&[]);
    std::fs::write(dir.join("tests.txt"), format!("{LIST}test_unlinked\n")).unwrap();
    let listed = dir.join("tests.txt").display().to_string();
    let (code, out, _) = tr(&dir, REQS, LINKS, &["--tests-list", listed.as_str()]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Tests with no requirement: 1 of 3 tests: test_unlinked. No link names these tests"), "{out}");
    let results = with_results(&dir, "test,result\ntest_off_in_10ms,pass\nsuite::test_feed,pass\nsuite::test_orphan,pass\n");
    let (code, out, _) = tr(&dir, REQS, LINKS, &["--results", results.as_str()]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Tests with no requirement: 1 of 3 tests: test_orphan"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_results_are_held_against_the_linked_tests() {
    let dir = project(&[]);
    let list = with_list(&dir);
    let results = with_results(&dir, "test,result\nbrake::test_off_in_10ms,pass\nbrake::test_feed,pass\n");
    let (code, out, _) = tr(&dir, REQS, LINKS, &["--results", results.as_str(), "--tests-list", list.as_str()]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        Requirement REQ-1: line 2: code src/brake.c::brake_off; test tests/test_brake.c::test_off_in_10ms passed"), "{out}");
    assert!(!out.contains("No --results file"), "{out}");
    let failing = with_results(&dir, "test,result\nbrake::test_off_in_10ms,pass\nbrake::test_feed,FAIL\n");
    let (code, out, _) = tr(&dir, REQS, LINKS, &["--results", failing.as_str(), "--tests-list", list.as_str()]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Requirement REQ-2: line 3: tests/test_brake.c::test_feed failed"), "{out}");
    assert!(out.contains("PASS        Requirement REQ-1"), "{out}");
    let skipped = with_results(&dir, "test,result\nbrake::test_off_in_10ms,pass\nbrake::test_feed,skip\n");
    let (code, out, _) = tr(&dir, REQS, LINKS, &["--results", skipped.as_str(), "--tests-list", list.as_str()]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Requirement REQ-2. Line 3: tests/test_brake.c::test_feed was skipped"), "{out}");
    let missing = with_results(&dir, "test,result\nbrake::test_off_in_10ms,pass\n");
    let (code, out, _) = tr(&dir, REQS, LINKS, &["--results", missing.as_str(), "--tests-list", list.as_str()]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Requirement REQ-2. Line 3: no result for test_feed"), "{out}");
    // Two cases with one name: the worst stands and it is said when both passed.
    let twice = with_results(&dir, "test,result\nbrake::test_off_in_10ms,pass\na::test_feed,pass\nb::test_feed,pass\n");
    let (code, out, _) = tr(&dir, REQS, LINKS, &["--results", twice.as_str(), "--tests-list", list.as_str()]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("test_feed has 2 cases in the results and the worst one counts"), "{out}");
    let twice = with_results(&dir, "test,result\nbrake::test_off_in_10ms,pass\na::test_feed,pass\nb::test_feed,fail\n");
    let (code, out, _) = tr(&dir, REQS, LINKS, &["--results", twice.as_str(), "--tests-list", list.as_str()]);
    assert_eq!(code, Some(3), "{out}");
    // A test link with a file and no name names no test, so no result is matched.
    let links = "requirement,kind,target\nREQ-1,code,src/brake.c::brake_off\nREQ-1,test,tests/test_brake.c\nREQ-2,code,src/brake.c::watchdog_feed\nREQ-2,test,tests/test_brake.c::test_feed\n";
    // The results of above are still in the file: a::test_feed and b::test_feed are two tests, so three exist.
    let (code, out, _) = tr(&dir, REQS, links, &["--results", twice.as_str(), "--tests-list", list.as_str()]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("1 of 3 tests: test_off_in_10ms"), "{out}");
    let results = with_results(&dir, "test,result\nbrake::test_off_in_10ms,pass\nbrake::test_feed,pass\n");
    let (code, out, _) = tr(&dir, REQS, links, &["--results", results.as_str(), "--tests-list", list.as_str()]);
    assert_eq!(code, Some(3), "test_off_in_10ms is then named by no link, which fails: {out}");
    assert!(out.contains("names no test, only a file") && out.contains("1 of 2 tests: test_off_in_10ms"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn junit_results_are_read_by_the_last_part_of_the_name() {
    let dir = project(&[]);
    let list = with_list(&dir);
    let xml = "<testsuite name=\"s\">\n<testcase classname=\"brake\" name=\"test_off_in_10ms\"/>\n<testcase classname=\"brake\" name=\"test_feed\"><failure message=\"x\"/></testcase>\n</testsuite>\n";
    std::fs::write(dir.join("junit.xml"), xml).unwrap();
    let (code, out, _) = tr(&dir, REQS, LINKS, &["--results", &dir.join("junit.xml").display().to_string(), "--tests-list", list.as_str()]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Requirement REQ-2: line 3: tests/test_brake.c::test_feed failed") && out.contains("PASS        Requirement REQ-1"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_json_has_the_rows_and_the_exit() {
    let dir = project(&[]);
    let list = with_list(&dir);
    let (code, out, _) = tr(&dir, REQS, LINKS, &["--tests-list", &list, "--json"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("\"exit\": 0") && out.contains("\"what\": \"Requirement REQ-1\"") && out.contains("\"requirements\": \"2\""), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bad_input_is_refused_with_the_reason() {
    let dir = project(&[]);
    let list = with_list(&dir);
    let results = with_results(&dir, "test,result\ntest_feed,pass\n");
    let _ = results;
    let req_cases: Vec<(&str, &str)> = vec![
        ("name,text\nREQ-1,x\n", "the heading has no column id"),
        ("id,text\nREQ-1,x\nREQ-1,y\n", "the id REQ-1 is already in line 2"),
        ("id,text\nREQ 1,x\n", "is not an id"),
        ("id,text\n,x\n", "is not an id"),
        ("id,text\nREQ-1,x", "no line end"),
        ("id,text\n", "a heading and no rows"),
        ("id,text\nREQ-1,brake, then stop\n", "3 cells"),
        ("id,text\nREQ-1,\"x\"\n", "quotes are not read"),
        ("", "is empty"),
    ];
    for (reqs, want) in req_cases {
        let (code, out, err) = tr(&dir, reqs, LINKS, &["--tests-list", list.as_str()]);
        assert_eq!(code, Some(2), "{reqs:?}: {out}");
        assert!(out.is_empty() && err.contains(want), "{reqs:?} wants {want}: {err}");
    }
    let link_cases: Vec<(&str, &str)> = vec![
        ("requirement,kind\nREQ-1,code\n", "the heading must be requirement,kind,target"),
        ("requirement,kind,target\nREQ-1,unit,src/brake.c\n", "the kind \"unit\" is not code or test"),
        ("requirement,kind,target\nREQ-1,code,\n", "a cell is empty"),
        ("requirement,kind,target\nREQ-1,code,src/brake.c\nREQ-1,code,src/brake.c\n", "the same link as line 2"),
        ("requirement,kind,target\nREQ-1,code,::brake_off\n", "an empty file or name"),
        ("requirement,kind,target\nREQ-1,code,src/brake.c::\n", "an empty file or name"),
        ("requirement,kind,target\nREQ-1,code,src/brake.c", "no line end"),
        ("requirement,kind,target\n", "a heading and no rows"),
    ];
    for (links, want) in link_cases {
        let (code, out, err) = tr(&dir, REQS, links, &["--tests-list", list.as_str()]);
        assert_eq!(code, Some(2), "{links:?}: {out}");
        assert!(out.is_empty() && err.contains(want), "{links:?} wants {want}: {err}");
    }
    // Results and lists that cannot be read.
    for (res, want) in [("a,b\n1,2\n", "the heading is not test,result"), ("test,result\nx,maybe\n", "is not pass, fail or skip"), ("test,result\n,pass\n", "the test has no name"), ("garbage", "no line end"), ("<testcase></testcase>", "a test case has no name"), ("<testcase>", "is cut short")] {
        let r = with_results(&dir, res);
        let (code, out, err) = tr(&dir, REQS, LINKS, &["--results", r.as_str()]);
        assert_eq!(code, Some(2), "{res:?}: {out}");
        assert!(out.is_empty() && err.contains(want), "{res:?} wants {want}: {err}");
    }
    std::fs::write(dir.join("empty-list.txt"), "# nothing\n").unwrap();
    let empty = dir.join("empty-list.txt").display().to_string();
    let (code, _, err) = tr(&dir, REQS, LINKS, &["--tests-list", empty.as_str()]);
    assert_eq!((code, err.contains("no test names")), (Some(2), true), "{err}");
    // Options.
    let (code, _, err) = tr(&dir, REQS, LINKS, &["--root", "/no/such/folder"]);
    assert_eq!((code, err.contains("is not a folder")), (Some(2), true), "{err}");
    let (code, _, err) = tr(&dir, REQS, LINKS, &["--no-such"]);
    assert_eq!((code, err.contains("is not an option of this command")), (Some(2), true), "{err}");
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("trace").arg(dir.join("requirements.csv")).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--links is needed"));
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("trace").arg(dir.join("requirements.csv")).arg("--links").arg("/no/such/links.csv").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot be read"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `brake_off` was taken out and only a comment still says its name: nothing of the code is linked to REQ-1.
#[test]
fn a_name_in_a_comment_is_not_the_function() {
    let dir = project(&[]);
    let list = with_list(&dir);
    for gone in ["// void brake_off(void) was moved to the driver\nint watchdog_feed(void) { return 0; }\n", "/* brake_off\n * brake_off() */\nint watchdog_feed(void) { return 0; }\n"] {
        std::fs::write(dir.join("src/brake.c"), gone).unwrap();
        let (code, out, err) = tr(&dir, REQS, LINKS, &["--tests-list", list.as_str()]);
        assert_eq!(code, Some(3), "{out}{err}");
        assert!(out.contains("he name brake_off is not in src/brake.c") && out.contains("FAIL        Requirement REQ-1: line 2: no code is linked"), "{out}");
    }
    // The function with a comment beside it, and one behind a text with two slashes.
    std::fs::write(dir.join("src/brake.c"), "const char *u = \"http://x\"; void brake_off(void) {} // brake\nint watchdog_feed(void) { return 0; }\n").unwrap();
    let (code, out, err) = tr(&dir, REQS, LINKS, &["--tests-list", list.as_str()]);
    assert_eq!(code, Some(0), "{out}{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The suite counts an error of its set-up and both cases passed: which test it was of is not known, so no requirement passes.
#[test]
fn an_error_that_only_the_suite_counts_passes_no_requirement() {
    let dir = project(&[]);
    let run = |errors: &str| format!("<testsuite tests=\"2\" failures=\"0\" errors=\"{errors}\"><testcase classname=\"test_brake\" name=\"test_off_in_10ms\"/><testcase classname=\"test_brake\" name=\"test_feed\"/></testsuite>\n");
    let results = with_results(&dir, &run("1"));
    let (code, out, err) = tr(&dir, REQS, LINKS, &["--results", results.as_str()]);
    assert_eq!((code, out.as_str()), (Some(2), ""), "{err}");
    assert!(err.contains("counts 1 failure(s) or error(s) that no test case in it shows"), "{err}");
    let results = with_results(&dir, &run("0"));
    let (code, out, err) = tr(&dir, REQS, LINKS, &["--results", results.as_str()]);
    assert_eq!(code, Some(0), "{out}{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same in Rust and in Python: a line that is all comment is no code. The name in code beside a comment is found.
#[test]
fn a_name_in_a_comment_of_rust_or_python_is_not_the_function() {
    let dir = project(&[]);
    let list = with_list(&dir);
    for (file, gone, there) in [("src/brake.rs", "    // fn brake_off() was moved\n", "/// Lets go.\nfn brake_off() {} // now\n"), ("src/brake.py", "    # def brake_off(): was moved\n", "def brake_off():  # now\n    pass\n")] {
        let links = LINKS.replace("src/brake.c::brake_off", &format!("{file}::brake_off"));
        for (text, want) in [(gone, 3), (there, 0)] {
            std::fs::write(dir.join(file), text).unwrap();
            let (code, out, err) = tr(&dir, REQS, &links, &["--tests-list", list.as_str()]);
            assert_eq!(code, Some(want), "{file} {text}: {out}{err}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

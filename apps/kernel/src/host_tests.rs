//! Unit tests of firmware logic on the host (row 89): `kernel-cli host-tests --repo FOLDER [--build FOLDER]`.
//!
//! A CMake project is configured, built and run with `ctest --output-junit`, so what is tested is what stands in the
//! folder now. It runs the project's own programs, so the folder must be trusted. A test that was skipped, disabled or
//! not run is Not checked, also one in which Unity, GoogleTest or CppUTest left cases out, and one in which they counted a
//! failure fails though its program ended with 0. A test that is meant to fail (WILL_FAIL, or a PASS_REGULAR_EXPRESSION that
//! asks for the failure) passes with its failures. CTest is told to keep all that a test printed; where
//! it cut the output anyway, the count of ignored cases may be lost, so that test is Not checked too.

use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};

use quarter_trials::inner::{Held, Inner, Meant, meant};

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli host-tests --repo FOLDER [--build FOLDER] [--json]\n\n  --build  where CMake builds (default FOLDER/build-host)\n\nExit 0 all pass, 3 a test or the build failed, 5 something was not run, 2 bad input.";

fn step(what: &str, c: &mut Command) -> Result<Option<String>, String> {
    let o = c.stdin(Stdio::null()).output().map_err(|e| format!("{what} could not start: {e}"))?;
    let said = String::from_utf8_lossy(&o.stderr).into_owned() + &String::from_utf8_lossy(&o.stdout);
    Ok((!o.status.success()).then(|| said.lines().find(|l| l.to_lowercase().contains("error")).unwrap_or("no message").trim().to_string()))
}

fn fail(what: &str, found: String) -> Line {
    Line::new(verdict(what, None, found, None, None, "", answer(false)), "")
}

/// More than any test prints: CTest keeps 1024 bytes of a passed test by default, which drops Unity's last line.
const KEEP: &str = "100000000";

/// The test cases of CTest's JUnit report: a line for each that is not a clean pass, the passed ones and all of them.
/// `other` has the tests that are meant to pass in another way than by an end with 0.
fn judge(report: &str, other: &HashMap<String, Meant>) -> (Vec<Line>, usize, usize) {
    let mut lines = vec![];
    let (mut passed, mut ran) = (0, 0);
    for case in report.split("<testcase ").skip(1) {
        let attr = |k: &str| case.split(&format!("{k}=\"")).nth(1).and_then(|v| v.split('"').next()).unwrap_or("").to_string();
        let body = case.split("</testcase>").next().unwrap_or("");
        let (name, status) = (attr("name"), attr("status"));
        ran += 1;
        // CTest knows how the program ended. What the library in it counted (Unity, GoogleTest, CppUTest) is read here.
        let printed = crate::deps::printed(body);
        let held = other.get(&name).cloned().unwrap_or_default().held(&Inner::of(printed));
        if status == "fail" || body.contains("<failure") {
            let why = printed.lines().find(|l| l.contains(":FAIL")).map_or(String::new(), |l| format!(": {}", l.trim()));
            lines.push(fail(&format!("Test {name}"), format!("failed{why}")));
        } else if status != "run" || body.contains("<skipped") {
            lines.push(Line::open(&format!("Test {name}"), format!("not run ({status})")));
        } else if let Held::Failed(why) = held {
            lines.push(fail(&format!("Test {name}"), why));
        } else if let Held::Open(why) = held {
            lines.push(Line::open(&format!("Test {name}"), why));
        } else if body.contains("since it exceeds the threshold of") {
            lines.push(Line::open(&format!("Test {name}"), "passed, but CTest cut what it printed, so a count of ignored cases may be lost"));
        } else {
            passed += 1;
        }
    }
    (lines, passed, ran)
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo", "build"], &["json"], USAGE)?;
    o.files(0, USAGE)?;
    let root = std::path::absolute(o.need("repo", USAGE)?).map_err(|e| e.to_string())?;
    if !root.join("CMakeLists.txt").is_file() {
        return Err(format!("{} has no CMakeLists.txt: this command runs CMake host tests (CTest)", root.display()));
    }
    let build = std::path::absolute(o.one("build")?.map_or_else(|| root.join("build-host"), |b| Path::new(b).to_path_buf())).map_err(|e| e.to_string())?;
    crate::run_task::trusted(&root)?;
    let junit = build.join("kernel-host-tests.xml");
    let _ = std::fs::remove_file(&junit);
    let mut lines = vec![];
    let broke = match step("cmake", Command::new("cmake").arg("-S").arg(&root).arg("-B").arg(&build))? {
        Some(e) => Some(("Configure", e)),
        None => step("cmake --build", Command::new("cmake").arg("--build").arg(&build).args(["-j", "4"]))?.map(|e| ("Build", e)),
    };
    let mut facts = vec![("build folder".to_string(), build.display().to_string())];
    if let Some((what, e)) = broke {
        lines.push(fail(what, format!("failed, so no test was run: {e}")));
    } else {
        let status = Command::new("ctest").arg("--test-dir").arg(&build).arg("--output-junit").arg(&junit).args(["--test-output-size-passed", KEEP, "--test-output-size-failed", KEEP]).stdin(Stdio::null()).output().map_err(|e| format!("ctest could not start: {e}"))?.status;
        match std::fs::read_to_string(&junit) {
            Err(_) => lines.push(Line::open("Tests", "ctest wrote no report")),
            Ok(text) => {
                // An older CTest gives no such list: then no test is excused.
                let list = Command::new("ctest").arg("--test-dir").arg(&build).arg("--show-only=json-v1").stdin(Stdio::null()).output().map(|o| meant(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default();
                let (found, passed, ran) = judge(&text, &list);
                lines.extend(found);
                facts.push(("tests".into(), format!("{passed} passed of {ran}")));
                if ran == 0 {
                    lines.push(Line::open("Tests", "the project has no test (add_test)"));
                } else if lines.is_empty() && status.success() {
                    lines.push(Line::new(verdict("Tests", None, format!("all {passed} passed, built from the files as they are"), None, None, "", answer(true)), ""));
                } else if lines.is_empty() {
                    lines.push(Line::open("Tests", "ctest ended with an error that no test explains"));
                }
            }
        }
    }
    let out = Out { title: "Host tests".into(), head: vec![], facts, lines, notes: vec![], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quarter_report::Answer;

    fn judge(report: &str) -> (Vec<Line>, usize, usize) {
        super::judge(report, &HashMap::new())
    }

    #[test]
    fn a_test_that_must_fail_passes() {
        let list = meant(r#"{"tests":[{"name":"neg","properties":[{"name":"WILL_FAIL","value":true}]}]}"#);
        let case = |name: &str| format!("<testsuite>\n<testcase name=\"{name}\" status=\"run\"><system-out>3 Tests 1 Failures 0 Ignored\n</system-out></testcase></testsuite>");
        let (lines, passed, _) = super::judge(&case("neg"), &list);
        assert_eq!((lines.len(), passed), (0, 1));
        assert!(matches!(super::judge(&case("other"), &list).0[0].v.answer, Answer::Crossed));
    }

    /// A passed test over 1024 bytes as CTest 4.5.1 writes it, and the same test with its whole output.
    #[test]
    fn a_cut_output_is_not_a_pass() {
        let case = |out: &str| format!("<testsuite>\n\t<testcase name=\"big\" status=\"run\">\n\t\t<system-out>{out}\n</system-out>\n\t</testcase>\n</testsuite>\n");
        for out in ["t.c:1:test_a:PASS\nt.c:1:tes...\n[This part of the test output was removed since it exceeds the threshold of 1024 bytes.]", "t.c:1:test_a:PASS\n80 Tests 0 Failures 1 Ignored"] {
            let (lines, passed, ran) = judge(&case(out));
            assert_eq!((lines.len(), passed, ran), (1, 0, 1), "{out}");
            assert!(matches!(lines[0].v.answer, Answer::NotChecked(_)), "{out}");
        }
        let (lines, passed, ran) = judge(&case("t.c:1:test_a:PASS\n80 Tests 0 Failures 0 Ignored"));
        assert_eq!((lines.len(), passed, ran), (0, 1, 1));
    }

    /// The program ended with 0, so CTest says "run". What its test library counted says otherwise.
    #[test]
    fn what_the_library_counted_stands_against_an_exit_of_0() {
        let case = |out: &str| format!("<testsuite>\n\t<testcase name=\"brake\" status=\"run\">\n\t\t<system-out>{out}\n</system-out>\n\t</testcase>\n</testsuite>\n");
        for out in ["t.c:1:test_a:PASS\n3 Tests 1 Failures 0 Ignored\nFAIL", "3 Tests 1 Failures 0 Ignored"] {
            let (lines, passed, _) = judge(&case(out));
            assert_eq!((lines.len(), passed), (1, 0), "{out}");
            assert!(matches!(lines[0].v.answer, Answer::Crossed), "{out}");
        }
        for out in ["[0.01] 3 Tests 0 Failures 1 Ignored", "[  SKIPPED ] Brake.Off (0 ms)", "[  PASSED  ] 4 tests.\n\n  YOU HAVE 2 DISABLED TESTS", "OK (5 tests, 4 ran, 9 checks, 1 ignored, 0 filtered out, 3 ms)"] {
            let (lines, passed, _) = judge(&case(out));
            assert_eq!((lines.len(), passed), (1, 0), "{out}");
            assert!(matches!(lines[0].v.answer, Answer::NotChecked(_)), "{out}");
        }
        // All on one line of the report.
        let (lines, passed, _) = judge("<testsuite><testcase name=\"brake\" status=\"run\"><system-out>3 Tests 0 Failures 1 Ignored</system-out></testcase></testsuite>");
        assert_eq!((lines.len(), passed), (1, 0));
    }
}

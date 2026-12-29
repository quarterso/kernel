//! Row 134, the risk assessment before a release, through the program. The matrix is made up: high and likely is
//! unacceptable, high and rare is to be reduced, low is acceptable. Each answer is looked up in it by hand.

#[path = "jobs_c/common.rs"]
mod common;
use common::Project;

const MATRIX: &str = "severity,likelihood,level\nhigh,likely,unacceptable\nhigh,rare,reduce\nlow,likely,acceptable\nlow,rare,acceptable\n";
const ASSETS: &str = "asset,description\nupdate,the way new firmware gets in\nlogs,what the device stores\n";
const HEAD: &str = "id,asset,threat,severity,likelihood,measure,test,severity-after,likelihood-after,accepted-by,accepted-on,release\n";
const R1: &str = "R1,update,a forged image is installed,high,likely,signed images only,rejects_unsigned,high,rare,Sam Lee,2026-03-02,2.0\n";
const R2: &str = "R2,logs,a log shows where somebody was,low,likely,,,,,,,2.0\n";
const GREEN: &str = "<testsuite><testcase classname=\"boot\" name=\"rejects_unsigned\"/></testsuite>\n";

#[test]
fn row_134_each_risk_is_acceptable_or_reduced_tested_and_accepted_by_name() {
    let whole = format!("{HEAD}{R1}{R2}");
    let p = Project::new("risks134", &[("m.csv", MATRIX), ("a.csv", ASSETS), ("r.csv", &whole), ("t.xml", GREEN)]);
    let ask = |more: &[&str]| p.cli(&[&["risks", "r.csv", "--matrix", "m.csv", "--assets", "a.csv", "--release", "2.0"][..], more].concat());
    let (code, out) = ask(&["--tests", "t.xml", "--out", "risks.md"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("accepted by Sam Lee on 2026-03-02"), "{out}");
    let doc = p.read("risks.md");
    assert!(doc.contains("| R1 | update | a forged image is installed | unacceptable | signed images only | rejects_unsigned | reduce | Sam Lee | 2026-03-02 |") && doc.contains("Signed by:"), "{doc}");
    assert_eq!(ask(&[]).0, 5, "without the report it is not known that the measure works");
    let changed = |from: &str, to: &str, code: i32, holds: &str| {
        assert!(whole.contains(from), "{from}");
        p.put("r.csv", &whole.replace(from, to));
        let (c, out) = ask(&["--tests", "t.xml"]);
        assert!(c == code && out.contains(holds), "{holds}: {c} {out}");
    };
    changed("Sam Lee,2026-03-02", ",", 3, "nobody accepted it");
    changed("high,rare,Sam", "high,likely,Sam", 3, "what is left is unacceptable");
    changed("signed images only", "", 3, "no measure is written");
    changed("rejects_unsigned", "", 3, "has no test");
    changed("rejects_unsigned", "no_such", 5, "has no test no_such");
    changed("low,likely", "medium,likely", 5, "The matrix has no level");
    changed(R2, "", 3, "Asset logs");
    changed(",2.0\nR2", ",1.9\nR2", 3, "assessed for 1.9, not for 2.0");
    p.put("r.csv", &whole);
    p.put("t.xml", &GREEN.replace("/></", "><failure/></testcase></"));
    let (code, out) = ask(&["--tests", "t.xml"]);
    assert!(code == 3 && out.contains("of its measure failed"), "{out}");
    p.put("m.csv", &MATRIX.replace("reduce", "maybe"));
    assert_eq!(ask(&[]).0, 2);
}

/// The report has the test of the measure twice: in line 2 it passed, in line 4 it failed. The < in line 3 opens a quote that hides line
/// 4, and the measure counted as tested with exit 0. Such a report is refused (2). The same < in what a test printed hides nothing (3).
#[test]
fn row_134_a_report_that_cannot_be_read_whole_proves_no_measure() {
    let whole = format!("{HEAD}{R1}{R2}");
    let p = Project::new("risks134odd", &[("m.csv", MATRIX), ("a.csv", ASSETS), ("r.csv", &whole)]);
    let case = "<testcase classname=\"boot\" name=\"rejects_unsigned\">";
    for (odd, code, holds) in [("<properties>i<n isn't set</properties>", 2, "line 3"), ("<system-out>i<n isn't set</system-out>", 3, "of its measure failed")] {
        p.put("t.xml", &format!("<testsuite>\n{case}</testcase>\n{odd}\n{case}<failure/></testcase>\n</testsuite>\n"));
        let (c, out) = p.cli(&["risks", "r.csv", "--matrix", "m.csv", "--assets", "a.csv", "--release", "2.0", "--tests", "t.xml"]);
        assert!(c == code && out.contains(holds), "{holds}: {c} {out}");
    }
}

//! The risk assessment before a release (row 134): `kernel-cli risks RISKS.csv --matrix MATRIX.csv --assets ASSETS.csv
//! [--tests REPORT.xml] --release VERSION [--out RISKS.md]`.
//!
//! RISKS.csv: `id,asset,threat,severity,likelihood,measure,test,severity-after,likelihood-after,accepted-by,accepted-on,release`.
//! MATRIX.csv is your own rule: `severity,likelihood,level`, with the level `acceptable`, `reduce` or `unacceptable` for each
//! pair. ASSETS.csv: `asset,description`, all that the assessment has to look at.
//!
//! Held for each risk: both words stand in the matrix; a risk that is not acceptable has a measure and a test that passed in
//! the JUnit report; the risk that is left is worked out from the matrix; one that is left at `reduce` was accepted by a named
//! person on a date, for this release; one left at `unacceptable` always fails. Each asset has at least one risk. The
//! levels are looked up and never judged: whether a threat is missing, or a likelihood is right, is for the people who sign.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::deps::{self, Outcome};
use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet::{self, md};

pub const USAGE: &str = "kernel-cli risks RISKS.csv --matrix MATRIX.csv --assets ASSETS.csv --release VERSION [--tests REPORT.xml] [--out RISKS.md] [--json]\n\n  RISKS.csv   id,asset,threat,severity,likelihood,measure,test,severity-after,likelihood-after,accepted-by,accepted-on,release\n  MATRIX.csv  severity,likelihood,level (level: acceptable, reduce, unacceptable)\n  ASSETS.csv  asset,description\n  --tests     JUnit XML with the tests of the measures\n\nExit 0 complete, 3 a risk is open, 5 something is not checked, 2 bad input.";

const COLUMNS: [&str; 12] = ["id", "asset", "threat", "severity", "likelihood", "measure", "test", "severity-after", "likelihood-after", "accepted-by", "accepted-on", "release"];

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The outcome of a test by its whole name, or by the part after its class when only one test has it.
fn outcome(tests: &BTreeMap<String, Outcome>, name: &str) -> Option<Outcome> {
    if let Some(o) = tests.get(name) {
        return Some(*o);
    }
    let mut same = tests.iter().filter(|(k, _)| k.rsplit("::").next() == Some(name));
    let first = same.next()?;
    same.next().is_none().then_some(*first.1)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["matrix", "assets", "tests", "release", "out"], &["json"], USAGE)?;
    let t = sheet::read(&o.files(1, USAGE)?[0], &COLUMNS, &[])?;
    let release = o.need("release", USAGE)?;
    let m = sheet::read(o.need("matrix", USAGE)?, &["severity", "likelihood", "level"], &[])?;
    let mut matrix: BTreeMap<(String, String), String> = BTreeMap::new();
    for r in &m.rows {
        let (s, l, level) = (m.get(r, "severity").to_lowercase(), m.get(r, "likelihood").to_lowercase(), m.get(r, "level").to_lowercase());
        if s.is_empty() || l.is_empty() || !["acceptable", "reduce", "unacceptable"].contains(&level.as_str()) {
            return Err(format!("{}: line {}: a severity, a likelihood, and the level acceptable, reduce or unacceptable", m.name, r.line));
        }
        if matrix.insert((s, l), level).is_some() {
            return Err(format!("{}: line {}: this pair is there twice", m.name, r.line));
        }
    }
    let assets = sheet::read(o.need("assets", USAGE)?, &["asset", "description"], &[])?;
    let tests = match o.one("tests")? {
        None => None,
        Some(p) => {
            let text = field::read_text(p)?;
            if let Some(fault) = deps::junit_fault(&text) {
                return Err(format!("{p} {fault}"));
            }
            let cases = deps::parse_junit(&text);
            if let Some(n) = deps::uncounted(&text) {
                return Err(format!("{p} counts {n} failure(s) or error(s) that no test case in it shows, so which test they are of is not known"));
            }
            Some(cases)
        }
    };
    let mut lines = vec![];
    let fail = |what: &str, found: String| Line::new(verdict(what, None, found, None, None, "", answer(false)), "");
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    let mut doc = format!("# Risk assessment for release {}\n\n| Id | Asset | Threat | Before | Measure | Test | After | Accepted by | On |\n|---|---|---|---|---|---|---|---|---|\n", md(release));
    for r in &t.rows {
        let g = |c: &str| t.get(r, c);
        let id = g("id");
        if id.is_empty() || !ids.insert(id) {
            return Err(format!("{}: line {}: each risk needs an id of its own", t.name, r.line));
        }
        let what = format!("Risk {id}: {}", g("threat"));
        let start = lines.len();
        let gaps: Vec<&str> = ["asset", "threat", "severity", "likelihood", "release"].into_iter().filter(|c| g(c).is_empty()).collect();
        if !gaps.is_empty() {
            lines.push(fail(&what, format!("not written: {}", gaps.join(", "))));
        }
        if !g("release").is_empty() && g("release") != release {
            lines.push(fail(&what, format!("assessed for {}, not for {release}", g("release"))));
        }
        let level = |s: &str, l: &str| matrix.get(&(s.to_lowercase(), l.to_lowercase())).map(String::as_str);
        let before = level(g("severity"), g("likelihood"));
        let mut left = before;
        match before {
            None => lines.push(Line::open(&what, format!("the matrix has no level for {} and {}", g("severity"), g("likelihood")))),
            Some("acceptable") => {}
            Some(_) => {
                if g("measure").is_empty() {
                    lines.push(fail(&what, "it is not acceptable, and no measure is written".into()));
                } else {
                    // The measure counts only when a test of it passed.
                    match (g("test"), &tests) {
                        ("", _) => lines.push(fail(&what, "its measure has no test".into())),
                        (_, None) => lines.push(Line::open(&what, "no --tests report: it is not known that the measure works")),
                        (name, Some(all)) => match outcome(all, name) {
                            Some(Outcome::Passed) => {}
                            Some(Outcome::Failed) => lines.push(fail(&what, format!("the test {name} of its measure failed"))),
                            Some(Outcome::Skipped) => lines.push(Line::open(&what, format!("the test {name} of its measure was skipped"))),
                            None => lines.push(Line::open(&what, format!("the report has no test {name}, or more than one"))),
                        },
                    }
                }
                left = level(g("severity-after"), g("likelihood-after"));
                let who = !g("accepted-by").is_empty() && chrono::NaiveDate::parse_from_str(g("accepted-on"), "%Y-%m-%d").is_ok();
                match left {
                    None => lines.push(Line::open(&what, format!("the matrix has no level for what is left: \"{}\" and \"{}\"", g("severity-after"), g("likelihood-after")))),
                    Some("acceptable") => {}
                    Some("reduce") if who => {}
                    Some("reduce") => lines.push(fail(&what, "what is left is not acceptable by the matrix, and nobody accepted it by name and date (YYYY-MM-DD)".into())),
                    Some(_) => lines.push(fail(&what, "what is left is unacceptable by the matrix".into())),
                }
            }
        }
        if !assets.rows.iter().any(|a| assets.get(a, "asset") == g("asset")) {
            lines.push(Line::open(&what, format!("the asset {} is not in the list of assets", g("asset"))));
        }
        let left = left.unwrap_or("not known");
        doc += &format!("| {} |\n", [id, g("asset"), g("threat"), before.unwrap_or("not known"), g("measure"), g("test"), left, g("accepted-by"), g("accepted-on")].map(md).join(" | "));
        if lines.len() == start {
            let by = if left == "reduce" { format!("accepted by {} on {}", g("accepted-by"), g("accepted-on")) } else { "acceptable by the matrix".to_string() };
            lines.push(Line::new(verdict(&what, None, by, None, None, "", answer(true)), ""));
        }
    }
    for a in &assets.rows {
        let name = assets.get(a, "asset");
        if !t.rows.iter().any(|r| t.get(r, "asset") == name) {
            lines.push(fail(&format!("Asset {name}"), "no risk was assessed for it".into()));
        }
    }
    let mut head = vec![];
    if let Some(out) = o.one("out")? {
        doc += "\n## Open points\n\n";
        let open: String = lines.iter().filter(|l| l.v.answer != quarter_report::Answer::Held).map(|l| format!("- {}: {}{}\n", md(&l.v.what), md(&l.v.found), md(&l.note))).collect();
        doc += if open.is_empty() { "None.\n" } else { &open };
        doc += "\nSigned by:\n\nDate:\n";
        sheet::write_new(Path::new(out), doc.as_bytes())?;
        head.push(format!("The assessment is in {out}, with room for the signature."));
    }
    let out = Out { title: format!("Risk assessment for release {release}"), head, facts: vec![("risks".into(), t.rows.len().to_string()), ("assets".into(), assets.rows.len().to_string())], lines, notes: vec!["the words and the matrix are yours: a PASS says that the assessment is complete by them, not that no threat is missing; a person signs it".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

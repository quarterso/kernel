//! What a test library inside of a test program counted. CTest only knows how the program ended, and a program can end with 0
//! though a case failed (`return 0;` in place of `return UNITY_END();`) or did not run.

use std::borrow::Cow;
use std::collections::HashMap;

use serde_json::Value;

/// A line without its colours. An escape code stands in it as the terminal gets it, or as CTest writes it in its report.
pub fn plain(line: &str) -> Cow<'_, str> {
    const IN_REPORT: &str = "[NON-XML-CHAR-0x1B]";
    if !line.contains('\u{1b}') && !line.contains(IN_REPORT) {
        return Cow::Borrowed(line);
    }
    let line = line.replace(IN_REPORT, "\u{1b}");
    let mut parts = line.split('\u{1b}');
    let mut out = parts.next().unwrap_or("").to_string();
    for p in parts {
        // "[0;32m": numbers, and one sign from @ to ~ that ends it.
        out += match p.strip_prefix('[') {
            Some(r) => r.find(|c: char| ('@'..='~').contains(&c)).map_or("", |i| &r[i + 1..]),
            None => p,
        };
    }
    Cow::Owned(out)
}

/// The counts of Unity, GoogleTest or CppUTest, gathered from what a test program printed.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Inner {
    pub failed: u64,
    /// Ignored, skipped or disabled: cases that did not run.
    pub left: u64,
    /// The library that said so.
    pub by: &'static str,
}

/// The number that stands in front of a word: "1 ignored" in "5 tests, 1 ignored, 2 checks".
fn before(text: &str, word: &str) -> Option<u64> {
    text.split([',', '(', ')']).find_map(|p| p.trim().strip_suffix(word)?.trim_end().parse().ok())
}

impl Inner {
    pub fn of(text: &str) -> Inner {
        let mut i = Inner::default();
        text.lines().for_each(|l| i.hear(l));
        i
    }

    /// Hears one line that the program printed.
    pub fn hear(&mut self, line: &str) {
        let line = plain(line);
        let l = line.trim();
        // Unity: "3 Tests 1 Failures 0 Ignored". What else the program printed, such as a time, can stand in front of it.
        let w: Vec<&str> = l.split_whitespace().collect();
        if let [.., _, "Tests", failed, "Failures", left, "Ignored"] = w[..]
            && let (Ok(f), Ok(n)) = (failed.parse::<u64>(), left.parse::<u64>())
        {
            return self.add("Unity", f, n);
        }
        // GoogleTest says each case, and at the end once more with their number: "[  FAILED  ] 2 tests, listed below:".
        for (mark, bad) in [("[  FAILED  ]", true), ("[  SKIPPED ]", false)] {
            if let Some(rest) = l.strip_prefix(mark) {
                let n = rest.trim_start().split_once(" test").and_then(|(n, _)| n.parse::<u64>().ok()).unwrap_or(1);
                self.by = "GoogleTest";
                let count = if bad { &mut self.failed } else { &mut self.left };
                *count = (*count).max(n);
                return;
            }
        }
        // "  YOU HAVE 2 DISABLED TESTS"
        if let Some(n) = l.strip_prefix("YOU HAVE ").and_then(|r| r.split_once(" DISABLED TEST")).and_then(|(n, _)| n.parse().ok()) {
            return self.add("GoogleTest", 0, n);
        }
        // CppUTest: "OK (5 tests, 4 ran, 9 checks, 1 ignored, 0 filtered out, 3 ms)", and "Errors (1 failures, 5 tests, ...)".
        if let Some(r) = l.strip_prefix("OK (").filter(|r| r.contains(" ran,") && r.contains(" checks,")) {
            self.add("CppUTest", 0, before(r, "ignored").unwrap_or(0));
        } else if let Some(r) = l.strip_prefix("Errors (").filter(|r| r.contains(" ran,") && r.contains(" checks,")) {
            self.add("CppUTest", before(r, "failures").unwrap_or(1).max(1), before(r, "ignored").unwrap_or(0));
        }
    }

    fn add(&mut self, by: &'static str, failed: u64, left: u64) {
        self.failed += failed;
        self.left += left;
        if failed + left > 0 {
            self.by = by;
        }
    }

    /// Why a program that ended with 0 is no pass, or None when nothing speaks against it.
    pub fn against(&self) -> Option<String> {
        match (self.failed, self.left) {
            (0, 0) => None,
            (0, n) => Some(format!("the program ended with 0, and {} says that {n} of its cases did not run", self.by)),
            (n, _) => Some(format!("the program ended with 0, but {} counted {n} failed", self.by)),
        }
    }
}

/// How a test of CTest is meant to pass, when that is not by a program that ends with 0.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Meant {
    /// WILL_FAIL: the program must end with another number.
    pub will_fail: bool,
    /// PASS_REGULAR_EXPRESSION: it must print this, and how it ends does not count.
    pub prints: Vec<String>,
}

/// What the counts make of a test that CTest passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    Pass,
    Failed(String),
    /// Nobody can tell, or some cases did not run.
    Open(String),
}

/// The tests of `ctest --show-only=json-v1` that are meant to pass in another way, by name.
pub fn meant(listing: &str) -> HashMap<String, Meant> {
    let v: Value = serde_json::from_str(listing).unwrap_or_default();
    let mut out: HashMap<String, Meant> = HashMap::new();
    for t in v["tests"].as_array().into_iter().flatten() {
        let mut m = Meant::default();
        for p in t["properties"].as_array().into_iter().flatten() {
            match p["name"].as_str() {
                Some("WILL_FAIL") => m.will_fail = p["value"] == true,
                Some("PASS_REGULAR_EXPRESSION") => m.prints = p["value"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect(),
                _ => {}
            }
        }
        let name = t["name"].as_str().unwrap_or("").to_string();
        // Two folders can have a test of one name. Which of them ran is then not known, so neither is excused.
        if out.get(&name).is_some_and(|o| *o != m) {
            m = Meant::default();
        }
        out.insert(name, m);
    }
    out
}

/// Whether a pattern asks for a failure: "1 Failures" or "FAIL", and not "0 Failures" or one that any number fits.
fn asks_for_failure(pattern: &str) -> bool {
    let p = pattern.to_lowercase();
    let free = |i: usize| !p[..i].ends_with(|c: char| c.is_ascii_digit() || c == ']');
    let none = ["0 ", "0\\s", "[0-9]", "\\d"].iter().any(|n| p.match_indices(n).any(|(i, _)| free(i)));
    p.contains("fail") && !none
}

impl Meant {
    pub fn held(&self, i: &Inner) -> Held {
        let left = || if i.left > 0 { Held::Open(format!("{} says that {} of its cases did not run", i.by, i.left)) } else { Held::Pass };
        let Some(why) = i.against() else { return Held::Pass };
        if i.failed == 0 {
            return if *self == Meant::default() { Held::Open(why) } else { left() };
        }
        match (self.will_fail, &self.prints[..]) {
            (false, []) => Held::Failed(why),
            (true, []) => left(),
            (false, p) if p.iter().all(|p| asks_for_failure(p)) => left(),
            _ => Held::Open(format!("CTest passed it by its PASS_REGULAR_EXPRESSION, but {} counted {} failed", i.by, i.failed)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The properties as CTest 4.5.1 lists them.
    #[test]
    fn a_test_that_must_fail_is_not_held_against_its_failure() {
        let all = meant(r#"{"kind":"ctestInfo","tests":[{"name":"neg","properties":[{"name":"WILL_FAIL","value":true}]},{"name":"re","properties":[{"name":"PASS_REGULAR_EXPRESSION","value":["1 Failures"]}]},{"name":"ok","properties":[{"name":"PASS_REGULAR_EXPRESSION","value":["test_a:PASS"]}]},{"name":"plain","properties":[]}]}"#);
        let (bad, half) = (Inner::of("3 Tests 1 Failures 0 Ignored"), Inner::of("3 Tests 1 Failures 1 Ignored"));
        assert_eq!((all["neg"].held(&bad), all["re"].held(&bad)), (Held::Pass, Held::Pass));
        assert!(matches!(all["neg"].held(&half), Held::Open(_)));
        assert!(matches!(all["ok"].held(&bad), Held::Open(_)), "a pattern that says nothing of the failure");
        assert!(matches!(all["plain"].held(&bad), Held::Failed(_)));
        assert!(meant("no listing").is_empty());
        for (p, yes) in [("1 Failures", true), ("10 Failures", true), ("[1-9][0-9]* Failures", true), ("FAIL", true), ("0 Failures", false), ("Tests 0 Failures", false), ("[0-9]+ Failures", false), ("OK", false)] {
            assert_eq!(asks_for_failure(p), yes, "{p}");
        }
    }

    /// As GoogleTest prints with --gtest_color=yes, as CTest writes that in its report, and CppUTest with -c.
    #[test]
    fn colours_do_not_hide_a_count() {
        let i = |t: &str| { let i = Inner::of(t); (i.failed, i.left) };
        assert_eq!(i("\u{1b}[0;32m[  SKIPPED ] \u{1b}[mBrake.Off (0 ms)"), (0, 1));
        assert_eq!(i("[NON-XML-CHAR-0x1B][0;32m[  SKIPPED ] [NON-XML-CHAR-0x1B][mBrake.Off (0 ms)"), (0, 1));
        assert_eq!(i("\u{1b}[0;31m[  FAILED  ] \u{1b}[mBrake.Off (0 ms)"), (1, 0));
        assert_eq!(i("\u{1b}[0;33m  YOU HAVE 2 DISABLED TESTS\u{1b}[m"), (0, 2));
        assert_eq!(i("\u{1b}[32;1mOK (5 tests, 4 ran, 9 checks, 1 ignored, 0 filtered out, 3 ms)\u{1b}[m"), (0, 1));
        assert_eq!((plain("a\u{1b}[31mé\u{1b}[0mb"), plain("a[0m"), plain("a\u{1b}[3")), ("aéb".into(), "a[0m".into(), "a".into()));
    }

    #[test]
    fn the_counts_of_each_library_are_read() {
        let i = |t: &str| { let i = Inner::of(t); (i.failed, i.left) };
        assert_eq!(i("t.c:1:test_a:PASS\n-----\n3 Tests 1 Failures 0 Ignored\nFAIL"), (1, 0));
        assert_eq!(i("80 Tests 0 Failures 2 Ignored \nOK"), (0, 2));
        assert_eq!(i("80 Tests 0 Failures 0 Ignored\nOK"), (0, 0));
        assert_eq!(i("[0.01] 3 Tests 0 Failures 1 Ignored"), (0, 1));
        assert_eq!(i("boot ok 3 Tests 2 Failures 1 Ignored\n"), (2, 1));
        assert_eq!(i("[  SKIPPED ] Brake.Off (0 ms)\n[  PASSED  ] 1 test."), (0, 1));
        assert_eq!(i("[  SKIPPED ] A.B (0 ms)\n[  SKIPPED ] A.C (0 ms)\n[  SKIPPED ] 2 tests, listed below:\n[  SKIPPED ] A.B\n[  SKIPPED ] A.C"), (0, 2));
        assert_eq!(i("[  PASSED  ] 4 tests.\n\n  YOU HAVE 2 DISABLED TESTS\n"), (0, 2));
        assert_eq!(i("[  FAILED  ] A.B (0 ms)\n[  FAILED  ] 1 test, listed below:\n[  FAILED  ] A.B"), (1, 0));
        assert_eq!(i("OK (5 tests, 4 ran, 9 checks, 1 ignored, 0 filtered out, 3 ms)"), (0, 1));
        assert_eq!(i("OK (5 tests, 5 ran, 9 checks, 0 ignored, 0 filtered out, 3 ms)"), (0, 0));
        assert_eq!(i("Errors (2 failures, 5 tests, 5 ran, 9 checks, 0 ignored, 0 filtered out, 3 ms)"), (2, 0));
        assert_eq!(i("OK (all fine)\n3 Tests are planned"), (0, 0));
    }
}

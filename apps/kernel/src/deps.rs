//! Lockfile and test-run compares for Kernel.
//!
//! `quarter --help` on 2026-12-13 has no `latch` and no lockfile or JUnit compare, so these are
//! parsed here, read only: package-lock.json (v2 and v3 `packages`), uv.lock (`[[package]]`
//! tables) and JUnit XML (`testcase` elements).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageChange {
    Added { name: String, version: String },
    Removed { name: String, version: String },
    Changed { name: String, from: String, to: String, major_jump: bool },
}

/// name -> version
pub type Packages = BTreeMap<String, String>;

/// package-lock.json v2 or v3: the `packages` map. A package in the top `node_modules` is known by its name, any other copy
/// by its whole path.
pub fn parse_package_lock(text: &str) -> Result<Packages, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let ver = v.get("lockfileVersion").and_then(|x| x.as_u64()).unwrap_or(0);
    if ver < 2 {
        return Err(format!("lockfileVersion {ver} is not read (needs 2 or 3)"));
    }
    let pkgs = v.get("packages").and_then(|x| x.as_object()).ok_or("no packages map")?;
    let mut out = Packages::new();
    for (path, entry) in pkgs {
        if path.is_empty() {
            continue; // the root project
        }
        if !path.contains("node_modules/") {
            continue; // a workspace itself
        }
        let key = match path.strip_prefix("node_modules/") {
            Some(name) if !name.contains("node_modules/") => name.to_string(),
            _ => path.clone(),
        };
        if let Some(version) = entry.get("version").and_then(|x| x.as_str()) {
            out.insert(key, version.to_string());
        }
    }
    Ok(out)
}

/// uv.lock: each `[[package]]` table's `name` and `version`. uv writes a name more than once when platforms or Python
/// versions need other versions: all of them are kept, with commas between.
pub fn parse_uv_lock(text: &str) -> Packages {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let (mut name, mut version): (Option<String>, Option<String>) = (None, None);
    let mut in_pkg = false;
    let flush = |n: &mut Option<String>, v: &mut Option<String>, out: &mut BTreeMap<String, BTreeSet<String>>| {
        if let Some(n) = n.take() {
            out.entry(n).or_default().insert(v.take().unwrap_or_default());
        }
        *v = None;
    };
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            flush(&mut name, &mut version, &mut out);
            in_pkg = t == "[[package]]";
            continue;
        }
        if !in_pkg {
            continue;
        }
        if let Some((k, val)) = t.split_once('=') {
            let val = val.trim().trim_matches('"').to_string();
            match k.trim() {
                "name" => name = Some(val),
                "version" => version = Some(val),
                _ => {}
            }
        }
    }
    flush(&mut name, &mut version, &mut out);
    out.into_iter().map(|(n, v)| (n, v.into_iter().collect::<Vec<_>>().join(", "))).collect()
}

fn major(v: &str) -> Option<u64> {
    v.trim_start_matches(['v', '=', '^', '~']).split(['.', '-', '+']).next()?.parse().ok()
}

/// The major numbers of a package's versions: one, or several for a forked uv package.
fn majors(v: &str) -> BTreeSet<u64> {
    v.split(", ").filter_map(major).collect()
}

pub fn compare_packages(a: &Packages, b: &Packages) -> Vec<PackageChange> {
    let mut out = Vec::new();
    for (name, va) in a {
        match b.get(name) {
            None => out.push(PackageChange::Removed { name: name.clone(), version: va.clone() }),
            Some(vb) if vb != va => {
                let (x, y) = (majors(va), majors(vb));
                let major_jump = !x.is_empty() && !y.is_empty() && x != y;
                out.push(PackageChange::Changed { name: name.clone(), from: va.clone(), to: vb.clone(), major_jump });
            }
            _ => {}
        }
    }
    for (name, vb) in b {
        if !a.contains_key(name) {
            out.push(PackageChange::Added { name: name.clone(), version: vb.clone() });
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestChange {
    /// It fails now, and passed or was skipped before.
    Broke(String, Outcome),
    Fixed(String),
    /// It ran before, passed or failed, and is skipped now: switched off, not fixed.
    Skipped(String),
    New(String, Outcome),
    Removed(String, Outcome),
}

pub(crate) fn attr(tag: &str, key: &str) -> Option<String> {
    // The key stands after any white space, a line break too, as many tools write one attribute per line.
    let pat = format!("{key}=");
    let i = tag.match_indices(&pat).find(|(i, _)| tag[..*i].ends_with(char::is_whitespace))?.0 + pat.len();
    let rest = &tag[i..];
    let q = rest.chars().next()?;
    let rest = &rest[1..];
    let end = rest.find(q)?;
    Some(rest[..end].replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&"))
}

/// The report without its CDATA texts and comments: what a test printed (`<error> sensor timeout`) is no element.
pub(crate) fn elements(text: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(i) = rest.find("<!") {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        match [("<![CDATA[", "]]>"), ("<!--", "-->")].into_iter().find(|(from, _)| rest.starts_with(from)) {
            // One that never ends holds all that follows. The callers refuse such a file as cut.
            Some((from, to)) => rest = rest[from.len()..].find(to).map_or("", |e| &rest[from.len() + e + to.len()..]),
            None => {
                out.push_str("<!");
                rest = &rest[2..];
            }
        }
    }
    out + rest
}

/// What a test case of CTest's report printed, from the text between its tags.
pub(crate) fn printed(body: &str) -> &str {
    let after = body.split_once("<system-out>").map_or("", |x| x.1);
    after.split_once("</system-out>").map_or(after, |x| x.0)
}

fn status(tag: &str) -> String {
    attr(tag, "status").unwrap_or_default().to_lowercase()
}

/// Whether the opening tag of a test case says it did not run. CTest writes `status="disabled"` with no `skipped` child.
pub(crate) fn switched_off(tag: &str) -> bool {
    matches!(status(tag).as_str(), "disabled" | "notrun" | "skipped" | "skip" | "ignored")
}

/// Whether the opening tag says that it failed, for a report with no `failure` child.
pub(crate) fn failed_by_tag(tag: &str) -> bool {
    matches!(status(tag).as_str(), "fail" | "failed" | "failure" | "error" | "errored")
}

/// What the test library in a program that CTest passed counted against the pass. CTest writes `status="run"` and the test's
/// name for its class; other tools print what they like, and it is not read. The report does not say which tests are meant to
/// fail (WILL_FAIL), so those count as failed here: `host-tests` asks CTest for them.
pub(crate) fn counted(tag: &str, body: &str) -> Option<Outcome> {
    let class = attr(tag, "classname").filter(|c| !c.is_empty());
    if status(tag) != "run" || attr(tag, "result").is_some() || (class.is_some() && class != attr(tag, "name")) {
        return None;
    }
    let i = quarter_trials::inner::Inner::of(printed(body));
    if i.failed > 0 { Some(Outcome::Failed) } else { (i.left > 0).then_some(Outcome::Skipped) }
}

/// Why a report is not read. What could be read of it is a smaller list of tests, and that list would pass, so it is refused whole.
enum Fault {
    /// It ends before all that it opened is closed.
    Cut,
    /// (where in the text, what is wrong there)
    At(usize, &'static str),
}

impl Fault {
    /// The words that follow the name of the file.
    fn words(&self, text: &str) -> String {
        match self {
            Fault::Cut => "is cut short: a testsuites, a testsuite or a testcase is opened and not closed, so test cases or their failures may be missing".to_string(),
            Fault::At(at, what) => format!("cannot be read: line {}: {what}, so test cases or their failures may be missing. In a text, XML needs &lt; for < and &quot; for a quote", text[..*at].matches('\n').count() + 1),
        }
    }
}

const RUNS_ON: &str = "this tag runs into the next one";

/// The elements whose text is what a test or a tool printed. No tag is read in it: it may be code, or XML of its own.
const TEXTS: [&str; 9] = ["system-out", "system-err", "failure", "error", "skipped", "rerunFailure", "rerunError", "flakyFailure", "flakyError"];

/// Where the CDATA text or the comment that begins here ends. None when neither begins here.
fn aside_end(text: &str, from: usize) -> Result<Option<usize>, Fault> {
    let rest = &text[from..];
    let Some((open, close)) = [("<![CDATA[", "]]>"), ("<!--", "-->")].into_iter().find(|(open, _)| rest.starts_with(open)) else { return Ok(None) };
    let inside = &rest[open.len()..];
    match inside.find(close) {
        None => Err(Fault::At(from, "a comment or a CDATA text begins here and does not end")),
        // XML allows no comment in a comment: the first one did not end, and what stands between the two would be lost.
        Some(n) if open == "<!--" && inside[..n].contains("<!--") => Err(Fault::At(from, "a comment begins here and does not end before the next one")),
        Some(n) => Ok(Some(from + open.len() + n + close.len())),
    }
}

/// Where the opening tag that begins here ends: its `>`. One in quotes is part of a name, such as `temp > 85`. A quote too many turns
/// the tags behind it into a value, so a value that holds one of the tags that count is no value.
fn tag_end(text: &str, from: usize) -> Result<usize, Fault> {
    let mut quote: Option<(char, usize)> = None;
    for (i, c) in text[from..].char_indices().skip(1) {
        match quote {
            Some((q, start)) => {
                if c == q {
                    let value = &text[from + start..from + i];
                    if ["<testcase", "<testsuite", "</"].iter().any(|t| value.contains(t)) {
                        return Err(Fault::At(from, "a quote in this tag does not close before the next tag"));
                    }
                    quote = None;
                }
            }
            None => match c {
                '>' => return Ok(from + i),
                '<' => return Err(Fault::At(from, RUNS_ON)),
                '"' | '\'' => quote = Some((c, i + 1)),
                _ => {}
            },
        }
    }
    Err(if quote.is_some() { Fault::At(from, "a quote in this tag does not close, or the file is cut short") } else { Fault::Cut })
}

/// Where the closing tag that begins here ends.
fn closing_end(text: &str, from: usize) -> Result<usize, Fault> {
    match text[from + 1..].find(['<', '>']).map(|i| from + 1 + i) {
        Some(end) if text[end..].starts_with('>') => Ok(end),
        Some(_) => Err(Fault::At(from, RUNS_ON)),
        None => Err(Fault::Cut),
    }
}

/// Where the text of the element `name` ends: at its closing tag. Its opening tag begins at `tag`, and its text at `from`.
fn text_end(text: &str, tag: usize, from: usize, name: &str) -> Result<usize, Fault> {
    let (mut at, mut again, mut past) = (from, false, false);
    while let Some(i) = text[at..].find('<') {
        at += i;
        if let Some(end) = aside_end(text, at)? {
            if text[at..].starts_with("<!--") && text[at..end].contains("</testcase") {
                return Err(Fault::At(at, "a comment begins here, in the text of a test, and does not end there"));
            }
            at = end;
            continue;
        }
        let rest = &text[at + 1..];
        if rest.strip_prefix('/').and_then(|r| r.strip_prefix(name)).is_some_and(|r| r.starts_with(|c: char| c == '>' || c.is_whitespace())) {
            // Behind the end of the case and a second opening tag, this is the end of the second one. The cases between are not text.
            return if again && past { Err(Fault::At(tag, "the text of this element does not end in its test case")) } else { Ok(at) };
        }
        again |= rest.strip_prefix(name).is_some_and(|r| r.starts_with(|c: char| c == '>' || c == '/' || c.is_whitespace()));
        past |= rest.starts_with("/testcase");
        at += 1;
    }
    Err(Fault::Cut)
}

/// One test case of a report, each as it stands there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Case {
    /// The names of the suites that it stands in, from the outside in: `hw / test_uart`.
    pub suite: String,
    /// The host and the package that its suite names, empty when it names none.
    pub marks: [String; 2],
    /// `classname::name`, or the name alone.
    pub id: String,
    pub outcome: Outcome,
    /// Maven's report of a test that passed only after failed tries: how many failed.
    pub failed_tries: u32,
}

/// A suite whose end is not reached yet.
struct Suite {
    name: String,
    /// See [`Case::marks`].
    marks: [String; 2],
    /// The failures and errors that its own tag counts.
    counts: u64,
    /// The failures that the test cases before it show.
    before: u64,
}

impl Suite {
    /// The failures that it counts and that no case in it shows, when all cases up to its end show `shown`.
    fn uncounted(&self, shown: u64) -> u64 {
        self.counts.saturating_sub(shown - self.before)
    }
}

/// A test case whose end is not reached yet, with what its children said so far.
struct Open<'a> {
    tag: &'a str,
    /// Where its body begins.
    body: usize,
    failures: u64,
    skipped: bool,
    flaky: u32,
}

impl Open<'_> {
    fn child(&mut self, name: &str) {
        let is = |names: &[&str]| names.iter().any(|n| name.starts_with(n));
        // A rerun that failed is a failure, whatever else the report says of it.
        self.failures += u64::from(is(&["failure", "error", "rerunFailure", "rerunError"]));
        self.skipped |= is(&["skipped"]);
        self.flaky += u32::from(is(&["flakyFailure", "flakyError"]));
    }

    /// How many failures it shows. Catch2 counts each check that failed, so each is counted here.
    fn shown(&self) -> u64 {
        self.failures.max(u64::from(failed_by_tag(self.tag)))
    }

    fn done(&self, body: &str, suites: &[Suite]) -> Case {
        let name = attr(self.tag, "name").unwrap_or_default();
        let id = match attr(self.tag, "classname") {
            Some(c) if !c.is_empty() => format!("{c}::{name}"),
            _ => name,
        };
        let outcome = if self.shown() > 0 {
            Outcome::Failed
        } else if self.skipped || switched_off(self.tag) {
            Outcome::Skipped
        } else {
            counted(self.tag, &elements(body)).unwrap_or(Outcome::Passed)
        };
        let failed_tries = if outcome == Outcome::Passed { self.flaky } else { 0 };
        let suite = suites.iter().map(|s| s.name.as_str()).filter(|n| !n.is_empty()).collect::<Vec<_>>().join(" / ");
        let marks = [0, 1].map(|i| suites.iter().rev().map(|s| s.marks[i].as_str()).find(|m| !m.is_empty()).unwrap_or("").to_string());
        Case { suite, marks, id, outcome, failed_tries }
    }
}

/// A JUnit report, read once from the front to the back.
#[derive(Default)]
struct Report {
    cases: Vec<Case>,
    /// See [`uncounted`].
    uncounted: u64,
    /// Why it was not read to its end. The cases are then not all.
    fault: Option<Fault>,
}

fn report(text: &str) -> Report {
    let mut out = Report::default();
    out.fault = walk(text, &mut out).err();
    out
}

fn walk(text: &str, out: &mut Report) -> Result<(), Fault> {
    // `suites` holds each `testsuite` that is open, and `whole` each `testsuites`.
    let (mut suites, mut whole, mut open) = (Vec::<Suite>::new(), Vec::<Suite>::new(), Vec::<Open>::new());
    let (mut at, mut shown) = (0, 0u64);
    while let Some(i) = text[at..].find('<') {
        let from = at + i;
        if let Some(end) = aside_end(text, from)? {
            at = end;
            continue;
        }
        let next = text[from + 1..].chars().next();
        let closing = next == Some('/');
        if !closing && !next.is_some_and(char::is_alphabetic) {
            at = from + 1; // `5 < 6` is text, and in `<?xml ...?>` and `<!DOCTYPE ...>` no test stands.
            continue;
        }
        let end = if closing { closing_end(text, from)? } else { tag_end(text, from)? };
        let tag = &text[from..end];
        at = end + 1;
        let name = tag[1..].trim_start_matches('/').split(|c: char| c == '/' || c.is_whitespace()).next().unwrap_or("");
        let alone = tag.ends_with('/');
        match (closing, name) {
            (false, "testcase") => {
                let case = Open { tag, body: at, failures: 0, skipped: false, flaky: 0 };
                if alone {
                    shown += case.shown();
                    out.cases.push(case.done("", &suites));
                } else {
                    open.push(case);
                }
            }
            (true, "testcase") => {
                let Some(case) = open.pop() else { return Err(Fault::At(from, "a testcase ends here that did not begin")) };
                shown += case.shown();
                out.cases.push(case.done(&text[case.body..from], &suites));
            }
            (false, "testsuite" | "testsuites") => {
                let n = |key: &str| attr(tag, key).and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
                let marks = ["hostname", "package"].map(|key| attr(tag, key).unwrap_or_default());
                let suite = Suite { name: attr(tag, "name").unwrap_or_default(), marks, counts: n("failures").saturating_add(n("errors")), before: shown };
                if alone {
                    out.uncounted = out.uncounted.max(suite.uncounted(shown));
                } else if name == "testsuite" {
                    suites.push(suite);
                } else {
                    whole.push(suite);
                }
            }
            (true, "testsuite" | "testsuites") => {
                if !open.is_empty() {
                    return Err(Fault::At(from, "a testsuite ends here, and a testcase in it does not"));
                }
                if let Some(suite) = if name == "testsuite" { suites.pop() } else { whole.pop() } {
                    out.uncounted = out.uncounted.max(suite.uncounted(shown));
                }
            }
            (false, _) => {
                if let Some(case) = open.last_mut() {
                    case.child(name);
                }
                if !alone && TEXTS.contains(&name) {
                    at = text_end(text, from, at, name)?;
                }
            }
            (true, _) => {}
        }
    }
    if suites.is_empty() && whole.is_empty() && open.is_empty() && text.trim_end().ends_with('>') { Ok(()) } else { Err(Fault::Cut) }
}

/// What is wrong with a JUnit report that cannot be read whole, as the words behind the name of its file. Ask this before
/// [`parse_junit`], [`parse_flaky`] and [`cases`]: they give only the cases before the fault.
pub(crate) fn junit_fault(text: &str) -> Option<String> {
    report(text).fault.map(|f| f.words(text))
}

/// Every test case of JUnit XML, in the order of the file. A `failure` or `error` child, or a status that says so, fails; a
/// `skipped` child, or a status such as disabled or skipped, skips.
pub fn cases(text: &str) -> Vec<Case> {
    report(text).cases
}

/// `classname::name` -> outcome, for a reader that looks a test up by its name. Of cases with one name the worst one stands, so a
/// failure is never hidden behind a pass. Two runs are not compared with it: see [`compare_cases`].
pub fn parse_junit(text: &str) -> BTreeMap<String, Outcome> {
    let mut out = BTreeMap::new();
    let rank = |o: &Outcome| match o { Outcome::Failed => 2, Outcome::Skipped => 1, Outcome::Passed => 0 };
    for c in cases(text) {
        let e = out.entry(c.id).or_insert(c.outcome);
        if rank(&c.outcome) > rank(e) {
            *e = c.outcome;
        }
    }
    out
}

/// The failures and errors that a suite counts in its own tag and that no test case in it shows: a set-up that broke gives
/// `errors="1"` and no failed case. A case that failed beside it does not hide it. None when the cases show them all.
pub(crate) fn uncounted(text: &str) -> Option<u64> {
    Some(report(text).uncounted).filter(|n| *n > 0)
}

/// The tests that passed only after failed tries, by `classname::name`, and how many tries failed.
pub fn parse_flaky(text: &str) -> BTreeMap<String, u32> {
    flaky(cases(text).iter().map(|c| (c.id.clone(), c.failed_tries)))
}

fn flaky(all: impl Iterator<Item = (String, u32)>) -> BTreeMap<String, u32> {
    let mut out: BTreeMap<String, u32> = BTreeMap::new();
    for (id, tries) in all.filter(|x| x.1 > 0) {
        let e = out.entry(id).or_insert(0);
        *e = (*e).max(tries);
    }
    out
}

/// The tests that are flaky now, with their failed tries, and whether each was a clean pass before. A test that is in
/// neither run, or failed or was skipped, is not here.
pub fn flaky_now(a: &BTreeMap<String, Outcome>, fa: &BTreeMap<String, u32>, fb: &BTreeMap<String, u32>) -> Vec<(String, u32, bool)> {
    fb.iter().map(|(id, n)| (id.clone(), *n, a.get(id) == Some(&Outcome::Passed) && !fa.contains_key(id))).collect()
}

pub fn compare_junit(a: &BTreeMap<String, Outcome>, b: &BTreeMap<String, Outcome>) -> Vec<TestChange> {
    let mut out = Vec::new();
    for (id, oa) in a {
        match b.get(id) {
            None => out.push(TestChange::Removed(id.clone(), *oa)),
            Some(Outcome::Failed) if *oa != Outcome::Failed => out.push(TestChange::Broke(id.clone(), *oa)),
            Some(Outcome::Skipped) if *oa != Outcome::Skipped => out.push(TestChange::Skipped(id.clone())),
            Some(Outcome::Passed) if *oa == Outcome::Failed => out.push(TestChange::Fixed(id.clone())),
            _ => {}
        }
    }
    for (id, ob) in b {
        if !a.contains_key(id) {
            out.push(TestChange::New(id.clone(), *ob));
        }
    }
    out
}

/// What a comparison of two runs found: the lines to say, and how many of each kind count against a pass.
#[derive(Debug, Default)]
pub struct Compared {
    pub broke: usize,
    pub skipped: usize,
    pub gone: usize,
    /// Names that stand more than once in a suite, where the counts leave open whether one of them broke.
    pub unclear: usize,
    /// Names whose one suite before and one suite now have different names: moved, or different tests.
    pub moved: usize,
    /// (what, words)
    pub lines: Vec<(String, String)>,
    /// What a person should know of how the two runs were held together.
    pub note: Option<String>,
}

/// The two runs, with the host or the package behind the name of the suite where it tells tests of one name apart in both runs:
/// `login.spec.ts (webkit)`. Hosts that are all new now tell nothing. The id of a suite is not asked: it is mostly its place in the file.
fn told_apart(a: &[Case], b: &[Case]) -> [Vec<Case>; 2] {
    let mut runs = [a.to_vec(), b.to_vec()];
    for i in [0, 1] {
        let [x, y] = [&runs[0], &runs[1]].map(|run| {
            let mut out: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
            for c in run.iter().filter(|c| !c.marks[i].is_empty()) {
                out.entry((c.suite.clone(), c.id.clone())).or_default().insert(c.marks[i].clone());
            }
            out
        });
        for c in runs.iter_mut().flatten().filter(|c| !c.marks[i].is_empty()) {
            let test = (c.suite.clone(), c.id.clone());
            if let (Some(p), Some(q)) = (x.get(&test), y.get(&test)) {
                if p.len() > 1 && q.len() > 1 && !p.is_disjoint(q) {
                    c.suite = format!("{} ({})", c.suite, c.marks[i]).trim_start().to_string();
                }
            }
        }
    }
    runs
}

/// The suites that each name is in, in one run.
fn places(all: &[Case]) -> BTreeMap<&str, BTreeSet<&str>> {
    let mut out: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for c in all {
        out.entry(c.id.as_str()).or_default().insert(c.suite.as_str());
    }
    out
}

const SLASH: [char; 2] = ['/', '\\'];

/// The endings of a file with tests, as a suite may be named after it.
const FILES: [&str; 18] = ["c", "cc", "cpp", "cxx", "h", "hpp", "ino", "py", "rs", "go", "js", "jsx", "ts", "tsx", "java", "kt", "robot", "xml"];

/// Whether the name of a suite is a path, whose folders may be new with each run: it begins as one, or it ends as a file does. `UART TX/RX`
/// is none, nor is the board `nrf5340dk/nrf5340/cpuapp`. `nucleo:embedded/test_uart.c` is none: the board stands before the path.
fn is_path(name: &str) -> bool {
    let drive = name.starts_with(|c: char| c.is_ascii_alphabetic()) && name[1..].starts_with(':') && name[2..].starts_with(SLASH);
    if drive || name.starts_with(SLASH) || ["./", "../", ".\\", "..\\"].iter().any(|s| name.starts_with(*s)) {
        return true;
    }
    let Some((head, _)) = name.split_once(SLASH) else { return false };
    let file = name.rsplit_once('.').is_some_and(|(_, end)| FILES.contains(&end.to_ascii_lowercase().as_str()));
    file && !head.contains(':') && !name.contains(char::is_whitespace)
}

/// The first name in a suite, from the outside in, that is a path.
fn path_in(suite: &str) -> Option<&str> {
    suite.split(" / ").find(|name| is_path(name))
}

/// The name of a suite with `cut` done to it and to each suite around it: UART on one board is not UART on a different one. A name of
/// which nothing would be left stays as it is written.
fn each(suite: &str, cut: fn(&str) -> String) -> String {
    let one = |name: &str| {
        let short = cut(name);
        if short.is_empty() { name.to_string() } else { short }
    };
    suite.split(" / ").map(one).collect::<Vec<_>>().join(" / ")
}

fn no_digits(name: &str) -> String {
    name.chars().filter(|c| !c.is_ascii_digit()).collect::<String>().trim().to_string()
}

/// A name without the parts that look like a time, a date or a long number, such as that of a build. The 401 of a board stays.
fn no_times(name: &str) -> String {
    // The numbers, and what stands between them.
    let (mut parts, mut rest) = (Vec::<&str>::new(), name);
    while let Some(first) = rest.chars().next() {
        let end = rest.find(|c: char| c.is_ascii_digit() != first.is_ascii_digit()).unwrap_or(rest.len());
        parts.push(&rest[..end]);
        rest = &rest[end..];
    }
    let part = |i: usize| parts.get(i).copied().unwrap_or("");
    // How many digits the number there has: 0 when it is none.
    let digits = |i: usize| if part(i).starts_with(|c: char| c.is_ascii_digit()) { part(i).len() } else { 0 };
    let (mut out, mut i) = (String::new(), 0);
    while i < parts.len() {
        let (a, b, c) = (digits(i), digits(i + 2), digits(i + 4));
        let (x, y) = (part(i + 1), part(i + 3));
        let date = x == y && matches!(x, "-" | "/" | "." | "_") && matches!((a, b, c), (4, 1 | 2, 1 | 2) | (1 | 2, 1 | 2, 4) | (2, 2, 2));
        let time = matches!(a, 1 | 2) && x == ":" && b == 2;
        let seconds = time && y == ":" && c == 2;
        let gone = if seconds && matches!(part(i + 5), "." | ",") && digits(i + 6) > 0 { 7 } else if date || seconds { 5 } else if time { 3 } else { usize::from(a >= 6) };
        if gone == 0 {
            out.push_str(parts[i]);
        }
        i += gone.max(1);
    }
    out.trim().to_string()
}

/// The last part of a path without digits, and any other name without digits. `/ci/uart/1` has no word there, so it stays whole.
fn last_part(name: &str) -> String {
    if !is_path(name) {
        return no_digits(name);
    }
    let last = no_digits(name.trim_end_matches(SLASH).rsplit(SLASH).next().unwrap_or(""));
    if last.contains(char::is_alphabetic) { last } else { name.to_string() }
}

/// The folder that all suites of a run stand in whose name is a path, with the slash at its end: `/ci/run1/`.
fn folder<'a>(all: &BTreeSet<&'a str>) -> &'a str {
    let mut common: Option<&'a str> = None;
    for path in all.iter().copied().map(|s| s.split(" / ").next().unwrap_or("")).filter(|s| is_path(s)) {
        let own = &path[..path.trim_end_matches(SLASH).rfind(SLASH).map_or(0, |i| i + 1)];
        common = Some(match common {
            None => own,
            Some(c) => {
                let same: usize = c.chars().zip(own.chars()).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum();
                &c[..c[..same].rfind(SLASH).map_or(0, |i| i + 1)]
            }
        });
    }
    common.unwrap_or("")
}

/// The key of a suite, from its name and the folder of its run. None when it has no such key.
type Key = fn(&str, &str) -> Option<String>;

/// The suites, as (now, before), that are the only one with their key in each run.
fn one_each<'a>(before: &BTreeSet<&'a str>, now: &BTreeSet<&'a str>, key: impl Fn(&str, &str) -> Option<String>) -> Vec<(&'a str, &'a str)> {
    let mut by: BTreeMap<String, (Vec<&'a str>, Vec<&'a str>)> = BTreeMap::new();
    let (folder_a, folder_b) = (folder(before), folder(now));
    for s in before {
        if let Some(k) = key(s, folder_a) {
            by.entry(k).or_default().0.push(*s);
        }
    }
    for s in now {
        if let Some(k) = key(s, folder_b) {
            by.entry(k).or_default().1.push(*s);
        }
    }
    by.into_values().filter(|(x, y)| x.len() == 1 && y.len() == 1).map(|(x, y)| (y[0], x[0])).collect()
}

/// How many parts of a path stand below the folder of its run: 2 of `/ci/run1/f401/uart` in `/ci/run1/`.
fn parts_below(path: &str, folder: &str) -> usize {
    path.strip_prefix(folder).unwrap_or(path).matches(SLASH).count() + 1
}

/// The suites, as (now, before), whose names are paths that differ only in the digits of the folder of their run. `/ci/run2/f401/uart` alone
/// does not show where that folder ends. `/ci/run1/f401/uart` and `/ci/run1/f411/uart` do: the last two parts tell them apart, so these two
/// have to be the same. No other suite shares as many parts, counted from the end.
fn same_ends<'a>(before: &BTreeSet<&'a str>, now: &BTreeSet<&'a str>) -> Vec<(&'a str, &'a str)> {
    let mut by: BTreeMap<String, [BTreeSet<&'a str>; 2]> = BTreeMap::new();
    for (i, run) in [before, now].into_iter().enumerate() {
        for s in run.iter().filter(|s| path_in(s).is_some()) {
            by.entry(each(s, no_digits)).or_default()[i].insert(*s);
        }
    }
    let parts = |run: &BTreeSet<&str>| run.first().map_or(0, |s| parts_below(s, folder(run)));
    let mut out = Vec::new();
    for [x, y] in by.values() {
        let n = parts(x).max(parts(y));
        out.extend(one_each(x, y, |s, _| Some(s.rsplit(SLASH).take(n).collect::<Vec<_>>().join("/"))));
    }
    out
}

/// For each suite of the run now, the suite before that it is. The name that says the most is asked first, and each next one only for
/// the suites that are left over. A key that two suites of one run have tells nothing, also when one of them is paired: the board disco
/// that is gone is not the board f4 that is new.
fn same_suites<'a>(before: &BTreeSet<&'a str>, now: &BTreeSet<&'a str>) -> BTreeMap<&'a str, &'a str> {
    let keys: [Key; 3] = [
        |s, _| Some(s.to_string()),
        |s, _| Some(each(s, no_digits)),
        |s, _| Some(each(s, no_times)),
    ];
    let mut found: Vec<(&'a str, &'a str)> = keys.into_iter().flat_map(|key| one_each(before, now, key)).collect();
    found.extend(same_ends(before, now));
    // With one path in each run, nothing shows which folders are those of the run, so test_uart/test_main.c is not test_spi/test_main.c.
    let [paths_a, paths_b]: [BTreeSet<&str>; 2] = [before, now].map(|run| run.iter().filter_map(|s| path_in(s)).collect());
    if paths_a.len() > 1 || paths_b.len() > 1 {
        // f401/uart and f411/uart in the one folder that is new with each run.
        found.extend(one_each(before, now, |s, folder| s.strip_prefix(folder).filter(|r| !folder.is_empty() && r.contains(char::is_alphabetic)).map(str::to_string)));
        // The last parts, when the parts below the folders of both runs are the same without digits.
        let (folder_a, folder_b) = (folder(&paths_a), folder(&paths_b));
        let same_below = |x: &str, y: &str| {
            let n = parts_below(x, folder_a).max(parts_below(y, folder_b));
            let end = |path: &str| path.rsplit(SLASH).take(n).map(no_digits).collect::<Vec<_>>();
            end(x) == end(y)
        };
        let last = one_each(before, now, |s, _| path_in(s).map(|_| each(s, last_part)));
        found.extend(last.into_iter().filter(|(y, x)| path_in(x).zip(path_in(y)).is_some_and(|(x, y)| same_below(x, y))));
    }
    let mut same: BTreeMap<&'a str, &'a str> = BTreeMap::new();
    let mut used: BTreeSet<&'a str> = BTreeSet::new();
    for (y, x) in found {
        if !same.contains_key(y) && !used.contains(x) {
            same.insert(y, x);
            used.insert(x);
        }
    }
    same
}

/// The first three of a list, and how many more there are.
fn first_three(all: &[String]) -> String {
    let list = all[..all.len().min(3)].join(", ");
    if all.len() > 3 { format!("{list} and {} more", all.len() - 3) } else { list }
}

/// Two test runs, case for case. A test is known by its name, and by its suite too when that name is in more than one suite of one
/// run. A name with one suite in each run is one pair. When these suites differ in more than a number or a folder, the test was
/// moved or is a different one: a failure of it counts, and nothing passes on it.
pub fn compare_cases(a: &[Case], b: &[Case]) -> Compared {
    let mut out = Compared::default();
    let told = told_apart(a, b);
    let (a, b) = (told[0].as_slice(), told[1].as_slice());
    let shown = |id: &str| if id.is_empty() { "(a test case without a name)".to_string() } else { id.to_string() };
    let (pa, pb) = (places(a), places(b));
    let [all_a, all_b]: [BTreeSet<&str>; 2] = [&pa, &pb].map(|p| p.values().flatten().copied().collect());
    let pairs = same_suites(&all_a, &all_b);
    // The paired suites, without digits. One with such a name and a different number is a suite of its own.
    let told: BTreeSet<String> = pairs.iter().flat_map(|(y, x)| [each(y, no_digits), each(x, no_digits)]).collect();
    let shared: BTreeSet<&str> = pa.iter().chain(pb.iter()).filter(|(_, suites)| suites.len() > 1).map(|(id, _)| *id).collect();
    // (name, suite now) -> suite before, for the names that are known by their suite too.
    let mut was: BTreeMap<(&str, &str), &str> = BTreeMap::new();
    let mut moved: BTreeMap<String, (&str, &str)> = BTreeMap::new();
    let mut renamed: BTreeSet<(&str, &str)> = BTreeSet::new();
    for (id, before) in &pa {
        let Some(now) = pb.get(id) else { continue };
        let mut same: BTreeMap<&str, &str> = now.iter().filter_map(|y| pairs.get(y).filter(|x| before.contains(*x)).map(|x| (*y, *x))).collect();
        if same.is_empty() {
            // `run 10:15` and `run 10:16`, and both new now: the tests in them show which is which.
            same = one_each(before, now, |s, _| Some(each(s, no_digits))).into_iter().filter(|(_, x)| !told.contains(&each(x, no_digits))).collect();
        }
        renamed.extend(same.iter().filter(|(y, x)| y != x).map(|(y, x)| (*x, *y)));
        if shared.contains(id) {
            was.extend(same.into_iter().map(|(y, x)| ((*id, y), x)));
        } else if let (true, Some(x), Some(y)) = (same.is_empty(), before.first(), now.first()) {
            moved.insert(shown(*id), (*x, *y));
        }
    }
    let renamed: Vec<(&str, &str)> = renamed.into_iter().collect();
    out.note = match renamed.as_slice() {
        [] => None,
        [(x, y)] => Some(format!("The suite is \"{x}\" before and \"{y}\" after. Its tests are compared by their names.")),
        all => {
            let pairs: Vec<String> = all.iter().map(|(x, y)| format!("\"{x}\" before and \"{y}\" after")).collect();
            Some(format!("{} suites have a different number or folder in their names: {}. Their tests are compared as the same ones.", all.len(), first_three(&pairs)))
        }
    };
    let key = |c: &Case| {
        let (id, suite) = (c.id.as_str(), c.suite.as_str());
        let suite = was.get(&(id, suite)).copied().unwrap_or(suite);
        if suite.is_empty() || !shared.contains(id) { shown(id) } else { format!("{suite} / {}", shown(id)) }
    };
    let group = |all: &[Case]| {
        let mut out: BTreeMap<String, Vec<Outcome>> = BTreeMap::new();
        all.iter().for_each(|c| out.entry(key(c)).or_default().push(c.outcome));
        out
    };
    let (ga, gb) = (group(a), group(b));
    let single = |g: &BTreeMap<String, Vec<Outcome>>, other: &BTreeMap<String, Vec<Outcome>>| g.iter().filter(|(k, v)| v.len() == 1 && other.get(*k).is_none_or(|o| o.len() == 1)).map(|(k, v)| (k.clone(), v[0])).collect::<BTreeMap<_, _>>();
    let (one_a, one_b) = (single(&ga, &gb), single(&gb, &ga));
    let mut say = |what: &str, words: String| out.lines.push((what.into(), words));
    for c in compare_junit(&one_a, &one_b) {
        match c {
            TestChange::Broke(n, before) => {
                out.broke += 1;
                say("broke", if before == Outcome::Skipped { format!("Fails now: {n} was skipped before and fails now.") } else { format!("Broke: {n} passed before and fails now.") });
            }
            TestChange::Fixed(n) if moved.contains_key(&n) => {} // A different test may have been there before.
            TestChange::Fixed(n) => say("fixed", format!("Fixed: {n} failed before and passes now.")),
            TestChange::Skipped(n) => {
                out.skipped += 1;
                say("skipped", format!("Not checked now: {n} ran before and is skipped now."));
            }
            TestChange::New(n, o) => {
                out.broke += usize::from(o == Outcome::Failed);
                out.skipped += usize::from(o == Outcome::Skipped);
                say("new", format!("New: {n} {}.", outcome_word(o)));
            }
            TestChange::Removed(n, o) => {
                out.gone += 1;
                say("removed", format!("Removed: {n} {} before and is not in the run now.", outcome_word(o)));
            }
        }
    }
    for n in one_b.iter().filter(|(n, o)| **o == Outcome::Failed && one_a.get(*n) == Some(&Outcome::Failed)).map(|x| x.0) {
        say("still fails", format!("Still fails: {n} failed before and fails now."));
    }
    // A name that stands more than once in its suite: nothing tells the cases apart, so they are counted. What the counts prove
    // is said. What they leave open is no pass. The same outcomes in the same order are no change.
    let none = vec![];
    for n in ga.keys().chain(gb.keys()).collect::<BTreeSet<_>>().into_iter().filter(|n| !one_a.contains_key(*n) && !one_b.contains_key(*n)) {
        let (x, y) = (ga.get(n).unwrap_or(&none), gb.get(n).unwrap_or(&none));
        let of = |all: &[Outcome], o: Outcome| all.iter().filter(|z| **z == o).count();
        let (passed_a, failed_a, skipped_a) = (of(x, Outcome::Passed), of(x, Outcome::Failed), of(x, Outcome::Skipped));
        let (passed_b, failed_b, skipped_b) = (of(y, Outcome::Passed), of(y, Outcome::Failed), of(y, Outcome::Skipped));
        let part = |k: usize, all: usize| format!("{n} ({} of {all} with this name)", if k == 1 { "one".to_string() } else { k.to_string() });
        let mut unclear = false;
        let is = |k: usize, one: &str, more: &str| if k == 1 { one.to_string() } else { more.to_string() };
        if failed_b > failed_a {
            let k = failed_b - failed_a;
            out.broke += k;
            if passed_b < passed_a {
                say("broke", format!("Broke: {} passed before and {} now.", part(k, y.len()), is(k, "fails", "fail")));
            } else if failed_a == 0 && !x.is_empty() {
                say("broke", format!("Broke: {} {} now, and none with this name failed before.", part(k, y.len()), is(k, "fails", "fail")));
            } else if skipped_b < skipped_a {
                say("broke", format!("Fails now: {} {} skipped before and {} now.", part(k, y.len()), is(k, "was", "were"), is(k, "fails", "fail")));
            } else {
                say("new", format!("New: {} {}.", part(k, y.len()), is(k, "fails", "fail")));
            }
        } else if failed_b > 0 && failed_a < x.len() && x != y {
            unclear = true;
            say("unclear", format!("Not checked now: {n} stands {} times in the run. {failed_a} of {} failed before and {failed_b} of {} now, and nothing tells which of them, so one that passed before may fail now. Give each a name or a suite of its own.", y.len(), x.len(), y.len()));
        } else if failed_b > 0 {
            say("still fails", format!("Still fails: {} failed before and {} now.", part(failed_b, y.len()), is(failed_b, "fails", "fail")));
        }
        if skipped_b > skipped_a {
            let k = skipped_b - skipped_a;
            out.skipped += k;
            say("skipped", if y.len() > x.len() { format!("New: {} {} skipped.", part(k, y.len()), is(k, "is", "are")) } else { format!("Not checked now: {} ran before and {} skipped now.", part(k, y.len()), is(k, "is", "are")) });
        } else if skipped_b > 0 && skipped_a < x.len() && x != y {
            unclear = true;
            say("unclear", format!("Not checked now: {n} stands {} times in the run. {skipped_a} of {} did not run before and {skipped_b} of {} now, and nothing tells which of them, so one that ran before may be skipped now. Give each a name or a suite of its own.", y.len(), x.len(), y.len()));
        }
        out.unclear += usize::from(unclear); // One name, also when neither its failures nor its skips are clear.
        if y.len() < x.len() {
            let k = x.len() - y.len();
            out.gone += k;
            say("removed", format!("Removed: {} {} not in the run now.", part(k, x.len()), is(k, "is", "are")));
        } else if passed_b > passed_a {
            // More passes: from a failure or a skip that is gone, and the others are new.
            let fixed = failed_a.saturating_sub(failed_b).min(passed_b - passed_a);
            if fixed > 0 && !moved.contains_key(n) {
                say("fixed", format!("Fixed: {} failed before and {} now.", part(fixed, y.len()), is(fixed, "passes", "pass")));
            }
            let new = (y.len() - x.len()).min(passed_b - passed_a - fixed);
            if new > 0 {
                say("new", format!("New: {} {}.", part(new, y.len()), is(new, "passes", "pass")));
            }
        }
    }
    if !moved.is_empty() {
        out.moved = moved.len();
        let named = |suite: &str| if suite.is_empty() { "a suite without a name".to_string() } else { format!("suite \"{suite}\"") };
        let all: Vec<String> = moved.iter().map(|(n, (x, y))| format!("{n} was in {} and is in {} now", named(*x), named(*y))).collect();
        let why = if all.len() == 1 { "It was moved, or it is a different test with the same name, so it does not count as passed." } else { "Each was moved, or is a different test with the same name, so none of them counts as passed." };
        say("moved", format!("Different suite: {}. {why}", first_three(&all)));
    }
    // Still a pass, so the code does not change: it is named, never counted as a break.
    let tries = |all: &[Case]| flaky(all.iter().map(|c| (key(c), c.failed_tries)));
    let clean: BTreeMap<String, Outcome> = ga.iter().filter(|(_, v)| v.iter().all(|o| *o == Outcome::Passed)).map(|(k, _)| (k.clone(), Outcome::Passed)).collect();
    for (n, tries, was_clean) in flaky_now(&clean, &tries(a), &tries(b)) {
        let tries_word = if tries == 1 { "try" } else { "tries" };
        let more = if was_clean { " It was a clean pass before." } else { "" };
        say("flaky", format!("Flaky: {n} passed only after {tries} failed {tries_word}.{more}"));
    }
    out
}

pub const USAGE: &str = "kernel-cli compare BEFORE AFTER [--json]\n\n  BEFORE, AFTER  two JUnit XML test runs, two package-lock.json files (v2 or v3), or two uv.lock files\n  --json         the answer as JSON\n\nThe kind is read from what is in the files, not from their names. Both files must be of one kind.\nTest runs: exit 3 when a test broke or a new test fails, 5 when a test is skipped now, a test of BEFORE is not in AFTER or is in a different suite there, a name that is there more than once leaves open which test failed, a suite of AFTER counts a failure that no case shows, or a run has no test cases, else 0.\nA suite whose name differs only in digits, or in the folder that all paths of its run stand in when there are two or more, is the same suite, unless that is what tells two suites of one run apart.\nLockfiles: exit 0 once compared (a major version jump is marked), 5 when a lockfile has no packages.\nExit 2 when a file cannot be read, is cut short, has a tag that runs into the next one, or is of no kind Kernel reads.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Junit,
    PackageLock,
    UvLock,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Junit => "JUnit test run",
            Kind::PackageLock => "package-lock.json",
            Kind::UvLock => "uv.lock",
        }
    }
}

fn kind_of(text: &str) -> Option<Kind> {
    let t = text.trim_start_matches('\u{feff}').trim_start();
    if t.starts_with('{') {
        Some(Kind::PackageLock)
    } else if t.contains("<testsuite") || t.contains("<testcase") {
        Some(Kind::Junit)
    } else if t.lines().any(|l| l.trim() == "[[package]]") {
        Some(Kind::UvLock)
    } else {
        None
    }
}

fn outcome_word(o: Outcome) -> &'static str {
    match o {
        Outcome::Passed => "passes",
        Outcome::Failed => "fails",
        Outcome::Skipped => "is skipped",
    }
}

/// `kernel-cli compare ...`: what to print, what to print on the error line, and the exit code.
pub fn cli(args: &[String]) -> (String, String, i32) {
    match run(args) {
        Ok((out, code)) => (out, String::new(), code),
        Err(e) => (String::new(), e, 2),
    }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let (mut files, mut json) = (Vec::new(), false);
    for w in args {
        match w.as_str() {
            "--json" => json = true,
            f if f.starts_with("--") => return Err(format!("compare has no {f}\n\n{USAGE}")),
            f => files.push(f.to_string()),
        }
    }
    let [before, after] = <[String; 2]>::try_from(files).map_err(|f| if f.is_empty() { USAGE.to_string() } else { format!("compare takes two files, you gave {}\n\n{USAGE}", f.len()) })?;
    let read = |p: &str| -> Result<(String, Kind), String> {
        let bytes = std::fs::read(p).map_err(|e| format!("{p} cannot be read: {e}"))?;
        let text = String::from_utf8(bytes).map_err(|_| format!("{p} is not text"))?;
        let kind = kind_of(&text).ok_or_else(|| format!("{p} is not a JUnit XML, package-lock.json or uv.lock that Kernel reads"))?;
        Ok((text, kind))
    };
    let ((ta, ka), (tb, kb)) = (read(&before)?, read(&after)?);
    if ka != kb {
        return Err(format!("{before} is a {} and {after} is a {}: compare takes two of one kind", ka.word(), kb.word()));
    }
    let mut lines: Vec<(String, String)>; // (what, words)
    let (code, summary);
    let mut notes: Vec<String> = Vec::new();
    match ka {
        Kind::Junit => {
            let (ra, rb) = (report(&ta), report(&tb));
            for (p, t, r) in [(&before, &ta, &ra), (&after, &tb, &rb)] {
                if let Some(fault) = &r.fault {
                    return Err(format!("{p} {}", fault.words(t)));
                }
            }
            let (a, b) = (&ra.cases, &rb.cases);
            if a.is_empty() || b.is_empty() {
                let empty = if a.is_empty() { &before } else { &after };
                let text = format!("Not checked: {empty} has no test cases, so nothing can be compared.\n");
                let v = json!({"kind": ka.word(), "before": before, "after": after, "result": "not checked", "exit": 5, "reason": format!("{empty} has no test cases")});
                return Ok((if json { format!("{v:#}\n") } else { text }, 5));
            }
            let found = compare_cases(a, b);
            let (broke, skipped, gone, unclear, moved) = (found.broke, found.skipped, found.gone, found.unclear, found.moved);
            lines = found.lines;
            let unshown = (rb.uncounted > 0).then(|| format!("{after} counts {} failure(s) or error(s) that no test case in it shows", rb.uncounted));
            if let Some(why) = &unshown {
                lines.push(("suite".into(), format!("Not checked now: {why}.")));
            }
            code = if broke > 0 { 3 } else if skipped + gone + unclear + moved > 0 || unshown.is_some() { 5 } else { 0 };
            let flaky_words = match lines.iter().filter(|l| l.0 == "flaky").count() {
                0 => String::new(),
                1 => " 1 test passed only after failed tries.".to_string(),
                n => format!(" {n} tests passed only after failed tries."),
            };
            summary = match code {
                3 => format!("{broke} test(s) fail that did not fail before.{flaky_words}"),
                5 => {
                    let left = (skipped > 0).then(|| format!("{skipped} test(s) are skipped that ran before or are new"));
                    let gone = (gone > 0).then(|| format!("{gone} test(s) are not in the run now"));
                    let unclear = (unclear > 0).then(|| format!("{unclear} name(s) stand for more than one test, and which of them failed or did not run is not known"));
                    let moved = (moved > 0).then(|| format!("{moved} test(s) are in a different suite than before, so they were moved or are different tests"));
                    format!("Not fully checked: {}.{flaky_words}", left.into_iter().chain(gone).chain(moved).chain(unclear).chain(unshown).collect::<Vec<_>>().join(", and "))
                }
                _ => format!("No test broke.{flaky_words}"),
            };
            let count = |n: usize| if n == 1 { "1 test case".to_string() } else { format!("{n} test cases") };
            notes.push(format!("{before}: {}. {after}: {}.", count(a.len()), count(b.len())));
            notes.extend(found.note);
        }
        Kind::PackageLock | Kind::UvLock => {
            let parse = |p: &str, t: &str| if ka == Kind::PackageLock { parse_package_lock(t).map_err(|e| format!("{p}: {e}")) } else { Ok(parse_uv_lock(t)) };
            let (a, b) = (parse(&before, &ta)?, parse(&after, &tb)?);
            if a.is_empty() || b.is_empty() {
                let empty = if a.is_empty() { &before } else { &after };
                let text = format!("Not checked: {empty} has no packages, so nothing can be compared.\n");
                let v = json!({"kind": ka.word(), "before": before, "after": after, "result": "not checked", "exit": 5, "reason": format!("{empty} has no packages")});
                return Ok((if json { format!("{v:#}\n") } else { text }, 5));
            }
            code = 0;
            lines = Vec::new();
            let (mut majors, mut n) = (0, 0);
            for c in compare_packages(&a, &b) {
                n += 1;
                match c {
                    PackageChange::Added { name, version } => lines.push(("added".into(), format!("Added: {name} {version}."))),
                    PackageChange::Removed { name, version } => lines.push(("removed".into(), format!("Removed: {name} {version}."))),
                    PackageChange::Changed { name, from, to, major_jump } => {
                        if major_jump { majors += 1 }
                        lines.push((if major_jump { "major" } else { "changed" }.into(), format!("Changed: {name} {from} to {to}{}.", if major_jump { " (MAJOR jump)" } else { "" })))
                    }
                }
            }
            summary = if n == 0 { "The same packages and versions.".to_string() } else { format!("{n} package change(s), {majors} major jump(s).") };
            notes.push(format!("{before}: {} packages. {after}: {} packages.", a.len(), b.len()));
        }
    }
    if json {
        let result = match code { 0 => "pass", 3 => "fail", _ => "not checked" };
        let rows: Vec<Value> = lines.iter().map(|(k, w)| json!({"change": k, "text": w})).collect();
        let v = json!({"kind": ka.word(), "before": before, "after": after, "result": result, "exit": code, "summary": summary, "notes": notes, "changes": rows});
        return Ok((format!("{v:#}\n"), code));
    }
    let mut out = format!("Compare {} {before} with {after}\n", ka.word());
    for n in &notes {
        out += &format!("{n}\n");
    }
    for (_, w) in &lines {
        out += &format!("{w}\n");
    }
    out += &format!("{summary}\n");
    Ok((out, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test plan E1 to E3, and audit L21: a test switched off is said, attributes on their own lines are read, and two
    /// cases of one name keep the failure.
    #[test]
    fn a_skipped_test_is_said_and_a_failure_is_never_hidden() {
        let a = parse_junit(r#"<testcase classname="m" name="x"/><testcase classname="m" name="y"><failure/></testcase>"#);
        let b = parse_junit(r#"<testcase classname="m" name="x"><skipped/></testcase><testcase classname="m" name="y"><skipped/></testcase>"#);
        assert_eq!(compare_junit(&a, &b), [TestChange::Skipped("m::x".into()), TestChange::Skipped("m::y".into())]);
        let lines = parse_junit("<testcase\n  classname=\"m\"\n  name=\"a\"><failure/></testcase>");
        assert_eq!(lines.get("m::a"), Some(&Outcome::Failed), "{lines:?}");
        let twice = parse_junit(r#"<testcase name="a"><failure/></testcase><testcase name="a"/>"#);
        assert_eq!(twice.get("a"), Some(&Outcome::Failed));
    }
    #[test]
    fn package_lock_v3_changes() {
        let a = r#"{"lockfileVersion":3,"packages":{"":{"name":"app"},
            "node_modules/left-pad":{"version":"1.3.0"},
            "node_modules/react":{"version":"17.0.2"},
            "node_modules/old":{"version":"0.1.0"}}}"#;
        let b = r#"{"lockfileVersion":3,"packages":{"":{"name":"app"},
            "node_modules/left-pad":{"version":"1.3.1"},
            "node_modules/react":{"version":"18.2.0"},
            "node_modules/@types/node":{"version":"20.1.0"}}}"#;
        let c = compare_packages(&parse_package_lock(a).unwrap(), &parse_package_lock(b).unwrap());
        assert!(c.contains(&PackageChange::Added { name: "@types/node".into(), version: "20.1.0".into() }));
        assert!(c.contains(&PackageChange::Removed { name: "old".into(), version: "0.1.0".into() }));
        assert!(c.contains(&PackageChange::Changed { name: "react".into(), from: "17.0.2".into(), to: "18.2.0".into(), major_jump: true }));
        assert!(c.contains(&PackageChange::Changed { name: "left-pad".into(), from: "1.3.0".into(), to: "1.3.1".into(), major_jump: false }));
        assert!(parse_package_lock(r#"{"lockfileVersion":1}"#).is_err());
    }

    #[test]
    fn uv_lock_changes() {
        let a = "version = 1\n\n[[package]]\nname = \"httpx\"\nversion = \"0.27.0\"\n\n[package.dependencies]\nx = 1\n\n[[package]]\nname = \"rich\"\nversion = \"13.7.0\"\n";
        let b = "version = 1\n\n[[package]]\nname = \"httpx\"\nversion = \"1.0.0\"\n";
        let c = compare_packages(&parse_uv_lock(a), &parse_uv_lock(b));
        assert_eq!(c.len(), 2);
        assert!(c.contains(&PackageChange::Changed { name: "httpx".into(), from: "0.27.0".into(), to: "1.0.0".into(), major_jump: true }));
    }

    /// The report that CTest 4.5.1 writes for a test that passes and then has `DISABLED TRUE`.
    #[test]
    fn a_disabled_ctest_test_is_skipped_and_not_passed() {
        let before = parse_junit("<testsuite><testcase name=\"off\" classname=\"off\" status=\"run\"></testcase></testsuite>");
        let after = parse_junit("<testsuite>\n\t<testcase name=\"off\" classname=\"off\" time=\"0\" status=\"disabled\">\n\t\t<system-out>Disabled</system-out>\n\t</testcase>\n</testsuite>");
        assert_eq!(after.get("off::off"), Some(&Outcome::Skipped));
        assert_eq!(compare_junit(&before, &after), [TestChange::Skipped("off::off".into())]);
        assert_eq!(parse_junit("<testcase name=\"a\" status=\"notrun\"/>").get("a"), Some(&Outcome::Skipped));
    }

    #[test]
    fn junit_compare() {
        let a = r#"<testsuite><testcase classname="m" name="a"/><testcase classname="m" name="b"><failure>x</failure></testcase>
            <testcase classname="m" name="c"></testcase><testcase classname="m" name="gone"/></testsuite>"#;
        let b = r#"<testsuite><testcase classname="m" name="a"><error/></testcase><testcase classname="m" name="b"/>
            <testcase classname="m" name="c"/><testcase classname="m" name="fresh"><skipped/></testcase></testsuite>"#;
        let c = compare_junit(&parse_junit(a), &parse_junit(b));
        assert!(c.contains(&TestChange::Broke("m::a".into(), Outcome::Passed)));
        assert!(c.contains(&TestChange::Fixed("m::b".into())));
        assert!(c.contains(&TestChange::Removed("m::gone".into(), Outcome::Passed)));
        assert!(c.contains(&TestChange::New("m::fresh".into(), Outcome::Skipped)));
        assert_eq!(c.len(), 4);
    }

    #[test]
    fn flaky_tests_pass_but_are_named_and_reruns_that_fail_are_failures() {
        let clean = r#"<testsuite><testcase classname="m" name="a"/><testcase classname="m" name="b"/><testcase classname="m" name="c"/></testsuite>"#;
        let flaky = r#"<testsuite>
            <testcase classname="m" name="a"><flakyFailure message="x"><stackTrace>t</stackTrace></flakyFailure><flakyError/><flakyFailure/></testcase>
            <testcase classname="m" name="b"><flakyFailure/></testcase>
            <testcase classname="m" name="c"><failure/><rerunFailure/></testcase></testsuite>"#;
        let (a, b) = (parse_junit(clean), parse_junit(flaky));
        assert_eq!(b["m::a"], Outcome::Passed, "a flaky test passed");
        assert_eq!(parse_flaky(flaky), BTreeMap::from([("m::a".to_string(), 3), ("m::b".to_string(), 1)]), "c failed, so it is not flaky");
        assert_eq!(flaky_now(&a, &parse_flaky(clean), &parse_flaky(flaky)), vec![("m::a".to_string(), 3, true), ("m::b".to_string(), 1, true)]);
        // Flaky before too: named, but not newly.
        assert_eq!(flaky_now(&b, &parse_flaky(flaky), &parse_flaky(flaky)), vec![("m::a".to_string(), 3, false), ("m::b".to_string(), 1, false)]);
        // A rerun that failed is a failure on its own.
        let rerun = parse_junit(r#"<testcase name="x"><rerunFailure/></testcase><testcase name="y"><rerunError/></testcase>"#);
        assert_eq!(rerun.values().copied().collect::<Vec<_>>(), [Outcome::Failed, Outcome::Failed]);
    }

    #[test]
    fn the_comparison_names_a_flaky_test_and_keeps_its_exit_code() {
        let dir = std::env::temp_dir().join(format!("kernel-flaky-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (p1, p2) = (dir.join("before.xml"), dir.join("after.xml"));
        std::fs::write(&p1, r#"<testsuite><testcase classname="m" name="a"/></testsuite>"#).unwrap();
        std::fs::write(&p2, r#"<testsuite><testcase classname="m" name="a"><flakyFailure/></testcase></testsuite>"#).unwrap();
        let args = [p1.to_string_lossy().into_owned(), p2.to_string_lossy().into_owned()];
        let (out, code) = run(&args).unwrap();
        assert_eq!(code, 0, "it still passed: {out}");
        assert!(out.contains("Flaky: m::a passed only after 1 failed try. It was a clean pass before."), "{out}");
        assert!(out.contains("1 test case. ") && out.contains(": 1 test case.\n"), "{out}");
        assert!(out.contains("No test broke. 1 test passed only after failed tries."), "{out}");
        // The old case is untouched: no flaky line.
        let (out, code) = run(&[args[0].clone(), args[0].clone()]).unwrap();
        assert!(code == 0 && !out.contains("Flaky"), "{out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A report that says the outcome in the tag alone.
    #[test]
    fn a_status_in_the_tag_is_no_pass() {
        let r = parse_junit("<testcase name=\"s\" status=\"skipped\"/><testcase name=\"f\" status=\"fail\"></testcase><testcase name=\"g\" status=\"Failed\"/><testcase name=\"p\" status=\"passed\"/><testcase name=\"r\" status=\"run\"/>");
        let of = |n: &str| r[n];
        assert_eq!([of("s"), of("f"), of("g"), of("p"), of("r")], [Outcome::Skipped, Outcome::Failed, Outcome::Failed, Outcome::Passed, Outcome::Passed]);
    }

    /// As `ctest --output-junit` of CTest 4.5.1 writes programs that end with 0.
    #[test]
    fn a_ctest_pass_is_held_against_what_the_library_counted() {
        let case = |n: &str, class: &str, out: &str| format!("<testcase name=\"{n}\" classname=\"{class}\" time=\"0\" status=\"run\">\n<properties/>\n<system-out>t.c:1:a:PASS\n{out}\n</system-out>\n</testcase>");
        let r = parse_junit(&[case("f", "f", "1 Tests 1 Failures 0 Ignored"), case("s", "s", "2 Tests 0 Failures 1 Ignored"), case("p", "p", "1 Tests 0 Failures 0 Ignored"), case("other", "tests.reader", "1 Tests 1 Failures 0 Ignored")].concat());
        assert_eq!([r["f::f"], r["s::s"], r["p::p"], r["tests.reader::other"]], [Outcome::Failed, Outcome::Skipped, Outcome::Passed, Outcome::Passed]);
    }

    #[test]
    fn what_a_test_printed_is_no_failure() {
        let r = parse_junit("<testsuite><!-- <failure/> --><testcase name=\"a\"><system-out><![CDATA[<error> sensor timeout </testcase>]]></system-out></testcase><testcase name=\"b\"><failure><![CDATA[x < 3]]></failure></testcase></testsuite>");
        assert_eq!(r, BTreeMap::from([("a".to_string(), Outcome::Passed), ("b".to_string(), Outcome::Failed)]));
        assert_eq!(elements("<!DOCTYPE x>a<![CDATA[b]]>c<!-- d -->e<![CDATA[f"), "<!DOCTYPE x>ace");
    }

    /// Three cases: a passed, b passed after one failed try, c failed. The quote in what a printed hid b and c.
    #[test]
    fn a_quote_in_what_a_test_printed_hides_no_test() {
        let text = "<testsuite><testcase name=\"a\"><system-out>i<n isn't reached</system-out></testcase><testcase name=\"b\"><flakyFailure/></testcase><testcase name=\"c\"><failure/></testcase></testsuite>";
        assert_eq!(parse_junit(text), BTreeMap::from([("a".to_string(), Outcome::Passed), ("b".to_string(), Outcome::Passed), ("c".to_string(), Outcome::Failed)]));
        assert_eq!(parse_flaky(text), BTreeMap::from([("b".to_string(), 1)]));
        assert_eq!(uncounted(text), None);
    }
}

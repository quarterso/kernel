//! Reads what test tools write, line by line. Each has its own words for a test that passed, and its own place for what
//! went wrong.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use quarter_cdev::wsl::{Place, place_of};
use serde_json::Value;

use crate::inner::{Held, Inner, Meant, meant, plain};
use crate::{Kit, Report, State, Trial};

/// What our runners for Python put in front of a line that is meant for us.
const MARK: &str = "\u{1e}quarter ";

/// What one test said. The end says most, and the beginning says how it came to it, so the middle goes.
#[derive(Default, Clone)]
struct Said {
    head: Vec<String>,
    tail: VecDeque<String>,
    left: usize,
}

impl Said {
    fn push(&mut self, l: &str) {
        if self.head.len() < 100 {
            return self.head.push(l.into());
        }
        self.tail.push_back(l.into());
        if self.tail.len() > 300 {
            self.tail.pop_front();
            self.left += 1;
        }
    }

    fn of(t: &str) -> String {
        let mut s = Said::default();
        t.lines().for_each(|l| s.push(l));
        s.text()
    }

    fn text(&self) -> String {
        let left = (self.left > 0).then(|| format!("[{} lines are left out here]", self.left));
        self.head.iter().chain(left.iter()).chain(&self.tail).map(String::as_str).collect::<Vec<_>>().join("\n").trim_matches('\n').into()
    }
}

/// A test that began and did not say yet how it ended.
struct Open {
    id: String,
    group: String,
    name: String,
    state: Option<State>,
    said: Said,
    place: Option<(PathBuf, usize)>,
    seconds: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum Broken {
    No,
    Build,
    Crash,
}

pub struct Reader {
    kit: Kit,
    dir: PathBuf,
    /// The same with every link followed, as tools may write it.
    real: PathBuf,
    place: Place,
    only: HashSet<String>,
    trials: Vec<Trial>,
    /// How often a name was in a group already.
    seen: HashMap<(String, String), usize>,
    said: HashMap<usize, Said>,
    group: String,
    groups: HashMap<String, usize>,
    /// The test whose words follow.
    of: Option<usize>,
    open: Vec<Open>,
    /// The last lines that belong to no test.
    loose: VecDeque<String>,
    /// From the first mistake on, and from the first line that may be one.
    sure: Vec<String>,
    maybe: Vec<String>,
    /// Of Go: what each test said, by package and name.
    words: BTreeMap<(String, String), Said>,
    /// Of CTest: what the library in each running program counted, and what the program printed, by the number of the test.
    inner: HashMap<u32, (Inner, Said)>,
    /// The tests that CTest is told to pass in another way, and its list of them while it is being read.
    meant: HashMap<String, Meant>,
    listing: Option<String>,
    /// Of make: what the libraries in all of its programs counted.
    heard: Inner,
    /// The name that Go's module has.
    module: String,
    broken: Broken,
    /// It said itself that there was nothing to test.
    quiet: bool,
}

/// What is said when make found nothing to do for the tests.
const NOTHING: &str = "make ran no test. Either a file or folder with the name of the target is there, so make thinks that it is done, or the target has no commands. If the Makefile has commands for it, add this line to the Makefile: .PHONY: test";

/// Whether this line of make says that it did nothing for the target of the tests: "make: 'test' is up to date." or
/// "make: Nothing to be done for 'check'.". Old ones quote `test'. Make says it only when it ran no command at all.
pub fn make_ran_nothing(l: &str) -> bool {
    l.contains("make: ") && ["test'", "tests'", "check'"].iter().any(|t| l.contains(t)) && (l.contains("is up to date") || l.contains("Nothing to be done for"))
}

/// A place in a text: "src/a.c:12", also with a column, in brackets, or with a drive in front.
pub(crate) fn spot(text: &str) -> Option<(PathBuf, usize)> {
    const KINDS: &[&str] = &["rs", "py", "go", "c", "cc", "cpp", "cxx", "h", "hpp", "ino", "js", "jsx", "ts", "tsx", "mjs", "cjs", "java", "kt", "swift", "zig", "v", "sv", "vhd"];
    text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '\'' | '"' | ',' | '[' | ']')).find_map(|w| {
        let w = w.strip_prefix("file://").unwrap_or(w);
        let from = if w.as_bytes().get(1) == Some(&b':') { 2 } else { 0 };
        let at = from + w.get(from..)?.find(':')?;
        let line: String = w[at + 1..].chars().take_while(char::is_ascii_digit).collect();
        let kind = w[..at].rsplit_once('.')?.1;
        (KINDS.contains(&kind)).then_some(())?;
        Some((PathBuf::from(&w[..at]), line.parse().ok().filter(|n| *n > 0)?))
    })
}

impl Reader {
    pub fn new(kit: Kit, dir: &Path, only: &[String]) -> Reader {
        let module = std::fs::read_to_string(dir.join("go.mod")).unwrap_or_default().lines().find_map(|l| l.strip_prefix("module ")).unwrap_or("").trim().to_string();
        Reader { kit, dir: dir.into(), real: dir.canonicalize().unwrap_or(dir.into()), place: place_of(dir), only: only.iter().cloned().collect(), trials: vec![], seen: HashMap::new(), said: HashMap::new(), group: String::new(), groups: HashMap::new(), of: None, open: vec![], loose: VecDeque::new(), sure: vec![], maybe: vec![], words: BTreeMap::new(), inner: HashMap::new(), meant: HashMap::new(), listing: None, heard: Inner::default(), module, broken: Broken::No, quiet: false }
    }

    fn add(&mut self, id: &str, group: &str, name: &str, state: State, seconds: Option<f64>, said: &str) -> Vec<Trial> {
        // Two tests of one name are two rows, or the second would hide that the first one failed.
        let n = self.seen.entry((group.into(), name.into())).or_default();
        *n += 1;
        let name = if *n > 1 { format!("{name} ({n})") } else { name.into() };
        let t = Trial { id: id.into(), group: group.into(), name, state, seconds, said: Said::of(said), place: None };
        self.trials.push(t.clone());
        vec![t]
    }

    fn at(&mut self, place: Option<(PathBuf, usize)>) -> Vec<Trial> {
        let Some(t) = self.trials.last_mut() else { return vec![] };
        t.place = place;
        vec![t.clone()]
    }

    fn say(&mut self, l: &str) {
        if let Some(i) = self.of {
            self.said.entry(i).or_default().push(l);
        }
    }

    /// The test of this name that failed and has said nothing yet. Two files can have one of the same name.
    fn failed(&self, fits: impl Fn(&Trial) -> bool) -> Option<usize> {
        let all = || self.trials.iter().enumerate().filter(|t| t.1.state == State::Failed && fits(t.1));
        all().find(|t| !self.said.contains_key(&t.0)).or_else(|| all().next_back()).map(|t| t.0)
    }

    fn loose(&mut self, l: &str) {
        if l.trim().is_empty() {
            return;
        }
        self.quiet |= ["no tests ran", "No tests were found", "NO TESTS RAN", "No test files found", "No tests found"].iter().any(|w| l.contains(w));
        let sure = l.starts_with("error") || self.kit != Kit::Cargo && l.contains(": error") || self.kit == Kit::Go && l.starts_with("# ");
        for (list, yes) in [(&mut self.sure, sure), (&mut self.maybe, l.contains("Error"))] {
            if yes || !list.is_empty() { list.push(l.into()) }
            list.truncate(400);
        }
        self.loose.push_back(l.into());
        if self.loose.len() > 400 {
            self.loose.pop_front();
        }
    }

    /// Hears a line, and gives the tests that ended with it.
    pub fn line(&mut self, l: &str) -> Vec<Trial> {
        if matches!(self.kit, Kit::Pytest | Kit::Unittest) && let Some(i) = l.find(MARK) {
            return serde_json::from_str(&l[i + MARK.len()..]).map_or(vec![], |v| self.told(&v));
        }
        if self.kit == Kit::Go && l.starts_with('{') && let Ok(v) = serde_json::from_str(l) {
            return self.go(&v);
        }
        // A test program can be told to print in colour. Its words are read without.
        let clean = if matches!(self.kit, Kit::Ctest | Kit::PlatformIo | Kit::Make) { plain(l) } else { l.into() };
        let l = &*clean;
        if self.kit == Kit::Ctest && self.listed(l) {
            return vec![];
        }
        self.loose(l);
        match self.kit {
            Kit::Cargo => self.cargo(l),
            Kit::Ctest => self.ctest(l),
            Kit::PlatformIo | Kit::Make => self.make(l),
            // Python's speak through our runners, and these write a report.
            Kit::Go | Kit::Pytest | Kit::Unittest | Kit::Vitest | Kit::Jest => vec![],
        }
    }

    fn cargo(&mut self, l: &str) -> Vec<Trial> {
        let t = l.trim_start();
        if let Some(r) = t.strip_prefix("Running ").filter(|r| r.ends_with(')')) {
            let (what, file) = r.split_once(" (").unwrap_or((r, ""));
            let of = file.trim_end_matches(')').rsplit(['/', '\\']).next().unwrap_or("").trim_end_matches(".exe");
            let name = format!("{}: {}", of.rsplit_once('-').map_or(of, |x| x.0), what.trim_start_matches("unittests "));
            // Two crates can have a "tests/cli.rs". Cargo starts them in the same order each time.
            let n = self.groups.entry(name.clone()).or_default();
            *n += 1;
            self.group = if *n > 1 { format!("{name} ({n})") } else { name };
            self.of = None;
        } else if let Some(r) = t.strip_prefix("Doc-tests ") {
            (self.group, self.of) = (format!("{r}: in the docs"), None);
        } else if let Some((name, end)) = l.strip_prefix("test ").filter(|r| !r.starts_with("result:")).and_then(|r| r.rsplit_once(" ... ")) {
            let name = name.trim_end_matches(" - should panic").trim_end_matches(" - compile fail").trim_end_matches(" - compile");
            let state = match end.split([',', ' ', '<']).next().unwrap_or("") { "ok" => State::Passed, "FAILED" => State::Failed, "ignored" => State::Skipped, _ => return vec![] };
            let group = self.group.clone();
            return self.add(name, &group, name, state, None, if state == State::Skipped { end.split_once(", ").map_or("", |x| x.1) } else { "" });
        } else if let Some(name) = l.strip_prefix("---- ").and_then(|r| r.strip_suffix(" stdout ----")) {
            let group = self.group.clone();
            self.of = self.failed(|t| t.id == name && t.group == group).or_else(|| self.failed(|t| t.id == name));
        } else if l == "failures:" || l.starts_with("test result:") {
            self.of = None;
        } else if l.starts_with("error: could not compile") || l.starts_with("error: no such command") || l.starts_with("error: failed to") {
            self.broken = Broken::Build;
        } else if l.contains("process didn't exit successfully") && !l.contains("(exit status: 101)") && !l.contains("(exit code: 101)") && self.broken == Broken::No {
            // 101 is how a program ends whose tests failed. With any other, those that were left did not run.
            self.broken = Broken::Crash;
        } else {
            self.say(l);
        }
        vec![]
    }

    /// What our runners say of pytest and unittest: {"at": "begins", "id": "tests/test_a.py::test_x"}.
    fn told(&mut self, v: &Value) -> Vec<Trial> {
        let text = |k: &str| v[k].as_str().unwrap_or("");
        let id = text("id").to_string();
        let state = match text("state") { "passed" => Some(State::Passed), "failed" => Some(State::Failed), "skipped" => Some(State::Skipped), _ => None };
        let place = v["place"].as_array().and_then(|p| Some((self.home(p.first()?.as_str()?), p.get(1)?.as_u64()? as usize)));
        let (group, name) = if self.kit == Kit::Unittest { (text("file").to_string(), text("name").to_string()) } else { let (f, n) = id.split_once("::").unwrap_or((&id, "the whole file")); (f.to_string(), n.replace("::", " ")) };
        let new = |said: Said| Open { id: id.clone(), group: group.clone(), name: name.clone(), state: None, said, place: None, seconds: 0. };
        let at = text("at");
        match at {
            "begins" => { if !self.open.iter().any(|o| o.id == id) { self.open.push(new(Said::default())) } return vec![] }
            "over" => { self.quiet |= v["code"] == 5; return vec![] }
            "" => return vec![],
            _ => {}
        }
        let i = self.open.iter().position(|o| o.id == id).unwrap_or_else(|| { self.open.push(new(Said::default())); self.open.len() - 1 });
        let o = &mut self.open[i];
        o.seconds += v["seconds"].as_f64().unwrap_or(0.);
        if at == "unread" {
            o.name = if state == Some(State::Failed) { "the file could not be read".into() } else { o.name.clone() };
        }
        // That setting up went well says nothing yet. And what failed once stays so, whatever comes after it.
        if o.state != Some(State::Failed) && !(at == "setup" && state == Some(State::Passed)) && !(at == "teardown" && state == Some(State::Passed)) {
            o.state = state;
        }
        if !text("said").is_empty() {
            text("said").lines().for_each(|l| o.said.push(l));
        }
        o.place = o.place.take().or(place);
        if matches!(at, "setup" | "call") {
            return vec![];
        }
        let o = self.open.remove(i);
        let state = o.state.unwrap_or(State::Passed);
        self.add(&o.id, &o.group, &o.name, state, Some(o.seconds), &o.said.text());
        self.at(o.place)
    }

    fn go(&mut self, v: &Value) -> Vec<Trial> {
        let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let (package, test, out) = (text("Package"), text("Test"), text("Output"));
        let open = |t: &str| Open { id: format!("{package} {t}"), group: package.clone(), name: t.into(), state: None, said: Said::default(), place: None, seconds: 0. };
        match text("Action").as_str() {
            "output" | "build-output" => {
                let o = out.trim_end_matches('\n');
                let t = o.trim_start();
                // The frame that Go puts around each test. A line that a test printed itself stays.
                let frame = t.starts_with("=== ") || ["PASS: ", "FAIL: ", "SKIP: ", "BENCH: "].iter().any(|w| t.strip_prefix("--- ").is_some_and(|r| r.starts_with(w))) || test.is_empty() && (o == "PASS" || o == "FAIL" || ["ok  \t", "FAIL\t", "?   \t", "exit status "].iter().any(|p| o.starts_with(p)));
                if !frame {
                    if test.is_empty() { self.loose(o) }
                    self.words.entry((package, test)).or_default().push(o);
                }
            }
            "run" if !test.is_empty() => { let o = open(&test); self.open.push(o) }
            "build-fail" => self.broken = Broken::Build,
            a @ ("pass" | "fail" | "skip") if !test.is_empty() => {
                let state = match a { "pass" => State::Passed, "fail" => State::Failed, _ => State::Skipped };
                self.open.retain(|o| o.group != package || o.name != test);
                return self.go_ends(&package, &test, state, v["Elapsed"].as_f64());
            }
            "pass" | "fail" | "skip" => {
                // Tests that are still open went down with their program.
                let left: Vec<Open> = { let (a, b) = std::mem::take(&mut self.open).into_iter().partition(|o| o.group == package); self.open = b; a };
                let out: Vec<Trial> = left.into_iter().flat_map(|o| self.go_ends(&package, &o.name, State::Failed, None)).collect();
                if !out.is_empty() { return out }
                // A package that failed with no failed test in it did not build, or something outside of a test went wrong.
                if text("Action") == "fail" && self.broken == Broken::No && !self.trials.iter().any(|t| t.group == package && t.state == State::Failed) {
                    self.broken = if self.trials.iter().any(|t| t.group == package) { Broken::Crash } else { Broken::Build };
                }
            }
            _ => {}
        }
        vec![]
    }

    fn go_ends(&mut self, package: &str, test: &str, state: State, seconds: Option<f64>) -> Vec<Trial> {
        let said = self.words.remove(&(package.into(), test.into())).filter(|_| state != State::Passed).unwrap_or_default().text();
        let said = if state == State::Failed && seconds.is_none() { format!("It began, and did not end. The program ended in the middle of it.\n{said}") } else { said };
        self.add(&format!("{package} {test}"), package, test, state, seconds, &said);
        // It names the file alone, and the package says the folder.
        let inside = package.strip_prefix(&self.module).unwrap_or("").trim_start_matches('/');
        let place = said.lines().filter_map(spot).map(|(f, n)| (self.home(&f.to_string_lossy()), n)).find(|p| !p.0.is_absolute()).map(|(f, n)| (if f.components().count() > 1 { f } else { Path::new(inside).join(f) }, n));
        self.at(place.filter(|_| state == State::Failed))
    }

    /// Whether the line is of the list of `ctest --show-only=json-v1`: from a "{" alone to a "}" at the edge.
    fn listed(&mut self, l: &str) -> bool {
        let l = l.trim_end();
        match self.listing.as_mut() {
            None if l == "{" => self.listing = Some("{\n".into()),
            None => return false,
            // Something else printed that bracket.
            Some(t) if t == "{\n" && !l.trim_start().starts_with('"') => {
                self.listing = None;
                return false;
            }
            Some(t) => {
                // CTest ends the list without a line break, so its next words can stand behind the last bracket.
                let over = l.starts_with('}');
                t.push_str(if over { "}" } else { l });
                t.push('\n');
                if over {
                    self.meant.extend(meant(&self.listing.take().unwrap_or_default()));
                }
            }
        }
        true
    }

    fn ctest(&mut self, l: &str) -> Vec<Trial> {
        let t = l.trim_start();
        if let Some((n, _)) = t.strip_prefix("Start ").and_then(|r| r.split_once(": ")) {
            self.of = None;
            if let Ok(n) = n.trim().parse::<u32>() { self.inner.insert(n, Default::default()); }
            return vec![];
        }
        // "3: words" is what the running test 3 prints, and "test 3" stands before it starts.
        let printed = l.split_once(':').and_then(|(n, w)| Some((n.trim().parse::<u32>().ok()?, w)));
        if let Some((n, words)) = printed && let Some((i, said)) = self.inner.get_mut(&n) {
            i.hear(words);
            // The cases that passed say nothing of the one that did not.
            if !words.contains(":PASS") {
                said.push(words.strip_prefix(' ').unwrap_or(words));
            }
            return vec![];
        }
        if t.strip_prefix("test ").is_some_and(|n| n.parse::<u32>().is_ok()) {
            return vec![];
        }
        // " 1/3 Test  #1: name ......   Passed    0.01 sec"
        let rest = t.split_once(" Test ").filter(|x| x.0.split_once('/').is_some_and(|(a, b)| a.trim().parse::<u32>().is_ok() && b.trim().parse::<u32>().is_ok())).and_then(|x| x.1.trim_start().strip_prefix('#')).and_then(|r| r.split_once(": "));
        let Some((number, rest)) = rest else {
            if t.starts_with("The following tests FAILED") || t.contains("% tests passed") { self.of = None }
            self.say(l);
            return vec![];
        };
        let cut = rest.find(" ..").or(rest.find("   ")).unwrap_or(rest.len());
        let (name, end) = (rest[..cut].trim().to_string(), rest[cut..].trim_start_matches([' ', '.', '*']));
        let state = if end.starts_with("Passed") { State::Passed } else if end.starts_with("Skipped") || end.starts_with("Not Run (Disabled)") { State::Skipped } else { State::Failed };
        let seconds = end.strip_suffix(" sec").and_then(|e| e.rsplit(' ').next()?.parse().ok());
        let why = if state == State::Failed && !end.starts_with("Failed") { end.split("  ").next().unwrap_or("") } else { "" };
        // The program ended with 0. Its own library may have counted a case that failed, or one that did not run.
        let (inner, words) = number.trim().parse::<u32>().ok().and_then(|n| self.inner.remove(&n)).filter(|_| state == State::Passed).unwrap_or_default();
        let mut place = None;
        let (state, why) = match self.meant.get(&name).cloned().unwrap_or_default().held(&inner) {
            // CTest prints the words of a failed test once more, and not of this one, which it passed.
            Held::Failed(w) => {
                let words = words.text();
                place = words.lines().filter(|l| [":FAIL", "Failure", ": error"].iter().any(|k| l.contains(k))).find_map(spot).map(|(f, n)| (self.home(&f.to_string_lossy()), n));
                (State::Failed, format!("{w}\n{words}"))
            }
            Held::Open(w) => (State::Skipped, w),
            Held::Pass => (state, why.to_string()),
        };
        let mut out = self.add(&name, "", &name, state, seconds, &why);
        if place.is_some() {
            out = self.at(place);
        }
        self.of = (state == State::Failed).then(|| self.trials.len() - 1);
        out
    }

    /// The words of many small test libraries for C and C++, and TAP.
    fn make(&mut self, l: &str) -> Vec<Trial> {
        let t = l.trim();
        if self.kit == Kit::Make {
            self.heard.hear(l);
        }
        let group = self.group.clone();
        if self.kit == Kit::PlatformIo {
            // "Processing test_calc in native environment".
            if let Some((g, e)) = t.strip_prefix("Processing ").and_then(|r| r.strip_suffix(" environment")).and_then(|r| r.split_once(" in ")) {
                (self.group, self.of) = (format!("{g}\n{e}"), None);
                return vec![];
            }
            // Behind it stands each failed test once more.
            if t.starts_with('=') && t.contains(" SUMMARY ") {
                self.group = "\n".into();
            }
            if self.group == "\n" {
                return vec![];
            }
        }
        let state = |w: &str| match w { "PASS" | "PASSED" | "OK" => Some(State::Passed), "FAIL" | "FAILED" | "XPASS" | "ERROR" | "ERRORED" => Some(State::Failed), "IGNORE" | "IGNORED" | "SKIP" | "SKIPPED" => Some(State::Skipped), _ => None };
        let pio = |g: &str| g.replace('\n', ", ");
        // "test/a.c:12: test_x: Expected 1 Was 2\t[FAILED]", and without a place "Sums.Adds\t[PASSED]".
        if let Some((a, st)) = t.rsplit_once('[').and_then(|(a, w)| Some((a, state(w.strip_suffix(']')?)?))).filter(|x| self.kit == Kit::PlatformIo && x.0.ends_with(['\t', ' '])) {
            let at = spot(a).filter(|p| a.starts_with(&*p.0.to_string_lossy()));
            let rest = at.as_ref().map_or(a, |(f, n)| a[f.to_string_lossy().len() + 1 + n.to_string().len()..].trim_start_matches(':')).trim();
            let (name, why) = rest.split_once(": ").unwrap_or((rest.trim_end_matches(':'), ""));
            if !name.is_empty() {
                self.add(&format!("{group}\n{name}"), &pio(&group), name, st, None, why);
                return self.at(at);
            }
        }
        // Unity: "test/a.c:12:test_x:FAIL: Expected 1 Was 2".
        if let Some((file, line)) = spot(t).filter(|p| t.starts_with(&*p.0.to_string_lossy())) {
            let after = &t[file.to_string_lossy().len() + 1 + line.to_string().len()..];
            let mut p = after.strip_prefix(':').unwrap_or(after).trim().splitn(3, ':');
            let (name, st, why) = (p.next().unwrap_or(""), state(p.next().unwrap_or("").trim()), p.next().unwrap_or("").trim());
            if let Some(st) = st.filter(|_| !name.is_empty() && !name.contains(' ')) {
                let g = if group.is_empty() { file.to_string_lossy().into_owned() } else { pio(&group) };
                self.add(&if group.is_empty() { name.to_string() } else { format!("{group}\n{name}") }, &g, name, st, None, why);
                return self.at(Some((file, line)));
            }
        }
        // GoogleTest: "[  FAILED  ] Sums.Adds (0 ms)", after what went wrong.
        if let Some((w, r)) = t.strip_prefix('[').and_then(|r| r.split_once("] ")) {
            let name = r.split([' ', ',']).next().unwrap_or("");
            let w = w.trim();
            if w == "RUN" {
                // One that is still open ended its program, and this is the next.
                let out = self.left();
                self.open.push(Open { id: name.into(), group: String::new(), name: name.into(), state: None, said: Said::default(), place: None, seconds: 0. });
                self.of = None;
                return out;
            }
            if let Some(st) = state(w) {
                if self.open.last().is_some_and(|o| o.id == name) {
                    let ms = r.rsplit_once('(').and_then(|x| x.1.strip_suffix(" ms)")?.parse::<f64>().ok());
                    let (g, n) = name.split_once('.').unwrap_or(("", name));
                    let said = self.open.pop().map(|o| o.said.text()).filter(|_| st != State::Passed).unwrap_or_default();
                    return self.add(name, g, n, st, ms.map(|m| m / 1000.), &said);
                }
                return vec![];
            }
            if w.chars().all(|c| c == '=' || c == '-') {
                return vec![];
            }
        }
        if let Some(o) = self.open.last_mut() {
            o.said.push(l);
            return vec![];
        }
        // TAP: "not ok 2 - name # SKIP why".
        if let Some((good, r)) = t.strip_prefix("not ok").map(|r| (false, r)).or(t.strip_prefix("ok").map(|r| (true, r))).filter(|x| x.1.trim_start().starts_with(|c: char| c.is_ascii_digit()) || x.1.starts_with(" - ")) {
            let r = r.trim_start();
            let number: String = r.chars().take_while(char::is_ascii_digit).collect();
            let r = r[number.len()..].trim_start().trim_start_matches("- ");
            let (name, mark) = r.split_once(" # ").or(r.strip_prefix("# ").map(|m| ("", m))).unwrap_or((r, ""));
            let up = mark.to_uppercase();
            let st = if up.starts_with("SKIP") || up.starts_with("TODO") { State::Skipped } else if good { State::Passed } else { State::Failed };
            let name = if name.trim().is_empty() { format!("test {number}") } else { name.trim().into() };
            let out = self.add(&name, &pio(&group), &name, st, None, if st == State::Skipped { mark.split_once(' ').map_or("", |x| x.1) } else { "" });
            self.of = (st == State::Failed).then(|| self.trials.len() - 1);
            return out;
        }
        // Automake: "FAIL: name".
        if let Some((st, name)) = t.split_once(": ").and_then(|(w, n)| Some((state(w)?, n))).filter(|x| !x.1.contains(' ')) {
            return self.add(name, &pio(&group), name, st, None, "");
        }
        self.say(t.trim_start_matches("# "));
        vec![]
    }

    /// The tests that began and never said how they ended.
    fn left(&mut self) -> Vec<Trial> {
        std::mem::take(&mut self.open).into_iter().flat_map(|o| {
            let (g, n) = if self.kit == Kit::Make || self.kit == Kit::PlatformIo { o.name.split_once('.').map_or((String::new(), o.name.clone()), |(a, b)| (a.into(), b.into())) } else { (o.group, o.name) };
            self.add(&o.id, &g, &n, State::Failed, None, &format!("It began, and did not end. The program ended in the middle of it.\n{}", o.said.text()));
            self.at(o.place)
        }).collect()
    }

    /// The whole report of Vitest and Jest.
    pub fn report(&mut self, text: &str) {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return self.broken = Broken::Build };
        for f in v["testResults"].as_array().into_iter().flatten() {
            let group = self.home(f["name"].as_str().unwrap_or("")).to_string_lossy().replace('\\', "/");
            let all = f["assertionResults"].as_array().cloned().unwrap_or_default();
            if all.is_empty() && f["status"] == "failed" {
                self.add(&group, &group, "the file could not be read", State::Failed, None, f["message"].as_str().unwrap_or(""));
            }
            for a in all {
                let state = match a["status"].as_str() { Some("passed") => State::Passed, Some("failed") => State::Failed, _ => State::Skipped };
                let full = a["fullName"].as_str().unwrap_or("").trim().to_string();
                let id = format!("{group}\n{full}");
                // Asked for some, they tell of the others in the file as left out. Those keep what they were.
                if state == State::Skipped && !self.only.is_empty() && !self.only.contains(&id) && !self.only.contains(&group) {
                    continue;
                }
                let said = a["failureMessages"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("\n");
                self.add(&id, &group, &full, state, a["duration"].as_f64().map(|d| d / 1000.), &said);
                let here = said.lines().filter(|l| l.replace('\\', "/").contains(&group)).find_map(spot);
                self.at(here.map(|h| (PathBuf::from(&group), h.1)).or(a["location"]["line"].as_u64().map(|n| (PathBuf::from(&group), n as usize))));
            }
        }
    }

    /// A path that a tool wrote, from the folder of the suite on where it is inside.
    fn home(&self, p: &str) -> PathBuf {
        let p = if p.starts_with('/') || p.contains('\\') { self.place.back(p) } else { PathBuf::from(p) };
        p.strip_prefix(&self.real).or(p.strip_prefix(&self.dir)).map(Path::to_path_buf).unwrap_or(p)
    }

    /// What tests said after they were told, and where they failed by it.
    fn places(&mut self) {
        for (i, s) in std::mem::take(&mut self.said) {
            let before = std::mem::take(&mut self.trials[i].said);
            self.trials[i].said = if before.is_empty() { s.text() } else { format!("{before}\n{}", s.text()) };
        }
        for i in 0..self.trials.len() {
            let t = &self.trials[i];
            if t.state != State::Failed || t.place.is_some() { continue }
            let found = match self.kit {
                // "thread 'x' panicked at src/lib.rs:8:9:". What stands after it is the trace.
                Kit::Cargo => t.said.lines().find_map(|l| l.split_once("panicked at ").and_then(|x| spot(x.1))),
                Kit::Vitest | Kit::Jest | Kit::Go | Kit::Pytest | Kit::Unittest => None,
                _ => t.said.lines().find_map(spot),
            };
            self.trials[i].place = found.map(|(f, n)| (self.home(&f.to_string_lossy()), n));
        }
    }

    pub fn end(mut self, good: bool, stopped: bool) -> Report {
        if !stopped {
            self.left();
        }
        // What a library counted and no line of a single test showed.
        let shown = |s: State| self.trials.iter().filter(|t| t.state == s).count() as u64;
        let hidden = Inner { failed: self.heard.failed.saturating_sub(shown(State::Failed)), left: self.heard.left.saturating_sub(shown(State::Skipped)), by: self.heard.by };
        if self.kit == Kit::Make && good && !stopped && let Some(why) = hidden.against() {
            let name = if self.trials.is_empty() { "all of it" } else { "cases without a line of their own" };
            self.add("all", "", name, if hidden.failed > 0 { State::Failed } else { State::Skipped }, None, &why);
        } else if self.kit == Kit::Make && self.trials.is_empty() && good && !stopped && self.loose.iter().any(|l| make_ran_nothing(l)) {
            // Make ended well because it did nothing. That is no test that passed.
            self.add("all", "", "all of it", State::Skipped, None, NOTHING);
        } else if self.kit == Kit::Make && self.trials.is_empty() && !stopped {
            // Nothing here speaks of single tests, so the whole is one.
            let said = if good { String::new() } else { self.loose.iter().skip(self.loose.len().saturating_sub(80)).cloned().collect::<Vec<_>>().join("\n") };
            self.add("all", "", "all of it", if good { State::Passed } else { State::Failed }, None, &said);
        }
        self.places();
        let quiet = self.quiet && self.trials.is_empty();
        if self.broken == Broken::No && !good && !quiet && !self.trials.iter().any(|t| t.state == State::Failed) {
            // It ended badly, and no test says why. Never may that look good.
            self.broken = if self.trials.is_empty() { Broken::Build } else { Broken::Crash };
        }
        let broken = (self.broken != Broken::No && !stopped).then(|| {
            // From the first mistake on. What was said before it is about files that did build. After a crash, the end.
            let list = if self.broken == Broken::Crash { &[][..] } else if !self.sure.is_empty() { &self.sure } else { &self.maybe };
            if list.is_empty() { self.loose.iter().skip(self.loose.len().saturating_sub(60)).cloned().collect::<Vec<_>>().join("\n") } else { list.join("\n") }
        });
        Report { trials: self.trials, broken, ..Report { stopped, ..Report::default() } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(kit: Kit, text: &str, good: bool) -> (Report, usize) {
        let mut r = Reader::new(kit, Path::new("/p"), &[]);
        let heard = text.lines().map(|l| r.line(l).len()).sum();
        (r.end(good, false), heard)
    }

    fn short(r: &Report) -> Vec<(&str, &str, State, Option<(&str, usize)>)> {
        r.trials.iter().map(|t| (t.group.as_str(), t.name.as_str(), t.state, t.place.as_ref().map(|p| (p.0.to_str().unwrap(), p.1)))).collect()
    }

    #[test]
    fn a_place_is_found_in_a_text() {
        let s = |t: &str| spot(t).map(|p| (p.0.to_str().unwrap().to_string(), p.1));
        assert_eq!(s("at Object.<anonymous> (/p/src/a.test.ts:12:5)"), Some(("/p/src/a.test.ts".into(), 12)));
        assert_eq!(s("C:\\x\\a.c:7: main: Assertion"), Some(("C:\\x\\a.c".into(), 7)));
        assert_eq!((s("12:30 at noon"), s("http://x.com:80"), s("a.b:c.rs"), s("")), (None, None, None, None));
    }

    #[test]
    fn ctest_and_what_stands_behind_make_are_read() {
        let (r, _) = read(Kit::Ctest, "Test project /p/build\n    Start 1: adds\n1/4 Test #1: adds .............................   Passed    0.01 sec\n    Start 2: sub.wrong\n2/4 Test #2: sub.wrong ........................***Failed    0.20 sec\nwrong: /p/src/a.c:7: main: Assertion `x == 2' failed.\n    Start 3: hangs\n3/4 Test #3: hangs ............................***Timeout   5.00 sec\n    Start 4: board\n4/4 Test #4: board ............................***Skipped   0.00 sec\n\n33% tests passed, 2 tests failed out of 4\n\nThe following tests FAILED:\n\t  2 - sub.wrong (Failed)\n", false);
        assert_eq!(short(&r), [("", "adds", State::Passed, None), ("", "sub.wrong", State::Failed, Some(("src/a.c", 7))), ("", "hangs", State::Failed, None), ("", "board", State::Skipped, None)]);
        assert_eq!((r.trials[1].seconds, r.trials[2].said.as_str(), r.trials[1].said.lines().count()), (Some(0.2), "Timeout", 1));

        let (r, _) = read(Kit::Make, "gcc -o t t.c\ntest/t.c:12:test_adds:PASS\ntest/t.c:20:test_wrong:FAIL: Expected 1 Was 2\ntest/t.c:30:test_board:IGNORE: no board\n-----------------------\n3 Tests 1 Failures 1 Ignored\nFAIL\nmake: *** [test] Error 1", false);
        assert_eq!(short(&r), [("test/t.c", "test_adds", State::Passed, Some(("test/t.c", 12))), ("test/t.c", "test_wrong", State::Failed, Some(("test/t.c", 20))), ("test/t.c", "test_board", State::Skipped, Some(("test/t.c", 30)))]);
        assert_eq!(r.trials[1].said, "Expected 1 Was 2");

        let (r, _) = read(Kit::PlatformIo, "Processing test_calc in native environment\nBuilding...\ntest/test_calc/a.cpp:43: test_adds\t[PASSED]\ntest/test_calc/a.cpp:50: test_wrong: Expected 32 Was 33\t[FAILED]\nProcessing test_io in uno environment\ntest/test_io/b.cpp:9: test_pin\t[IGNORED]\nSums/adds two numbers\t[PASSED]\n======= SUMMARY =======\ntest/test_calc/a.cpp:50:test_wrong:FAIL: Expected 32 Was 33", false);
        assert_eq!(short(&r), [("test_calc, native", "test_adds", State::Passed, Some(("test/test_calc/a.cpp", 43))), ("test_calc, native", "test_wrong", State::Failed, Some(("test/test_calc/a.cpp", 50))), ("test_io, uno", "test_pin", State::Skipped, Some(("test/test_io/b.cpp", 9))), ("test_io, uno", "Sums/adds two numbers", State::Passed, None)]);
        assert_eq!(r.trials[2].id, "test_io\nuno\ntest_pin");

        let (r, _) = read(Kit::Make, "[==========] Running 2 tests from 1 test suite.\n[ RUN      ] Sums.Adds\n[       OK ] Sums.Adds (3 ms)\n[ RUN      ] Sums.Wrong\n/p/src/a_test.cc:9: Failure\nExpected equality of these values:\n  1\n  2\n[  FAILED  ] Sums.Wrong (0 ms)\n[  PASSED  ] 1 test.\n[  FAILED  ] 1 test, listed below:\n[  FAILED  ] Sums.Wrong\n", false);
        assert_eq!(short(&r), [("Sums", "Adds", State::Passed, None), ("Sums", "Wrong", State::Failed, Some(("src/a_test.cc", 9)))]);
        assert_eq!(r.trials[0].seconds, Some(0.003));

        // A make that says nothing of single tests is one test.
        let (r, _) = read(Kit::Make, "cc -c a.c\na.c:3:5: error: expected ';'\nmake: *** [a.o] Error 1", false);
        assert_eq!(short(&r), [("", "all of it", State::Failed, Some(("a.c", 3)))]);
        assert!(read(Kit::Make, "all fine", true).0.trials[0].state == State::Passed);
    }

    /// As CTest 4.5.1 writes it with -V --output-on-failure. Each program but the second ended with 0.
    #[test]
    fn ctest_passes_no_program_whose_library_counted_otherwise() {
        let (r, _) = read(Kit::Ctest, "test 1\n    Start 1: uni\n\n1: Test command: /p/uni\n1: t.c:1:test_a:PASS\n1: 3 Tests 1 Failures 0 Ignored\n1: FAIL\n1/4 Test #1: uni ..............................   Passed    0.00 sec\ntest 2\n    Start 2: bad\n\n2: Test command: /p/bad\n2: bang\n2/4 Test #2: bad ..............................***Failed    0.00 sec\nbang\n\ntest 3\n    Start 3: gt\n\n3: [  SKIPPED ] Brake.Off (0 ms)\n3/4 Test #3: gt ...............................   Passed    0.00 sec\ntest 4\n    Start 4: ok\n\n4: 2 Tests 0 Failures 0 Ignored\n4/4 Test #4: ok ...............................   Passed    0.00 sec\n\n75% tests passed, 1 tests failed out of 4\n", false);
        assert_eq!(r.trials.iter().map(|t| (t.name.as_str(), t.state)).collect::<Vec<_>>(), [("uni", State::Failed), ("bad", State::Failed), ("gt", State::Skipped), ("ok", State::Passed)]);
        assert_eq!((r.trials[1].said.as_str(), r.trials[3].said.as_str()), ("bang", ""));
        assert!(r.trials[0].said.contains("Unity counted 1 failed") && r.trials[2].said.contains("did not run"), "{r:?}");
    }

    /// The list and the run as CTest 4.5.1 prints them, for a Unity program that must report a failure.
    #[test]
    fn a_test_that_must_fail_passes_in_the_window() {
        let list = "{\n  \"kind\" : \"ctestInfo\",\n  \"tests\" : \n  [\n    {\n      \"name\" : \"neg\",\n      \"properties\" : \n      [\n        {\n          \"name\" : \"WILL_FAIL\",\n          \"value\" : true\n        }\n      ]\n    }\n  ]\n}UpdateCTestConfiguration  from :/p/build/DartConfiguration.tcl\n";
        let run = "test 1\n    Start 1: neg\n\n1: 3 Tests 1 Failures 0 Ignored\n1/2 Test #1: neg ....   Passed    0.00 sec\ntest 2\n    Start 2: bad\n\n2: 3 Tests 1 Failures 0 Ignored\n2/2 Test #2: bad ....   Passed    0.00 sec\n";
        let (r, _) = read(Kit::Ctest, &format!("{list}{run}"), true);
        assert_eq!(short(&r), [("", "neg", State::Passed, None), ("", "bad", State::Failed, None)]);
        // A bracket that something else printed takes nothing away.
        assert_eq!(read(Kit::Ctest, &format!("{{\n{run}"), true).0.trials.len(), 2);
    }

    #[test]
    fn a_failure_that_ctest_passed_is_shown_with_its_place() {
        let (r, _) = read(Kit::Ctest, "    Start 1: uni\n\n1: Test command: /p/uni\n1: /p/src/t.c:3:test_a:PASS\n1: /p/src/t.c:7:test_b:FAIL: Expected 1 Was 2\n1: 2 Tests 1 Failures 0 Ignored\n1/1 Test #1: uni ....   Passed    0.00 sec\n", true);
        assert_eq!(short(&r), [("", "uni", State::Failed, Some(("src/t.c", 7)))]);
        assert!(r.trials[0].said.starts_with("the program ended with 0, but Unity counted 1 failed") && r.trials[0].said.contains("t.c:7:test_b:FAIL: Expected 1 Was 2"), "{r:?}");
    }

    #[test]
    fn make_passes_no_program_whose_library_counted_otherwise() {
        let of = |t: &str| read(Kit::Make, t, true).0;
        let r = of("./tests\nOK (5 tests, 4 ran, 9 checks, 1 ignored, 0 filtered out, 3 ms)");
        assert_eq!(short(&r), [("", "all of it", State::Skipped, None)]);
        assert!(r.trials[0].said.contains("CppUTest says that 1 of its cases did not run"), "{r:?}");
        assert_eq!(of("OK (5 tests, 5 ran, 9 checks, 0 ignored, 0 filtered out, 3 ms)").trials[0].state, State::Passed);
        assert_eq!(of("3 Tests 1 Failures 0 Ignored\nFAIL").trials[0].state, State::Failed);
        // Beside a case that is shown, the two disabled ones are said too.
        let r = of("[ RUN      ] A.B\n[       OK ] A.B (0 ms)\n[  PASSED  ] 1 test.\n\n  YOU HAVE 2 DISABLED TESTS");
        assert_eq!(r.trials.iter().map(|t| t.state).collect::<Vec<_>>(), [State::Passed, State::Skipped]);
        // A case that is shown as left out is not said twice.
        assert_eq!(of("t.c:3:a:PASS\nt.c:9:b:IGNORE\n2 Tests 0 Failures 1 Ignored\nOK").trials.len(), 2);
    }

    /// A folder named `test`, and no .PHONY: make ends with 0 and has run nothing. Before, "all of it" was green.
    #[test]
    fn a_make_that_ran_nothing_is_not_a_test_that_passed() {
        for said in ["make: 'test' is up to date.", "make: `test' is up to date.", "make: Nothing to be done for 'test'.", "gmake: 'check' is up to date.", "make: Nothing to be done for `tests'."] {
            let (r, _) = read(Kit::Make, said, true);
            assert_eq!(short(&r), [("", "all of it", State::Skipped, None)], "{said}");
            assert!(r.trials[0].said.contains("ran no test") && r.trials[0].said.contains(".PHONY: test"), "{r:?}");
            assert_eq!(r.broken, None, "{said}");
        }
        // Something else that is up to date says nothing about the tests, which ran after it.
        for said in ["make: 'prog' is up to date.\nall fine", "make[1]: Nothing to be done for 'all'.\nall fine", "the test's file is up to date"] {
            assert_eq!(read(Kit::Make, said, true).0.trials[0].state, State::Passed, "{said}");
        }
        // Tests that are shown one by one stay as they are, and a make that failed stays failed.
        assert_eq!(read(Kit::Make, "make: 'test' is up to date.\nt.c:3:a:PASS", true).0.trials[0].state, State::Passed);
        assert_eq!(read(Kit::Make, "make: 'test' is up to date.\nmake: *** [x] Error 1", false).0.trials[0].state, State::Failed);
    }

    #[test]
    fn colours_do_not_hide_a_test() {
        let (r, _) = read(Kit::Make, "\u{1b}[0;32m[ RUN      ] \u{1b}[mA.B\n\u{1b}[0;32m[  SKIPPED ] \u{1b}[mA.B (0 ms)", true);
        assert_eq!(short(&r), [("A", "B", State::Skipped, None)]);
        let (r, _) = read(Kit::Ctest, "    Start 1: gt\n1: \u{1b}[0;32m[  SKIPPED ] \u{1b}[mA.B (0 ms)\n1/1 Test #1: gt ....   Passed    0.00 sec", true);
        assert_eq!(short(&r), [("", "gt", State::Skipped, None)]);
    }

    #[test]
    fn a_program_that_crashes_is_never_good() {
        let (r, heard) = read(Kit::Make, "[ RUN      ] Sums.Adds\n[       OK ] Sums.Adds (3 ms)\n[ RUN      ] Sums.Bad\n[2026-12-13 10:00:00] [info] value 3\n[DEBUG] x = 3\nmake: *** [test] Segmentation fault (core dumped)", false);
        assert_eq!((heard, short(&r)), (1, vec![("Sums", "Adds", State::Passed, None), ("Sums", "Bad", State::Failed, None)]));
        assert!(r.trials[1].said.contains("[info] value 3") && r.trials[1].said.contains("[DEBUG] x = 3") && r.trials[1].said.contains("Segmentation"));
        // Two programs one after the other, and the first one crashed.
        let (r, _) = read(Kit::Make, "[ RUN      ] A.A\nSegmentation fault\n[ RUN      ] B.B\n[       OK ] B.B (0 ms)", false);
        assert_eq!(r.trials.iter().map(|t| t.state).collect::<Vec<_>>(), [State::Failed, State::Passed]);
        for (kit, text) in [(Kit::Make, "ok 1 - a\nmake: *** [test] Error 1"), (Kit::Cargo, "running 2 tests\ntest a ... ok\nerror: test failed, to rerun pass `--lib`\n\nCaused by:\n  process didn't exit successfully: `/x` (signal: 11, SIGSEGV: invalid memory reference)"), (Kit::Ctest, "1/1 Test  #1: a ...   Passed    0.01 sec\nsomething else")] {
            let (r, _) = read(kit, text, false);
            assert!(r.count(State::Passed) == 1 && r.broken.is_some(), "{r:?}");
        }
        // And what failed as tests do is not broken.
        assert_eq!(read(Kit::Cargo, "running 1 test\ntest a ... FAILED\nerror: test failed, to rerun pass `--lib`", false).0.broken, None);
    }

    #[test]
    fn two_tests_of_one_name_are_two() {
        let (r, _) = read(Kit::Make, "ok 1\nnot ok 2\nok 3\nok 4 - a\nnot ok 5 - a\nok 6 - a", false);
        assert_eq!(r.trials.iter().map(|t| (t.name.as_str(), t.state)).collect::<Vec<_>>(), [("test 1", State::Passed), ("test 2", State::Failed), ("test 3", State::Passed), ("a", State::Passed), ("a (2)", State::Failed), ("a (3)", State::Passed)]);
        let (r, _) = read(Kit::Cargo, "     Running tests/cli.rs (target/debug/deps/cli-1)\ntest a ... FAILED\n     Running tests/cli.rs (target/debug/deps/cli-2)\ntest a ... ok", false);
        assert_eq!(r.trials.iter().map(|t| t.group.as_str()).collect::<Vec<_>>(), ["cli: tests/cli.rs", "cli: tests/cli.rs (2)"]);
    }

    #[test]
    fn of_much_that_was_said_the_beginning_and_the_end_stay() {
        let t = Said::of(&(0..1000).map(|i| format!("{i}\n")).collect::<String>());
        assert!(t.starts_with("0\n1\n") && t.ends_with("998\n999") && t.contains("99\n[600 lines are left out here]\n700\n"), "{t}");
        assert_eq!(Said::of("a\n\nb"), "a\n\nb");
    }

    #[test]
    fn vitest_and_jest_are_read() {
        let one = r#"{"numTotalTests":3,"success":false,"testResults":[{"name":"/p/src/a.test.ts","status":"failed","assertionResults":[{"ancestorTitles":["sums"],"title":"adds","fullName":" sums adds","status":"passed","duration":3,"failureMessages":[]},{"fullName":"sums is wrong","status":"failed","duration":1.5,"failureMessages":["AssertionError: expected 1 to be 2\n    at /p/node_modules/x/y.js:1:2\n    at /p/src/a.test.ts:12:20"]},{"fullName":"later","status":"todo","failureMessages":[]}]},{"name":"/p/src/b.test.ts","status":"failed","message":"SyntaxError: no","assertionResults":[]}]}"#;
        let with = |only: &[&str]| { let mut r = Reader::new(Kit::Vitest, Path::new("/p"), &only.iter().map(|s| s.to_string()).collect::<Vec<_>>()); r.report(one); r.end(false, false) };
        let r = with(&[]);
        assert_eq!(short(&r), [("src/a.test.ts", "sums adds", State::Passed, None), ("src/a.test.ts", "sums is wrong", State::Failed, Some(("src/a.test.ts", 12))), ("src/a.test.ts", "later", State::Skipped, None), ("src/b.test.ts", "the file could not be read", State::Failed, None)]);
        assert_eq!((r.trials[0].id.as_str(), r.trials[0].seconds), ("src/a.test.ts\nsums adds", Some(0.003)));
        // Those that nobody asked for keep what they were.
        assert_eq!(with(&["src/a.test.ts\nsums adds"]).count(State::Skipped), 0);
        let mut r = Reader::new(Kit::Jest, Path::new("/p"), &[]);
        r.line("Error: no config");
        r.report("");
        assert!(r.end(false, false).broken.unwrap().contains("no config"));
    }

    #[test]
    fn nothing_falls_over_what_is_no_test() {
        for kit in [Kit::Cargo, Kit::Pytest, Kit::Unittest, Kit::Go, Kit::Ctest, Kit::Vitest, Kit::PlatformIo, Kit::Make] {
            for l in ["", "é::ü PASSED", "test  ... ", "[", "[]", "] [", "ok", "not ok", "1/2 Test #", "___ ___", "a.c:1:", "a.c:9", "{\"Action\":\"fail\"}", "---- stdout ----", " (a.b) ... ok", ":::", "C:", "ok 1", "[ RUN", "\u{1e}quarter {}", "\u{1e}quarter {\"at\":\"ends\"}", "a\t[PASSED]", "[ RUN ] ", "[ OK ] "] {
                let _ = read(kit, l, false);
                let _ = read(kit, &format!("{l}\n{l}\n{l}"), true);
            }
        }
    }
}

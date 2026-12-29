//! Each requirement linked to code and to a test: `kernel-cli trace REQUIREMENTS.csv --links LINKS.csv [--root DIR] [--results FILE] [--tests-list FILE]`.
//!
//! The requirements are a CSV with a heading that has the column `id` (other columns, such as `text`, are kept for the person and
//! not read; a text must have no comma, quote or line break). The ids are unique, with no spaces.
//!
//! ```text
//! id,text
//! REQ-1,The brake output is off within 10 ms of a fault
//! REQ-2,The watchdog is fed by the main loop only
//! ```
//!
//! The links are a CSV `requirement,kind,target`: `kind` is `code` or `test`, and `target` is a file, or a file and a name in it
//! separated by `::` (`src/brake.c::brake_off`, `tests/test_brake.c::test_off_in_10ms`), relative to `--root` (default: the folder of
//! the links file) or absolute. A file and a name need no more than that to be found: the name must stand in the file as a whole word
//! (letters, digits and `_` do not touch it); a language is not parsed, but a comment of a C or C++ file does not count, and no line of a Rust or Python file that is all comment. Of a name in a class or a module
//! (`tests/test_brake.py::TestBrake::test_off`) each part must stand there. The same link written twice is refused.
//!
//! Findings:
//! - a requirement with no code link, or no test link, that is found, FAILS (a link that is not found counts as none);
//! - a dangling link FAILS: a requirement that is not in the file, a file that is not there, a name that is not in the file;
//! - tests with no requirement FAIL: every test that exists (named in `--tests-list`, one on each line, and in the results) and no
//!   link names. Without either file the tests that exist are not known: that line is Not checked;
//! - with `--results` (JUnit XML, or a CSV `test,result` with pass, fail or skip) each linked test is held against its result,
//!   matched by the last part of its name after `::`, and by the class or module in front of it when the link names one (the
//!   result of `TestMotor::test_off` is none for `TestBrake::test_off`). In Python, Java, Kotlin, Scala, Groovy and Rust that name
//!   also says the file, so the result of a test in another file or folder is none either. The cases of a parameterised test (`test_off[10]`,
//!   `test_off(int)[2]`) all count for a link to `test_off`: a failed test FAILS its requirement; a test that is skipped, or has
//!   no result, or whose name is ambiguous with another result, is Not checked. A requirement passes only when every linked test passed.
//!   Without `--results` the links are checked and not whether the tests pass;
//! - in C and C++ a result often gives the name of a test and not its file. The C and C++ files below the root are searched for
//!   another test of that name. When there is one, and neither the class nor the file in the result tells them apart, it is
//!   Not checked. A test that a macro makes under another name is not seen by this search.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::deps::{self, Outcome};
use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli trace REQUIREMENTS.csv --links LINKS.csv [--root DIR] [--results FILE] [--tests-list FILE] [--json]\n\n  REQUIREMENTS  CSV with a column id (and any others, without commas in the text)\n  --links       CSV requirement,kind,target: kind is code or test; target is FILE or FILE::NAME\n  --root        the folder that the targets are relative to (default: the folder of the links file)\n  --results     the results of the tests: JUnit XML, or a CSV test,result (pass, fail, skip)\n  --tests-list  the tests that exist, one name on each line\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

const MAX_SOURCE: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Code,
    Test,
}

struct Link {
    line: usize,
    req: String,
    kind: Kind,
    target: String,
    file: String,
    name: Option<String>,
}

enum State {
    Good,
    Dangling(String),
    Unread(String),
}

fn word_in(text: &str, name: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(i, _)| {
        let before = text[..i].chars().next_back().is_none_or(|c| !ident(c));
        let after = text[i + name.len()..].chars().next().is_none_or(|c| !ident(c));
        before && after
    })
}

/// A test's name without the values it ran with: `test_off` of `test_off[10]` and of JUnit's `test_off(int)[1]`. A bracket
/// behind a space is a part of the name, and so is a round one behind a name of several words.
fn without_values(s: &str) -> &str {
    let t = s.trim_end();
    if let Some(i) = s.find(['(', '{', '[']).filter(|i| *i > 0 && !s[*i..].starts_with('[')) {
        let own = s[..i].rsplit("::").next().unwrap_or("");
        if t.ends_with([')', '}', ']']) && !own.is_empty() && !own.contains(char::is_whitespace) {
            return &s[..i];
        }
    }
    match s.find('[') {
        Some(i) if i > 0 && t.ends_with(']') && !s[..i].ends_with(char::is_whitespace) => &s[..i],
        _ => s,
    }
}

/// The class or module in front of the last `::` (nothing without one), and the name behind it with the values it ran with. A
/// `::` in the values is no path.
fn parts(s: &str) -> (&str, &str) {
    without_values(s).rfind("::").map_or(("", s.trim()), |i| (&s[..i], s[i + 2..].trim()))
}

fn last_part(s: &str) -> &str {
    parts(s).1
}

/// The words of a class or a module, as each tool writes it: `tests.test_brake.TestBrake`, `tests/test_brake.py::TestBrake`.
fn words(path: &str) -> Vec<String> {
    path.split(['.', '/', '\\', ':', '$']).map(str::trim).filter(|w| !w.is_empty() && *w != "py").map(str::to_string).collect()
}

/// A test that ran, or that is in the list of tests.
#[derive(Clone)]
struct Case {
    /// Where it stands. Empty when that is not said.
    path: Vec<String>,
    name: String,
    outcome: Outcome,
}

impl Case {
    fn new(full: &str, outcome: Outcome) -> Case {
        let (path, name) = parts(full);
        let mut path = words(path);
        // CTest gives the name of the test for its class too.
        if path == words(name) {
            path.clear();
        }
        Case { path, name: name.to_string(), outcome }
    }
}

/// Whether a case says that it stands in another file than the one of the link. `path` is where the case stands, and it ends
/// with `class`, what the link names in front of the test. Only for languages whose tools name a test by its file: the module of
/// Python and Rust, and the class of Java and its kin, which is called as its file. In others the class says nothing of the file.
fn elsewhere(l: &Link, class: &[String], path: &[String]) -> bool {
    let file = Path::new(&l.file);
    let kind = file.extension().and_then(|e| e.to_str()).unwrap_or("");
    let jvm = ["java", "kt", "scala", "groovy"].contains(&kind);
    let before = &path[..path.len().saturating_sub(class.len())];
    // Nothing more is said than what the link names.
    if !(jvm || kind == "py" || kind == "rs") || before.is_empty() {
        return false;
    }
    let mut stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut dirs = words(&file.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
    if kind == "rs" {
        // The file of the crate itself is no module, and `brake/mod.rs` is the module `brake`.
        if stem == "lib" || stem == "main" {
            return false;
        }
        if stem == "mod" {
            let Some(d) = dirs.pop() else { return false };
            stem = d;
        }
    }
    let at = match path.iter().rposition(|w| *w == stem) {
        Some(i) => i,
        // A second class of a file, which the link names. A class around it would be the one of the file.
        None if jvm && !class.is_empty() && !before.last().is_some_and(|w| w.starts_with(char::is_uppercase)) => before.len(),
        None => return true,
    };
    // The folders from which the package or the module is counted. Where they are not known, the folders say nothing.
    let from = match kind {
        "py" => Some(0),
        "rs" => dirs.iter().rposition(|d| d == "src").map(|i| i + 1),
        _ => (2..dirs.len())
            .rev()
            .find(|i| dirs[*i - 2] == "src" && ["java", "kotlin", "scala", "groovy"].contains(&dirs[*i].as_str()))
            // A layout without that: `test/com/a` or `src/com/a`.
            .or_else(|| dirs.iter().rposition(|d| ["test", "tests", "src", "java", "kotlin", "scala", "groovy"].contains(&d.as_str())))
            .map(|i| i + 1),
    };
    let Some(from) = from else { return false };
    // Either can begin further in than the other: tests/a/test_x.py is `a.test_x` when the tests ran in `tests`.
    let (says, dirs) = (&path[..at], &dirs[from..]);
    !(says.ends_with(dirs) || dirs.ends_with(says))
}

/// The cases that a test link means, by their places in `all`: of its name, or one for each value that it ran with, and of the
/// class or module that the link names. A case that does not say its class is taken, but not when the links name that test in
/// two classes and `sure` asks which one it is.
fn own(l: &Link, links: &[Link], all: &[Case], sure: bool) -> Vec<usize> {
    let Some(full) = l.name.as_deref() else { return vec![] };
    let (class, name) = parts(full);
    let class = words(class);
    let twice = sure && !class.is_empty() && links.iter().filter(|o| o.kind == Kind::Test).filter_map(|o| o.name.as_deref()).any(|o| o != full && last_part(o) == name);
    let file = Path::new(&l.file).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let in_file = |c: &Case| c.path.contains(&file);
    let mut found: Vec<usize> = (0..all.len())
        .filter(|i| {
            let c = &all[*i];
            if c.name != name && without_values(&c.name) != name {
                return false;
            }
            if c.path.is_empty() {
                return !twice;
            }
            // GoogleTest puts the number of the type behind the class: `Brake/0`.
            let end = c.path.iter().rposition(|w| !w.bytes().all(|b| b.is_ascii_digit())).map_or(0, |i| i + 1);
            c.path[..end].ends_with(&class) && !elsewhere(l, &class, &c.path[..end])
        })
        .collect();
    // Where some of them stand in the file of the link, those of other files are not meant.
    if found.iter().any(|i| in_file(&all[*i])) {
        found.retain(|i| in_file(&all[*i]) || all[*i].path.is_empty());
    }
    found
}

/// The file of a link on the disk.
fn on_disk(l: &Link, root: &Path) -> PathBuf {
    quarter_engine::reach::beside(root, &l.file)
}

const C_KINDS: [&str; 12] = ["c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx", "ino", "inl", "ipp", "tpp"];

fn is_c(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| C_KINDS.contains(&e.to_lowercase().as_str()))
}

/// The text without its comments. Strings stay: Catch2 writes the name of a test in one.
fn uncommented(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let (mut out, mut i) = (String::with_capacity(text.len()), 0);
    while i < c.len() {
        if c[i] == '/' && c.get(i + 1) == Some(&'/') {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if c[i] == '/' && c.get(i + 1) == Some(&'*') {
            i += 2;
            while i < c.len() && !(c[i] == '*' && c.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
            out.push(' ');
        } else if c[i] == '"' || (c[i] == '\'' && !(i > 0 && c[i - 1].is_alphanumeric())) {
            // To the end of the string or the character. One that is not closed ends with its line.
            let quote = c[i];
            out.push(quote);
            i += 1;
            while i < c.len() && c[i] != quote && c[i] != '\n' {
                if c[i] == '\\' && i + 1 < c.len() {
                    out.push(c[i]);
                    i += 1;
                }
                out.push(c[i]);
                i += 1;
            }
            if i < c.len() {
                out.push(c[i]);
                i += 1;
            }
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

/// The text in which a name is searched. A function that was taken out often leaves its name in a comment, so comments are left
/// out: all of them in C and C++, and in Rust and Python the lines that hold nothing else.
fn code_of(p: &Path, text: &str) -> String {
    if is_c(p) {
        return uncommented(text);
    }
    let mark = match p.extension().and_then(|e| e.to_str()) {
        Some("rs") => "//",
        Some("py") => "#",
        _ => return text.to_string(),
    };
    text.lines().filter(|l| !l.trim_start().starts_with(mark)).collect::<Vec<_>>().join("\n")
}

/// What stands behind the bracket that closes the one `s` begins with.
fn behind_bracket(s: &str) -> Option<&str> {
    let mut depth = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(&s[i + 1..]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether a C or C++ text without comments has a body for a test of this name: `void test_off(void) {`,
/// `TEST(Brake, off) {` or `TEST_CASE("off", "[brake]") {`. A call, a declaration and `RUN_TEST(test_off);` have none.
fn has_test(text: &str, name: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(i, _)| {
        let rest = &text[i + name.len()..];
        if text[..i].chars().next_back().is_some_and(ident) || rest.chars().next().is_some_and(ident) {
            return false;
        }
        let rest = rest.trim_start();
        let behind = match rest.chars().next() {
            Some('(') => behind_bracket(rest),
            Some(')') => Some(&rest[1..]),
            Some('"') => rest.find(')').map(|k| &rest[k + 1..]),
            _ => None,
        };
        let Some(mut behind) = behind else { return false };
        // Words such as `noexcept` or an attribute can stand in front of the body.
        while let Some(k) = behind.find(['{', '}', ';', ',', ')', '=', '(']) {
            if behind[k..].starts_with('(') {
                match behind_bracket(&behind[k..]) {
                    Some(b) => behind = b,
                    None => return false,
                }
            } else {
                return behind[k..].starts_with('{');
            }
        }
        false
    })
}

/// A C or C++ file that has a body for a test which a link names.
struct CFile {
    shown: String,
    real: PathBuf,
    stem: String,
    text: String,
}

/// Those files, and why some were not searched.
#[derive(Default)]
struct CFiles {
    files: Vec<CFile>,
    lost: Option<String>,
}

fn stem_of(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn c_files(root: &Path, links: &[Link]) -> CFiles {
    let tests: Vec<&Link> = links.iter().filter(|l| l.kind == Kind::Test && l.name.is_some() && is_c(Path::new(&l.file))).collect();
    let mut out = CFiles::default();
    if tests.is_empty() {
        return out;
    }
    let names: BTreeSet<&str> = tests.iter().filter_map(|l| l.name.as_deref()).map(|n| without_values(last_part(n))).collect();
    // The root, and the folder of a linked file that lies outside it.
    let top = crate::place::real(root).unwrap_or_else(|_| root.to_path_buf());
    let mut roots = vec![root.to_string_lossy().into_owned()];
    for l in &tests {
        if let Ok(real) = crate::place::real(on_disk(l, root)) {
            if !real.starts_with(&top) {
                roots.extend(real.parent().map(|d| d.to_string_lossy().into_owned()));
            }
        }
    }
    let found = match crate::walk::walk(&roots, &[".git"], Some(&C_KINDS[..])) {
        Ok(w) => w,
        Err(e) => {
            out.lost = Some(e);
            return out;
        }
    };
    out.lost = found.problems.first().cloned();
    for l in &found.links {
        // A link that leads nowhere, to a file of another kind, or to a place that is searched anyway hides nothing.
        let Ok(real) = crate::place::real(l) else { continue };
        if !real.starts_with(&top) && (real.is_dir() || is_c(&real)) {
            out.lost = Some(format!("{l} is a link and was not followed"));
        }
    }
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    for f in &found.files {
        let real = crate::place::real(f).unwrap_or_else(|_| f.clone());
        if !seen.insert(real.clone()) {
            continue;
        }
        let bytes = match std::fs::metadata(f) {
            Ok(m) if m.len() <= MAX_SOURCE => std::fs::read(f).map_err(|e| e.to_string()),
            Ok(_) => Err("it is larger than 16 MiB".to_string()),
            Err(e) => Err(e.to_string()),
        };
        match bytes {
            Err(e) => out.lost = Some(format!("{} was not searched: {e}", f.display())),
            Ok(b) => {
                let text = String::from_utf8_lossy(&b);
                if !names.iter().any(|n| text.contains(n)) {
                    continue;
                }
                let text = uncommented(&text);
                if names.iter().any(|n| has_test(&text, n)) {
                    out.files.push(CFile { shown: crate::place::shown(f.strip_prefix(root).unwrap_or(f)), stem: stem_of(f), real, text });
                }
            }
        }
    }
    out
}

/// Of the cases that fit a link into a C or C++ file, those of that file. An error, with the reason, when another file has a
/// test of the same name and a case fits both.
fn of_file(l: &Link, root: &Path, found: Vec<usize>, all: &[Case], c: &CFiles) -> Result<Vec<usize>, String> {
    let Some(full) = l.name.as_deref() else { return Ok(found) };
    let file = on_disk(l, root);
    if found.is_empty() || !is_c(&file) {
        return Ok(found);
    }
    let name = without_values(last_part(full));
    if let Some(why) = &c.lost {
        return Err(format!("whether another file has a test {name} too is not known: {why}"));
    }
    let real = crate::place::real(&file).unwrap_or_else(|_| file.clone());
    let others: Vec<&CFile> = c.files.iter().filter(|f| f.real != real && has_test(&f.text, name)).collect();
    if others.is_empty() {
        return Ok(found);
    }
    let text = std::fs::read(&file).map(|b| uncommented(&String::from_utf8_lossy(&b))).map_err(|e| format!("{} cannot be read: {e}", l.file))?;
    let stem = stem_of(&file);
    let places: Vec<(&str, &str)> = std::iter::once((stem.as_str(), text.as_str())).chain(others.iter().map(|f| (f.stem.as_str(), f.text.as_str()))).collect();
    let mut mine = vec![];
    for i in found {
        let path = &all[i].path;
        // GoogleTest puts the number of the type behind the class: `Brake/0`.
        let class = path.iter().rev().find(|w| !w.bytes().all(|b| b.is_ascii_digit()));
        // A result that says a file is of that file; else one that says a class is of the files that have the class.
        let mut fits: Vec<bool> = places.iter().map(|(stem, _)| path.iter().any(|w| w == stem)).collect();
        // `Brake` can be the file Brake.cpp, and also a suite that another file has.
        if let Some(w) = class.filter(|w| places.iter().any(|(stem, _)| stem == w)) {
            fits.iter_mut().zip(&places).for_each(|(f, (_, text))| *f |= word_in(text, w));
        }
        if !fits.contains(&true) {
            fits = places.iter().map(|(_, text)| class.is_some_and(|w| word_in(text, w))).collect();
        }
        if !fits.contains(&true) {
            fits = vec![true; places.len()];
        }
        if let (true, Some(k)) = (fits[0], fits[1..].iter().position(|f| *f)) {
            return Err(format!("{} has a test {name} too, and the result does not say which of the two files it is of", others[k].shown));
        }
        if fits[0] {
            mine.push(i);
        }
    }
    Ok(mine)
}

fn state(l: &Link, root: &Path) -> State {
    let p = on_disk(l, root);
    let Ok(meta) = std::fs::metadata(&p) else { return State::Dangling(format!("the file {} is not there", l.file)) };
    if !meta.is_file() {
        return State::Dangling(format!("{} is not a file", l.file));
    }
    let Some(name) = &l.name else { return State::Good };
    if meta.len() > MAX_SOURCE {
        return State::Unread(format!("{} is larger than 16 MiB: the name {name} is not searched", l.file));
    }
    match std::fs::read(&p) {
        Err(e) => State::Unread(format!("{} cannot be read: {e}", l.file)),
        Ok(b) => {
            // The class or the module and the test in it stand in a file apart from each other.
            let text = code_of(&p, &String::from_utf8_lossy(&b));
            match without_values(name).split("::").map(str::trim).find(|part| part.is_empty() || !word_in(&text, part)) {
                None => State::Good,
                Some(part) if part == name => State::Dangling(format!("the name {name} is not in {}", l.file)),
                Some(part) => State::Dangling(format!("the name {name} is not in {}: it has no {part}", l.file)),
            }
        }
    }
}

/// Every test of the results.
fn read_results(path: &str) -> Result<Vec<Case>, String> {
    let name = field::name_of(path);
    let text = field::read_text(path)?;
    let mut all: Vec<(String, Outcome)> = vec![];
    if text.contains("<testcase") {
        // A file that stops inside a case, or has a tag that hides the next ones, would lose a failure.
        if let Some(fault) = deps::junit_fault(&text) {
            return Err(format!("{name} {fault}"));
        }
        let cases = deps::parse_junit(&text);
        if let Some(n) = deps::uncounted(&text) {
            return Err(format!("{name} counts {n} failure(s) or error(s) that no test case in it shows, so which test they are of is not known"));
        }
        all = cases.into_iter().collect();
        if all.is_empty() {
            return Err(format!("{name}: no test case could be read"));
        }
        if all.iter().any(|(k, _)| k.is_empty() || last_part(k).is_empty()) {
            return Err(format!("{name}: a test case has no name"));
        }
    } else {
        let t = field::table(&text, &name)?;
        let heads: Vec<String> = t.head.iter().map(|h| h.to_lowercase()).collect();
        if heads != ["test", "result"] {
            return Err(format!("{name}: it is not JUnit XML, and the heading is not test,result ({})", t.head.join(",")));
        }
        for (n, c) in &t.rows {
            if c[0].is_empty() {
                return Err(format!("{name}: line {n}: the test has no name"));
            }
            let o = match c[1].to_lowercase().as_str() {
                "pass" | "passed" => Outcome::Passed,
                "fail" | "failed" => Outcome::Failed,
                "skip" | "skipped" => Outcome::Skipped,
                _ => return Err(format!("{name}: line {n}: the result \"{}\" is not pass, fail or skip", c[1])),
            };
            all.push((c[0].clone(), o));
        }
    }
    Ok(all.into_iter().map(|(k, o)| Case::new(&k, o)).collect())
}

/// Cases by their name, the worst outcome standing, with the number of cases of that name.
fn by_name<'a>(cases: impl Iterator<Item = &'a Case>) -> BTreeMap<&'a str, (Outcome, usize)> {
    let rank = |o: &Outcome| match o {
        Outcome::Failed => 2,
        Outcome::Skipped => 1,
        Outcome::Passed => 0,
    };
    let mut out: BTreeMap<&str, (Outcome, usize)> = BTreeMap::new();
    for c in cases {
        let e = out.entry(c.name.as_str()).or_insert((c.outcome, 0));
        e.1 += 1;
        if rank(&c.outcome) > rank(&e.0) {
            e.0 = c.outcome;
        }
    }
    out
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["links", "root", "results", "tests-list"], &["json"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let name = field::name_of(file);
    let links_path = o.need("links", USAGE)?;
    let lname = field::name_of(links_path);

    // The requirements.
    let t = field::table(&field::read_text(file)?, &name)?;
    let id_col = t.head.iter().position(|h| h.eq_ignore_ascii_case("id")).ok_or_else(|| format!("{name}: the heading has no column id ({})", t.head.join(",")))?;
    let mut reqs: Vec<(usize, String)> = vec![];
    for (n, c) in &t.rows {
        let id = &c[id_col];
        if id.is_empty() || id.chars().any(char::is_whitespace) {
            return Err(format!("{name}: line {n}: \"{id}\" is not an id (not empty, no spaces)"));
        }
        if let Some((l, _)) = reqs.iter().find(|(_, x)| x == id) {
            return Err(format!("{name}: line {n}: the id {id} is already in line {l}"));
        }
        reqs.push((*n, id.clone()));
    }

    // The links.
    let lt = field::table(&field::read_text(links_path)?, &lname)?;
    let heads: Vec<String> = lt.head.iter().map(|h| h.to_lowercase()).collect();
    if heads != ["requirement", "kind", "target"] {
        return Err(format!("{lname}: the heading must be requirement,kind,target, it is {}", lt.head.join(",")));
    }
    let mut links: Vec<Link> = vec![];
    for (n, c) in &lt.rows {
        if c.iter().any(String::is_empty) {
            return Err(format!("{lname}: line {n}: a cell is empty"));
        }
        let kind = match c[1].to_lowercase().as_str() {
            "code" => Kind::Code,
            "test" => Kind::Test,
            other => return Err(format!("{lname}: line {n}: the kind \"{other}\" is not code or test")),
        };
        let (f, nm) = match c[2].split_once("::") {
            Some((f, nm)) => (f.trim().to_string(), Some(nm.trim().to_string())),
            None => (c[2].trim().to_string(), None),
        };
        if f.is_empty() || nm.as_deref() == Some("") {
            return Err(format!("{lname}: line {n}: the target \"{}\" has an empty file or name", c[2]));
        }
        if let Some(p) = links.iter().find(|l| l.req == c[0] && l.kind == kind && l.target == c[2]) {
            return Err(format!("{lname}: line {n}: the same link as line {}", p.line));
        }
        links.push(Link { line: *n, req: c[0].clone(), kind, target: c[2].clone(), file: f, name: nm });
    }

    let root = match o.one("root")? {
        Some(r) => {
            let p = PathBuf::from(r);
            if !p.is_dir() {
                return Err(format!("--root {r} is not a folder"));
            }
            p
        }
        None => Path::new(links_path).parent().map_or_else(|| PathBuf::from("."), |p| if p.as_os_str().is_empty() { PathBuf::from(".") } else { p.to_path_buf() }),
    };
    let results = o.one("results")?.map(read_results).transpose()?;
    let listed: Option<Vec<Case>> = match o.one("tests-list")? {
        Some(p) => {
            let text = field::read_text(p)?;
            let v: Vec<Case> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| Case::new(l, Outcome::Passed)).collect();
            if v.is_empty() {
                return Err(format!("{}: no test names", field::name_of(p)));
            }
            Some(v)
        }
        None => None,
    };

    let states: Vec<State> = links.iter().map(|l| state(l, &root)).collect();
    let c = if results.is_some() || listed.is_some() { c_files(&root, &links) } else { CFiles::default() };
    let mut lines = vec![];
    // Each requirement.
    for (rline, id) in &reqs {
        let mut parts: Vec<String> = vec![];
        let (mut code, mut tests) = (0usize, 0usize);
        let (mut failed, mut open): (Vec<String>, Vec<String>) = (vec![], vec![]);
        for (l, s) in links.iter().zip(&states) {
            if &l.req != id {
                continue;
            }
            match (s, l.kind) {
                (State::Dangling(_), _) => {}
                (State::Unread(why), k) => {
                    if k == Kind::Code { code += 1 } else { tests += 1 }
                    open.push(why.clone());
                }
                (State::Good, Kind::Code) => {
                    code += 1;
                    parts.push(format!("code {}", l.target));
                }
                (State::Good, Kind::Test) => {
                    tests += 1;
                    let tname = l.name.as_deref().map(last_part);
                    match (&results, tname) {
                        (None, _) => parts.push(format!("test {}", l.target)),
                        (Some(_), None) => open.push(format!("the test link {} names no test, only a file, so no result is matched", l.target)),
                        (Some(r), Some(nm)) => {
                            // Its own result, or one for each value that a parameterised test ran with.
                            let mine = match of_file(l, &root, own(l, &links, r, true), r, &c) {
                                Ok(v) => v,
                                Err(why) => {
                                    open.push(format!("{}: {why}", l.target));
                                    continue;
                                }
                            };
                            let own: Vec<(&str, (Outcome, usize))> = by_name(mine.into_iter().map(|i| &r[i])).into_iter().collect();
                            if own.is_empty() {
                                open.push(format!("no result for {}", l.name.as_deref().unwrap_or(nm)));
                            }
                            for (k, (_, n)) in own.iter().filter(|(_, (_, n))| *n > 1) {
                                open.push(format!("{k} has {n} cases in the results and the worst one counts"));
                            }
                            let of = |o: Outcome| own.iter().filter(|(_, (x, _))| *x == o).map(|(k, _)| if *k == nm { l.target.clone() } else { format!("{} ({k})", l.target) }).collect::<Vec<_>>();
                            failed.extend(of(Outcome::Failed).into_iter().map(|t| format!("{t} failed")));
                            open.extend(of(Outcome::Skipped).into_iter().map(|t| format!("{t} was skipped")));
                            if !own.is_empty() && own.iter().all(|(_, (o, _))| *o == Outcome::Passed) {
                                parts.push(if own.len() > 1 { format!("test {} passed, all {} cases", l.target, own.len()) } else { format!("test {} passed", l.target) });
                            }
                        }
                    }
                }
            }
        }
        let what = format!("Requirement {id}");
        let mut problems: Vec<String> = vec![];
        if code == 0 {
            problems.push("no code is linked".to_string());
        }
        if tests == 0 {
            problems.push("no test is linked".to_string());
        }
        problems.extend(failed.iter().cloned());
        let line = if !problems.is_empty() {
            Line::new(verdict(&what, None, format!("line {rline}: {}", problems.join("; ")), None, None, "", answer(false)), "a link that is not found counts as none")
        } else if !open.is_empty() {
            Line::open(&what, format!("line {rline}: {}", open.join("; ")))
        } else {
            Line::new(verdict(&what, Some((code + tests) as f64), format!("line {rline}: {}", parts.join("; ")), None, None, "", answer(true)), "")
        };
        lines.push(line);
    }
    // Dangling links.
    for (l, s) in links.iter().zip(&states) {
        let why = match s {
            State::Dangling(w) => w.clone(),
            _ => continue,
        };
        lines.push(Line::new(verdict(&format!("Link in line {} of {lname}", l.line), None, format!("{} to {}", l.req, l.target), None, None, "", answer(false)), why));
    }
    for l in &links {
        if !reqs.iter().any(|(_, id)| id == &l.req) {
            lines.push(Line::new(verdict(&format!("Link in line {} of {lname}", l.line), None, format!("{} to {}", l.req, l.target), None, None, "", answer(false)), format!("the requirement {} is not in {name}", l.req)));
        }
    }
    // Tests with no requirement.
    let mut places: BTreeMap<&str, Vec<&[String]>> = BTreeMap::new();
    for c in listed.iter().flatten().chain(results.iter().flatten()) {
        let v = places.entry(c.name.as_str()).or_default();
        // The list and the results can say more or less of where one test stands.
        match v.iter_mut().find(|p| p.ends_with(&c.path) || c.path.ends_with(p)) {
            Some(p) if c.path.len() > p.len() => *p = &c.path,
            Some(_) => {}
            None => v.push(&c.path),
        }
    }
    let exist: Vec<Case> = places.iter().flat_map(|(n, v)| v.iter().map(move |p| Case { path: p.to_vec(), name: n.to_string(), outcome: Outcome::Passed })).collect();
    if listed.is_none() && results.is_none() {
        lines.push(Line::open("Tests with no requirement", "neither --tests-list nor --results was given, so the tests that exist are not known"));
    } else {
        let tests: Vec<&Link> = links.iter().filter(|l| l.kind == Kind::Test).collect();
        let mut linked: BTreeSet<usize> = BTreeSet::new();
        let mut unsure: Vec<String> = vec![];
        for l in &tests {
            let fit = own(l, &links, &exist, false);
            match of_file(l, &root, fit.clone(), &exist, &c) {
                Ok(v) => linked.extend(v),
                Err(why) => {
                    linked.extend(fit);
                    unsure.push(format!("{}: {why}", l.target));
                }
            }
        }
        // Where a link names a test of the same name in another place, the place is said too.
        let shown = |c: &Case| {
            let same = !c.path.is_empty() && tests.iter().filter_map(|l| l.name.as_deref()).any(|n| last_part(n) == c.name || last_part(n) == without_values(&c.name));
            if same { format!("{}::{}", c.path.join("."), c.name) } else { c.name.clone() }
        };
        let alone: Vec<String> = exist.iter().enumerate().filter(|(i, _)| !linked.contains(i)).map(|(_, c)| shown(c)).collect();
        let found = if alone.is_empty() { format!("none of {} tests", exist.len()) } else { format!("{} of {} tests: {}{}", alone.len(), exist.len(), alone.iter().take(10).map(String::as_str).collect::<Vec<_>>().join(", "), if alone.len() > 10 { ", and more" } else { "" }) };
        lines.push(if alone.is_empty() && !unsure.is_empty() {
            Line::open("Tests with no requirement", unsure.join("; "))
        } else {
            Line::new(verdict("Tests with no requirement", Some(alone.len() as f64), found, None, Some(0.0), "", answer(alone.is_empty())), if alone.is_empty() { String::new() } else { "no link names these tests".to_string() })
        });
    }
    let facts = vec![
        ("requirements".to_string(), reqs.len().to_string()),
        ("links".to_string(), format!("{} ({} code, {} test)", links.len(), links.iter().filter(|l| l.kind == Kind::Code).count(), links.iter().filter(|l| l.kind == Kind::Test).count())),
        ("root".to_string(), root.display().to_string()),
    ];
    let head = if results.is_none() { vec!["No --results file: the links are checked, and not whether the tests pass.".to_string()] } else { vec![] };
    let out = Out {
        title: format!("Requirements {name} traced through {lname}"),
        head,
        facts,
        lines,
        notes: vec!["a link is found when its file is there and its name stands in the file as a whole word; no language is parsed".into()],
        differs: false,
    };
    Ok(field::finish(&out, o.flag("json")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `trace` in a folder of its own with these files. Gives what it printed and the exit code.
    fn traced(tag: &str, files: &[(&str, &str)], more: &[&str]) -> (String, i32) {
        let d = std::env::temp_dir().join(format!("kernel-trace-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (f, text) in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let at = |f: &str| d.join(f).to_string_lossy().into_owned();
        let mut args = vec![at("req.csv"), "--links".into(), at("links.csv")];
        for m in more {
            args.push(if m.starts_with("--") { m.to_string() } else { at(m) });
        }
        let (out, err, code) = cli(&args);
        std::fs::remove_dir_all(d).unwrap();
        (out + &err, code)
    }

    const REQ: (&str, &str) = ("req.csv", "id,text\nREQ-1,The brake is off\n");

    #[test]
    fn a_test_in_a_class_or_a_module_is_found() {
        let list = "test_off\n";
        let py = ("tests/test_brake.py", "class TestBrake:\n    def test_off(self):\n        pass\n");
        let rs = ("src/lib.rs", "pub fn off() {}\nmod tests {\n    fn test_off() {}\n}\n");
        for target in ["tests/test_brake.py::TestBrake::test_off", "src/lib.rs::tests::test_off"] {
            let links = format!("requirement,kind,target\nREQ-1,code,src/lib.rs::off\nREQ-1,test,{target}\n");
            let (said, code) = traced("class", &[REQ, py, rs, ("links.csv", &links), ("list.txt", list)], &["--tests-list", "list.txt"]);
            assert_eq!(code, 0, "{target}: {said}");
        }
        // A class that is not there is still a link that leads nowhere.
        let links = "requirement,kind,target\nREQ-1,code,src/lib.rs::off\nREQ-1,test,tests/test_brake.py::TestOther::test_off\n";
        let (said, code) = traced("class-gone", &[REQ, py, rs, ("links.csv", links), ("list.txt", list)], &["--tests-list", "list.txt"]);
        assert_eq!(code, 3, "{said}");
        assert!(said.contains("it has no TestOther"), "{said}");
    }

    #[test]
    fn a_parameterised_test_passes_when_every_case_passed() {
        let code = ("src/lib.rs", "pub fn off() {}\n");
        let py = ("tests/test_brake.py", "def test_off(ms):\n    pass\n");
        let run = |target: &str, last: &str| {
            let links = format!("requirement,kind,target\nREQ-1,code,src/lib.rs::off\nREQ-1,test,tests/test_brake.py::{target}\n");
            let xml = format!("<testsuite><testcase classname=\"tests.test_brake\" name=\"test_off[10]\"/><testcase classname=\"tests.test_brake\" name=\"test_off[a::b]\">{last}</testcase></testsuite>");
            traced("values", &[REQ, code, py, ("links.csv", &links), ("run.xml", &xml)], &["--results", "run.xml"])
        };
        let (said, exit) = run("test_off", "");
        assert_eq!(exit, 0, "{said}");
        assert!(said.contains("all 2 cases"), "{said}");
        let (said, exit) = run("test_off", "<failure/>");
        assert_eq!(exit, 3, "{said}");
        assert!(said.contains("test_off[a::b]) failed"), "{said}");
        assert_eq!(run("test_off", "<skipped/>").1, 5);
        // A link to one case is found in the source, and the other case has no link.
        let (said, exit) = run("test_off[10]", "");
        assert_eq!(exit, 3, "{said}");
        assert!(!said.contains("is not in tests/test_brake.py") && said.contains("1 of 2 tests: test_off[a::b]"), "{said}");
    }

    /// As Maven Surefire names the cases of a parameterised JUnit test.
    #[test]
    fn the_cases_of_a_junit_test_count_for_its_name() {
        let code = ("src/lib.rs", "pub fn off() {}\n");
        let java = ("t/BrakeTest.java", "class BrakeTest { void off(int ms) {} }\n");
        let links = ("links.csv", "requirement,kind,target\nREQ-1,code,src/lib.rs::off\nREQ-1,test,t/BrakeTest.java::off\n");
        let run = |last: &str| {
            let xml = format!("<testsuite><testcase classname=\"com.x.BrakeTest\" name=\"off(int)[1]\"/><testcase classname=\"com.x.BrakeTest\" name=\"off(int)[2]\">{last}</testcase></testsuite>");
            traced("junit", &[REQ, code, java, links, ("run.xml", &xml)], &["--results", "run.xml"])
        };
        let (said, exit) = run("");
        assert_eq!(exit, 0, "{said}");
        assert!(said.contains("all 2 cases"), "{said}");
        assert_eq!(run("<failure/>").1, 3);
        for (name, plain) in [("off(int[])[1]", "off"), ("off{int}[1]", "off"), ("m::off(a::B)", "m::off"), ("test_off[f(1)]", "test_off"), ("reads f(x)", "reads f(x)"), ("two (x)[10]", "two (x)"), ("off", "off")] {
            assert_eq!(without_values(name), plain);
        }
    }

    /// Two classes of one file have a test of the same name.
    #[test]
    fn a_result_of_another_class_is_no_result() {
        let code = ("src/lib.rs", "pub fn off() {}\n");
        let py = ("tests/test_brake.py", "class TestBrake:\n    pass\nclass TestMotor:\n    def test_off(self):\n        pass\n");
        let links = ("links.csv", "requirement,kind,target\nREQ-1,code,src/lib.rs::off\nREQ-1,test,tests/test_brake.py::TestBrake::test_off\n");
        let case = |class: &str, inside: &str| format!("<testcase classname=\"tests.test_brake.{class}\" name=\"test_off\">{inside}</testcase>");
        let run = |cases: String| {
            let xml = format!("<testsuite>{cases}</testsuite>");
            traced("other-class", &[REQ, code, py, links, ("run.xml", &xml)], &["--results", "run.xml"]).0
        };
        let said = run(case("TestMotor", ""));
        assert!(said.contains("Requirement REQ-1. Line 2: no result for TestBrake::test_off") && !said.contains("PASS        Requirement"), "{said}");
        assert!(said.contains("1 of 1 tests: tests.test_brake.TestMotor::test_off"), "{said}");
        let said = run(case("TestBrake", "") + &case("TestMotor", "<failure/>"));
        assert!(said.contains("PASS        Requirement REQ-1"), "{said}");
        let said = run(case("TestBrake", "<failure/>") + &case("TestMotor", ""));
        assert!(said.contains("FAIL        Requirement REQ-1"), "{said}");
    }

    #[test]
    fn a_result_of_another_file_is_no_result() {
        let code = ("src/lib.rs", "pub fn off() {}\n");
        let py = ("tests/test_brake.py", "def test_off():\n    pass\n");
        let links = ("links.csv", "requirement,kind,target\nREQ-1,code,src/lib.rs::off\nREQ-1,test,tests/test_brake.py::test_off\n");
        let run = |xml: &str| traced("other-file", &[REQ, code, py, links, ("run.xml", xml)], &["--results", "run.xml"]).0;
        let motor = "<testcase classname=\"tests.test_motor\" name=\"test_off\"/>";
        assert!(run(&format!("<testsuite>{motor}</testsuite>")).contains("no result for test_off"));
        let said = run(&format!("<testsuite>{motor}<testcase classname=\"tests.test_brake\" name=\"test_off\"/></testsuite>"));
        assert!(said.contains("PASS        Requirement REQ-1"), "{said}");
    }

    /// The link names a file and no class: a test of the same name in another class or folder passed for it.
    #[test]
    fn a_result_of_another_class_file_or_folder_is_no_result() {
        // The file of the link, the name in it, the class of a result that is not its own, and one that is.
        for (n, (file, name, other, own)) in [
            ("t/BrakeTest.java", "off", "com.x.MotorTest", "com.x.BrakeTest"),
            ("t/BrakeTest.kt", "off", "com.x.MotorTest", "com.x.BrakeTest"),
            ("t/BrakeTest.java", "Inner::off", "com.x.MotorTest$Inner", "com.x.BrakeTest$Inner"),
            ("t/BrakeTest.java", "Second::off", "com.x.MotorTest$Second", "com.x.Second"),
            ("src/test/java/com/a/BrakeTest.java", "off", "com.b.BrakeTest", "com.a.BrakeTest"),
            ("test/com/a/BrakeTest.java", "off", "com.b.BrakeTest", "com.a.BrakeTest"),
            ("tests/a/test_x.py", "off", "tests.b.test_x", "tests.a.test_x"),
            ("tests/a/test_x.py", "off", "tests.b.test_x", "a.test_x"),
            ("./tests/a/test_x.py", "Inner::off", "tests.b.test_x.Inner", "tests.a.test_x.Inner"),
            ("tests/test_x.py", "off", "checks", "test_x"),
            ("src/motor.rs", "Inner::off", "app.brake.Inner", "app.motor.Inner"),
            ("src/motor/mod.rs", "Inner::off", "app.brake.Inner", "app.motor.Inner"),
            ("src/a/motor.rs", "Inner::off", "app.b.motor.Inner", "app.a.motor.Inner"),
        ].into_iter().enumerate() {
            let links = format!("requirement,kind,target\nREQ-1,code,src/lib.rs::off\nREQ-1,test,{file}::{name}\n");
            let files: [(&str, &str); 4] = [REQ, ("src/lib.rs", "pub fn off() {}\n"), (file, "Inner Second off\n"), ("links.csv", links.as_str())];
            let run = |classes: &[&str]| {
                let cases: String = classes.iter().map(|c| format!("<testcase classname=\"{c}\" name=\"off\"/>")).collect();
                let xml = format!("<testsuite>{cases}</testsuite>");
                traced(&format!("other-place-{n}"), &[&files[..], &[("run.xml", xml.as_str())][..]].concat(), &["--results", "run.xml"])
            };
            let (said, _) = run(&[other]);
            assert!(said.contains(&format!("no result for {name}")) && !said.contains("PASS        Requirement"), "{file} {other}: {said}");
            assert!(said.contains("1 of 1 tests: "), "{file} {other}: {said}");
            let (said, code) = run(&[own]);
            assert_eq!(code, 0, "{file} {own}: {said}");
            // Both ran: its own counts, and the other has no link.
            let (said, _) = run(&[other, own]);
            assert!(said.contains("PASS        Requirement REQ-1") && said.contains("1 of 2 tests: "), "{file}: {said}");
        }
    }

    /// Two C files have a test of the same name, and the result gives the name alone: it passed for either file.
    #[test]
    fn a_c_result_that_fits_two_files_is_not_checked() {
        let code = ("src/lib.c", "void off(void) {}\n");
        let brake = ("tests/test_brake.c", "void test_off(void) {}\n");
        let links = ("links.csv", "requirement,kind,target\nREQ-1,code,src/lib.c::off\nREQ-1,test,tests/test_brake.c::test_off\n");
        let run = |motor: &str, result: &str| traced("c-twins", &[REQ, code, brake, links, ("tests/test_motor.c", motor), ("run.xml", result)], &["--results", "run.xml"]);
        let plain = |inside: &str| format!("<testsuite><testcase classname=\"unity\" name=\"test_off\">{inside}</testcase></testsuite>");
        let twin = "static int x;\nvoid test_off(void) /* the motor; off */\n{\n}\n";
        for inside in ["", "<failure/>"] {
            let (said, exit) = run(twin, &plain(inside));
            assert_eq!(exit, 5, "{said}");
            assert!(said.contains("test_motor.c has a test test_off too") && !said.contains("PASS        ") && !said.contains("FAIL        "), "{said}");
        }
        // A call, a declaration, a runner and a comment are no second test.
        for other in ["void test_off(void);\nint main(void) { RUN_TEST(test_off); test_off(); return 0; }\n", "/* void test_off(void) {} */\n// void test_off(void) {}\n", "void test_off_late(void) {}\n"] {
            let (said, exit) = run(other, &plain(""));
            assert_eq!(exit, 0, "{other}: {said}");
        }
        // The result says its file.
        let of = |file: &str| format!("<testsuite><testcase classname=\"tests.{file}\" name=\"test_off\"/></testsuite>");
        let (said, exit) = run(twin, &of("test_brake"));
        assert_eq!(exit, 0, "{said}");
        let (said, exit) = run(twin, &of("test_motor"));
        assert_eq!(exit, 3, "{said}");
        assert!(said.contains("no result for test_off") && said.contains("1 of 1 tests: tests.test_motor::test_off") && !said.contains("PASS        Requirement"), "{said}");
    }

    /// GoogleTest gives the suite of a test and not its file: the file that has the suite is meant.
    #[test]
    fn a_suite_tells_two_cpp_files_apart_only_when_one_of_them_has_it() {
        let code = ("src/lib.c", "void off(void) {}\n");
        let brake = ("t/a.cpp", "TEST(Brake, off) {}\n");
        let links = ("links.csv", "requirement,kind,target\nREQ-1,code,src/lib.c::off\nREQ-1,test,t/a.cpp::off\n");
        let run = |other: &str, suite: &str| {
            let xml = format!("<testsuite><testcase classname=\"{suite}\" name=\"off\"/></testsuite>");
            traced("cpp-twins", &[REQ, code, brake, links, ("t/b.cpp", other), ("run.xml", &xml)], &["--results", "run.xml"])
        };
        let motor = "TEST_F(Motor, off)\n{\n}\n";
        assert_eq!(run(motor, "Brake").1, 0, "{}", run(motor, "Brake").0);
        let (said, _) = run(motor, "Motor");
        assert!(said.contains("no result for off") && !said.contains("PASS        Requirement"), "{said}");
        // Both files have the suite, or the result has one that neither has.
        assert_eq!(run("TEST(Brake, off) {}\n", "Brake").1, 5);
        assert_eq!(run(motor, "all").1, 5);
        // The suite is called as the file of the link, and the other file has that suite too.
        let same = ("links.csv", "requirement,kind,target\nREQ-1,code,src/lib.c::off\nREQ-1,test,t/Brake.cpp::off\n");
        let xml = ("run.xml", "<testsuite><testcase classname=\"Brake\" name=\"off\"/></testsuite>");
        for (other, exit) in [("TEST(Brake, off) {}\n", 5), (motor, 0)] {
            let (said, code) = traced("cpp-stem", &[REQ, code, ("t/Brake.cpp", "TEST(Brake, off) {}\n"), same, ("t/b.cpp", other), xml], &["--results", "run.xml"]);
            assert_eq!(code, exit, "{said}");
        }
        assert!(has_test("TEST_CASE(\"off\", \"[brake]\") {", "off") && has_test("void off() noexcept {", "off") && !has_test("if (off()) {", "off"));
    }

    /// A result that names no class fits a link that does, unless two links ask for two classes.
    #[test]
    fn a_result_without_a_class_is_only_taken_when_one_test_can_be_meant() {
        let code = ("src/lib.rs", "pub fn off() {}\n");
        let py = ("t/test_brake.py", "class TestBrake:\n    def test_off(self):\n        pass\nclass TestMotor:\n    def test_off(self):\n        pass\n");
        let one = "requirement,kind,target\nREQ-1,code,src/lib.rs::off\nREQ-1,test,t/test_brake.py::TestBrake::test_off\n";
        let run = |links: &str| traced("no-class", &[REQ, code, py, ("links.csv", links), ("run.csv", "test,result\ntest_off,pass\n")], &["--results", "run.csv"]);
        assert_eq!(run(one).1, 0, "{}", run(one).0);
        assert_eq!(run(&format!("{one}REQ-1,test,t/test_brake.py::TestMotor::test_off\n")).1, 5);
    }
}

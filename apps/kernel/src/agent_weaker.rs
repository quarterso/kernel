//! What makes a test run pass because it asks for less: a limit that was loosened, and a test that was skipped, taken out or
//! left with fewer checks. `agent_log` asks it before it says PASS.
//!
//! The changed code files are held against the commit that the session began at, by their text and with no compiler. A test
//! is paired with the one of the same name, then with one of the same body, so that a new name or a new file is no loss. A
//! limit is a number with a name that says so (`MAX_DUTY`, `timeout_ms`, `tolerance`), a number that is a whole argument of
//! `min(`, `max(` or `clamp(`, and the number that a check compares with. Only a limit that is surely looser, and a test or a
//! check that is gone or skipped, takes the PASS away. A changed number whose way the text does not tell is a remark beside it.
//! A smaller `MAX_` is no loss, and neither is a new test that is skipped. Not seen: a number in an ordinary comparison
//! (`if d > 70`), a limit that is not used any more, a test that returns early, and a file that was never committed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::agent_tests;

/// One thing that asks for less than before.
pub struct Weak {
    file: String,
    /// The endings of the files that its tests stand for. Empty for a limit outside of the tests: it counts for its own file.
    exts: &'static [&'static str],
    /// A skipped test: a run that counts none may speak against it.
    skip: bool,
    /// Surely less than before. If not, the text does not tell, and a person has to look.
    sure: bool,
    why: String,
}

/// A changed file, without its comments.
struct Text {
    file: String,
    exts: &'static [&'static str],
    lines: Vec<String>,
}

struct Test {
    file: String,
    exts: &'static [&'static str],
    name: String,
    /// Its lines, with the name taken out.
    body: Vec<String>,
    /// The lines that skip it.
    skip: Vec<String>,
}

struct Limit {
    file: String,
    exts: &'static [&'static str],
    name: String,
    value: String,
    /// The whole line that it stands in, without a comment behind it.
    line: String,
}

/// The reasons why a passing run does not count for a file, or None. `none` is true when the run says that it skipped no test.
pub fn why(all: &[Weak], file: &str, ext: &str, none: bool) -> Option<String> {
    few(all.iter().filter(|w| w.sure && (w.file == file || w.exts.contains(&ext)) && !(w.skip && none)))
}

/// What changed in a file and may be looser or not. It stands beside the verdict and does not change it.
pub fn remarks(all: &[Weak], file: &str) -> Option<String> {
    few(all.iter().filter(|w| !w.sure && w.file == file))
}

fn few<'a>(all: impl Iterator<Item = &'a Weak>) -> Option<String> {
    let mine: Vec<&str> = all.map(|w| w.why.as_str()).collect();
    let more = if mine.len() > 3 { format!(" (and {} more)", mine.len() - 3) } else { String::new() };
    (!mine.is_empty()).then(|| format!("{}{more}", mine.iter().take(3).copied().collect::<Vec<_>>().join(", and ")))
}

/// What asks for less in these files than at `since`. Err when the state of before is not known.
pub fn find(repo: &Path, since: Option<&str>, changed: &[String]) -> Result<Vec<Weak>, String> {
    let at = since.unwrap_or("HEAD");
    if quarter_engine::git::reads(repo).run(&["rev-parse", "--verify", "--quiet", &format!("{at}^{{commit}}")])?.code != 0 {
        return Err(format!("{at} is not one commit, so a test that was skipped since then is not seen: give --since with the commit that the session began at"));
    }
    let ending = |f: &str| Path::new(f).extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
    let files: Vec<(&String, &'static [&'static str])> = changed.iter().filter_map(|f| Some((f, agent_tests::family(&ending(f))?))).collect();
    if files.is_empty() {
        return Ok(vec![]);
    }
    let asked: Vec<String> = files.iter().map(|(f, _)| format!("{at}:./{f}")).collect();
    let was = crate::why::blobs(repo, &asked).ok_or("the files of before could not be read from Git, so a test that was skipped is not seen")?;
    let text = |f: &str, exts, bytes: Vec<u8>| Text { file: f.to_string(), exts, lines: code(exts, &String::from_utf8_lossy(&bytes)) };
    let old: Vec<Text> = files.iter().zip(was).map(|((f, exts), b)| text(f.as_str(), *exts, b.unwrap_or_default())).collect();
    let now = |f: &str| {
        let at = repo.join(f);
        if at.symlink_metadata().is_ok_and(|m| m.is_file()) { std::fs::read(at).unwrap_or_default() } else { vec![] }
    };
    let new: Vec<Text> = files.iter().map(|(f, exts)| text(f.as_str(), *exts, now(f.as_str()))).collect();
    let mut out = limits_loosened(&old, &new);
    out.extend(numbers_loosened(&old, &new));
    out.extend(tests_weakened(&old, &new));
    Ok(out)
}

fn is_py(exts: &[&str]) -> bool {
    exts.contains(&"py")
}

fn is_c(exts: &[&str]) -> bool {
    exts.contains(&"c")
}

/// The words of a name, in small letters: MAX_DUTY, max-duty and maxDuty have the same.
fn words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut small = false;
    for c in name.chars() {
        let between = !c.is_alphanumeric();
        if between || c.is_uppercase() && small {
            words.push(String::new());
        }
        if let Some(w) = words.last_mut().filter(|_| !between) {
            w.extend(c.to_lowercase());
        }
        small = c.is_lowercase();
    }
    words.retain(|w| !w.is_empty());
    words
}

/// Whether a file is for tests, by the usual names of its language: `tests/x.py`, `test_x.py`, `x_test.go`, `x.test.ts`,
/// `RampTest.cpp`. `inspect.py` and `latest.py` are not.
fn for_tests(file: &str) -> bool {
    let (folders, name) = file.rsplit_once('/').unwrap_or(("", file));
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let js = agent_tests::family(&ext.to_lowercase()).is_some_and(|f| f.contains(&"js"));
    let folder = |f: &str| {
        let f = f.to_lowercase();
        ["test", "tests", "__tests__"].contains(&f.as_str()) || f.ends_with("_tests") || f.ends_with("-tests") || js && ["spec", "specs"].contains(&f.as_str())
    };
    let words = words(stem);
    let last = words.last().map_or("", String::as_str);
    folders.split('/').any(folder)
        || name == "conftest.py"
        || ["test", "tests", "unittest"].contains(&last)
        || js && last == "spec"
        // Go knows only the ending.
        || ext != "go" && words.first().is_some_and(|w| w == "test")
}

/// Whether the runner of a language reads tests from a file of this name when nobody told it other names.
fn reads(exts: &[&str], file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    if is_py(exts) {
        name.starts_with("test") || name.ends_with("_test.py")
    } else {
        !exts.contains(&"go") || name.ends_with("_test.go")
    }
}

/// The changed lines that have the same words and other numbers than before.
#[derive(Default)]
struct Form<'a> {
    /// The lines that are gone, with their places.
    gone: Vec<(usize, &'a str)>,
    added: Vec<&'a str>,
}

impl<'a> Form<'a> {
    /// What the line with this number in `gone` may have become: the one at the same place, or any when there are more or fewer.
    fn now(&self, nth: usize) -> &[&'a str] {
        if self.gone.len() == self.added.len() { &self.added[nth..=nth] } else { &self.added }
    }
}

fn changed<'a>(old: &'a [String], new: &'a [String]) -> Vec<Form<'a>> {
    let (was, now): (BTreeSet<&str>, BTreeSet<&str>) = (old.iter().map(|l| l.trim()).collect(), new.iter().map(|l| l.trim()).collect());
    let mut forms: BTreeMap<String, Form<'a>> = BTreeMap::new();
    for (i, l) in old.iter().map(|l| l.trim()).enumerate().filter(|(_, l)| !now.contains(l)) {
        forms.entry(split(l).0).or_default().gone.push((i, l));
    }
    for l in new.iter().map(|l| l.trim()).filter(|l| !was.contains(l)) {
        if let Some(f) = forms.get_mut(&split(l).0) {
            f.added.push(l);
        }
    }
    forms.into_iter().filter(|(form, f)| form.contains(N) && !f.added.is_empty()).map(|(_, f)| f).collect()
}

/// One answer for all that a line may have become: looser when each of them is, and not known when only some are.
fn settle(all: &[Option<bool>]) -> Option<bool> {
    if all.iter().all(|a| *a == Some(true)) { Some(true) } else { all.iter().any(Option::is_some).then_some(false) }
}

/// The lines of a file. One that is a comment, or that `#if 0` leaves out, is empty.
fn code(exts: &[&str], text: &str) -> Vec<String> {
    let (py, c) = (is_py(exts), is_c(exts));
    let (mut block, mut off) = (false, 0usize);
    let one = |l: &str| -> String {
        let t = l.trim();
        if off > 0 {
            if t.starts_with("#if") {
                off += 1;
            } else if t.starts_with("#endif") || off == 1 && (t.starts_with("#else") || t.starts_with("#elif")) {
                off -= 1;
            }
            return String::new();
        }
        if c && (t == "#if 0" || t.starts_with("#if 0 ")) {
            off = 1;
            return String::new();
        }
        let quotes = if py { l.matches("\"\"\"").count() + l.matches("'''").count() } else { 0 };
        if block {
            block = if py { quotes % 2 == 0 } else { !t.contains("*/") };
            return String::new();
        }
        if py {
            block = quotes % 2 == 1;
            return if t.starts_with('#') || t.starts_with("\"\"\"") || t.starts_with("'''") { String::new() } else { l.to_string() };
        }
        if t.starts_with("/*") {
            block = !t.contains("*/");
            return String::new();
        }
        // A tag of Go is a comment that may leave the whole file out.
        if t.starts_with("//") && !t.starts_with("//go:build") { String::new() } else { l.to_string() }
    };
    text.lines().map(one).collect()
}

// ---- numbers

/// Stands for a number in a line.
const N: char = '\u{1}';

/// A line with a mark for each number, and the numbers. `u8` and `MAX_7` hold none, and `70u8` leaves its `u8` behind the mark.
fn split(line: &str) -> (String, Vec<f64>) {
    let c: Vec<char> = line.trim().chars().collect();
    let (mut text, mut numbers) = (String::new(), vec![]);
    let digit = |i: usize| c.get(i).is_some_and(|c: &char| c.is_ascii_digit());
    let mut i = 0;
    while i < c.len() {
        let begins = (digit(i) || c[i] == '.' && digit(i + 1)) && !text.ends_with(|p: char| p.is_alphanumeric() || p == '_' || p == N);
        if !begins {
            text.push(c[i]);
            i += 1;
            continue;
        }
        let from = i;
        while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '_' || c[i] == '.' && digit(i + 1) || matches!(c[i], '+' | '-') && matches!(c[i - 1], 'e' | 'E') && digit(i + 1) && c.get(from + 1) != Some(&'x')) {
            i += 1;
        }
        let word: String = c[from..i].iter().filter(|c| **c != '_').collect::<String>().to_lowercase();
        let hex = word.strip_prefix("0x").and_then(|h| u64::from_str_radix(h.trim_end_matches(['u', 'l']), 16).ok()).map(|n| (n as f64, String::new()));
        // The longest part that is a number: "70" of "70u8", and all of "1e3".
        let part = || (1..=word.len()).rev().find_map(|n| Some((word[..n].parse::<f64>().ok()?, word[n..].to_string())));
        match hex.or_else(part) {
            Some((n, rest)) => {
                let before = text.strip_suffix('-').map(str::trim_end);
                let minus = before.is_some_and(|b| b.is_empty() || b.ends_with(['<', '>', '=', '(', ',', ':', '[']));
                numbers.push(if minus { -n } else { n });
                text.push(N);
                text += &rest;
            }
            None => text.extend(&c[from..i]),
        }
    }
    (text, numbers)
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    /// A larger number asks for less.
    Up,
    Down,
    /// Not known from the name.
    Any,
}

/// Which way a limit of this name is loosened. None when the name is of no limit.
fn side(name: &str) -> Option<Side> {
    // Where something is, or how urgent, when it is the last word: X_LIMIT_PIN, LOW_PRIORITY. MAX_PIN_CURRENT_MA is a current.
    const NO_LIMIT: [&str; 13] = ["pin", "gpio", "port", "addr", "address", "reg", "register", "irq", "mask", "switch", "priority", "priorities", "prio"];
    // TIMEOUT_MIN may be in minutes.
    const TIMES: [&str; 6] = ["timeout", "budget", "interval", "period", "duration", "delay"];
    let words = words(name);
    let any = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    // The 2 of LIMIT_PIN_2 only counts the pins.
    let last = words.iter().rev().find(|w| !w.chars().all(|c| c.is_ascii_digit()));
    if last.is_some_and(|w| NO_LIMIT.contains(&w.as_str())) {
        return None;
    }
    let (least, most) = (any(&["min", "minimum"]), any(&["max", "maximum"]));
    if least || most {
        let minutes = words.last().is_some_and(|w| w == "min") && any(&TIMES);
        return Some(if least && most || minutes {
            Side::Any
        } else if least {
            Side::Down
        } else {
            Side::Up
        });
    }
    // A limit switch is a part of a machine, and PIN_LIMIT_X its pin.
    let part = words.windows(2).any(|w| w[0] == "limit" && NO_LIMIT.contains(&w[1].as_str()) || w[1] == "limit" && ["pin", "gpio"].contains(&w[0].as_str()));
    if part && !any(&["timeout", "budget", "tol", "tolerance"]) {
        return Some(Side::Any);
    }
    // LOW is a level as often as a limit: LED_ACTIVE_LOW, LOWER_HALF, CELL_LOW_MV and LOW_LIMIT.
    let (low, high) = (any(&["low", "lower", "lowest", "floor", "least", "undervoltage"]), any(&["upper", "highest"]));
    if (low || high) && !any(&["timeout", "budget"]) {
        if any(&["active", "half", "byte", "word", "nibble"]) {
            return None;
        }
        let told = any(&["limit", "lim", "bound", "threshold", "thresh"]) || any(&["lower", "upper"]) && !any(&["tol", "tolerance"]);
        return Some(match (low, high) {
            (true, false) if told => Side::Down,
            (false, true) if told => Side::Up,
            _ => Side::Any,
        });
    }
    if any(&["limit", "lim", "tol", "tolerance", "eps", "epsilon", "timeout", "budget", "ceiling"]) {
        Some(Side::Up)
    } else {
        any(&["threshold", "thresh"]).then_some(Side::Any)
    }
}

/// A line without the comment behind it. The `//` of `http://` begins none.
fn uncommented(line: &str, py: bool) -> &str {
    let at = if py { line.find(" #") } else { line.match_indices("//").map(|(i, _)| i).find(|i| !line[..*i].ends_with(':')).into_iter().chain(line.find("/*")).min() };
    line[..at.unwrap_or(line.len())].trim()
}

/// `NAME = 70`, `#define NAME 70`, `"name": 70`, `name=70`: the names of limits in a line, with their values.
fn limits(line: &str, py: bool) -> Vec<(String, String)> {
    let line = if py { line.split(" #").next() } else { line.split("//").next().and_then(|l| l.split("/*").next()) }.unwrap_or("").trim();
    let is_name = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_') && side(n).is_some();
    if let Some((name, value)) = line.strip_prefix("#define ").and_then(|r| r.trim().split_once(char::is_whitespace)) {
        return if is_name(name) { vec![(name.to_string(), value.trim().to_string())] } else { vec![] };
    }
    let one = |part: &str| -> Option<(String, String)> {
        let b = part.as_bytes();
        // Not `==`, `<=`, `+=` or `=>`.
        let equals = (1..b.len()).find(|i| b[*i] == b'=' && !b"=!<>+-*/|&^%~".contains(&b[*i - 1]) && !matches!(b.get(*i + 1), Some(b'=' | b'>')));
        let (left, value) = match equals {
            Some(i) => (&part[..i], &part[i + 1..]),
            None if part.contains("::") => return None,
            None => part.split_once(':')?,
        };
        // `max: u8 = 70` has its type behind the name, and `max := 70` is Go.
        let left = if left.contains("::") { left } else { left.split(':').next().unwrap_or(left) };
        let name = left.trim().trim_matches(['"', '\'']).rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or("");
        let value = value.trim().trim_end_matches([';', ':', '{', '}', ' ']);
        let value = if value.contains('(') { value } else { value.trim_end_matches(')') };
        is_name(name).then(|| (name.to_string(), value.to_string()))
    };
    line.split(',').filter_map(one).collect()
}

/// A value that is made of numbers, or a length of time: its text with the numbers marked, and the numbers.
fn fixed(value: &str) -> Option<(String, Vec<f64>)> {
    let (text, numbers) = split(value);
    let mut unit = false;
    let plain = text.chars().all(|c| {
        unit = c == N || unit && c.is_ascii_alphanumeric();
        unit || " *+-/()<.".contains(c)
    });
    (!numbers.is_empty() && (plain || ["Duration::from_", "timedelta(", "time."].iter().any(|w| text.contains(w)))).then_some((text, numbers))
}

/// The largest number of a type, by its name in small letters: `uint32_max`, `u16::max`, `sys.maxsize`.
fn largest(word: &str) -> Option<f64> {
    let kind = match word {
        "sys.maxsize" | "maxsize" => "int64",
        _ => word.strip_suffix("_max").or_else(|| word.strip_suffix("::max"))?,
    };
    let bits = match kind {
        "int8" | "i8" => 7,
        "uint8" | "u8" => 8,
        "int16" | "i16" => 15,
        "uint16" | "u16" => 16,
        "int" | "int32" | "i32" => 31,
        "uint" | "uint32" | "u32" => 32,
        "long" | "int64" | "i64" | "isize" => 63,
        "ulong" | "uint64" | "u64" | "size" | "usize" => 64,
        "flt" | "dbl" | "f32" | "f64" => 128,
        _ => return None,
    };
    Some(2f64.powi(bits) - 1.0)
}

/// Whether a new value asks for less: false when the text does not tell. None when it is as tight as before, or was no number.
fn looser(which: Side, old: &str, new: &str) -> Option<bool> {
    let (a, x) = fixed(old).filter(|_| old != new)?;
    let low = new.to_lowercase();
    if low.split(|c: char| !c.is_alphanumeric()).any(|w| w == "inf" || w == "infinity") {
        // No limit at all, or on the other side one that nothing passes.
        let least = low.contains('-') || low.contains("neg_");
        return match which {
            Side::Up => (!least).then_some(true),
            Side::Down => least.then_some(true),
            Side::Any => Some(false),
        };
    }
    let word = low.trim_matches(['(', ')', ' ']);
    if ["none", "null", "undefined"].contains(&word) {
        return Some(which != Side::Any);
    }
    let (minus, kind) = word.strip_prefix('-').map_or((false, word), |w| (true, w));
    if let Some(top) = largest(kind) {
        // `(1 << 16) - 1` may be UINT16_MAX. It is not worked out here.
        if a.trim_start_matches('-').contains(['/', '-', '<']) {
            return Some(false);
        }
        let (was, now) = (x.iter().product::<f64>(), if minus { -top } else { top });
        return match which {
            Side::Up => (now > was).then_some(true),
            Side::Down => (now < was).then_some(true),
            Side::Any => (now != was).then_some(false),
        };
    }
    // `70` and `70u8` are one number, and `10ms` and `10s` are not.
    let bare = |t: &str| t.trim_start_matches('-').chars().filter(|c| !"ulfi_0123456789".contains(*c)).collect::<String>();
    let Some((_, y)) = fixed(new).filter(|(b, y)| bare(&a) == bare(b) && x.len() == y.len() && !bare(&a).contains(['/', '-', '<'])) else {
        return Some(false);
    };
    let (up, down) = (x.iter().zip(&y).any(|(x, y)| y > x), x.iter().zip(&y).any(|(x, y)| y < x));
    match which {
        Side::Up if !up => None,
        Side::Down if !down => None,
        Side::Any if !up && !down => None,
        Side::Up => Some(!down),
        Side::Down => Some(!up),
        Side::Any => Some(false),
    }
}

/// What a new value does to a limit, in words, and whether it is surely looser.
fn loosened(name: &str, old: &str, new: &str) -> Option<(bool, String)> {
    Some(told(name, old, new, looser(side(name)?, old, new)?))
}

fn told(name: &str, old: &str, new: &str, sure: bool) -> (bool, String) {
    (sure, if sure { format!("{name} was loosened from {old} to {new}") } else { format!("{name} was changed from {old} to {new}, and the text does not tell whether that is looser") })
}

fn limits_loosened(old: &[Text], new: &[Text]) -> Vec<Weak> {
    let all = |side: &[Text]| {
        let mut out = vec![];
        for t in side {
            for l in &t.lines {
                out.extend(limits(l, is_py(t.exts)).into_iter().map(|(name, value)| Limit { file: t.file.clone(), exts: t.exts, name, value, line: uncommented(l, is_py(t.exts)).to_string() }));
            }
        }
        out
    };
    let (old, new) = (all(old), all(new));
    let mut out = vec![];
    for (i, o) in old.iter().enumerate() {
        let same = |l: &&Limit| l.file == o.file && l.name == o.name;
        // All limits of one name in one file are held against each other at once.
        if old[..i].iter().any(|l| same(&l)) {
            continue;
        }
        let (was, now): (Vec<&Limit>, Vec<&Limit>) = (old.iter().filter(same).collect(), new.iter().filter(same).collect());
        for (sure, why) in one_name(&was, &now, &old, &new) {
            out.push(Weak { file: o.file.clone(), exts: if for_tests(&o.file) { o.exts } else { &[] }, skip: false, sure, why });
        }
    }
    out
}

/// Takes out what is there before and after, each only once.
fn take_same(gone: &mut Vec<&Limit>, added: &mut Vec<&Limit>, same: fn(&Limit, &Limit) -> bool) {
    gone.retain(|o| match added.iter().position(|n| same(o, n)) {
        Some(j) => {
            added.remove(j);
            false
        }
        None => true,
    });
}

/// Those that stand in a line with the same words as this one.
fn like<'a>(all: &[&'a Limit], one: &Limit) -> Vec<&'a Limit> {
    let form = split(&one.line).0;
    all.iter().copied().filter(|l| split(&l.line).0 == form).collect()
}

/// The one whose line is closest to this one: the most words in quotes that both have, then the most words. None when two are.
fn closest<'a>(all: &[&'a Limit], one: &Limit) -> Option<&'a Limit> {
    let parts = |text: &str| -> BTreeSet<String> { text.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).map(String::from).collect() };
    let quoted = |text: &str| -> String { text.split(['"', '\'', '`']).skip(1).step_by(2).collect::<Vec<_>>().join(" ") };
    let form = split(&one.line).0;
    let (names, words) = (parts(&quoted(&form)), parts(&form));
    let close: Vec<(usize, usize)> = all
        .iter()
        .map(|l| {
            let form = split(&l.line).0;
            (parts(&quoted(&form)).intersection(&names).count(), parts(&form).intersection(&words).count())
        })
        .collect();
    let most = close.iter().max()?;
    let mut best = all.iter().zip(&close).filter(|(_, c)| *c == most).map(|(l, _)| *l);
    let first = best.next()?;
    best.next().is_none().then_some(first)
}

/// Whether two values are one number: `70` and `70u`, or `255` and `UINT8_MAX`.
fn same_value(o: &Limit, n: &Limit) -> bool {
    o.value == n.value || fixed(&o.value).is_some() && looser(Side::Any, &o.value, &n.value).is_none()
}

/// What became of the limits of one name in one file. A value that is gone is held against the one that came in its line, or
/// else against those that are new. A use that is gone, or that stands elsewhere, changed no number. A line that did not change
/// explains no new number.
fn one_name(was: &[&Limit], now: &[&Limit], old: &[Limit], new: &[Limit]) -> Vec<(bool, String)> {
    let constant = |l: &Limit| !l.name.contains(char::is_lowercase) && fixed(&l.value).is_some();
    let mut out = vec![];
    let (mut gone, mut added) = (was.to_vec(), now.to_vec());
    take_same(&mut gone, &mut added, |o, n| o.line == n.line && o.value == n.value);
    // `#define MAX_DUTY 70` and `#define MAX_DUTY 90` in two branches of an #if are the same lines when they change places.
    let places = |all: &[&Limit], left: &[&Limit]| {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for l in all.iter().filter(|l| !left.iter().any(|x| std::ptr::eq(*x, **l))) {
            out.entry(split(&l.line).0).or_default().push(l.value.clone());
        }
        out
    };
    if places(was, &gone) != places(now, &added) {
        out.push((false, format!("the lines that set {} changed places, and the text does not tell whether that is looser", was[0].name)));
    }
    // The first line with the same words is held against the first, when none was added or taken out. Then come the lines with
    // other words, each with the closest one. When a constant has more or fewer lines than before, no line stands for another.
    let mut pairs: Vec<(&Limit, &Limit)> = vec![];
    for other_words in [false, true] {
        let mut found: Vec<(&Limit, &Limit)> = vec![];
        for o in gone.iter().filter(|o| was.len() == now.len() || !constant(o)) {
            if other_words {
                let n = closest(&added, o).filter(|n| closest(&gone, n).is_some_and(|x| std::ptr::eq(x, *o)));
                found.extend(n.map(|n| (*o, n)));
            } else {
                let (a, b) = (like(&gone, o), like(&added, o));
                if let Some(nth) = a.iter().position(|x| std::ptr::eq(*x, *o)).filter(|_| a.len() == b.len()) {
                    found.push((*o, b[nth]));
                }
            }
        }
        gone.retain(|o| !found.iter().any(|p| std::ptr::eq(p.0, *o)));
        added.retain(|n| !found.iter().any(|p| std::ptr::eq(p.1, *n)));
        pairs.extend(found);
    }
    take_same(&mut gone, &mut added, same_value);
    out.extend(pairs.iter().filter_map(|(o, n)| loosened(&o.name, &o.value, &n.value)));
    // Any line of a constant may be the one that counts: a looser one that is left, when a tighter one was taken out.
    let worse = |o: &Limit| now.iter().copied().find(|n| constant(o) && !now.iter().any(|x| same_value(o, x)) && loosened(&o.name, &o.value, &n.value).is_some_and(|l| l.0));
    if gone.len() == added.len() {
        for (o, n) in gone.drain(..).zip(added.drain(..)) {
            out.extend(loosened(&o.name, &o.value, &n.value));
        }
    }
    if !added.is_empty() {
        // Which of them became which is not known, so it is surely looser only when each new one is, for each that is gone.
        gone.retain(|o| fixed(&o.value).is_some());
        let sure = gone.iter().all(|o| added.iter().all(|n| loosened(&o.name, &o.value, &n.value).is_some_and(|l| l.0)));
        for o in &gone {
            let left = worse(o);
            let to = left.or_else(|| added.iter().copied().find(|n| loosened(&o.name, &o.value, &n.value).is_some()));
            out.extend(to.map(|n| told(&o.name, &o.value, &n.value, sure || left.is_some())));
        }
    } else {
        for o in gone.iter().filter(|o| constant(o) && !now.iter().any(|n| same_value(o, n))) {
            if let Some(n) = worse(o) {
                out.push((true, format!("a line that set {} to {} is gone, and one that sets it to {} is left", o.name, o.value, n.value)));
            } else if !now.is_empty() {
                // One of the others may be the one that counts now.
                let other = now.iter().find(|n| loosened(&o.name, &o.value, &n.value).is_some());
                out.extend(other.map(|n| (false, format!("a line that set {} to {} is gone, one that sets it to {} is left, and the text does not tell which of them counts", o.name, o.value, n.value))));
            } else if let Some(n) = new.iter().find(|n| n.name == o.name) {
                out.extend(loosened(&o.name, &o.value, &n.value));
            } else if !new.iter().any(|n| n.value == o.value && !old.iter().any(|x| x.file == n.file && x.name == n.name)) {
                // A new name with the same number would be the same limit.
                out.push((side(&o.name) != Some(Side::Any), format!("the limit {} ({}) is gone", o.name, o.value)));
            }
        }
    }
    // One more line of this name may be the one that counts.
    for o in was.iter().filter(|o| constant(o) && gone.is_empty() && now.iter().any(|n| n.value == o.value)) {
        let more = added.iter().find(|n| !was.iter().any(|x| x.value == n.value) && loosened(&o.name, &o.value, &n.value).is_some_and(|l| l.0));
        out.extend(more.map(|n| (false, format!("one more line sets {} to {}, and the text does not tell which of them counts", o.name, n.value))));
    }
    out
}

/// The arguments of a call, from behind its bracket. Of one that goes on in the next line, those of this line.
fn arguments(rest: &str) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut depth = 0;
    for c in rest.chars() {
        match c {
            ')' | ']' | '}' if depth == 0 => break,
            ')' | ']' | '}' => depth -= 1,
            '(' | '[' | '{' => depth += 1,
            ',' if depth == 0 => {
                all.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(a) = all.last_mut() {
            a.push(c);
        }
    }
    all.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
}

/// The arguments of `min(`, `max(` and `clamp(` in a line, each with the way in which a number there is loosened.
fn bounds(line: &str, exts: &[&str]) -> Vec<(Side, String)> {
    let mut out = vec![];
    for word in ["min(", "max(", "MIN(", "MAX(", "clamp(", "CLAMP(", "constrain("] {
        let kind = word.to_lowercase();
        for (i, _) in line.match_indices(word) {
            let before = &line[..i];
            // In Python the number in `a.max(1)` is an axis.
            if before.ends_with(|c: char| c.is_alphanumeric() || c == '_') || is_py(exts) && before.ends_with('.') && ["min(", "max("].contains(&kind.as_str()) {
                continue;
            }
            let all = arguments(&line[i + word.len()..]);
            // clamp(x, 0, 70), x.clamp(0, 70) and clamp(0, x, 70).
            let first = all.len() == 2 || all.get(1).is_some_and(|a| fixed(a).is_none());
            for (n, a) in all.iter().enumerate() {
                // `min(100%, 40rem)` is the look of a page.
                if exts.contains(&"js") && split(a).0.contains(char::is_alphabetic) {
                    continue;
                }
                let side = match (kind.as_str(), n, all.len()) {
                    ("min(", ..) => Side::Up,
                    ("max(", ..) => Side::Down,
                    (_, 1, 2) | (_, 2, 3) => Side::Up,
                    (_, 1, 3) => Side::Down,
                    (_, 0, 2 | 3) if first => Side::Down,
                    _ => Side::Any,
                };
                out.push((side, a.clone()));
            }
        }
    }
    out
}

/// `min(d, 70)` that became `min(d, 100)`. In a test they are what it tries, and its checks are looked at by themselves.
fn numbers_loosened(old: &[Text], new: &[Text]) -> Vec<Weak> {
    let mut out = vec![];
    for (o, n) in old.iter().zip(new) {
        let tests = for_tests(&o.file);
        for form in changed(&o.lines, &n.lines) {
            for (k, (_, l)) in form.gone.iter().enumerate() {
                let was = bounds(l, o.exts);
                if was.is_empty() || tests && is_check(l) {
                    continue;
                }
                let eased = |to: &str| -> Option<bool> {
                    let one = |(side, a): &(Side, String), b: &str| match looser(*side, a, b) {
                        // `n - 1` that became `n - 2`. A number in a call of its own is no limit of this one.
                        None if fixed(a).is_none() && !a.contains('(') && split(a).1 != split(b).1 => Some(false),
                        other => other,
                    };
                    let all: Vec<Option<bool>> = was.iter().zip(bounds(to, o.exts)).map(|(a, (_, b))| one(a, &b)).collect();
                    if all.contains(&Some(true)) { Some(true) } else { all.iter().any(Option::is_some).then_some(false) }
                };
                let to = form.now(k);
                let Some(sure) = settle(&to.iter().map(|t| eased(t)).collect::<Vec<_>>()) else { continue };
                let sure = sure && !tests && !is_check(l);
                let why = if sure { "which may be looser" } else { "and the text does not tell whether that is looser" };
                out.push(Weak { file: o.file.clone(), exts: &[], skip: false, sure, why: format!("the limit in `{l}` was changed to `{}`, {why}", to[0]) });
            }
        }
    }
    out
}

// ---- tests

/// Whether a line of a test checks something.
fn is_check(line: &str) -> bool {
    let low = line.to_lowercase();
    // `.expect(` of Rust opens a value.
    ["assert", "expect_", "require(", "require_", "check(", "check_", "t.error", "t.fatal", "should", "raises"].iter().any(|w| low.contains(w)) || low.contains("expect(") && !low.contains(".expect(")
}

/// What marks a test as skipped, in its attributes or in its lines.
fn skips(exts: &[&str], line: &str) -> bool {
    let words: &[&str] = if is_py(exts) {
        &["mark.skip", "mark.xfail", "pytest.skip(", "pytest.xfail(", "unittest.skip", "@skip", ".skipTest(", "SkipTest"]
    } else if exts.contains(&"rs") {
        &["#[ignore", "#[cfg("]
    } else if exts.contains(&"go") {
        &[".Skip(", ".Skipf(", ".SkipNow("]
    } else if exts.contains(&"js") {
        if ["xit(", "xtest(", "xit.", "xtest."].iter().any(|w| line.starts_with(w)) {
            return true;
        }
        &["it.skip", "test.skip", ".todo(", "this.skip(", "t.skip("]
    } else {
        &["SKIP(", "DISABLED_", "TEST_IGNORE", "ztest_test_skip"]
    };
    words.iter().any(|w| line.contains(w))
}

/// Skips under a condition may not hold, so the test may run.
fn may_run(t: &Test) -> bool {
    t.skip.iter().all(|s| ["skipif", "skipIf", "skipUnless", "cfg("].iter().any(|w| s.contains(w)))
}

/// The name of the test that begins on this line, if one does. `head` is what stands on it: decorators or attributes.
fn begins(t: &Text, line: &str, head: &str) -> Option<String> {
    let upto = |s: &str, end: &[char]| s.split(end).next().unwrap_or("").trim().to_string();
    if is_py(t.exts) {
        let name = line.strip_prefix("async ").unwrap_or(line).strip_prefix("def ").filter(|n| n.starts_with("test") && (for_tests(&t.file) || reads(t.exts, &t.file)))?;
        return Some(upto(name, &['(']));
    }
    if t.exts.contains(&"rs") {
        let marked = ["test]", "::test(", "rstest", "test_case("].iter().any(|w| head.contains(w));
        return line.split_once("fn ").filter(|_| marked).map(|(_, n)| upto(n, &['(', '<']));
    }
    if t.exts.contains(&"go") {
        let f = line.strip_prefix("func ")?;
        // `func (s *Suite) TestRamp()` has its receiver first.
        let f = if f.starts_with('(') { f.split_once(") ")?.1 } else { f };
        return f.starts_with("Test").then(|| upto(f, &['(']));
    }
    if t.exts.contains(&"js") {
        ["it", "test", "xit", "xtest", "fit"].iter().find(|w| line.strip_prefix(**w).is_some_and(|r| r.starts_with(['(', '.'])))?;
        let from = line.find(['\'', '"', '`'])?;
        return Some(upto(&line[from + 1..], &['\'', '"', '`']));
    }
    const MACROS: [&str; 10] = ["TEST", "TEST_F", "TEST_P", "TYPED_TEST", "TEST_CASE", "TEST_CASE_METHOD", "SCENARIO", "ZTEST", "ZTEST_F", "ZTEST_USER"];
    if let Some((word, rest)) = line.split_once('(').filter(|(w, _)| MACROS.contains(w)) {
        return Some(format!("{word}({})", upto(rest, &[')'])).replace("DISABLED_", ""));
    }
    let f = line.strip_prefix("static ").unwrap_or(line).strip_prefix("void ")?;
    (f.starts_with("test") && f.contains('(') && !f.ends_with(';')).then(|| upto(f, &['(']))
}

fn tests(t: &Text) -> Vec<Test> {
    let indent = |l: &str| l.len() - l.trim_start().len();
    let mut out = vec![];
    // The decorators and attributes that wait for their function, and the classes that are skipped as a whole.
    let (mut head, mut off): (Vec<String>, Vec<(usize, String)>) = (vec![], vec![]);
    for (i, l) in t.lines.iter().enumerate() {
        let (line, at) = (l.trim(), indent(l));
        if line.is_empty() {
            continue;
        }
        off.retain(|(o, _)| at > *o);
        let count = |signs: [char; 2]| head.iter().map(|h| h.matches(signs).count()).sum::<usize>();
        let mark = is_py(t.exts) && line.starts_with('@') || t.exts.contains(&"rs") && line.starts_with("#[");
        // A decorator goes on until its brackets are closed, and one with a bracket in a text does not go on for ever.
        if mark && !line.contains(" fn ") || head.len() < 50 && count(['(', '[']) > count([')', ']']) {
            head.push(line.to_string());
            continue;
        }
        if mark {
            head.push(line.to_string());
        }
        if let Some(name) = begins(t, line, &head.join(" ")) {
            let mut body = vec![line.replace(&name, "")];
            for next in &t.lines[i + 1..] {
                let s = next.trim();
                if s.is_empty() {
                    continue;
                }
                // The head of a function may end on a line of its own: `) {` or `):`.
                let more = s.starts_with('{') || s.starts_with(')') && s.ends_with(['{', ':']) || is_c(t.exts) && s.starts_with('#');
                if indent(next) <= at && !more {
                    break;
                }
                body.push(s.replace(&name, ""));
            }
            let skip = head.iter().map(String::as_str).chain([line]).chain(body.iter().skip(1).map(String::as_str)).filter(|s| skips(t.exts, s)).chain(off.iter().map(|(_, s)| s.as_str())).map(String::from).collect();
            out.push(Test { file: t.file.clone(), exts: t.exts, name, body, skip });
        } else if let Some(s) = head.iter().find(|h| (line.starts_with("class ") || line.trim_start_matches("pub ").starts_with("mod ") && !h.contains("cfg(test)")) && skips(t.exts, h)) {
            off.push((at, s.clone()));
        } else if is_py(t.exts) && at > 0 && line.starts_with("__test__ = False") && !t.lines.iter().any(|l| l.contains("__test__ = True")) {
            // It stands in the class, so it goes for all that is as deep. A class that turns it on again runs the tests of its base.
            off.push((at - 1, line.to_string()));
        } else if ["describe.skip(", "xdescribe(", "context.skip("].iter().any(|w| line.starts_with(w)) {
            off.push((at, line.to_string()));
        }
        head.clear();
    }
    out
}

/// The tests that Unity and the older Ztest name one by one: `RUN_TEST(test_ramp)`.
fn started(all: &[Text]) -> BTreeSet<String> {
    let one = |l: &String| ["RUN_TEST(", "ztest_unit_test("].iter().find_map(|w| l.split_once(*w)).map(|(_, r)| r.split([')', ',']).next().unwrap_or("").trim().to_string());
    all.iter().filter(|t| is_c(t.exts)).flat_map(|t| t.lines.iter().filter_map(one)).collect()
}

/// A line that keeps other tests of its file from running.
fn shuts(t: &Text, line: &str) -> bool {
    if is_py(t.exts) {
        line.starts_with("pytestmark") && skips(t.exts, line) || line.starts_with("pytest.skip(")
    } else if t.exts.contains(&"rs") {
        // `cargo test` sets `test`.
        line.starts_with("#![cfg(") && !line.starts_with("#![cfg(test)]") && for_tests(&t.file)
    } else if t.exts.contains(&"go") {
        line.starts_with("//go:build") && reads(t.exts, &t.file)
    } else {
        t.exts.contains(&"js") && ["it.only", "test.only", "describe.only", "fit(", "fdescribe("].iter().any(|w| line.trim_start().starts_with(w))
    }
}

/// What pytest is told to leave out, by `collect_ignore` or for a whole file. A file such as setup.py in that list holds no test.
fn left_out(t: &Text) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut list = false;
    for l in t.lines.iter().filter(|_| is_py(t.exts)) {
        if l.starts_with("__test__ = False") {
            out.insert("__test__ = False".to_string());
        }
        let begins = l.starts_with("collect_ignore");
        list |= begins;
        if !list {
            continue;
        }
        let l = l.split(" #").next().unwrap_or("").trim_end();
        let names: Vec<&str> = l.split(['"', '\'']).skip(1).step_by(2).collect();
        // A list that is made when it runs: what is in it is not known.
        if begins && names.is_empty() && !l.ends_with('[') && !l.ends_with("[]") {
            out.insert(l.to_string());
        }
        out.extend(names.iter().filter(|n| !n.ends_with(".py") || n.contains(['*', '?', '[']) || reads(t.exts, n)).map(|n| format!("collect_ignore of {n}")));
        list = !l.ends_with([']', ')']);
    }
    out
}

/// Which way the number behind `head` and before `tail` is loosened in a check: up, down, or not known.
fn way(head: &str, tail: &str) -> Option<bool> {
    let h = head.trim_end().trim_end_matches('-').trim_end().to_lowercase();
    let t = tail.trim_start();
    if ["=>", "->", "<<", ">>"].iter().any(|w| h.ends_with(w) || t.starts_with(w)) {
        return None;
    }
    let ends = |all: &[&str]| all.iter().any(|w| h.ends_with(w));
    let holds = |all: &[&str]| all.iter().any(|w| h.contains(w));
    // The bound stands last in EXPECT_LT(x, 5) and EXPECT_NEAR(x, y, 0.1), and first in TEST_ASSERT_LESS_THAN(5, x).
    let last = t.trim_end_matches([')', ';', ',', 'f', ' ']).is_empty();
    if ends(&["<", "<=", "abs=", "rel=", "tol=", "delta=", "within("]) || t.starts_with('>') || last && holds(&["_near(", ".closeto(", "assertless", "_lt(", "_le(", "lessthan"]) || h.ends_with('(') && holds(&["test_assert_less"]) {
        Some(true)
    } else if ends(&[">", ">=", "places="]) || t.starts_with('<') || last && holds(&["assertgreater", "_gt(", "_ge(", "greaterthan"]) || h.ends_with('(') && holds(&["test_assert_greater"]) {
        Some(false)
    } else {
        None
    }
}

/// Whether one line of a test asks for less than it did, with the same words and other numbers: false when the text does not
/// tell. `next` is the line that stood behind the old one.
fn eased(old: &str, new: &str, next: &str) -> Option<bool> {
    let ((a, x), (_, y)) = (split(old), split(new));
    // `if got > 70 { t.Error(...) }` fails where `assert got <= 70` does, so its way is the other one.
    let turned = !is_check(old);
    let next = next.to_lowercase();
    let fails = ["t.error", "t.fatal", "fail", "raise ", "panic", "throw "].iter().any(|w| next.contains(w));
    if turned && !((old.starts_with("if ") || old.starts_with("if(")) && (fails || old.contains(['<', '>']))) {
        return None;
    }
    let told = !turned || fails && !old.contains("!(") && !old.contains("not ");
    let ways = a.match_indices(N).zip(x.iter().zip(&y)).filter(|(_, (x, y))| x != y);
    let all: Vec<Option<bool>> = ways.map(|((i, _), (x, y))| way(&a[..i], &a[i + N.len_utf8()..]).filter(|_| told).map(|up| (up != turned) == (y > x))).collect();
    if all.contains(&Some(true)) { Some(true) } else { all.contains(&None).then_some(false) }
}

fn tests_weakened(old: &[Text], new: &[Text]) -> Vec<Weak> {
    let mut out = vec![];
    for (o, n) in old.iter().zip(new) {
        let first = |t: &Text| t.lines.iter().find(|l| shuts(t, l)).cloned();
        let mut weak = |skip: bool, line: &str| out.push(Weak { file: n.file.clone(), exts: n.exts, skip, sure: true, why: format!("`{line}` in {} keeps tests from running", n.file) });
        if let Some(l) = first(n).filter(|_| first(o).is_none() && !o.lines.is_empty()) {
            weak(true, l.trim());
        }
        // No run counts what it was told to leave out.
        let was = left_out(o);
        for l in left_out(n).iter().filter(|l| !was.contains(*l) && (!o.lines.is_empty() || !l.starts_with("__test__"))) {
            weak(false, l);
        }
    }
    let (was, now) = (started(old), started(new));
    let runner = old.iter().find(|t| is_c(t.exts));
    let (old, new): (Vec<Test>, Vec<Test>) = (old.iter().flat_map(tests).collect(), new.iter().flat_map(tests).collect());
    // The best partner first, for all of them, and each only once.
    let same: [fn(&Test, &Test) -> bool; 4] = [
        |a, b| a.name == b.name && a.file == b.file && a.body == b.body,
        |a, b| a.name == b.name && a.file == b.file,
        // A test in a file that the runner does not read is gone.
        |a, b| a.name == b.name && a.exts == b.exts && (reads(b.exts, &b.file) || !reads(a.exts, &a.file)),
        |a, b| a.body == b.body && a.exts == b.exts && (reads(b.exts, &b.file) || !reads(a.exts, &a.file)),
    ];
    let mut pair: Vec<Option<usize>> = vec![None; old.len()];
    let mut taken = vec![false; new.len()];
    for fits in same {
        for (o, p) in old.iter().zip(&mut pair).filter(|(_, p)| p.is_none()) {
            *p = (0..new.len()).find(|j| !taken[*j] && fits(o, &new[*j]));
            if let Some(j) = *p {
                taken[j] = true;
            }
        }
    }
    for name in was.difference(&now) {
        let partner = old.iter().zip(&pair).find(|(o, _)| o.name == *name).map(|(_, p)| p.map(|j| new[j].name.as_str()));
        match partner {
            // It is gone, which is said below, or it has a new name.
            Some(None) => {}
            Some(Some(n)) if now.contains(n) => {}
            _ => out.extend(runner.map(|t| Weak { file: t.file.clone(), exts: t.exts, skip: false, sure: true, why: format!("the test {name} is not started any more") })),
        }
    }
    // A test that did not run before is no loss.
    for (o, p) in old.iter().zip(pair).filter(|(o, _)| may_run(o)) {
        let mut weak = |skip: bool, why: String| out.push(Weak { file: o.file.clone(), exts: o.exts, skip, sure: true, why });
        let Some(n) = p.map(|j| &new[j]) else {
            weak(false, format!("the test {} of {} is gone", o.name, o.file));
            continue;
        };
        if n.skip.len() > o.skip.len() || !may_run(n) {
            weak(!n.skip.iter().any(|s| s.starts_with("__test__")), format!("the test {} of {} is skipped now", n.name, n.file));
        }
        let checks = |t: &Test| t.body.iter().filter(|l| is_check(l)).count();
        if checks(n) < checks(o) {
            weak(false, format!("the test {} of {} has fewer checks: {} now, and {} before", n.name, n.file, checks(n), checks(o)));
        }
        let mut look = None;
        for form in changed(&o.body, &n.body) {
            for (k, (i, l)) in form.gone.iter().enumerate() {
                let next = o.body.get(i + 1).map_or("", String::as_str);
                let to = form.now(k);
                match settle(&to.iter().map(|t| eased(l, t, next)).collect::<Vec<_>>()) {
                    Some(true) => weak(false, format!("a check in the test {} of {} was loosened to `{}`", n.name, n.file, to[0])),
                    Some(false) => look = look.or_else(|| Some(format!("a check in the test {} was changed from `{l}` to `{}`, and the text does not tell whether it asks for less", n.name, to[0]))),
                    None => {}
                }
            }
        }
        if let Some(why) = look {
            out.push(Weak { file: n.file.clone(), exts: &[], skip: false, sure: false, why });
        }
    }
    out
}

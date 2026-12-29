//! A size budget for firmware: `size-budget.txt` in the project, one limit on each line, held against the last build.
//!
//! ```text
//! # Firmware budget
//! FLASH used <= 480 KiB
//! RAM used <= 90 %
//! RAM free >= 8 KiB
//! .bss <= 20 KiB
//! grow FLASH <= 2 KiB
//! ```
//!
//! Each line gives PASS, FAIL (by how much) or Not checked, in the words of every Quarter report (`quarter_report`). A
//! line is Not checked when what it asks for is not in the files: a memory the map does not name, a section the ELF does
//! not have, no earlier build to grow from, no map where the size of a memory is needed. A size that is not stated is
//! never guessed, and a number without a unit is refused.
//!
//! Units: B, KiB and MiB are 1024-based; kB and MB are 1000-based; % is a part of a memory's size.

use std::cmp::Ordering;
use std::path::Path;

use quarter_report::{Answer, Report, Verdict};
use serde_json::{Value, json};

use crate::size::{self, Grew, Size};

/// The budget of a project is the file with this name, in its top folder.
pub const FILE: &str = "size-budget.txt";

/// Said wherever sizes are written.
pub const UNITS: &str = "KiB and MiB are 1024 bytes, kB and MB are 1000 bytes";

/// What the window says when a project has no budget.
pub const HOW: &str = "No size budget yet. To add one, write a file size-budget.txt in the project, one limit on each line, such as FLASH used <= 480 KiB or RAM free >= 8 KiB.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// At most: `<=`.
    Most,
    /// At least: `>=`.
    Least,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Measure {
    /// `FLASH used`: how far the memory is filled, from its start to the end of the last section.
    Used(String),
    /// `RAM free`: the size of the memory less what is used. Needs the map.
    Free(String),
    /// `.bss`: the size of one section of the ELF.
    Section(String),
    /// `grow FLASH`: bytes more than in the build before, all sections added up. The gaps between them are not counted.
    Grow(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Amount {
    Bytes(f64),
    /// A part of the size of a memory.
    Percent(f64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub line: usize,
    /// The line as it was written.
    pub text: String,
    /// What stands before the sign: "FLASH used", "grow RAM", ".bss".
    pub what: String,
    pub measure: Measure,
    pub side: Side,
    pub amount: Amount,
}

/// Bytes in a unit, as it is typed: a power of ten to write behind the number, and a factor. Capitals count: kB is a
/// thousand and KiB is 1024. A product with a thousand would be rounded: 0.000507 x 1000000 is a little under 507.
fn factor(unit: &str) -> Option<(&'static str, f64)> {
    match unit {
        "B" => Some(("", 1.)),
        "KiB" => Some(("", 1024.)),
        "MiB" => Some(("", 1_048_576.)),
        "kB" => Some(("e3", 1.)),
        "MB" => Some(("e6", 1.)),
        _ => None,
    }
}

fn amount(says: &str, grow: bool) -> Result<Amount, String> {
    // Only growth can be negative: the build must get smaller.
    let (negative, body) = match says.strip_prefix('-') {
        Some(rest) if grow => (true, rest.trim_start()),
        _ => (false, says),
    };
    let end = body.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(body.len());
    let number = |tens: &str| {
        let n: f64 = format!("{}{tens}", &body[..end]).parse().map_err(|_| format!("\"{says}\" must start with a number"))?;
        Ok::<f64, String>(if negative { -n } else { n })
    };
    let n = number("")?;
    let unit = body[end..].trim();
    if unit.is_empty() {
        return Err(format!("\"{says}\" has no unit: write B, KiB, MiB, kB, MB or %. {UNITS}"));
    }
    if unit.starts_with(',') {
        return Err(format!("\"{says}\" has a comma in the number. Use a decimal point"));
    }
    if unit == "%" {
        return Ok(Amount::Percent(n));
    }
    match factor(unit) {
        Some((tens, k)) => Ok(Amount::Bytes(number(tens)? * k)),
        None => Err(format!("the unit \"{unit}\" is not one of B, KiB, MiB, kB, MB or %. {UNITS}")),
    }
}

fn rule(line: usize, t: &str) -> Result<Rule, String> {
    let signs = [("<=", Side::Most), ("\u{2264}", Side::Most), (">=", Side::Least), ("\u{2265}", Side::Least)];
    let Some((at, sign, side)) = signs.iter().filter_map(|(s, side)| t.find(s).map(|i| (i, *s, *side))).min_by_key(|f| f.0) else {
        return Err("use <= or >=, such as FLASH used <= 480 KiB".into());
    };
    let (left, right) = (t[..at].trim(), t[at + sign.len()..].trim());
    let words: Vec<&str> = left.split_whitespace().collect();
    let measure = match words.as_slice() {
        [g, region] if g.eq_ignore_ascii_case("grow") => Measure::Grow((*region).to_string()),
        [region, w] if w.eq_ignore_ascii_case("used") => Measure::Used((*region).to_string()),
        [region, w] if w.eq_ignore_ascii_case("free") => Measure::Free((*region).to_string()),
        [section] if section.starts_with('.') => Measure::Section((*section).to_string()),
        _ => return Err("write what is measured before the sign: FLASH used, RAM free, a section such as .bss, or grow FLASH".into()),
    };
    let amount = amount(right, matches!(measure, Measure::Grow(_)))?;
    if matches!(amount, Amount::Percent(_)) && !matches!(measure, Measure::Used(_) | Measure::Free(_)) {
        return Err("% is a part of the size of a memory: use it with used or free, such as RAM used <= 90 %".into());
    }
    Ok(Rule { line, text: t.to_string(), what: left.to_string(), measure, side, amount })
}

/// Reads the budget. A line that cannot be read refuses all of them, with its number: a limit must never be lost.
pub fn parse(text: &str) -> Result<Vec<Rule>, String> {
    let (mut rules, mut bad) = (vec![], vec![]);
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let t = raw.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        match rule(i + 1, t) {
            Ok(r) => rules.push(r),
            Err(e) => bad.push(format!("line {}, \"{t}\": {e}", i + 1)),
        }
    }
    if !bad.is_empty() {
        return Err(bad.join("\n"));
    }
    if rules.is_empty() {
        return Err(format!("{FILE} has no limits. Write one on a line, such as FLASH used <= 480 KiB"));
    }
    Ok(rules)
}

/// One line of the budget, held against the build.
#[derive(Debug, Clone)]
pub struct Row {
    pub rule: Rule,
    /// The answer in the shared words. `value`, `least` and `most` are in bytes, or in % for a part of a memory.
    pub verdict: Verdict,
    /// The margin ("7 B to spare", "over by 7 B") or why nothing was checked.
    pub note: String,
}

impl Row {
    pub fn word(&self) -> &'static str {
        self.verdict.answer.word()
    }
}

/// A number with at most two decimals: 1.5, 20, 0.41.
fn plain(v: f64) -> String {
    let t = format!("{v:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Bytes as people read them, with the plain bytes beside when they are written larger: "1.31 KiB (1344 B)".
pub fn bytes(v: f64) -> String {
    let (sign, a) = if v < 0. { ("-", -v) } else { ("", v) };
    if a < 1024. {
        format!("{sign}{} B", plain(a))
    } else if a < 1_048_576. {
        format!("{sign}{} KiB ({sign}{} B)", plain(a / 1024.), plain(a))
    } else {
        format!("{sign}{} MiB ({sign}{} B)", plain(a / 1_048_576.), plain(a))
    }
}

fn percent(v: f64) -> String {
    format!("{} %", plain(v))
}

/// The answer in the words of the report: a Not checked line is never a PASS.
fn open(why: impl Into<String>) -> Answer {
    Answer::NotChecked(why.into())
}

fn holds(value: f64, side: Side, limit: f64) -> bool {
    match side {
        Side::Most => value <= limit,
        Side::Least => value >= limit,
    }
}

/// Used bytes without and with the gaps between the sections, and the size of a memory. With a map both are what the linker
/// counts. The size is None when it is not stated: only the map states it.
fn region(now: &Size, name: &str) -> Result<(u64, u64, Option<u64>), String> {
    if let Some(r) = now.regions.iter().find(|r| r.region.name.eq_ignore_ascii_case(name)) {
        return Ok((r.reach, r.reach, Some(r.region.length)));
    }
    if !now.regions.is_empty() {
        let names: Vec<&str> = now.regions.iter().map(|r| r.region.name.as_str()).collect();
        return Err(format!("{name} is not a memory in the map. The map names {}", names.join(", ")));
    }
    // No memories named: what the ELF alone says, for flash and RAM.
    if name.eq_ignore_ascii_case("FLASH") {
        return Ok((now.total.flash, now.reach.0, None));
    }
    if name.eq_ignore_ascii_case("RAM") {
        return Ok((now.total.ram, now.reach.1, None));
    }
    Err(format!("{name} is not known: the ELF alone does not name the memories of the chip, and {}", no_map(now)))
}

fn no_map(now: &Size) -> &'static str {
    if now.map.is_none() { "no map file was given (--map FILE)" } else { "the map does not name its memories" }
}

/// What a line measures, or why it cannot be measured here. The number is in bytes, or in % when `part` is set. `holds` says
/// whether a number is within the limit.
fn measure(m: &Measure, part: bool, now: &Size, grown: Option<&Grew>, holds: impl Fn(f64) -> bool) -> Result<(f64, String), String> {
    match m {
        Measure::Used(name) | Measure::Free(name) => {
            if now.map_is_of_another_build() && !now.regions.is_empty() {
                return Err("the map does not fit this ELF, so the memories it names may be of another build. Give the map of this build".into());
            }
            let (sum, reach, length) = region(now, name)?;
            let free = matches!(m, Measure::Free(_));
            if length.is_none() && !free && !part {
                // The ELF alone: the line is answered only when the gaps between the sections do not change the answer.
                return match (holds(sum as f64), holds(reach as f64)) {
                    (true, true) if reach > sum => Ok((reach as f64, format!("{} with the gaps between the sections, {} without them", bytes(reach as f64), bytes(sum as f64)))),
                    (true, true) => Ok((sum as f64, format!("{} in the sections", bytes(sum as f64)))),
                    (false, false) => Ok((sum as f64, bytes(sum as f64))),
                    _ => Err(format!("the sections of {name} have {}, and {} with the gaps between them. The ELF alone does not say which one counts, and {}", bytes(sum as f64), bytes(reach as f64), no_map(now))),
                };
            }
            let size_of = || length.map(|l| l as f64).ok_or_else(|| format!("the size of {name} is not stated: {}", no_map(now)));
            let bytes_now = if free { size_of()? - reach as f64 } else { reach as f64 };
            if part {
                // Only the division rounds, so a share that is exactly the limit stays on it.
                let v = bytes_now * 100. / size_of()?;
                Ok((v, format!("{} of {}", percent(v), bytes(size_of()?))))
            } else {
                Ok((bytes_now, bytes(bytes_now)))
            }
        }
        Measure::Section(name) => match now.section(name) {
            Some(n) => Ok((n as f64, bytes(n as f64))),
            None => Err(format!("there is no section {name} in {}", now.elf.file_name().map_or_else(|| now.elf.display().to_string(), |n| n.to_string_lossy().into_owned()))),
        },
        Measure::Grow(name) => {
            let Some(g) = grown else { return Err("there is no earlier build to compare with (the command takes --before ELF)".into()) };
            let n = if name.eq_ignore_ascii_case("FLASH") {
                g.flash
            } else if name.eq_ignore_ascii_case("RAM") {
                g.ram
            } else {
                return Err(format!("growth is counted for FLASH and RAM only, not {name}"));
            };
            let sign = if n > 0 { "+" } else { "" };
            Ok((n as f64, format!("{sign}{} since the build before", bytes(n as f64))))
        }
    }
}

fn one(r: &Rule, now: &Size, grown: Option<&Grew>) -> Row {
    let (written, part) = match r.amount {
        Amount::Bytes(n) => (n, false),
        Amount::Percent(n) => (n, true),
    };
    // A map can put more in a memory than fits, so "used" can be above 100 %. Such a build never passes a limit on what is
    // used: a limit above the memory's size is held at that size.
    let full = match (&r.measure, r.side) {
        (Measure::Used(_), Side::Most) if part => Some(100.),
        (Measure::Used(name), Side::Most) => region(now, name).ok().and_then(|(_, _, length)| length).map(|l| l as f64),
        _ => None,
    };
    let (limit, held) = match full {
        Some(f) if written > f => (f, true),
        _ => (written, false),
    };
    let (least, most) = match r.side {
        Side::Most => (None, Some(limit)),
        Side::Least => (Some(limit), None),
    };
    let shown = |m: f64| if part { format!("{} points of the memory", plain(m)) } else { bytes(m) };
    let outside = if held { "; the limit written is above the memory's size, so the memory's size is the limit" } else { "" };
    // A used size is never below zero, and a free share is never above 100 %: such a limit is judged, and passes with this note.
    let always = match (&r.measure, r.side) {
        (Measure::Used(_) | Measure::Section(_), Side::Least) if limit <= 0. => true,
        (Measure::Free(_), Side::Most) if part && limit >= 100. => true,
        _ => false,
    };
    let outside = if always { format!("{outside}; every build holds this limit, it can never fail") } else { outside.to_string() };
    let (value, found, answer, note) = match measure(&r.measure, part, now, grown, |v| holds(v, r.side, limit)) {
        Ok((v, found)) => {
            let margin = if r.side == Side::Most { limit - v } else { v - limit };
            if holds(v, r.side, limit) {
                let note = if margin == 0. { "exactly at the limit".to_string() } else { format!("{} to spare", shown(margin)) };
                (Some(v), found, Answer::Held, format!("{note}{outside}"))
            } else {
                let note = format!("{} by {}{outside}", if r.side == Side::Most { "over" } else { "short" }, shown(-margin));
                (Some(v), found, Answer::Crossed, note)
            }
        }
        Err(why) => (None, String::new(), open(why.clone()), why),
    };
    let verdict = Verdict { place: vec![], what: r.what.clone(), value, found, least, most, unit: (if part { "%" } else { "B" }).into(), answer };
    Row { rule: r.clone(), verdict, note }
}

/// Worst first: what failed (the furthest over its limit first), what was not checked, then what passed, the closest to
/// its limit first.
fn key(r: &Row) -> (u8, f64, usize) {
    let class = match r.verdict.answer {
        Answer::Crossed => 0,
        Answer::NotChecked(_) => 1,
        Answer::Held => 2,
    };
    let near = r.verdict.margin().map_or(0., |m| m.percent.unwrap_or(if m.amount < 0. { -1e12 } else { 1e12 }));
    (class, near, r.rule.line)
}

/// Holds each line against the build. `before` is the build before, for the lines that say `grow`.
pub fn check(rules: &[Rule], now: &Size, before: Option<&Size>) -> Vec<Row> {
    let grown = before.map(|b| size::grew(b, now));
    let mut rows: Vec<Row> = rules.iter().map(|r| one(r, now, grown.as_ref())).collect();
    rows.sort_by(|a, b| key(a).partial_cmp(&key(b)).unwrap_or(Ordering::Equal));
    rows
}

/// The same rows when the ELF may not be the build that is wanted: each is Not checked, with the reason.
pub fn in_doubt(rows: Vec<Row>, why: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = rows.into_iter().map(|r| Row { note: why.to_string(), verdict: crate::gate::not_checked(r.verdict, why), rule: r.rule }).collect();
    rows.sort_by_key(|r| r.rule.line);
    rows
}

/// The rows as a report of the shared kind: its `result()` and `exit_code()` are the words and the numbers of every app.
pub fn report(rows: &[Row]) -> Report {
    Report { title: "Size budget".into(), verdicts: rows.iter().map(|r| r.verdict.clone()).collect(), ..Report::default() }
}

/// The budget file of a project, held against its build: None when the project has no budget file.
pub fn of_project(root: &Path, now: &Size, before: Option<&Size>) -> Option<Result<Vec<Row>, String>> {
    // A file that is there and cannot be read is an error to show, not "no budget".
    let text = match std::fs::read_to_string(root.join(FILE)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Err(format!("{FILE} cannot be read: {e}"))),
    };
    Some(parse(&text).map(|rules| check(&rules, now, before)))
}

fn name_of(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

pub const USAGE: &str = "kernel-cli size ELF [--map MAP] [--budget FILE] [--before ELF] [--json]\n\n  ELF       the firmware build to check\n  --map     the linker's map file: it gives the size of each memory (needed for free, % and the memories' own names).\n            Without it, used counts from the first section on, and is Not checked when the gaps between the sections decide.\n            A gap of 128 MiB or more is taken as the room between two memories, and is not counted\n  --budget  the limits, one on each line (default: size-budget.txt in this folder)\n  --before  the build before, for lines that say grow (all sections added up, without the gaps between them)\n  --json    the answer as JSON\n\nIn a CMake project with presets every line is Not checked when the ELF may not be the build that is wanted: a source is newer than the ELF or no longer exists, or the ELF is of a different preset than the one chosen in the Kernel window.\n\nExit 0 when every line passes, 3 when one fails, 5 when one was not checked, 2 when the input is wrong.";

/// `kernel-cli size ...`: what to print, what to print on the error line, and the exit code.
pub fn cli(args: &[String]) -> (String, String, i32) {
    match run(args) {
        Ok((out, code)) => (out, String::new(), code),
        Err(e) => (String::new(), e, 2),
    }
}

/// A build that is held against its own file never grows, so it would pass every line that says grow.
pub(crate) fn not_itself(elf: &Path, before: &Path) -> Result<(), String> {
    match (crate::place::real(elf), crate::place::real(before)) {
        (Ok(a), Ok(b)) if a == b => Err(format!("--before {} is the build itself, so it can show no growth. Give the ELF of the build before", before.display())),
        _ => Ok(()),
    }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let (mut elf, mut map, mut budget, mut before, mut json) = (None, None, None, None, false);
    let mut words = args.iter();
    while let Some(w) = words.next() {
        let mut value = |name: &str| words.next().filter(|v| !v.starts_with("--")).cloned().ok_or_else(|| format!("{name} needs a file"));
        match w.as_str() {
            "--map" => map = Some(value("--map")?),
            "--budget" => budget = Some(value("--budget")?),
            "--before" => before = Some(value("--before")?),
            "--json" => json = true,
            f if f.starts_with("--") => return Err(format!("size has no {f}\n\n{USAGE}")),
            file if elf.is_none() => elf = Some(file.to_string()),
            other => return Err(format!("{other} is a second ELF: size takes one, and --before for the one before")),
        }
    }
    let elf = elf.ok_or_else(|| USAGE.to_string())?;
    let (elf, map) = (Path::new(&elf), map.as_deref().map(Path::new));
    let now = size::read_files(elf, map, None, "link with -Wl,-Map=<name>.map").map_err(|e| format!("{}: {e}", elf.display()))?;
    if let Some(b) = &before {
        not_itself(elf, Path::new(b))?;
    }
    let before = before.map(|b| size::read_files(Path::new(&b), None, None, "").map_err(|e| format!("{b}: {e}"))).transpose()?;
    let budget = budget.unwrap_or_else(|| FILE.to_string());
    let text = std::fs::read_to_string(&budget).map_err(|e| format!("the budget {budget} cannot be read: {e}. Give --budget FILE, or write {FILE} in this folder"))?;
    let rules = parse(&text).map_err(|e| format!("{budget}:\n{e}"))?;
    let mut rows = check(&rules, &now, before.as_ref());
    let fit = crate::cmake_build::fit_of(elf, &crate::cmake_build::places(&budget));
    if let Some(why) = &fit.doubt {
        rows = in_doubt(rows, why);
    }
    let rep = report(&rows);
    let (result, code) = (rep.result(), rep.exit_code());
    if json {
        let rows: Vec<Value> = rows.iter().map(|r| json!({
            "line": r.rule.line,
            "rule": r.rule.text,
            "answer": r.word(),
            "found": r.verdict.found,
            "value": r.verdict.value,
            "unit": r.verdict.unit,
            "note": r.note,
        })).collect();
        let mut v = json!({"elf": name_of(elf), "budget": budget, "units": UNITS, "result": result, "exit": code, "rows": rows});
        if let Some(n) = fit.open {
            v["preset"] = n.into();
        }
        return Ok((format!("{v:#}\n"), code));
    }
    let mut out = format!("Size budget {budget} on {}{}\n{UNITS}.\n", name_of(elf), map.map_or_else(String::new, |m| format!(" (map {})", name_of(m))));
    for r in &rows {
        let found = if r.verdict.found.is_empty() { String::new() } else { format!(": {}", r.verdict.found) };
        out += &format!("{:<12}{}{found}. {}\n", r.word(), r.rule.text, capital(&r.note));
    }
    if let Some(n) = fit.open {
        out += &format!("{n}\n");
    }
    out += &format!("{result}\n");
    Ok((out, code))
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

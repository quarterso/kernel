//! A stack budget for each task: `stack-budget.txt` in the project says how much stack a task or an interrupt has, and the
//! compiler's call graph (`.ci` files, from `-fcallgraph-info=su`) says how much its worst chain of calls takes.
//!
//! ```text
//! # Stack budget
//! task uart entry uart_loop limit 512 B
//! task sensor entry sensor_main limit 1 KiB plus 104 B
//! assume memcpy 80 B
//! ```
//!
//! `plus` is what the chip or the RTOS puts on the stack besides the code (a saved context). `assume` gives the stack of a
//! function the compiler had no figure for, such as one from a library. When the compiler has a figure, the larger of the two
//! counts, and the answer names each `assume` line on its way and says whether it was used. KiB is 1024 and kB is 1000. A
//! number without a unit is refused.
//!
//! An interrupt that comes while a task runs puts one exception frame on the stack of that task, wherever its handler runs.
//! With an `isr` line in the budget each task is held with one frame more, and the number without it stands beside it. One
//! frame is enough: a second interrupt puts its frame on the main stack. Whether `plus` has that frame in it already is not
//! known, so a limit that holds only when it has is Not checked: write `plus` without the frame. Without an `isr` line the
//! frame is not counted, and the answer says so.
//!
//! Each task gives PASS or FAIL with the margin, or Not checked, in the words of every Quarter report. The worst chain is
//! found from the entry function through every call the compiler saw. The answer is exact only when the whole chain is
//! known. A call through a pointer, recursion, a function with no stack figure and a frame whose size is known only when it
//! runs each make the answer Not checked, with the first one named. A task that is already over its limit with the part that
//! is known is FAIL, said as "at least": the unknown part can only add. Nothing unknown is ever counted as zero and passed.
//!
//! Interrupts all run on the main stack, one on top of the other:
//!
//! ```text
//! isr tick entry SysTick_Handler priority 3
//! isr uart entry USART1_IRQHandler priority 1
//! msp limit 2 KiB base main nofpu
//! ```
//!
//! An interrupt is only interrupted by one with a lower priority number, so the need is the deepest chain of each priority,
//! one exception frame for each of them, and what the code below them has on the main stack: `base main` is the worst chain
//! of that function, and `base 0 B` is right when an RTOS gives every task a stack of its own. The priority is the
//! preemption priority, without the subpriority. NMI is -2 and HardFault is -1. A frame is 32 B, or 104 B with `fpu`, for
//! code that uses the floating-point registers. One frame is counted for each priority, also for the first with an RTOS,
//! where it goes on the stack of the task.
//!
//! Without the priority of an interrupt, a second row, "all nested", has it on top of the others. That is a what-if: when it
//! holds, it holds with any priority, and when it does not, it is Not checked and never FAIL.
//!
//! Not checked: an interrupt without a priority, a handler in the call graph that has no `isr` line, no `base`, and a limit
//! that holds only without the 4 B that the processor can add to align a frame, or only without floating-point registers when
//! nobody said `nofpu`. A handler with an unusual name cannot be found missing. Not covered at all: priorities that the
//! program changes while a handler runs, and the extra words that Armv8-M pushes for secure code. Nothing here is measured
//! on a running chip.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use quarter_elf_size::Growth;
use quarter_report::{Answer, Report, Verdict};
use serde_json::{Value, json};

use crate::size::bytes;

pub const FILE: &str = "stack-budget.txt";

pub const HOW: &str = "No stack budget yet. To add one, write a file stack-budget.txt in the project, one task on each line, such as task uart entry uart_loop limit 512 B. Build with -fcallgraph-info=su -fstack-usage so the compiler writes the call graph.";

const MAX_FILE: u64 = 16 << 20;
const MAX_ALL: u64 = 256 << 20;
const MAX_LOOKED_AT: usize = 200_000;
const MAX_DEPTH: usize = 32;
/// A chain of calls longer than this is not followed to its end.
const MAX_CHAIN: usize = 1000;
/// No Cortex-M has more memory. Under it, no sum of a budget and a call graph can run over.
const MOST: u64 = u32::MAX as u64;
const INDIRECT: &str = "__indirect_call";

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub line: usize,
    /// The line as it was written.
    pub text: String,
    pub task: String,
    pub entry: String,
    pub limit: u64,
    pub plus: u64,
}

/// A handler that runs on the main stack.
#[derive(Debug, Clone, PartialEq)]
pub struct Isr {
    pub name: String,
    pub entry: String,
    /// The lower number interrupts the higher one. None when the line does not say it.
    pub priority: Option<i16>,
}

/// What the main stack holds when no handler runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Base {
    Bytes(u64),
    Entry(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Main {
    pub line: usize,
    pub text: String,
    pub limit: u64,
    pub base: Option<Base>,
    /// Whether the code uses the floating-point registers. None when the line does not say it.
    pub fpu: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Budget {
    pub rules: Vec<Rule>,
    pub isrs: Vec<Isr>,
    /// The limit of the main stack.
    pub main: Option<Main>,
    /// Functions with a stack figure that the person gave.
    pub assume: BTreeMap<String, u64>,
}

/// "512 B", "1 KiB", "2kB": a number with a unit, as bytes.
fn amount(words: &[&str], i: &mut usize) -> Result<u64, String> {
    let w = *words.get(*i).ok_or("a number is missing")?;
    *i += 1;
    let split = w.find(|c: char| !c.is_ascii_digit()).unwrap_or(w.len());
    let (digits, glued) = w.split_at(split);
    let n: u64 = digits.parse().map_err(|_| format!("\"{w}\" is not a number of bytes"))?;
    let unit = if glued.is_empty() {
        let u = words.get(*i).copied().ok_or_else(|| format!("{n} has no unit: write {n} B, {n} KiB or {n} kB"))?;
        if !["b", "kib", "kb"].contains(&u.to_ascii_lowercase().as_str()) {
            if u.chars().all(|c| c.is_ascii_alphabetic()) && !["plus", "limit"].contains(&u) {
                return Err(format!("\"{u}\" is not a unit here: use B, KiB or kB"));
            }
            return Err(format!("{n} has no unit: write {n} B, {n} KiB or {n} kB"));
        }
        *i += 1;
        u
    } else {
        glued
    };
    let factor = match unit {
        "B" => 1,
        "KiB" => 1024,
        "kB" => 1000,
        other => return Err(format!("\"{other}\" is not a unit here: use B, KiB or kB")),
    };
    n.checked_mul(factor).filter(|n| *n <= MOST).ok_or_else(|| format!("{w} is too large"))
}

fn line(no: usize, text: &str, b: &mut Budget) -> Result<(), String> {
    let w: Vec<&str> = text.split_whitespace().collect();
    match w.first().map(|h| h.to_ascii_lowercase()).as_deref() {
        Some("assume") if w.len() >= 3 => {
            let mut i = 2;
            let n = amount(&w, &mut i)?;
            if i != w.len() {
                return Err(format!("\"{}\" was not expected after the number", w[i..].join(" ")));
            }
            // Two lines for one function: the larger one counts, as beside a figure of the compiler.
            let had = b.assume.entry(w[1].to_string()).or_insert(n);
            *had = n.max(*had);
            Ok(())
        }
        Some("task") if w.len() >= 6 && w[2] == "entry" && w[4] == "limit" => {
            let mut i = 5;
            let limit = amount(&w, &mut i)?;
            let mut plus = 0;
            if i < w.len() {
                if w[i] != "plus" {
                    return Err(format!("\"{}\" was not expected: after the limit only plus N B can follow", w[i]));
                }
                i += 1;
                plus = amount(&w, &mut i)?;
                if i != w.len() {
                    return Err(format!("\"{}\" was not expected after the number", w[i..].join(" ")));
                }
            }
            if b.rules.iter().any(|r| r.task == w[1]) {
                return Err(format!("the task {} is there twice", w[1]));
            }
            b.rules.push(Rule { line: no, text: text.to_string(), task: w[1].to_string(), entry: w[3].to_string(), limit, plus });
            Ok(())
        }
        Some("isr") => {
            let (name, entry, priority) = match w[..] {
                [_, name, "entry", entry] => (name, entry, None),
                [_, name, "entry", entry, "priority", p] => match p.parse::<i16>() {
                    Ok(n) if (-2..=255).contains(&n) => (name, entry, Some(n)),
                    _ => return Err(format!("the priority {p} is not a number from -2 (NMI) to 255: the lower number interrupts the higher one")),
                },
                _ => return Err("write isr NAME entry FUNCTION priority N".into()),
            };
            if b.isrs.iter().any(|i| i.name == name) {
                return Err(format!("the interrupt {name} is there twice"));
            }
            b.isrs.push(Isr { name: name.into(), entry: entry.into(), priority });
            Ok(())
        }
        Some("msp") if w.len() >= 3 && w[1] == "limit" => {
            let mut i = 2;
            let mut m = Main { line: no, text: text.to_string(), limit: amount(&w, &mut i)?, base: None, fpu: None };
            while i < w.len() {
                i += 1;
                match (w[i - 1], w.get(i)) {
                    ("base", Some(v)) if m.base.is_none() => {
                        m.base = Some(if v.starts_with(|c: char| c.is_ascii_digit()) {
                            Base::Bytes(amount(&w, &mut i)?)
                        } else {
                            i += 1;
                            Base::Entry(v.to_string())
                        });
                    }
                    (v @ ("fpu" | "nofpu"), _) if m.fpu.is_none() => m.fpu = Some(v == "fpu"),
                    (v, _) => return Err(format!("\"{v}\" was not expected: after the limit write base FUNCTION or base N B, and fpu or nofpu, each once")),
                }
            }
            if b.main.replace(m).is_some() {
                return Err("the limit of the main stack (msp) is there twice".into());
            }
            Ok(())
        }
        _ => Err("write task NAME entry FUNCTION limit N B [plus N B], assume FUNCTION N B, isr NAME entry FUNCTION priority N, or msp limit N B base FUNCTION".into()),
    }
}

/// The text of stack-budget.txt. Every line that cannot be read is named, none is skipped.
pub fn parse(text: &str) -> Result<Budget, String> {
    let (mut b, mut bad) = (Budget::default(), vec![]);
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let t = raw.split('#').next().unwrap_or("").trim();
        if t.is_empty() {
            continue;
        }
        if let Err(e) = line(i + 1, t, &mut b) {
            bad.push(format!("line {}: {e}", i + 1));
        }
    }
    if !bad.is_empty() {
        return Err(bad.join("\n"));
    }
    if b.main.is_none() && !b.isrs.is_empty() {
        return Err("there are isr lines, but no limit for the main stack that they run on: write msp limit N B base FUNCTION".into());
    }
    if b.rules.is_empty() && b.main.is_none() {
        return Err("there is no task in it: write task NAME entry FUNCTION limit N B".into());
    }
    Ok(b)
}

// ---- the call graph ------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
struct Node {
    bytes: Option<u64>,
    growth: Growth,
}

/// What the compiler wrote of the calls: each function with its own stack, and who calls whom.
#[derive(Debug, Clone, Default)]
pub struct Graph {
    nodes: BTreeMap<String, Node>,
    /// The plain name of a function (the first line of its label, `conv`) for each title (`tasks.c:conv`: a static function
    /// is titled with its file). A person writes the plain name.
    plain: BTreeMap<String, String>,
    calls: BTreeMap<String, BTreeSet<String>>,
    /// Functions with a call whose target could not be read.
    unread: BTreeSet<String>,
    /// Calls whose caller could not be read: they may be of any function.
    lost: usize,
    pub files: usize,
    /// The files that [`Graph::folder`] read.
    pub from: Vec<PathBuf>,
    pub notes: Vec<String>,
}

/// The text after `key: "` up to the closing quote, with `\"` and `\\` undone. The labels keep `\n` as two characters.
pub(crate) fn quoted(line: &str, key: &str) -> Option<String> {
    let at = line.find(&format!("{key}: \""))? + key.len() + 3;
    let (mut out, mut esc) = (String::new(), false);
    for ch in line[at..].chars() {
        match (esc, ch) {
            (true, c) => {
                if c != '"' && c != '\\' {
                    out.push('\\');
                }
                out.push(c);
                esc = false;
            }
            (false, '\\') => esc = true,
            (false, '"') => return Some(out),
            (false, c) => out.push(c),
        }
    }
    None
}

/// "16 bytes (static)" in a label.
fn frame(label: &str) -> (Option<u64>, Growth) {
    for part in label.split("\\n") {
        let Some((n, rest)) = part.split_once(" bytes (") else { continue };
        if let Some(n) = n.trim().parse().ok().filter(|n| *n <= MOST) {
            let growth = match rest.trim_end_matches(')') {
                "static" => Growth::Fixed,
                "dynamic,bounded" => Growth::Bounded,
                _ => Growth::Unbounded,
            };
            return (Some(n), growth);
        }
    }
    (None, Growth::Fixed)
}

impl Graph {
    /// The text of one `.ci` file (GCC's `-fcallgraph-info=su`, in VCG form). A line that is not a node or an edge is left out.
    pub fn add(&mut self, text: &str) {
        self.files += 1;
        let mut bad = 0;
        for l in text.lines() {
            let l = l.trim();
            if l.starts_with("node:") {
                let Some(title) = quoted(l, "title") else {
                    bad += 1;
                    continue;
                };
                let label = quoted(l, "label");
                let (bytes, growth) = label.as_deref().map_or((None, Growth::Fixed), frame);
                if let Some(name) = label.as_deref().and_then(|s| s.split("\\n").next()).filter(|n| !n.is_empty() && !n.contains(' ')) {
                    self.plain.insert(title.clone(), name.to_string());
                }
                let node = self.nodes.entry(title).or_insert(Node { bytes, growth });
                // The same function seen in several files: the larger figure, and one that has a figure over one that has none.
                if bytes > node.bytes {
                    node.bytes = bytes;
                }
                // A frame that can grow in one of the files can grow: the fixed one beside it may be larger and hide it.
                node.growth = node.growth.max(growth);
            } else if l.starts_with("edge:") {
                match (quoted(l, "sourcename"), quoted(l, "targetname")) {
                    (Some(a), Some(b)) => _ = self.calls.entry(a).or_default().insert(b),
                    (from, _) => {
                        self.lost += usize::from(from.is_none());
                        self.unread.extend(from);
                        bad += 1;
                    }
                }
            }
        }
        if bad > 0 {
            self.notes.push(format!("{bad} lines of a call graph were not understood and left out."));
        }
    }

    /// Every `.ci` file in a folder and those in it. Links are not followed. Err when there is none.
    pub fn folder(path: &Path) -> Result<Graph, String> {
        let list = |p: &Path| std::fs::read_dir(p).map_err(|e| format!("{} does not open: {e}", p.display()));
        let mut open = vec![(list(path)?, 0usize)];
        let mut g = Graph::default();
        let (mut looked_at, mut left) = (0usize, MAX_ALL);
        while let Some((entries, depth)) = open.last_mut() {
            let depth = *depth;
            let Some(entry) = entries.next() else {
                open.pop();
                continue;
            };
            looked_at += 1;
            if looked_at > MAX_LOOKED_AT {
                g.notes.push(format!("The folder has more than {MAX_LOOKED_AT} files, so not all of it was looked at."));
                break;
            }
            let Ok(entry) = entry else { continue };
            let (Ok(kind), p) = (entry.file_type(), entry.path()) else { continue };
            if kind.is_dir() {
                if depth < MAX_DEPTH {
                    if let Ok(inner) = list(&p) {
                        open.push((inner, depth + 1));
                    }
                }
            } else if kind.is_file() && p.extension().is_some_and(|e| e == "ci") {
                match std::fs::metadata(&p) {
                    Ok(m) if m.len() > MAX_FILE => g.notes.push(format!("{} is larger than {} MiB and was left out.", p.display(), MAX_FILE >> 20)),
                    Ok(m) if m.len() > left => {
                        g.notes.push(format!("The .ci files are larger than {} MiB together, so not all were read.", MAX_ALL >> 20));
                        break;
                    }
                    Ok(m) => match std::fs::read(&p) {
                        Ok(b) => {
                            left -= m.len();
                            let text = String::from_utf8_lossy(&b);
                            // A call graph of the compiler ends with its closing brace. Without it the file was cut, calls
                            // are missing, and a stack added up from the rest could pass on what is not there.
                            if text.trim_start().starts_with("graph:") && text.trim_end().lines().last().is_none_or(|l| l.trim() != "}") {
                                return Err(format!("{} is cut short: its call graph does not end, so calls may be missing and no stack can be added up from it.", p.display()));
                            }
                            g.add(&text);
                            g.from.push(p);
                        }
                        Err(e) => g.notes.push(format!("{} does not open: {e}", p.display())),
                    },
                    Err(_) => {}
                }
            }
        }
        if g.files == 0 {
            return Err(format!("There are no .ci files in {}. Compile with -fcallgraph-info=su -fstack-usage to get them.", path.display()));
        }
        Ok(g)
    }
}

/// The heaviest chain from one function, with all that stops the answer from being exact.
#[derive(Debug, Clone, PartialEq)]
pub struct Worst {
    pub bytes: u64,
    /// The functions of the chain, the entry first.
    pub chain: Vec<String>,
    /// Why the answer is not exact, the first reason first. Empty when it is.
    pub open: Vec<String>,
    /// The `assume` lines for the functions that were reached, and whether each was used.
    pub assumed: Vec<String>,
}

struct Walk<'a> {
    g: &'a Graph,
    assume: &'a BTreeMap<String, u64>,
    stack: Vec<String>,
    memo: BTreeMap<String, (u64, Vec<String>)>,
    open: Vec<String>,
    assumed: Vec<String>,
}

impl Graph {
    /// The title of the function a person means by `name`: the title itself, or the plain name when only one function has it.
    /// Err with the reason when two have it (statics of two files), Ok(None) when no function has it.
    fn find(&self, name: &str) -> Result<Option<&str>, String> {
        if let Some((t, _)) = self.nodes.get_key_value(name) {
            return Ok(Some(t));
        }
        let same: Vec<&str> = self.plain.iter().filter(|(_, p)| *p == name).map(|(t, _)| t.as_str()).collect();
        match same.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(one)),
            many => Err(format!("{name} is the name of {} functions ({}): write the one you mean with its file, such as {}", many.len(), many.join(", "), many[0])),
        }
    }

    /// What to show for a title: the plain name when no other function has it.
    fn shown(&self, title: &str) -> String {
        match self.plain.get(title) {
            Some(p) if self.plain.values().filter(|q| *q == p).count() == 1 => p.clone(),
            _ => title.to_string(),
        }
    }
}

impl Walk<'_> {
    fn say(&mut self, why: String) {
        if !self.open.contains(&why) {
            self.open.push(why);
        }
    }

    fn at(&mut self, f: &str) -> (u64, Vec<String>) {
        if let Some(m) = self.memo.get(f) {
            return m.clone();
        }
        if let Some(i) = self.stack.iter().position(|s| s == f) {
            let ring: Vec<&str> = self.stack[i..].iter().map(String::as_str).chain([f]).collect();
            self.say(format!("{} calls itself in a ring ({}), so its stack has no end that can be counted", f, ring.join(" > ")));
            return (0, vec![]);
        }
        if self.stack.len() >= MAX_CHAIN {
            self.say(format!("a chain of calls is deeper than {MAX_CHAIN}, and was not followed to its end"));
            return (0, vec![]);
        }
        let node = self.g.nodes.get(f).copied();
        let given = match self.assume.get(f) {
            Some(a) => Some(*a),
            None => match self.g.plain.get(f).filter(|p| self.assume.contains_key(*p)).cloned() {
                Some(p) => match self.g.find(&p) {
                    Ok(Some(_)) => self.assume.get(&p).copied(),
                    _ => {
                        self.say(format!("assume {p} is not clear: more than one function is called {p}, so write it with its file, such as assume {f} N B"));
                        None
                    }
                },
                None => None,
            },
        };
        let figure = node.and_then(|n| n.bytes);
        if let Some(a) = given {
            // Two paths to one function say it once: what was reached before is in `memo`.
            let line = format!("assume {} {a} B was", self.g.shown(f));
            self.assumed.push(match figure {
                Some(b) if b > a => format!("{line} not used: the compiler says {b} B"),
                Some(b) if b < a => format!("{line} used: the compiler says {b} B"),
                _ => format!("{line} used"),
            });
        }
        // A person knows a frame that grows better than the compiler does, but never one that is smaller than its known part.
        let own = match (given, figure) {
            (Some(a), Some(b)) if a >= b => a,
            (Some(a), None) => a,
            (_, Some(b)) => {
                if node.is_some_and(|n| n.growth == Growth::Unbounded) {
                    self.say(format!("{f} takes a stack whose size is known only when it runs (a variable-length array or alloca)"));
                }
                b
            }
            (None, None) => {
                let f = &self.g.shown(f);
                self.say(format!("{f} has no stack figure (it is from a library, or was not built with -fstack-usage): give one with assume {f} N B"));
                0
            }
        };
        if self.g.unread.contains(f) {
            let f = &self.g.shown(f);
            self.say(format!("a call of {f} could not be read from the call graph, so what it calls is not known"));
        }
        self.stack.push(f.to_string());
        let callees: Vec<String> = self.g.calls.get(f).map(|c| c.iter().cloned().collect()).unwrap_or_default();
        let mut best: (u64, Vec<String>) = (0, vec![]);
        for c in callees {
            let sub = if c == INDIRECT {
                self.say(format!("{f} calls through a function pointer, so where the call goes is not known"));
                (0, vec![])
            } else {
                self.at(&c)
            };
            if sub.0 > best.0 || (sub.0 == best.0 && best.1.is_empty() && !sub.1.is_empty()) {
                best = sub;
            }
        }
        self.stack.pop();
        let mut chain = vec![self.g.shown(f)];
        chain.extend(best.1);
        let out = (own + best.0, chain);
        self.memo.insert(f.to_string(), out.clone());
        out
    }
}

/// The worst chain from `entry`. None when the graph has no such function.
pub fn worst(g: &Graph, assume: &BTreeMap<String, u64>, entry: &str) -> Option<Worst> {
    let entry = g.find(entry).ok().flatten().map(str::to_string).or_else(|| assume.contains_key(entry).then(|| entry.to_string()))?;
    let entry = entry.as_str();
    let mut w = Walk { g, assume, stack: vec![], memo: BTreeMap::new(), open: vec![], assumed: vec![] };
    let (bytes, chain) = w.at(entry);
    Some(Worst { bytes, chain, open: w.open, assumed: w.assumed })
}

// ---- the verdicts --------------------------------------------------------------------------------------------------

/// One task, held against the call graph.
#[derive(Debug, Clone)]
pub struct Row {
    pub rule: Rule,
    pub verdict: Verdict,
    /// The margin or the reason, in words.
    pub note: String,
    /// The worst chain, as `a > b > c`. Empty when the entry was not found.
    pub chain: String,
    /// The `assume` lines on the way, and whether each was used.
    pub assumed: Vec<String>,
}

impl Row {
    pub fn word(&self) -> &'static str {
        self.verdict.answer.word()
    }

    /// What stands behind the note, for a person: the worst chain and the `assume` lines.
    pub fn tail(&self) -> String {
        let chain = if self.chain.is_empty() { String::new() } else { format!(" Worst chain: {}.", self.chain) };
        self.assumed.iter().fold(chain, |t, a| format!("{t} {}.", capital(a)))
    }
}

fn one(r: &Rule, g: Option<&Graph>, b: &Budget) -> Row {
    let mut v = Verdict { place: vec![], what: format!("stack of {}", r.task), value: None, found: String::new(), least: None, most: Some(r.limit as f64), unit: "B".into(), answer: Answer::Held };
    let not = |v: Verdict, why: String| Row { rule: r.clone(), verdict: Verdict { answer: Answer::NotChecked(why.clone()), ..v }, note: why, chain: String::new(), assumed: vec![] };
    let Some(g) = g else { return not(v, "there are no .ci files: compile with -fcallgraph-info=su -fstack-usage".into()) };
    if let Err(why) = g.find(&r.entry) {
        return not(v, why);
    }
    let Some(mut w) = worst(g, &b.assume, &r.entry) else {
        return not(v, format!("the entry {} is not in the call graph ({} files read)", r.entry, g.files));
    };
    if g.lost > 0 {
        w.open.push(format!("{} calls of the call graph name no caller that could be read, and may be of this task", g.lost));
    }
    let fpu = b.main.as_ref().and_then(|m| m.fpu);
    let frame = match (b.isrs.is_empty(), fpu) { (true, _) => 0, (false, Some(true)) => FRAME_FPU, _ => FRAME };
    let without = w.bytes.saturating_add(r.plus);
    let most = without.saturating_add(frame);
    // The least is with a frame that `plus` has in it already. A `plus` smaller than the smallest frame cannot have one.
    let least = if r.plus < FRAME { most } else { w.bytes.saturating_add(r.plus.max(frame)) };
    let total = if most > r.limit || !w.open.is_empty() { least } else { most };
    v.value = Some(total as f64);
    let chain = w.chain.join(" > ");
    let plus = if r.plus > 0 { format!(", with {} B saved by the chip or the RTOS", r.plus) } else { String::new() };
    let plus = if frame > 0 && total > without { format!("{plus}, with an exception frame of {frame} B ({} of {} without it)", bytes(without), bytes(r.limit)) } else { plus };
    let fp = if fpu.is_none() { FRAME_FPU - FRAME } else { 0 };
    let doubt = if frame == 0 {
        None
    } else if most > r.limit {
        Some(format!("plus may have the exception frame of {frame} B in it already. When it has not, this takes {}: write plus without that frame", bytes(most)))
    } else if most + fp > r.limit {
        Some(format!("the budget does not say whether the code uses the floating-point registers. If it does, the exception frame has {FRAME_FPU} B and not {FRAME} B, and the limit does not hold: write fpu or nofpu on the msp line"))
    } else if most + fp + ALIGN > r.limit {
        Some(format!("the processor can add {ALIGN} B to the exception frame to align the stack, and that does not fit"))
    } else {
        None
    };
    let (answer, note, found) = if total > r.limit && !w.open.is_empty() {
        (Answer::Crossed, format!("{} over already, and the part that is not known can only add: {}", bytes(total - r.limit), w.open[0]), format!("at least {} of {}", bytes(total), bytes(r.limit)))
    } else if !w.open.is_empty() {
        let more = if w.open.len() > 1 { format!(" (and {} more reasons)", w.open.len() - 1) } else { String::new() };
        let why = format!("{}{more}. The part that is known takes {} of {}", w.open[0], bytes(total), bytes(r.limit));
        v.found = format!("at least {}", bytes(total));
        let mut row = not(v, why);
        (row.chain, row.assumed) = (chain, w.assumed);
        return row;
    } else if total > r.limit {
        (Answer::Crossed, format!("{} over{plus}", bytes(total - r.limit)), format!("{} of {}", bytes(total), bytes(r.limit)))
    } else if let Some(why) = doubt {
        v.found = format!("at least {}", bytes(total));
        let mut row = not(v, format!("{why}. The part that is known takes {} of {}, and {} without an exception frame", bytes(total), bytes(r.limit), bytes(without)));
        (row.chain, row.assumed) = (chain, w.assumed);
        return row;
    } else {
        (Answer::Held, format!("{} to spare{plus}", bytes(r.limit - total)), format!("{} of {}", bytes(total), bytes(r.limit)))
    };
    v.found = found;
    v.answer = answer;
    Row { rule: r.clone(), verdict: v, note, chain, assumed: w.assumed }
}

// ---- the main stack ------------------------------------------------------------------------------------------------

// Arm DDI 0403E.b, B1.5.6, PushStack(): framesize is 0x20, and 0x68 when the interrupted code used the FP extension.
const FRAME: u64 = 0x20;
const FRAME_FPU: u64 = 0x68;
/// B1.5.7: the frame is aligned to 8 bytes, "in the worst case, the increase is 4 bytes per exception entry".
const ALIGN: u64 = 4;

/// What one handler, or the code below all of them, takes.
struct Part {
    entry: String,
    priority: Option<i16>,
    bytes: u64,
    chain: String,
    open: Vec<String>,
    assumed: Vec<String>,
}

impl Part {
    fn new(g: &Graph, assume: &BTreeMap<String, u64>, entry: &str, priority: Option<i16>) -> Part {
        let (bytes, chain, open, assumed) = match (g.find(entry), worst(g, assume, entry)) {
            (Err(why), _) => (0, entry.to_string(), vec![why], vec![]),
            (_, None) => (0, entry.to_string(), vec![format!("the entry {entry} is not in the call graph ({} files read)", g.files)], vec![]),
            (_, Some(w)) => (w.bytes, w.chain.join(" > "), w.open, w.assumed),
        };
        Part { entry: entry.to_string(), priority, bytes, chain, open, assumed }
    }
}

/// Handlers by their usual names (CMSIS: X_Handler, X_IRQHandler) that nothing calls and that no line of the budget names.
fn not_listed(b: &Budget, g: &Graph) -> Vec<String> {
    let listed: BTreeSet<&str> = b.isrs.iter().filter_map(|i| g.find(&i.entry).ok().flatten()).collect();
    let called: BTreeSet<&str> = g.calls.iter().flat_map(|(from, to)| to.iter().filter(move |t| *t != from)).map(String::as_str).collect();
    let name = |t: &str| g.plain.get(t).cloned().unwrap_or_else(|| t.to_string());
    g.nodes.iter().filter(|(t, n)| n.bytes.is_some() && !listed.contains(t.as_str()) && !called.contains(t.as_str()))
        .map(|(t, _)| name(t))
        // The library of ST has HAL_UART_IRQHandler and others, which are called by handlers and are none.
        .filter(|n| (n.ends_with("_Handler") || n.ends_with("_IRQHandler")) && !n.starts_with("HAL_"))
        .collect()
}

/// One sum for the main stack: these handlers on top of each other, the most urgent one first, and the base below them.
fn stacked(m: &Main, name: &str, levels: &[&Part], base: &Part, open: Vec<String>) -> Row {
    let n = levels.len() as u64;
    let frame = if m.fpu == Some(true) { FRAME_FPU } else { FRAME };
    let need = levels.iter().fold(base.bytes, |sum, p| sum + p.bytes + frame);
    let (align, fpu) = (n * ALIGN, if m.fpu.is_none() { n * (FRAME_FPU - FRAME) } else { 0 });
    let frames = format!("with {n} exception frame{} of {frame} B", if n == 1 { "" } else { "s" });
    let limit = bytes(m.limit);
    let more = if open.len() > 1 { format!(" (and {} more reasons)", open.len() - 1) } else { String::new() };
    let (answer, note, found) = if need > m.limit {
        let over = bytes(need - m.limit);
        match open.first() {
            Some(why) => (Answer::Crossed, format!("{over} over already, and the part that is not known can only add: {why}{more}"), format!("at least {} of {limit}", bytes(need))),
            None => (Answer::Crossed, format!("{over} over, {frames}"), format!("{} of {limit}", bytes(need))),
        }
    } else {
        let why = if let Some(why) = open.first() {
            Some(format!("{why}{more}"))
        } else if need + fpu > m.limit {
            Some(format!("the budget does not say whether the code uses the floating-point registers. If it does, each exception frame has {FRAME_FPU} B and not {FRAME} B, and the limit does not hold: write fpu or nofpu on the msp line"))
        } else if need + fpu + align > m.limit {
            Some(format!("the processor can add {ALIGN} B to each exception frame to align the stack, {align} B in all, and that does not fit"))
        } else {
            None
        };
        match why {
            Some(why) => {
                let why = format!("{why}. The part that is known takes {} of {limit}", bytes(need));
                (Answer::NotChecked(why.clone()), why, format!("at least {}", bytes(need)))
            }
            None => (Answer::Held, format!("{} to spare, {frames}", bytes(m.limit - need)), format!("{} of {limit}", bytes(need))),
        }
    };
    let chain: Vec<String> = levels.iter().map(|p| format!("{} ({})", p.chain, p.priority.map_or("priority unknown".into(), |n| format!("priority {n}")))).chain([base.chain.clone()]).collect();
    let assumed: BTreeSet<&String> = levels.iter().copied().chain([base]).flat_map(|p| &p.assumed).collect();
    let entry = levels.iter().copied().chain([base]).map(|p| p.entry.as_str()).filter(|e| !e.is_empty()).collect::<Vec<_>>().join(" on ");
    Row {
        rule: Rule { line: m.line, text: m.text.clone(), task: name.into(), entry, limit: m.limit, plus: n * frame },
        verdict: Verdict { place: vec![], what: format!("stack of {name}"), value: Some(need as f64), found, least: None, most: Some(m.limit as f64), unit: "B".into(), answer },
        note,
        chain: chain.join(", on top of "),
        assumed: assumed.into_iter().cloned().collect(),
    }
}

/// The main stack with its interrupts nested. When a priority is missing, a second row has the most that can nest: the
/// deepest of each known priority, and every interrupt without one. No row when the budget has no `msp` line.
pub fn nested(b: &Budget, g: Option<&Graph>) -> Vec<Row> {
    let Some(m) = &b.main else { return vec![] };
    let empty = |why: Vec<String>| Part { entry: String::new(), priority: None, bytes: 0, chain: "an unknown base".into(), open: why, assumed: vec![] };
    let Some(g) = g else {
        let mut row = stacked(m, "main stack", &[], &empty(vec![]), vec!["there are no .ci files: compile with -fcallgraph-info=su -fstack-usage".into()]);
        (row.chain, row.verdict.value) = (String::new(), None);
        return vec![row];
    };
    let base = match &m.base {
        Some(Base::Entry(f)) => Part::new(g, &b.assume, f, None),
        Some(Base::Bytes(n)) => Part { bytes: *n, chain: format!("a base of {n} B"), ..empty(vec![]) },
        None => empty(vec!["what the main stack holds below the interrupts is not given: write base main on the msp line, or base 0 B when every task has a stack of its own".into()]),
    };
    let mut parts: Vec<Part> = b.isrs.iter().map(|i| Part::new(g, &b.assume, &i.entry, i.priority)).collect();
    // The most urgent first, and in each priority the deepest first.
    parts.sort_by_key(|p| (p.priority.unwrap_or(i16::MAX), std::cmp::Reverse(p.bytes)));
    // Whatever is open in a handler can make it the deepest of its priority, so it counts also when another one is chosen.
    let mut open: Vec<String> = vec![];
    if parts.is_empty() {
        open.push("there is no isr line, so no interrupt is counted".into());
    }
    let unlisted = not_listed(b, g).into_iter().map(|n| format!("{n} is in the call graph and has no isr line, so it is not counted"));
    // A handler or a call can stand in what was left out.
    open.extend(g.notes.first().map(|n| format!("not all of the call graph was read: {}", n.trim_end_matches('.'))));
    for why in parts.iter().flat_map(|p| p.open.iter().cloned()).chain(base.open.iter().cloned()).chain(unlisted) {
        if !open.contains(&why) {
            open.push(why);
        }
    }
    let mut levels: Vec<&Part> = vec![];
    for p in parts.iter().filter(|p| p.priority.is_some()) {
        if levels.last().is_none_or(|l| l.priority != p.priority) {
            levels.push(p);
        }
    }
    let Some(first) = b.isrs.iter().find(|i| i.priority.is_none()) else { return vec![stacked(m, "main stack", &levels, &base, open)] };
    // Two of the same priority never nest, also not in the worst case.
    let all: Vec<&Part> = levels.iter().copied().chain(parts.iter().filter(|p| p.priority.is_none())).collect();
    // Certain is only that each of them can run alone.
    let frame = if m.fpu == Some(true) { FRAME_FPU } else { FRAME };
    let sum = |l: &[&Part]| l.iter().map(|p| p.bytes + frame).sum::<u64>();
    let alone: Vec<&Part> = parts.iter().filter(|p| p.priority.is_none()).take(1).collect();
    if sum(&alone) > sum(&levels) {
        levels = alone;
    }
    let why = format!("priority of {} unknown: worst case has it nested with the others, which is the row \"all nested\"", first.name);
    let mut what_if = stacked(m, "all nested", &all, &base, open.clone());
    if what_if.word() != "PASS" {
        what_if.verdict.found = format!("if all nest, {}", what_if.verdict.found);
    }
    // Nobody knows that they nest, so a limit that does not hold here has not failed.
    if what_if.verdict.answer == Answer::Crossed {
        let over = bytes((what_if.verdict.value.unwrap_or(0.) as u64).saturating_sub(m.limit));
        let more = open.first().map_or(String::new(), |o| format!(". Also not known: {o}"));
        what_if.note = format!("that is {over} over, but the priority of {} is unknown, so it is not certain that they nest: write its priority on the isr line{more}", first.name);
        what_if.verdict.answer = Answer::NotChecked(what_if.note.clone());
    }
    vec![stacked(m, "main stack", &levels, &base, [why].into_iter().chain(open.iter().cloned()).collect()), what_if]
}

/// What the rows of the main stack do not say.
const MAIN_NOTE: &str = "Main stack: added up from the call graph, with the handlers and priorities of the isr lines. Nothing was measured on a running chip.";

/// Where the size of an exception frame is from. Said under the rows when it is counted.
const FRAME_NOTE: &str = "Exception frame: 32 B, or 104 B with floating-point registers, and 4 B more when the processor aligns it. These numbers are from the Armv7-M Architecture Reference Manual, Arm DDI 0403E.b, B1.5.6 and B1.5.7.";

/// Said when no interrupt is known, and a task is held against its limit.
const NO_FRAME: &str = "Interrupts: there is no isr line, so the exception frame that an interrupt puts on the stack of a task is not counted, unless plus has it. On a Cortex-M it is 32 B, or 104 B with floating-point registers, and up to 4 B to align it.";

fn frame_note(b: &Budget) -> Option<&'static str> {
    if b.isrs.is_empty() { (!b.rules.is_empty()).then_some(NO_FRAME) } else { Some(FRAME_NOTE) }
}

/// Worst first: what failed, then what was not checked, then what passed, each in the order of the file.
pub fn check(b: &Budget, g: Option<&Graph>) -> Vec<Row> {
    let mut rows: Vec<Row> = b.rules.iter().map(|r| one(r, g, b)).chain(nested(b, g)).collect();
    rows.sort_by_key(|r| (match r.verdict.answer { Answer::Crossed => 0, Answer::NotChecked(_) => 1, Answer::Held => 2 }, r.rule.line));
    rows
}

/// The same rows when the call graph may not be of the build that is wanted: each is Not checked, with the reason.
pub fn in_doubt(rows: Vec<Row>, why: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = rows.into_iter().map(|r| Row { note: why.to_string(), verdict: crate::gate::not_checked(r.verdict, why), rule: r.rule, chain: String::new(), assumed: vec![] }).collect();
    rows.sort_by_key(|r| r.rule.line);
    rows
}

pub fn report(rows: &[Row]) -> Report {
    Report { title: "Stack budget".into(), verdicts: rows.iter().map(|r| r.verdict.clone()).collect(), ..Report::default() }
}

/// The stack budget of a project, held against the call graph beside its build: None when the project has no such file.
pub fn of_project(root: &Path, elf: &Path) -> Option<Result<Vec<Row>, String>> {
    // A file that is there and cannot be read is an error to show, not "no budget".
    let text = match std::fs::read_to_string(root.join(FILE)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Err(format!("{FILE} cannot be read: {e}"))),
    };
    let g = elf.parent().and_then(|dir| Some((dir, Graph::folder(dir).ok()?)));
    Some(parse(&text).map(|b| {
        let rows = check(&b, g.as_ref().map(|g| &g.1));
        // The same doubt as `kernel-cli stack`: a call graph of an earlier build holds no limit.
        match g.as_ref().and_then(|(dir, g)| crate::cmake_build::fit_of_calls(dir, &g.from, &[root.to_path_buf()]).doubt) {
            Some(why) => in_doubt(rows, &why),
            None => rows,
        }
    }))
}

pub const USAGE: &str = "kernel-cli stack [--ci FOLDER] [--budget FILE] [--json]\n\n  --ci      the folder with the .ci files of the compiler (default: this folder)\n  --budget  the tasks, one on each line (default: stack-budget.txt in this folder):\n              task uart entry uart_loop limit 512 B plus 32 B\n              assume memcpy 80 B\n            and the main stack, where the interrupt with the lower priority number runs on top of the others:\n              isr tick entry SysTick_Handler priority 3\n              msp limit 2 KiB base main nofpu\n            With an isr line one exception frame is added to each task: 32 B, or 104 B with fpu\n            An assume line is for a function that the compiler gave no figure for. When it gave one, the larger number counts\n  --json    the answer as JSON\n\nIn a CMake project with presets every line is Not checked when the call graph may not be of the build that is wanted: a source is newer than the ELF in the build folder or no longer exists, there is no ELF, or the preset is not the one chosen in the Kernel window. Name the build folder of the preset with --ci.\n\nIn every project every line is Not checked when a .ci file is left from an earlier build: its object file beside it was compiled later, or its source is newer than it. Without presets a newer source counts when a different source is not newer than its own .ci file, or when there is a program (an ELF) in the folder of the .ci files, or in the folder of the budget or the current one with the .ci files below it. A source that the compiler was given by a relative name is looked for from the folders above its .ci file.\n\nExit 0 when every task passes, 3 when one fails, 5 when one was not checked, 2 when the input is wrong.";

/// `kernel-cli stack ...`: what to print, what to print on the error line, and the exit code.
pub fn cli(args: &[String]) -> (String, String, i32) {
    match run(args) {
        Ok((out, code)) => (out, String::new(), code),
        Err(e) => (String::new(), e, 2),
    }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let (mut ci, mut budget, mut json) = (PathBuf::from("."), FILE.to_string(), false);
    let mut words = args.iter();
    while let Some(w) = words.next() {
        match w.as_str() {
            "--ci" => ci = words.next().filter(|v| !v.starts_with("--")).ok_or("--ci needs a folder")?.into(),
            "--budget" => budget = words.next().filter(|v| !v.starts_with("--")).cloned().ok_or("--budget needs a file")?,
            "--json" => json = true,
            other => return Err(format!("stack has no {other}\n\n{USAGE}")),
        }
    }
    let text = std::fs::read_to_string(&budget).map_err(|e| format!("the budget {budget} cannot be read: {e}. Give --budget FILE, or write {FILE} in this folder"))?;
    let b = parse(&text).map_err(|e| format!("{budget}:\n{e}"))?;
    let g = Graph::folder(&ci);
    let mut rows = check(&b, g.as_ref().ok());
    let fit = g.as_ref().map(|g| crate::cmake_build::fit_of_calls(&ci, &g.from, &crate::cmake_build::places(&budget))).unwrap_or_default();
    if let Some(why) = &fit.doubt {
        rows = in_doubt(rows, why);
    }
    let rep = report(&rows);
    let (result, code) = (rep.result(), rep.exit_code());
    if json {
        let rows: Vec<Value> = rows.iter().map(|r| json!({"line": r.rule.line, "task": r.rule.task, "entry": r.rule.entry, "answer": r.word(), "found": r.verdict.found, "value": r.verdict.value, "limit": r.rule.limit, "chain": r.chain, "assumed": r.assumed, "note": r.note})).collect();
        let mut all = json!({"ci": ci.display().to_string(), "budget": budget, "result": result, "exit": code, "rows": rows});
        if b.main.is_some() {
            all["main_stack"] = MAIN_NOTE.into();
        }
        if let Some(n) = frame_note(&b) {
            all["exception_frame"] = n.into();
        }
        if let Some(n) = fit.open {
            all["preset"] = n.into();
        }
        return Ok((format!("{all:#}\n"), code));
    }
    let mut out = format!("Stack budget {budget}, call graph in {}\n", ci.display());
    if let Err(e) = &g {
        out += &format!("{e}\n");
    }
    for r in &rows {
        out += &format!("{:<12}{:<14}{}: {}.{}\n", r.word(), r.rule.task, r.verdict.found, capital(r.note.trim_end_matches('.')), r.tail());
    }
    for n in g.iter().flat_map(|g| &g.notes) {
        out += &format!("Call graph: {n}\n");
    }
    if b.main.is_some() {
        out += &format!("{MAIN_NOTE}\n");
    }
    if let Some(n) = frame_note(&b) {
        out += &format!("{n}\n");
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

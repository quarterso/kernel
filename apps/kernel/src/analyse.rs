//! Run a static analyser, or read its saved report, and triage the findings:
//! `kernel-cli analyse (--report FILE | --run cppcheck|clang-tidy PATH...) [-- TOOL-ARG ...] [--triage FILE] [--last FILE] [--add-new] [--json]`
//!
//! The report is cppcheck XML version 2 or clang-tidy text (see `findings.rs` for what is read). With `--run`, the tool is started with an
//! argument list (never a shell string); a tool that is not installed, or that does not run, is Not checked and never a PASS. A report that
//! was cut is Not checked as a whole; the findings that were read are still held.
//!
//! The triage file keeps one line for each finding, in plain text:
//!
//! ```text
//! # state RULE FILE[:LINE] [-- note]
//! open          nullPointer src/motor.c:88
//! false-alarm   unusedVariable src/board.c -- the variable is read by an interrupt, which the tool cannot see
//! fixed         uninitvar src/pid.c:31 -- fixed in the commit that came before
//! ```
//!
//! A line with a number holds for that line only; with no number it holds for every finding of that rule in that file. `false-alarm`
//! needs a reason after `--`. A finding with no line in the file, one marked `open`, and one marked `fixed` that the report still has,
//! FAIL; a finding that is a `false-alarm` with its reason PASSES. A line that matches no finding is told (for `open` and `false-alarm`
//! it is old; `fixed` is the expected end). `--last` is an older report: a finding that it did not have (same rule, file and text, whatever
//! the line) is new. `--add-new` writes an `open` line for each finding that the file does not have yet (the answer is the one from before).
//!
//! Exit 0 every finding is a false alarm with a reason (or there is none, in a whole report), 3 a finding is open, 5 something is not
//! checked, 1 only old triage lines are told, 2 bad input.

use std::collections::BTreeMap;
use std::io::Write;

use serde_json::json;

use crate::field::{self, Line, Out, answer, verdict};
use crate::findings::{self, Finding, Ran, Report};
use crate::walk::{norm, same_path};

pub const USAGE: &str = "kernel-cli analyse (--report FILE | --run cppcheck|clang-tidy|gcc-analyzer PATH...) [--format F] [-- TOOL-ARG ...] [--triage FILE] [--last FILE] [--add-new] [--json]\n\n  --report FILE   a saved report: cppcheck XML version 2, or clang-tidy text\n  --run TOOL      run cppcheck, clang-tidy or gcc-analyzer (also arm-none-eabi-gcc-analyzer; C files) on the PATHs (an argument list, never a shell); the words after a lone -- go to the tool, each one as one argument\n  --triage FILE   one line for each finding: open|false-alarm|fixed RULE FILE[:LINE] [-- reason] (a false alarm needs its reason)\n  --last FILE     the report from before: what is not in it is new\n  --add-new       write an open line for each finding that the triage file does not have\n\nExit 0 all findings are false alarms with a reason, 3 one is open, 5 something is not checked (tool missing, report cut), 1 old triage lines, 2 bad input.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Open,
    FalseAlarm,
    Fixed,
}

pub struct Triage {
    pub line: usize,
    pub state: State,
    pub rule: String,
    pub file: String,
    pub at: Option<usize>,
    pub note: String,
}

pub fn parse_triage(text: &str, name: &str) -> Result<Vec<Triage>, String> {
    if !text.ends_with('\n') {
        return Err(format!("{name}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    let mut out: Vec<Triage> = vec![];
    for (i, l) in text.lines().enumerate() {
        let n = i + 1;
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let words: Vec<&str> = t.split_whitespace().collect();
        let cut = words.iter().position(|w| *w == "--").unwrap_or(words.len());
        let (head, note) = (&words[..cut], words.get(cut + 1..).map(|w| w.join(" ")).unwrap_or_default());
        if head.len() != 3 {
            return Err(format!("{name}: line {n}: write STATE RULE FILE[:LINE] [-- reason], with {} words before the --", head.len()));
        }
        let state = match head[0] {
            "open" => State::Open,
            "false-alarm" => State::FalseAlarm,
            "fixed" => State::Fixed,
            w => return Err(format!("{name}: line {n}: the state {w} is not known: write open, false-alarm or fixed")),
        };
        if state == State::FalseAlarm && note.trim().is_empty() {
            return Err(format!("{name}: line {n}: a false-alarm needs its reason after --"));
        }
        let (file, at) = match head[2].rsplit_once(':') {
            Some((f, l)) if !f.is_empty() && !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()) => (f.to_string(), Some(l.parse::<usize>().map_err(|_| format!("{name}: line {n}: the line number {l} is too large"))?)),
            _ => (head[2].to_string(), None),
        };
        if let Some(p) = out.iter().find(|p| p.rule == head[1] && norm(&p.file) == norm(&file) && p.at == at) {
            return Err(format!("{name}: line {n}: the same finding is in line {} already", p.line));
        }
        out.push(Triage { line: n, state, rule: head[1].to_string(), file, at, note });
    }
    Ok(out)
}

fn matches(t: &Triage, f: &Finding) -> bool {
    t.rule == f.rule && same_path(&t.file, &f.file) && t.at.is_none_or(|a| a == f.line)
}

/// The triage line that holds for a finding: one with its line number first.
fn entry<'a>(tri: &'a [Triage], f: &Finding) -> Option<&'a Triage> {
    tri.iter().find(|t| t.at.is_some() && matches(t, f)).or_else(|| tri.iter().find(|t| matches(t, f)))
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let (own, tool_args) = findings::split_args(args);
    let o = field::opts(own, &["report", "format", "run", "triage", "last"], &["json", "add-new"], USAGE)?;
    let tri_path = o.one("triage")?;
    if o.flag("add-new") && tri_path.is_none() {
        return Err(format!("--add-new needs --triage FILE to write to\n\n{USAGE}"));
    }
    let input = findings::input(&o, tool_args, USAGE)?;
    let tri: Vec<Triage> = match tri_path {
        Some(p) if std::path::Path::new(p).exists() => parse_triage(&field::read_text(p)?, &field::name_of(p))?,
        Some(p) if !o.flag("add-new") => return Err(format!("{p} cannot be read: no such file. Make it with --add-new")),
        _ => vec![],
    };
    let last: Option<Report> = match o.one("last")? {
        Some(p) => {
            let text = field::read_text(p)?;
            Some(findings::parse(&text, None).map_err(|e| format!("{}: {e}", field::name_of(p)))?)
        }
        None => None,
    };
    let json = o.flag("json");
    let rep = match input.ran {
        Ran::Open(why) => {
            let out = Out { title: format!("Static analysis: {}", input.source), head: vec![], facts: vec![], lines: vec![Line::open("Analysis", why)], notes: vec![], differs: false };
            return Ok(field::finish(&out, json));
        }
        Ran::Report(r) => r,
    };
    let mut lines: Vec<Line> = vec![];
    if !rep.complete {
        lines.push(Line::open("Report", rep.why_incomplete.clone()));
    }
    // New against the last report: the same rule, file and text, whatever the line.
    let mut old: BTreeMap<(String, String, String), usize> = BTreeMap::new();
    let last_whole = last.as_ref().is_some_and(|l| l.complete);
    if let Some(l) = &last {
        if l.complete {
            for f in &l.findings {
                *old.entry((f.rule.clone(), norm(&f.file), f.message.clone())).or_insert(0) += 1;
            }
        } else {
            lines.push(Line::open("New findings", format!("the last report is cut off ({}), so what is new is not known", l.why_incomplete)));
        }
    }
    let (mut n_new, mut untriaged, mut n_open, mut n_false, mut n_fixed) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut used = vec![false; tri.len()];
    let mut rows = vec![];
    let mut to_add: Vec<String> = vec![];
    for f in &rep.findings {
        let is_new = last_whole && {
            let k = (f.rule.clone(), norm(&f.file), f.message.clone());
            match old.get_mut(&k) {
                Some(c) if *c > 0 => {
                    *c -= 1;
                    false
                }
                _ => true,
            }
        };
        n_new += usize::from(is_new);
        let e = entry(&tri, f);
        if e.is_some() {
            for (i, x) in tri.iter().enumerate() {
                if matches(x, f) {
                    used[i] = true;
                }
            }
        }
        let (ok, state, note) = match e.map(|t| (t.state, t)) {
            None => {
                untriaged += 1;
                let target = if f.line > 0 { format!("{}:{}", f.file, f.line) } else { f.file.clone() };
                let add = format!("open {} {target}", f.rule);
                if !to_add.contains(&add) {
                    to_add.push(add);
                }
                (false, "untriaged", "not triaged: it has no line in the triage file".to_string())
            }
            Some((State::Open, t)) => {
                n_open += 1;
                (false, "open", format!("open (triage line {})", t.line))
            }
            Some((State::Fixed, t)) => {
                n_fixed += 1;
                (false, "fixed-but-present", format!("marked fixed in triage line {}, and the report still has it", t.line))
            }
            Some((State::FalseAlarm, t)) => {
                n_false += 1;
                (true, "false-alarm", format!("false alarm: {}", t.note))
            }
        };
        let note = if is_new { format!("{note}; new since the last report") } else { note };
        let at = if f.line > 0 { format!("{}:{}", f.file, f.line) } else { f.file.clone() };
        lines.push(Line::new(verdict(&format!("Finding {} at {at}", f.rule), None, f.message.clone(), None, None, "", answer(ok)), note));
        rows.push(json!({"rule": f.rule, "file": f.file, "line": f.line, "message": f.message, "severity": f.severity, "triage": state, "new": is_new}));
    }
    if rep.findings.is_empty() && rep.complete {
        lines.push(Line::new(verdict("Findings", Some(0.0), format!("none in the whole report of {}", rep.tool), None, Some(0.0), "", answer(true)), ""));
    }
    let mut head: Vec<String> = vec![];
    let mut stale = 0usize;
    for (i, t) in tri.iter().enumerate() {
        if !used[i] && t.state != State::Fixed {
            stale += 1;
            let word = if t.state == State::Open { "open" } else { "false-alarm" };
            head.push(format!("Old triage line {}: {word} {} {}{} matches no finding of this report. Mark it fixed, or take it out.", t.line, t.rule, t.file, t.at.map_or(String::new(), |a| format!(":{a}"))));
        }
    }
    if let Some(p) = tri_path.filter(|_| o.flag("add-new")) {
        if to_add.is_empty() {
            head.push(format!("--add-new: every finding has a line in {p} already."));
        } else {
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p).map_err(|e| format!("{p} cannot be written: {e}"))?;
            f.write_all((to_add.join("\n") + "\n").as_bytes()).map_err(|e| format!("{p} cannot be written: {e}"))?;
            head.push(format!("--add-new: {} open lines were added to {p}. Give each a state, with a reason for a false alarm.", to_add.len()));
        }
    }
    let mut facts = vec![
        ("tool".to_string(), rep.tool.clone()),
        ("source".to_string(), input.source.clone()),
        ("findings".to_string(), rep.findings.len().to_string()),
        ("triage".to_string(), format!("{untriaged} untriaged, {n_open} open, {n_false} false alarm, {n_fixed} marked fixed but still reported")),
    ];
    if last_whole {
        facts.push(("new since the last report".into(), n_new.to_string()));
        let gone: usize = old.values().sum();
        facts.push(("in the last report and gone now".into(), gone.to_string()));
    }
    let mut out = Out {
        title: "Static analysis findings and their triage".into(),
        head,
        facts,
        lines,
        notes: vec!["the place of a cppcheck finding is its first location; clang-tidy lines of notes are not findings; a finding is matched to the triage by rule and file, and by line when the triage line has one".into()],
        differs: false,
    };
    Ok(field::finish_told(&mut out, json, vec![("findings", json!(rows))], stale > 0))
}

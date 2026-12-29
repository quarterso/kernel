//! A class for each finding, and a record of each deviation, held against the findings of an analyser (rows 103 and 102).
//!
//! `kernel-cli rule-class --classes FILE (--report FILE | --run TOOL PATH...) [--json]`
//! `kernel-cli deviations --records FILE --classes FILE (--report FILE | --run TOOL PATH...) [--json]`
//!
//! Nothing about a rule set is known here, and no text of one is copied: the person types the table, from the standard they have.
//!
//! The classes file, one line each, `RULE CLASS` with CLASS `mandatory`, `required` or `advisory`. RULE is the rule as the tool writes it
//! (cppcheck `id`, clang-tidy check name). A rule that ends in `*` stands for every rule that starts so; the exact line wins, then the longest
//! star. The same rule twice is refused. A finding whose rule has no class is Not checked.
//!
//! The deviation records, one line each, six fields between `|`: `RULE | WHERE | REASON | SAFETY IMPACT | WHO | DATE`. WHERE is `*`
//! (every file), a file, or `FILE:LINE`. DATE is `YYYY-MM-DD`, a real day. Every field must be written. The same rule and place twice is refused.
//!
//! Held:
//! - a finding of a `mandatory` or `required` rule FAILS, unless a deviation of a `required` rule covers it; a `mandatory` rule cannot be
//!   deviated, so a record for it FAILS, and so do its findings, covered or not;
//! - a finding of an `advisory` rule passes and is counted; a finding with no class is Not checked;
//! - a record for a rule with no class is Not checked (it is not known that the rule may be deviated);
//! - a record that matches no finding is old, and is told (exit 1 when nothing else is wrong).
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked (also a report that was cut), 1 old records only, 2 bad input.

use std::collections::BTreeMap;

use serde_json::json;

use crate::field::{self, Line, Out, answer, verdict};
use crate::findings::{self, Finding, Ran};
use crate::walk::{norm, same_path};

pub const CLASS_USAGE: &str = "kernel-cli rule-class --classes FILE (--report FILE | --run cppcheck|clang-tidy PATH...) [--format F] [-- TOOL-ARG ...] [--json]\n\n  --classes FILE  one line each: RULE mandatory|required|advisory (RULE may end in *)\n  --report FILE   a saved report: cppcheck XML version 2, or clang-tidy text\n  --run TOOL      run cppcheck or clang-tidy on the PATHs (an argument list, never a shell)\n\nA finding of a mandatory or required rule fails; an advisory one is counted; a rule with no class is Not checked.\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub const DEV_USAGE: &str = "kernel-cli deviations --records FILE --classes FILE (--report FILE | --run cppcheck|clang-tidy PATH...) [--format F] [-- TOOL-ARG ...] [--json]\n\n  --records FILE  one line each: RULE | WHERE | REASON | SAFETY IMPACT | WHO | DATE   (WHERE: *, FILE or FILE:LINE; DATE: YYYY-MM-DD)\n  --classes FILE  one line each: RULE mandatory|required|advisory\n\nA mandatory rule cannot be deviated. A finding with no deviation fails if its rule is mandatory or required. A record that matches nothing is told.\nExit 0 all pass, 3 one failed, 5 one not checked, 1 old records only, 2 bad input.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Class {
    Mandatory,
    Required,
    Advisory,
}

impl Class {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Class::Mandatory => "mandatory",
            Class::Required => "required",
            Class::Advisory => "advisory",
        }
    }
}

pub(crate) struct Classes {
    pub(crate) exact: BTreeMap<String, Class>,
    pub(crate) stars: Vec<(String, Class)>,
}

impl Classes {
    pub(crate) fn of(&self, rule: &str) -> Option<Class> {
        if let Some(c) = self.exact.get(rule) {
            return Some(*c);
        }
        self.stars.iter().filter(|(p, _)| rule.starts_with(p.as_str())).max_by_key(|(p, _)| p.len()).map(|(_, c)| *c)
    }
}

pub(crate) fn read_classes(path: &str) -> Result<Classes, String> {
    let name = field::name_of(path);
    let text = field::read_text(path)?;
    if !text.ends_with('\n') {
        return Err(format!("{name}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    let mut c = Classes { exact: BTreeMap::new(), stars: vec![] };
    let mut seen: Vec<(String, usize)> = vec![];
    for (i, l) in text.lines().enumerate() {
        let n = i + 1;
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let w: Vec<&str> = t.split_whitespace().collect();
        if w.len() != 2 {
            return Err(format!("{name}: line {n}: write RULE CLASS, two words, not {}", w.len()));
        }
        let class = match w[1] {
            "mandatory" => Class::Mandatory,
            "required" => Class::Required,
            "advisory" => Class::Advisory,
            x => return Err(format!("{name}: line {n}: the class {x} is not known: write mandatory, required or advisory")),
        };
        if let Some((_, first)) = seen.iter().find(|(r, _)| r == w[0]) {
            return Err(format!("{name}: line {n}: the rule {} is in line {first} already", w[0]));
        }
        seen.push((w[0].to_string(), n));
        match w[0].strip_suffix('*') {
            Some("") => return Err(format!("{name}: line {n}: a rule of only * would hold for every rule: write the start of the name before the *")),
            Some(p) => c.stars.push((p.to_string(), class)),
            None => {
                c.exact.insert(w[0].to_string(), class);
            }
        }
    }
    if seen.is_empty() {
        return Err(format!("{name}: no rule has a class"));
    }
    Ok(c)
}

struct Record {
    line: usize,
    rule: String,
    file: Option<String>,
    at: Option<usize>,
    who: String,
    date: String,
}

fn read_records(path: &str) -> Result<Vec<Record>, String> {
    let name = field::name_of(path);
    let text = field::read_text(path)?;
    if !text.ends_with('\n') {
        return Err(format!("{name}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    let mut out: Vec<Record> = vec![];
    for (i, l) in text.lines().enumerate() {
        let n = i + 1;
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = t.split('|').map(str::trim).collect();
        if f.len() != 6 {
            return Err(format!("{name}: line {n}: write RULE | WHERE | REASON | SAFETY IMPACT | WHO | DATE, six fields between |, not {}", f.len()));
        }
        for (k, what) in ["rule", "where", "reason", "safety impact", "who", "date"].iter().enumerate() {
            if f[k].is_empty() {
                return Err(format!("{name}: line {n}: the {what} is empty: every field of a deviation must be written"));
            }
        }
        if f[0].contains('*') || f[0].contains(char::is_whitespace) {
            return Err(format!("{name}: line {n}: the rule {} must be one rule exactly, with no * and no space", f[0]));
        }
        let date = chrono::NaiveDate::parse_from_str(f[5], "%Y-%m-%d").map_err(|_| format!("{name}: line {n}: the date {} is not a day in the form YYYY-MM-DD", f[5]))?;
        if date.format("%Y-%m-%d").to_string() != f[5] {
            return Err(format!("{name}: line {n}: write the date as YYYY-MM-DD with two digits for month and day, not {}", f[5]));
        }
        let (file, at) = if f[1] == "*" {
            (None, None)
        } else {
            match f[1].rsplit_once(':') {
                Some((p, l)) if !p.is_empty() && !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()) => (Some(p.to_string()), Some(l.parse::<usize>().map_err(|_| format!("{name}: line {n}: the line number {l} is too large"))?)),
                _ => (Some(f[1].to_string()), None),
            }
        };
        if let Some(p) = out.iter().find(|p| p.rule == f[0] && p.file.as_deref().map(norm) == file.as_deref().map(norm) && p.at == at) {
            return Err(format!("{name}: line {n}: the same rule and place are in line {} already", p.line));
        }
        out.push(Record { line: n, rule: f[0].to_string(), file, at, who: f[4].to_string(), date: f[5].to_string() });
    }
    if out.is_empty() {
        return Err(format!("{name}: no deviation is written"));
    }
    Ok(out)
}

fn covers(r: &Record, f: &Finding) -> bool {
    r.rule == f.rule && r.file.as_deref().is_none_or(|p| same_path(p, &f.file)) && r.at.is_none_or(|a| a == f.line)
}

fn list(fs: &[&Finding]) -> String {
    let mut v: Vec<String> = fs.iter().take(5).map(|f| if f.line > 0 { format!("{}:{}", f.file, f.line) } else { f.file.clone() }).collect();
    if fs.len() > 5 {
        v.push(format!("and {} more", fs.len() - 5));
    }
    v.join(", ")
}

pub fn class_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args, false))
}

pub fn deviations_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args, true))
}

fn run(args: &[String], dev: bool) -> Result<(String, i32), String> {
    let usage = if dev { DEV_USAGE } else { CLASS_USAGE };
    let (own, tool_args) = findings::split_args(args);
    let o = field::opts(own, &["report", "format", "run", "classes", "records"], &["json"], usage)?;
    if !dev && o.one("records")?.is_some() {
        return Err(format!("rule-class has no --records: that is for deviations\n\n{usage}"));
    }
    let classes = read_classes(o.need("classes", usage)?)?;
    let records = if dev { read_records(o.need("records", usage)?)? } else { vec![] };
    let input = findings::input(&o, tool_args, usage)?;
    let json = o.flag("json");
    let rep = match input.ran {
        Ran::Open(why) => {
            let out = Out { title: format!("Rule classes of the findings: {}", input.source), head: vec![], facts: vec![], lines: vec![Line::open("Analysis", why)], notes: vec![], differs: false };
            return Ok(field::finish(&out, json));
        }
        Ran::Report(r) => r,
    };
    let mut lines: Vec<Line> = vec![];
    if !rep.complete {
        lines.push(Line::open("Report", rep.why_incomplete.clone()));
    }
    let mut used = vec![false; records.len()];
    // Records first: a mandatory rule cannot be deviated, and a rule with no class is not known to allow it.
    for r in &records {
        let what = format!("Deviation in line {} ({} at {})", r.line, r.rule, r.file.as_deref().map_or("every file".to_string(), |p| format!("{p}{}", r.at.map_or(String::new(), |a| format!(":{a}")))));
        match classes.of(&r.rule) {
            Some(Class::Mandatory) => lines.push(Line::new(verdict(&what, None, format!("by {} on {}", r.who, r.date), None, None, "", answer(false)), "a mandatory rule cannot be deviated")),
            None => lines.push(Line::open(&what, format!("the rule {} has no class in the classes file, so it is not known that it may be deviated", r.rule))),
            Some(_) => {}
        }
    }
    // Findings, by rule.
    let mut order: Vec<&str> = vec![];
    for f in &rep.findings {
        if !order.contains(&f.rule.as_str()) {
            order.push(f.rule.as_str());
        }
    }
    let (mut n_man, mut n_req, mut n_adv, mut n_none, mut n_dev) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut rows = vec![];
    for rule in order {
        let fs: Vec<&Finding> = rep.findings.iter().filter(|f| f.rule == rule).collect();
        let class = classes.of(rule);
        let mut covered: Vec<&Finding> = vec![];
        let mut bare: Vec<&Finding> = vec![];
        for f in fs.iter().copied() {
            let hits: Vec<usize> = records.iter().enumerate().filter(|(_, r)| covers(r, f)).map(|(i, _)| i).collect();
            for i in &hits {
                used[*i] = true;
            }
            if hits.is_empty() { bare.push(f) } else { covered.push(f) }
        }
        let what = match class {
            Some(c) => format!("Rule {rule} ({})", c.word()),
            None => format!("Rule {rule} (no class)"),
        };
        let found = format!("{} finding{}: {}", fs.len(), if fs.len() == 1 { "" } else { "s" }, list(&fs));
        let cover_text = if dev && !covered.is_empty() {
            let who: Vec<String> = covered.iter().flat_map(|f| records.iter().filter(move |r| covers(r, f)).map(|r| format!("line {} by {} on {}", r.line, r.who, r.date))).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
            format!("{} covered by a deviation ({})", covered.len(), who.join("; "))
        } else {
            String::new()
        };
        let line = match class {
            Some(Class::Mandatory) => {
                n_man += fs.len();
                let note = if covered.is_empty() { "a mandatory rule has no finding allowed".to_string() } else { "a mandatory rule has no finding allowed, and it cannot be deviated".to_string() };
                Line::new(verdict(&what, Some(fs.len() as f64), found, None, Some(0.0), "", answer(false)), note)
            }
            Some(Class::Required) => {
                n_req += fs.len();
                n_dev += covered.len();
                if !dev || !bare.is_empty() {
                    let note = if dev { format!("{} with no deviation: {}{}", bare.len(), list(&bare), if cover_text.is_empty() { String::new() } else { format!("; {cover_text}") }) } else { "a required rule has no finding allowed".to_string() };
                    Line::new(verdict(&what, Some(fs.len() as f64), found, None, Some(0.0), "", answer(false)), note)
                } else {
                    Line::new(verdict(&what, Some(fs.len() as f64), found, None, None, "", answer(true)), cover_text)
                }
            }
            Some(Class::Advisory) => {
                n_adv += fs.len();
                Line::new(verdict(&what, Some(fs.len() as f64), found, None, None, "", answer(true)), "advisory: counted, not a failure")
            }
            None => {
                n_none += fs.len();
                Line::open(&what, format!("no class is typed for the rule {rule}; {found}"))
            }
        };
        rows.push(json!({"rule": rule, "class": class.map(Class::word), "findings": fs.len(), "covered": covered.len()}));
        lines.push(line);
    }
    if rep.findings.is_empty() && rep.complete {
        lines.push(Line::new(verdict("Findings", Some(0.0), format!("none in the whole report of {}", rep.tool), None, Some(0.0), "", answer(true)), ""));
    }
    let mut head: Vec<String> = vec![];
    let mut old = 0usize;
    for (i, r) in records.iter().enumerate() {
        if !used[i] {
            old += 1;
            head.push(format!("Old deviation, line {}: {} {} matches no finding of this report. Take it out, or check the rule and place.", r.line, r.rule, r.file.as_deref().map_or("(every file)".to_string(), |p| format!("{p}{}", r.at.map_or(String::new(), |a| format!(":{a}"))))));
        }
    }
    let mut facts = vec![
        ("tool".to_string(), rep.tool.clone()),
        ("source".to_string(), input.source.clone()),
        ("findings".to_string(), rep.findings.len().to_string()),
        ("by class".to_string(), format!("{n_man} mandatory, {n_req} required, {n_adv} advisory, {n_none} with no class")),
    ];
    if dev {
        facts.push(("deviations".to_string(), format!("{} written, {n_dev} findings covered, {old} old", records.len())));
    }
    let mut out = Out {
        title: if dev { "Deviations held against the findings".into() } else { "Findings by rule class".into() },
        head,
        facts,
        lines,
        notes: vec!["the classes and the deviations are the ones typed; a rule table is not built in".into()],
        differs: false,
    };
    Ok(field::finish_told(&mut out, json, vec![("rules", json!(rows))], old > 0))
}

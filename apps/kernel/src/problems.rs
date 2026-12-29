//! Problem reports, change control and trends: `kernel-cli problems PROBLEMS.csv`. The record is a CSV in the repository:
//!
//! ```text
//! id,opened,severity,component,summary,closed,fix_commit,change,verified_by
//! P-1,2026-09-02,major,uart,Bytes lost at full rate,2026-09-10,1a2b3c4,PR 12,AM
//! P-2,2026-10-05,critical,pump,Runs on after stop,,,,
//! ```
//!
//! `--add` writes a new report, `--close ID` closes one (it needs the commit that fixes it, the change request or pull
//! request, and who verified it), `--reopen ID` opens it again. A field holds no comma, quote or line break.
//!
//! Checks: a closed report has its fix commit, change and verifier, and the commit is in the repository (read through git);
//! it is not closed before it was opened; `--max-open critical=7,major=30` gives the days a report of a severity may stay
//! open. Trends: opened, closed and still open for each month, and the components with the most reports.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::collections::BTreeMap;
use std::path::Path;

use chrono::{Datelike, NaiveDate};

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli problems FILE [--today DATE] [--max-open SEVERITY=DAYS,...] [--repo DIR] [--json]\nkernel-cli problems FILE --add --id ID --opened DATE --severity critical|major|minor --component NAME --summary TEXT\nkernel-cli problems FILE --close ID --closed DATE --fix-commit HASH --change TEXT --verified-by NAME\nkernel-cli problems FILE --reopen ID\n\nDates are 2026-09-02. --repo is where the fix commits are (default: the folder of FILE).\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

const HEAD: &str = "id,opened,severity,component,summary,closed,fix_commit,change,verified_by";
const SEVERITY: [&str; 3] = ["critical", "major", "minor"];

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

#[derive(Clone)]
struct Problem {
    id: String,
    opened: NaiveDate,
    severity: String,
    component: String,
    summary: String,
    closed: Option<NaiveDate>,
    fix: String,
    change: String,
    verified: String,
}

fn date(s: &str, what: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| format!("{what}: \"{s}\" is not a date like 2026-09-02"))
}

fn cell<'a>(s: &'a str, what: &str) -> Result<&'a str, String> {
    let s = s.trim();
    // A line that begins with # is a comment, so an id that does would be gone on the next read.
    if what == "--id" && s.starts_with('#') {
        return Err("--id may not begin with #: the line would be read as a comment".into());
    }
    if s.is_empty() || s.contains([',', '"', '\n', '\r']) {
        Err(format!("{what} is empty or holds a comma, quote or line break"))
    } else {
        Ok(s)
    }
}

fn read(path: &str) -> Result<Vec<Problem>, String> {
    let name = field::name_of(path);
    let text = field::read_text(path)?;
    // A new record may have its heading and no report yet.
    if text.trim_end() == HEAD && text.ends_with('\n') {
        return Ok(vec![]);
    }
    let t = field::table(&text, &name)?;
    if t.head.join(",").to_lowercase() != HEAD {
        return Err(format!("{name}: the heading must be {HEAD}"));
    }
    let mut out: Vec<Problem> = vec![];
    for (n, c) in &t.rows {
        let at = format!("{name}: line {n}");
        if c[0].is_empty() || out.iter().any(|p| p.id == c[0]) {
            return Err(format!("{at}: the id is empty or used twice"));
        }
        if !SEVERITY.contains(&c[2].as_str()) {
            return Err(format!("{at}: the severity is critical, major or minor, not \"{}\"", c[2]));
        }
        out.push(Problem {
            id: c[0].clone(),
            opened: date(&c[1], &format!("{at}: opened"))?,
            severity: c[2].clone(),
            component: c[3].clone(),
            summary: c[4].clone(),
            closed: (!c[5].is_empty()).then(|| date(&c[5], &format!("{at}: closed"))).transpose()?,
            fix: c[6].clone(),
            change: c[7].clone(),
            verified: c[8].clone(),
        });
    }
    Ok(out)
}

fn write(path: &str, all: &[Problem]) -> Result<(), String> {
    let mut t = format!("{HEAD}\n");
    for p in all {
        t += &format!("{},{},{},{},{},{},{},{},{}\n", p.id, p.opened, p.severity, p.component, p.summary, p.closed.map_or_else(String::new, |d| d.to_string()), p.fix, p.change, p.verified);
    }
    // Beside the file and then over it, so a cut write does not lose the record. The new file must not be there: a
    // planted link of that name would send the write elsewhere.
    let tmp = format!("{path}.new-{}", std::process::id());
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|e| format!("{tmp} cannot be made: {e}"))?;
    std::io::Write::write_all(&mut f, t.as_bytes()).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| format!("{path} cannot be written: {e}"))
}

/// Comment lines would be lost on a rewrite, so such a file is not rewritten.
fn no_comments(path: &str) -> Result<(), String> {
    if field::read_text(path)?.lines().any(|l| l.trim_start().starts_with('#')) {
        return Err(format!("{path} has comment lines, which a rewrite would lose: edit it by hand"));
    }
    Ok(())
}

fn commit_there(repo: &Path, hash: &str) -> Result<bool, String> {
    if hash.len() < 7 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(false);
    }
    let git = quarter_engine::git::reads(repo);
    git.text(&["rev-parse", "--git-dir"]).map_err(|e| e.lines().next().unwrap_or("git did not answer").to_string())?;
    Ok(git.text(&["cat-file", "-t", hash]).is_ok_and(|t| t.trim() == "commit"))
}

fn month(d: NaiveDate) -> (i32, u32) {
    (d.year(), d.month())
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["today", "max-open", "repo", "id", "opened", "severity", "component", "summary", "close", "closed", "fix-commit", "change", "verified-by", "reopen"], &["json", "add"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let need = |n: &str| -> Result<String, String> { Ok(cell(o.need(n, USAGE)?, &format!("--{n}"))?.to_string()) };
    let repo = o.one("repo")?.map_or_else(|| Path::new(file).parent().filter(|p| !p.as_os_str().is_empty()).map_or_else(|| ".".into(), Path::to_path_buf), Into::into);
    let exists = Path::new(file).exists();
    if o.flag("add") {
        let severity = need("severity")?;
        if !SEVERITY.contains(&severity.as_str()) {
            return Err("--severity is critical, major or minor".into());
        }
        let mut all = if exists {
            no_comments(file)?;
            read(file)?
        } else {
            vec![]
        };
        let id = need("id")?;
        if all.iter().any(|p| p.id == id) {
            return Err(format!("{id} is already in the record"));
        }
        all.push(Problem { id: id.clone(), opened: date(&need("opened")?, "--opened")?, severity, component: need("component")?, summary: need("summary")?, closed: None, fix: String::new(), change: String::new(), verified: String::new() });
        write(file, &all)?;
        return Ok((format!("{id} added to {}\n", field::name_of(file)), 0));
    }
    let mut all = read(file)?;
    if let Some(id) = o.one("close")? {
        no_comments(file)?;
        let closed = date(&need("closed")?, "--closed")?;
        let (fix, change, verified) = (need("fix-commit")?, need("change")?, need("verified-by")?);
        if !commit_there(&repo, &fix)? {
            return Err(format!("--fix-commit {fix} is not a commit of the repository in {} (give at least 7 characters): nothing was closed", repo.display()));
        }
        let p = all.iter_mut().find(|p| p.id == id).ok_or_else(|| format!("{id} is not in the record"))?;
        if p.closed.is_some() {
            return Err(format!("{id} is closed already"));
        }
        if closed < p.opened {
            return Err(format!("--closed {closed} is before {id} was opened ({})", p.opened));
        }
        (p.closed, p.fix, p.change, p.verified) = (Some(closed), fix, change, verified);
        write(file, &all)?;
        return Ok((format!("{id} closed\n"), 0));
    }
    if let Some(id) = o.one("reopen")? {
        no_comments(file)?;
        let p = all.iter_mut().find(|p| p.id == id).ok_or_else(|| format!("{id} is not in the record"))?;
        if p.closed.is_none() {
            return Err(format!("{id} is not closed"));
        }
        (p.closed, p.fix, p.change, p.verified) = (None, String::new(), String::new(), String::new());
        write(file, &all)?;
        return Ok((format!("{id} opened again\n"), 0));
    }
    let today = match o.one("today")? {
        Some(d) => date(d, "--today")?,
        None => date(&chrono::Utc::now().format("%Y-%m-%d").to_string(), "today")?,
    };
    let mut limits = BTreeMap::new();
    for part in o.one("max-open")?.map(|v| v.split(',').collect::<Vec<_>>()).unwrap_or_default() {
        let (s, d) = part.split_once('=').filter(|(s, _)| SEVERITY.contains(s)).ok_or_else(|| format!("--max-open: \"{part}\" is not like critical=7"))?;
        limits.insert(s.to_string(), d.parse::<i64>().map_err(|_| format!("--max-open: \"{d}\" is not a number of days"))?);
    }
    let mut lines = vec![];
    for p in &all {
        let what = format!("{} {} {}: {}", p.id, p.severity, p.component, p.summary);
        if let Some(closed) = p.closed {
            let mut missing: Vec<String> = [("fix commit", &p.fix), ("change", &p.change), ("verifier", &p.verified)].iter().filter(|x| x.1.is_empty()).map(|x| format!("no {}", x.0)).collect();
            if closed < p.opened {
                missing.push("closed before it was opened".into());
            }
            if closed > today {
                missing.push(format!("the day it was closed is after today {today}"));
            }
            let there = if p.fix.is_empty() { Ok(true) } else { commit_there(&repo, &p.fix) };
            let found = format!("closed {closed} after {} days", (closed - p.opened).num_days());
            match there {
                Err(why) if missing.is_empty() => lines.push(Line::open(&what, format!("{found}; the fix commit cannot be looked up: {why}"))),
                there => {
                    if matches!(there, Ok(false)) {
                        missing.push(format!("the commit {} is not in the repository", p.fix));
                    }
                    lines.push(Line::new(verdict(&what, None, found, None, None, "", answer(missing.is_empty())), missing.join(", ")));
                }
            }
        } else {
            let days = (today - p.opened).num_days();
            if days < 0 {
                return Err(format!("{}: opened {} is after today {today}", p.id, p.opened));
            }
            let found = format!("open {days} days");
            match limits.get(&p.severity) {
                Some(&max) => lines.push(Line::new(verdict(&what, Some(days as f64), found, None, Some(max as f64), "days", answer(days <= max)), if days > max { format!("may be open {max} days") } else { String::new() })),
                None => lines.push(Line::open(&what, format!("{found}, and --max-open gives no limit for {}", p.severity))),
            }
        }
    }
    let open = all.iter().filter(|p| p.closed.is_none()).count();
    let mut facts = vec![("reports".to_string(), format!("{} ({open} open, {} closed)", all.len(), all.len() - open))];
    if let Some(first) = all.iter().map(|p| p.opened).min() {
        let last = all.iter().flat_map(|p| [Some(p.opened), p.closed]).flatten().max().unwrap_or(today).max(today);
        let (mut y, mut m) = month(first);
        let mut months = vec![];
        while (y, m) <= month(last) && months.len() < 1200 {
            let opened = all.iter().filter(|p| month(p.opened) == (y, m)).count();
            let closed = all.iter().filter(|p| p.closed.is_some_and(|d| month(d) == (y, m))).count();
            let still = all.iter().filter(|p| month(p.opened) <= (y, m) && p.closed.is_none_or(|d| month(d) > (y, m))).count();
            months.push((format!("{y}-{m:02}"), format!("{opened} opened, {closed} closed, {still} open at the end")));
            (y, m) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
        }
        let skip = months.len().saturating_sub(12);
        facts.extend(months.into_iter().skip(skip));
    }
    let mut by = BTreeMap::<&str, (usize, usize)>::new();
    for p in &all {
        let e = by.entry(&p.component).or_default();
        e.0 += 1;
        e.1 += usize::from(p.closed.is_none());
    }
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(b.0)));
    for (c, (n, o)) in by.iter().take(10) {
        facts.push((format!("component {c}"), format!("{n} reports, {o} open")));
    }
    let closed: Vec<i64> = all.iter().filter_map(|p| p.closed.map(|d| (d - p.opened).num_days())).collect();
    if !closed.is_empty() {
        facts.push(("mean days to close".into(), field::short(closed.iter().sum::<i64>() as f64 / closed.len() as f64)));
    }
    if lines.is_empty() {
        lines.push(Line::open("Problem reports", "the record holds none"));
    }
    let out = Out { title: format!("Problem reports {}", field::name_of(file)), head: vec![format!("As of {today}.")], facts, lines, notes: vec!["the record is what was written down".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

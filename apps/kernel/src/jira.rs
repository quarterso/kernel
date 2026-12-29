//! A task picked from a Jira ticket (row 110): `kernel-cli jira EXPORT.csv [--issue KEY] [--out TASK.md]`. It reads the
//! CSV that Jira's own Export writes. Nothing connects to Jira, and no token is asked for.
//!
//! Jira writes one column for each label, component and comment, all under the same heading. A heading that can have only
//! one value and is there twice is refused. A ticket with a resolution is finished: it is listed only with `--all`.

use std::path::Path;

use serde_json::{Value, json};

use crate::field;
use crate::sheet;

pub const USAGE: &str = "kernel-cli jira EXPORT.csv [--issue KEY] [--all] [--out TASK.md] [--json]\n\n  EXPORT.csv  the file that Jira's Export (CSV) writes\n  --issue     print this ticket as a task to work on, or to give to an agent\n  --all       list finished tickets too\n  --out       with --issue: write the task into a new file. A file that is there is never written over\n\nExit 0 read, 2 bad input or no such ticket.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

struct Ticket {
    key: String,
    summary: String,
    kind: String,
    status: String,
    priority: String,
    resolution: String,
    description: String,
    labels: Vec<String>,
    components: Vec<String>,
    comments: Vec<String>,
}

/// Text of a ticket as it can be shown: no control characters, which a terminal would act on.
fn clean(s: &str) -> String {
    s.replace("\r\n", "\n").chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect::<String>().trim().to_string()
}

fn one_line(s: &str) -> String {
    clean(s).replace(['\n', '\t'], " ")
}

fn read(text: &str, name: &str) -> Result<Vec<Ticket>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.trim_start().starts_with('<') {
        return Err(format!("{name} is not a CSV file. In Jira, export the tickets as CSV"));
    }
    if !text.ends_with('\n') {
        return Err(format!("{name}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    if !text.matches('"').count().is_multiple_of(2) {
        return Err(format!("{name}: a quote is not closed. The file may be cut off"));
    }
    let mut r = csv::ReaderBuilder::new().has_headers(true).from_reader(text.as_bytes());
    let head: Vec<String> = r.headers().map_err(|e| format!("{name}: {e}"))?.iter().map(|h| h.trim().to_lowercase()).collect();
    let many = |names: &[&str]| -> Vec<usize> { (0..head.len()).filter(|i| names.iter().any(|n| *n == head[*i])).collect() };
    let single = |names: &[&str]| -> Result<Option<usize>, String> {
        match many(names).as_slice() {
            [] => Ok(None),
            [i] => Ok(Some(*i)),
            _ => Err(format!("{name}: the column {} is there twice", names[0])),
        }
    };
    let key = single(&["issue key", "key"])?.ok_or_else(|| format!("{name}: there is no column \"Issue key\". Is this an export of Jira in English?"))?;
    let summary = single(&["summary"])?.ok_or_else(|| format!("{name}: there is no column \"Summary\""))?;
    let (kind, status) = (single(&["issue type"])?, single(&["status"])?);
    let (priority, resolution) = (single(&["priority"])?, single(&["resolution"])?);
    let description = single(&["description"])?;
    let (labels, components, comments) = (many(&["labels"]), many(&["component/s", "components"]), many(&["comment", "comments"]));
    let mut out: Vec<Ticket> = vec![];
    for rec in r.records() {
        // A row with more or fewer cells than the heading is an error here, never read in part.
        let rec = rec.map_err(|e| format!("{name}: {e}"))?;
        let at = |i: Option<usize>| i.and_then(|i| rec.get(i)).unwrap_or("");
        let all = |cols: &[usize]| cols.iter().filter_map(|i| rec.get(*i)).map(clean).filter(|v| !v.is_empty()).collect::<Vec<_>>();
        let t = Ticket {
            key: one_line(at(Some(key))),
            summary: one_line(at(Some(summary))),
            kind: one_line(at(kind)),
            status: one_line(at(status)),
            priority: one_line(at(priority)),
            resolution: one_line(at(resolution)),
            description: clean(at(description)),
            labels: all(&labels),
            components: all(&components),
            comments: all(&comments),
        };
        if t.key.is_empty() {
            return Err(format!("{name}: ticket {} of the file has no key", out.len() + 1));
        }
        if out.iter().any(|x| x.key.eq_ignore_ascii_case(&t.key)) {
            return Err(format!("{name}: the ticket {} is there twice", t.key));
        }
        out.push(t);
    }
    if out.is_empty() {
        return Err(format!("{name}: a heading and no tickets"));
    }
    Ok(out)
}

fn task(t: &Ticket) -> String {
    let mut out = format!("# {}: {}\n\n", t.key, t.summary);
    let facts: Vec<String> = [("Type", &t.kind), ("Priority", &t.priority), ("Status", &t.status)].iter().filter(|(_, v)| !v.is_empty()).map(|(n, v)| format!("{n}: {v}")).collect();
    if !facts.is_empty() {
        out += &format!("{}\n", facts.join(", "));
    }
    if !t.labels.is_empty() {
        out += &format!("Labels: {}\n", t.labels.join(", "));
    }
    if !t.components.is_empty() {
        out += &format!("Components: {}\n", t.components.join(", "));
    }
    if !t.resolution.is_empty() {
        out += &format!("This ticket has the resolution {}. Check that there is still something to do.\n", t.resolution);
    }
    let description = if t.description.is_empty() { "The ticket has no description." } else { t.description.as_str() };
    out += &format!("\n## Description\n\n{description}\n");
    if !t.comments.is_empty() {
        out += "\n## Comments\n";
        for c in &t.comments {
            out += &format!("\n{c}\n");
        }
    }
    out
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["issue", "out"], &["all", "json"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let name = field::name_of(path);
    let tickets = read(&field::read_text(path)?, &name)?;
    if let Some(want) = o.one("issue")? {
        let t = tickets.iter().find(|t| t.key.eq_ignore_ascii_case(want)).ok_or_else(|| format!("{name} has no ticket {want}"))?;
        let mut head = String::new();
        if let Some(out) = o.one("out")? {
            sheet::write_new(Path::new(out), task(t).as_bytes())?;
            head = format!("The task is in {out}.\n");
        }
        if o.flag("json") {
            let v = json!({"key": t.key, "summary": t.summary, "type": t.kind, "status": t.status, "priority": t.priority, "resolution": t.resolution, "description": t.description, "labels": t.labels, "components": t.components, "comments": t.comments});
            return Ok((format!("{v:#}\n"), 0));
        }
        return Ok((if head.is_empty() { task(t) } else { head }, 0));
    }
    if o.one("out")?.is_some() {
        return Err(format!("--out goes with --issue\n\n{USAGE}"));
    }
    let shown: Vec<&Ticket> = tickets.iter().filter(|t| o.flag("all") || t.resolution.is_empty()).collect();
    if o.flag("json") {
        let list: Vec<Value> = shown.iter().map(|t| json!({"key": t.key, "summary": t.summary, "status": t.status, "priority": t.priority, "resolution": t.resolution})).collect();
        let v = json!({"tickets": list, "in_export": tickets.len()});
        return Ok((format!("{v:#}\n"), 0));
    }
    let mut out = format!("{} of {} tickets in {name}{}\n", shown.len(), tickets.len(), if o.flag("all") { "" } else { " have no resolution" });
    for t in shown {
        out += &format!("{}\t{}\t{}\t{}\n", t.key, t.status, t.priority, t.summary);
    }
    out += "Give --issue KEY to take one as the task.\n";
    Ok((out, 0))
}

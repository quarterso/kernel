//! Triage of field reports: `kernel-cli field-triage REPORTS [--format csv|jsonl] [--fail-above N] [--top N] [--json]`.
//!
//! The file holds one report of a device on each row: which device, which firmware version, when, which fault (a fault code, or
//! the address where it crashed) and some text. A CSV needs a heading; a JSON lines file is one object on each line. The names that
//! are read (any letter case): device (`device`, `device_id`, `serial`), version (`version`, `firmware`, `firmware_version`, `fw`),
//! time (`time`, `timestamp`, `ts`), fault (`fault`, `fault_code`, `code`, `crash_address`, `address`, `pc`) and the text, which may
//! be left out (`text`, `message`, `msg`). A name that two columns could be is refused. A number in JSON is read as its digits.
//!
//! A time is ISO 8601: `2026-12-01T10:30:00Z` or with an offset (`+02:00`), or with no zone (`2026-12-01 10:30:00`, `T` or a space). All
//! times must be one kind: with a zone, or none (then they are compared as they stand). No other form is read, and a number is never taken
//! for a time (seconds or milliseconds would be a guess).
//!
//! The same fault is the same fault text with the letter case and leading zeros ignored; an address `0x08001ABC` and `0x8001abc` are one.
//! A fault is told with: devices touched, reports, versions, first and last seen (time and version), the version it is new in, and the
//! text of its earliest report. They are ordered by devices touched, then by reports, then by name. "New in" is the lowest version that
//! has the fault; when that is also the lowest version of the whole file it is told as "since the oldest version in the file", which says
//! nothing about when it began. Versions are compared as numbers when every one is `1.2.3` (a leading `v` is allowed), else as text.
//!
//! A row that cannot be read (wrong cell count, a time that is not ISO, an empty device, version or fault, text in a JSON line that is not
//! an object, the same row twice) is told with its line and counted, never dropped quietly: it makes the answer Not checked. The file must end
//! with a line end, or it may be cut off.
//!
//! `--fail-above N`: a fault that touches more than N devices FAILS (exactly N passes). Exit 0 read whole (and within the limit), 3 over the
//! limit, 5 a row could not be read, 2 bad input.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli field-triage REPORTS.csv|REPORTS.jsonl [--format csv|jsonl] [--fail-above N] [--top N] [--json]\n\n  REPORTS      one row for each report: device, firmware version, time (ISO 8601), fault code or crash address, text\n  --format     csv (needs a heading) or jsonl (one object on each line); found out from .csv, .jsonl, .ndjson when left out\n  --fail-above a fault that touches more than N devices fails\n  --top        how many faults to print (20); --json has all\n\nExit 0 read whole, 3 over the limit, 5 a row could not be read, 2 bad input.";

const DEVICE: [&str; 4] = ["device", "device_id", "deviceid", "serial"];
const VERSION: [&str; 5] = ["version", "firmware", "firmware_version", "fw", "fw_version"];
const TIME: [&str; 3] = ["time", "timestamp", "ts"];
const FAULT: [&str; 7] = ["fault", "fault_code", "faultcode", "code", "crash_address", "address", "pc"];
const TEXT: [&str; 4] = ["text", "message", "msg", "log"];

struct Row {
    line: usize,
    device: String,
    version: String,
    time: String,
    key: (i64, u32),
    zoned: bool,
    fault: String,
    norm: String,
    text: String,
}

fn parse_time(s: &str) -> Result<((i64, u32), bool), String> {
    use chrono::{DateTime, NaiveDateTime};
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Ok(((t.timestamp(), t.timestamp_subsec_nanos()), true));
    }
    for f in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"] {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, f) {
            let u = t.and_utc();
            return Ok(((u.timestamp(), u.timestamp_subsec_nanos()), false));
        }
    }
    Err(format!("the time \"{s}\" is not ISO 8601 (2026-12-01T10:30:00Z, or with +02:00, or with no zone)"))
}

fn norm_fault(s: &str) -> Result<(String, String), String> {
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        let v = u128::from_str_radix(h, 16).map_err(|_| format!("the fault \"{s}\" starts with 0x and is not a hex number that fits 128 bits"))?;
        let n = format!("0x{v:x}");
        return Ok((n.clone(), n));
    }
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        let t = s.trim_start_matches('0');
        let n = if t.is_empty() { "0".to_string() } else { t.to_string() };
        return Ok((n.clone(), n));
    }
    Ok((s.to_string(), s.to_lowercase()))
}

fn make_row(line: usize, device: &str, version: &str, time: &str, fault: &str, text: &str) -> Result<Row, String> {
    let (device, version, time, fault, text) = (device.trim(), version.trim(), time.trim(), fault.trim(), text.trim());
    for (v, what) in [(device, "device"), (version, "version"), (time, "time"), (fault, "fault")] {
        if v.is_empty() {
            return Err(format!("the {what} is empty"));
        }
    }
    let (key, zoned) = parse_time(time)?;
    let (shown, norm) = norm_fault(fault)?;
    Ok(Row { line, device: device.into(), version: version.into(), time: time.into(), key, zoned, fault: shown, norm, text: text.into() })
}

fn pick(names: &[String], aliases: &[&str], what: &str, need: bool, file: &str) -> Result<Option<usize>, String> {
    let hits: Vec<usize> = (0..names.len()).filter(|i| aliases.contains(&names[*i].as_str())).collect();
    match hits.as_slice() {
        [one] => Ok(Some(*one)),
        [] if !need => Ok(None),
        [] => Err(format!("{file}: no column for the {what}. Name one of {}. The columns are: {}", aliases.join(", "), names.join(", "))),
        _ => Err(format!("{file}: more than one column could be the {what} ({}). Leave one of them out", hits.iter().map(|i| names[*i].as_str()).collect::<Vec<_>>().join(", "))),
    }
}

fn read_csv(text: &str, file: &str) -> Result<(Vec<Row>, Vec<(usize, String)>, usize), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rdr = csv::ReaderBuilder::new().has_headers(true).flexible(true).from_reader(text.as_bytes());
    let head: Vec<String> = rdr.headers().map_err(|e| format!("{file}: the heading cannot be read: {e}"))?.iter().map(|h| h.trim().to_lowercase()).collect();
    if head.is_empty() || head.iter().all(String::is_empty) {
        return Err(format!("{file}: no heading"));
    }
    let (d, v, t, f) = (pick(&head, &DEVICE, "device", true, file)?, pick(&head, &VERSION, "firmware version", true, file)?, pick(&head, &TIME, "time", true, file)?, pick(&head, &FAULT, "fault code or crash address", true, file)?);
    let x = pick(&head, &TEXT, "text", false, file)?;
    let (d, v, t, f) = (d.unwrap_or(0), v.unwrap_or(0), t.unwrap_or(0), f.unwrap_or(0));
    let (mut rows, mut bad, mut total) = (vec![], vec![], 0usize);
    for rec in rdr.records() {
        total += 1;
        match rec {
            Err(e) => bad.push((e.position().map_or(0, |p| p.line() as usize), format!("{e}"))),
            Ok(r) => {
                let line = r.position().map_or(0, |p| p.line() as usize);
                if r.len() != head.len() {
                    bad.push((line, format!("{} cells, the heading has {}", r.len(), head.len())));
                    continue;
                }
                match make_row(line, &r[d], &r[v], &r[t], &r[f], x.map_or("", |i| &r[i])) {
                    Ok(row) => rows.push(row),
                    Err(e) => bad.push((line, e)),
                }
            }
        }
    }
    Ok((rows, bad, total))
}

fn json_cell(o: &serde_json::Map<String, Value>, aliases: &[&str], what: &str, need: bool) -> Result<String, String> {
    let hits: Vec<(&String, &Value)> = o.iter().filter(|(k, _)| aliases.contains(&k.to_lowercase().as_str())).collect();
    match hits.as_slice() {
        [] if !need => Ok(String::new()),
        [] => Err(format!("there is no {what} (one of {})", aliases.join(", "))),
        [(_, v)] => match v {
            Value::String(s) => Ok(s.clone()),
            Value::Number(n) => Ok(n.to_string()),
            _ => Err(format!("the {what} is not a string or a number")),
        },
        _ => Err(format!("two keys could be the {what}")),
    }
}

fn read_jsonl(text: &str) -> (Vec<Row>, Vec<(usize, String)>, usize) {
    let (mut rows, mut bad, mut total) = (vec![], vec![], 0usize);
    for (i, l) in text.lines().enumerate() {
        let n = i + 1;
        if l.trim().is_empty() {
            continue;
        }
        total += 1;
        let v: Value = match serde_json::from_str(l) {
            Ok(v) => v,
            Err(e) => {
                bad.push((n, format!("not JSON: {e}")));
                continue;
            }
        };
        let Value::Object(o) = v else {
            bad.push((n, "not a JSON object".into()));
            continue;
        };
        let cells = (|| -> Result<Row, String> {
            let (d, v, t, f) = (json_cell(&o, &DEVICE, "device", true)?, json_cell(&o, &VERSION, "firmware version", true)?, json_cell(&o, &TIME, "time", true)?, json_cell(&o, &FAULT, "fault", true)?);
            let x = json_cell(&o, &TEXT, "text", false)?;
            make_row(n, &d, &v, &t, &f, &x)
        })();
        match cells {
            Ok(r) => rows.push(r),
            Err(e) => bad.push((n, e)),
        }
    }
    (rows, bad, total)
}

fn version_key(v: &str) -> Option<Vec<u64>> {
    let t = v.strip_prefix(['v', 'V']).unwrap_or(v);
    let mut out = vec![];
    for p in t.split('.') {
        out.push(p.parse::<u64>().ok()?);
    }
    Some(out)
}

struct Group {
    shown: String,
    devices: BTreeSet<String>,
    versions: BTreeSet<String>,
    reports: usize,
    first: usize,
    last: usize,
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["format", "fail-above", "top"], &["json"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let name = field::name_of(path);
    let fmt = match o.one("format")? {
        Some(f @ ("csv" | "jsonl")) => f.to_string(),
        Some(f) => return Err(format!("--format {f}: write csv or jsonl")),
        None => match path.rsplit_once('.').map(|(_, e)| e.to_lowercase()).as_deref() {
            Some("csv") => "csv".into(),
            Some("jsonl" | "ndjson") => "jsonl".into(),
            _ => return Err(format!("{name}: write --format csv or --format jsonl, the name does not say")),
        },
    };
    let limit: Option<usize> = match o.one("fail-above")? {
        Some(s) => Some(s.trim().parse::<usize>().map_err(|_| format!("--fail-above: \"{s}\" is not a whole number"))?),
        None => None,
    };
    let top: usize = match o.one("top")? {
        Some(s) => s.trim().parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(|| format!("--top: \"{s}\" is not a whole number above 0"))?,
        None => 20,
    };
    let text = field::read_text(path)?;
    if !text.ends_with('\n') {
        return Err(format!("{name}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    let (rows, mut bad, total) = if fmt == "csv" { read_csv(&text, &name)? } else { read_jsonl(&text) };
    // Before the rows that are there twice are added: those hide nothing.
    let lost = bad.len();
    if total == 0 {
        return Err(format!("{name}: a heading and no rows"));
    }
    // The same row twice is told, not counted twice.
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut rows2: Vec<Row> = vec![];
    for r in rows {
        let k = format!("{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}", r.device, r.version, r.time, r.fault, r.text);
        if let Some(first) = seen.get(&k) {
            bad.push((r.line, format!("the same row as line {first}")));
        } else {
            seen.insert(k, r.line);
            rows2.push(r);
        }
    }
    let rows = rows2;
    bad.sort();
    if rows.iter().any(|r| r.zoned) && rows.iter().any(|r| !r.zoned) {
        return Err(format!("{name}: some times have a zone and some have none, so they cannot be put in order. Write all with a zone"));
    }
    let versions_all: BTreeSet<&str> = rows.iter().map(|r| r.version.as_str()).collect();
    let numeric = versions_all.iter().all(|v| version_key(v).is_some());
    let vcmp = |a: &str, b: &str| if numeric { version_key(a).cmp(&version_key(b)).then(a.cmp(b)) } else { a.cmp(b) };
    let mut oldest: Option<&str> = None;
    for v in versions_all.iter().copied() {
        if oldest.is_none_or(|o| vcmp(v, o).is_lt()) {
            oldest = Some(v);
        }
    }
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for (i, r) in rows.iter().enumerate() {
        let g = groups.entry(r.norm.clone()).or_insert_with(|| Group { shown: r.fault.clone(), devices: BTreeSet::new(), versions: BTreeSet::new(), reports: 0, first: i, last: i });
        g.devices.insert(r.device.clone());
        g.versions.insert(r.version.clone());
        g.reports += 1;
        if (rows[i].key, rows[i].line) < (rows[g.first].key, rows[g.first].line) {
            g.first = i;
        }
        if (rows[i].key, rows[i].line) > (rows[g.last].key, rows[g.last].line) {
            g.last = i;
        }
    }
    let mut ordered: Vec<(&String, &Group)> = groups.iter().collect();
    ordered.sort_by(|a, b| b.1.devices.len().cmp(&a.1.devices.len()).then(b.1.reports.cmp(&a.1.reports)).then(a.0.cmp(b.0)));
    let devices_all: BTreeSet<&str> = rows.iter().map(|r| r.device.as_str()).collect();
    let mut head = vec![];
    let mut jgroups = vec![];
    let mut lines: Vec<Line> = vec![];
    let mut largest = 0usize;
    for (rank, (_, g)) in ordered.iter().enumerate() {
        let (f, l) = (&rows[g.first], &rows[g.last]);
        let mut vs: Vec<&String> = g.versions.iter().collect();
        vs.sort_by(|a, b| vcmp(a, b));
        let low = vs[0].as_str();
        let new_in = if oldest == Some(low) { format!("present since the oldest version in the file ({low})") } else { format!("new in {low}") };
        largest = largest.max(g.devices.len());
        if rank < top {
            head.push(format!(
                "{}. Fault {}: {} device{}, {} report{}, version{} {}; first seen {} ({}), last seen {} ({}); {new_in}{}",
                rank + 1,
                g.shown,
                g.devices.len(),
                if g.devices.len() == 1 { "" } else { "s" },
                g.reports,
                if g.reports == 1 { "" } else { "s" },
                if vs.len() == 1 { "" } else { "s" },
                vs.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
                f.time,
                f.version,
                l.time,
                l.version,
                if f.text.is_empty() { String::new() } else { format!(". Text of the first report: {}", f.text) }
            ));
        }
        if let Some(max) = limit {
            if g.devices.len() > max {
                lines.push(Line::new(verdict(&format!("Fault {}", g.shown), Some(g.devices.len() as f64), format!("{} devices", g.devices.len()), None, Some(max as f64), "devices", answer(false)), format!("limit {max}, {} over", g.devices.len() - max)));
            }
        }
        jgroups.push(json!({"fault": g.shown, "devices": g.devices.len(), "reports": g.reports, "versions": vs, "first": {"time": f.time, "version": f.version, "line": f.line}, "last": {"time": l.time, "version": l.version, "line": l.line}, "new_in": low, "since_oldest_version_in_file": oldest == Some(low), "text": f.text}));
    }
    if ordered.len() > top {
        head.push(format!("... and {} more faults (all of them are in --json)", ordered.len() - top));
    }
    if let Some(max) = limit {
        if !lines.iter().any(|l| l.v.answer.word() == "FAIL") {
            lines.push(if lost > 0 {
                Line::open("Faults over the limit", format!("the largest of the rows that were read touches {largest} devices, limit {max}, and {lost} rows could not be read"))
            } else {
                Line::new(verdict("Faults over the limit", Some(largest as f64), format!("none: the largest touches {largest} devices"), None, Some(max as f64), "devices", answer(true)), if largest == max { "exactly at the limit".to_string() } else { format!("limit {max}, {} to spare", max - largest) })
            });
        }
    }
    if bad.is_empty() {
        lines.push(Line::new(verdict("Rows read", Some(rows.len() as f64), format!("all {} of {total}", rows.len()), None, None, "", answer(true)), ""));
    } else {
        let mut shown: Vec<String> = bad.iter().take(10).map(|(l, w)| format!("line {l} ({w})")).collect();
        if bad.len() > 10 {
            shown.push(format!("and {} more", bad.len() - 10));
        }
        lines.push(Line::open("Rows read", format!("{} of {total} rows could not be read and are not in the counts: {}", bad.len(), shown.join("; "))));
    }
    let facts = vec![
        ("reports read".to_string(), rows.len().to_string()),
        ("devices".to_string(), devices_all.len().to_string()),
        ("faults".to_string(), groups.len().to_string()),
        ("versions".to_string(), format!("{} ({})", versions_all.len(), if numeric { "compared as numbers" } else { "compared as text" })),
        ("times".to_string(), if rows.iter().any(|r| r.zoned) { "with a zone".to_string() } else { "with no zone, taken as they stand".to_string() }),
    ];
    let out = Out { title: format!("Field reports {name} grouped by fault"), head, facts, lines, notes: vec!["the same fault is the same text with the letter case and leading zeros ignored; new in is the lowest version that has the fault".into()], differs: false };
    let jbad: Vec<Value> = bad.iter().map(|(l, w)| json!({"line": l, "why": w})).collect();
    Ok(field::finish_with(&out, o.flag("json"), vec![("faults", json!(jgroups)), ("bad_rows", json!(jbad))]))
}

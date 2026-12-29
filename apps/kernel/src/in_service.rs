//! Devices in service against their specification (row 146): `kernel-cli in-service SPEC.csv TELEMETRY.csv ... --devices
//! DEVICES.csv --now TIME --silent-after 24h`.
//!
//! SPEC.csv: `name,least,most,unit`, a limit left empty is none. TELEMETRY.csv, as your devices or your server wrote it:
//! `device,time,name,value,unit`, with times such as 2026-03-01T12:00:00Z. DEVICES.csv: `device`, all that are in service.
//!
//! For each device: when it was last heard, and each value of the specification. A value outside a limit is a FAIL with the
//! first time and how often; a device that is silent for longer than `--silent-after` is a FAIL; one that never sent a value
//! that the specification asks for, or did not send it for that long, at the end or in between, is Not checked. Units have to be the same word. A device that is not in the list, a
//! value from after `--now` and a name that the specification does not have are said.
//!
//! `in-service watch SPEC.csv --inbox FOLDER ... --alerts ALERTS.csv` does the same again and again, by the clock of this
//! computer (`in_service_watch`): it takes what the devices send, and tells each new fault once.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};

use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet;

pub const USAGE: &str = "kernel-cli in-service watch SPEC.csv --inbox FOLDER --devices DEVICES.csv --silent-after 24h --alerts ALERTS.csv: see kernel-cli in-service watch\nkernel-cli in-service SPEC.csv TELEMETRY.csv [TELEMETRY.csv ...] --devices DEVICES.csv --now 2026-03-01T12:00:00Z --silent-after 24h [--json]\n\n  SPEC.csv       name,least,most,unit\n  TELEMETRY.csv  device,time,name,value,unit (times with Z or an offset)\n  DEVICES.csv    device\n  --silent-after a number with s, min, h or d\n\nExit 0 every device was heard and is inside the specification, 3 one is not, 5 something is not checked, 2 bad input.";

pub(crate) struct Limit {
    name: String,
    least: Option<f64>,
    most: Option<f64>,
    unit: String,
}

/// One row of telemetry.
pub(crate) struct Reading {
    /// The cells as they were written, so that the same row given twice counts once.
    cells: [String; 5],
    at: DateTime<Utc>,
    v: f64,
}

const COLUMNS: [&str; 5] = ["device", "time", "name", "value", "unit"];

/// One row from its cells.
pub(crate) fn reading(cells: [String; 5]) -> Result<Reading, String> {
    let at = time(&cells[1]).ok_or_else(|| format!("\"{}\" is not a time with its zone, such as 2026-03-01T12:00:00Z", cells[1]))?;
    let v = field::float(&cells[3])?;
    Ok(Reading { cells, at, v })
}

pub(crate) fn readings(file: &str) -> Result<Vec<Reading>, String> {
    let t = sheet::read(file, &COLUMNS, &[])?;
    t.rows.iter().map(|r| reading(COLUMNS.map(|c| t.get(r, c).to_string())).map_err(|e| format!("{}: line {}: {e}", t.name, r.line))).collect()
}

fn time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc))
}

pub(crate) fn span(s: &str) -> Option<i64> {
    let (n, unit) = field::num_unit(s);
    let n: i64 = n.parse().ok().filter(|n| (1..1_000_000).contains(n))?;
    match unit.as_str() {
        "s" => Some(n),
        "min" => Some(n * 60),
        "h" => Some(n * 3600),
        "d" => Some(n * 86400),
        _ => None,
    }
}

/// What one device said of one value.
#[derive(Default)]
struct Seen {
    count: usize,
    bad: usize,
    first_bad: Option<(DateTime<Utc>, f64)>,
    last: Option<(DateTime<Utc>, f64)>,
    units: BTreeSet<String>,
    /// When each value was sent. Empty in a watch, which tells a silence when it is there.
    times: Vec<DateTime<Utc>>,
}

/// The first time between two values that is longer than so many seconds.
fn silence(times: &[DateTime<Utc>], most: i64) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let mut t = times.to_vec();
    t.sort();
    t.windows(2).find(|w| (w[1] - w[0]).num_seconds() > most).map(|w| (w[0], w[1]))
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

pub(crate) fn limits(spec: &str) -> Result<Vec<Limit>, String> {
    let s = sheet::read(spec, &["name", "least", "most", "unit"], &[])?;
    let mut limits: Vec<Limit> = vec![];
    for r in &s.rows {
        let one = |c: &str| match s.get(r, c) {
            "" => Ok(None),
            v => field::float(v).map(Some).map_err(|e| format!("{}: line {}: {e}", s.name, r.line)),
        };
        let l = Limit { name: s.get(r, "name").to_string(), least: one("least")?, most: one("most")?, unit: s.get(r, "unit").to_string() };
        if l.name.is_empty() || (l.least.is_none() && l.most.is_none()) || matches!((l.least, l.most), (Some(a), Some(b)) if a > b) || limits.iter().any(|x| x.name == l.name) {
            return Err(format!("{}: line {}: a name of its own, and a least or a most in their order", s.name, r.line));
        }
        limits.push(l);
    }
    Ok(limits)
}

pub(crate) fn devices(file: &str) -> Result<BTreeSet<String>, String> {
    let d = sheet::read(file, &["device"], &[])?;
    let mut devices: BTreeSet<String> = BTreeSet::new();
    for r in &d.rows {
        if !devices.insert(d.get(r, "device").to_string()) {
            return Err(format!("{}: line {}: {} is there twice", d.name, r.line, d.get(r, "device")));
        }
    }
    Ok(devices)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    if args.first().is_some_and(|a| a == "watch") {
        return crate::in_service_watch::run(&args[1..]);
    }
    let o = field::opts(args, &["devices", "now", "silent-after"], &["json"], USAGE)?;
    let [spec, telemetry @ ..] = o.pos.as_slice() else { return Err(USAGE.into()) };
    if telemetry.is_empty() {
        return Err(format!("a telemetry file is needed\n\n{USAGE}"));
    }
    let now = time(o.need("now", USAGE)?).ok_or("--now is a time such as 2026-03-01T12:00:00Z")?;
    let silent = o.need("silent-after", USAGE)?;
    let most = span(silent).ok_or("--silent-after is a whole number with s, min, h or d, such as 24h")?;
    let limits = limits(spec)?;
    let devices = devices(o.need("devices", USAGE)?)?;
    let mut all: Vec<Reading> = vec![];
    for f in telemetry {
        all.extend(readings(f)?);
    }
    Ok(field::finish(&judge(&limits, &devices, &all, now, (silent, most), None), o.flag("json")))
}

/// Holds the readings against the limits. `silent` is the longest silence as it was written and in seconds. `recent`: a value
/// that is older than so many seconds is no fault any more, as a watch needs it.
pub(crate) fn judge(limits: &[Limit], devices: &BTreeSet<String>, all: &[Reading], now: DateTime<Utc>, silent: (&str, i64), recent: Option<i64>) -> Out {
    let (silent, most) = silent;
    let mut seen: BTreeMap<(String, String), Seen> = BTreeMap::new();
    let mut heard: BTreeMap<String, DateTime<Utc>> = BTreeMap::new();
    let (mut strangers, mut other, mut later, mut rows) = (BTreeSet::new(), BTreeSet::new(), 0usize, 0usize);
    // The same export given twice, or two that overlap, count a row once.
    let mut known: BTreeSet<&[String; 5]> = BTreeSet::new();
    for r in all {
        let [device, _, name, _, unit] = &r.cells;
        if !known.insert(&r.cells) {
            continue;
        }
        rows += 1;
        let (at, v) = (r.at, r.v);
        if !devices.contains(device) {
            strangers.insert(device.clone());
            continue;
        }
        // A clock that runs ahead must not make a silent device look alive.
        if at > now {
            later += 1;
            continue;
        }
        let last = heard.entry(device.clone()).or_insert(at);
        *last = (*last).max(at);
        let Some(l) = limits.iter().find(|l| l.name == *name) else {
            other.insert(name.clone());
            continue;
        };
        let x = seen.entry((device.clone(), l.name.clone())).or_default();
        let old = recent.is_some_and(|s| (now - at).num_seconds() > s);
        if *unit != l.unit {
            if !old {
                x.units.insert(unit.clone());
            }
            continue;
        }
        x.count += 1;
        if recent.is_none() {
            x.times.push(at);
        }
        if x.last.is_none_or(|(t, _)| at >= t) {
            x.last = Some((at, v));
        }
        if !old && (l.least.is_some_and(|m| v < m) || l.most.is_some_and(|m| v > m)) {
            x.bad += 1;
            if x.first_bad.is_none_or(|(t, _)| at < t) {
                x.first_bad = Some((at, v));
            }
        }
    }
    let show = |t: DateTime<Utc>| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let mut lines = vec![];
    let (mut well, mut out_of) = (0, 0);
    for dev in devices {
        let start = lines.len();
        match heard.get(dev) {
            None => lines.push(Line::new(verdict(&format!("{dev} heard"), None, "never, in these files".into(), None, None, "", answer(false)), "")),
            Some(t) if (now - *t).num_seconds() > most => lines.push(Line::new(verdict(&format!("{dev} heard"), None, format!("last at {}, longer ago than {silent}", show(*t)), None, None, "", answer(false)), "")),
            Some(_) => {}
        }
        for l in limits {
            let what = format!("{dev} {}", l.name);
            let x = seen.get(&(dev.clone(), l.name.clone()));
            if let Some(x) = x.filter(|x| !x.units.is_empty()) {
                lines.push(Line::open(&what, format!("sent in \"{}\", and the specification says \"{}\": nothing is converted", x.units.iter().cloned().collect::<Vec<_>>().join("\", \""), l.unit)));
            }
            match x {
                Some(Seen { bad, count, first_bad: Some((t, v)), last: Some((_, last)), .. }) => {
                    lines.push(Line::new(verdict(&what, Some(*v), format!("{v} {} at {}, {bad} of {count} values outside, {last} the last", l.unit, show(*t)), l.least, l.most, &l.unit, answer(false)), ""));
                }
                // Heard by another value, and this one stopped.
                Some(Seen { last: Some((t, _)), .. }) if (now - *t).num_seconds() > most => lines.push(Line::open(&what, format!("last sent at {}, longer ago than {silent}: what it is now is not known", show(*t)))),
                // It was silent and came back: every value that was sent is inside, and what it was meanwhile nobody saw.
                Some(x) if x.count > 0 => {
                    if let Some((from, to)) = silence(&x.times, most) {
                        lines.push(Line::open(&what, format!("nothing was sent from {} to {}, longer than {silent}: what it was then is not known", show(from), show(to))));
                    }
                }
                _ => lines.push(Line::open(&what, "the device sent no such value in this unit")),
            }
        }
        if lines.len() == start {
            well += 1;
        } else {
            out_of += 1;
        }
    }
    if well > 0 {
        lines.push(Line::new(verdict("Devices", None, format!("{well} heard in time and inside every limit"), None, None, "", answer(true)), ""));
    }
    for s in strangers {
        lines.push(Line::open(&format!("Device {s}"), "sends, and is not in the list of devices"));
    }
    if later > 0 {
        lines.push(Line::open("Times", format!("{later} values are from after --now and were not counted: a clock is wrong, or --now is")));
    }
    let mut facts = vec![("devices".to_string(), devices.len().to_string()), ("with a finding".into(), out_of.to_string()), ("values".into(), rows.to_string())];
    if !other.is_empty() {
        facts.push(("not in the specification".into(), other.into_iter().collect::<Vec<_>>().join(", ")));
    }
    Out { title: "Devices in service against their specification".into(), head: vec![], facts, lines, notes: vec!["only what the devices sent is seen: a value between two reports, or one that a device measures wrong, is not".into()], differs: false }
}

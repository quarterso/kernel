//! `kernel-cli can-signals LOG --dbc FILE.dbc [--limits LIMITS.csv] [--signal NAME ...] [--bus NAME] [--out VALUES.csv] [--json]`:
//! the signals in a saved CAN log, by name and in their units, and each held against its limits.
//!
//! A limit passes only when every frame that could have the signal was read, and its unit is the one of the DBC file. A value that
//! the DBC names can be no measurement (255 "Not available", 0 "Sensor fault"). So no limit passes on one that says this, on
//! whatever side of the limit it is, nor on a value beyond the range of the DBC file. A list of states (0 "Stopped", 1 "Running")
//! has a name for each value, and is held against its limit like a number. A signal without a unit is a quantity too when it has a
//! factor or an offset, or when its only names are the last raw numbers.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use serde_json::{Value, json};

use super::dbc::{Dbc, Number, Reading, Signal};
use super::{Problems, log};
use crate::field::{self, Line, Out, answer, short, show, verdict};

pub const USAGE: &str = "kernel-cli can-signals LOG --dbc FILE.dbc [--limits LIMITS.csv] [--signal NAME ...] [--bus NAME] [--out VALUES.csv] [--json]\n\n  LOG       a CAN log: from candump, with -l or as it prints, or an ASC file with classic frames\n  --limits  a table with the columns signal, least, most, unit. A signal is Message.Signal, or Signal when only one message has it. least or most can be empty. The unit is written as in the DBC file, and - means none\n  --signal  list only this signal. Can be given more than once\n  --bus     take only the frames of this bus, such as can0\n  --out     write every value with its time. A file that is there already is not written over\n\nExit 0 the files are read whole and every limit holds, 3 a limit is crossed, 5 not checked, 2 bad input.";

const MOST_LOG: u64 = 512 << 20;
const MOST_DBC: u64 = 64 << 20;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// One signal: the place of its message and its place there.
type Key = (usize, usize);

struct Limit {
    name: String,
    least: Option<f64>,
    most: Option<f64>,
    unit: String,
    /// Or why there is no such signal.
    of: Result<Key, String>,
}

/// A value and its time in the log.
type Found = (f64, Option<f64>);

/// What was seen of one signal.
#[derive(Default)]
struct Seen {
    count: u64,
    least: Option<Found>,
    most: Option<Found>,
    last: f64,
    /// Beyond the range that the DBC gives.
    outside: u64,
    /// Frames that were too short for it.
    short: u64,
    /// Floats that are no number.
    none: u64,
    /// Beyond the limit of the person: the first one, the one that is the farthest beyond with how far, and how many.
    crossed: Option<Found>,
    worst: Option<(f64, Found)>,
    crossings: u64,
    /// The same for a value that the DBC has a name for.
    named: Option<(String, f64)>,
    /// Every value that the DBC has a name for, by its raw number, and how often it was there.
    names: BTreeMap<i128, Name>,
    /// So near to a limit that its last digit decides.
    near: Option<f64>,
}

struct Name {
    name: String,
    value: f64,
    count: u64,
}

#[derive(Debug, PartialEq)]
enum Side {
    Within,
    Beyond,
    Unsure,
}

/// On which side of a limit a value is. A limit belongs to what is allowed.
///
/// value = raw * factor + offset is rounded a few times, each time by at most 2^-53 of the number. A whole raw value whose step is
/// larger than that can still only be the one that is meant: 2047 * 0.01 + 250 is 270.47. A float has the doubt of its own last
/// digit: 0.1 in 32 bits is 0.100000001490116.
fn side(r: &Reading, limit: f64, upper: bool) -> Side {
    let (v, s) = (r.value, r.signal);
    if v == limit {
        return Side::Within;
    }
    let scaled = (v - s.offset).abs();
    let mut room = 4. * f64::EPSILON * (scaled + s.offset.abs() + limit.abs());
    if s.number == Number::Float && s.bits == 32 {
        room += scaled * f64::from(f32::EPSILON) / 2.;
    }
    if (v - limit).abs() > room {
        return if (v > limit) == upper { Side::Beyond } else { Side::Within };
    }
    if s.number != Number::Float && s.factor.abs() > 2. * room { Side::Within } else { Side::Unsure }
}

impl Seen {
    fn add(&mut self, r: &Reading, t: Option<f64>, limits: &[&Limit]) {
        self.count += 1;
        if !r.value.is_finite() {
            self.none += 1;
            return;
        }
        let v = (r.value, t);
        self.last = r.value;
        self.outside += u64::from(r.outside);
        if let Some(n) = r.label {
            self.names.entry(r.raw).or_insert_with(|| Name { name: n.to_string(), value: r.value, count: 0 }).count += 1;
        }
        if self.least.is_none_or(|l| r.value < l.0) { self.least = Some(v) }
        if self.most.is_none_or(|m| r.value > m.0) { self.most = Some(v) }
        for l in limits {
            for (limit, upper) in [(l.least, false), (l.most, true)] {
                match limit.map(|x| side(r, x, upper)) {
                    None | Some(Side::Within) => {}
                    Some(Side::Unsure) => _ = self.near.get_or_insert(r.value),
                    Some(Side::Beyond) => match r.label {
                        Some(n) => _ = self.named.get_or_insert_with(|| (n.to_string(), r.value)),
                        None => {
                            self.crossings += 1;
                            self.crossed = self.crossed.or(Some(v));
                            let far = limit.map_or(0., |x| (r.value - x).abs());
                            if self.worst.is_none_or(|w| far > w.0) {
                                self.worst = Some((far, v));
                            }
                        }
                    },
                }
            }
        }
    }
}

/// Names that say of any signal that there is no value.
const NO_VALUE: [&str; 12] = ["notavail", "unavail", "invalid", "notvalid", "nodata", "nosignal", "novalue", "unknown", "undefined", "notdefined", "nichtverf", "ung\u{fc}ltig"];
/// And those that say it of a quantity. For a list of states they are states.
const BROKEN: [&str; 14] = ["error", "fault", "fail", "defect", "fehler", "missing", "reserved", "shortcirc", "opencirc", "shortto", "openload", "wirebreak", "outofrange", "implausib"];

/// Whether a name says that there is no value, and whether it says that something is broken.
fn says(name: &str) -> (bool, bool) {
    let small = name.to_lowercase();
    let mut t: String = small.chars().filter(|c| c.is_alphanumeric()).collect();
    let none = matches!(t.as_str(), "na" | "nan") || small.split(|c: char| !c.is_alphanumeric()).any(|w| w == "sna") || NO_VALUE.iter().any(|w| t.contains(w));
    for fine in ["noerror", "nofault", "nofail", "keinfehler", "default"] {
        t = t.replace(fine, "");
    }
    (none, BROKEN.iter().any(|w| t.contains(w)))
}

/// Why it is not known whether the values with a name in the DBC file are measurements. None when nothing speaks against them.
fn doubtful(s: &Signal, x: &Seen) -> Option<String> {
    if x.names.is_empty() {
        return None;
    }
    let named: u64 = x.names.values().map(|n| n.count).sum();
    let numbers = x.count - x.none;
    let unit = if s.unit.trim() == "-" { "" } else { s.unit.trim() };
    let float = s.number == Number::Float;
    let top = if s.number == Number::Signed { (1i128 << (s.bits - 1)) - 1 } else { (1i128 << s.bits) - 1 };
    // Whether so many names would be enough for every raw number.
    let every = |n: usize| s.bits <= 16 && n >= 1usize << s.bits;
    // One name alone, or names only for the last raw numbers, are no list of states: 254 "Error", 255 "Not available".
    let few = s.bits > 1 && (s.labels.len() == 1 || !every(2 * s.labels.len() - 1) && s.labels.keys().all(|raw| *raw > top - s.labels.len() as i128));
    // A name for each value that it can have, or nothing that shows a quantity: a list of states.
    let quantity = !every(s.labels.len()) && (!unit.is_empty() || named < numbers || s.factor != 1. || s.offset != 0. || float || few);
    // States can be counted from -1 on, as gears are. Then at least half of the raw numbers have to have a name.
    let states = unit.is_empty() && s.factor == 1. && !float && !few && every(2 * s.labels.len());
    // The last raw number is where a signal says "not available", in whatever language.
    let last = |raw: i128| !float && (raw == top || s.number == Number::Signed && raw == -top - 1);
    let told = |n: &Name| format!("{} of {} values are {}, which has the name \"{}\" in the DBC file", n.count, x.count, with_unit(short(n.value), unit), n.name);
    for (raw, n) in &x.names {
        let (none, broken) = says(&n.name);
        // One bit has no room for "no value": there it is a state.
        if none && s.bits > 1 || quantity && (broken || last(*raw) && (!unit.is_empty() || s.bits >= 8)) {
            return Some(format!("{}. Whether it is a measurement is not known", told(n)));
        }
    }
    let n = x.names.values().next().filter(|_| quantity && !states && named == numbers)?;
    Some(format!("{}, and there is no value without a name. Whether they are measurements is not known", told(n)))
}

/// `Message.Signal`, or a signal that only one message has.
fn find(d: &Dbc, name: &str) -> Result<Key, String> {
    let all: Vec<Key> = d.messages.iter().enumerate().flat_map(|(m, x)| x.signals.iter().enumerate().filter(move |(_, s)| s.name == name || name.strip_prefix(x.name.as_str()).and_then(|r| r.strip_prefix('.')) == Some(s.name.as_str())).map(move |(s, _)| (m, s))).collect();
    match all[..] {
        [one] => Ok(one),
        [] => Err(format!("the DBC file has no signal {name}")),
        _ => Err(format!("the DBC file has {} signals {name}. Write Message.Signal", all.len())),
    }
}

fn full(d: &Dbc, k: Key) -> String {
    format!("{}.{}", d.messages[k.0].name, d.messages[k.0].signals[k.1].name)
}

fn limits(text: &str, name: &str, d: &Dbc) -> Result<Vec<Limit>, String> {
    let t = field::table(text, name)?;
    let col = |w: &str| t.column(w, Some(w), &[]).map_err(|e| format!("{name}: {e}"));
    let (signal, least, most, unit) = (col("signal")?, col("least")?, col("most")?, col("unit")?);
    let mut out: Vec<Limit> = vec![];
    for (n, row) in &t.rows {
        // A spreadsheet can leave a cleared row as commas.
        if row.iter().all(|c| c.is_empty()) {
            continue;
        }
        let number = |i: usize| -> Result<Option<f64>, String> {
            if row[i].is_empty() { Ok(None) } else { field::float(&row[i]).map(Some).map_err(|e| format!("{name}: line {n}: {e}")) }
        };
        let l = Limit { name: row[signal].clone(), least: number(least)?, most: number(most)?, unit: row[unit].clone(), of: find(d, &row[signal]) };
        if l.least.is_none() && l.most.is_none() {
            return Err(format!("{name}: line {n}: {} has neither least nor most", l.name));
        }
        if l.least.zip(l.most).is_some_and(|(a, z)| a > z) {
            return Err(format!("{name}: line {n}: least is larger than most"));
        }
        if out.iter().any(|o| o.name == l.name || o.of.is_ok() && o.of == l.of) {
            return Err(format!("{name}: line {n}: {} is there twice", l.name));
        }
        out.push(l);
    }
    // Only empty rows. That must not run as a call with no limits.
    if out.is_empty() {
        return Err(format!("{name}: a heading and no rows"));
    }
    Ok(out)
}

fn with_unit(v: String, unit: &str) -> String {
    if unit.is_empty() { v } else { format!("{v} {unit}") }
}

fn at(t: Option<f64>) -> String {
    t.map_or("at a time that the log does not say".into(), |t| format!("at {t:.6} s"))
}

fn first_of(p: &Problems) -> String {
    p.first.first().map_or(String::new(), |(n, why)| format!("line {n}: {why}"))
}

/// "Motor.Speed >= 0 and <= 4000 rpm"
fn asked(l: &Limit) -> String {
    let both: Vec<String> = [(">=", l.least), ("<=", l.most)].iter().filter_map(|(sign, v)| v.map(|v| format!("{sign} {v}"))).collect();
    format!("{} {}", l.name, with_unit(both.join(" and "), if l.unit == "-" { "" } else { &l.unit }))
}

/// The answer for one limit.
fn held(l: &Limit, d: &Dbc, seen: &BTreeMap<Key, Seen>, damaged: &Problems, buses: &BTreeSet<String>) -> Line {
    let what = &asked(l);
    let k = match &l.of {
        Ok(k) => *k,
        Err(why) => return Line::open(what, why.clone()),
    };
    let s = &d.messages[k.0].signals[k.1];
    let wanted = if l.unit == "-" { "" } else { l.unit.as_str() };
    let of_file = if s.unit.trim() == "-" { "" } else { s.unit.trim() };
    if wanted != of_file {
        let say = |u: &str| if u.is_empty() { "no unit".to_string() } else { format!("the unit {u}") };
        return Line::open(what, format!("the limit has {}, and the DBC file {}. Write the limit in the unit of the DBC file", say(wanted), say(of_file)));
    }
    if let Some((n, why)) = &d.doubt {
        return Line::open(what, format!("a line of the DBC file that can change how values are read was not understood: line {n}: {why}"));
    }
    if buses.len() > 1 {
        return Line::open(what, format!("the log has frames of {} at addresses of the DBC file, and it is of one bus. Name it with --bus", buses.iter().cloned().collect::<Vec<_>>().join(" and ")));
    }
    let Some(x) = seen.get(&k).filter(|x| x.count + x.short > 0) else {
        return Line::open(what, format!("the log has no frame with it. Its message {} has the address {:#x}", d.messages[k.0].name, d.messages[k.0].id));
    };
    if let Some(((_, (v, t)), (_, first))) = x.worst.zip(x.crossed) {
        let limit = if l.most.is_some_and(|m| v > m) { l.most } else { l.least };
        let found = format!("{} {}. That is the worst of {} beyond the limit, in {} values. The first is {}", with_unit(show(v, limit.unwrap_or(v)), of_file), at(t), x.crossings, x.count, at(first));
        return Line::new(verdict(what, Some(v), found, l.least, l.most, of_file, answer(false)), "");
    }
    if let Some((name, v)) = &x.named {
        return Line::open(what, format!("a value beyond the limit, {}, has the name \"{name}\" in the DBC file. Whether it is a measurement is not known", with_unit(short(*v), of_file)));
    }
    if let Some(v) = x.near {
        return Line::open(what, format!("the value {v} is so near to the limit that its last digit decides"));
    }
    if let Some(why) = doubtful(s, x) {
        return Line::open(what, why);
    }
    if x.outside > 0 {
        return Line::open(what, format!("{} of {} values are beyond the range of the DBC file, {} to {}. Whether they are measurements is not known", x.outside, x.count, short(s.min), with_unit(short(s.max), of_file)));
    }
    if x.none > 0 {
        return Line::open(what, format!("{} of {} values are no number", x.none, x.count));
    }
    if x.short > 0 {
        return Line::open(what, format!("{} of {} frames of {} are too short to have it", x.short, x.count + x.short, d.messages[k.0].name));
    }
    if damaged.count > 0 {
        return Line::open(what, format!("a part of the log was not understood, and a value beyond the limit can be in it: {}", first_of(damaged)));
    }
    let (Some(a), Some(z)) = (x.least, x.most) else { return Line::open(what, "there is no value of it") };
    let named: u64 = x.names.values().map(|n| n.count).sum();
    let named = if named > 0 { format!(", {named} with a name in the DBC file") } else { String::new() };
    let found = format!("{} {} from {} to {}{named}", x.count, if x.count == 1 { "value" } else { "values" }, show(a.0, l.least.unwrap_or(a.0)), with_unit(show(z.0, l.most.unwrap_or(z.0)), of_file));
    Line::new(verdict(what, None, found, l.least, l.most, of_file, answer(true)), "")
}

fn whole(what: &str, p: &Problems, found: String) -> Line {
    match p.count {
        0 => Line::new(verdict(what, None, found, None, None, "", answer(true)), ""),
        n => Line::open(what, format!("{n} {} not understood. The first is {}", if n == 1 { "line was" } else { "lines were" }, first_of(p))),
    }
}

/// A cell of the table that is written: in quotes when it needs them.
fn cell(t: &str) -> String {
    if t.contains([',', '"', '\n', '\r']) { format!("\"{}\"", t.replace('"', "\"\"")) } else { t.into() }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["dbc", "limits", "signal", "bus", "out"], &["json"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let file = |path: &str, most: u64| quarter_report::read_file(path, most).map_err(|e| format!("{path} cannot be read: {e}"));
    let dbc_path = o.need("dbc", USAGE)?;
    let d = Dbc::read(&file(dbc_path, MOST_DBC)?).map_err(|e| format!("{}: {e}", field::name_of(dbc_path)))?;
    let limits = match o.one("limits")? {
        Some(p) => limits(&String::from_utf8(file(p, MOST_DBC)?).map_err(|_| format!("{p}: it is not text in UTF-8"))?, &field::name_of(p), &d)?,
        None => vec![],
    };
    let only: Vec<Key> = o.many("signal").into_iter().map(|n| find(&d, n)).collect::<Result<_, _>>()?;
    let bus = o.one("bus")?;
    let bytes = file(path, MOST_LOG)?;
    let mut of: BTreeMap<Key, Vec<&Limit>> = BTreeMap::new();
    limits.iter().for_each(|l| if let Ok(k) = l.of { of.entry(k).or_default().push(l) });

    let to = o.one("out")?;
    let mut out = match to {
        Some(t) => {
            let f = std::fs::OpenOptions::new().write(true).create_new(true).open(t).map_err(|e| format!("{t} cannot be made: {e}"))?;
            Some(std::io::BufWriter::new(f))
        }
        None => None,
    };
    let mut wrong: Option<std::io::Error> = None;
    let mut put = |line: String| if let Some(e) = out.as_mut().and_then(|f| f.write_all(line.as_bytes()).err()) { _ = wrong.get_or_insert(e) };
    put("time,bus,message,signal,value,unit\n".into());

    let mut seen: BTreeMap<Key, Seen> = BTreeMap::new();
    let (mut buses, mut others) = (BTreeSet::new(), BTreeMap::<(u32, bool), u64>::new());
    let (mut taken, mut errors) = (0u64, 0u64);
    // Frames whose length is not that of the DBC file: message, length, how many.
    let mut lengths: BTreeMap<(usize, usize), u64> = BTreeMap::new();
    let read = log::read(&bytes[..], |f| {
        if bus.is_some_and(|b| b != f.bus) {
            return;
        }
        match f.kind {
            log::Kind::Data => {}
            log::Kind::Error => {
                errors += 1;
                return;
            }
            log::Kind::Remote => return,
        }
        taken += 1;
        let Some(m) = d.place(f.id, f.extended) else {
            *others.entry((f.id, f.extended)).or_default() += 1;
            return;
        };
        if !buses.contains(&f.bus) {
            buses.insert(f.bus.clone());
        }
        let message = &d.messages[m];
        if f.data.len() != message.size as usize {
            *lengths.entry((m, f.data.len())).or_default() += 1;
        }
        let got = message.decode(&f.data);
        for name in &got.short {
            if let Some(i) = message.signals.iter().position(|s| s.name == *name) {
                seen.entry((m, i)).or_default().short += 1;
            }
        }
        for r in &got.readings {
            let k = (m, r.index);
            seen.entry(k).or_default().add(r, f.t, of.get(&k).map(Vec::as_slice).unwrap_or_default());
            if to.is_some() && (only.is_empty() || only.contains(&k)) {
                put(format!("{},{},{},{},{},{}\n", f.t.map_or(String::new(), |t| format!("{t:.6}")), cell(&f.bus), message.name, r.signal.name, r.value, cell(&r.signal.unit)));
            }
        }
    });
    let done = read.map_err(|e| format!("{}: {e}", field::name_of(path))).and_then(|r| match (wrong, out.as_mut().and_then(|f| f.flush().err())) {
        (Some(e), _) | (None, Some(e)) => Err(format!("{} cannot be written: {e}", to.unwrap_or_default())),
        _ if bus.is_some() && taken + errors == 0 => Err(format!("{}: there is no frame of the bus {}", field::name_of(path), bus.unwrap_or_default())),
        _ => Ok(r),
    });
    let mut log = match done {
        Ok(l) => l,
        Err(e) => {
            // The table that was just begun is of no use.
            drop(out);
            if let Some(t) = to {
                let _ = std::fs::remove_file(t);
            }
            return Err(e);
        }
    };
    if !bytes.ends_with(b"\n") {
        let line = bytes.iter().filter(|b| **b == b'\n').count() as u64 + 1;
        log.problems.add(line, "it has no line end, so the file may be cut off. Add a line end if it is whole");
    }

    let mut lines = vec![whole("The log is read whole", &log.problems, format!("{} frames", log.frames)), whole("The DBC file is read whole", &d.problems, format!("{} messages", d.messages.len()))];
    if seen.is_empty() {
        lines.push(Line::open("Signals", "no frame of the log has an address of the DBC file. Is it the file of this bus?"));
    }
    lines.extend(limits.iter().map(|l| held(l, &d, &seen, &log.problems, &buses)));
    lines.extend(only.iter().filter(|k| !seen.contains_key(*k)).map(|k| Line::open(&full(&d, *k), "the log has no frame with it")));

    let listed: Vec<(&Key, &Seen)> = seen.iter().filter(|(k, _)| only.is_empty() || only.contains(k)).collect();
    let mut head: Vec<String> = lengths.iter().map(|((m, n), count)| format!("  Careful: {count} frames of {} have {n} bytes, and the DBC file says {}", d.messages[*m].name, d.messages[*m].size)).collect();
    head.extend(listed.iter().map(|(k, x)| {
        let s = &d.messages[k.0].signals[k.1];
        let range = x.least.zip(x.most).map_or(String::new(), |(a, z)| format!(", {} to {}, last {}", short(a.0), short(z.0), with_unit(short(x.last), &s.unit)));
        let named: u64 = x.names.values().map(|n| n.count).sum();
        let more = [(named, "with a name in the DBC file"), (x.outside, "beyond the range of the DBC file"), (x.short, "missing, as the frame was too short"), (x.none, "no number")].iter().filter(|m| m.0 > 0).map(|m| format!(", {} {}", m.0, m.1)).collect::<String>();
        format!("  {}: {} {}{range}{more}", full(&d, **k), x.count, if x.count == 1 { "value" } else { "values" })
    }));
    let mut facts = vec![("Frames".to_string(), format!("{} of data, {errors} error frames", taken))];
    if !others.is_empty() {
        let ids: Vec<String> = others.iter().take(12).map(|((id, long), n)| format!("{id:#x}{} ({n})", if *long { " of 29 bits" } else { "" })).collect();
        facts.push(("Addresses that the DBC file does not have".into(), format!("{}{}", ids.join(", "), if others.len() > 12 { format!(" and {} more", others.len() - 12) } else { String::new() })));
    }
    facts.push(("SHA-256 of the log".into(), quarter_report::sha256(&bytes)));
    if let Some(t) = to {
        facts.push(("Values".into(), t.to_string()));
    }
    let signals: Vec<Value> = listed.iter().map(|(k, x)| {
        let s = &d.messages[k.0].signals[k.1];
        json!({"message": d.messages[k.0].name, "signal": s.name, "unit": s.unit, "values": x.count, "least": x.least.map(|v| v.0), "most": x.most.map(|v| v.0), "last": x.least.map(|_| x.last), "beyond_dbc_range": x.outside, "with_a_name": x.names.values().map(|n| n.count).sum::<u64>(), "too_short": x.short, "no_number": x.none})
    }).collect();
    let notes = vec!["value = raw * factor + offset, with the places and units of the DBC file. A limit is held against the value as it was sent, and what the sensor behind it measured wrong is not known. A signal that is switched off in a frame has no value there.".to_string()];
    let title = format!("CAN signals of {} by {}", field::name_of(path), field::name_of(dbc_path));
    let answer = Out { title, head, facts, lines, notes, differs: false };
    Ok(field::finish_with(&answer, o.flag("json"), vec![("signals", json!(signals))]))
}

#[cfg(test)]
mod tests {
    use super::super::dbc::Dbc;
    use super::*;

    /// The value of the one signal in these bytes, held against a limit from above and from below.
    fn sides(signal: &str, more: &str, data: &[u8], limit: f64) -> (Side, Side) {
        let d = Dbc::read(format!("BO_ 1 A: 8 X\n SG_ s : {signal} [0|0] \"V\" X\n{more}").as_bytes()).unwrap();
        let got = d.messages[0].decode(data);
        (side(&got.readings[0], limit, true), side(&got.readings[0], limit, false))
    }

    /// 2047 * 0.01 + 250 is 270.47, whatever the rounding of the computer makes of it, and 2048 steps are over it.
    #[test]
    fn a_value_on_the_limit_is_within_and_the_next_step_is_not() {
        let b = |raw: u16| raw.to_le_bytes();
        assert_eq!(sides("0|16@1+ (0.01,250)", "", &b(2047), 270.47), (Side::Within, Side::Within));
        assert_eq!(sides("0|16@1+ (0.01,250)", "", &b(2048), 270.47), (Side::Beyond, Side::Within));
        assert_eq!(sides("0|16@1+ (0.01,250)", "", &b(2046), 270.47), (Side::Within, Side::Beyond));
        // 0.1 * 3 is 0.30000000000000004 in 64 bits.
        assert_eq!(sides("0|16@1+ (0.1,0)", "", &b(3), 0.3), (Side::Within, Side::Within));
    }

    /// 2^63 + 1 does not fit into 64 bits of a float, so it cannot be told from 2^63.
    #[test]
    fn a_value_that_cannot_be_told_from_the_limit_is_unsure() {
        let v = (1u64 << 63) + 2048;
        assert_eq!(sides("0|64@1+ (1,0)", "", &v.to_le_bytes(), (1u64 << 63) as f64).0, Side::Unsure);
        // 0.1 in 32 bits is 0.100000001490116: over 0.1 only by its own rounding.
        assert_eq!(sides("0|32@1- (1,0)", "SIG_VALTYPE_ 1 s : 1;\n", &0.1f32.to_le_bytes(), 0.1).0, Side::Unsure);
        assert_eq!(sides("0|32@1- (1,0)", "SIG_VALTYPE_ 1 s : 1;\n", &0.1001f32.to_le_bytes(), 0.1).0, Side::Beyond);
    }

    #[test]
    fn a_name_can_say_that_there_is_no_value() {
        for (name, want) in [("Not available", (true, false)), ("SNA", (true, false)), ("n/a", (true, false)), ("SignalInvalid", (true, false)), ("Sensor fault", (false, true)), ("Error", (false, true)), ("No error", (false, false)), ("Running", (false, false)), ("Off", (false, false)), ("Default", (false, false)), ("Snapshot", (false, false))] {
            assert_eq!(says(name), want, "{name}");
        }
    }

    #[test]
    fn a_signal_is_named_with_its_message_when_two_have_it() {
        let d = Dbc::read(b"BO_ 1 A: 8 X\n SG_ s : 0|8@1+ (1,0) [0|0] \"\" X\n SG_ t : 8|8@1+ (1,0) [0|0] \"\" X\nBO_ 2 B: 8 X\n SG_ s : 0|8@1+ (1,0) [0|0] \"\" X\n").unwrap();
        assert_eq!((find(&d, "t"), find(&d, "A.t"), find(&d, "B.s")), (Ok((0, 1)), Ok((0, 1)), Ok((1, 0))));
        assert!(find(&d, "s").unwrap_err().contains("2 signals") && find(&d, "B.t").is_err());
    }
}

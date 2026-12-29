//! Where a device spends its power: the same current trace as `battery`, split by named state, biggest first.
//!
//! The states come in one of two ways:
//! - `--states FILE`, a CSV of time ranges: `state,start (ms),end (ms)`. A state may have many ranges. Ranges may not overlap, and
//!   may not reach outside the trace; both are refused with their line. A time the ranges do not cover is shown as `(no state)`
//!   and not dropped. The unit of the times is in their headings or `--time-unit`.
//! - `--state-col NAME`, a column of the trace itself: the state of a row holds until the next row.
//!
//! For each state: the charge (mA s, and in mAh), its share of the whole charge of the trace, the time spent in it, and the energy
//! (mJ) when the supply voltage is given with `--voltage` (a steady supply is taken: that is what it says). The whole trace is used,
//! not only the cycles that `battery` used for the life.
//!
//! Limits, one `--limit` for each: `"radio <= 30%"` (the share of the charge) or `"radio <= 15uA"` (what the state adds to the
//! average current of the trace). Exactly at the limit passes. In a trace with missing samples no limit is judged. A state that is not in the states, or a trace with no charge, is Not
//! checked. A limit is never given twice for the same state and kind.

use crate::battery::{Trace, charge, lacks, percent, to_ma};
use crate::field::{self, Line, Opts, answer, short, show, show_ps, verdict};

struct Row {
    name: String,
    mas: f64,
    ps: i128,
}

fn add(rows: &mut Vec<Row>, name: &str, mas: f64, ps: i128) {
    match rows.iter_mut().find(|r| r.name == name) {
        Some(r) => {
            r.mas += mas;
            r.ps += ps;
        }
        None => rows.push(Row { name: name.to_string(), mas, ps }),
    }
}

fn ranges(path: &str, tr: &Trace, o: &Opts) -> Result<Vec<Row>, String> {
    let name = field::name_of(path);
    let t = field::table(&field::read_text(path)?, &name)?;
    let sc = t.column("the state", None, &["state"])?;
    let (a, b) = (t.column("the start", None, &["start"])?, t.column("the end", None, &["end"])?);
    let known = ["s", "ms", "us", "ns"];
    let (ua, ub) = (field::head_unit(&t.head[a], &known), field::head_unit(&t.head[b], &known));
    if ua != ub {
        return Err(format!("{name}: the headings {} and {} do not name the same unit", t.head[a], t.head[b]));
    }
    let unit = match (ua, o.one("time-unit")?) {
        (Some(h), Some(g)) if h != g => return Err(format!("{name}: the headings say {h} and --time-unit says {g}")),
        (Some(h), _) => h,
        (None, Some(g)) => g.to_string(),
        (None, None) => return Err(format!("{name}: the time unit is not named: write it in the headings, such as \"start (ms)\", or give --time-unit")),
    };
    let places = field::time_places(&unit).ok_or_else(|| format!("{name}: the unit {unit} is not known"))?;
    let (t0, t1) = (tr.t[0], tr.t[tr.t.len() - 1]);
    let mut all: Vec<(i128, i128, usize, String)> = vec![];
    for (n, row) in &t.rows {
        let start = field::fixed(&row[a], places).map_err(|m| format!("{name}: line {n}: start: {m}"))?;
        let end = field::fixed(&row[b], places).map_err(|m| format!("{name}: line {n}: end: {m}"))?;
        if end <= start {
            return Err(format!("{name}: line {n}: the range ends at or before its start"));
        }
        if start < t0 || end > t1 {
            return Err(format!("{name}: line {n}: the range {} to {} is not inside the trace ({} to {})", show_ps(start), show_ps(end), show_ps(t0), show_ps(t1)));
        }
        if row[sc].is_empty() {
            return Err(format!("{name}: line {n}: the state is empty"));
        }
        all.push((start, end, *n, row[sc].clone()));
    }
    all.sort();
    for w in all.windows(2) {
        if w[1].0 < w[0].1 {
            return Err(format!("{name}: line {}: this range starts before the range of line {} ends. Ranges may not overlap", w[1].2, w[0].2));
        }
    }
    let mut rows = vec![];
    let mut covered = 0i128;
    for (s, e, _, st) in &all {
        add(&mut rows, st, charge(tr, *s, *e), e - s);
        covered += e - s;
    }
    let rest = (t1 - t0) - covered;
    if rest > 0 {
        let assigned: f64 = rows.iter().map(|r| r.mas).sum();
        add(&mut rows, "(no state)", (charge(tr, t0, t1) - assigned).max(0.0), rest);
    }
    Ok(rows)
}

enum Cap {
    Share(f64),
    Current(f64),
}

fn limit(text: &str) -> Result<(String, Cap), String> {
    let how = || format!("--limit \"{text}\": write it as NAME <= 30% or NAME <= 15uA");
    let (name, right) = text.split_once("<=").ok_or_else(how)?;
    let (name, right) = (name.trim(), right.trim());
    if name.is_empty() || right.is_empty() {
        return Err(how());
    }
    if right.ends_with('%') {
        let p = percent("--limit", right)?;
        if p < 0.0 {
            return Err(format!("--limit \"{text}\" is below zero"));
        }
        return Ok((name.to_string(), Cap::Share(p)));
    }
    let (n, u) = field::num_unit(right);
    let v = field::float(&n).map_err(|e| format!("--limit \"{text}\": {e}"))?;
    let ma = to_ma(v, &u).ok_or_else(|| format!("--limit \"{text}\": the unit \"{u}\" is not %, A, mA, uA or nA"))?;
    if ma < 0.0 {
        return Err(format!("--limit \"{text}\" is below zero"));
    }
    Ok((name.to_string(), Cap::Current(ma)))
}

pub fn analyse(tr: &Trace, o: &Opts, volts: Option<f64>, total_mas: f64, span: f64) -> Result<(Vec<(String, String)>, Vec<Line>, Vec<String>), String> {
    let mut rows: Vec<Row> = vec![];
    match (o.one("states")?, &tr.states) {
        (Some(path), None) => rows = ranges(path, tr, o)?,
        (None, Some(st)) => {
            for j in 0..tr.t.len() - 1 {
                add(&mut rows, &st[j], charge(tr, tr.t[j], tr.t[j + 1]), tr.t[j + 1] - tr.t[j]);
            }
        }
        _ => return Err("give --states FILE or --state-col NAME, one of the two".into()),
    }
    rows.sort_by(|a, b| b.mas.total_cmp(&a.mas).then_with(|| a.name.cmp(&b.name)));
    let mut facts = vec![];
    for r in &rows {
        let share = if total_mas > 0.0 { format!("{} % of the charge", short(100.0 * r.mas / total_mas)) } else { "no charge in the trace".to_string() };
        let energy = volts.map_or(String::new(), |v| format!(", {} mJ", short(r.mas * v)));
        facts.push((format!("state {}", r.name), format!("{share}; {} mA s ({} mAh); {} in the state{energy}", short(r.mas), short(r.mas / 3600.0), show_ps(r.ps))));
    }
    if volts.is_none() {
        facts.push(("energy".to_string(), "not given: no --voltage, so only the charge is shown (shares are the same for a steady supply)".to_string()));
    }
    // A share is of the whole charge and a current is over the whole time, so a hole anywhere in the trace leaves both open.
    let missing = lacks(tr, tr.t[0], tr.t[tr.t.len() - 1]).map(|l| l.0);
    if let Some(why) = &missing {
        facts.push(("missing samples".to_string(), format!("{why}; the charge there is a guess, a straight line between two samples")));
    }
    let mut lines = vec![];
    let mut seen: Vec<(String, bool)> = vec![];
    for text in o.many("limit") {
        let (name, cap) = limit(text)?;
        let share_kind = matches!(cap, Cap::Share(_));
        if seen.contains(&(name.clone(), share_kind)) {
            return Err(format!("--limit \"{text}\": {name} has a limit of this kind already"));
        }
        seen.push((name.clone(), share_kind));
        let what = format!("State {name}, {}", if share_kind { "share of the charge" } else { "current added" });
        let Some(r) = rows.iter().find(|r| r.name == name) else {
            lines.push(Line::open(&what, format!("this trace has no state {name} (it has {})", rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", "))));
            continue;
        };
        if total_mas <= 0.0 {
            lines.push(Line::open(&what, "the trace has no charge, so there is no share to judge"));
            continue;
        }
        if let Some(why) = &missing {
            lines.push(Line::open(&what, why.as_str()));
            continue;
        }
        match cap {
            Cap::Share(l) => {
                let v = 100.0 * r.mas / total_mas;
                let ok = v <= l;
                let note = if ok { format!("{} % to spare of {} %", short(l - v), short(l)) } else { format!("{} % over {} %", short(v - l), short(l)) };
                lines.push(Line::new(verdict(&what, Some(v), format!("{} %", show(v, l)), None, Some(l), "%", answer(ok)), note));
            }
            Cap::Current(l) => {
                let v = r.mas / span;
                let ok = v <= l;
                let note = if ok { format!("{} mA to spare of {} mA", short(l - v), short(l)) } else { format!("{} mA over {} mA", short(v - l), short(l)) };
                lines.push(Line::new(verdict(&what, Some(v), format!("{} mA", show(v, l)), None, Some(l), "mA", answer(ok)), note));
            }
        }
    }
    let notes = vec!["states use the whole trace; each state's charge is the trapezoid area inside its time (a state column holds from its row to the next); energy is charge times the stated steady voltage".to_string()];
    Ok((facts, lines, notes))
}

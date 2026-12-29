//! Battery life from a current trace: `kernel-cli battery TRACE.csv --capacity 100mAh --derate 80% --self-discharge 2%/year
//! --cycle 10s --life 40h`.
//!
//! ```text
//! time (s),current (mA)
//! 0,1
//! 2,1
//! 2.5,21
//! ```
//!
//! The trace is a CSV with a time and a current. Both units come from the headings (`time (ms)`, `current_uA`) or from
//! `--time-unit` (s, ms, us, ns) and `--current-unit` (A, mA, uA, nA); neither is guessed. The columns are the ones whose heading
//! starts with `time` and `current`, or are named with `--time-col` and `--current-col`. Times must rise. A current below zero
//! is refused: this reads a draw.
//!
//! Method, in the open:
//! - The charge is the area under the current, by the trapezoid rule on the samples as they are, so uneven sample times are fine.
//!   A peak shorter than the time between two samples is not in a trace and so not in the answer.
//! - A trace with missing samples gives Not checked: a step longer than three usual ones is a hole, and what the board drew in it
//!   is not known. It still fails when what was seen is too much already. A profile that a person wrote down, fewer than 16 points
//!   at uneven times, is taken as its corners with straight lines between them.
//! - A trace is one or more whole duty cycles, and the person says how long a cycle is (`--cycle`). The first sample is taken as
//!   the start of a cycle. The first whole cycles of the trace are used, cut where a cycle ends (the current there is read on the
//!   line between its two samples), and what is left over is left out and said. A trace shorter than one cycle gives Not checked,
//!   and so does a run with no `--cycle`: nothing says that the trace is the whole of the duty.
//! - Usable capacity is the rated one (`--capacity`, in mAh, Ah or uAh) times `--derate` (in %, above 0 up to 100: cold, cutoff
//!   voltage, age). Self discharge (`--self-discharge 2%/year`, also `/month` and `/day`; give `0%/year` when there is none) is a
//!   part of the rated capacity lost in the time, taken as a steady current: it is not compounding. A year is 365.25 days.
//! - Life is the usable capacity divided by the average current of the cycles plus the self discharge current. It is held against
//!   `--life` (h, d or y): at least that long passes, exactly that long passes.
//! - Nothing that is not stated is taken: the capacity, the derating and the self discharge must all be given.
//!
//! With `--states FILE` or `--state-col NAME` the same trace is also split by state (see `power_states`).
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use quarter_report::gaps;

use crate::field::{self, Line, Opts, Out, answer, short, show, show_ps, verdict};
use crate::power_states;

pub const USAGE: &str = "kernel-cli battery TRACE.csv --capacity 100mAh --derate 80% --self-discharge 2%/year --cycle 10s --life 5y [--states FILE | --state-col NAME] [--voltage 3.3V] [--limit \"radio <= 30%\"] [--json]\n\n  TRACE          CSV with a time and a current, units in the headings (or --time-unit, --current-unit)\n  --capacity     rated capacity, with its unit (mAh, Ah, uAh)\n  --derate       the part of it that is usable, in % (above 0, up to 100)\n  --self-discharge  the part of the rated capacity lost in a time, such as 2%/year (0%/year when none)\n  --cycle        how long one duty cycle is; the trace must hold at least one whole cycle\n  --life         the life that is required (h, d, y)\n  --states       CSV of state, start, end: where the energy goes (or --state-col: a column of the trace)\n  --voltage      the supply voltage, to give energy in each state\n  --limit        a limit for a state: \"radio <= 30%\" (share of the charge) or \"radio <= 15uA\" (what it adds to the average)\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub const HOURS_PER_YEAR: f64 = 8766.0;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// A trace of current: times in picoseconds, currents in mA.
pub struct Trace {
    pub t: Vec<i128>,
    pub i: Vec<f64>,
    pub lines: Vec<usize>,
    pub states: Option<Vec<String>>,
    pub time_unit: String,
}

pub fn to_ma(v: f64, unit: &str) -> Option<f64> {
    match unit {
        "A" => Some(v * 1000.0),
        "mA" => Some(v),
        "uA" | "µA" | "μA" => Some(v / 1000.0),
        "nA" => Some(v / 1_000_000.0),
        _ => None,
    }
}

const CURRENT_UNITS: [&str; 6] = ["A", "mA", "uA", "µA", "μA", "nA"];

pub fn read_trace(path: &str, o: &Opts) -> Result<Trace, String> {
    let name = field::name_of(path);
    let t = field::table(&field::read_text(path)?, &name)?;
    let tc = t.column("the time", o.one("time-col")?, &["time"])?;
    let cc = t.column("the current", o.one("current-col")?, &["current"])?;
    let sc = o.one("state-col")?.map(|n| t.column("the state", Some(n), &[])).transpose()?;
    if tc == cc || sc.is_some_and(|s| s == tc || s == cc) {
        return Err("the time, the current and the state must be three columns".into());
    }
    let tu = unit(field::head_unit(&t.head[tc], &["s", "ms", "us", "ns"]), o.one("time-unit")?, &t.head[tc], "--time-unit", "s, ms, us, ns")?;
    let cu = unit(field::head_unit(&t.head[cc], &CURRENT_UNITS), o.one("current-unit")?, &t.head[cc], "--current-unit", "A, mA, uA, nA")?;
    if field::time_places(&tu).is_none() || to_ma(1.0, &cu).is_none() {
        return Err(format!("the unit {tu} or {cu} is not known"));
    }
    let places = field::time_places(&tu).unwrap_or(0);
    let (mut ts, mut is, mut lines, mut states) = (vec![], vec![], vec![], vec![]);
    for (n, row) in &t.rows {
        let time = field::fixed(&row[tc], places).map_err(|m| format!("{name}: line {n}: time: {m}"))?;
        if let Some(last) = ts.last().filter(|l| time <= **l) {
            return Err(format!("{name}: line {n}: this time is not after the one before ({} against {}). Times must rise", show_ps(time), show_ps(*last)));
        }
        let cur = field::float(&row[cc]).map_err(|m| format!("{name}: line {n}: current: {m}"))?;
        if cur < 0.0 {
            return Err(format!("{name}: line {n}: the current is below zero. This reads a draw: give the current that the battery delivers"));
        }
        ts.push(time);
        is.push(to_ma(cur, &cu).unwrap_or(0.0));
        lines.push(*n);
        if let Some(s) = sc {
            if row[s].is_empty() {
                return Err(format!("{name}: line {n}: the state is empty"));
            }
            states.push(row[s].clone());
        }
    }
    if ts.len() < 2 {
        return Err(format!("{name}: a trace needs two samples at least"));
    }
    Ok(Trace { t: ts, i: is, lines, states: sc.map(|_| states), time_unit: tu })
}

fn unit(from_head: Option<String>, given: Option<&str>, head: &str, opt: &str, known: &str) -> Result<String, String> {
    match (from_head, given) {
        (Some(h), Some(g)) if h != g => Err(format!("the heading {head} says {h} and {opt} says {g}")),
        (Some(h), _) => Ok(h),
        (None, Some(g)) => Ok(g.to_string()),
        (None, None) => Err(format!("the unit of {head} is not named. Write it in the heading, such as \"{head} ({})\", or give {opt} ({known})", known.split(',').next().unwrap_or(""))),
    }
}

/// The charge from `a` to `b` (picoseconds, inside the trace), in mA seconds: the trapezoid rule, with the current at a
/// cut read on the line between its two samples.
pub fn charge(tr: &Trace, a: i128, b: i128) -> f64 {
    let at = |j: usize, x: i128| -> f64 {
        let (t0, t1) = (tr.t[j], tr.t[j + 1]);
        if x == t0 { tr.i[j] } else if x == t1 { tr.i[j + 1] } else { tr.i[j] + (tr.i[j + 1] - tr.i[j]) * ((x - t0) as f64 / (t1 - t0) as f64) }
    };
    let mut sum = 0.0;
    for j in 0..tr.t.len() - 1 {
        let (lo, hi) = (a.max(tr.t[j]), b.min(tr.t[j + 1]));
        if hi > lo {
            sum += (at(j, lo) + at(j, hi)) / 2.0 * ((hi - lo) as f64 / 1e12);
        }
    }
    sum
}

/// The holes of a trace that take something away from `a` to `b` (picoseconds): from the last sample before to the first one
/// after. None in a profile written down by hand.
fn holes(tr: &Trace, a: i128, b: i128) -> Vec<(i128, i128)> {
    let time: Vec<f64> = tr.t.iter().map(|t| *t as f64 / 1e12).collect();
    if gaps::by_hand(&time) {
        return vec![];
    }
    let found = gaps::holes(&time);
    tr.t.windows(2).zip(time.windows(2)).filter(|(p, s)| p[0] < b && p[1] > a && found.iter().any(|h| h.from == s[0])).map(|(p, _)| (p[0], p[1])).collect()
}

/// What `a` to `b` lacks, and the charge of the samples that are there: the current is never below zero, so the real one is
/// this much at the least. None when nothing is missing.
pub fn lacks(tr: &Trace, a: i128, b: i128) -> Option<(String, f64)> {
    let all = holes(tr, a, b);
    let (from, to) = *all.first()?;
    let lost: f64 = all.iter().map(|h| charge(tr, a.max(h.0), b.min(h.1))).sum();
    let more = if all.len() > 1 { format!(" (the first of {} holes)", all.len()) } else { String::new() };
    Some((format!("the trace has no sample from {} to {}, so what the board drew there is not known{more}", show_ps(from), show_ps(to)), (charge(tr, a, b) - lost).max(0.0)))
}

pub fn percent(name: &str, s: &str) -> Result<f64, String> {
    let t = s.trim().strip_suffix('%').ok_or_else(|| format!("{name}: {s} needs a % sign"))?;
    field::float(t).map_err(|e| format!("{name}: {e}"))
}

fn capacity(s: &str) -> Result<f64, String> {
    let (n, u) = field::num_unit(s);
    let v = field::float(&n).map_err(|e| format!("--capacity: {e}"))?;
    let f = match u.as_str() {
        "mAh" => v,
        "Ah" => v * 1000.0,
        "uAh" | "µAh" | "μAh" => v / 1000.0,
        _ => return Err(format!("--capacity: \"{s}\" needs a unit: mAh, Ah or uAh")),
    };
    if f <= 0.0 { Err("--capacity is not above zero".into()) } else { Ok(f) }
}

/// A part of the rated capacity lost in a year, from "2%/year".
fn self_discharge(s: &str) -> Result<f64, String> {
    let (p, per) = s.split_once('/').ok_or_else(|| format!("--self-discharge: \"{s}\" needs a time: 2%/year, 1%/month or 0.1%/day. Give 0%/year when there is none"))?;
    let pct = percent("--self-discharge", p)?;
    if !(0.0..=100.0).contains(&pct) {
        return Err("--self-discharge is a part between 0 % and 100 %".into());
    }
    let years = match per.trim() {
        "year" | "y" => 1.0,
        "month" => 1.0 / 12.0,
        "day" => 1.0 / 365.25,
        other => return Err(format!("--self-discharge: the time \"{other}\" is not year, month or day")),
    };
    Ok(pct / 100.0 / years)
}

/// A life in hours, from "40h", "1.5d" or "5y".
fn life_hours(s: &str) -> Result<f64, String> {
    let (n, u) = field::num_unit(s);
    let v = field::float(&n).map_err(|e| format!("--life: {e}"))?;
    let h = match u.as_str() {
        "h" => v,
        "d" => v * 24.0,
        "y" => v * HOURS_PER_YEAR,
        _ => return Err(format!("--life: \"{s}\" needs a unit: h, d or y")),
    };
    if h <= 0.0 { Err("--life is not above zero".into()) } else { Ok(h) }
}

/// A time in the way a person reads it: hours below 3 days, days below 2 years, else years. The scale is in hours.
fn natural(hours: f64) -> (f64, &'static str) {
    if hours < 72.0 { (1.0, "h") } else if hours < 2.0 * HOURS_PER_YEAR { (24.0, "d") } else { (HOURS_PER_YEAR, "y") }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["capacity", "derate", "self-discharge", "cycle", "life", "states", "state-col", "voltage", "limit", "time-unit", "current-unit", "time-col", "current-col"], &["json"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let tr = read_trace(file, &o)?;
    let with_life = ["capacity", "derate", "self-discharge", "cycle", "life"].iter().any(|n| o.one(n).ok().flatten().is_some());
    let with_states = o.one("states")?.is_some() || tr.states.is_some();
    if o.one("states")?.is_some() && tr.states.is_some() {
        return Err("--states and --state-col are two ways to say the same: give one".into());
    }
    if !with_life && !with_states {
        return Err(format!("nothing is asked for. Give --capacity, --derate and --self-discharge for a life, or --states or --state-col for where the energy goes\n\n{USAGE}"));
    }
    let (mut lines, mut facts, mut notes) = (vec![], vec![], vec![]);
    let (t0, t1) = (tr.t[0], tr.t[tr.t.len() - 1]);
    let (all_mas, span) = (charge(&tr, t0, t1), (t1 - t0) as f64 / 1e12);
    let peak = tr.i.iter().copied().fold(0.0f64, f64::max);
    let gaps: Vec<i128> = tr.t.windows(2).map(|w| w[1] - w[0]).collect();
    facts.push(("samples".to_string(), format!("{}, from {} to {}; the time between two is {} at the least and {} at the most", tr.t.len(), show_ps(t0), show_ps(t1), show_ps(gaps.iter().copied().min().unwrap_or(0)), show_ps(gaps.iter().copied().max().unwrap_or(0)))));
    facts.push(("average current of the whole trace".to_string(), format!("{} mA, peak sample {} mA", short(all_mas / span), short(peak))));

    if with_life {
        let missing: Vec<&str> = ["capacity", "derate", "self-discharge"].into_iter().filter(|n| o.one(n).ok().flatten().is_none()).collect();
        if !missing.is_empty() {
            return Err(format!("to work out a life, --{} {} also needed. Nothing is assumed: give --self-discharge 0%/year when there is none and --derate 100% when none applies\n\n{USAGE}", missing.join(", --"), if missing.len() == 1 { "is" } else { "are" }));
        }
        let rated = capacity(o.need("capacity", USAGE)?)?;
        let derate = percent("--derate", o.need("derate", USAGE)?)?;
        if !(derate > 0.0 && derate <= 100.0) {
            return Err("--derate is above 0 % and at most 100 %".into());
        }
        let sd_year = self_discharge(o.need("self-discharge", USAGE)?)?;
        let required = o.one("life")?.map(life_hours).transpose()?;
        let usable = rated * derate / 100.0;
        let i_sd = rated * sd_year / HOURS_PER_YEAR;
        facts.push(("usable capacity".to_string(), format!("{} mAh ({} mAh rated, {} % usable)", short(usable), short(rated), short(derate))));
        facts.push(("self discharge".to_string(), format!("{} mA, as a steady current", short(i_sd))));
        // One or more whole cycles.
        let cycle = o.one("cycle")?.map(|c| field::time_pos("--cycle", c)).transpose()?;
        let what = "Battery life";
        match cycle {
            None => lines.push(Line::open(what, "the trace is not known to cover whole duty cycles. Name the length of one cycle with --cycle")),
            Some(c) if t1 - t0 < c => lines.push(Line::open(what, format!("the trace covers {} and a duty cycle is {}: it does not cover a whole cycle", show_ps(t1 - t0), show_ps(c)))),
            Some(c) => {
                let k = (t1 - t0) / c;
                let end = t0 + k * c;
                let mas = charge(&tr, t0, end);
                let secs = (k * c) as f64 / 1e12;
                let i_avg = mas / secs;
                let left = t1 - end;
                facts.push(("duty cycles used".to_string(), format!("{k} of {}{}", show_ps(c), if left > 0 { format!("; the last {} of the trace is not a whole cycle and was left out", show_ps(left)) } else { String::new() })));
                facts.push(("average current of the cycles".to_string(), format!("{} mA; {} mA s in a cycle", short(i_avg), short(mas / k as f64))));
                let total = i_avg + i_sd;
                if total <= 0.0 {
                    lines.push(Line::open(what, "the average current is zero: the trace shows no draw, so no life can be worked out"));
                } else {
                    let hours = usable / total;
                    let (scale, unit) = natural(hours);
                    facts.push(("total current".to_string(), format!("{} mA", short(total))));
                    let lacks = lacks(&tr, t0, end);
                    // With nothing drawn in the hole the life would be the longest it can be.
                    let longest = lacks.as_ref().map(|(_, seen)| usable / (seen / secs + i_sd));
                    match (required, lacks) {
                        (Some(r), Some((why, _))) => match longest.filter(|h| *h < r) {
                            Some(h) => lines.push(Line::new(verdict(what, Some(h), format!("at most {} {unit}", show(h / scale, r / scale)), Some(r), None, "h", answer(false)), format!("{} {unit} short of the {} {unit} that is required, even with nothing drawn where samples are missing: {why}", short((r - h) / scale), short(r / scale)))),
                            None => lines.push(Line::open(what, why)),
                        },
                        (None, Some((why, _))) => lines.push(Line::open(what, format!("no --life was given, and {why}"))),
                        (None, None) => lines.push(Line::open(what, format!("no --life was given. The life is {} {unit}", short(hours / scale)))),
                        (Some(r), None) => {
                            let ok = hours >= r;
                            let (a, b) = (hours / scale, r / scale);
                            let found = format!("{} {unit}", show(a, b));
                            let note = if ok { format!("{} {unit} more than the {} {unit} that is required", short(a - b), short(b)) } else { format!("{} {unit} short of the {} {unit} that is required", short(b - a), short(b)) };
                            lines.push(Line::new(verdict(what, Some(hours), found, Some(r), None, "h", answer(ok)), note));
                        }
                    }
                }
            }
        }
        notes.push(format!("charge by the trapezoid rule on the samples; life = usable capacity / (average current + self discharge); a year is 365.25 days; self discharge is a steady current, not compounding; the first sample starts a cycle; a peak between two samples is not seen"));
    }
    if with_states {
        let volts = o.one("voltage")?.map(voltage).transpose()?;
        let (f, l, n) = power_states::analyse(&tr, &o, volts, all_mas, span)?;
        facts.extend(f);
        lines.extend(l);
        notes.extend(n);
    } else if o.one("voltage")?.is_some() || !o.many("limit").is_empty() {
        return Err("--voltage and --limit are for the states: give --states or --state-col".into());
    }
    let out = Out { title: format!("Battery {}", field::name_of(file)), head: vec![format!("Time in {}; current as the trace gives it, read in mA.", tr.time_unit)], facts, lines, notes, differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

fn voltage(s: &str) -> Result<f64, String> {
    let (n, u) = field::num_unit(s);
    let v = field::float(&n).map_err(|e| format!("--voltage: {e}"))?;
    let volts = match u.as_str() {
        "V" => v,
        "mV" => v / 1000.0,
        _ => return Err(format!("--voltage: \"{s}\" needs a unit: V or mV")),
    };
    if volts <= 0.0 { Err("--voltage is not above zero".into()) } else { Ok(volts) }
}

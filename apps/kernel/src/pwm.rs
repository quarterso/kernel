//! PWM and motor driver settings against the limits of the data sheet, which the person types:
//! `kernel-cli pwm-check --timer-clock 72MHz --period-counts 3600 --dead-time 200ns --duty-min 5% --duty-max 95% --duty-steps 3600
//!   --min-frequency 15kHz --max-frequency 25kHz --min-dead-time 150ns --min-pulse 300ns --min-resolution-bits 10`
//!
//! Nothing about a chip or a driver is known here: every number comes from the command line, with its unit.
//!
//! The settings: `--timer-clock` is the clock that the counter counts, `--period-counts` the counts in one whole PWM period (for edge
//! aligned counting the auto-reload value plus one, for center aligned counting up and down: ask the manual, it is not guessed),
//! `--dead-time` the dead time that the hardware ends up with (worked out from its register, as the manual says),
//! `--duty-min` and `--duty-max` the smallest and the largest duty the software lets through, `--duty-steps` the number of
//! different duty values the timer can give.
//!
//! The limits, each one a line; a limit is held only when it is given, and is Not checked when what it needs is missing:
//! - `--min-frequency`, `--max-frequency`: the PWM frequency, timer clock / period counts.
//! - `--min-dead-time`, `--max-dead-time`: the dead time that was typed. `--max-dead-time-share` its share of the period, in %.
//! - `--min-pulse`: the shortest pulse that the driver accepts. Held against two pulses, both with the dead time taken off (each
//!   switch of a complementary pair is on for its part of the period less the dead time): the high side at `--duty-min`
//!   (duty x period - dead time) and the low side at `--duty-max` ((1 - duty) x period - dead time).
//! - `--min-resolution-bits`: the duty steps must be at least 2^bits.
//!
//! Every comparison is made with whole numbers (the period is a fraction of a picosecond count when it does not divide), so a
//! value exactly at its limit passes and one step past it fails. At least one limit is needed. A time is at most 1 s.
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::cmp::Ordering;

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli pwm-check --timer-clock 72MHz --period-counts 3600 [--dead-time 200ns] [--duty-min 5% --duty-max 95%] [--duty-steps 3600]\n                     [--min-frequency F] [--max-frequency F] [--min-dead-time T] [--max-dead-time T] [--max-dead-time-share P%]\n                     [--min-pulse T] [--min-resolution-bits N] [--json]\n\n  --timer-clock    the clock of the counter, with its unit (Hz, kHz, MHz, GHz)\n  --period-counts  the counts in one whole PWM period (from the manual: edge or center aligned)\n  --dead-time      the dead time the hardware gives, with its unit (0ns is allowed)\n  --duty-min, --duty-max   the smallest and largest duty the software lets through, in %\n  --duty-steps     the number of different duty values\n  the limits (at least one): the least and most of the data sheet, typed with units\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

const BIG: &str = "the numbers are too large to compare exactly";
const MAX_PS: i128 = 1_000_000_000_000;

#[derive(Clone, Copy)]
struct Q {
    n: i128,
    d: i128,
}

fn gcd(a: i128, b: i128) -> i128 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn q(n: i128, d: i128) -> Q {
    let g = gcd(n, d).max(1);
    Q { n: n / g, d: d / g }
}

impl Q {
    /// Against a whole number.
    fn against(self, k: i128) -> Result<Ordering, String> {
        let r = k.checked_mul(self.d).ok_or_else(|| BIG.to_string())?;
        Ok(self.n.cmp(&r))
    }
    fn minus(self, k: i128) -> Result<Q, String> {
        let r = k.checked_mul(self.d).ok_or_else(|| BIG.to_string())?;
        Ok(q(self.n.checked_sub(r).ok_or_else(|| BIG.to_string())?, self.d))
    }
    fn f(self) -> f64 {
        self.n as f64 / self.d as f64
    }
    fn whole(self) -> Option<i128> {
        (self.n % self.d == 0).then_some(self.n / self.d)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Time,
    Freq,
}

fn about_ps(v: f64) -> String {
    let (unit, scale) = [("s", 1e12), ("ms", 1e9), ("us", 1e6), ("ns", 1e3)].into_iter().find(|(_, s)| v.abs() >= *s).unwrap_or(("ps", 1.0));
    format!("about {} {unit}", field::short(v / scale))
}

fn show(v: Q, kind: Kind) -> String {
    match (v.whole(), kind) {
        (Some(w), Kind::Time) => field::show_ps(w),
        (Some(w), Kind::Freq) => field::show_mhz(w),
        (None, Kind::Time) => about_ps(v.f()),
        (None, Kind::Freq) => format!("about {} Hz", field::short(v.f() / 1000.0)),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Most,
    Least,
}

/// A value against a limit written as a whole number of picoseconds or millihertz.
fn held(what: &str, v: Q, kind: Kind, side: Side, limit: i128, extra: &str) -> Result<Line, String> {
    let ord = v.against(limit)?;
    let ok = if side == Side::Most { ord != Ordering::Greater } else { ord != Ordering::Less };
    let gap = v.minus(limit)?;
    let gap = Q { n: gap.n.abs(), d: gap.d };
    let note = if ord == Ordering::Equal {
        "exactly at the limit".to_string()
    } else if ok {
        format!("{} to spare", show(gap, kind))
    } else if side == Side::Most {
        format!("{} over", show(gap, kind))
    } else {
        format!("{} under", show(gap, kind))
    };
    let (least, most) = if side == Side::Most { (None, Some(limit as f64)) } else { (Some(limit as f64), None) };
    let unit = if kind == Kind::Time { "ps" } else { "mHz" };
    Ok(Line::new(verdict(what, Some(v.f()), format!("{}{extra}", show(v, kind)), least, most, unit, answer(ok)), note))
}

fn clock(name: &str, s: &str) -> Result<i128, String> {
    let v = field::freq(s).map_err(|e| format!("{name}: {e}"))?;
    if v <= 0 {
        return Err(format!("{name}: {s} is not above zero"));
    }
    if v > 100_000_000_000_000 {
        return Err(format!("{name}: {s} is above 100 GHz"));
    }
    Ok(v)
}

/// A time in picoseconds, at most 1 s. `zero` says whether 0 is allowed.
fn time(name: &str, s: &str, zero: bool) -> Result<i128, String> {
    let v = field::time(s).map_err(|e| format!("{name}: {e}"))?;
    if v < 0 || (v == 0 && !zero) {
        return Err(format!("{name}: {s} is not above zero"));
    }
    if v > MAX_PS {
        return Err(format!("{name}: {s} is above 1 s"));
    }
    Ok(v)
}

/// A percent from 0 to 100, as millionths of a percent.
fn percent(name: &str, s: &str) -> Result<i128, String> {
    let (n, u) = field::num_unit(s);
    if u != "%" {
        return Err(format!("{name}: \"{s}\" must be a number with %, such as 5%"));
    }
    let v = field::fixed(&n, 6).map_err(|e| format!("{name}: \"{s}\": {e}"))?;
    if !(0..=100_000_000).contains(&v) {
        return Err(format!("{name}: {s} is not between 0% and 100%"));
    }
    Ok(v)
}

fn count(name: &str, s: &str, lo: i128, hi: i128) -> Result<i128, String> {
    let v = field::fixed(s, 0).map_err(|e| format!("{name}: {e}"))?;
    if v < lo || v > hi {
        return Err(format!("{name}: {s} is not between {lo} and {hi}"));
    }
    Ok(v)
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let valued = ["timer-clock", "period-counts", "dead-time", "duty-min", "duty-max", "duty-steps", "min-frequency", "max-frequency", "min-dead-time", "max-dead-time", "max-dead-time-share", "min-pulse", "min-resolution-bits"];
    let o = field::opts(args, &valued, &["json"], USAGE)?;
    if !o.pos.is_empty() {
        return Err(format!("{} is not an option. Everything is typed with --name value\n\n{USAGE}", o.pos[0]));
    }
    let tc = clock("--timer-clock", o.need("timer-clock", USAGE)?)?;
    let counts = count("--period-counts", o.need("period-counts", USAGE)?, 1, 1 << 32)?;
    let dead = o.one("dead-time")?.map(|v| time("--dead-time", v, true)).transpose()?;
    let dmin = o.one("duty-min")?.map(|v| percent("--duty-min", v)).transpose()?;
    let dmax = o.one("duty-max")?.map(|v| percent("--duty-max", v)).transpose()?;
    if let (Some(a), Some(z)) = (dmin, dmax) {
        if a > z {
            return Err("--duty-min is above --duty-max".into());
        }
    }
    let steps = o.one("duty-steps")?.map(|v| count("--duty-steps", v, 2, 1 << 32)).transpose()?;
    let min_f = o.one("min-frequency")?.map(|v| clock("--min-frequency", v)).transpose()?;
    let max_f = o.one("max-frequency")?.map(|v| clock("--max-frequency", v)).transpose()?;
    if let (Some(a), Some(z)) = (min_f, max_f) {
        if a > z {
            return Err("--min-frequency is above --max-frequency".into());
        }
    }
    let min_d = o.one("min-dead-time")?.map(|v| time("--min-dead-time", v, false)).transpose()?;
    let max_d = o.one("max-dead-time")?.map(|v| time("--max-dead-time", v, false)).transpose()?;
    if let (Some(a), Some(z)) = (min_d, max_d) {
        if a > z {
            return Err("--min-dead-time is above --max-dead-time".into());
        }
    }
    let share = o.one("max-dead-time-share")?.map(|v| percent("--max-dead-time-share", v)).transpose()?;
    let min_pulse = o.one("min-pulse")?.map(|v| time("--min-pulse", v, false)).transpose()?;
    let min_bits = o.one("min-resolution-bits")?.map(|v| count("--min-resolution-bits", v, 1, 32)).transpose()?;
    if [min_f, max_f, min_d, max_d, share, min_pulse, min_bits].iter().all(Option::is_none) {
        return Err(format!("no limit was given: type at least one of the limits of the data sheet\n\n{USAGE}"));
    }

    // The period in picoseconds is counts x 10^15 / clock in millihertz.
    let period = q(counts.checked_mul(1_000_000_000_000_000).ok_or_else(|| BIG.to_string())?, tc);
    let freq = q(tc, counts);
    let mut facts = vec![
        ("timer clock".to_string(), field::show_mhz(tc)),
        ("period counts".to_string(), counts.to_string()),
        ("PWM frequency".to_string(), show(freq, Kind::Freq)),
        ("PWM period".to_string(), show(period, Kind::Time)),
        ("one count".to_string(), show(q(1_000_000_000_000_000, tc), Kind::Time)),
    ];
    if let Some(d) = dead {
        facts.push(("dead time".to_string(), field::show_ps(d)));
    }
    let mut lines = vec![];
    let need_dead = |what: &str| Line::open(what, "no --dead-time was given");
    if let Some(l) = min_f {
        lines.push(held(&format!("PWM frequency >= {}", field::show_mhz(l)), freq, Kind::Freq, Side::Least, l, "")?);
    }
    if let Some(l) = max_f {
        lines.push(held(&format!("PWM frequency <= {}", field::show_mhz(l)), freq, Kind::Freq, Side::Most, l, "")?);
    }
    if let Some(l) = min_d {
        let what = format!("Dead time >= {}", field::show_ps(l));
        lines.push(match dead {
            Some(d) => held(&what, q(d, 1), Kind::Time, Side::Least, l, "")?,
            None => need_dead(&what),
        });
    }
    if let Some(l) = max_d {
        let what = format!("Dead time <= {}", field::show_ps(l));
        lines.push(match dead {
            Some(d) => held(&what, q(d, 1), Kind::Time, Side::Most, l, "")?,
            None => need_dead(&what),
        });
    }
    if let Some(p) = share {
        let what = format!("Dead time share of the period <= {} %", field::show_micro(p));
        lines.push(match dead {
            Some(d) => {
                // share in millionths of a percent = dead / period x 10^8.
                let v = q(d.checked_mul(100_000_000).and_then(|x| x.checked_mul(period.d)).ok_or_else(|| BIG.to_string())?, period.n);
                let ord = v.against(p)?;
                let ok = ord != Ordering::Greater;
                let pct = v.f() / 1_000_000.0;
                let limit = p as f64 / 1_000_000.0;
                let note = if ord == Ordering::Equal { "exactly at the limit".to_string() } else if ok { format!("{} percentage points to spare", field::short((limit - pct).abs())) } else { format!("{} percentage points over", field::short((limit - pct).abs())) };
                Line::new(verdict(&what, Some(pct), format!("{} %", field::show(pct, limit)), None, Some(limit), "%", answer(ok)), note)
            }
            None => need_dead(&what),
        });
    }
    if let Some(l) = min_pulse {
        let items = [("High side pulse at --duty-min", dmin, false, "--duty-min"), ("Low side pulse at --duty-max", dmax, true, "--duty-max")];
        for (title, duty, low, flag) in items {
            let what = format!("{title} >= {}", field::show_ps(l));
            let (Some(duty), Some(dead)) = (duty, dead) else {
                lines.push(Line::open(&what, format!("{} was not given", if duty.is_none() { flag } else { "--dead-time" })));
                continue;
            };
            let part = if low { 100_000_000 - duty } else { duty };
            // part / 10^8 of the period, less the dead time: (part x n - dead x 10^8 x d) / (10^8 x d), in picoseconds.
            let top = part.checked_mul(period.n).and_then(|a| dead.checked_mul(100_000_000).and_then(|x| x.checked_mul(period.d)).and_then(|b| a.checked_sub(b))).ok_or_else(|| BIG.to_string())?;
            let bottom = period.d.checked_mul(100_000_000).ok_or_else(|| BIG.to_string())?;
            lines.push(held(&what, q(top, bottom), Kind::Time, Side::Least, l, "")?);
        }
    }
    if let Some(b) = min_bits {
        let what = format!("Duty resolution >= {b} bits");
        lines.push(match steps {
            Some(s) => {
                let need = 1i128 << b;
                let ok = s >= need;
                let note = if s == need { "exactly at the limit".to_string() } else if ok { format!("{} steps to spare of {need}", s - need) } else { format!("{} steps short of {need}", need - s) };
                Line::new(verdict(&what, Some(s as f64), format!("{s} steps, {} bits", field::short((s as f64).log2())), Some(need as f64), None, "steps", answer(ok)), note)
            }
            None => Line::open(&what, "no --duty-steps was given"),
        });
    }
    let out = Out {
        title: "PWM settings against the limits of the data sheet".to_string(),
        head: vec!["Every number is the one typed on the command line: no chip or driver is known here.".to_string()],
        facts,
        lines,
        notes: vec!["frequency = timer clock / period counts; each pulse is its part of the period less the dead time; comparisons are exact and a value at its limit passes".into()],
        differs: false,
    };
    Ok(field::finish(&out, o.flag("json")))
}

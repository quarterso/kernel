//! A clock tree and a baud divider against the values from the manual, which the person types:
//! `kernel-cli clocks --input 8MHz --step "/8" --step "*336" --step "/4" --target 80MHz --max-error 5%`
//! `kernel-cli clocks --input 12MHz --baud 38400 --oversampling 16 --divider-reg 20 --frac-bits 0 --max-baud-error 2.5% --reg-min 1 --reg-max 65535`
//!
//! No chip is known to this command, and no table is in it. Everything it needs comes from the command line, in the units written.
//!
//! The clock tree: the input clock goes through the steps in the order given. A step is `/N` (divide) or `*N` (multiply) with a
//! number above zero (decimals are read exactly, to three places). The clock after each step is shown, exactly when it is a whole
//! number of millihertz, else as "about". `--target` is the wanted clock at the end; its error is (end - target) / target. With
//! `--max-error` the error must not be larger in size: exactly at the limit passes, one step past it fails.
//!
//! The baud divider: baud = clock / (oversampling x divider), with divider = register / 2^frac-bits. The clock is the end of the
//! steps, or `--input` when there are none. `--divider-reg` is the register value (decimal or 0x hex) and `--frac-bits` the number
//! of fractional bits of the divider (0 for an integer divider; it is always asked for). Without `--divider-reg` the command
//! finds the register with the smallest error (the two neighbours of the ideal value; the lower on a tie) inside `--reg-min` and
//! `--reg-max` when they are given. The register range of the manual is typed, never assumed: without both `--reg-min` and
//! `--reg-max` the range line is Not checked. `--max-baud-error` is the limit of the baud error, as `--max-error` is of the tree.
//!
//! All comparisons are done with whole numbers, so nothing is rounded in a verdict. Limits that the manual gives for each stage
//! (the VCO range, the bus maximum) are not checked here.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::cmp::Ordering;

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli clocks --input 8MHz [--step \"/8\" --step \"*336\" ...] [--target 80MHz --max-error 5%]\n                  [--baud 115200 --oversampling 16 (--divider-reg R | --frac-bits N) [--frac-bits N] --max-baud-error 2% --reg-min 1 --reg-max 65535] [--json]\n\n  --input         the clock that goes in, with its unit (Hz, kHz, MHz, GHz)\n  --step          a step of the tree, /N or *N, in the order of the tree (write it in quotes)\n  --target        the wanted clock at the end of the tree\n  --max-error     the largest error of the end of the tree from the target, in % (such as 1% or 0.5%)\n  --baud          the wanted baud rate (a number of bits a second)\n  --oversampling  the samples per bit that the divider formula takes (from the manual)\n  --divider-reg   the divider register that is set; without it the best register is found\n  --frac-bits     the fractional bits of the divider (0 for an integer divider)\n  --max-baud-error  the largest baud error, in %\n  --reg-min, --reg-max  the allowed range of the divider register, from the manual\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

/// A frequency in millihertz as a fraction.
#[derive(Clone, Copy)]
struct Rat {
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

const BIG: &str = "the numbers are too large to compare exactly";

fn rat(n: i128, d: i128) -> Rat {
    let g = gcd(n, d).max(1);
    Rat { n: n / g, d: d / g }
}

impl Rat {
    fn mul(self, n: i128, d: i128) -> Result<Rat, String> {
        let nn = self.n.checked_mul(n).ok_or_else(|| BIG.to_string())?;
        let dd = self.d.checked_mul(d).ok_or_else(|| BIG.to_string())?;
        Ok(rat(nn, dd))
    }
    fn hertz(self) -> f64 {
        self.n as f64 / self.d as f64 / 1000.0
    }
    fn show(self) -> String {
        if self.n % self.d == 0 { field::show_mhz(self.n / self.d) } else { format!("about {} Hz", field::short(self.hertz())) }
    }
}

const MAX_CLOCK_MHZ: i128 = 100_000_000_000_000;

fn clock(name: &str, s: &str) -> Result<i128, String> {
    let v = field::freq(s).map_err(|e| format!("{name}: {e}"))?;
    if v <= 0 {
        return Err(format!("{name}: {s} is not above zero"));
    }
    if v > MAX_CLOCK_MHZ {
        return Err(format!("{name}: {s} is above 100 GHz"));
    }
    Ok(v)
}

/// A percent such as "2%" or "0.5%" as millionths of a percent.
fn percent(name: &str, s: &str) -> Result<i128, String> {
    let (n, u) = field::num_unit(s);
    if u != "%" {
        return Err(format!("{name}: \"{s}\" must be a number with %, such as 1% or 0.5%"));
    }
    let v = field::fixed(&n, 6).map_err(|e| format!("{name}: \"{s}\": {e}"))?;
    if v < 0 {
        return Err(format!("{name}: {s} is negative"));
    }
    if v > 100_000_000_000 {
        return Err(format!("{name}: {s} is above 100000%"));
    }
    Ok(v)
}

/// A whole number, decimal or 0x hex, between `lo` and `hi`.
fn whole(name: &str, s: &str, lo: i128, hi: i128) -> Result<i128, String> {
    let t = s.trim();
    let v = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        if h.is_empty() || !h.bytes().all(|b| b.is_ascii_hexdigit()) || h.len() > 16 {
            return Err(format!("{name}: \"{s}\" is not a whole number"));
        }
        i128::from_str_radix(h, 16).map_err(|_| format!("{name}: \"{s}\" is not a whole number"))?
    } else {
        field::fixed(t, 0).map_err(|e| format!("{name}: {e}"))?
    };
    if v < lo || v > hi {
        return Err(format!("{name}: {s} is not between {lo} and {hi}"));
    }
    Ok(v)
}

fn signed(v: f64, limit: f64) -> String {
    let t = field::show(v.abs(), limit);
    if v > 0.0 { format!("+{t}") } else if v < 0.0 { format!("-{t}") } else { "0".to_string() }
}

/// The error of `v` from the target `t` (a whole number, in the same unit as `v`), in %, and whether it is within `max`
/// (millionths of a percent). Exact: |v - t| x 100 x 10^6 <= max x t.
fn error(v: Rat, t: i128, max: Option<i128>) -> Result<(f64, Option<Ordering>), String> {
    let diff = v.n.checked_sub(t.checked_mul(v.d).ok_or_else(|| BIG.to_string())?).ok_or_else(|| BIG.to_string())?;
    let pct = diff as f64 * 100.0 / (t as f64 * v.d as f64);
    let order = match max {
        None => None,
        Some(m) => {
            let left = diff.abs().checked_mul(100_000_000).ok_or_else(|| BIG.to_string())?;
            let right = m.checked_mul(t).and_then(|x| x.checked_mul(v.d)).ok_or_else(|| BIG.to_string())?;
            Some(left.cmp(&right))
        }
    };
    Ok((pct, order))
}

fn error_line(what: &str, found: String, pct: f64, order: Option<Ordering>, max: Option<i128>, flag: &str) -> Line {
    let Some(m) = max else {
        return Line::open(what, format!("no {flag} was given. The error is {} %", signed(pct, f64::INFINITY)));
    };
    let limit = m as f64 / 1_000_000.0;
    let ok = order != Some(Ordering::Greater);
    let gap = field::short((limit - pct.abs()).abs());
    let typed = field::show_micro(m);
    let note = if order == Some(Ordering::Equal) {
        "exactly at the limit".to_string()
    } else if ok {
        format!("{gap} percentage points to spare of {typed} %")
    } else {
        format!("{gap} percentage points over {typed} %")
    };
    Line::new(verdict(what, Some(pct.abs()), found, None, Some(limit), "%", answer(ok)), note)
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["input", "step", "target", "max-error", "baud", "oversampling", "divider-reg", "frac-bits", "max-baud-error", "reg-min", "reg-max"], &["json"], USAGE)?;
    if !o.pos.is_empty() {
        return Err(format!("{} is not an option. Everything is typed with --name value\n\n{USAGE}", o.pos[0]));
    }
    let input = clock("--input", o.need("input", USAGE)?)?;
    let steps = o.many("step");
    if steps.len() > 16 {
        return Err("more than 16 steps".into());
    }
    let target = o.one("target")?.map(|t| clock("--target", t)).transpose()?;
    let max_error = o.one("max-error")?.map(|m| percent("--max-error", m)).transpose()?;
    let baud = o.one("baud")?;
    if target.is_none() && o.one("max-error")?.is_some() {
        return Err("--max-error is given and there is no --target".into());
    }
    if baud.is_none() {
        for w in ["oversampling", "divider-reg", "frac-bits", "max-baud-error", "reg-min", "reg-max"] {
            if o.one(w)?.is_some() {
                return Err(format!("--{w} is given and there is no --baud"));
            }
        }
    }
    if target.is_none() && baud.is_none() && steps.is_empty() {
        return Err(format!("nothing to check: give --target (with --step), or --baud\n\n{USAGE}"));
    }

    let mut facts = vec![("input".to_string(), field::show_mhz(input))];
    let mut now = rat(input, 1);
    for (i, s) in steps.iter().enumerate() {
        let (op, rest) = s.split_at(s.chars().next().map_or(0, char::len_utf8));
        if op != "/" && op != "*" {
            return Err(format!("--step {s}: a step starts with / or *, such as \"/8\" or \"*336\""));
        }
        let f = field::fixed(rest.trim(), 3).map_err(|e| format!("--step {s}: {e}"))?;
        if f <= 0 {
            return Err(format!("--step {s}: the number is not above zero"));
        }
        if f > 1_000_000_000_000 {
            return Err(format!("--step {s}: the number is above 1000000000"));
        }
        now = if op == "*" { now.mul(f, 1000)? } else { now.mul(1000, f)? };
        facts.push((format!("after step {} ({s})", i + 1), now.show()));
    }
    let mut lines = vec![];
    if let Some(t) = target {
        let (pct, order) = error(now, t, max_error)?;
        let found = format!("{} against {}, {} %", now.show(), field::show_mhz(t), signed(pct, max_error.map_or(f64::INFINITY, |m| m as f64 / 1_000_000.0)));
        lines.push(error_line("Clock at the end of the tree against the target", found, pct, order, max_error, "--max-error"));
    } else if !steps.is_empty() && baud.is_none() {
        lines.push(Line::open("Clock at the end of the tree", format!("no --target was given. It is {}", now.show())));
    }

    if let Some(b) = baud {
        let (num, unit) = field::num_unit(b);
        if !(unit.is_empty() || unit == "Bd" || unit == "baud") {
            return Err(format!("--baud {b}: write the baud as a number of bits a second, such as 115200"));
        }
        let t = field::fixed(&num, 0).map_err(|e| format!("--baud {b}: {e}"))?;
        if !(1..=1_000_000_000).contains(&t) {
            return Err(format!("--baud {b} is not between 1 and 1000000000"));
        }
        let k = whole("--oversampling", o.need("oversampling", USAGE)?, 1, 1024)?;
        let frac = o.one("frac-bits")?.map(|f| whole("--frac-bits", f, 0, 16)).transpose()?;
        let max_baud = o.one("max-baud-error")?.map(|m| percent("--max-baud-error", m)).transpose()?;
        let (rmin, rmax) = (o.one("reg-min")?.map(|v| whole("--reg-min", v, 0, 1 << 32)).transpose()?, o.one("reg-max")?.map(|v| whole("--reg-max", v, 1, 1 << 32)).transpose()?);
        if let (Some(a), Some(z)) = (rmin, rmax) {
            if a > z {
                return Err(format!("--reg-min {a} is above --reg-max {z}"));
            }
        }
        let frac = frac.ok_or_else(|| "--frac-bits is needed (0 for an integer divider)".to_string())?;
        let scale = 1i128 << frac;
        // baud = clock x 2^frac / (1000 x oversampling x register), with the clock in millihertz as the fraction now.
        let top = now.n.checked_mul(scale).ok_or_else(|| BIG.to_string())?;
        let low = |r: i128| -> Result<Rat, String> {
            let d = now.d.checked_mul(1000).and_then(|x| x.checked_mul(k)).and_then(|x| x.checked_mul(r)).ok_or_else(|| BIG.to_string())?;
            Ok(rat(top, d))
        };
        let (reg, note) = match o.one("divider-reg")? {
            Some(r) => (whole("--divider-reg", r, 1, 1 << 32)?, String::new()),
            None => {
                let den = now.d.checked_mul(1000).and_then(|x| x.checked_mul(k)).and_then(|x| x.checked_mul(t)).ok_or_else(|| BIG.to_string())?;
                let r0 = top / den;
                let (lo, hi) = (rmin.unwrap_or(1).max(1), rmax.unwrap_or(1 << 32));
                let clamp = |r: i128| r.clamp(lo, hi);
                let (a, b) = (clamp(r0), clamp(r0 + 1));
                let err = |r: i128| -> Result<(i128, i128), String> {
                    let v = low(r)?;
                    let diff = v.n.checked_sub(t.checked_mul(v.d).ok_or_else(|| BIG.to_string())?).ok_or_else(|| BIG.to_string())?;
                    Ok((diff.abs(), v.d))
                };
                let ((da, va), (db, vb)) = (err(a)?, err(b)?);
                // |da / (t x va)| against |db / (t x vb)|, by cross multiplication.
                let left = da.checked_mul(vb).ok_or_else(|| BIG.to_string())?;
                let right = db.checked_mul(va).ok_or_else(|| BIG.to_string())?;
                let pick = if right < left { b } else { a };
                let moved = if a != r0 || b != r0 + 1 { " The register range limited the choice." } else { "" };
                (pick, format!("found, the best of the two next to the ideal {}.{moved}", field::short(top as f64 / den as f64)))
            }
        };
        let v = low(reg)?;
        let (pct, order) = error(v, t, max_baud)?;
        let divider = reg as f64 / scale as f64;
        facts.push(("divider register".to_string(), format!("{reg} (0x{reg:x}) = {} with {frac} fractional bits{}", field::short(divider), if note.is_empty() { String::new() } else { format!(", {note}") })));
        facts.push(("baud".to_string(), format!("{} baud from a clock of {}", field::short(v.n as f64 / v.d as f64), now.show())));
        let found = format!("{} baud against {t}, {} %", field::short(v.n as f64 / v.d as f64), signed(pct, max_baud.map_or(f64::INFINITY, |m| m as f64 / 1_000_000.0)));
        lines.push(error_line("Baud rate error", found, pct, order, max_baud, "--max-baud-error"));
        match (rmin, rmax) {
            (Some(a), Some(z)) => {
                let ok = reg >= a && reg <= z;
                lines.push(Line::new(verdict("Divider register in the range of the manual", Some(reg as f64), format!("{reg} (0x{reg:x}), range {a} to {z}"), Some(a as f64), Some(z as f64), "", answer(ok)), if ok { String::new() } else { "the register is outside the range that was typed".to_string() }));
            }
            _ => lines.push(Line::open("Divider register in the range of the manual", "the range was not given: type --reg-min and --reg-max from the manual")),
        }
    }
    if lines.is_empty() {
        lines.push(Line::open("The clocks", "nothing was held against a limit"));
    }
    let out = Out {
        title: "Clocks and baud divider".to_string(),
        head: vec!["Every value is the one typed on the command line: no chip is known here, and the manual is not read.".to_string()],
        facts,
        lines,
        notes: vec!["baud = clock / (oversampling x register / 2^fractional bits); the error is (value - target) / target and is compared with whole numbers; limits of each stage of the tree are not checked".into()],
        differs: false,
    };
    Ok(field::finish(&out, o.flag("json")))
}

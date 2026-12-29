//! A fixed-point control law against a float reference, over an input file:
//! `kernel-cli fixed-point INPUT.csv --b "0.5,0.25" --a "-0.5" --word 16 --frac 15 --coef-frac 15 --acc-bits 32 --round nearest --overflow saturate`
//!
//! The law is a difference equation in direct form I (a PI controller, a filter, a lead-lag, all are one):
//!
//! ```text
//! y[n] = b0 x[n] + b1 x[n-1] + ... - a1 y[n-1] - a2 y[n-2] - ...
//! ```
//!
//! `--b` lists b0, b1, ... and `--a` lists a1, a2, ... as real numbers. (A PI controller with gains kp and ki and a step of
//! ts is y[n] = y[n-1] + (kp + ki ts) x[n] - kp x[n-1]: b = "kp+ki*ts, -kp" worked out by you, a = "-1".) The input file is a CSV
//! with a heading and the samples of x, one for each row (`--col NAME` when it has more than one column), in the units of the
//! signal; a file that does not end with a line end is refused as cut off.
//!
//! The fixed-point model, all typed and never assumed:
//! - Signals are signed words of `--word` bits with `--frac` fractional bits: x_q = round(x 2^frac), half away from zero.
//!   A sample that does not fit the word is counted (input overflow) and then saturated or wrapped as `--overflow` says.
//! - Coefficients are words of `--word` bits with `--coef-frac` fractional bits: c_q = round(c 2^coef-frac). A coefficient that does
//!   not fit is refused with the largest value that does.
//! - The products are exact. They are summed in an accumulator of `--acc-bits` bits in the order b0 x[n], b1 x[n-1], ..., then
//!   - a1 y[n-1], ... After every addition the sum is checked against the accumulator range (an overflow is counted, then the sum
//!   is saturated or wrapped as `--overflow` says). With `--round nearest` the sum starts at half a step of the output
//!   (1 << (coef-frac - 1)); with `floor` at zero.
//! - The output is the accumulator shifted right by coef-frac bits (an arithmetic shift, so `floor` rounds toward minus infinity and
//!   `nearest` rounds a tie up). An output that does not fit the word is counted, then saturated or wrapped. The stored output
//!   is what the next step reads. The starting state is zero.
//!
//! The float reference is the same equation in 64-bit floating point with the typed coefficients and the unquantized samples, so
//! the error contains the quantization of the input, of the coefficients and of the rounding. Error is y_q / 2^frac - y_ref.
//!
//! Lines: overflows of the accumulator, of the output and of the input (any is a FAIL); headroom of the accumulator in bits,
//! log2(2^(acc-bits-1) / largest sum seen), held against `--min-headroom-bits` (a whole number: the largest sum seen times 2^bits
//! must not pass 2^(acc-bits-1), and nothing may have overflowed); the largest error against `--max-error`; the RMS error against
//! `--max-rms`. A limit that is not given is Not checked, with its value shown. Not checked: a headroom with a signal that never
//! left zero. Refused: a float reference that is not a number (an unstable law).
//!
//! What it does not do: it does not look at the poles, so another input can overflow what this one did not, and it knows only the
//! samples in the file. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli fixed-point INPUT.csv --b \"b0,b1,..\" [--a \"a1,a2,..\"] --word 16 --frac 15 --coef-frac 15 --acc-bits 32 --round nearest|floor --overflow saturate|wrap\n                       [--col NAME] [--max-error X] [--max-rms X] [--min-headroom-bits N] [--float32] [--json]\n\n  INPUT          CSV with a heading: the samples of x, one for each row\n  --b, --a       the coefficients of y[n] = b0 x[n] + b1 x[n-1] + .. - a1 y[n-1] - a2 y[n-2] - .. (real numbers, up to 16 each)\n  --word         bits of a signal and of a coefficient (2 to 32, signed)\n  --frac         fractional bits of the signals\n  --coef-frac    fractional bits of the coefficients\n  --acc-bits     bits of the accumulator (the word to 64)\n  --round        floor or nearest, when the accumulator is cut to the output\n  --overflow     saturate or wrap, when something does not fit\n  --max-error    the largest error against the float reference, in the units of the signal\n  --max-rms      the largest RMS error, in the units of the signal\n  --min-headroom-bits  the bits of headroom of the accumulator that are asked for\n  --float32      also run the law in 32-bit floating point: overflow, and its error against --max-error\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Saturate,
    Wrap,
}

fn range(bits: u32) -> (i128, i128) {
    (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
}

/// What `v` becomes in a signed word of `bits` bits, and whether it did not fit.
fn fit(v: i128, bits: u32, mode: Mode) -> (i128, bool) {
    let (lo, hi) = range(bits);
    if (lo..=hi).contains(&v) {
        return (v, false);
    }
    match mode {
        Mode::Saturate => (v.clamp(lo, hi), true),
        Mode::Wrap => {
            let m = 1i128 << bits;
            let r = v.rem_euclid(m);
            (if r > hi { r - m } else { r }, true)
        }
    }
}

fn whole(name: &str, s: &str, lo: i128, hi: i128) -> Result<u32, String> {
    let v = field::fixed(s, 0).map_err(|e| format!("{name}: {e}"))?;
    if v < lo || v > hi {
        return Err(format!("{name}: {s} is not between {lo} and {hi}"));
    }
    Ok(v as u32)
}

fn list(name: &str, s: &str) -> Result<Vec<f64>, String> {
    let out: Vec<f64> = s.split(',').map(|c| field::float(c).map_err(|e| format!("{name}: {e}"))).collect::<Result<_, _>>()?;
    if out.len() > 16 {
        return Err(format!("{name}: more than 16 coefficients"));
    }
    Ok(out)
}

fn limit(name: &str, s: &str) -> Result<f64, String> {
    let v = field::float(s).map_err(|e| format!("{name}: {e}"))?;
    if v <= 0.0 {
        return Err(format!("{name}: {s} is not above zero"));
    }
    Ok(v)
}

/// The coefficient as a whole number of steps, refused when it does not fit the word.
fn coefficient(label: &str, c: f64, word: u32, cf: u32) -> Result<i128, String> {
    let scaled = c * (1u64 << cf) as f64;
    let (lo, hi) = range(word);
    if scaled.abs() > 1e30 {
        return Err(format!("{label} = {c} is far too large for the word"));
    }
    let q = scaled.round() as i128;
    if q < lo || q > hi {
        let largest = hi as f64 / (1u64 << cf) as f64;
        let smallest = lo as f64 / (1u64 << cf) as f64;
        return Err(format!("{label} = {c} does not fit a word of {word} bits with {cf} fractional bits (it takes {smallest} to {largest}). Lower --coef-frac or raise --word"));
    }
    Ok(q)
}

struct Events {
    count: usize,
    first: Option<usize>,
}

impl Events {
    fn hit(&mut self, line: usize) {
        self.count += 1;
        self.first.get_or_insert(line);
    }
    fn found(&self) -> String {
        match self.first {
            None => "none".to_string(),
            Some(l) => format!("{} time{}, the first at line {l}", self.count, if self.count == 1 { "" } else { "s" }),
        }
    }
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["b", "a", "word", "frac", "coef-frac", "acc-bits", "round", "overflow", "col", "max-error", "max-rms", "min-headroom-bits"], &["json", "float32"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let name = field::name_of(file);
    let b = list("--b", o.need("b", USAGE)?)?;
    let a = match o.one("a")? {
        Some(a) => list("--a", a)?,
        None => vec![],
    };
    let word = whole("--word", o.need("word", USAGE)?, 2, 32)?;
    let frac = whole("--frac", o.need("frac", USAGE)?, 0, i128::from(word) - 1)?;
    let cf = whole("--coef-frac", o.need("coef-frac", USAGE)?, 0, i128::from(word) - 1)?;
    let abits = whole("--acc-bits", o.need("acc-bits", USAGE)?, i128::from(word), 64)?;
    let nearest = match o.need("round", USAGE)? {
        "nearest" => true,
        "floor" => false,
        other => return Err(format!("--round {other}: write floor or nearest")),
    };
    let mode = match o.need("overflow", USAGE)? {
        "saturate" => Mode::Saturate,
        "wrap" => Mode::Wrap,
        other => return Err(format!("--overflow {other}: write saturate or wrap")),
    };
    let max_error = o.one("max-error")?.map(|v| limit("--max-error", v)).transpose()?;
    let max_rms = o.one("max-rms")?.map(|v| limit("--max-rms", v)).transpose()?;
    let min_head = o.one("min-headroom-bits")?.map(|v| whole("--min-headroom-bits", v, 0, 64)).transpose()?;

    let mut bq = vec![];
    for (i, c) in b.iter().enumerate() {
        bq.push(coefficient(&format!("b{i}"), *c, word, cf)?);
    }
    let mut aq = vec![];
    for (i, c) in a.iter().enumerate() {
        aq.push(coefficient(&format!("a{}", i + 1), *c, word, cf)?);
    }
    let mut worst_c = (0.0f64, String::new());
    for (label, c, q) in b.iter().enumerate().map(|(i, c)| (format!("b{i}"), c, bq[i])).chain(a.iter().enumerate().map(|(i, c)| (format!("a{}", i + 1), c, aq[i]))) {
        let e = (q as f64 / (1u64 << cf) as f64 - c).abs();
        if e > worst_c.0 || worst_c.1.is_empty() {
            worst_c = (e, label);
        }
    }

    let t = field::table(&field::read_text(file)?, &name)?;
    let col = match o.one("col")? {
        Some(c) => t.column("the input", Some(c), &[])?,
        None if t.head.len() == 1 => 0,
        None => return Err(format!("{name} has several columns ({}): name the input with --col", t.head.join(", "))),
    };
    let mut x = vec![];
    let mut lines_of = vec![];
    for (n, row) in &t.rows {
        x.push(field::float(&row[col]).map_err(|e| format!("{name}: line {n}: {e}"))?);
        lines_of.push(*n);
    }
    let rows = x.len();

    let scale = (1u64 << frac) as f64;
    let half: i128 = if nearest && cf > 0 { 1i128 << (cf - 1) } else { 0 };
    let (mut acc_ev, mut out_ev, mut in_ev) = (Events { count: 0, first: None }, Events { count: 0, first: None }, Events { count: 0, first: None });
    let (mut peak, mut peak_out): (i128, i128) = (0, 0);
    let mut xq: Vec<i128> = Vec::with_capacity(rows);
    let mut yq: Vec<i128> = Vec::with_capacity(rows);
    let mut yr: Vec<f64> = Vec::with_capacity(rows);
    let (mut max_err, mut max_at, mut sum_sq, mut sum_err) = (0.0f64, 0usize, 0.0f64, 0.0f64);
    for n in 0..rows {
        let line = lines_of[n];
        let scaled = x[n] * scale;
        let raw = if scaled.abs() > 1e30 { if scaled > 0.0 { i128::MAX / 4 } else { i128::MIN / 4 } } else { scaled.round() as i128 };
        let (xv, over) = fit(raw, word, mode);
        if over {
            in_ev.hit(line);
        }
        xq.push(xv);
        // The sum, in the accumulator, one product at a time.
        let mut acc = half;
        peak = peak.max(acc.abs());
        let mut add = |acc: &mut i128, term: i128, line: usize| {
            let sum = *acc + term;
            peak = peak.max(sum.abs());
            let (v, over) = fit(sum, abits, mode);
            if over {
                acc_ev.hit(line);
            }
            *acc = v;
        };
        for (i, c) in bq.iter().enumerate() {
            if n >= i {
                add(&mut acc, c * xq[n - i], line);
            }
        }
        for (j, c) in aq.iter().enumerate() {
            if n > j {
                add(&mut acc, -(c * yq[n - 1 - j]), line);
            }
        }
        let shifted = acc >> cf;
        peak_out = peak_out.max(shifted.abs());
        let (yv, over) = fit(shifted, word, mode);
        if over {
            out_ev.hit(line);
        }
        yq.push(yv);
        // The float reference.
        let mut r = 0.0f64;
        for (i, c) in b.iter().enumerate() {
            if n >= i {
                r += c * x[n - i];
            }
        }
        for (j, c) in a.iter().enumerate() {
            if n > j {
                r -= c * yr[n - 1 - j];
            }
        }
        if !r.is_finite() || r.abs() > 1e150 {
            return Err(format!("{name}: line {line}: the float reference is not a usable number: the law is unstable or the input is huge"));
        }
        yr.push(r);
        let e = yv as f64 / scale - r;
        if e.abs() > max_err || n == 0 {
            max_err = e.abs();
            max_at = line;
        }
        sum_sq += e * e;
        sum_err += e;
    }
    let rms = (sum_sq / rows as f64).sqrt();
    let mean = sum_err / rows as f64;

    let mut lines = vec![];
    let events = |what: &str, ev: &Events, why: &str| {
        let ok = ev.count == 0;
        Line::new(verdict(what, Some(ev.count as f64), ev.found(), None, Some(0.0), "", answer(ok)), if ok { String::new() } else { why.to_string() })
    };
    lines.push(events("Overflow of the accumulator", &acc_ev, "a sum of products did not fit the accumulator, so every later value of that run is wrong"));
    lines.push(events("Overflow of the output word", &out_ev, "the output did not fit the word"));
    lines.push(events("Samples that do not fit the input word", &in_ev, "a sample of the file is larger than the word can hold"));

    let cap = 1i128 << (abits - 1);
    if peak == 0 {
        lines.push(Line::open("Headroom of the accumulator", "the sum never left zero, so there is no headroom to measure"));
    } else {
        let bits = (cap as f64 / peak as f64).log2();
        let shown = format!("{} bits (the largest sum is {peak} of {cap})", field::short(bits));
        match min_head {
            None => lines.push(Line::open("Headroom of the accumulator", format!("no --min-headroom-bits was given. It is {shown}"))),
            Some(h) => {
                let need = peak.checked_mul(1i128 << h);
                let ok = need.is_some_and(|v| v <= cap) && acc_ev.count == 0;
                let note = if ok { "the largest sum times 2^bits stays inside the accumulator".to_string() } else if acc_ev.count > 0 { "the accumulator overflowed".to_string() } else { format!("{} bits are asked for", h) };
                lines.push(Line::new(verdict(&format!("Headroom of the accumulator >= {h} bits"), Some(bits), shown, Some(f64::from(h)), None, "bits", answer(ok)), note));
            }
        }
    }
    let errors = |what: &str, v: f64, at: Option<usize>, lim: Option<f64>, flag: &str| -> Line {
        let place = at.map_or(String::new(), |l| format!(", line {l}"));
        match lim {
            None => Line::open(what, format!("no {flag} was given. It is {}{place}", field::short(v))),
            Some(m) => {
                let ok = v <= m;
                let gap = field::show((m - v).abs(), 0.0);
                let note = if v == m { "exactly at the limit".to_string() } else if ok { format!("{gap} to spare of {}", field::show(m, v)) } else { format!("{gap} over {}", field::show(m, v)) };
                Line::new(verdict(what, Some(v), format!("{}{place}", field::show(v, m)), None, Some(m), "", answer(ok)), note)
            }
        }
    };
    lines.push(errors("Largest error against the float reference", max_err, Some(max_at), max_error, "--max-error"));
    lines.push(errors("RMS error against the float reference", rms, None, max_rms, "--max-rms"));

    if o.flag("float32") {
        // The same law with every value, product and sum in 32 bits.
        let (mut ys, mut first, mut worst): (Vec<f32>, Option<usize>, f64) = (vec![], None, 0.0);
        for n in 0..rows {
            let mut r = 0.0f32;
            for (i, c) in b.iter().enumerate() {
                if n >= i {
                    r += *c as f32 * x[n - i] as f32;
                }
            }
            for (j, c) in a.iter().enumerate() {
                if n > j {
                    r -= *c as f32 * ys[n - 1 - j];
                }
            }
            if !r.is_finite() {
                first.get_or_insert(lines_of[n]);
            } else {
                worst = worst.max((f64::from(r) - yr[n]).abs());
            }
            ys.push(r);
        }
        let found = first.map_or("none".to_string(), |l| format!("the first at line {l}"));
        lines.push(Line::new(verdict("Overflow of the 32-bit float run", Some(f64::from(u8::from(first.is_some()))), found, None, Some(0.0), "", answer(first.is_none())), String::new()));
        if first.is_none() {
            lines.push(errors("Largest error of the 32-bit float run", worst, None, max_error, "--max-error"));
        }
    }

    let facts = vec![
        ("samples".to_string(), rows.to_string()),
        ("format".to_string(), format!("signals Q{}.{frac} in {word} bits, coefficients with {cf} fractional bits, accumulator {abits} bits, {} rounding, {} on overflow", word - 1 - frac, if nearest { "nearest" } else { "floor" }, if mode == Mode::Saturate { "saturate" } else { "wrap" })),
        ("worst coefficient step".to_string(), format!("{} is off by {} from the typed value", worst_c.1, field::short(worst_c.0))),
        ("mean error".to_string(), field::short(mean)),
        ("largest output".to_string(), format!("{} steps before the word, of {}", peak_out, hi_out_text(word))),
    ];
    let out = Out {
        title: format!("Fixed-point law on {name}"),
        head: vec![format!("{} taps of b, {} of a. The reference is the same law in 64-bit floating point.", b.len(), a.len())],
        facts,
        lines,
        notes: vec!["direct form I, exact products summed in the accumulator in the order b0..bk then a1..aj, rounding by the shift of the output; the poles are not looked at, so another input can overflow what this one did not".into()],
        differs: false,
    };
    Ok(field::finish(&out, o.flag("json")))
}

fn hi_out_text(word: u32) -> String {
    format!("{} at most", (1i128 << (word - 1)) - 1)
}

//! Test hardware against its specification by recording data (row 99): `kernel-cli spec-test SPEC.csv --port PORT --baud N
//! --seconds S --log NEW.log --unit SERIAL [--send TEXT] [--out REPORT.md]`, or `--from LOG` for a log that was recorded
//! before with `kernel-cli serial --out`.
//!
//! The board prints its measurements as numbers with names (`temp: 21.5`), as the serial monitor reads them; an instrument
//! with a serial port that answers so does too. SPEC.csv: `name,least,most,unit,points`, a limit left empty is none, and
//! `points` is how many values are needed before the answer counts. The unit is written beside the values as you say it:
//! the board sends bare numbers, so a unit is never checked. The first line of a log gives no value, since it may have begun
//! before anybody listened.
//!
//! A value outside a limit is a FAIL with its time and how often. Not checked: too few values, a line that was cut or
//! damaged, a board whose clock went back (it was reset, and the values before that are gone), and a name that never came.
//! The log and the SHA-256 of it go into the report, so that the record can be found again.

use std::path::Path;

use quarter_serial::Record;

use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet::{self, md};

pub const USAGE: &str = "kernel-cli spec-test SPEC.csv --unit SERIAL --port PORT --baud N [--seconds 10] [--send TEXT] --log NEW.log [--out REPORT.md] [--json]\nkernel-cli spec-test SPEC.csv --unit SERIAL --from LOG [--out REPORT.md] [--json]\n\n  SPEC.csv  name,least,most,unit,points\n  --unit    the serial number of what is tested, for the report\n  --from    a log saved by kernel-cli serial\n\nExit 0 every value is inside, 3 one is not, 5 something is not checked, 2 bad input.";

/// As many values as `quarter_serial` keeps of one name.
const KEPT: usize = 500_000;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The numbers of a log that `serial` saved, how many of its lines gave none for being cut, and how often the board's clock
/// went back.
fn read(text: &str) -> Result<(Record, u64), String> {
    if !(text.starts_with("# ") && text.contains(" baud ")) {
        return Err("it is not a log of kernel-cli serial".into());
    }
    let (mut r, mut unread) = (Record::default(), 0);
    // The first line may have begun before anybody listened: "temp" could be the end of "core_temp". It gives no value.
    let mut first = true;
    for line in text.split_inclusive('\n') {
        let Some(line) = line.strip_suffix('\n') else {
            unread += 1;
            continue;
        };
        if line.starts_with('#') {
            continue;
        }
        match line.split_once("  ").and_then(|(t, rest)| Some((t.parse::<f64>().ok()?, rest))) {
            // What we sent is no measurement.
            Some((_, rest)) if rest.starts_with("> ") => {}
            Some(_) if first => first = false,
            Some((t, rest)) => r.take(t, format!("{rest}\n").as_bytes()),
            None => unread += 1,
        }
    }
    let lost = r.skipped + unread;
    Ok((r, lost))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["unit", "port", "baud", "seconds", "send", "log", "from", "out"], &["json"], USAGE)?;
    let s = sheet::read(&o.files(1, USAGE)?[0], &["name", "least", "most", "unit", "points"], &[])?;
    let unit = o.need("unit", USAGE)?;
    let mut spec = vec![];
    for r in &s.rows {
        let g = |c: &str| s.get(r, c);
        let at = |m: &str| format!("{}: line {}: {m}", s.name, r.line);
        let one = |c: &str| if g(c).is_empty() { Ok(None) } else { field::float(g(c)).map(Some).map_err(|e| at(&e)) };
        let (least, most) = (one("least")?, one("most")?);
        let points: usize = g("points").parse().ok().filter(|p| *p > 0).ok_or_else(|| at("points is how many values are needed, 1 or more"))?;
        if g("name").is_empty() || (least.is_none() && most.is_none()) || matches!((least, most), (Some(a), Some(b)) if a > b) {
            return Err(at("a name, and a least or a most in their order"));
        }
        if spec.iter().any(|x: &(&str, Option<f64>, Option<f64>, &str, usize)| x.0 == g("name")) {
            return Err(at("this name is there twice"));
        }
        spec.push((g("name"), least, most, g("unit"), points));
    }
    // What the recording itself says against the record, such as a port that was lost.
    let mut broken: Vec<String> = vec![];
    let path = match (o.one("from")?, o.one("port")?) {
        (Some(f), None) => f,
        (None, Some(port)) => {
            let log = o.need("log", USAGE)?;
            let mut words: Vec<String> = ["--port", port, "--baud", o.need("baud", USAGE)?, "--seconds", o.one("seconds")?.unwrap_or("10"), "--out", log].map(String::from).to_vec();
            if let Some(t) = o.one("send")? {
                words.extend(["--send".to_string(), t.to_string()]);
            }
            let (said, err, code) = crate::serial_cli::serial_cli(&words);
            if code == 2 {
                return Err(err);
            }
            broken.extend(said.lines().filter_map(|l| l.strip_prefix("Not checked: ")).map(String::from));
            log
        }
        _ => return Err(format!("give --port to record now, or --from a log\n\n{USAGE}")),
    };
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    let (record, lost) = read(&text).map_err(|e| format!("{path}: {e}"))?;
    let mut lines = vec![];
    let mut doc = format!("# Test of {} against {}\n\nLog: {}, SHA-256 {}\n\nRecorded: {}\n\n| Value | Least | Most | Unit | Values | Lowest | Highest | Answer |\n|---|---|---|---|---|---|---|---|\n", md(unit), md(&s.name), md(path), quarter_report::sha256(&bytes), md(text.lines().next().unwrap_or("").trim_start_matches("# ")));
    let show = |v: Option<f64>| v.map_or(String::new(), |v| format!("{v}"));
    for (name, least, most, of, points) in &spec {
        let channel = record.channels.iter().find(|c| c.name == *name);
        let all: Vec<(f64, f64)> = channel.map(|c| c.t.iter().copied().zip(c.v.iter().copied()).collect()).unwrap_or_default();
        let bad: Vec<&(f64, f64)> = all.iter().filter(|(_, v)| !v.is_finite() || least.is_some_and(|m| *v < m) || most.is_some_and(|m| *v > m)).collect();
        let (low, high) = all.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), (_, v)| (a.min(*v), b.max(*v)));
        // Values that came by a clock and then stayed away: what the unit did in between was not seen. A few values show no clock.
        let time: Vec<f64> = all.iter().map(|x| x.0).collect();
        let hole = if time.len() >= 10 && quarter_report::gaps::even(&time) { quarter_report::gaps::first(&time) } else { None };
        let one = match bad.first() {
            Some((t, v)) => Line::new(verdict(name, Some(*v), format!("{v} {of} at {t:.3} s, {} of {} values outside", bad.len(), all.len()), *least, *most, of, answer(false)), ""),
            // The reader keeps the last values only: one outside may have stood before them.
            None if all.len() >= KEPT => Line::open(name, format!("more than {KEPT} values came, and the first ones are not read: record for a shorter time")),
            None if all.is_empty() => Line::open(name, "no value of this name came"),
            None if all.len() < *points => Line::open(name, format!("{} values came, and the specification asks for {points}", all.len())),
            None if hole.is_some() => Line::open(name, hole.map_or(String::new(), |h| h.words("s"))),
            None => Line::new(verdict(name, None, format!("{} values from {low} to {high} {of}", all.len()), *least, *most, of, answer(true)), ""),
        };
        let (low, high) = if all.is_empty() { (None, None) } else { (Some(low), Some(high)) };
        doc += &format!("| {} | {} | {} | {} | {} | {} | {} | {} |\n", md(name), show(*least), show(*most), md(of), all.len(), show(low), show(high), one.v.answer.word());
        lines.push(one);
    }
    for b in broken {
        lines.push(Line::open("Recording", b));
    }
    if lost > 0 {
        lines.push(Line::open("Log", format!("{lost} line(s) were cut or damaged and gave no value")));
    }
    if record.restarts > 0 {
        lines.push(Line::open("Log", format!("the board's clock went back {} time(s): it was reset, and the values before that are not counted", record.restarts)));
    }
    let mut head = vec![format!("The record is in {path}.")];
    if let Some(out) = o.one("out")? {
        let open: String = lines.iter().filter(|l| l.v.answer != quarter_report::Answer::Held).map(|l| format!("- {}: {}{}\n", md(&l.v.what), md(&l.v.found), md(&l.note))).collect();
        doc += &format!("\nOpen points:\n\n{}", if open.is_empty() { "None.\n" } else { &open });
        sheet::write_new(Path::new(out), doc.as_bytes())?;
        head.push(format!("The report is in {out}."));
    }
    let out = Out { title: format!("{unit} against its specification"), head, facts: vec![("values in the specification".into(), spec.len().to_string()), ("SHA-256 of the log".into(), quarter_report::sha256(&bytes))], lines, notes: vec!["the numbers are what the board or the instrument printed: whether it measures right is its calibration, and the unit is your word".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

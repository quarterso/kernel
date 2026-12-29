//! Safe state on a lost command or a watchdog reset, shown by a run (row 150): `kernel-cli safe-run RULES.txt SOURCE.c ...
//! --elf ELF --trace TRACE.csv --times TIMES.csv [--release EVENT]`.
//!
//! Reading the text cannot prove a handler safe, so `safe-state` never says PASS. This command takes the same rules and
//! sources, looks for each handler in the build, and holds a trace of what the outputs did when the thing happened: from a
//! logic analyser, a simulator or an emulator. `serial` and `emulate` save such logs.
//!
//! TRACE.csv: `time,event,signal,value`, a time with its unit (12.5ms), and in each row an event, or a signal with the value
//! that it has from then on. TIMES.csv: `event,signal,safe,within`: at each such event the signal has to have the value
//! `safe` (a number, a word, or `<=0.1`) at the latest `within` later, and keep it to the end of the trace or to the
//! `--release` event, after which the outputs may move again.
//!
//! Not checked: an event that is not in the trace, a signal whose value at the event is not known or was safe already (then
//! nothing was shown), and a trace that ends before the time is over. A trace shows the cases that it holds, on the build
//! that it was taken from: that this is the ELF given here is your word, and its SHA-256 is written down.

use std::path::Path;

use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet;

pub const USAGE: &str = "kernel-cli safe-run RULES.txt SOURCE.c ... --elf ELF --trace TRACE.csv --times TIMES.csv [--release EVENT] [--json]\n\n  RULES.txt  as for safe-state: `handler NAME` lines, each with its `sets STATEMENT` lines\n  TRACE.csv  time,event,signal,value (a time with its unit; an event, or a signal and its new value)\n  TIMES.csv  event,signal,safe,within (safe: a value, or <=NUMBER)\n  --release  the event after which the outputs may move again\n\nExit 0 the outputs went safe in time at every event, 3 one did not, 5 something is not checked, 2 bad input.";

/// Whether a value of the trace is the safe one.
fn safe(want: &str, have: &str) -> Result<bool, String> {
    if let Some(most) = want.strip_prefix("<=") {
        return Ok(field::float(have)? <= field::float(most)?);
    }
    Ok(match (field::float(want), field::float(have)) {
        (Ok(a), Ok(b)) => a == b,
        _ => want.eq_ignore_ascii_case(have),
    })
}

enum Went {
    /// How long it took, and whether the signal was safe at the event already.
    Safe(i128, bool),
    Late(String),
    Open(String),
}

/// What a signal did after one event. `changes` are its values in the order of their times; `end` is from when it may move
/// again, and `last` the last time of the trace.
fn went(changes: &[(i128, &str)], at: i128, within: i128, end: Option<i128>, last: i128, want: &str) -> Result<Went, String> {
    let Some(before) = changes.iter().rposition(|c| c.0 <= at) else { return Ok(Went::Open("its value at the event is not in the trace".into())) };
    if last < at + within {
        return Ok(Went::Open(format!("the trace ends {} after the event, before the time is over", field::show_ps(last - at))));
    }
    // The outputs were let go before the time was over: that is not a safe state that held.
    if let Some(e) = end.filter(|e| *e < at + within) {
        return Ok(Went::Open(format!("the release comes {} after the event, before the time is over", field::show_ps(e - at))));
    }
    let already = safe(want, changes[before].1)?;
    // From when on it is safe without a break, up to the end.
    let mut since = already.then_some(at);
    for (t, v) in changes[before + 1..].iter().filter(|c| end.is_none_or(|e| c.0 < e)) {
        match (safe(want, v)?, since) {
            (true, None) => since = Some(*t),
            (false, Some(s)) if s <= at + within && *t > at + within => return Ok(Went::Late(format!("it was safe, and has the value {v} again {} after the event", field::show_ps(t - at)))),
            (false, _) => since = None,
            (true, Some(_)) => {}
        }
    }
    Ok(match since {
        Some(s) if s <= at + within => Went::Safe(s - at, already),
        Some(s) => Went::Late(format!("it is safe only {} after the event", field::show_ps(s - at))),
        None => Went::Late("it never stays safe".into()),
    })
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["elf", "trace", "times", "release"], &["json"], USAGE)?;
    if o.pos.len() < 2 {
        return Err(format!("the rules and at least one source are needed\n\n{USAGE}"));
    }
    let elf_path = o.need("elf", USAGE)?;
    let bytes = std::fs::read(elf_path).map_err(|e| format!("{elf_path}: {e}"))?;
    let elf = quarter_elf_size::Elf::read(&bytes).map_err(|e| format!("{elf_path}: {e}"))?;
    let mut lines = vec![];
    let line = |what: &str, ok: bool, found: String| Line::new(verdict(what, None, found, None, None, "", answer(ok)), "");
    // The text first: a statement that is missing or undone is a failure, whatever one trace shows.
    let (said, err, code) = crate::safe_state::cli(&o.pos);
    if code == 2 {
        return Err(err);
    }
    let wrong: Vec<&str> = said.lines().filter_map(|l| l.strip_prefix("FAIL")).map(str::trim).collect();
    if code == 3 && wrong.is_empty() {
        return Err("safe-state failed and did not say what".into());
    }
    for w in &wrong {
        lines.push(line("The code", false, (*w).to_string()));
    }
    // The trace answers for the cases that it holds. What the text leaves open beyond them is told, not dropped.
    let head: Vec<String> = said.lines().filter_map(|l| l.strip_prefix("Not checked ")).filter(|l| !l.contains(crate::safe_state::NOT_PROVEN)).map(|l| format!("The text leaves open: {}", l.trim())).collect();
    let rules = field::read_text(&o.pos[0])?;
    for h in rules.lines().filter_map(|l| l.trim().strip_prefix("handler ")).map(str::trim) {
        let what = format!("Handler {h} in the build");
        let mine: Vec<_> = elf.symbols.iter().filter(|s| s.name == h && s.section.is_some()).collect();
        let default = mine.iter().find_map(|s| elf.symbols.iter().find(|d| d.address == s.address && d.section == s.section && d.name != h && d.name.to_lowercase().contains("default")));
        lines.push(match (mine.is_empty(), default) {
            (true, _) if elf.symbols.is_empty() => Line::open(&what, "the ELF has no names: take the one before it was stripped"),
            (true, _) => line(&what, false, "the build has no such function".into()),
            (false, Some(d)) => line(&what, false, format!("it is only another name of {}", d.name)),
            (false, None) => line(&what, true, format!("at 0x{:X}", mine[0].address)),
        });
    }
    let trace = sheet::read(o.need("trace", USAGE)?, &["time", "event", "signal", "value"], &[])?;
    let mut events: Vec<(i128, &str)> = vec![];
    let mut values: Vec<(i128, &str, &str)> = vec![];
    let mut last = i128::MIN;
    for r in &trace.rows {
        let g = |c: &str| trace.get(r, c);
        let at = |m: String| format!("{}: line {}: {m}", trace.name, r.line);
        let t = field::time(g("time")).map_err(&at)?;
        if t < last {
            return Err(at("this time is before the one above it".into()));
        }
        last = t;
        match (g("event"), g("signal"), g("value")) {
            (e, "", "") if !e.is_empty() => events.push((t, e)),
            ("", s, v) if !s.is_empty() && !v.is_empty() => values.push((t, s, v)),
            _ => return Err(at("a row has an event, or a signal and its value".into())),
        }
    }
    let release = o.one("release")?;
    if let Some(r) = release.filter(|r| !events.iter().any(|e| e.1 == *r)) {
        lines.push(Line::open("Release", format!("the event {r} is not in the trace")));
    }
    let times = sheet::read(o.need("times", USAGE)?, &["event", "signal", "safe", "within"], &[])?;
    for r in &times.rows {
        let g = |c: &str| times.get(r, c);
        let (event, signal, want) = (g("event"), g("signal"), g("safe"));
        if event.is_empty() || signal.is_empty() || want.is_empty() {
            return Err(format!("{}: line {}: the event, the signal and the safe value are needed", times.name, r.line));
        }
        let within = field::time_pos("within", g("within")).map_err(|e| format!("{}: line {}: {e}", times.name, r.line))?;
        let what = format!("{signal} is {want} within {} of {event}", g("within"));
        let at: Vec<i128> = events.iter().filter(|e| e.1 == event).map(|e| e.0).collect();
        if at.is_empty() {
            lines.push(Line::open(&what, "the event is not in the trace, so nothing was shown"));
            continue;
        }
        let changes: Vec<(i128, &str)> = values.iter().filter(|v| v.1 == signal).map(|v| (v.0, v.2)).collect();
        let (mut slowest, mut moved, mut bad) = (0, 0, false);
        for t in &at {
            let end = events.iter().filter(|e| Some(e.1) == release && e.0 > *t).map(|e| e.0).min();
            match went(&changes, *t, within, end, last, want)? {
                Went::Safe(took, already) => {
                    slowest = slowest.max(took);
                    moved += usize::from(!already);
                }
                Went::Late(why) => {
                    bad = true;
                    lines.push(line(&what, false, format!("at {}: {why}", field::show_ps(*t))));
                }
                Went::Open(why) => {
                    bad = true;
                    lines.push(Line::open(&what, format!("at {}: {why}", field::show_ps(*t))));
                }
            }
        }
        if !bad && moved == 0 {
            lines.push(Line::open(&what, "the signal was safe already at every such event, so the trace shows nothing"));
        } else if !bad {
            lines.push(line(&what, true, format!("{} time(s), the slowest after {}", at.len(), field::show_ps(slowest))));
        }
    }
    let facts = vec![("build".into(), format!("{}, SHA-256 {}", field::name_of(elf_path), quarter_report::sha256(&bytes))), ("trace".into(), field::name_of(o.one("trace")?.unwrap_or_default())), ("sources".into(), o.pos[1..].iter().map(|p| Path::new(p).display().to_string()).collect::<Vec<_>>().join(", "))];
    let out = Out { title: "Safe state, shown by a run".into(), head, facts, lines, notes: vec!["a trace shows the cases that it holds; that it was taken from this build, and that the value is safe for the machine, is your word".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

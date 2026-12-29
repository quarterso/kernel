//! `kernel-cli irq-latency CAPTURE.csv --event COL:rise --response COL:rise [--max 5us] [--max-jitter 1us]` (row 68): how long
//! an interrupt takes from its event to the first instruction of its handler, and how much that changes, from the capture of
//! two wires: the one that raises the interrupt, and a pin that the handler sets first.
//!
//! The CSV is that of `decode`: a time column and a column of 0 and 1 for each wire. Each edge of the event is held against the
//! first edge of the response behind it and before the next event. An event without a response FAILS.
//!
//! An edge is known only to one sample: the time between two edges can be off by almost one sample, and the difference of two
//! such times by almost two. The sample time is `--sample`, or the step of the rows when they all have the same one, the
//! longer of the two. A value
//! that is so near to its limit that a sample decides is Not checked, and so is one under the limit when the sample time is
//! not known. Samples by a clock with a hole in them give no PASS either. The worst that was seen is not the worst that
//! there is: fewer than `--events` events give no PASS.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use quarter_report::{Answer, gaps};

use crate::field::{self, Line, Out, show_ps, verdict};

pub const USAGE: &str = "kernel-cli irq-latency CAPTURE.csv --event COL[:rise|:fall] --response COL[:rise|:fall] [--max 5us] [--max-jitter 1us] [--sample 10ns] [--events 100] [--end SECONDS] [--json]\n\n  --event     the wire that raises the interrupt, and its edge (default rise)\n  --response  the pin that the handler sets first, and its edge\n  --max       the longest latency allowed\n  --max-jitter  the most that the longest and the shortest latency may differ\n  --sample    the time between two samples of the analyser, when the rows are only the changes\n  --events    how many events a PASS needs at least (default 100)\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The heading and whether the wire is high before its edge.
fn wire(s: &str) -> (&str, bool) {
    match s.rsplit_once(':') {
        Some((c, "rise")) => (c, false),
        Some((c, "fall")) => (c, true),
        _ => (s, false),
    }
}

/// A measured time that can be off by up to `off`, against the most that is allowed.
fn held(v: i128, off: Option<i128>, most: i128) -> Answer {
    match off {
        Some(off) if v - off >= most => Answer::Crossed,
        Some(off) if v + off <= most => Answer::Held,
        Some(off) => Answer::NotChecked(format!("it is nearer to the limit than the samples tell ({})", show_ps(off))),
        // A sample that is not known can still be as long as the time itself.
        None if v > most => Answer::NotChecked("it is over the limit, and the sample time is not known: give --sample".into()),
        None => Answer::NotChecked("the sample time is not known, so how far it can be off is not known either: give --sample".into()),
    }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["event", "response", "max", "max-jitter", "sample", "events", "end"], &["json"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let name = field::name_of(path);
    let table = field::table(&field::read_text(path)?, &name)?;
    let ((e, e_was), (r, r_was)) = (wire(o.need("event", USAGE)?), wire(o.need("response", USAGE)?));
    let cols = [table.column("the event", Some(e), &[])?, table.column("the response", Some(r), &[])?];
    if cols[0] == cols[1] {
        return Err("the event and the response are the same wire".into());
    }
    let limit = |n: &str| o.one(n)?.map(|v| field::time_pos(&format!("--{n}"), v)).transpose();
    let (most, most_jitter, sample) = (limit("max")?, limit("max-jitter")?, limit("sample")?);
    let least: usize = o.one("events")?.map_or(Ok(100), str::parse::<usize>).ok().filter(|n| *n > 0).ok_or("--events is a whole number above 0")?;
    let end = o.one("end")?.map(|t| field::fixed(t, 12)).transpose()?;
    let w = crate::decode::wave(&table, &name, &cols, end)?;

    // The step of the rows, when it is one.
    let step = w.t.get(1).map(|t| t - w.t[0]).filter(|s| *s > 0 && w.t.len() > 2 && w.t.windows(2).all(|x| x[1] - x[0] == *s));
    // Rows at an even step are samples: a finer time that is typed does not make them finer.
    let sample = sample.max(step);
    // Samples by a clock with some of them missing: an event or a response in the hole is not in the file, and an edge seen
    // behind it came earlier. A row for each change has long steps when nothing changes, and that is no hole.
    let time: Vec<f64> = w.t.iter().map(|t| *t as f64 / 1e12).collect();
    let hole = if gaps::even(&time) { gaps::first(&time) } else { None };
    let missing_samples = hole.map(|h| format!("the capture has no sample from {} to {}, so the events and the answers in it are not known", quarter_report::exact(h.from, "s"), quarter_report::exact(h.to, "s")));
    let whole = |a: Answer| match (a, &missing_samples) {
        (Answer::Held, Some(why)) => Answer::NotChecked(why.clone()),
        (a, _) => a,
    };

    let mut events: Vec<i128> = vec![];
    let mut from = i128::MIN;
    while let Some(i) = w.edge(0, from, e_was) {
        events.push(w.t[i]);
        // The row behind it, also when two rows have one time.
        from = w.t[i] + 1;
    }
    let mut times: Vec<(i128, i128)> = vec![];
    let (mut missing, mut open) = (vec![], None);
    for (n, at) in events.iter().enumerate() {
        let next = events.get(n + 1).copied();
        match w.edge(1, *at, r_was).map(|i| w.t[i]).filter(|t| next.is_none_or(|x| *t < x)) {
            Some(t) => times.push((*at, t - at)),
            // The capture ended before the answer had to be there.
            None if next.is_none() && most.is_none_or(|m| w.end - at <= m) => open = Some(*at),
            None => missing.push(*at),
        }
    }
    if events.is_empty() {
        return Err(format!("{name}: {e} has no such edge"));
    }
    let mut lines = vec![];
    let list = |v: &[i128]| format!("{}{}", v.iter().take(5).map(|t| show_ps(*t)).collect::<Vec<_>>().join(", "), if v.len() > 5 { ", ..." } else { "" });
    lines.push(Line::new(verdict("Every event has a response", Some(missing.len() as f64), format!("{} of {} events", times.len(), events.len()), None, Some(0.0), "", whole(if missing.is_empty() { Answer::Held } else { Answer::Crossed })), if missing.is_empty() { String::new() } else { format!("none came before the next event for the events at {}", list(&missing)) }));
    if let Some(at) = open {
        lines.push(Line::open("The last event", format!("the capture ends {} behind the event at {}, before a response had to be there", show_ps(w.end - at), show_ps(at))));
    }
    let mut facts = vec![("Events".to_string(), events.len().to_string()), ("Sample time".to_string(), sample.map_or_else(|| "not known".into(), show_ps))];
    let worst = times.iter().copied().max_by_key(|t| t.1);
    let best = times.iter().copied().min_by_key(|t| t.1);
    if let (Some(worst), Some(best)) = (worst, best) {
        let mean = times.iter().map(|t| t.1).sum::<i128>() / times.len() as i128;
        facts.push(("Latency".to_string(), format!("shortest {}, mean {}, longest {} (the event at {})", show_ps(best.1), show_ps(mean), show_ps(worst.1), show_ps(worst.0))));
        let jitter = worst.1 - best.1;
        facts.push(("Jitter".to_string(), format!("{} between the shortest and the longest", show_ps(jitter))));
        let few = |a: Answer| match a {
            Answer::Held if times.len() < least => Answer::NotChecked(format!("only {} events were measured, and --events asks for {least}", times.len())),
            a => a,
        };
        for (what, v, off, limit, option) in [("Longest latency", worst.1, sample, most, "--max"), ("Jitter", jitter, sample.map(|s| 2 * s), most_jitter, "--max-jitter")] {
            lines.push(match limit {
                Some(_) if what == "Jitter" && times.len() < 2 => Line::open(what, "one answered event has no jitter: it takes two"),
                Some(m) => Line::new(verdict(what, None, format!("{}, at most {}", show_ps(v), show_ps(m)), None, None, "", few(whole(held(v, off, m)))), ""),
                None => Line::open(what, format!("{}: no limit was given ({option})", show_ps(v))),
            });
        }
    } else {
        lines.push(Line::open("Longest latency", "no event has a response"));
    }
    let notes = vec!["The pin is set by the handler's own code, so the time holds the instructions up to that line, and the way of the signal through the pins. It is the worst of this capture. What the program did meanwhile decides it: capture under the full load, with every other interrupt on.".to_string()];
    let out = Out { title: format!("Interrupt latency in {name}"), head: vec![], facts, lines, notes, differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

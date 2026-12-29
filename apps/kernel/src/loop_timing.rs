//! Timing of a control loop from a trace: `kernel-cli loop-timing TRACE.csv --period 1ms [--max-run 800us] [--max-jitter 50us]`.
//!
//! The trace is a CSV with one row for each run of the loop: the time it started and the time it ended, such as a logic
//! analyser or a GPIO toggle gives.
//!
//! ```text
//! start_us,end_us
//! 0,210
//! 1000,1190
//! 2002,2200
//! ```
//!
//! The time unit is read from the headings (`start_us`, `start (ms)`, `start [ns]`; both must name the same) or from `--unit`;
//! it is never guessed, and a heading and `--unit` that disagree are refused. Times are read exactly, down to a picosecond.
//! The columns are the ones whose heading starts with `start` and with `end` (or `stop`), or are named with `--start` and `--end`.
//! An empty end cell is a run that had not finished when the trace ended.
//!
//! Method, all from the trace and nothing else:
//! - Run time is end less start. The worst run is held against the period, and against `--max-run` when given.
//! - Jitter is the largest distance of a start-to-start interval from the period. An interval of 1.5 periods or more is a gap
//!   and is left out of the jitter. `--max-jitter` is the limit; without it the jitter is shown and not checked.
//! - A gap is runs that did not happen, or runs that the trace lost: the trace alone cannot tell, so a gap fails.
//! - A run that starts before the run before it ended overlaps; a run with no end is unfinished. Both fail.
//! - A run that had no end is counted with the time it had been running at the last time of the trace, at least.
//! - Starts that do not rise, and an end before its start, are refused with their line.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use crate::field::{self, Line, Out, answer, show_ps, verdict};

pub const USAGE: &str = "kernel-cli loop-timing TRACE.csv --period 1ms [--unit us] [--max-run 800us] [--max-jitter 50us] [--start COL] [--end COL] [--json]\n\n  TRACE      CSV, a row for each run: its start and its end (an empty end: not finished when the trace ended)\n  --period   the time between two starts, with its unit\n  --unit     the unit of the trace, when the headings do not say (s, ms, us, ns, ps)\n  --max-run  the longest run allowed\n  --max-jitter  the most a start-to-start time may differ from the period\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

struct Trace {
    starts: Vec<i128>,
    ends: Vec<Option<i128>>,
    lines: Vec<usize>,
}

fn read(path: &str, o: &field::Opts) -> Result<Trace, String> {
    let name = field::name_of(path);
    let t = field::table(&field::read_text(path)?, &name)?;
    let s = t.column("the start", o.one("start")?, &["start", "begin"])?;
    let e = t.column("the end", o.one("end")?, &["end", "stop"])?;
    if s == e {
        return Err("the start and the end are the same column".into());
    }
    let known = ["s", "ms", "us", "ns", "ps"];
    let (hs, he) = (field::head_unit(&t.head[s], &known), field::head_unit(&t.head[e], &known));
    let given = o.one("unit")?;
    if let Some(u) = given.filter(|u| field::time_places(u).is_none()) {
        return Err(format!("--unit {u} is not known ({})", field::TIME_UNITS));
    }
    if hs != he {
        return Err(format!("the headings {} and {} do not name the same unit", t.head[s], t.head[e]));
    }
    let unit = match (hs, given) {
        (Some(h), Some(g)) if h != g => return Err(format!("the headings say {h} and --unit says {g}")),
        (Some(h), _) => h,
        (None, Some(g)) => g.to_string(),
        (None, None) => return Err(format!("the unit of the trace is not named: the headings {} and {} have none. Give --unit ({})", t.head[s], t.head[e], field::TIME_UNITS)),
    };
    let places = field::time_places(&unit).unwrap_or(0);
    let (mut starts, mut ends, mut lines) = (vec![], vec![], vec![]);
    for (n, row) in &t.rows {
        let start = field::fixed(&row[s], places).map_err(|m| format!("{name}: line {n}: start: {m}"))?;
        if start < 0 {
            return Err(format!("{name}: line {n}: start is negative"));
        }
        if let Some(last) = starts.last().filter(|l| start <= **l) {
            return Err(format!("{name}: line {n}: this start is not after the one before ({} against {}). The trace must rise", show_ps(start), show_ps(*last)));
        }
        let end = if row[e].is_empty() {
            None
        } else {
            let v = field::fixed(&row[e], places).map_err(|m| format!("{name}: line {n}: end: {m}"))?;
            if v < start {
                return Err(format!("{name}: line {n}: the run ends before it starts"));
            }
            Some(v)
        };
        starts.push(start);
        ends.push(end);
        lines.push(*n);
    }
    Ok(Trace { starts, ends, lines })
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["period", "unit", "max-run", "max-jitter", "start", "end"], &["json"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let period = field::time_pos("--period", o.need("period", USAGE)?)?;
    let max_run = o.one("max-run")?.map(|v| field::time_pos("--max-run", v)).transpose()?;
    let max_jitter = o.one("max-jitter")?.map(|v| field::time(v).map_err(|e| format!("--max-jitter: {e}"))).transpose()?;
    if max_jitter.is_some_and(|j| j < 0) {
        return Err("--max-jitter is negative".into());
    }
    let tr = read(file, &o)?;
    let n = tr.starts.len();
    let last_time = tr.starts.iter().copied().chain(tr.ends.iter().flatten().copied()).max().unwrap_or(0);

    // Run times. An unfinished run counts for the time it had run when the trace ended, at least.
    let mut worst: Option<(i128, usize, bool)> = None;
    for i in 0..n {
        let (t, atleast) = match tr.ends[i] {
            Some(e) => (e - tr.starts[i], false),
            None => (last_time - tr.starts[i], true),
        };
        if worst.is_none_or(|w| t > w.0) {
            worst = Some((t, i, atleast));
        }
    }
    let unfinished: Vec<usize> = (0..n).filter(|i| tr.ends[*i].is_none()).collect();
    let overlaps: Vec<usize> = (1..n).filter(|i| tr.ends[i - 1].is_some_and(|e| tr.starts[*i] < e)).collect();
    // Intervals, gaps and jitter.
    let mut gaps: Vec<(usize, i128, i128)> = vec![];
    let (mut jitter, mut seen) = (0i128, 0usize);
    let (mut shortest, mut longest) = (i128::MAX, 0i128);
    for i in 1..n {
        let d = tr.starts[i] - tr.starts[i - 1];
        if 2 * d >= 3 * period {
            let k = (2 * d + period) / (2 * period);
            gaps.push((i, d, k - 1));
        } else {
            seen += 1;
            jitter = jitter.max((d - period).abs());
            shortest = shortest.min(d);
            longest = longest.max(d);
        }
    }

    let mut lines = vec![];
    if let Some((w, i, atleast)) = worst {
        let ok = w <= period;
        let at = if atleast { "at least " } else { "" };
        let found = format!("{at}{}, line {}", show_ps(w), tr.lines[i]);
        let note = if ok { format!("{} to spare of the period {}", show_ps(period - w), show_ps(period)) } else { format!("{} over the period {}", show_ps(w - period), show_ps(period)) };
        // What is seen of a run with no end can be too long already, and never short enough.
        let no_end = "a run has no end in the trace, so the longest run time is not known";
        if ok && !unfinished.is_empty() {
            lines.push(Line::open("Worst run time against the period", format!("{no_end}. The longest that is seen is {found}")));
        } else {
            lines.push(Line::new(verdict("Worst run time against the period", Some(w as f64), found, None, Some(period as f64), "ps", answer(ok)), note));
        }
        if let Some(m) = max_run {
            let ok = w <= m;
            let note = if ok { format!("{} to spare of {}", show_ps(m - w), show_ps(m)) } else { format!("{} over {}", show_ps(w - m), show_ps(m)) };
            if ok && !unfinished.is_empty() {
                lines.push(Line::open("Worst run time against --max-run", no_end));
            } else {
                lines.push(Line::new(verdict("Worst run time against --max-run", Some(w as f64), format!("{at}{}", show_ps(w)), None, Some(m as f64), "ps", answer(ok)), note));
            }
        }
    }
    // Jitter.
    if seen == 0 {
        lines.push(Line::open("Jitter", "no two neighbouring starts that are not a gap, so there is no interval to measure"));
    } else if let Some(m) = max_jitter {
        let ok = jitter <= m;
        let note = if ok { format!("{} to spare of {}", show_ps(m - jitter), show_ps(m)) } else { format!("{} over {}", show_ps(jitter - m), show_ps(m)) };
        lines.push(Line::new(verdict("Jitter of the start", Some(jitter as f64), show_ps(jitter), None, Some(m as f64), "ps", answer(ok)), note));
    } else {
        lines.push(Line::open("Jitter", format!("no --max-jitter was given. It is {}", show_ps(jitter))));
    }
    let missed: i128 = gaps.iter().map(|g| g.2).sum();
    let found = match gaps.first() {
        None => "none".to_string(),
        Some(g) => format!("{} gap{}, about {missed} runs; the first before line {}, {} long", gaps.len(), if gaps.len() == 1 { "" } else { "s" }, tr.lines[g.0], show_ps(g.1)),
    };
    lines.push(Line::new(verdict("Gaps in the trace", Some(gaps.len() as f64), found, None, Some(0.), "", answer(gaps.is_empty())), if gaps.is_empty() { String::new() } else { "runs did not happen, or the trace lost them: the trace alone cannot tell which".to_string() }));
    let found = match overlaps.first() {
        None => "none".to_string(),
        Some(i) => format!("{}, the first at line {}", overlaps.len(), tr.lines[*i]),
    };
    lines.push(Line::new(verdict("Overlapping runs", Some(overlaps.len() as f64), found, None, Some(0.), "", answer(overlaps.is_empty())), if overlaps.is_empty() { String::new() } else { "a run started before the run before it ended".to_string() }));
    let found = match unfinished.first() {
        None => "none".to_string(),
        Some(i) => format!("{}, the first at line {}", unfinished.len(), tr.lines[*i]),
    };
    lines.push(Line::new(verdict("Runs not finished", Some(unfinished.len() as f64), found, None, Some(0.), "", answer(unfinished.is_empty())), if unfinished.is_empty() { String::new() } else { "a run has no end in the trace".to_string() }));

    let facts = vec![
        ("runs".to_string(), n.to_string()),
        ("period".to_string(), show_ps(period)),
        ("worst start-to-start".to_string(), if seen == 0 { "none".into() } else { format!("{} (shortest {})", show_ps(longest), show_ps(shortest)) }),
    ];
    let out = Out {
        title: format!("Loop timing of {}", field::name_of(file)),
        head: vec![format!("Time unit and every time in the trace are read exactly. Period {}.", show_ps(period))],
        facts,
        lines,
        notes: vec!["run time is end less start; jitter is the largest distance of a start-to-start time from the period, gaps left out (an interval of 1.5 periods or more); only what the trace shows is checked".into()],
        differs: false,
    };
    Ok(field::finish(&out, o.flag("json")))
}

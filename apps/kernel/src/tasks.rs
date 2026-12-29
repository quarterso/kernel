//! A priority review of an RTOS task set: `kernel-cli tasks FILE`. Response-time analysis for fixed-priority preemptive tasks:
//! for each task, the longest time from its release to its end, against its deadline, PASS or FAIL with the margin.
//!
//! ```text
//! # Task set (made up)
//! priority higher-number-wins
//! switch cost 5 us
//! task control period 1 ms run 200 us deadline 1 ms priority 5 blocking 50 us
//! task log period 100 ms run 3 ms priority 1
//! lock bus inheritance yes: control 20 us, log 2 ms
//! end
//! ```
//!
//! The file ends with `end` (a cut file does not pass). Every time has its unit (s, ms, us, ns, ps). `priority higher-number-wins`
//! or `lower-number-wins` is needed: RTOSes differ and it is never guessed. A task has `period`, `run` (its worst case run time),
//! `priority`, and optionally `deadline` (the period when it is left out, and said) and `blocking` (time it may be held up by
//! something this file does not describe, such as interrupts off or a driver: added to what the locks give). `switch cost` is the
//! time of one context switch (0 when left out, and said): each run is taken as `run + 2 x switch cost`.
//!
//! Method (the response-time analysis of fixed-priority tasks, by iteration): `R = C + B + sum over tasks j of higher or equal
//! priority of ceil(R / T_j) x C_j`, started at `C + B` and repeated until it stops changing. It is FAIL as soon as R passes the
//! deadline, said as "at least". The answer is exact for independent periodic tasks, all released together (the worst case),
//! with the deadline no later than the period; the sums are in whole picoseconds. Assumptions, all printed:
//! - A task of an equal priority is taken as able to run before this one every time (what time slicing may do).
//! - Interrupts and anything not listed are not in the answer: list an interrupt as a task of the highest priority.
//! - A deadline after the period is Not checked: a run may then still be going at the next release, which this does not model.
//! - `lock NAME inheritance yes|no: TASK TIME, TASK TIME`: the time each task holds the lock. With inheritance (or a priority ceiling)
//!   a task is blocked at most once for each lock, by the longest hold of a lower priority task that uses it, when the lock is used
//!   by the task or by any task of at least its priority. Without inheritance a task that uses the lock waits for the holder, and if
//!   a task whose priority lies between the two can run meanwhile, the wait has no bound: that task is Not checked, never passed.
//! - Nested locks (one lock taken while another is held) are not modelled: the blocking sum above is not a bound for them. List
//!   such a lock's extra time in `blocking`.
//! - A task between the two users of a lock without inheritance is held up too: the higher one waits for the holder, so two of its runs
//!   can lie closer together than its period. `S = hold + C + B + sum of ceil(S / T_j) x C_j` is the time from the start of that wait
//!   to the end of this task. The holder cannot run once this task is ready, so its answer is `R = S - hold`. It is PASS, or Not
//!   checked: when R passes the deadline, when S passes this task's own period (an earlier run of it would count too, which this
//!   does not model), and when another task can run between the holder and this one.
//! - Load is the sum of run / period; over 100 % fails.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::collections::BTreeSet;

use crate::field::{self, Line, Out, answer, show_ps, verdict};
use quarter_report::Answer;

pub const USAGE: &str = "kernel-cli tasks FILE [--json]\n\nFILE: priority higher-number-wins | lower-number-wins; optional switch cost 5 us; task NAME period 1 ms run 200 us [deadline 1 ms] priority 5 [blocking 50 us]; lock NAME inheritance yes|no: TASK 20 us, TASK 2 ms; and a last line: end.\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

struct Task {
    name: String,
    period: i128,
    run: i128,
    deadline: Option<i128>,
    priority: i64,
    blocking: i128,
}

struct Lock {
    name: String,
    inherit: bool,
    holds: Vec<(usize, i128)>,
}

fn gcd(a: u128, b: u128) -> u128 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// The time at the start of `words` and how many words it took: "20us" is one, "20 us" is two.
fn time_at(words: &[&str], what: &str) -> Result<(i128, usize), String> {
    let first = words.first().ok_or_else(|| format!("{what} has no value"))?;
    if field::num_unit(first).1.is_empty() {
        let second = words.get(1).ok_or_else(|| format!("{what}: {first} has no unit"))?;
        return field::time(&format!("{first} {second}")).map(|t| (t, 2)).map_err(|e| format!("{what}: {e}"));
    }
    field::time(first).map(|t| (t, 1)).map_err(|e| format!("{what}: {e}"))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &[], &["json"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let name = field::name_of(file);
    let text = field::read_text(file)?;
    let (mut order, mut switch, mut ended) = (None::<bool>, None::<i128>, false);
    let mut tasks: Vec<Task> = vec![];
    let mut locks: Vec<(usize, String, bool, Vec<(String, i128)>)> = vec![];
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let err = |e: String| format!("{name}: line {n}: {e}");
        if ended {
            return Err(err("something follows the line end".into()));
        }
        if line == "end" {
            ended = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("priority ") {
            if order.is_some() {
                return Err(err("priority order is there twice".into()));
            }
            order = Some(match rest.trim() {
                "higher-number-wins" => true,
                "lower-number-wins" => false,
                other => return Err(err(format!("\"{other}\" is not higher-number-wins or lower-number-wins"))),
            });
        } else if let Some(rest) = line.strip_prefix("switch cost ") {
            if switch.is_some() {
                return Err(err("switch cost is there twice".into()));
            }
            switch = Some(field::time(rest.trim()).map_err(|e| err(format!("switch cost: {e}")))?);
            if switch.is_some_and(|s| s < 0) {
                return Err(err("switch cost is below zero".into()));
            }
        } else if let Some(rest) = line.strip_prefix("task ") {
            let words: Vec<&str> = rest.split_whitespace().collect();
            let tname = words.first().ok_or_else(|| err("a task has no name".into()))?.to_string();
            if tasks.iter().any(|t| t.name == tname) {
                return Err(err(format!("the task {tname} is there twice")));
            }
            let (mut period, mut runt, mut deadline, mut prio, mut block) = (None, None, None, None, None);
            let mut i = 1;
            while i < words.len() {
                let key = words[i];
                let dup = |x: bool| if x { Err(err(format!("{key} is there twice in the task {tname}"))) } else { Ok(()) };
                match key {
                    "period" | "run" | "deadline" | "blocking" => {
                        let (t, used) = time_at(&words[i + 1..], key).map_err(&err)?;
                        match key {
                            "period" => { dup(period.is_some())?; period = Some(t) }
                            "run" => { dup(runt.is_some())?; runt = Some(t) }
                            "deadline" => { dup(deadline.is_some())?; deadline = Some(t) }
                            _ => { dup(block.is_some())?; block = Some(t) }
                        }
                        i += 1 + used;
                    }
                    "priority" => {
                        dup(prio.is_some())?;
                        let v = words.get(i + 1).ok_or_else(|| err("priority has no value".into()))?;
                        prio = Some(v.parse::<i64>().map_err(|_| err(format!("priority \"{v}\" is not a whole number")))?);
                        i += 2;
                    }
                    other => return Err(err(format!("\"{other}\" is not period, run, deadline, priority or blocking"))),
                }
            }
            let need = |v: Option<i128>, k: &str| v.ok_or_else(|| err(format!("the task {tname} has no {k}")));
            let period = need(period, "period")?;
            let runt = need(runt, "run")?;
            let priority = prio.ok_or_else(|| err(format!("the task {tname} has no priority")))?;
            if period <= 0 || runt <= 0 || deadline.is_some_and(|d| d <= 0) || block.is_some_and(|b| b < 0) {
                return Err(err(format!("in the task {tname}, period, run and deadline must be above zero and blocking not below")));
            }
            tasks.push(Task { name: tname, period, run: runt, deadline, priority, blocking: block.unwrap_or(0) });
        } else if let Some(rest) = line.strip_prefix("lock ") {
            let (head, holds) = rest.split_once(':').ok_or_else(|| err("a lock reads: lock NAME inheritance yes|no: TASK 20 us, TASK 2 ms".into()))?;
            let w: Vec<&str> = head.split_whitespace().collect();
            let [lname, "inheritance", how] = w.as_slice() else { return Err(err("a lock reads: lock NAME inheritance yes|no: TASK 20 us, TASK 2 ms".into())) };
            let inherit = match *how {
                "yes" => true,
                "no" => false,
                other => return Err(err(format!("inheritance \"{other}\" is not yes or no"))),
            };
            if locks.iter().any(|l| l.1 == *lname) {
                return Err(err(format!("the lock {lname} is there twice")));
            }
            let mut hs = vec![];
            for part in holds.split(',') {
                let p: Vec<&str> = part.split_whitespace().collect();
                let who = p.first().ok_or_else(|| err("an empty hold: write TASK 20 us".into()))?;
                let (t, used) = time_at(&p[1..], &format!("the hold of {who} on {lname}")).map_err(&err)?;
                if used + 1 != p.len() {
                    return Err(err(format!("\"{}\" is not TASK TIME", part.trim())));
                }
                if t <= 0 {
                    return Err(err(format!("the hold of {who} on {lname} is not above zero")));
                }
                if hs.iter().any(|h: &(String, i128)| h.0 == *who) {
                    return Err(err(format!("{who} is there twice in the lock {lname}")));
                }
                hs.push((who.to_string(), t));
            }
            locks.push((n, lname.to_string(), inherit, hs));
        } else {
            return Err(err(format!("\"{line}\" does not start with priority, switch cost, task or lock")));
        }
    }
    if !ended {
        return Err(format!("{name}: the last line is not `end`. The file may be cut off"));
    }
    let higher_wins = order.ok_or_else(|| format!("{name}: `priority higher-number-wins` or `priority lower-number-wins` is needed. The order of priorities is never guessed"))?;
    if tasks.is_empty() {
        return Err(format!("{name}: there is no task"));
    }
    let sw = switch.unwrap_or(0);
    // A rank that is larger for a more urgent task.
    let rank: Vec<i64> = tasks.iter().map(|t| if higher_wins { t.priority } else { -t.priority }).collect();
    let mut table: Vec<Lock> = vec![];
    for (n, lname, inherit, hs) in &locks {
        let mut holds = vec![];
        for (who, t) in hs {
            let idx = tasks.iter().position(|x| &x.name == who).ok_or_else(|| format!("{name}: line {n}: the lock {lname} names the task {who}, which is not in the file"))?;
            holds.push((idx, *t));
        }
        table.push(Lock { name: lname.clone(), inherit: *inherit, holds });
    }
    let cost = |i: usize| tasks[i].run + 2 * sw;

    // Load, exactly.
    let mut frac: (u128, u128) = (0, 1);
    let mut load_ok = true;
    for (i, t) in tasks.iter().enumerate() {
        let (a, b) = (cost(i) as u128, t.period as u128);
        let (num, den) = (frac.0.checked_mul(b).zip(a.checked_mul(frac.1)).and_then(|(x, y)| x.checked_add(y)), frac.1.checked_mul(b));
        match num.zip(den) {
            Some((n, d)) => {
                let g = gcd(n, d).max(1);
                frac = (n / g, d / g);
            }
            None => load_ok = false,
        }
    }
    let mut lines = vec![];
    let mut facts = vec![];
    if load_ok {
        let ok = frac.0 <= frac.1;
        let pct = frac.0 as f64 * 100.0 / frac.1 as f64;
        lines.push(Line::new(verdict("Load of the processor", Some(pct), format!("{} %", field::short(pct)), None, Some(100.0), "%", answer(ok)), if ok { format!("{} % to spare", field::short(100.0 - pct)) } else { format!("{} % over", field::short(pct - 100.0)) }));
    } else {
        lines.push(Line::open("Load of the processor", "the periods are so far apart that the sum does not fit in this command"));
    }

    // Each task.
    for (i, t) in tasks.iter().enumerate() {
        let what = format!("Task {}", t.name);
        let deadline = t.deadline.unwrap_or(t.period);
        if t.deadline.is_none() {
            facts.push((format!("{} deadline", t.name), format!("{}, its period (none was given)", show_ps(t.period))));
        }
        if deadline > t.period {
            lines.push(Line::open(&what, format!("its deadline {} is after its period {}: a run may still be going at the next release, which this does not model", show_ps(deadline), show_ps(t.period))));
            continue;
        }
        // Blocking from locks.
        let mut block = t.blocking;
        let mut unbounded: Option<String> = None;
        // Holds of locks without inheritance that a higher task waits for, and why they matter to this one.
        let (mut held, mut waits, mut held_off) = (0i128, String::new(), false);
        for l in &table {
            let uses = l.holds.iter().any(|h| h.0 == i);
            let lower: Vec<&(usize, i128)> = l.holds.iter().filter(|h| rank[h.0] < rank[i]).collect();
            let longest = lower.iter().map(|h| h.1).max().unwrap_or(0);
            if lower.is_empty() {
                continue;
            }
            if l.inherit {
                if l.holds.iter().any(|h| rank[h.0] >= rank[i]) {
                    block += longest;
                }
            } else if uses {
                // The holder may be held off by a task between the two, as long as that one runs.
                for h in &lower {
                    if let Some((m, _)) = tasks.iter().enumerate().find(|(m, _)| *m != h.0 && rank[*m] >= rank[h.0] && rank[*m] < rank[i]) {
                        unbounded = Some(format!("priority inversion without a bound: {} waits for the lock {}, held by {}, and {} (priority between them) can run meanwhile. Turn on inheritance for the lock, or take {} out of between", t.name, l.name, tasks[h.0].name, tasks[m].name, tasks[m].name));
                    }
                }
                block += longest;
            } else if let Some(h) = l.holds.iter().find(|h| rank[h.0] >= rank[i]) {
                held += longest;
                waits = format!("{} waits for the lock {}, which has no inheritance, so two of its runs can lie closer together than its period", tasks[h.0].name, l.name);
                held_off |= lower.iter().any(|h| (0..tasks.len()).any(|m| m != h.0 && rank[m] >= rank[h.0] && rank[m] < rank[i]));
            }
        }
        if let Some(why) = unbounded {
            lines.push(Line::open(&what, why));
            continue;
        }
        let others: Vec<usize> = (0..tasks.len()).filter(|j| *j != i && rank[*j] >= rank[i]).collect();
        let solve = |base: i128, limit: i128| {
            let (mut r, mut settled, mut steps) = (base, false, 0u32);
            while steps < 1_000_000 {
                steps += 1;
                let mut next = base;
                for j in &others {
                    let (c, p) = (cost(*j), tasks[*j].period);
                    next += (r + p - 1) / p * c;
                }
                if next == r {
                    settled = true;
                    break;
                }
                r = next;
                if r > limit {
                    break;
                }
            }
            (r, settled)
        };
        let (mut r, mut settled) = solve(cost(i) + block, deadline);
        if held > 0 && r <= deadline {
            // From the start of the wait. The hold is over before this task is released, so it is not part of its answer.
            let (s, done) = solve(held + cost(i) + block, t.period);
            if held_off || s > t.period || s - held > deadline {
                lines.push(Line::open(&what, format!("{waits}. Whether this task then always ends before its deadline {} is not known", show_ps(deadline))));
                continue;
            }
            (r, settled) = (s - held, done);
        }
        let note = |r: i128| {
            let b = if block > 0 { format!(" (blocking {})", show_ps(block)) } else { String::new() };
            let c = if sw > 0 { format!(" (each run {} with 2 context switches)", show_ps(cost(i))) } else { String::new() };
            if r <= deadline { format!("{} to spare of the deadline {}{b}{c}", show_ps(deadline - r), show_ps(deadline)) } else { format!("over the deadline {} by at least {}{b}{c}", show_ps(deadline), show_ps(r - deadline)) }
        };
        if r > deadline {
            lines.push(Line::new(verdict(&what, Some(r as f64), format!("at least {}", show_ps(r)), None, Some(deadline as f64), "ps", Answer::Crossed), note(r)));
        } else if settled {
            lines.push(Line::new(verdict(&what, Some(r as f64), show_ps(r), None, Some(deadline as f64), "ps", Answer::Held), note(r)));
        } else {
            lines.push(Line::open(&what, "the iteration did not settle in a million steps"));
        }
    }
    let names: BTreeSet<&str> = tasks.iter().map(|t| t.name.as_str()).collect();
    facts.push(("tasks".to_string(), format!("{} ({})", names.len(), names.into_iter().collect::<Vec<_>>().join(", "))));
    facts.push(("priority".to_string(), (if higher_wins { "a higher number is more urgent" } else { "a lower number is more urgent" }).to_string()));
    facts.push(("switch cost".to_string(), if switch.is_some() { show_ps(sw) } else { "0 s (none was given)".to_string() }));
    let out = Out {
        title: format!("Task priorities of {name}"),
        head: vec!["Response-time analysis, fixed priority, preemptive; independent periodic tasks released together; equal priorities taken as able to go first; interrupts only if listed as tasks; nested locks are not modelled (the blocking sum is not a bound for them).".to_string()],
        facts,
        lines,
        notes: vec!["R = C + B + sum of ceil(R / T) x C over tasks of higher or equal priority, repeated until it settles; FAIL as soon as it passes the deadline (said as at least); a deadline after the period is not analysed".into()],
        differs: false,
    };
    Ok(field::finish(&out, o.flag("json")))
}

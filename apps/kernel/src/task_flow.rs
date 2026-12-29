//! The flow between tasks in C: `kernel-cli task-flow FILE-OR-FOLDER ... [--isr NAMES] [--json]` (row 74, beside
//! `state-machine`): which FreeRTOS task or interrupt gives to which queue, semaphore, event group or stream, and who takes.
//!
//! A task is a function that is given to `xTaskCreate`; an interrupt is a function whose name ends in `_IRQHandler`,
//! `_Handler`, `_ISR` or `_isr`, or is named with `--isr`. What they call is followed through the files. FAIL: something is
//! waited for that nobody gives, or given and nobody takes it; an interrupt calls a function that can block (one without
//! `FromISR`); a task function comes to its end, which FreeRTOS forbids; two tasks take two mutexes in opposite order.
//!
//! An object is known by the name of its variable at file level. One that is reached through a parameter or given to a
//! function that is not in the files makes every one-sided finding Not checked. Exit 0 all pass, 3 one failed, 5 not checked.

use std::collections::{BTreeMap, BTreeSet};

use quarter_report::Answer;

use crate::c_code;
use crate::complexity::{K, Tok};
use crate::field::{self, Line, Out, verdict};
use crate::irq_review::arguments;
use crate::microros::{in_choice, in_loop};

pub const USAGE: &str = "kernel-cli task-flow FILE-OR-FOLDER ... [--isr NAMES] [--json]\n\n  --isr  more functions that are interrupts, with commas between them\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// Gives (true) or takes (false) what its first argument names. With `FromISR` behind the name it does not block.
const CALLS: [(&str, bool); 18] = [
    ("xQueueSend", true), ("xQueueSendToBack", true), ("xQueueSendToFront", true), ("xQueueOverwrite", true), ("xQueueReceive", false), ("xQueuePeek", false),
    ("xSemaphoreGive", true), ("xSemaphoreTake", false), ("xSemaphoreGiveRecursive", true), ("xSemaphoreTakeRecursive", false),
    ("xEventGroupSetBits", true), ("xEventGroupWaitBits", false),
    ("xStreamBufferSend", true), ("xStreamBufferReceive", false), ("xMessageBufferSend", true), ("xMessageBufferReceive", false), ("xQueueSelectFromSet", false),
    // Sets its own bits and waits for those of the others.
    ("xEventGroupSync", true),
];
/// More that an interrupt must not call.
const BLOCKS: [&str; 21] = [
    "vTaskDelay", "vTaskDelayUntil", "xTaskDelayUntil", "ulTaskNotifyTake", "ulTaskNotifyTakeIndexed", "xTaskNotifyWait", "xTaskNotifyWaitIndexed", "xTaskNotify", "xTaskNotifyIndexed", "xTaskNotifyGive", "xTaskNotifyGiveIndexed",
    "vTaskSuspend", "vTaskResume", "xTimerStart", "xTimerStop", "xTimerReset", "xTimerChangePeriod", "xTimerDelete", "xTimerPendFunctionCall", "xEventGroupClearBits", "xTaskNotifyAndQuery",
];

/// Whether this is a call of FreeRTOS that is known here.
pub(crate) fn of_rtos(name: &str) -> bool {
    let base = name.strip_suffix("FromISR").unwrap_or(name);
    name == "xQueueAddToSet" || BLOCKS.contains(&name) || CALLS.iter().any(|c| c.0 == base)
}

#[derive(Debug, Clone)]
enum Step {
    Give(String),
    Take(String),
    Call(String),
}

#[derive(Default)]
struct Code {
    /// What each function does, in the order of its text: the step and its place.
    steps: BTreeMap<String, Vec<(Step, String)>>,
    /// Functions that surely come to an endless loop or a `vTaskDelete`, those where a condition or a `return` stands
    /// before it, and those with a loop that may end.
    endless: BTreeSet<String>,
    maybe: BTreeSet<String>,
    loops: BTreeSet<String>,
    /// Calls that can block: the function that makes them, the call, the place.
    blocks: Vec<(String, String, String)>,
    mutexes: BTreeSet<String>,
    /// Functions that each one calls and that are not in the files.
    beyond: BTreeMap<String, BTreeSet<String>>,
    /// Objects given to a function that is not known here, and places where the object is not known.
    given_away: BTreeSet<String>,
    unknown: Vec<String>,
    /// Waits for a notification: who gives it is not followed.
    notified: Vec<String>,
}

/// Whether the loop whose word stands at `i` can be left: a `break` of its own, or a `return` or `goto` in it.
fn left(t: &[Tok], i: usize, end: usize) -> bool {
    // Behind the brackets of the loop.
    let (mut k, mut depth) = (i + 1, 0);
    while k < end {
        match t[k].text.as_str() {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => {}
        }
        k += 1;
        if depth == 0 {
            break;
        }
    }
    // Without braces its body is one statement.
    let braces = t.get(k).is_some_and(|x| x.text == "{");
    let (mut depth, mut inner, mut waits, mut round) = (0i32, vec![], false, 0i32);
    for x in &t[k.min(end)..end] {
        match x.text.as_str() {
            "return" | "goto" => return true,
            "break" if inner.is_empty() => return true,
            "for" | "while" | "switch" | "do" => waits = true,
            "(" => round += 1,
            ")" => round -= 1,
            "{" => {
                depth += 1;
                if std::mem::take(&mut waits) {
                    inner.push(depth);
                }
            }
            "}" => {
                inner.retain(|d| *d < depth);
                depth -= 1;
                if depth == 0 && braces {
                    return false;
                }
            }
            ";" if round == 0 => {
                // An inner loop without braces ends here.
                waits = false;
                if depth == 0 && !braces {
                    return false;
                }
            }
            _ => {}
        }
    }
    false
}

/// The names of variables at file level.
fn globals(src: &c_code::Sources) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for s in &src.files {
        for stmt in c_code::top_statements(s) {
            let head: Vec<&&Tok> = stmt.iter().take_while(|t| t.text != "=").collect();
            // A prototype or a type of a function.
            if head.iter().any(|t| t.text == "(") || head.first().is_some_and(|t| t.text == "typedef") {
                continue;
            }
            out.extend(head.iter().filter(|t| t.kind == K::Ident).map(|t| t.text.clone()));
        }
    }
    out
}

/// The object that an argument names: `queue`, `&queue`, `app.queue`. None when it does not begin with a variable at file level.
fn object(arg: &[String], globals: &BTreeSet<String>) -> Option<String> {
    let arg: Vec<&str> = arg.iter().map(String::as_str).filter(|w| !matches!(*w, "&" | "(" | ")")).collect();
    let plain = arg.iter().all(|w| matches!(*w, "." | "->") || w.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    (plain && globals.contains(*arg.first()?)).then(|| arg.join(""))
}

fn read(src: &c_code::Sources) -> Code {
    let known: BTreeSet<&str> = src.files.iter().flat_map(|s| s.parsed.funcs.iter().map(|f| f.name.as_str())).collect();
    let globals = globals(src);
    let mut c = Code::default();
    for s in &src.files {
        let t = &s.lexed.toks;
        for f in &s.parsed.funcs {
            let mut steps = vec![];
            for i in f.lo..f.hi {
                let word = t[i].text.as_str();
                let at = format!("{}:{}", s.name, t[i].line);
                let text = |from: usize, n: usize| t[from..(from + n).min(f.hi)].iter().map(|x| x.text.as_str()).collect::<Vec<_>>();
                if t[i].kind != K::Ident || t.get(i + 1).is_none_or(|n| n.text != "(") {
                    continue;
                }
                // Behind an `if` or a `return` it may never be reached, and the function comes to its end.
                let mut comes_to = || {
                    let sure = !in_choice(t, f.lo + 1, f.hi, i) && !in_loop(t, f.lo + 1, f.hi, i);
                    if sure { c.endless.insert(f.name.clone()) } else { c.maybe.insert(f.name.clone()) };
                };
                match word {
                    "for" => {
                        c.loops.insert(f.name.clone());
                        if text(i + 1, 4) == ["(", ";", ";", ")"] && !left(t, i, f.hi) {
                            comes_to();
                        }
                    }
                    "while" => {
                        c.loops.insert(f.name.clone());
                        if matches!(text(i + 1, 3)[..], ["(", "1" | "true" | "pdTRUE", ")"]) && !left(t, i, f.hi) {
                            comes_to();
                        }
                    }
                    // Of itself. With the handle of another task this one goes on.
                    "vTaskDelete" if matches!(text(i + 1, 3)[..], ["(", "NULL" | "0" | "nullptr", ")"]) => {
                        comes_to();
                    }
                    _ => {}
                }
                // The queue goes into the set: what arrives in the queue wakes the set, and the queue itself gets nothing by this.
                if word == "xQueueAddToSet" {
                    match arguments(t, i).get(1).and_then(|a| object(a, &globals)) {
                        Some(o) => steps.push((Step::Give(o), at)),
                        None => c.unknown.push(format!("{word} at {at}")),
                    }
                    continue;
                }
                let base = word.strip_suffix("FromISR").unwrap_or(word);
                if let Some((_, gives)) = CALLS.iter().find(|x| x.0 == base) {
                    if base == word {
                        c.blocks.push((f.name.clone(), word.to_string(), at.clone()));
                    }
                    match arguments(t, i).first().and_then(|a| object(a, &globals)) {
                        Some(o) if base == "xEventGroupSync" => steps.extend([(Step::Give(o.clone()), at.clone()), (Step::Take(o), at)]),
                        Some(o) => steps.push((if *gives { Step::Give(o) } else { Step::Take(o) }, at)),
                        None => c.unknown.push(format!("{word} at {at}")),
                    }
                    continue;
                }
                if BLOCKS.contains(&word) {
                    if word.starts_with("ulTaskNotifyTake") || word.starts_with("xTaskNotifyWait") {
                        c.notified.push(format!("{word} at {at}"));
                    }
                    c.blocks.push((f.name.clone(), word.to_string(), at));
                    continue;
                }
                if matches!(word, "xSemaphoreCreateMutex" | "xSemaphoreCreateRecursiveMutex" | "xSemaphoreCreateMutexStatic" | "xSemaphoreCreateRecursiveMutexStatic") {
                    // `name = xSemaphoreCreateMutex()`, back to the beginning of the statement.
                    let from = (f.lo..i).rev().find(|k| matches!(t[*k].text.as_str(), ";" | "{" | "}")).map_or(f.lo, |k| k + 1);
                    let left: Vec<String> = t[from..i].iter().take_while(|x| x.text != "=").map(|x| x.text.clone()).collect();
                    match object(&left, &globals) {
                        Some(o) => {
                            c.mutexes.insert(o);
                        }
                        None => c.unknown.push(format!("{word} at {at}")),
                    }
                    continue;
                }
                if known.contains(word) {
                    steps.push((Step::Call(word.to_string()), at));
                } else if !matches!(word, "if" | "for" | "while" | "switch" | "return" | "sizeof" | "configASSERT" | "assert" | "vQueueAddToRegistry") {
                    if !word.ends_with("FromISR") && !word.starts_with("port") && !word.starts_with("task") {
                        c.beyond.entry(f.name.clone()).or_default().insert(word.to_string());
                    }
                    // What a function that is not here does with it is not known.
                    c.given_away.extend(arguments(t, i).iter().filter_map(|a| object(a, &globals)));
                }
            }
            c.steps.entry(f.name.clone()).or_default().extend(steps);
        }
    }
    c
}

impl Code {
    /// A function and everything that it calls.
    fn reach(&self, from: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::from([from.to_string()]);
        let mut next = vec![from.to_string()];
        while let Some(f) = next.pop() {
            for (step, _) in self.steps.get(&f).into_iter().flatten() {
                if let Step::Call(g) = step {
                    if seen.insert(g.clone()) {
                        next.push(g.clone());
                    }
                }
            }
        }
        seen
    }

    /// What a call of `f` leaves behind: the mutexes it still holds at its end, such as `bus_lock` does, and those of its
    /// caller that it gave back, as `bus_unlock`. `done` keeps what was worked out; a function that calls itself adds nothing.
    fn leaves(&self, f: &str, done: &mut BTreeMap<String, (Vec<String>, BTreeSet<String>)>) -> (Vec<String>, BTreeSet<String>) {
        if let Some(d) = done.get(f) {
            return d.clone();
        }
        done.insert(f.to_string(), Default::default());
        let (mut held, mut gone): (Vec<String>, BTreeSet<String>) = Default::default();
        for (step, _) in self.steps.get(f).into_iter().flatten() {
            let (takes, gives) = match step {
                Step::Take(o) if self.mutexes.contains(o) => (vec![o.clone()], BTreeSet::new()),
                Step::Take(_) => continue,
                Step::Give(o) => (vec![], BTreeSet::from([o.clone()])),
                Step::Call(g) => self.leaves(g, done),
            };
            for o in gives {
                if held.contains(&o) { held.retain(|h| *h != o) } else { gone.insert(o); }
            }
            held.extend(takes);
        }
        done.insert(f.to_string(), (held.clone(), gone.clone()));
        (held, gone)
    }

    /// Mutexes that are taken while another is held: the held one, the taken one, the function, the place.
    fn order(&self) -> Vec<(String, String, String, String)> {
        let (mut out, mut done) = (vec![], BTreeMap::new());
        for (f, steps) in &self.steps {
            let mut held: Vec<String> = vec![];
            for (step, at) in steps {
                let taken: Vec<String> = match step {
                    Step::Take(o) if self.mutexes.contains(o) => vec![o.clone()],
                    Step::Give(o) => {
                        held.retain(|h| h != o);
                        vec![]
                    }
                    Step::Take(_) => vec![],
                    Step::Call(g) => self.reach(g).iter().filter_map(|g| self.steps.get(g)).flatten().filter_map(|(s, _)| if let Step::Take(o) = s { Some(o.clone()) } else { None }).filter(|o| self.mutexes.contains(o)).collect(),
                };
                for t in &taken {
                    out.extend(held.iter().filter(|h| *h != t).map(|h| (h.clone(), t.clone(), f.clone(), at.clone())));
                }
                match step {
                    Step::Take(_) => held.extend(taken),
                    Step::Call(g) => {
                        let (takes, gives) = self.leaves(g, &mut done);
                        held.retain(|h| !gives.contains(h));
                        held.extend(takes);
                    }
                    Step::Give(_) => {}
                }
            }
        }
        out
    }
}

fn list<'a>(v: impl IntoIterator<Item = &'a String>) -> String {
    v.into_iter().cloned().collect::<Vec<_>>().join(", ")
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["isr"], &["json"], USAGE)?;
    if o.pos.is_empty() {
        return Err(format!("a file or a folder is needed\n\n{USAGE}"));
    }
    let src = c_code::read(&o.pos)?;
    let c = read(&src);
    let more: Vec<&str> = o.many("isr").iter().flat_map(|l| l.split(',')).map(str::trim).filter(|n| !n.is_empty()).collect();
    if let Some(n) = more.iter().find(|n| !c.steps.contains_key(**n)) {
        return Err(format!("--isr {n}: there is no such function in the files"));
    }
    let (tasks, unread) = crate::rtos_config::tasks(&src);
    let isrs: BTreeSet<String> = c.steps.keys().filter(|n| more.contains(&n.as_str()) || ["_IRQHandler", "_Handler", "_ISR", "_isr"].iter().any(|e| n.ends_with(e))).cloned().collect();
    let names: BTreeSet<String> = tasks.iter().map(|t| t.name.trim_start_matches('&').to_string()).collect();

    let mut lines: Vec<Line> = src.problems.iter().chain(&unread).map(|p| Line::open("File", p.clone())).collect();
    let mut add = |what: String, found: String, ans: Answer| lines.push(Line::new(verdict(&what, None, found, None, None, "", ans), ""));
    if names.is_empty() {
        add("Tasks".into(), String::new(), Answer::NotChecked("no xTaskCreate was found in the files".into()));
    }
    // Who does what: the tasks, the interrupts, and main with what it calls before the tasks run.
    let mut who: BTreeMap<String, BTreeSet<String>> = names.iter().chain(&isrs).map(|n| (n.clone(), c.reach(n))).collect();
    if c.steps.contains_key("main") {
        who.insert("main".into(), c.reach("main"));
    }
    let of = |f: &str| -> BTreeSet<String> { who.iter().filter(|w| w.1.contains(f)).map(|w| w.0.clone()).collect() };

    let mut flow: BTreeMap<&str, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
    // Steps in a function that nobody is seen to call: they may run and may not.
    let mut loose: BTreeSet<&str> = BTreeSet::new();
    for (f, steps) in &c.steps {
        let by = of(f);
        for (step, _) in steps {
            let (Step::Give(x) | Step::Take(x)) = step else { continue };
            if by.is_empty() {
                loose.insert(x);
            }
            let e = flow.entry(x).or_default();
            if matches!(step, Step::Give(_)) { e.0.extend(by.clone()) } else { e.1.extend(by.clone()) }
        }
    }
    let mut facts = vec![("Tasks".to_string(), list(&names)), ("Interrupts".to_string(), list(&isrs))];
    // Why a side that is missing may still be there.
    let blind = if !c.unknown.is_empty() {
        Some(format!("the object of {} is not known, and it can be this one", c.unknown[0]))
    } else if !src.problems.is_empty() || !unread.is_empty() {
        Some("not all of the files was read".to_string())
    } else {
        None
    };
    for (x, (give, take)) in &flow {
        let mutex = c.mutexes.contains(*x);
        facts.push((if mutex { format!("Mutex {x}") } else { format!("Flow of {x}") }, if mutex { format!("held by {}", list(take)) } else { format!("{} -> {}", if give.is_empty() { "nobody".into() } else { list(give) }, if take.is_empty() { "nobody".into() } else { list(take) }) }));
        let (missing, what) = match (give.is_empty(), take.is_empty()) {
            (false, false) => {
                add(format!("{x} is given and taken"), String::new(), Answer::Held);
                continue;
            }
            (true, false) if mutex => (true, "it is taken and never given back"),
            (true, false) => (true, "it is waited for and nobody gives it: the wait never ends"),
            (false, true) => (true, "it is given and nobody takes it"),
            (true, true) => (false, "it is used only in functions that no task, interrupt or main is seen to call"),
        };
        let why = if c.given_away.contains(*x) { Some("it is given to a function that is not in the files".to_string()) } else if loose.contains(x) { Some("it is also used in a function that nobody is seen to call".into()) } else { blind.clone() };
        let ans = match why {
            _ if !missing => Answer::NotChecked(what.into()),
            Some(w) => Answer::NotChecked(w),
            None => Answer::Crossed,
        };
        add(format!("{x} is given and taken"), what.into(), ans);
    }
    if !c.notified.is_empty() {
        add("Every notification that is waited for is given".into(), String::new(), Answer::NotChecked(format!("who notifies a task is not followed: {}", c.notified.join(", "))));
    }
    for isr in &isrs {
        let inside = c.reach(isr);
        let bad: Vec<String> = c.blocks.iter().filter(|b| inside.contains(&b.0)).map(|b| format!("{} at {}", b.1, b.2)).collect();
        // What is called and is not in the files is named: nobody looked into it.
        let beyond: BTreeSet<&String> = inside.iter().filter_map(|f| c.beyond.get(f)).flatten().collect();
        let (found, ans) = if !bad.is_empty() {
            (bad.join(", "), Answer::Crossed)
        } else if !src.problems.is_empty() {
            (String::new(), Answer::NotChecked("not all of the files was read, and what it calls can be there".into()))
        } else {
            (if beyond.is_empty() { String::new() } else { format!("not in the files, so not looked into: {}", list(beyond)) }, Answer::Held)
        };
        add(format!("{isr} calls nothing that blocks"), found, ans);
    }
    for t in &names {
        let what = format!("{t} never comes to its end");
        if !c.steps.contains_key(t) {
            add(what, String::new(), Answer::NotChecked("its function is not in the files".into()));
        } else if c.endless.contains(t) {
            add(what, String::new(), Answer::Held);
        } else if c.loops.contains(t) || c.reach(t).iter().any(|f| c.endless.contains(f) || c.maybe.contains(f)) {
            add(what, String::new(), Answer::NotChecked("it has a loop with a condition, a condition or a return stands before its endless loop or its vTaskDelete, or it calls a function that does not end".into()));
        } else {
            add(what, "it has no endless loop and no vTaskDelete: a task function must not return".into(), Answer::Crossed);
        }
    }
    // Two mutexes, one after the other, in both orders.
    let order = c.order();
    let mut pairs = 0;
    for (a, b, f, at) in &order {
        if a < b {
            pairs += 1;
            for (_, _, g, there) in order.iter().filter(|x| x.0 == *b && x.1 == *a) {
                let both: BTreeSet<String> = of(f).union(&of(g)).cloned().collect();
                let found = format!("{f} takes {a}, then {b} ({at}); {g} takes {b}, then {a} ({there})");
                add(format!("{a} and {b} are taken in one order"), found, if both.len() > 1 { Answer::Crossed } else { Answer::NotChecked("both orders are seen in one task only".into()) });
            }
        }
    }
    let crossed = order.iter().any(|x| order.iter().any(|y| y.0 == x.1 && y.1 == x.0));
    if !crossed && c.mutexes.len() > 1 {
        // With three and more a circle can be longer than two.
        let circle = c.mutexes.iter().any(|m| {
            let (mut seen, mut next) = (BTreeSet::new(), vec![m]);
            while let Some(x) = next.pop() {
                for e in order.iter().filter(|e| e.0 == *x) {
                    if e.1 == *m {
                        return true;
                    }
                    if seen.insert(&e.1) {
                        next.push(&e.1);
                    }
                }
            }
            false
        });
        let ans = if circle {
            Answer::Crossed
        } else if let Some(b) = &blind {
            Answer::NotChecked(b.clone())
        } else {
            Answer::Held
        };
        add("Mutexes are taken in one order".into(), if circle { "they are taken in a circle".into() } else { format!("{} of them, {} taken while another was held", c.mutexes.len(), pairs.max(order.len())) }, ans);
    }
    let notes = vec!["Read from the text, in its order: a give in only one branch counts as given. Whether a queue is long enough and a task fast enough is not looked at: kernel-cli tasks and rtos do that. kernel-cli state-machine checks the states inside of a task.".to_string()];
    let out = Out { title: "Flow between tasks".into(), head: vec![], facts, lines, notes, differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

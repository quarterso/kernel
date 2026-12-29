//! FreeRTOS settings and task priorities: `kernel-cli rtos FreeRTOSConfig.h [SOURCES ...] [--json]`.
//!
//! The settings are read from the header, and the tasks from the `xTaskCreate` and `xTaskCreateStatic` calls of the sources.
//! FAIL: no `configASSERT`, or one that does not use what it is given; stack overflow check off; `configMAX_SYSCALL_INTERRUPT_PRIORITY` of 0 (the FreeRTOS Cortex-M page
//! says it must not be 0); a mutex used with `configUSE_MUTEXES` off; a task priority at or above `configMAX_PRIORITIES`
//! (FreeRTOS lowers it without a word); a task at the idle priority 0; a stack depth below `configMINIMAL_STACK_SIZE`.
//! A value that cannot be worked out from the header is Not checked. The response times of the tasks against their deadlines
//! are `kernel-cli tasks`. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::collections::{BTreeMap, BTreeSet};

use quarter_report::Answer;

use crate::c_code::{self, Sources};
use crate::complexity::K;
use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli rtos FreeRTOSConfig.h [SOURCE-OR-FOLDER ...] [--json]\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

type Defines = BTreeMap<String, Vec<String>>;

/// A whole number from tokens: numbers, names defined as numbers, + - * << and brackets. None when anything else is there.
fn value(words: &[String], d: &Defines, depth: u8) -> Option<i64> {
    let mut at = 0;
    let v = sum(words, &mut at, d, depth)?;
    (at == words.len()).then_some(v)
}

fn sum(w: &[String], at: &mut usize, d: &Defines, depth: u8) -> Option<i64> {
    let mut v = shifted(w, at, d, depth)?;
    while let Some(op) = w.get(*at).filter(|o| *o == "<" && w.get(*at + 1) == Some(o) || *o == ">" && w.get(*at + 1) == Some(o)) {
        let left = op == "<";
        *at += 2;
        let n = u32::try_from(shifted(w, at, d, depth)?).ok()?;
        v = if left { v.checked_shl(n)? } else { v.checked_shr(n)? };
    }
    Some(v)
}

fn shifted(w: &[String], at: &mut usize, d: &Defines, depth: u8) -> Option<i64> {
    let mut v = product(w, at, d, depth)?;
    while let Some(op) = w.get(*at).filter(|o| *o == "+" || *o == "-") {
        let plus = op == "+";
        *at += 1;
        let n = product(w, at, d, depth)?;
        v = if plus { v.checked_add(n)? } else { v.checked_sub(n)? };
    }
    Some(v)
}

fn product(w: &[String], at: &mut usize, d: &Defines, depth: u8) -> Option<i64> {
    let mut v = atom(w, at, d, depth)?;
    while w.get(*at).is_some_and(|o| o == "*" || o == "/") {
        let times = w[*at] == "*";
        *at += 1;
        let n = atom(w, at, d, depth)?;
        v = if times { v.checked_mul(n)? } else { v.checked_div(n)? };
    }
    Some(v)
}

fn atom(w: &[String], at: &mut usize, d: &Defines, depth: u8) -> Option<i64> {
    let t = w.get(*at)?;
    *at += 1;
    if t == "(" {
        // A cast such as `( unsigned short ) 128`.
        let mut j = *at;
        while w.get(j).is_some_and(|x| matches!(x.as_str(), "unsigned" | "signed" | "short" | "long" | "int" | "char" | "uint8_t" | "uint16_t" | "uint32_t" | "size_t" | "TickType_t" | "UBaseType_t" | "configSTACK_DEPTH_TYPE")) {
            j += 1;
        }
        if j > *at && w.get(j).is_some_and(|x| x == ")") {
            *at = j + 1;
            return atom(w, at, d, depth);
        }
        let v = sum(w, at, d, depth)?;
        (w.get(*at)? == ")").then(|| *at += 1)?;
        return Some(v);
    }
    let digits = t.trim_end_matches(['u', 'U', 'l', 'L']);
    if let Some(h) = digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
        return i64::from_str_radix(h, 16).ok();
    }
    if digits.bytes().all(|b| b.is_ascii_digit()) && !digits.is_empty() {
        return digits.parse().ok();
    }
    if t == "tskIDLE_PRIORITY" {
        return Some(0);
    }
    if depth > 8 {
        return None;
    }
    value(d.get(t)?, d, depth + 1)
}

/// Whether a `configASSERT` looks at what it is given: its body is not empty, and uses the argument other than in a cast
/// to void or a `sizeof`. `body` is the words after the name.
fn looks(body: &[String]) -> bool {
    if body.first().is_none_or(|w| w != "(") {
        return !body.is_empty(); // another name for an assert
    }
    let Some(close) = body.iter().position(|w| w == ")") else { return false };
    let (params, rest) = (&body[1..close], &body[close + 1..]);
    (0..rest.len()).filter(|&k| params.contains(&rest[k])).any(|k| {
        let mut j = k;
        while j > 0 && rest[j - 1] == "(" {
            j -= 1;
        }
        let cast = j >= 3 && rest[j - 1] == ")" && rest[j - 2] == "void" && rest[j - 3] == "(";
        let measured = j > 0 && rest[j - 1] == "sizeof";
        !cast && !measured
    })
}

pub(crate) struct Task {
    pub(crate) name: String,
    at: String,
    stack: Vec<String>,
    priority: Vec<String>,
}

/// The tasks, and the places that make a task in a way that is not read here.
pub(crate) fn tasks(src: &Sources) -> (Vec<Task>, Vec<String>) {
    let mut out = vec![];
    let mut unread = vec![];
    for s in &src.files {
        let t = &s.lexed.toks;
        for i in 0..t.len() {
            if !t[i].text.starts_with("xTaskCreate") || t.get(i + 1).is_none_or(|x| x.text != "(") || s.parsed.funcs.iter().all(|f| !(f.lo < i && i < f.hi)) {
                continue;
            }
            // All of these have the name second, the depth third and the priority fifth.
            if !["xTaskCreate", "xTaskCreateStatic", "xTaskCreatePinnedToCore", "xTaskCreateStaticPinnedToCore", "xTaskCreateAffinitySet", "xTaskCreateStaticAffinitySet"].contains(&t[i].text.as_str()) {
                unread.push(format!("{} at {}:{} is not read", t[i].text, s.name, t[i].line));
                continue;
            }
            let mut args: Vec<Vec<String>> = vec![vec![]];
            let mut depth = 0;
            for x in &t[i + 1..] {
                match x.text.as_str() {
                    "(" => {
                        depth += 1;
                        if depth == 1 {
                            continue;
                        }
                    }
                    ")" => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    "," if depth == 1 => {
                        args.push(vec![]);
                        continue;
                    }
                    _ => {}
                }
                args.last_mut().expect("one").push(x.text.clone());
            }
            // (code, name, depth, parameters, priority, ...)
            if args.len() < 5 {
                unread.push(format!("the task made at {}:{} has too few arguments to be read", s.name, t[i].line));
                continue;
            }
            let name = args[0].join("");
            out.push(Task { name, at: format!("{}:{}", s.name, t[i].line), stack: args[2].clone(), priority: args[4].clone() });
        }
        for x in &s.lexed.dirs {
            if x.toks.first().is_some_and(|t| t.text == "define") && x.toks.iter().any(|t| t.text.starts_with("xTaskCreate")) {
                unread.push(format!("a macro at {}:{} makes tasks, and its uses are not read", s.name, x.line));
            }
        }
    }
    (out, unread)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &[], &["json"], USAGE)?;
    let Some(config) = o.pos.first() else { return Err(format!("the FreeRTOSConfig.h is needed\n\n{USAGE}")) };
    let header = c_code::read(std::slice::from_ref(config))?;
    let Some(h) = header.files.first() else { return Err(header.problems.join("; ")) };
    let mut d: Defines = BTreeMap::new();
    let mut lines: Vec<Line> = header.problems.iter().map(|p| Line::open("File", p.clone())).collect();
    // Only a setting that is defined the same on every build counts: one under #if, taken back by #undef or written twice
    // differently is Not checked. The include guard around the file is no condition.
    let dirs = &h.lexed.dirs;
    let word = |i: usize, k: usize| dirs.get(i).and_then(|x| x.toks.get(k)).map_or("", |t| t.text.as_str());
    let guard = word(0, 0) == "ifndef" && word(1, 0) == "define" && word(0, 1) == word(1, 1);
    let (mut depth, mut twice, mut other_file, mut asserted) = (0usize, BTreeSet::<String>::new(), false, false);
    for (i, x) in dirs.iter().enumerate() {
        let name = word(i, 1).to_string();
        let inside = depth > usize::from(guard);
        match word(i, 0) {
            "if" | "ifdef" | "ifndef" => depth += 1,
            "endif" => depth = depth.saturating_sub(1),
            "include" => other_file |= x.toks.get(1).is_some_and(|t| t.kind == K::Str),
            "undef" => {
                twice.insert(name);
            }
            "define" if inside => {
                twice.insert(name);
            }
            "define" => {
                asserted |= name == "configASSERT";
                let body: Vec<String> = x.toks.iter().skip(2).map(|t| t.text.clone()).collect();
                if d.insert(name.clone(), body.clone()).is_some_and(|old| old != body) {
                    twice.insert(name);
                }
            }
            _ => {}
        }
    }
    for n in &twice {
        d.remove(n);
    }
    if !d.keys().chain(&twice).any(|k| k.starts_with("config")) {
        return Err(format!("{config} defines no config... setting: it is not a FreeRTOSConfig.h"));
    }
    let src = if o.pos.len() > 1 { Some(c_code::read(&o.pos[1..])?) } else { None };
    let set = |n: &str| -> Result<Option<i64>, String> {
        if twice.contains(n) {
            return Err(format!("{n} is under #if, taken back by #undef or defined twice: which value is built is not known"));
        }
        if other_file && !d.contains_key(n) {
            return Err(format!("{n} is not in this header, which includes another that was not read"));
        }
        match d.get(n) {
            None => Ok(None),
            Some(b) => value(b, &d, 0).map(Some).ok_or_else(|| format!("{n} is {}: not a number that can be worked out here", b.join(" "))),
        }
    };
    let mut check = |what: &str, name: &str, ok: &dyn Fn(Option<i64>) -> bool, why: &str| match set(name) {
        Err(e) => lines.push(Line::open(what, e)),
        Ok(v) => {
            let found = v.map_or_else(|| format!("{name} is not defined"), |v| format!("{name} = {v}"));
            let good = ok(v);
            lines.push(Line::new(verdict(what, None, found, None, None, "", answer(good)), if good { "" } else { why }));
        }
    };
    check("Stack overflow is checked", "configCHECK_FOR_STACK_OVERFLOW", &|v| matches!(v, Some(1 | 2)), "set it to 1 or 2 and write vApplicationStackOverflowHook");
    let what = "configASSERT is defined";
    lines.push(if twice.contains("configASSERT") || !asserted && other_file {
        Line::open(what, "it is under #if, taken back by #undef, or may be in an included file: whether it is built is not known")
    } else {
        let empty = asserted && d.get("configASSERT").is_some_and(|b| !looks(b));
        let (found, why) = if !asserted {
            ("not defined", "without it a wrong interrupt priority or a bad call goes on silently")
        } else if empty {
            ("defined, and it checks nothing", "its body is empty or does not use what it is given")
        } else {
            ("defined", "")
        };
        Line::new(verdict(what, None, found.into(), None, None, "", answer(asserted && !empty)), why)
    });
    let what = "Highest interrupt priority that may call FreeRTOS is not 0";
    let name = if d.contains_key("configMAX_SYSCALL_INTERRUPT_PRIORITY") || twice.contains("configMAX_SYSCALL_INTERRUPT_PRIORITY") { "configMAX_SYSCALL_INTERRUPT_PRIORITY" } else { "configMAX_API_CALL_INTERRUPT_PRIORITY" };
    match set(name) {
        Ok(Some(v)) => lines.push(Line::new(verdict(what, None, format!("{name} = {v}"), None, None, "", answer(v != 0)), if v == 0 { "a Cortex-M priority of 0 cannot be masked by the kernel" } else { "" })),
        Ok(None) => lines.push(Line::open(what, "neither setting is defined; it is needed on Cortex-M3 and up")),
        Err(e) => lines.push(Line::open(what, e)),
    }
    let max = set("configMAX_PRIORITIES");
    let min_stack = set("configMINIMAL_STACK_SIZE");
    let mut facts = vec![];
    for n in ["configTICK_RATE_HZ", "configMAX_PRIORITIES", "configMINIMAL_STACK_SIZE", "configUSE_PREEMPTION", "configUSE_TIME_SLICING", "configTOTAL_HEAP_SIZE"] {
        match set(n) {
            Ok(Some(v)) => facts.push((n.to_string(), v.to_string())),
            Ok(None) => facts.push((n.to_string(), "not defined".into())),
            Err(e) => facts.push((n.to_string(), e)),
        }
    }
    match &src {
        None => lines.push(Line::open("Task priorities", "no source files were given")),
        Some(src) => {
            lines.extend(src.problems.iter().map(|p| Line::open("File", p.clone())));
            let mutex = src.files.iter().any(|s| s.lexed.toks.iter().any(|t| t.text.starts_with("xSemaphoreCreate") && t.text.contains("Mutex")));
            if mutex {
                let what = "Mutexes are on, since the sources create one";
                match set("configUSE_MUTEXES") {
                    Ok(v) => lines.push(Line::new(verdict(what, None, format!("configUSE_MUTEXES = {}", v.unwrap_or(0)), None, None, "", answer(v == Some(1))), "")),
                    Err(e) => lines.push(Line::open(what, e)),
                }
            }
            let (all, unread) = tasks(src);
            lines.extend(unread.into_iter().map(|w| Line::open("A task", w)));
            if all.is_empty() {
                lines.push(Line::open("Task priorities", "no xTaskCreate call was found in the sources"));
            }
            let mut order: Vec<(Option<i64>, String)> = vec![];
            for t in &all {
                let p = value(&t.priority, &d, 0);
                let s = value(&t.stack, &d, 0);
                order.push((p, t.name.clone()));
                let what = format!("Priority of task {} ({})", t.name, t.at);
                lines.push(match (p, &max) {
                    (Some(p), Ok(Some(m))) => {
                        let why = if p >= *m { "at or above configMAX_PRIORITIES: FreeRTOS lowers it to the highest" } else if p <= 0 { "the idle priority: it shares time with the idle task" } else { "" };
                        Line::new(verdict(&what, Some(p as f64), format!("{p} of 0 to {}", m - 1), None, Some((*m - 1) as f64), "", answer(why.is_empty())), why)
                    }
                    (None, _) => Line::open(&what, format!("the priority is {}: not a number that can be worked out here", t.priority.join(" "))),
                    _ => Line::open(&what, "configMAX_PRIORITIES is not known"),
                });
                let what = format!("Stack of task {} ({})", t.name, t.at);
                lines.push(match (s, &min_stack) {
                    (Some(s), Ok(Some(m))) => Line::new(verdict(&what, Some(s as f64), format!("{s} words, minimum {m}"), Some(*m as f64), None, "words", answer(s >= *m)), if s >= *m { "" } else { "below configMINIMAL_STACK_SIZE" }),
                    (None, _) => Line::open(&what, format!("the depth is {}: not a number that can be worked out here", t.stack.join(" "))),
                    _ => Line::open(&what, "configMINIMAL_STACK_SIZE is not known"),
                });
            }
            order.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            if !order.is_empty() {
                facts.push(("Tasks, highest priority first".into(), order.iter().map(|(p, n)| format!("{n} {}", p.map_or_else(|| "?".into(), |p| p.to_string()))).collect::<Vec<_>>().join(", ")));
            }
        }
    }
    let out = Out {
        title: "RTOS settings and priorities".into(),
        head: vec![],
        facts,
        lines,
        notes: vec!["Only the header given is read: a value set on the compiler line or in another header is not seen. Deadlines are checked by kernel-cli tasks.".into()],
        differs: false,
    };
    Ok(field::finish_with(&out, o.flag("json"), vec![]))
}

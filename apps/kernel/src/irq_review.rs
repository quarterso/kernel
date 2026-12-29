//! Interrupt priorities, the stack that exceptions cost and the privilege setup of Cortex-M code (row 75):
//! `kernel-cli irq-review FILE-OR-FOLDER ... [--max-syscall N] [--prio-bits N] [--fpu yes|no] [--json]`.
//!
//! Priorities are read from `HAL_NVIC_SetPriority` and `NVIC_SetPriority` with a number or a `#define` of one. A lower
//! number is more urgent. An interrupt whose handler reaches a FreeRTOS `...FromISR` call must have a number at or above
//! `configLIBRARY_MAX_SYSCALL_INTERRUPT_PRIORITY`. A number must fit in the priority bits of the chip, and FreeRTOS wants
//! `NVIC_PRIORITYGROUP_4`. The frame the core pushes for one exception is 32 bytes, or 104 with the FPU registers, plus
//! up to 4 for alignment (ARMv7-M). Privilege is what `__set_CONTROL` and the MPU calls in the files show.

use std::collections::{BTreeMap, BTreeSet};

use quarter_report::Answer;

use crate::c_code::{self, Sources};
use crate::complexity::{K, Tok};
use crate::field::{self, Line, Out, verdict};

pub const USAGE: &str = "kernel-cli irq-review FILE-OR-FOLDER ... [--max-syscall N] [--prio-bits N] [--fpu yes|no] [--json]\n\n  --max-syscall  configLIBRARY_MAX_SYSCALL_INTERRUPT_PRIORITY, when no file given defines it\n  --prio-bits    priority bits of the chip (__NVIC_PRIO_BITS), when no file given defines it\n  --fpu          whether the firmware is built to use the FPU\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn whole(s: &str) -> Option<u32> {
    let t = s.trim_end_matches(['u', 'U', 'l', 'L']);
    match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => t.parse().ok(),
    }
}

/// `#define NAME body` of every file. A name defined twice in two ways has no value.
fn defines(src: &Sources) -> BTreeMap<String, Option<Vec<String>>> {
    let mut out: BTreeMap<String, Option<Vec<String>>> = BTreeMap::new();
    for s in &src.files {
        for (name, _, body) in c_code::defines(s) {
            let e = out.entry(name).or_insert_with(|| Some(body.clone()));
            if e.as_ref() != Some(&body) {
                *e = None;
            }
        }
    }
    out
}

/// The number that these words stand for, when they are a number or a name of one, with brackets around it at most.
fn value(words: &[String], defs: &BTreeMap<String, Option<Vec<String>>>, depth: u8) -> Option<u32> {
    let mut w = words;
    while w.len() >= 2 && w[0] == "(" && w[w.len() - 1] == ")" {
        w = &w[1..w.len() - 1];
    }
    let [one] = w else { return None };
    if let Some(n) = whole(one) {
        return Some(n);
    }
    if depth >= 8 {
        return None;
    }
    value(defs.get(one)?.as_ref()?, defs, depth + 1)
}

/// The arguments of the call whose name is at `i`.
pub(crate) fn arguments(t: &[Tok], i: usize) -> Vec<Vec<String>> {
    let (mut out, mut depth) = (vec![vec![]], 0i32);
    for x in t.iter().skip(i + 1) {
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
                out.push(vec![]);
                continue;
            }
            _ => {}
        }
        if let Some(last) = out.last_mut() {
            last.push(x.text.clone());
        }
    }
    out
}

struct Set {
    irq: String,
    /// None when the number is not one that is read.
    priority: Option<u32>,
    at: String,
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["max-syscall", "prio-bits", "fpu"], &["json"], USAGE)?;
    if o.pos.is_empty() {
        return Err(format!("a file or a folder is needed\n\n{USAGE}"));
    }
    let given = |name: &str| -> Result<Option<u32>, String> { o.one(name)?.map(|v| whole(v).ok_or_else(|| format!("--{name}: \"{v}\" is not a whole number"))).transpose() };
    let (given_max, given_bits) = (given("max-syscall")?, given("prio-bits")?);
    let fpu = match o.one("fpu")? {
        None => None,
        Some("yes") => Some(true),
        Some("no") => Some(false),
        Some(v) => return Err(format!("--fpu: \"{v}\" is not yes or no")),
    };
    let src = c_code::read(&o.pos)?;
    let defs = defines(&src);
    let named = |n: &str| defs.get(n).and_then(Option::as_ref).and_then(|b| value(b, &defs, 0));
    let max_syscall = given_max.or_else(|| named("configLIBRARY_MAX_SYSCALL_INTERRUPT_PRIORITY"));
    let bits = given_bits.or_else(|| named("__NVIC_PRIO_BITS")).or_else(|| named("configPRIO_BITS"));
    if bits.is_some_and(|b| b == 0 || b > 8) {
        return Err("the priority bits of a chip are 1 to 8".into());
    }

    // Every call of every function, the settings, and what drops privilege or turns the MPU on.
    let mut calls: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let (mut sets, mut groupings, mut privilege) = (vec![], vec![], vec![]);
    for s in &src.files {
        let t = &s.lexed.toks;
        for f in &s.parsed.funcs {
            let of = calls.entry(f.name.clone()).or_default();
            for i in f.lo..f.hi {
                if t[i].kind != K::Ident || t.get(i + 1).is_none_or(|n| n.text != "(") {
                    continue;
                }
                let name = t[i].text.as_str();
                of.insert(name.to_string());
                let at = format!("{}:{}", s.name, t[i].line);
                match name {
                    "HAL_NVIC_SetPriority" | "NVIC_SetPriority" => {
                        let a = arguments(t, i);
                        let irq = a.first().map_or_else(String::new, |w| w.join(""));
                        let priority = a.get(1).and_then(|w| value(w, &defs, 0));
                        sets.push(Set { irq, priority, at });
                    }
                    "HAL_NVIC_SetPriorityGrouping" => groupings.push((arguments(t, i).first().map_or_else(String::new, |w| w.join("")), at)),
                    "__set_CONTROL" | "HAL_MPU_Enable" | "ARM_MPU_Enable" => privilege.push(format!("{name} at {at}")),
                    _ => {}
                }
            }
        }
    }

    let mut lines: Vec<Line> = src.problems.iter().map(|p| Line::open("File", p.clone())).collect();
    let pass = |what: String, found: String| Line::new(verdict(&what, None, found, None, None, "", Answer::Held), "");
    let fail = |what: String, found: String| Line::new(verdict(&what, None, found, None, None, "", Answer::Crossed), "");

    let rtos = calls.values().flatten().any(|c| c.ends_with("FromISR") || c.starts_with("xTaskCreate") || c == "vTaskStartScheduler");
    for (group, at) in &groupings {
        if rtos {
            let what = format!("Priority grouping at {at}");
            lines.push(match group.as_str() {
                "NVIC_PRIORITYGROUP_4" => pass(what, "NVIC_PRIORITYGROUP_4".into()),
                g => fail(what, format!("{g}: FreeRTOS wants all priority bits for preemption, NVIC_PRIORITYGROUP_4")),
            });
        }
    }
    for s in &sets {
        let what = format!("Priority of {} at {}", s.irq, s.at);
        match (s.priority, bits) {
            (None, _) => lines.push(Line::open(&what, "the number is not a plain number or a #define of one")),
            (Some(p), Some(b)) if p >= 1 << b => lines.push(fail(what, format!("{p} does not fit in {b} priority bits and is cut off"))),
            (Some(p), Some(b)) => lines.push(pass(what, format!("{p} fits in {b} priority bits"))),
            (Some(p), None) => lines.push(Line::open(&what, format!("{p}, and the priority bits of the chip are not known: give --prio-bits"))),
        }
    }

    // Priority 0 cannot be masked through BASEPRI, so with this limit no interrupt is safe, whatever its number is.
    if max_syscall == Some(0) {
        lines.push(fail("Limit for interrupts that call FreeRTOS".into(), "0, which FreeRTOS does not allow: BASEPRI of 0 masks nothing".into()));
    }
    // The interrupts whose handlers reach a FreeRTOS call.
    let mut reached: BTreeSet<&str> = BTreeSet::new();
    for handler in calls.keys().filter(|n| n.ends_with("_IRQHandler") || n.ends_with("_Handler")) {
        let (mut queue, mut seen, mut from_isr) = (vec![handler.as_str()], BTreeSet::new(), None);
        while let Some(f) = queue.pop() {
            if !seen.insert(f) {
                continue;
            }
            for c in calls.get(f).into_iter().flatten() {
                if c.ends_with("FromISR") {
                    from_isr = Some(c.as_str());
                    reached.insert(f);
                }
                queue.push(c.as_str());
            }
        }
        let Some(api) = from_isr else { continue };
        let stem = handler.strip_suffix("_IRQHandler").or_else(|| handler.strip_suffix("_Handler")).unwrap_or(handler);
        let irq = format!("{stem}_IRQn");
        let mine: Vec<&Set> = sets.iter().filter(|s| s.irq == irq).collect();
        let what = format!("{handler} calls {api}");
        let Some(max) = max_syscall else {
            lines.push(Line::open(&what, "configLIBRARY_MAX_SYSCALL_INTERRUPT_PRIORITY is not known: give --max-syscall"));
            continue;
        };
        if max == 0 {
            lines.push(Line::open(&what, "the limit is 0, so there is nothing to hold its priority against"));
            continue;
        }
        // A number that does not fit the priority bits is cut to its low bits on its way into the chip.
        let cut = |p: u32| bits.map_or(p, |b| p % (1 << b));
        let over = |p: u32| bits.is_some_and(|b| p >= 1 << b);
        lines.push(match mine.iter().find(|s| s.priority.is_some_and(|p| cut(p) < max)) {
            Some(s) => {
                let p = s.priority.unwrap_or(0);
                let to = if over(p) { format!(", cut to {},", cut(p)) } else { String::new() };
                fail(what, format!("its priority {p} set at {}{to} is more urgent than the limit {max}: the call corrupts the kernel", s.at))
            }
            None if mine.is_empty() => Line::open(&what, format!("no priority is set for {irq} in the files given. The value after reset is 0, above the limit {max}")),
            None if mine.iter().any(|s| s.priority.is_none()) => Line::open(&what, format!("one priority of {irq} is not read")),
            None if bits.is_none() => Line::open(&what, "the priority bits of the chip are not known, so a number may be cut: give --prio-bits"),
            None if mine.iter().any(|s| s.priority.is_some_and(over)) => Line::open(&what, format!("one priority of {irq} does not fit the priority bits")),
            None => pass(what, format!("{irq} is at or below the urgency of the limit {max}")),
        });
    }
    for (f, of) in &calls {
        if !reached.contains(f.as_str()) && of.iter().any(|c| c.ends_with("FromISR")) {
            lines.push(Line::open(&format!("{f} calls a FromISR function"), "which interrupt runs it is not followed (a callback of a library, or a pointer)"));
        }
    }
    if sets.is_empty() && lines.is_empty() {
        lines.push(Line::open("Interrupt priorities", "no HAL_NVIC_SetPriority or NVIC_SetPriority call was found"));
    }
    if lines.is_empty() {
        lines.push(Line::open("Interrupt priorities", "nothing here could be judged"));
    }

    let levels: BTreeSet<u32> = sets.iter().filter_map(|s| s.priority).collect();
    let unread = sets.iter().any(|s| s.priority.is_none());
    let n = levels.len();
    let frame = fpu.map(|f| if f { 104 } else { 32 });
    let stack = match frame {
        None => "not worked out: give --fpu yes or --fpu no".to_string(),
        Some(_) if n == 0 => "not worked out: no priority was read".to_string(),
        Some(b) => format!("{} bytes for {n} nested exceptions ({b} each, plus up to 4 each for alignment){}. Interrupts left at their reset priority, and what the handlers use themselves, are not in it", n * (b + 4), if unread { ", with priorities left out that are not read" } else { "" }),
    };
    let facts = vec![
        ("Priority levels set".to_string(), levels.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")),
        ("Frames pushed when each level preempts the next".to_string(), stack),
        ("Privilege".to_string(), if privilege.is_empty() { "no __set_CONTROL or MPU call in the files given: by these files all code runs privileged".to_string() } else { privilege.join("; ") }),
    ];
    let out = Out {
        title: "Interrupt priorities, exception stack and privilege".into(),
        head: vec![],
        facts,
        lines,
        notes: vec!["Read from the text: a priority set in a register or by a library not given is not seen, and #if branches are all read.".into()],
        differs: false,
    };
    Ok(field::finish_with(&out, o.flag("json"), vec![]))
}

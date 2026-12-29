//! Sleep and wake setup in code (row 88): `kernel-cli sleep-check FILE-OR-FOLDER ... [--json]`.
//!
//! Every call that puts the chip to sleep is found, and what has to stand around it is looked for:
//! - ESP-IDF `esp_deep_sleep_start`, `esp_light_sleep_start`: a wake source (`esp_sleep_enable_..._wakeup`) before it.
//! - STM32 HAL STOP modes: the clocks are set again after it (`SystemClock_Config`, `HAL_RCC_OscConfig`,
//!   `HAL_RCC_ClockConfig`), since the chip wakes on its internal oscillator.
//! - STM32 HAL SLEEP mode: `HAL_SuspendTick` before and `HAL_ResumeTick` after, or the 1 ms tick wakes the core.
//! - STM32 HAL STANDBY and SHUTDOWN: a wake-up pin, an RTC wake-up timer or an alarm.
//! - AVR `sleep_cpu`, `sleep_mode`: interrupts are on (`sei` after the last `cli`).
//! - `__WFI`, `__WFE`: which interrupt wakes the core is not followed, so it is Not checked.
//!
//! PASS needs the call in the same function, in the same or an enclosing block, with no condition on it. FAIL is a call
//! that none of the files given makes at all. Everything between is Not checked.

use quarter_report::Answer;

use crate::c_code::{self, Source, Sources};
use crate::complexity::K;
use crate::field::{self, Line, Out, verdict};

pub const USAGE: &str = "kernel-cli sleep-check FILE-OR-FOLDER ... [--json]\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// A call inside a function body.
struct Call {
    name: String,
    file: usize,
    func: usize,
    tok: usize,
    line: usize,
}

fn calls(src: &Sources) -> Vec<Call> {
    let mut out = vec![];
    for (file, s) in src.files.iter().enumerate() {
        let t = &s.lexed.toks;
        for (func, f) in s.parsed.funcs.iter().enumerate() {
            for i in f.lo..f.hi {
                if t[i].kind == K::Ident && t.get(i + 1).is_some_and(|n| n.text == "(") {
                    out.push(Call { name: t[i].text.clone(), file, func, tok: i, line: t[i].line });
                }
            }
        }
    }
    out
}

/// The open braces around a token, outermost first.
fn blocks(s: &Source, lo: usize, at: usize) -> Vec<usize> {
    let mut open = vec![];
    for i in lo..at {
        match s.lexed.toks[i].text.as_str() {
            "{" => open.push(i),
            "}" => {
                open.pop();
            }
            _ => {}
        }
    }
    open
}

/// The `#if` regions of a file, as ranges of token numbers.
pub(crate) fn regions(s: &Source) -> Vec<(usize, usize)> {
    let (mut open, mut out) = (vec![], vec![]);
    for d in &s.lexed.dirs {
        match d.toks.first().map(|t| t.text.as_str()) {
            Some("if" | "ifdef" | "ifndef") => open.push(d.after),
            // The branches of one #if are different builds: each ends where the next begins.
            Some("else" | "elif") => {
                if let Some(from) = open.pop() {
                    out.push((from, d.after));
                    open.push(d.after);
                }
            }
            Some("endif") => {
                if let Some(from) = open.pop() {
                    out.push((from, d.after));
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether `other` runs on every way that reaches (or goes on from) the call at `sleep`, as far as the text shows.
fn always(src: &Sources, sleep: &Call, other: &Call) -> bool {
    if sleep.file != other.file || sleep.func != other.func {
        return false;
    }
    let s = &src.files[sleep.file];
    let t = &s.lexed.toks;
    let lo = s.parsed.funcs[sleep.func].lo;
    if !blocks(s, lo, sleep.tok).starts_with(&blocks(s, lo, other.tok)) {
        return false;
    }
    // Its own statement has no condition: `if (x) call();` has one.
    let mut from = other.tok;
    while from > lo && !matches!(t[from - 1].text.as_str(), ";" | "{" | "}") {
        from -= 1;
    }
    let statement = &t[from..other.tok];
    if statement.iter().any(|x| matches!(x.text.as_str(), "if" | "else" | "while" | "for" | "switch" | "case" | "?" | "&&" | "||")) {
        return false;
    }
    if statement.iter().filter(|x| x.text == ")").count() > statement.iter().filter(|x| x.text == "(").count() {
        return false;
    }
    if regions(s).iter().any(|(a, b)| (*a..*b).contains(&other.tok) && !(*a..*b).contains(&sleep.tok)) {
        return false;
    }
    // Nothing leaves between the sleep and what has to follow it.
    other.tok < sleep.tok || !t[sleep.tok..other.tok].iter().any(|x| matches!(x.text.as_str(), "return" | "goto" | "break" | "continue"))
}

enum Found<'a> {
    Sure(&'a Call),
    Somewhere(&'a Call),
    Nowhere,
}

fn find<'a>(src: &Sources, all: &'a [Call], sleep: &Call, before: bool, is: &dyn Fn(&str) -> bool) -> Found<'a> {
    let side = |c: &Call| if before { c.tok < sleep.tok } else { c.tok > sleep.tok };
    let mut any = all.iter().filter(|c| is(&c.name));
    if let Some(c) = any.clone().find(|c| side(c) && always(src, sleep, c)) {
        return Found::Sure(c);
    }
    any.next().map_or(Found::Nowhere, Found::Somewhere)
}

/// One need of a sleep call: PASS when surely met, FAIL when no file meets it, else Not checked.
#[allow(clippy::too_many_arguments)]
fn need(src: &Sources, all: &[Call], sleep: &Call, what: &str, before: bool, is: &dyn Fn(&str) -> bool, has: &str, lacks: &str) -> Line {
    let side = if before { "before" } else { "after" };
    match find(src, all, sleep, before, is) {
        Found::Sure(c) => Line::new(verdict(what, None, format!("{has} {side} it: {} (line {})", c.name, c.line), None, None, "", Answer::Held), ""),
        Found::Somewhere(c) => Line::open(what, format!("{} is called in {}:{}, and whether it runs {side} this sleep is not followed", c.name, src.files[c.file].name, c.line)),
        Found::Nowhere => Line::new(verdict(what, None, lacks.to_string(), None, None, "", Answer::Crossed), ""),
    }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &[], &["json"], USAGE)?;
    if o.pos.is_empty() {
        return Err(format!("a file or a folder is needed\n\n{USAGE}"));
    }
    let src = c_code::read(&o.pos)?;
    let all = calls(&src);
    let mut lines: Vec<Line> = src.problems.iter().map(|p| Line::open("File", p.clone())).collect();
    let mut sleeps = 0usize;
    for c in &all {
        let n = c.name.as_str();
        let what = |w: &str| format!("{w}, {n} in {}:{}", src.files[c.file].name, c.line);
        if matches!(n, "esp_deep_sleep_start" | "esp_light_sleep_start" | "esp_deep_sleep_try_to_start") {
            let wake = |x: &str| (x.starts_with("esp_sleep_enable_") || x.starts_with("esp_deep_sleep_enable_")) && x.contains("wakeup");
            let mut line = need(&src, &all, c, &what("Wake source"), true, &wake, "set", "no wake source is set in the files given: only reset ends this sleep");
            // One that is taken away again, and not surely set after that, is no wake source.
            let off = all.iter().filter(|x| x.file == c.file && x.func == c.func && x.tok < c.tok && x.name == "esp_sleep_disable_wakeup_source").next_back();
            if let Some(o) = off.filter(|o| line.v.answer == Answer::Held && !all.iter().any(|x| wake(&x.name) && x.tok > o.tok && x.tok < c.tok && always(&src, c, x))) {
                line = Line::open(&what("Wake source"), format!("esp_sleep_disable_wakeup_source at line {} may take it away again", o.line));
            }
            lines.push(line);
        } else if n.starts_with("HAL_PWR") && n.contains("EnterSTOP") {
            let clocks = |x: &str| matches!(x, "SystemClock_Config" | "HAL_RCC_OscConfig" | "HAL_RCC_ClockConfig");
            lines.push(need(&src, &all, c, &what("Clocks after waking"), false, &clocks, "set again", "the clocks are not set again: the chip goes on with its internal oscillator"));
        } else if n.starts_with("HAL_PWR") && n.contains("EnterSLEEP") {
            lines.push(need(&src, &all, c, &what("Tick stopped"), true, &|x| x == "HAL_SuspendTick", "stopped", "HAL_SuspendTick is not called: the 1 ms tick wakes the core"));
            lines.push(need(&src, &all, c, &what("Tick started again"), false, &|x| x == "HAL_ResumeTick", "started", "HAL_ResumeTick is not called: time stands still after a sleep with the tick off"));
        } else if n.starts_with("HAL_PWR") && (n.contains("EnterSTANDBY") || n.contains("EnterSHUTDOWN")) {
            let wake = |x: &str| matches!(x, "HAL_PWR_EnableWakeUpPin" | "HAL_RTCEx_SetWakeUpTimer_IT" | "HAL_RTC_SetAlarm_IT");
            lines.push(need(&src, &all, c, &what("Wake source"), true, &wake, "set", "no wake-up pin, RTC timer or alarm is set in the files given: only reset or a watchdog ends this sleep"));
        } else if matches!(n, "sleep_cpu" | "sleep_mode") {
            let what = what("Interrupts on");
            let last = all.iter().filter(|x| x.file == c.file && x.func == c.func && x.tok < c.tok && matches!(x.name.as_str(), "cli" | "sei")).next_back();
            lines.push(match last {
                Some(x) if always(&src, c, x) && x.name == "sei" => Line::new(verdict(&what, None, format!("sei before it (line {})", x.line), None, None, "", Answer::Held), ""),
                Some(x) if always(&src, c, x) => Line::new(verdict(&what, None, format!("cli at line {} and no sei after it: nothing wakes the chip", x.line), None, None, "", Answer::Crossed), ""),
                _ => Line::open(&what, "whether interrupts are on here is not followed"),
            });
        } else if matches!(n, "__WFI" | "__WFE") {
            lines.push(Line::open(&what("Wake source"), "which interrupt or event wakes the core is not followed"));
        } else {
            continue;
        }
        sleeps += 1;
    }
    if sleeps == 0 {
        lines.push(Line::open("Sleep", "no call that puts the chip to sleep was found"));
    }
    let out = Out {
        title: "Sleep and wake setup".into(),
        head: vec![],
        facts: vec![("Files".to_string(), src.files.len().to_string()), ("Sleep calls".to_string(), sleeps.to_string())],
        lines,
        notes: vec!["Read from the text: a call through a pointer or a macro is not seen, and what a called function does is not followed. Pin, RTC and interrupt settings in registers are not judged.".into()],
        differs: false,
    };
    Ok(field::finish_with(&out, o.flag("json"), vec![]))
}

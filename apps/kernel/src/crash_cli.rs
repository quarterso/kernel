//! `kernel-cli crash DUMP --elf FW.elf [--ram FILE@ADDRESS ...] [--flash FILE@ADDRESS ...] [--show VAR ...] [--tasks] [--to PAGE.html] [--json]`: from
//! the dump of a board that is not here to the page that is handed on. The reading is that of the crash page of the window (`crash::look`), and the page is the same one.
//!
//! A dump is what `crash::read` knows: registers with or without a stack, as text, or a core dump of Zephyr, in a log, as
//! bytes, or in its flash partition, or a dump of CrashCatcher. The RAM can be beside it (`crash::picture`). It passes only when the build is proven and the fault, its place and the calls are known.
//! The build is proven by the build ID in the dump, or by the program memory of the chip (`crash::flash`).
//! With an ELF of another build no function is named, and it FAILS.

use std::io::Write;
use std::path::Path;

use quarter_report::{Answer, Part, sha256};
use serde_json::{Value, json};

use crate::crash::bits::{Arch, Pc, Status};
use crate::crash::calls::Calls;
use crate::crash::coredump::{AT_FRAME, NO_STATUS, OVERFLOW, denied};
use crate::crash::flash;
use crate::crash::picture::{self, Picture};
use crate::crash::program::Program;
use crate::crash::read::{Crash, Reg, read, text_of};
use crate::crash::vars::{self, Item};
use crate::crash::{Answer as Found, Build, dumps, look, say};
use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli crash DUMP --elf FW.elf [--ram FILE@ADDRESS ...] [--flash FILE@ADDRESS ...] [--show VAR ...] [--tasks] [--to PAGE.html] [--json]\n\n  DUMP   the registers of a hard fault as text, with the stack when there is one, or a core dump of Zephyr: its log, its bytes, its flash partition, or a dump of CrashCatcher\n  --elf  the program that ran on the board, with its debug information\n  --show a variable that you want to see besides the arguments and locals of the call stack: x, x.y, x->y, x[2] or *x. One that is not in the dump is Not checked\n  --ram  memory that was read out as plain bytes, with its address: ram.bin@0x20000000. DUMP is then the registers as a debugger prints them, with xPSR, msp and psp. The fault registers are those of DUMP, or a file at 0xe000ed28\n  --flash  the program memory of the chip, read out as plain bytes: flash.bin@0x08000000. It proves the build when the dump has no build ID. Each byte of the program is compared with the ELF\n  --tasks  every task of Zephyr or FreeRTOS has to be found. They are shown without it too, when the dump holds them\n  --to   write the page to hand on. A file that is there already is not written over\n\nExit 0 the build is proven and the fault, its place and the whole call stack are known, 3 the ELF is another build, 5 not all is known, 2 bad input or no crash in the file.\nA dump of an ESP32: kernel-cli esp-panic and kernel-cli crash-blobs.";

/// The longest dump that is read.
const MOST: u64 = 64 << 20;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn many(n: usize) -> String {
    if n == 1 { "1 function".into() } else { format!("{n} functions") }
}

/// What was found by an ELF passes only when that ELF is the build that crashed. Else it is said, and stays open.
fn by_the_elf(a: &Found, what: &str, found: String) -> Line {
    match a.build {
        Build::Same => Line::new(verdict(what, None, found, None, None, "", Answer::Held), ""),
        Build::Doubtful => Line::open(what, format!("by this ELF: {found}. But something in the crash does not fit this ELF")),
        _ => Line::open(what, format!("by this ELF: {found}. But nothing proves that it is the build that crashed")),
    }
}

/// What has to be known for a pass, each with what was found.
fn checks(c: &Crash, a: &Found) -> Vec<Line> {
    let mut out = vec![];
    let build = "The ELF is the build that crashed";
    out.push(match a.build {
        Build::Same => Line::new(verdict(build, None, a.build_text.trim_end_matches('.').into(), None, None, "", answer(true)), ""),
        Build::Other => Line::new(verdict(build, None, a.build_text.trim_end_matches('.').into(), None, None, "", answer(false)), ""),
        Build::Doubtful => Line::open(build, format!("something in the crash does not fit it. {}", a.signs.join(" "))),
        Build::Unproven => Line::open(build, a.build_text.clone()),
        Build::NoElf => Line::open(build, "no ELF was given"),
    });
    let kind = "The kind of fault";
    let kinds: Vec<&str> = a.bits.iter().filter(|b| b.pc != Pc::Flag).map(|b| b.name).collect();
    let over = c.reason == Some(OVERFLOW);
    let sticky = a.bits.iter().filter(|b| b.pc != Pc::Flag && b.of != Status::Hfsr).count();
    out.push(if c.twice.contains(&Reg::Cfsr) || c.twice.contains(&Reg::Hfsr) {
        Line::open(kind, "the text has more than one value for a fault status register")
    } else if let Some(why) = a.stopped.filter(|_| over) {
        // Zephyr found it itself, whatever other bits are set.
        let bits = if kinds.is_empty() { String::new() } else { format!(". Fault bits: {}", kinds.join(", ")) };
        Line::new(verdict(kind, None, format!("{why}{bits}"), None, None, "", Answer::Held), "")
    } else if let Some(why) = denied(c).filter(|_| a.arch.is_none_or(Arch::tells)) {
        Line::open(kind, why)
    } else if sticky > 1 {
        Line::open(kind, format!("{} are set. Such bits stay set until the software clears them, so some may be from an earlier fault", kinds.join(", ")))
    } else if !kinds.is_empty() {
        Line::new(verdict(kind, None, kinds.join(", "), None, None, "", Answer::Held), "")
    } else if let Some(why) = a.stopped {
        Line::new(verdict(kind, None, why.into(), None, None, "", Answer::Held), "")
    } else if let Some(x) = a.arch.filter(|x: &Arch| !x.tells()) {
        Line::new(verdict(kind, None, format!("a hard fault. A {} does not report more", x.name()), None, None, "", Answer::Held), "")
    } else {
        Line::open(kind, "no fault bit is known. The dump gives no fault status register that shows one")
    });
    let place = "Where the program was";
    let named = a.pc.as_ref().and_then(|p| p.place.as_ref()).map(|p| p.text());
    out.push(match named {
        _ if a.build == Build::Other => Line::open(place, "this ELF is another build"),
        _ if a.live => Line::open(place, "these look like the registers of the fault handler, not those of the crash"),
        _ if c.twice.contains(&Reg::Pc) => Line::open(place, "the text has more than one value for pc"),
        _ if a.bits.iter().any(|b| b.pc == Pc::NoFrame) => Line::open(place, "the fault did not save the registers correctly, so pc may be wrong"),
        _ if a.spoiled.is_some() => Line::open(place, a.spoiled.clone().unwrap_or_default()),
        Some(t) => by_the_elf(a, place, t),
        None if a.pc.is_none() => Line::open(place, "the dump gives no pc"),
        None => Line::open(place, "no function of an ELF is at pc"),
    });
    let stack = "The call stack";
    out.push(if a.calls.whole {
        by_the_elf(a, stack, format!("{} confirmed. {}", many(a.calls.all.len()), a.calls.end.trim_end_matches('.')))
    } else {
        Line::open(stack, a.calls.end.clone())
    });
    out
}

/// A variable that was asked for is a question of its own: without a value it is not answered.
fn wanted(a: &Found) -> Vec<Line> {
    a.shown.iter().map(|i| {
        let what = format!("Variable {}", i.name);
        if i.known() { by_the_elf(a, &what, i.value()) } else { Line::open(&what, i.value()) }
    }).collect()
}

/// Whether every task was found, when somebody asks for it. Without the question a list that breaks off is only shown.
fn all_tasks(a: &Found) -> Line {
    let what = "Every task is found";
    match &a.tasks {
        Some(t) if t.whole => by_the_elf(a, what, format!("{} tasks. {}", t.all.len(), t.end.trim_end_matches('.'))),
        Some(t) => Line::open(what, t.end.clone()),
        None if a.build == Build::Other => Line::open(what, "this ELF is another build"),
        None if a.build == Build::Doubtful => Line::open(what, "something in the crash does not fit this ELF"),
        None => Line::open(what, "the ELF has no task lists of Zephyr or FreeRTOS. A stripped ELF does not have them"),
    }
}

fn stack(a: &Found) -> Vec<String> {
    let calls = a.calls.all.iter().enumerate().flat_map(|(i, s)| {
        let own = say::variables(a.vars.get(i).map_or(&[][..], Vec::as_slice));
        let line = format!("  #{i} {} {}, pc {:#010x}, sp {}", say::how(s), s.place.text(), s.pc, s.sp.map_or("not known".into(), |v| format!("{v:#010x}")));
        std::iter::once(line).chain(own.into_iter().map(|v| format!("       {v}")))
    });
    let mut out: Vec<String> = calls.chain(a.open().into_iter().map(|m| format!("  Possible caller, not confirmed: {} {:#010x} in {}", m.name, m.value, say::in_place(m)))).collect();
    if let Some(t) = &a.tasks {
        out.push(format!("  Tasks of {}. {}", t.system, t.end));
        out.extend(t.all.iter().flat_map(|t| std::iter::once(format!("  Task {}", say::task_line(t))).chain(say::task_calls(t).into_iter().map(|l| format!("       {l}")))));
    }
    out
}

fn as_json(c: &Crash, a: &Found) -> Vec<(&'static str, Value)> {
    let functions = |s: &crate::crash::Spot| say::chain(s).into_iter().map(|(f, l)| json!({"function": f, "line": l})).collect::<Vec<Value>>();
    let hex = |v: u32| format!("{v:#010x}");
    let variables = |all: &[Item]| all.iter().map(|i| json!({"name": i.name, "function": i.function, "type": i.ty, "argument": i.argument, "state": i.state.word(), "value": i.known().then_some(&i.text), "why": (!i.known()).then_some(&i.text)})).collect::<Vec<Value>>();
    let calls = |c: &Calls, vars: &[Vec<Item>]| {
        let all: Vec<Value> = c.all.iter().enumerate().map(|(n, s)| json!({"how": say::how(s), "function": s.place.text(), "pc": hex(s.pc), "sp": s.sp.map(hex), "variables": variables(vars.get(n).map_or(&[][..], Vec::as_slice))})).collect();
        json!({"confirmed": all, "whole": c.whole, "end": c.end})
    };
    let tasks = a.tasks.as_ref().map(|t| {
        let all: Vec<Value> = t.all.iter().map(|t| json!({"name": t.name, "at": hex(t.at), "state": t.state, "priority": t.priority, "running": t.running, "stack": {"start": t.start.map(hex), "end": t.end.map(hex), "pointer": t.sp.map(hex), "used": t.used(), "size": t.size(), "most_used": t.most(), "overflowed": t.overflowed()}, "call_stack": calls(&t.calls, &t.vars)})).collect();
        json!({"system": t.system, "all": all, "whole": t.whole, "end": t.end})
    });
    let regs: serde_json::Map<String, Value> = c.regs.iter().filter(|(r, _)| !c.by_words.contains(r)).map(|(r, v)| (r.name(), json!(hex(*v)))).collect();
    vec![
        ("summary", json!(a.line)),
        ("build", json!(say::build_word(a))),
        ("fault", a.bits.iter().map(|b| json!({"register": b.of.name(), "bit": b.bit, "name": b.name, "meaning": b.plain})).collect()),
        ("addresses", a.addresses.iter().map(|f| json!({"register": f.name, "value": f.value, "valid": f.sure, "meaning": f.text})).collect()),
        ("pc", a.pc.as_ref().map_or(Value::Null, |s| json!({"value": hex(s.value), "functions": functions(s), "meaning": s.means}))),
        ("lr", a.lr.as_ref().map_or(Value::Null, |s| json!({"value": hex(s.value), "functions": functions(s), "meaning": s.means}))),
        ("call_stack", calls(&a.calls, &a.vars)),
        ("tasks", json!(tasks)),
        ("variables", json!(variables(&a.shown))),
        ("possible_callers", a.open().into_iter().map(|m| json!({"at": m.name, "value": hex(m.value), "functions": functions(m)})).collect()),
        ("registers", Value::Object(regs)),
        ("warnings", json!(a.signs.iter().chain(&a.warns).collect::<Vec<_>>())),
        ("not_proven", json!(a.not)),
    ]
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["elf", "to", "show", "ram", "flash"], &["json", "tasks"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let name = field::name_of(path);
    let bytes = quarter_report::read_file(path, MOST).map_err(|e| format!("{path} cannot be read: {e}"))?;
    let text = text_of(&bytes).map_err(|e| format!("{name}: {e}"))?;
    let mut c = read(&text);
    if c.is_empty() {
        let why = c.careful.iter().chain(&c.notes).next().cloned().unwrap_or_else(|| "there are no registers of a crash in it.".into());
        return Err(format!("{name}: {why}"));
    }
    let p = o.one("elf")?.map(|e| Program::open(Path::new(e))).transpose()?;
    if let Some(to) = o.one("to")?.filter(|t| Path::new(t).symlink_metadata().is_ok()) {
        return Err(format!("{to} is there already, and it is not written over"));
    }
    let picture = |word: &str| -> Result<Picture, String> {
        let (file, at) = picture::place(word)?;
        let bytes = quarter_report::read_file(file, MOST).map_err(|e| format!("{file} cannot be read: {e}"))?;
        Ok(Picture { name: field::name_of(file), at, bytes })
    };
    let mut pictures = o.many("ram").into_iter().map(picture).collect::<Result<Vec<_>, _>>()?;
    for word in o.many("flash") {
        let p = p.as_ref().ok_or("--flash is compared with an ELF, so --elf is needed too")?;
        let x = picture(word)?;
        if let Some(why) = picture::not_plain(&x, p) {
            return Err(why);
        }
        if !flash::covers(p, x.at, &x.bytes) {
            let (from, to) = flash::span(p).ok_or_else(|| format!("{} has no program that can be compared: the file is damaged, or its program is too large", p.name))?;
            return Err(format!("{} at {:#010x} holds nothing of the program in {}, which is loaded from {from:#010x} up to {to:#010x}", x.name, x.at, p.name));
        }
        pictures.push(x);
    }
    picture::add(&mut c, &text, &pictures, p.as_ref(), None)?;
    let mut a = look(&c, p.as_ref(), None, &[]);
    vars::show(&c, p.as_ref(), &mut a, &o.many("show").iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let mut report = say::report(&c, &a, p.as_ref(), &text, "");
    let mut lines = checks(&c, &a);
    lines.extend(wanted(&a));
    if o.flag("tasks") {
        lines.push(all_tasks(&a));
    }
    let kind_by_words = c.by_words.contains(&Reg::Cfsr) && a.bits.iter().any(|b| b.pc != Pc::Flag);
    // Said on the page, and not open: nothing is missing for the answer.
    let settled = |n: &str| {
        // sp was worked out from it.
        n.starts_with(AT_FRAME) && a.calls.all.first().is_some_and(|s| s.sp.is_some())
            // This processor has no fault status registers.
            || n.starts_with(NO_STATUS) && a.arch.is_some_and(|x| !x.tells())
            // The log itself names the fault. Zephyr prints HFSR only with more settings, and names an escalated fault as one.
            || n.starts_with("HFSR was not found") && kind_by_words
    };
    // What the page has as not read is not checked here either: one list for the words, the page, the JSON and the exit code.
    for n in std::mem::take(&mut report.not_read) {
        if settled(&n) {
            report.parts.push(Part::Text(n));
        } else {
            lines.push(Line::open("Not known", n));
        }
    }
    let more = dumps(&text).saturating_sub(1);
    if more > 0 {
        lines.push(Line::open("The other core dumps", format!("the file holds {more} more, and only the first one was read")));
    }
    report.verdicts = lines.iter().map(|l| l.v.clone()).collect();
    if let Some(s) = report.sources.first_mut() {
        (s.name, s.sha256) = (name, sha256(&bytes));
    }
    let mut facts = vec![("Processor".to_string(), a.processor.clone())];
    facts.extend(p.as_ref().map(|p| ("ELF".to_string(), format!("{}, SHA-256 {}", p.name, p.sha256))));
    facts.extend(a.addresses.iter().map(|f| (f.name.clone(), format!("{}. {}", f.value, f.text))));
    let mut head: Vec<String> = a.signs.iter().chain(&a.warns).map(|w| format!("  Careful: {w}")).collect();
    head.extend(stack(&a));
    let mut notes = vec!["It shows what the dump and the ELF contain, and never the root cause.".to_string()];
    if text.contains("#CD:BEGIN#") {
        notes.push("Read by the published layout of Zephyr. No core dump of a real board was tried yet.".into());
    }
    if let Some(to) = o.one("to")? {
        let page = quarter_report::page::page(&report);
        std::fs::OpenOptions::new().write(true).create_new(true).open(to).and_then(|mut f| f.write_all(page.as_bytes())).map_err(|e| format!("{to} cannot be made: {e}"))?;
        facts.push(("Page".into(), to.to_string()));
    }
    let out = Out { title: a.line.clone(), head, facts, lines, notes, differs: false };
    Ok(field::finish_with(&out, o.flag("json"), as_json(&c, &a)))
}

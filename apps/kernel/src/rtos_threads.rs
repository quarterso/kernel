//! `kernel-cli rtos-threads ELF --server HOST:PORT` (row 48): the tasks of an RTOS on a halted Cortex-M, each with its name and
//! the function and line where it stands.
//!
//! The probe's server knows the lists of the RTOS (OpenOCD, J-Link and pyOCD can do that) and gives them as the threads of GDB's
//! remote protocol: `qfThreadInfo`, `qThreadExtraInfo`, and `Hg` with `g` for the registers that each task has on its stack.
//! The server finds the lists by their symbols and has none itself: it asks GDB for them (`qSymbol`), and Kernel answers from
//! the ELF. Without that OpenOCD and pyOCD never see an RTOS.
//! Kernel names the places in the ELF, and holds the code that the chip has there against it. It does not take the server's list for whole: FreeRTOS counts its tasks in
//! `uxCurrentNumberOfTasks`, and the list has to have as many. For another RTOS that line is Not checked. Nothing is written to
//! the chip, and it is not let go.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use object::{Object, ObjectSymbol, SymbolKind};

use crate::crash::program::Program;
use crate::field::{self, Line, Out, answer, verdict};
use crate::rsp::{LR, PC, Server, unhex};

pub const USAGE: &str = "kernel-cli rtos-threads ELF --server HOST:PORT [--json]\n\n  --server  the GDB server of the probe, set to know the RTOS (OpenOCD: configure the target with -rtos auto)\n\nThe chip has to be halted. Exit 0 every task is listed with its place, 3 the core runs or tasks are missing, 5 not checked, 2 bad input.";

const MOST: usize = 4096;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// Where the ELF has the one variable of this name, and its size. Nothing when there is none, or more than one.
pub(crate) fn variable(path: &str, name: &str) -> Result<Option<(u32, u64)>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let file = object::File::parse(&*bytes).map_err(|e| format!("{}: not an ELF file ({e})", field::name_of(path)))?;
    let all: BTreeMap<u64, u64> = file.symbols().filter(|s| s.is_definition() && s.name() == Ok(name)).map(|s| (s.address(), s.size())).collect();
    Ok(all.first_key_value().filter(|_| all.len() == 1).and_then(|(at, size)| Some((u32::try_from(*at).ok()?, *size))))
}

/// The address of every symbol of the ELF. Nothing for a name that stands at several places.
fn symbols(path: &str) -> Result<BTreeMap<String, Option<u32>>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let file = object::File::parse(&*bytes).map_err(|e| format!("{}: not an ELF file ({e})", field::name_of(path)))?;
    let mut out: BTreeMap<String, Option<u32>> = BTreeMap::new();
    for s in file.symbols().filter(|s| s.is_definition()) {
        let (Ok(name), Ok(at)) = (s.name(), u32::try_from(s.address())) else { continue };
        // GDB gives the address of a function without the Thumb bit.
        let at = if s.kind() == SymbolKind::Text { at & !1 } else { at };
        out.entry(name.to_string()).and_modify(|v| *v = v.filter(|old| *old == at)).or_insert(Some(at));
    }
    Ok(out)
}

/// Offers the symbols to the server and answers what it asks for, as GDB does. Gives the names that the ELF has not.
fn offer(s: &mut Server, symbols: &BTreeMap<String, Option<u32>>) -> Result<Vec<String>, String> {
    let mut missing = vec![];
    let mut t = s.ask("qSymbol::")?;
    for _ in 0..MOST {
        // OK, or nothing from a server that needs no symbols.
        let Some(asked) = t.strip_prefix("qSymbol:") else { return Ok(missing) };
        let name = unhex(asked).and_then(|b| String::from_utf8(b).ok()).ok_or("the GDB server's question for a symbol is not the remote protocol")?;
        let at = symbols.get(&name).copied().flatten();
        // Eight digits: pyOCD reads no fewer.
        let answer = format!("qSymbol:{}:{asked}", at.map_or_else(String::new, |a| format!("{a:08x}")));
        if at.is_none() {
            missing.push(name);
        }
        t = s.ask(&answer)?;
    }
    Err("the GDB server asks for symbols without an end".into())
}

struct Task {
    id: String,
    /// The server's words for it, such as its name and state.
    said: String,
    /// pc and lr, or why they are not known.
    at: Result<(u32, u32), String>,
}

/// The ids of the server's threads.
fn ids(s: &mut Server) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = vec![];
    let mut t = s.ask("qfThreadInfo")?;
    while let Some(part) = t.strip_prefix('m') {
        for id in part.split(',') {
            // An id goes back to the server inside a command.
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit() || matches!(b, b'p' | b'.' | b'-')) {
                return Err("the GDB server's list of threads is not the remote protocol".into());
            }
            if !out.iter().any(|x| x == id) {
                out.push(id.to_string());
            }
        }
        if out.len() > MOST {
            return Err(format!("the GDB server lists more than {MOST} threads"));
        }
        t = s.ask("qsThreadInfo")?;
    }
    match t.as_str() {
        "l" => Ok(out),
        "" => Err("the GDB server does not list threads".into()),
        _ => Err(format!("the GDB server refused to list the threads ({})", crate::semihost::shown(t.as_bytes()))),
    }
}

fn tasks(s: &mut Server) -> Result<(Vec<Task>, Option<String>), String> {
    let current = s.ask("qC")?.strip_prefix("QC").map(str::to_string);
    let mut out = vec![];
    for id in ids(s)? {
        let said = unhex(&s.ask(&format!("qThreadExtraInfo,{id}"))?).map(|b| crate::semihost::shown(&b)).unwrap_or_default();
        let at = if s.ask(&format!("Hg{id}"))? == "OK" { s.registers().map(|r| (r[PC] & !1, r[LR] & !1)) } else { Err("the GDB server does not give its registers".into()) };
        out.push(Task { id, said: said.split_whitespace().collect::<Vec<_>>().join(" "), at });
    }
    // The server goes back to the task that it had chosen.
    if let Some(id) = &current {
        s.ask(&format!("Hg{id}"))?;
    }
    Ok((out, current))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["server"], &["json"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let at = o.need("server", USAGE)?;
    let elf = Program::open(Path::new(path))?;
    let counter = variable(path, "uxCurrentNumberOfTasks")?.filter(|v| v.1 == 4);
    let symbols = symbols(path)?;
    let mut s = Server::connect(at)?;
    let (mut head, mut lines) = (vec![], vec![]);
    if let Err(e) = look(&mut s, &elf, &symbols, counter.map(|c| c.0), &mut head, &mut lines) {
        lines.push(Line::open("The tasks", e));
    }
    let out = Out {
        title: format!("Tasks of the RTOS with {}", elf.name),
        head,
        facts: vec![("Server".into(), at.into())],
        lines,
        notes: vec!["Names and states are the server's words. A task that waits stands in the function of the RTOS that switched it away; \"called from\" is the return address in its lr, which that function may have used for something else.".into(), "No real probe or chip was tried with this command yet, only a stand-in.".into()],
        differs: false,
    };
    Ok(field::finish(&out, o.flag("json")))
}

fn look(s: &mut Server, elf: &Program, symbols: &BTreeMap<String, Option<u32>>, counter: Option<u32>, head: &mut Vec<String>, lines: &mut Vec<Line>) -> Result<(), String> {
    let halted = crate::reset_halt::halted(s)?;
    let stands = matches!(halted.v.answer, quarter_report::Answer::Held);
    lines.push(halted);
    if !stands {
        return Err("they are only read while the core is halted".into());
    }
    let missing = offer(s, symbols)?;
    let (all, current) = tasks(s)?;
    let mut lost = vec![];
    for t in &all {
        let mark = if current.as_ref() == Some(&t.id) { "*" } else { " " };
        let name = if t.said.is_empty() { "no name" } else { t.said.as_str() };
        let place = match &t.at {
            Err(e) => {
                lost.push(format!("{}: {e}", t.id));
                "its place is not known".to_string()
            }
            Ok((pc, lr)) => {
                let named = |at: u32| elf.places(&[at]).first().map(|p| p.first()).unwrap_or_default();
                if elf.half(*pc).is_none() {
                    lost.push(format!("{} stands at {pc:#010x}, where this ELF has no code", t.id));
                    format!("{pc:#010x}")
                } else {
                    // The call lies before the address that it comes back to.
                    let from = lr.checked_sub(2).filter(|l| elf.half(*l).is_some()).map_or_else(String::new, |l| format!(", called from {}", named(l)));
                    format!("{} at {pc:#010x}{from}", named(*pc))
                }
            }
        };
        head.push(format!("{mark} {} ({name}): {place}", t.id));
    }
    let n = all.len();
    let count = match counter {
        Some(at) => s.read(u64::from(at), 4)?.map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        None => None,
    };
    // Without the RTOS a server gives the core itself as its only thread: without a name, or as QEMU's "CPU#0 [running]".
    let known = !all.iter().all(|t| t.said.is_empty() || t.said.starts_with("CPU#")) && !(n == 1 && count.is_some_and(|c| c > 1));
    if !known {
        let hint = if missing.iter().any(|m| m == "uxTopUsedPriority") { ". It asked for uxTopUsedPriority, which this ELF has not: OpenOCD needs its FreeRTOS-openocd.c in the program" } else { "" };
        lines.push(Line::open("The server knows the RTOS", format!("it lists {n} thread{} and no name of a task: set it to the RTOS (OpenOCD: configure the target with -rtos auto){hint}", if n == 1 { "" } else { "s" })));
    }
    let whole = "Every task is listed";
    lines.push(match counter {
        None => Line::open(whole, "the ELF has no uxCurrentNumberOfTasks of FreeRTOS, and no other RTOS is counted"),
        Some(_) if !known => Line::open(whole, "the server gives no tasks"),
        Some(at) => match count {
            None => Line::open(whole, format!("uxCurrentNumberOfTasks at {at:#010x} could not be read")),
            Some(0) => Line::open(whole, "uxCurrentNumberOfTasks is 0: no task was made yet, or the memory could not be read"),
            Some(c) => Line::new(verdict(whole, None, format!("{n} listed, FreeRTOS counts {c}"), None, None, "", answer(c as usize == n)), ""),
        },
    });
    let what = "Each task stands in the code of this ELF";
    lines.push(if n > 0 && lost.is_empty() { Line::new(verdict(what, None, format!("{n} of {n}"), None, None, "", answer(true)), "") } else { Line::open(what, if lost.is_empty() { "no task is listed".to_string() } else { lost.join(", ") }) });
    lines.push(same_code(s, elf, &all)?);
    Ok(())
}

/// The places are only true when the chip runs this build.
fn same_code(s: &mut Server, elf: &Program, all: &[Task]) -> Result<Line, String> {
    let what = "The chip has the code of this ELF there";
    let places: BTreeSet<u32> = all.iter().filter_map(|t| t.at.as_ref().ok()).map(|a| a.0).filter(|pc| elf.half(*pc).is_some()).collect();
    if places.is_empty() {
        return Ok(Line::open(what, "no task stands in it"));
    }
    for pc in &places {
        match crate::reset_halt::code_at(s, elf, *pc)? {
            Err(why) => return Ok(Line::open(what, why)),
            Ok((_, false)) => return Ok(Line::new(verdict(what, None, format!("the bytes at {pc:#010x} are others"), None, None, "", answer(false)), "another build is on the chip: the names above are wrong")),
            Ok((_, true)) => {}
        }
    }
    Ok(Line::new(verdict(what, None, format!("the same at {} places", places.len()), None, None, "", answer(true)), ""))
}

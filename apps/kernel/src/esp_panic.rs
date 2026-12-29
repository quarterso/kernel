//! `kernel-cli esp-panic LOG [--elf ELF] [--json]` (row 55): the last panic of an ESP32 in a saved serial log, with its cause,
//! and the function and line of each address in it. The reading is that of the crash page of the window (`crash::espidf`).
//!
//! It passes only when the ELF is proven to be the build that crashed, by the SHA-256 that the chip printed, and every address
//! of a whole backtrace is named. A RISC-V chip prints none as a rule: its pc and return address are named, and the calls
//! before them are Not checked. An ELF of another build FAILS, since its names would send a person to the wrong line.

use quarter_report::Answer;

use crate::crash::espidf;
use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli esp-panic LOG [--elf ELF] [--json]\n\n  LOG    what the serial port printed, as kernel-cli serial saves it\n  --elf  the program that ran on the chip, build/NAME.elf of ESP-IDF\n\nExit 0 every address is named from the build that crashed, 3 the ELF is another build, 5 not all is known, 2 bad input or no panic in the log.";

/// The most lines that one panic takes.
const LONG: usize = 400;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The line without the time that `kernel-cli serial` puts in front of it.
fn bare(l: &str) -> &str {
    l.split_once("  ").filter(|(t, _)| t.contains('.') && t.bytes().all(|b| b.is_ascii_digit() || b == b'.')).map_or(l, |x| x.1)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["elf"], &["json"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let bytes = std::fs::read(path).map_err(|e| format!("{path} cannot be read: {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().map(|l| bare(l.trim_end())).filter(|l| !l.is_empty()).collect();
    let begins: Vec<usize> = (0..lines.len()).filter(|i| espidf::begins_at(&lines, *i)).collect();
    // The last one that came whole; one that is cut off at the end of the log is said.
    let found = begins.iter().rev().find_map(|b| {
        // It ends where the next one begins, or where the chip starts again.
        let all = &lines[*b..lines.len().min(b + LONG)];
        let end = (1..all.len()).find(|i| espidf::begins_at(all, *i) || all[*i].starts_with("Rebooting...") || all[*i].starts_with("rst:0x")).unwrap_or(all.len());
        espidf::read(&all[..end].join("\n")).filter(|p| !p.backtrace.is_empty()).map(|p| (*b, p))
    });
    let Some((at, panic)) = found else { return Err(format!("{} has no whole panic of ESP-IDF", field::name_of(path))) };
    let elf = o.one("elf")?.map(|p| std::fs::read(p).map_err(|e| format!("{p} cannot be read: {e}"))).transpose()?;
    let r = espidf::report(&panic, elf.as_deref());
    let build = "The ELF is the build that crashed";
    let mut out = vec![match r.same_build {
        Some(true) => Line::new(verdict(build, None, "the SHA-256 that the chip printed is its".into(), None, None, "", answer(true)), ""),
        Some(false) => Line::new(verdict(build, None, "the chip printed another SHA-256".into(), None, None, "", answer(false)), "the names below are of other code"),
        None => Line::open(build, if elf.is_none() { "no ELF was given" } else { "the log has no line ELF file SHA256" }),
    }];
    for f in &r.frames {
        let named = f.function.is_some() || f.lines.iter().any(|l| l.2 > 0);
        let what = format!("{:#010x}", f.at);
        // A name of another build is no answer.
        out.push(if named && r.same_build != Some(false) { Line::new(verdict(&what, None, f.words(), None, None, "", Answer::Held), "") } else if named { Line::open(&what, format!("{} in this ELF, which is another build", f.words())) } else { Line::open(&what, "no function of the ELF is there") });
    }
    if !panic.calls {
        out.push(Line::open("The calls that led there", "the log has no backtrace, so only the pc and the return address are known"));
    }
    if !panic.unread.is_empty() {
        out.push(Line::open("The rest of the backtrace", format!("\"{}\" is no whole address, so calls are missing", panic.unread.join(" "))));
    }
    if panic.others > 0 {
        out.push(Line::open("The other core", "its backtrace is in the log too, and is not named here"));
    }
    if panic.corrupted {
        out.push(Line::open("The end of the backtrace", "the stack was damaged there"));
    }
    let after = begins.iter().filter(|b| **b > at).count();
    if after > 0 {
        out.push(Line::open("The end of the log", "another panic begins there and is cut off"));
    }
    let mut facts = vec![("Processor".to_string(), panic.isa.map_or("not known".into(), |i| i.name().to_string())), ("Panics in the log".to_string(), begins.len().to_string())];
    let regs: Vec<String> = ["PC", "MEPC", "RA", "EXCCAUSE", "EXCVADDR", "MCAUSE", "MTVAL"].iter().filter_map(|n| panic.regs.get(*n).map(|v| format!("{n} {v:#010x}"))).collect();
    if !regs.is_empty() {
        facts.push(("Registers".to_string(), regs.join(", ")));
    }
    let mut notes = r.notes.clone();
    notes.push("Written from the documentation of ESP-IDF; no panic of a real ESP32 was tried yet. The cause that the chip names is where it stopped, not why.".into());
    let out = Out { title: r.headline(), head: vec![], facts, lines: out, notes, differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

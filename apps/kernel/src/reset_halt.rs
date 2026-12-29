//! `kernel-cli reset-halt ELF --server HOST:PORT [--to FUNCTION]` (row 52): resets a Cortex-M through the GDB server of its
//! probe and halts it at the first line of the program, or at the first line of a function such as `main`.
//!
//! The server's word is not taken for it. The core has to say that it is halted (S_HALT in DHCSR, Armv7-M Architecture
//! Reference Manual C1.6.2), its pc has to be the address, and the code that the chip has there has to be the code of the ELF.
//! The reset itself has to be seen: the pc is moved by one halfword before it, and has to be gone from there after it.
//! On the way to a function the reset itself has to be seen too: the core stands at the ELF's first instruction or at the reset
//! vector that VTOR names, or it says that it was reset (S_RESET_ST). The way to a function is a breakpoint of the chip (`Z1`), so nothing is written to its flash.

use std::path::Path;
use std::time::{Duration, Instant};

use object::{Object, ObjectSymbol, SymbolKind};

use crate::crash::program::Program;
use crate::field::{self, Line, Out, answer, verdict};
use crate::rsp::{PC, Server};

pub const USAGE: &str = "kernel-cli reset-halt ELF --server HOST:PORT [--to FUNCTION] [--reset \"reset halt\"] [--seconds N] [--json]\n\n  --server   the GDB server of the probe (OpenOCD, J-Link, pyOCD, ST-LINK)\n  --to       go on to the first line of this function, such as main (without it: the first instruction of the program)\n  --reset    what the server is told: \"reset halt\" (the default: OpenOCD, pyOCD), \"reset init\", \"reset\" (J-Link, ST-LINK) or \"system_reset\" (QEMU)\n  --seconds  how long the function is waited for (default 5)\n\nExit 0 halted there, 3 halted elsewhere or other code is on the chip, 5 not checked, 2 bad input.";

/// The debug halting control and status register, and its bit that says that the core is halted.
const DHCSR: u64 = 0xe000_edf0;
const S_HALT: u32 = 1 << 17;
/// The core was reset since DHCSR was last read. A server that reads it first takes the bit away, so 0 says nothing.
const S_RESET_ST: u32 = 1 << 25;
/// Where the vector table is. Its second word is the address that a reset leads to.
const VTOR: u64 = 0xe000_ed08;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The ELF's first instruction, and the function that is asked for.
fn addresses(path: &str, to: Option<&str>) -> Result<(u32, Option<u32>), String> {
    let name = field::name_of(path);
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let file = object::File::parse(&*bytes).map_err(|e| format!("{name}: not an ELF file ({e})"))?;
    let entry = u32::try_from(file.entry()).map_err(|_| format!("{name} is not for a 32-bit chip"))? & !1;
    let Some(to) = to else { return Ok((entry, None)) };
    let mut at: Vec<u32> = file.symbols().filter(|s| s.kind() == SymbolKind::Text && s.is_definition() && s.name() == Ok(to)).map(|s| s.address() as u32 & !1).collect();
    at.sort_unstable();
    at.dedup();
    match at[..] {
        [one] => Ok((entry, Some(one))),
        [] => Err(format!("{name} has no function {to}")),
        _ => Err(format!("{name} has {} functions called {to}", at.len())),
    }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["server", "to", "reset", "seconds"], &["json"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let at = o.need("server", USAGE)?;
    let reset = o.one("reset")?.unwrap_or("reset halt");
    if !["reset halt", "reset init", "reset", "system_reset"].contains(&reset) {
        return Err(format!("--reset \"{reset}\": write \"reset halt\", \"reset init\", \"reset\" or \"system_reset\""));
    }
    let seconds: u64 = o.one("seconds")?.map_or(Ok(5), str::parse::<u64>).ok().filter(|s| (1..=600).contains(s)).ok_or("--seconds is 1 to 600")?;
    let elf = Program::open(Path::new(path))?;
    let to = o.one("to")?;
    let (entry, function) = addresses(path, to)?;
    let want = function.unwrap_or(entry);
    if elf.half(want).is_none() {
        return Err(format!("{}: there is no code at {want:#010x}, where the program should begin", elf.name));
    }
    let mut s = Server::connect(at)?;
    let mut lines = vec![];
    let mut notes = vec!["The probe's server decides what the chip does once Kernel has left: OpenOCD keeps it halted, J-Link can let it run.".to_string(), "No real probe or chip was tried with this command yet, only a stand-in.".to_string()];
    match steps(&mut s, &elf, reset, (entry, function), seconds, &mut notes) {
        Ok(v) => lines.extend(v),
        Err(e) => lines.push(Line::open("Reset and halt", e)),
    }
    let said = crate::semihost::shown(&s.console);
    let mut facts = vec![("Asked for".to_string(), format!("{} at {want:#010x}", place(&elf, want)))];
    if !said.trim().is_empty() {
        facts.push(("The server said".to_string(), said.split_whitespace().collect::<Vec<_>>().join(" ")));
    }
    let out = Out { title: format!("Reset and halt with {}", elf.name), head: vec![], facts, lines, notes, differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

fn place(elf: &Program, at: u32) -> String {
    elf.places(&[at]).first().map(|p| p.first()).unwrap_or_default()
}

/// Whether the core says that it is halted.
pub(crate) fn halted(s: &mut Server) -> Result<Line, String> {
    Ok(match s.read(DHCSR, 4)? {
        // OpenOCD gives zeros for memory that it could not read. A debugger that is attached has C_DEBUGEN set.
        Some(b) if b == [0; 4] => Line::open("The core is halted", "DHCSR reads as 0, which it is not while a probe debugs the chip"),
        Some(b) => {
            let halted = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) & S_HALT != 0;
            Line::new(verdict("The core is halted", None, format!("S_HALT is {}", u8::from(halted)), None, None, "", answer(halted)), if halted { "" } else { "it runs, so a place that is read may be an old one" })
        }
        None => Line::open("The core is halted", "DHCSR could not be read"),
    })
}

/// Whether the chip has the code of the ELF at an address: how many bytes were held against it and whether they are the same,
/// or why that is not known. The same address in another build is another line.
pub(crate) fn code_at(s: &mut Server, elf: &Program, at: u32) -> Result<Result<(usize, bool), String>, String> {
    let words: Vec<u16> = (0..8u32).map_while(|i| elf.half(at.checked_add(2 * i)?)).collect();
    Ok(match s.read(u64::from(at), 2 * words.len() as u64)? {
        Some(b) if b.iter().all(|x| *x == 0) && words.iter().any(|w| *w != 0) => Err(format!("only zeros came from {at:#010x}, which OpenOCD also gives for memory that it could not read")),
        Some(b) => Ok((b.len(), b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).eq(words.iter().copied()))),
        None => Err(format!("the memory at {at:#010x} could not be read")),
    })
}

fn word(s: &mut Server, at: u64) -> Result<Option<u32>, String> {
    Ok(s.read(at, 4)?.map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
}

/// Resets the chip and holds the server to it: QEMU says OK to a command that it does not know, and pyOCD gives its error as
/// text. The pc is moved first, by one halfword; a reset takes it away from there. Gives whether the core said it too.
pub(crate) fn reset(s: &mut Server, command: &str) -> Result<bool, String> {
    // Takes away the mark of a reset that was before this one.
    word(s, DHCSR)?;
    let before = s.registers()?[PC];
    let moved = (before & !1) ^ 2;
    let marked = s.set_register(PC, moved).is_ok();
    let told = s.monitor(command);
    let now = s.registers()?[PC] & !1;
    let said = word(s, DHCSR)?.is_some_and(|v| v & S_RESET_ST != 0);
    if told.is_ok() && (said || marked && now != moved) {
        return Ok(said);
    }
    if marked {
        s.set_register(PC, before)?;
    }
    told?;
    Err(format!("the server took \"monitor {command}\", and nothing shows that the chip was reset"))
}

/// The same for a command that has no choice of its own: "reset halt", or "reset" for ST-LINK and J-Link, where that halts.
pub(crate) fn reset_any(s: &mut Server) -> Result<(), String> {
    if reset(s, "reset halt").is_err() {
        reset(s, "reset")?;
    }
    match s.read(DHCSR, 4)?.map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])) {
        Some(v) if v != 0 && v & S_HALT == 0 => Err("the chip was reset and is not halted".into()),
        _ => Ok(()),
    }
}

/// Whether the core shows that it was just reset, standing at `pc`. `said`: it said so itself.
fn was_reset(s: &mut Server, pc: u32, entry: u32, said: bool) -> Result<bool, String> {
    if pc == entry || said {
        return Ok(true);
    }
    let Some(table) = word(s, VTOR)? else { return Ok(false) };
    Ok(word(s, u64::from(table) + 4)?.is_some_and(|v| v != 0 && v & !1 == pc))
}

fn steps(s: &mut Server, elf: &Program, reset: &str, (entry, function): (u32, Option<u32>), seconds: u64, notes: &mut Vec<String>) -> Result<Vec<Line>, String> {
    let (want, on) = (function.unwrap_or(entry), function.is_some());
    let said = self::reset(s, reset)?;
    let mut late = false;
    let mut lines = vec![];
    let begins = s.registers()?[PC] & !1;
    if on && begins == want && begins != entry {
        // A server can say OK to a reset that it did not do, and the core stands where it stood before.
        return Err(format!("the chip stands at {want:#010x} right after the reset, where no program begins: it was not reset"));
    }
    if on && !was_reset(s, begins, entry, said)? {
        lines.push(Line::open("The chip was reset", format!("the server said yes, and the core stood at {begins:#010x}, which is not known to be where a reset leads")));
    }
    if on && begins != want {
        let point = format!("1,{want:x},2");
        if s.ask(&format!("Z{point}"))? != "OK" {
            return Err("the GDB server set no breakpoint of the chip".into());
        }
        s.go()?;
        if s.stopped(Instant::now() + Duration::from_secs(seconds))?.is_none() {
            late = true;
            s.halt()?;
        }
        if s.ask(&format!("z{point}"))? != "OK" {
            notes.push(format!("The breakpoint at {want:#010x} was not taken away again."));
        }
    }
    let pc = s.registers()?[PC] & !1;
    lines.push(halted(s)?);
    let there = pc == want;
    let why = if there {
        String::new()
    } else if late {
        format!("it was not reached in {seconds} s")
    } else if on {
        "it stopped on the way".to_string()
    } else {
        "a boot ROM or a bootloader runs first, or another program is on the chip: --to main goes on to your own code".to_string()
    };
    lines.push(Line::new(verdict(if on { "It stands at the function" } else { "It stands at the first instruction" }, None, format!("{} at {pc:#010x}", place(elf, pc)), None, None, "", answer(there)), why));
    let what = "The chip has the code of this ELF there";
    lines.push(match code_at(s, elf, want)? {
        Ok((n, same)) => Line::new(verdict(what, None, format!("{n} bytes at {want:#010x} are {}", if same { "the same" } else { "others" }), None, None, "", answer(same)), if same { "" } else { "another build is on the chip: flash this one first" }),
        Err(why) => Line::open(what, why),
    });
    Ok(lines)
}

//! Reads the registers of a crash as people paste them: `CFSR = 0x00008200`, `cfsr:0x8200 hfsr:0x40000000`, what GDB
//! prints of a frame, the fault messages of Zephyr, the dumps of NuttX, a table with columns, or lines typed from a photo.
//! `tests/pastes.rs` has 25 real ones, each with what a person reads from it.
//!
//! Nothing is guessed. A number that can be read in two ways, two values for one register, and lines with numbers that
//! were not used are all said.

use std::collections::{BTreeMap, BTreeSet};

use super::bits::{self, find, is_exc_return};

const MAX_TEXT: usize = 4 << 20;
const MAX_STACK: usize = 65536;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reg {
    Cfsr,
    Hfsr,
    Mmfar,
    Bfar,
    Sfsr,
    Sfar,
    Mmfsr,
    Bfsr,
    Ufsr,
    /// r0 to r12.
    R(u8),
    /// As it was when the registers were written down.
    Sp,
    Lr,
    Pc,
    Xpsr,
    ExcReturn,
    /// Known, and not used here: DFSR, AFSR, ICSR and others.
    Other,
}

impl Reg {
    pub fn name(self) -> String {
        match self {
            Reg::R(n) => format!("r{n}"),
            Reg::Cfsr => "CFSR".into(),
            Reg::Hfsr => "HFSR".into(),
            Reg::Mmfar => "MMFAR".into(),
            Reg::Bfar => "BFAR".into(),
            Reg::Sfsr => "SFSR".into(),
            Reg::Sfar => "SFAR".into(),
            Reg::Mmfsr => "MMFSR".into(),
            Reg::Bfsr => "BFSR".into(),
            Reg::Ufsr => "UFSR".into(),
            Reg::Sp => "sp".into(),
            Reg::Lr => "lr".into(),
            Reg::Pc => "pc".into(),
            Reg::Xpsr => "xPSR".into(),
            Reg::ExcReturn => "EXC_RETURN".into(),
            Reg::Other => "another register".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Word {
    pub at: Option<u32>,
    pub value: u32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Crash {
    pub regs: BTreeMap<Reg, u32>,
    /// CFSR or HFSR when it was put together from the words of the text, such as "Precise data bus error".
    pub by_words: BTreeSet<Reg>,
    /// Names of bits that the text has besides the numbers.
    pub said: BTreeSet<&'static str>,
    /// Names of bits of which the text says that they are 0.
    pub clear: BTreeSet<&'static str>,
    /// pc was called saved, or came out of an exception frame. Else it can be the one of the handler itself.
    pub saved: bool,
    /// The same for lr. An EXC_RETURN in it is then the one of a handler that was running, and not the one of the fault.
    pub lr_saved: bool,
    /// Registers that stand there with different values.
    pub twice: BTreeSet<Reg>,
    /// Words of the stack, the one at the lowest address first.
    pub stack: Vec<Word>,
    /// All words of the memory that the text has with their addresses, also those that are not of this stack.
    pub words: Vec<Word>,
    /// All memory of a core dump, each part with its address.
    pub memory: Vec<(u32, Vec<u8>)>,
    /// r4 to r11 are those of the code that crashed. In a pasted text they may be those of the fault handler.
    pub kept: bool,
    /// The stack pointer of the code that crashed, when a core dump gives it.
    pub code_sp: Option<u32>,
    /// PSP, the stack pointer of the tasks, when the crash has it.
    pub psp: Option<u32>,
    /// `_kernel` of Zephyr as the threads block of its core dump has it. Empty when there is none.
    pub threads: Vec<u8>,
    /// The number that Zephyr gave the fault in its core dump, as long as nothing else in the crash names the kind of fault. That of
    /// a stack overflow stays, and so does one that the CFSR of the memory does not show (`coredump::denied`).
    pub reason: Option<u32>,
    /// How the registers of the crash were found, when they are not simply those of the text.
    pub told: Vec<String>,
    /// Address and length of memory from such files, when nothing shows that it is of this crash and begins at that address.
    pub loose: Vec<(u32, u64)>,
    /// Files with memory that were read besides the text: name and SHA-256.
    pub files: Vec<(String, String)>,
    pub build_id: String,
    /// What is doubtful about the text.
    pub notes: Vec<String>,
    /// What has to stand on top, because an answer is missing for it.
    pub careful: Vec<String>,
    /// Lines with numbers that were not used.
    pub unused: Vec<String>,
}

impl Crash {
    pub fn get(&self, r: Reg) -> Option<u32> {
        self.regs.get(&r).copied()
    }

    /// A word of the memory that the dump holds. None when it does not hold it, or has two values for it.
    pub fn word(&self, at: u32) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes(at, 4).ok()?.try_into().ok()?))
    }

    /// So many bytes of the memory that the dump holds, from its memory and its stack words together. Or why not: one byte that
    /// is missing, or that stands there with two values, and none of them is given.
    pub(crate) fn bytes(&self, at: u32, n: usize) -> Result<Vec<u8>, String> {
        let from = u64::from(at);
        let mut out: Vec<Option<u8>> = vec![None; n];
        let mut two = false;
        let mut put = |start: u64, b: &[u8]| {
            for i in start.max(from)..(start + b.len() as u64).min(from + n as u64) {
                let (v, place) = (b[(i - start) as usize], &mut out[(i - from) as usize]);
                two |= place.is_some_and(|old| old != v);
                *place = Some(v);
            }
        };
        self.memory.iter().for_each(|(start, b)| put(u64::from(*start), b));
        self.stack.iter().filter_map(|w| Some((w.at?, w.value))).for_each(|(start, v)| put(u64::from(start), &v.to_le_bytes()));
        if two {
            return Err(format!("the dump has two values for the memory at {at:#010x}"));
        }
        let some: Vec<u8> = out.into_iter().flatten().collect();
        match some.len() {
            have if have == n => Ok(some),
            0 => Err(format!("the dump does not hold the memory at {at:#010x}")),
            have => Err(format!("the dump holds only {have} of the {n} bytes at {at:#010x}")),
        }
    }

    /// The fault registers, when the memory has them. A value that differs from that of the text is not taken for one.
    pub(crate) fn fault_registers(&mut self) {
        for at in [0xe000_ed28, 0xe000_ed2c, 0xe000_ed34, 0xe000_ed38, 0xe000_ede4, 0xe000_ede8] {
            let (Some(r), Some(v)) = (by_address(at), self.word(at)) else { continue };
            if r == Reg::Cfsr && super::coredump::real_cfsr(self, v) {
                continue;
            }
            match self.get(r) {
                None => _ = self.regs.insert(r, v),
                Some(old) if old == v => {}
                Some(old) => {
                    self.twice.insert(r);
                    self.notes.push(format!("{} is {old:#010x} in the text and {v:#010x} in the memory. The one of the text was used.", r.name()));
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.regs.is_empty() && self.stack.is_empty()
    }
}

/// The registers that the processor saves at an exception, in their order in memory.
pub(super) const IN_FRAME: [Reg; 8] = [Reg::R(0), Reg::R(1), Reg::R(2), Reg::R(3), Reg::R(12), Reg::Lr, Reg::Pc, Reg::Xpsr];

/// Words that somebody read at a stack pointer, to find the saved registers in them.
#[derive(Default)]
struct Block {
    /// Read at PSP, or at MSP. None when the text does not say it.
    process: Option<bool>,
    words: Vec<Word>,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    /// Letters and digits, in small letters.
    Word(String),
    Sign(char),
}

const NAMES: &[(&str, Reg)] = &[
    ("cfsr_ufsr_bfsr_mmfsr", Reg::Cfsr), ("scb_cfsr", Reg::Cfsr), ("scb_cfsr_mfsr", Reg::Mmfsr), ("scb_cfsr_bfsr", Reg::Bfsr), ("scb_cfsr_ufsr", Reg::Ufsr), ("cfsr", Reg::Cfsr), ("configurable fault status register", Reg::Cfsr),
    ("scb_hfsr", Reg::Hfsr), ("hfsr", Reg::Hfsr), ("hardfault status register", Reg::Hfsr), ("hard fault status register", Reg::Hfsr),
    ("scb_mmfar", Reg::Mmfar), ("scb_mmar", Reg::Mmfar), ("mmfar", Reg::Mmfar), ("mmar", Reg::Mmfar), ("scb_bfar", Reg::Bfar), ("bfar", Reg::Bfar),
    ("sfsr", Reg::Sfsr), ("sfar", Reg::Sfar), ("mmfsr", Reg::Mmfsr), ("mmsr", Reg::Mmfsr), ("mfsr", Reg::Mmfsr), ("bfsr", Reg::Bfsr), ("ufsr", Reg::Ufsr),
    ("exc_return", Reg::ExcReturn), ("exc return", Reg::ExcReturn), ("exe return", Reg::ExcReturn), ("exc_ret", Reg::ExcReturn), ("exception return", Reg::ExcReturn), ("lr_exc", Reg::ExcReturn),
    ("faulting instruction address", Reg::Pc), ("code was executing from address", Reg::Pc), ("hard fault at", Reg::Pc), ("return_address", Reg::Pc), ("return address", Reg::Pc), ("stacked_pc", Reg::Pc), ("r15", Reg::Pc), ("pc", Reg::Pc),
    ("stacked_lr", Reg::Lr), ("r14", Reg::Lr), ("lr", Reg::Lr), ("stacked_psr", Reg::Xpsr), ("stacked_xpsr", Reg::Xpsr), ("xpsr", Reg::Xpsr), ("psr", Reg::Xpsr), ("cpsr", Reg::Xpsr),
    ("r13", Reg::Sp), ("sp", Reg::Sp), ("ip", Reg::R(12)),
    ("dfsr", Reg::Other), ("afsr", Reg::Other), ("abfsr", Reg::Other), ("icsr", Reg::Other), ("shcsr", Reg::Other), ("vtor", Reg::Other), ("aircr", Reg::Other), ("ccr", Reg::Other), ("scr", Reg::Other), ("cpacr", Reg::Other), ("actlr", Reg::Other), ("cpuid", Reg::Other), ("basepri", Reg::Other), ("primask", Reg::Other), ("faultmask", Reg::Other), ("control", Reg::Other), ("msplim", Reg::Other), ("psplim", Reg::Other), ("msp", Reg::Other), ("psp", Reg::Other), ("fpscr", Reg::Other),
];

/// What Zephyr prints for each bit: arch/arm/core/cortex_m/fault.c. The same words stand under "MPU FAULT" and "BUS FAULT".
const WORDS: &[(&str, &str, &str)] = &[
    ("unstacking error", "MUNSTKERR", "UNSTKERR"), ("stacking error", "MSTKERR", "STKERR"), ("floating-point lazy state preservation error", "MLSPERR", "LSPERR"),
    ("data access violation", "DACCVIOL", ""), ("instruction access violation", "IACCVIOL", ""), ("mmfar address:", "MMARVALID", ""),
    ("imprecise data bus error", "", "IMPRECISERR"), ("precise data bus error", "", "PRECISERR"), ("instruction bus error", "", "IBUSERR"), ("bfar address:", "", "BFARVALID"),
];
const ANYWHERE: &[(&str, &str)] = &[
    ("division by zero", "DIVBYZERO"), ("unaligned memory access", "UNALIGNED"), ("stack overflow (context area", "STKOF"), ("no coprocessor instructions", "NOCP"), ("illegal load of exc_return", "INVPC"), ("illegal use of the epsr", "INVSTATE"),
    ("attempt to execute undefined instruction", "UNDEFINSTR"), ("bus fault on vector table read", "VECTTBL"), ("fault escalation (see below)", "FORCED"), ("  debug event", "DEBUGEVT"),
];

/// What probe-rs says in "HardFault <Cause: Escalated BusFault (Precise data access error) at location: 0x48000008> @ 0x10ae":
/// probe-rs-debug/src/exception_handling/armv7m.rs. The first is for a memory fault, the second for a bus fault.
const CAUSES: &[(&str, &str, &str)] = &[
    ("imprecise data access error", "", "IMPRECISERR"), ("precise data access error", "", "PRECISERR"), ("instruction prefetch", "", "IBUSERR"), ("data access violation", "DACCVIOL", ""), ("violation on an instruction fetch", "IACCVIOL", ""),
    ("derived fault on exception entry", "MSTKERR", "STKERR"), ("derived fault on exception return", "MUNSTKERR", "UNSTKERR"), ("during fp lazy state preservation", "MLSPERR", "LSPERR"), ("coprocessor access error", "", "NOCP"), ("division by zero", "", "DIVBYZERO"),
    ("integrity check error", "", "INVPC"), ("invalid epsr.t or epsr.it", "", "INVSTATE"), ("unaligned access", "", "UNALIGNED"), ("undefined instruction", "", "UNDEFINSTR"), ("vector table read fault", "", "VECTTBL"),
];

/// What CmBacktrace writes behind "Bus fault is caused by": cmb_en_US.h. For a memory fault, a bus fault, a usage fault.
const CAUSED: &[(&str, &str, &str, &str)] = &[
    ("imprecise data access", "", "IMPRECISERR", ""), ("precise data access", "", "PRECISERR", ""), ("instruction access", "IACCVIOL", "IBUSERR", ""), ("data access", "DACCVIOL", "", ""), ("unstacking error", "MUNSTKERR", "UNSTKERR", ""), ("stacking error", "MSTKERR", "STKERR", ""),
    ("lazy state preservation", "MLSPERR", "LSPERR", ""), ("undefined instruction", "", "", "UNDEFINSTR"), ("invalid state", "", "", "INVSTATE"), ("exc_return", "", "", "INVPC"), ("coprocessor", "", "", "NOCP"), ("stack overflow", "", "", "STKOF"), ("unaligned", "", "", "UNALIGNED"), ("divide by zero", "", "", "DIVBYZERO"),
];

/// What the nRF5 SDK writes behind "Cause:": hardfault_implementation.c of SDK 17.1.0. Its sentence about an undefined
/// instruction stands there for IACCVIOL too, so it is not here.
const NRF5: &[(&str, &str)] = &[
    ("busfault on a vector table read", "VECTTBL"), ("a load or store at a location that does not permit", "DACCVIOL"), ("unstack for an exception return has caused one or more access", "MUNSTKERR"), ("stacking for an exception entry has caused one or more access", "MSTKERR"), ("a memmanage fault occurred during floating", "MLSPERR"),
    ("instruction bus error", "IBUSERR"), ("data bus error (pc value", "PRECISERR"), ("data bus error (return address", "IMPRECISERR"), ("unstack for an exception return has caused one or more bus", "UNSTKERR"), ("stacking for an exception entry has caused one or more bus", "STKERR"), ("a bus fault occurred during floating", "LSPERR"),
    ("illegal use of the epsr", "INVSTATE"), ("illegal load of exc_return", "INVPC"), ("to access a coprocessor", "NOCP"), ("unaligned memory access", "UNALIGNED"), ("divisor of 0", "DIVBYZERO"),
];

/// The registers by their place in memory, for a debugger that was asked for an address.
fn by_address(at: u32) -> Option<Reg> {
    Some(match at {
        0xe000_ed28 => Reg::Cfsr,
        0xe000_ed2c => Reg::Hfsr,
        0xe000_ed34 => Reg::Mmfar,
        0xe000_ed38 => Reg::Bfar,
        0xe000_ede4 => Reg::Sfsr,
        0xe000_ede8 => Reg::Sfar,
        0xe000_ed00..0xe000_ee00 => Reg::Other,
        _ => return None,
    })
}

fn tokens(line: &str) -> Vec<Tok> {
    let mut out = vec![];
    let mut s = line;
    let mut before = ' ';
    // The next ">" from here on, looked for only once.
    let mut close = None;
    while let Some(c) = s.chars().next() {
        let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
        let n = s.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(s.len());
        // <trigger_crash+22> behind a number, and <err> in a log.
        let here = line.len() - s.len();
        if c == '<' && close.is_none_or(|n| n < here) {
            close = Some(s.find('>').map_or(usize::MAX, |n| here + n));
        }
        let gone = close.filter(|n| c == '<' && *n != usize::MAX).map(|n| n - here).filter(|n| *n < 200);
        let n = if n > 0 {
            out.push(Tok::Word(s[..n].to_ascii_lowercase()));
            n
        } else if let Some(end) = gone {
            end + 1
        } else if c == '-' && (before.is_whitespace() || before == '=') && digits(&s[1..]) > 1 && !s[1..].starts_with("0x") {
            // A debugger shows a large number with a minus.
            let n = 1 + digits(&s[1..]);
            out.push(Tok::Word(s[..n].into()));
            n
        } else {
            if !c.is_whitespace() {
                out.push(Tok::Sign(c));
            }
            c.len_utf8()
        };
        before = s[..n].chars().next_back().unwrap_or(' ');
        s = &s[n..];
    }
    out
}

/// What a number without 0x is in this text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plain {
    Hex,
    Decimal,
    /// Nothing in the text says it.
    Open,
}

enum Number {
    Value(u32, usize),
    /// Both readings of a number that can be two, the hexadecimal one first.
    Two(u32, u32, usize),
    /// Why it is no number, and how many tokens it took.
    Bad(String, usize),
}

fn is_hex(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_hexdigit())
}

/// Eight digits without 0x, as dumps of memory have them.
fn bare(t: &Tok) -> Option<u32> {
    match t { Tok::Word(w) if w.len() == 8 && is_hex(w) => u32::from_str_radix(w, 16).ok(), _ => None }
}

fn plain_word(t: &Tok) -> Option<u32> {
    match t { Tok::Word(w) if w.starts_with("0x") => match number(std::slice::from_ref(t), Plain::Open) { Some(Number::Value(v, _)) => Some(v), _ => None }, t => bare(t) }
}

fn number(t: &[Tok], plain: Plain) -> Option<Number> {
    let Some(Tok::Word(w)) = t.first() else { return None };
    let hex = |d: &str, n| Some(Number::Value(u32::from_str_radix(d, 16).ok()?, n));
    let four = |i: usize| t.get(i).and_then(|t| match t { Tok::Word(w) if w.len() == 4 && is_hex(w) => Some(w), _ => None });
    if let Some(d) = w.strip_prefix("0x") {
        let d = d.replace('_', "");
        if d.len() > 8 && is_hex(&d) {
            return Some(Number::Bad(format!("{w} has more than eight digits"), 1));
        }
        // 0x4000 0000, written by hand. GDB has the same number behind it in decimal.
        if let (4, Some(b), None) = (d.len(), four(1), four(2)) {
            if is_hex(&d) && b.parse::<u32>().ok() != u32::from_str_radix(&d, 16).ok() {
                return hex(&format!("{d}{b}"), 2);
            }
        }
        return if is_hex(&d) { hex(&d, 1) } else { Some(Number::Bad(format!("{w} is not a valid number. Check for a letter O or l in it"), 1)) };
    }
    if let Some(d) = w.strip_prefix("0b").filter(|d| d.len() > 8 || d.bytes().all(|b| b"01".contains(&b))) {
        return u32::from_str_radix(d, 2).ok().map(|v| Number::Value(v, 1));
    }
    if let Some(d) = w.strip_prefix('-') {
        return Some(d.parse::<u32>().ok().filter(|d| *d <= 1 << 31).map_or_else(|| Number::Bad(format!("{w} does not fit into 32 bits"), 1), |d| Number::Value(d.wrapping_neg(), 1)));
    }
    // 4000 0000, as it stands in some tables.
    if let (Some(a), Some(b), None) = (four(0), four(1), four(2)) {
        return hex(&format!("{a}{b}"), 2);
    }
    let decimal = w.bytes().all(|b| b.is_ascii_digit());
    if plain == Plain::Decimal && decimal {
        return Some(w.parse().map_or_else(|_| Number::Bad(format!("{w} does not fit into 32 bits"), 1), |v| Number::Value(v, 1)));
    }
    if w.len() == 8 && is_hex(w) && !(decimal && plain == Plain::Open && !w.starts_with('0')) {
        return hex(w, 1);
    }
    // In a dump without 0x a number can begin with a letter.
    if !w.starts_with(|c: char| c.is_ascii_digit()) && !(plain == Plain::Hex && is_hex(w) && w.len() > 4) {
        return None;
    }
    if let Some(d) = w.strip_suffix('h').filter(|d| d.len() <= 8 && is_hex(d)) {
        return hex(d, 1);
    }
    if decimal && w.len() > 8 {
        return Some(w.parse().map_or_else(|_| Number::Bad(format!("{w} does not fit into 32 bits"), 1), |v| Number::Value(v, 1)));
    }
    if !is_hex(w) || w.len() > 8 {
        return Some(Number::Bad(format!("{w} is not a number of eight hexadecimal digits"), 1));
    }
    // One digit is the same in both, and a letter or a zero in front says that it is hexadecimal.
    if plain == Plain::Hex || w.len() == 1 || w.starts_with('0') || !decimal {
        return hex(w, 1);
    }
    Some(Number::Two(u32::from_str_radix(w, 16).ok()?, w.parse().ok()?, 1))
}

/// What the numbers without 0x are, by those that can only be one of both: 10F2D, 00000082, 1073741824, -536809992.
fn plain(text: &str) -> Plain {
    let (mut hex, mut decimal) = (text.to_lowercase().contains("numbers in hex"), false);
    for line in text.lines().map(without_time) {
        let t = tokens(line);
        let mut i = 0;
        while i < t.len() {
            let Some((r, n)) = name(&t[i..]) else { i += 1; continue };
            let k = value_at(&t, i + n, r);
            if let Some(Tok::Word(w)) = t.get(k) {
                let digits = w.trim_start_matches('-').bytes().all(|b| b.is_ascii_digit());
                hex |= is_hex(w) && w.len() > 1 && (w.starts_with('0') || !digits && (w.len() > 4 || w.starts_with(|c: char| c.is_ascii_digit())));
                decimal |= digits && (w.len() > 8 || w.starts_with('-'));
            }
            i = k.max(i + 1);
        }
    }
    match (hex, decimal) { (true, false) => Plain::Hex, (false, true) => Plain::Decimal, _ => Plain::Open }
}

/// The register that a name at the beginning of these tokens means, and how many tokens the name takes.
fn name(t: &[Tok]) -> Option<(Reg, usize)> {
    let Some(Tok::Word(w)) = t.first() else { return None };
    if !w.starts_with(|c: char| c.is_ascii_lowercase()) {
        return None;
    }
    // "R  12:", as Mbed writes it.
    let (digits, n) = match (w.as_str(), t.get(1)) {
        ("r", Some(Tok::Word(d))) => (Some(d.as_str()), 2),
        _ => (w.strip_prefix("stacked_r").or_else(|| w.strip_prefix('r')), 1),
    };
    if let Some(r) = digits.filter(|d| d.len() <= 2).and_then(|d| d.parse::<u8>().ok()).filter(|d| *d <= 12) {
        return Some((Reg::R(r), n));
    }
    NAMES.iter().filter(|n| n.0.starts_with(w.as_str())).find_map(|(name, r)| {
        let n = name.split(' ').count();
        name.split(' ').enumerate().all(|(i, p)| matches!(t.get(i), Some(Tok::Word(w)) if w == p)).then_some((*r, n))
    })
}

/// What can stand between a name and its value.
fn between(t: &[Tok], of: Reg) -> Option<usize> {
    match t.first()? {
        Tok::Sign(c) if ":=()|[]\"',/>*-".contains(*c) => Some(1),
        Tok::Word(w) if ["is", "at", "was", "value", "register", "address", "addr", "hex", "a1", "a2", "a3", "a4", "v1", "v2", "v3", "v4", "v5", "v6", "v7", "v8"].contains(&w.as_str()) => Some(1),
        // lr holds the return address, and the saved pc is called so as well.
        Tok::Word(w) if of == Reg::Lr && w == "return" => Some(1),
        _ => name(t).filter(|n| n.0 == of).map(|n| n.1),
    }
}

/// Behind a remark in brackets, when a number follows it: "LR (return address): 0x08000077", "R14(LR) = FFFFFFF9",
/// "PRECISERR (bit 9): 0".
fn behind_remark(t: &[Tok], k: usize) -> Option<usize> {
    if !matches!(t.get(k), Some(Tok::Sign('(' | '['))) {
        return None;
    }
    let mut n = k + 1 + t[k..].iter().take(10).position(|t| matches!(t, Tok::Sign(')' | ']')))?;
    while matches!(t.get(n), Some(Tok::Sign(':' | '=' | '|'))) { n += 1 }
    matches!(t.get(n), Some(Tok::Word(w)) if w.starts_with("0x") || w.starts_with("0b") || is_hex(w.trim_start_matches('-'))).then_some(n)
}

/// Where the value of a name stands, when there is one.
fn value_at(t: &[Tok], mut k: usize, of: Reg) -> usize {
    loop {
        if let Some(n) = behind_remark(t, k) {
            return n;
        }
        match t.get(k..).and_then(|t| between(t, of)) { Some(m) => k += m, None => return k }
    }
}

/// Whether a bit is set, from what stands behind its name: "PRECISERR: 0x1", "PRECISERR (bit 9) = false". The name alone
/// means that it is.
fn is_set(t: &[Tok]) -> bool {
    let mut k = 1;
    loop {
        match t.get(k) {
            Some(Tok::Sign(_)) if behind_remark(t, k).is_some() => k = behind_remark(t, k).unwrap_or(k + 1),
            Some(Tok::Sign(':' | '=' | '|' | ')' | ']' | '"' | '\'' | '-' | '>')) => k += 1,
            // "PRECISERR,0" is a table, and "PRECISERR, BFARVALID" a list of what is set.
            Some(Tok::Sign(',')) if matches!(t.get(k + 1), Some(Tok::Word(w)) if w.starts_with(|c: char| c.is_ascii_digit()) || ["true", "false"].contains(&w.as_str())) => k += 1,
            Some(Tok::Word(w)) if w == "is" => k += 1,
            Some(Tok::Word(w)) if ["no", "not", "false", "clear", "cleared", "off", "unset"].contains(&w.as_str()) => return false,
            _ => return !matches!(t.get(k..).and_then(|t| number(t, Plain::Open)), Some(Number::Value(0, _))),
        }
    }
}

/// Words that a handler may have pushed before the saved registers.
const MOST_BEFORE: usize = 64;

/// How sure it is that a name means the registers that the processor saved: "stacked pc" comes before "pc", and so does
/// everything in an exception frame. A dump has the sp of several stacks, and the one that counts stands with lr and pc.
fn rank(before: Option<&Tok>, t: &[Tok], line: &[Tok], frame: bool) -> u8 {
    let said = |t: &Tok| matches!(t, Tok::Word(w) if w.starts_with("stacked") || w.starts_with("saved") || w == "return_address" || w == "faulting");
    // "HARD FAULT at 0x..." and "Code was executing from address": nobody writes that of the handler.
    let told = |t: &Tok| said(t) || matches!(t, Tok::Word(w) if w == "hard" || w == "code");
    let word = |t: &Tok, n: &[&str]| matches!(t, Tok::Word(w) if n.contains(&w.as_str()));
    if frame || before.is_some_and(said) || t.first().is_some_and(told) { 2 } else if word(&t[0], &["sp"]) && !line.iter().any(|t| word(t, &["lr", "pc"])) { 0 } else { 1 }
}

/// Without the time and the channel that a log puts in front: `[00:00:14.225,128]`, `00> `.
fn without_time(mut line: &str) -> &str {
    loop {
        line = line.trim_start();
        let inside = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || ":., -".contains(c));
        line = if let Some((_, rest)) = line.strip_prefix('[').and_then(|l| l.split_once(']')).filter(|l| inside(l.0)) {
            rest
        } else if let Some(rest) = line.strip_prefix("00> ") {
            rest
        } else {
            return line;
        };
    }
}

/// What was found so far: for each register its rank and value, and the other values that the text has for it.
#[derive(Default)]
struct Found {
    best: BTreeMap<Reg, (u8, u32)>,
    /// Of the same rank, so nobody can say which one counts.
    twice: BTreeMap<Reg, BTreeSet<u32>>,
    /// Of a lower rank.
    others: BTreeMap<Reg, BTreeSet<u32>>,
}

impl Found {
    fn keep(&mut self, r: Reg, rank: u8, v: u32) {
        match self.best.get(&r).copied() {
            Some((old, _)) if old == rank => _ = self.twice.entry(r).or_default().insert(v),
            Some((old, _)) if old > rank => _ = self.others.entry(r).or_default().insert(v),
            old => {
                let lower = self.twice.insert(r, BTreeSet::from([v])).unwrap_or_default();
                if old.is_some() { self.others.entry(r).or_default().extend(lower) }
                self.best.insert(r, (rank, v));
            }
        }
    }
}

fn hex_list(v: impl Iterator<Item = u32>) -> String {
    v.take(4).map(|v| format!("{v:#010x}")).collect::<Vec<_>>().join(", ")
}

/// Without the codes for colours that a board sends to a terminal, such as ESC [1;31m.
pub(super) fn without_colors(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("\u{1b}[") {
        return text.into();
    }
    let mut parts = text.split("\u{1b}[");
    let mut out = parts.next().unwrap_or_default().to_string();
    for p in parts {
        let rest = p.trim_start_matches(|c: char| c.is_ascii_digit() || c == ';');
        out += rest.strip_prefix(|c: char| c.is_ascii_alphabetic()).unwrap_or(rest);
    }
    out.into()
}

/// The bytes of a line that has nothing but hexadecimal digits, two for each byte. None for another line.
pub(super) fn bytes_of_line(line: &str) -> Option<Vec<u8>> {
    let t = without_time(line).trim_end();
    if t.len() % 2 != 0 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..t.len()).step_by(2).map(|i| u8::from_str_radix(&t[i..i + 2], 16).ok()).collect()
}

/// msp and psp, when the text gives one value for each. They are read only where the RAM is there too.
pub(crate) fn stacks(text: &str) -> (Option<u32>, Option<u32>) {
    let mut found = [BTreeSet::new(), BTreeSet::new()];
    let clean = without_colors(text);
    for line in clean.lines().map(without_time) {
        let t = tokens(line);
        for (i, w) in t.iter().enumerate() {
            let which = match w { Tok::Word(w) if w == "msp" => 0, Tok::Word(w) if w == "psp" => 1, _ => continue };
            let mut k = behind_remark(&t, i + 1).unwrap_or(i + 1);
            while matches!(t.get(k), Some(Tok::Sign(':' | '=' | '|'))) { k += 1 }
            found[which].extend(t.get(k).and_then(plain_word));
        }
    }
    let one = |v: &BTreeSet<u32>| v.first().copied().filter(|_| v.len() == 1);
    (one(&found[0]), one(&found[1]))
}

/// A file with a crash as the text that [`read`] takes: a dump of bytes is written as a log has it.
pub fn text_of(bytes: &[u8]) -> Result<String, String> {
    // A text that begins with these letters is a log.
    if bytes.starts_with(b"ZE") && bytes.contains(&0) {
        return Ok(super::coredump::as_log(bytes));
    }
    if bytes.starts_with(b"CD") && bytes.contains(&0) {
        return super::coredump::partition(bytes).map(super::coredump::as_log);
    }
    if bytes.starts_with(&super::crashcatcher::BEGINS) {
        return Ok(bytes.chunks(16).map(|l| l.iter().map(|b| format!("{b:02x}")).collect::<String>() + "\n").collect());
    }
    if super::espdump::begins(bytes) {
        return Err("this is a core dump of ESP-IDF, and only those of a Cortex-M are read here. Use kernel-cli crash-blobs".into());
    }
    // Windows PowerShell writes a redirect as UTF-16.
    Ok(crate::files::words(bytes))
}

pub fn read(text: &str) -> Crash {
    let clean = without_colors(text);
    let text: &str = &clean;
    if let Some(found) = super::crashcatcher::read(text) {
        let mut c = found.unwrap_or_else(|e| Crash { careful: vec![e], ..Crash::default() });
        if let Some((id, _)) = text.lines().find_map(|l| cut_id(&l.to_lowercase())) {
            c.build_id = id;
        }
        return c;
    }
    // A Zephyr core dump printed on the log is read by its own layout. Of the words around it only the fault lines before it count.
    if text.contains("#CD:BEGIN#") {
        return super::coredump::with_log(text).unwrap_or_else(|e| Crash { careful: vec![e], ..Crash::default() });
    }
    let mut c = Crash::default();
    let text = if text.len() > MAX_TEXT {
        c.notes.push(format!("Only the first {} MB of the text were read.", MAX_TEXT >> 20));
        &text[..(0..=MAX_TEXT).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0)]
    } else {
        text
    };
    let low = text.to_lowercase();
    if ["guru meditation", "excvaddr", "mcause", "mepc"].iter().any(|w| low.contains(w)) {
        c.notes.push("This crash is from an ESP32 or a different chip with a RISC-V or Xtensa processor, not from a Cortex-M. Its registers have different meanings, so nothing was read.".into());
        return c;
    }
    let in_text = plain(text);
    let mut found = Found::default();
    // CFSR as one number that can be read in two ways. The names of the bits may decide.
    let mut two: Option<(u32, u32)> = None;
    let (mut words, mut mpu, mut zephyr, mut in_stack) = (BTreeSet::new(), false, false, false);
    // In an exception frame, and in a list of PyCortexMDebug, which writes decimal numbers when nobody asks for others.
    let (mut frame, mut svd) = (false, false);
    // sp+0x10: ..., where sp may come later.
    let mut from_sp: Vec<(u32, u32)> = vec![];
    // GDB was asked for a register by its address, and answers on the next line: "$13 = 0x8200".
    let mut asked: Option<Reg> = None;
    // The lr of the processor itself, from "p/x $lr". The guide asks for it in the fault handler.
    let (mut asked_lr, mut live_lr): (bool, Option<u32>) = (false, None);
    let (mut blocks, mut in_block): (Vec<Block>, bool) = (vec![], false);
    // A return address that is called neither lr nor pc.
    let mut back: BTreeSet<u32> = BTreeSet::new();
    for line in text.lines().map(without_time) {
        let small = line.to_lowercase();
        if small.contains("fault *****") {
            (mpu, zephyr) = (small.contains("mpu fault"), true);
        }
        if small.starts_with("registers in ") || small.starts_with("fields in ") {
            svd = true;
        } else if small.starts_with("(gdb)") || !line.contains(':') {
            svd = false;
        }
        if ["exception frame", "exceptionframe", "stacked registers", "saved registers", "context before"].iter().any(|w| small.contains(w)) {
            frame = true;
        } else if ["cfsr", "hfsr", "callee", "(gdb)"].iter().any(|w| small.contains(w)) || small.starts_with('}') {
            frame = false;
        }
        let plain = if svd { Plain::Decimal } else { in_text };
        let mut used = false;
        if zephyr {
            // "Imprecise" has "precise" in it, and "unstacking" has "stacking". The longer ones stand first.
            if let Some(w) = WORDS.iter().find(|w| small.contains(w.0)) {
                words.insert(if mpu || w.2.is_empty() { w.1 } else { w.2 });
            }
            words.extend(ANYWHERE.iter().filter(|w| small.contains(w.0)).map(|w| w.1));
        }
        if let Some(cause) = small.find("<cause:").map(|n| &small[n..]) {
            probe_rs(cause, &mut words, &mut found);
            continue;
        }
        if let Some((v, r)) = sentences(&small, &mut words, &mut c) {
            found.keep(r, 1, v);
            continue;
        }
        let small = match cut_id(&small) {
            Some((id, rest)) => {
                c.build_id = id;
                rest
            }
            None => small,
        };
        let t = tokens(&small);
        if let [Tok::Sign('$'), _, Tok::Sign('='), answer @ Tok::Word(_)] = &t[..] {
            match (asked.take(), number(std::slice::from_ref(answer), plain)) {
                (Some(r), Some(Number::Value(v, _))) => {
                    if asked_lr { live_lr = Some(v) }
                    found.keep(r, 1, v);
                }
                (Some(Reg::Cfsr), Some(Number::Two(a, b, _))) => two = Some((a, b)),
                _ => c.not_used(line, &t),
            }
            continue;
        }
        // "p/x *(uint32_t*)0xE000ED28", "p/x SCB->CFSR", "p/x $lr".
        asked = t.last().and_then(|l| plain_word(l).and_then(by_address).or_else(|| name(std::slice::from_ref(l)).map(|n| n.0)));
        asked_lr = ["$lr", "$r14"].iter().any(|n| small.trim_end().ends_with(n));
        // "x/16xw $msp": what comes now was read at a stack pointer.
        if (small.contains("x/") || small.contains("x /")) && ["$msp", "$psp", "$sp"].iter().any(|p| small.contains(p)) {
            // A handler always runs on MSP, so $sp is MSP there.
            blocks.push(Block { process: Some(small.contains("$psp")), words: vec![] });
            in_block = true;
            continue;
        }
        // "Stack: 1 2 3", "frame: r0 r1 r2 r3 r12 lr pc xPSR", an address with words behind it, or words alone.
        let head = t.iter().position(|t| *t == Tok::Sign(':'));
        let title = |names: &[&str], more: &[&str]| head.is_some_and(|h| h > 0 && t[..h].iter().enumerate().all(|(i, t)| matches!(t, Tok::Word(w) if if i == 0 { names.contains(&w.as_str()) } else { more.contains(&w.as_str()) })));
        let titled = title(&["frame"], &[]);
        if titled {
            blocks.push(Block::default());
            in_block = true;
        }
        if in_block {
            let t = if titled { &t[2..] } else { &t[..] };
            let (at, rest) = match (t.first().and_then(plain_word), t.get(1)) { (Some(a), Some(Tok::Sign(':'))) => (Some(a), &t[2..]), _ => (None, t) };
            let read: Vec<Word> = rest.iter().map_while(plain_word).enumerate().map(|(i, v)| Word { at: at.map(|a| a.wrapping_add(4 * i as u32)), value: v }).collect();
            if read.len() == rest.len() {
                // A whole frame on its own line is all of it. What follows is the stack.
                in_block = !(titled && read.len() >= 8);
                if let Some(b) = blocks.last_mut() { b.words.extend(read) }
                continue;
            }
            in_block = false;
        }
        let (mut at, mut rest, mut dump) = (None, &t[..], false);
        if title(&["stack", "stacked"], &["dump", "words", "memory", "contents", "trace", "word"]) {
            (rest, dump, in_stack) = (&t[head.unwrap_or(0) + 1..], true, true);
        } else if let (Some(a), [_, Tok::Sign('│' | '|'), Tok::Sign('+'), _, Tok::Sign(':'), value, ..]) = (t.first().and_then(plain_word), &t[..]) {
            // GEF: "0x2001ff48│+0x00: 0x40012200  →  ...". Behind the arrows is what the value points to.
            (at, rest, dump) = (Some(a), std::slice::from_ref(value), true);
        } else if let Some((a, value)) = t.iter().position(|w| *w == Tok::Word("addr".into())).and_then(|i| match &t[i + 1..] { [Tok::Sign(':'), a, Tok::Word(d), Tok::Sign(':'), v] if d == "data" => Some((plain_word(a)?, v)), _ => None }) {
            // CmBacktrace: "addr: 20007ef4    data: 00007b4f".
            (at, rest, dump) = (Some(a), std::slice::from_ref(value), true);
        } else if let (Some(a), Some(Tok::Sign(':'))) = (t.first().and_then(plain_word), t.get(1)) {
            (at, rest, dump) = (Some(a), &t[2..], true);
        } else if let (false, 2, Some(a), Some(_)) = (in_stack, t.len(), t.first().and_then(plain_word), t.get(1).and_then(plain_word)) {
            (at, rest, dump) = (Some(a), &t[1..], true);
        } else if let Some((off, n)) = offset(&t) {
            from_sp.extend(t[n..].iter().map_while(plain_word).enumerate().map(|(i, v)| (off.wrapping_add(4 * i as u32), v)));
            continue;
        } else if in_stack && !t.is_empty() && t.iter().all(|t| plain_word(t).is_some()) {
            dump = true;
        } else if !t.is_empty() {
            in_stack = false;
        }
        if dump && at.is_none_or(|a| a % 4 == 0) && c.stack.len() < MAX_STACK {
            let mut words = rest.iter().map_while(plain_word).enumerate().peekable();
            // "0xE000ED28 (CFSR): ..." and a table are no dump, and are read below.
            if words.peek().is_some() || at.is_none() {
                for (i, v) in words {
                    match at.and_then(|a| by_address(a.wrapping_add(4 * i as u32))) {
                        Some(r) => found.keep(r, 1, v),
                        None => c.stack.push(Word { at: at.map(|a| a.wrapping_add(4 * i as u32)), value: v }),
                    }
                }
                continue;
            }
        }
        let mut i = 0;
        while i < t.len() {
            if let Some(b) = match &t[i] { Tok::Word(w) if w.len() > 3 => bits::BITS.iter().find(|b| b.name.eq_ignore_ascii_case(w)), _ => None } {
                _ = if is_set(&t[i..]) { c.said.insert(b.name) } else { c.clear.insert(b.name) };
                // Teensy: "(MMARVALID) Accessed Address: 0x4 (nullptr)".
                if let [Tok::Sign(')'), Tok::Word(a), Tok::Word(_), Tok::Sign(':'), v, ..] = &t[i + 1..] {
                    let to = match b.name { "MMARVALID" => Some(Reg::Mmfar), "BFARVALID" => Some(Reg::Bfar), _ => None };
                    if let (Some(r), Some(v)) = (to.filter(|_| a == "accessed"), plain_word(v)) {
                        found.keep(r, 1, v);
                    }
                }
                i += 1;
                continue;
            }
            let Some((reg, n)) = name(&t[i..]) else { i += 1; continue };
            let mut k = value_at(&t, i + n, reg);
            let bad = |c: &mut Crash, why: String| if reg != Reg::Other { c.notes.push(format!("{} was not read: {why}.", reg.name())) };
            let value = match t.get(k..).and_then(|t| number(t, plain)) {
                Some(Number::Value(v, n)) => Some((v, n)),
                // Eight digits are nearly always hexadecimal. In CFSR the bits that exist tell when they are not.
                Some(Number::Two(hex, ten, n)) if t[k] == Tok::Word(format!("{hex:08x}")) && !(reg == Reg::Cfsr && !is_cfsr(hex) && is_cfsr(ten)) => Some((hex, n)),
                Some(Number::Two(hex, ten, n)) => {
                    if reg == Reg::Cfsr {
                        two = Some((hex, ten));
                    } else {
                        bad(&mut c, two_ways(hex, ten));
                    }
                    (used, k) = (true, k + n);
                    None
                }
                Some(Number::Bad(why, n)) => {
                    bad(&mut c, why);
                    (used, k) = (true, k + n);
                    None
                }
                None => None,
            };
            if let Some((v, n)) = value.filter(|_| reg == Reg::Pc && t[i] == Tok::Word("return".into())) {
                // "Return address: ..." can be lr as well as pc. A name in brackets behind it says which.
                match t[i + 2..k].iter().find_map(|t| name(std::slice::from_ref(t))) {
                    Some((r, _)) => found.keep(r, 1, v),
                    None => _ = back.insert(v),
                }
                (used, i) = (true, k + n);
                continue;
            }
            if let Some((v, n)) = value {
                let frame = frame && matches!(reg, Reg::R(0..=3 | 12) | Reg::Lr | Reg::Pc | Reg::Xpsr);
                let rank = rank(i.checked_sub(1).map(|i| &t[i]), &t[i..], &t, frame);
                used = true;
                found.keep(reg, rank, v);
                // "R0: 1b02b20b 00000000 ...": the registers after it, as NuttX writes them.
                let row = bare(&t[k]).is_some();
                k += n;
                if let (Reg::R(first), true) = (reg, row) {
                    for r in first + 1..16 {
                        let Some(v) = t.get(k).and_then(bare) else { break };
                        found.keep(match r { 13 => Reg::Sp, 14 => Reg::Lr, 15 => Reg::Pc, r => Reg::R(r) }, rank, v);
                        k += 1;
                    }
                }
            }
            i = k.max(i + 1);
        }
        if !used {
            c.not_used(line, &t);
        }
    }
    if let Some(v) = back.first().copied() {
        match found.best.get(&Reg::Pc).map(|b| b.1) {
            None => {
                found.keep(Reg::Pc, 1, v);
                c.notes.push(format!("The return address {v:#010x} is assumed to be the stacked pc. If it is lr, write lr before it."));
            }
            Some(pc) if pc != v && !found.best.contains_key(&Reg::Lr) => c.notes.push(format!("The text also has a return address, {v:#010x}. It may be lr. If it is, write lr before it.")),
            _ => {}
        }
    }
    if let Some((hex, ten)) = two.filter(|_| !found.best.contains_key(&Reg::Cfsr)) {
        // The names of the bits beside it decide, when they are exactly those of one reading.
        let said = c.said.union(&words).filter_map(|n| find(n)).filter(|b| b.of == bits::Status::Cfsr).fold(0, |v, b| v | 1u32 << b.bit);
        match [hex, ten].into_iter().find(|v| *v == said && said != 0) {
            Some(v) => found.keep(Reg::Cfsr, 1, v),
            None => c.notes.push(format!("CFSR was not read: {}.", two_ways(hex, ten))),
        }
    }
    for (r, v) in found.twice.iter().filter(|(r, v)| **r != Reg::Other && v.len() > 1) {
        c.twice.insert(*r);
        c.notes.push(format!("The text has more than one value for {}: {}. The first one was used. Paste one crash at a time.", r.name(), hex_list(v.iter().copied())));
    }
    // A dump has the sp of each stack on purpose.
    for (r, v) in found.others.iter().filter(|(r, _)| !matches!(r, Reg::Other | Reg::Sp)) {
        let best = found.best.get(r).map(|b| b.1);
        let v: Vec<u32> = v.iter().copied().filter(|v| Some(*v) != best).collect();
        if !v.is_empty() && !v.iter().all(|v| is_exc_return(*v)) && *r != Reg::Xpsr {
            c.notes.push(format!("For {}, the stacked value was used. The text also has {}, which is not named as stacked.", r.name(), hex_list(v.into_iter())));
        }
    }
    let saved = |r: Reg| found.best.get(&r).is_some_and(|b| b.0 > 1);
    (c.saved, c.lr_saved) = (saved(Reg::Pc), saved(Reg::Lr));
    // lr and xPSR that nobody called saved, and that have one value each.
    let as_they_were = [Reg::Lr, Reg::Xpsr].iter().all(|r| !saved(*r) && !c.twice.contains(r));
    found.best.remove(&Reg::Other);
    c.regs = found.best.into_iter().map(|(r, (_, v))| (r, v)).collect();
    join_parts(&mut c);
    by_words(&mut c, words);
    if let Some(sp) = c.get(Reg::Sp).or(from_sp.first().map(|_| 0)) {
        let known = c.regs.contains_key(&Reg::Sp);
        c.stack.extend(from_sp.into_iter().map(|(o, v)| Word { at: known.then(|| sp.wrapping_add(o)), value: v }));
    }
    if let Some(v) = own_exc_return(&c, as_they_were, live_lr) {
        c.regs.entry(Reg::ExcReturn).or_insert(v);
    }
    if c.stack.len() >= MAX_STACK {
        c.notes.push(format!("The text has more than {MAX_STACK} words of memory. The rest was not read."));
    }
    order(&mut c);
    saved_frame(&mut c, &blocks);
    c
}

/// The EXC_RETURN of the fault, when it can only be what lr holds: lr is the one of the fault handler itself. A saved lr that
/// is an EXC_RETURN belongs to the interrupt whose handler was running when the fault came, and says nothing of the fault.
fn own_exc_return(c: &Crash, as_they_were: bool, live_lr: Option<u32>) -> Option<u32> {
    let number = c.get(Reg::Xpsr).map(|x| x & 0x1ff);
    // HardFault is never in a saved xPSR: a fault inside of it stops the processor for good and saves nothing.
    let in_handler = c.get(Reg::Lr).filter(|_| as_they_were && number == Some(3));
    // Bit 3 is 1 when the fault came from thread mode, and then a saved xPSR has the number 0 (DDI 0403E, tables B1-8 and
    // B1-9, and B1.4.2). 3 to 7 can be the fault handler's own.
    let fits = |v: u32| match number { None | Some(3..=7) => true, Some(n) => (n == 0) == (v & 8 != 0) };
    live_lr.filter(|v| fits(*v)).or(in_handler).filter(|v| is_exc_return(*v))
}

impl Crash {
    /// A line with a number that nobody used is said: one with 0x, or of eight hexadecimal digits.
    fn not_used(&mut self, line: &str, t: &[Tok]) {
        if self.unused.len() < 200 && t.iter().any(|t| plain_word(t).is_some()) {
            self.unused.push(line.trim().chars().take(160).collect());
        }
    }
}

/// The ID of a build, and the line without it. Tools spell it "build id: 3a4b...", "build id (sha1): 3a4b...",
/// "build id: 0x3a4b..." or in bytes with colons, "3a:4b:...". The ID is the first run of at least eight hexadecimal
/// digits that begins a word after the label; "sha1" in brackets is not one.
pub(super) fn cut_id(small: &str) -> Option<(String, String)> {
    let (from, n) = ["build id", "build-id", "build_id", "buildid"].iter().find_map(|n| Some((small.find(n)?, n.len())))?;
    let b = small.as_bytes();
    let hex = |i: usize| b.get(i).is_some_and(u8::is_ascii_hexdigit);
    let mut i = from + n;
    while i < b.len() {
        let starts = hex(i) && (i == 0 || !b[i - 1].is_ascii_alphanumeric());
        if !starts {
            i += 1;
            continue;
        }
        let begin = i;
        // "0x" in front of the digits is not a part of them.
        let mut j = if b[i] == b'0' && b.get(i + 1) == Some(&b'x') && hex(i + 2) { i + 2 } else { i };
        let mut digits = String::new();
        while j < b.len() {
            if hex(j) {
                digits.push(b[j] as char);
                j += 1;
            } else if b[j] == b':' && hex(j + 1) && !digits.is_empty() {
                j += 1;
            } else {
                break;
            }
        }
        // Fewer digits would fit by chance, and the word must end with them.
        if digits.len() >= 8 && !b.get(j).is_some_and(u8::is_ascii_alphanumeric) {
            return Some((digits, format!("{} {}", &small[..from], &small[j..])));
        }
        i = j.max(i + 1);
    }
    None
}

/// Faults that a whole sentence names, as CmBacktrace and the nRF5 SDK write them. Both print the address of a fault only
/// when its valid bit is set. It is given back.
fn sentences(small: &str, words: &mut BTreeSet<&'static str>, c: &mut Crash) -> Option<(u32, Reg)> {
    if let Some((before, why)) = small.split_once("fault is caused by") {
        let kind = ["management ", "bus ", "usage "].iter().position(|k| before.ends_with(k));
        let named = CAUSED.iter().filter(|w| why.contains(w.0)).map(|w| match kind { Some(0) => w.1, Some(1) => w.2, Some(2) => w.3, _ => "" }).find(|n| !n.is_empty());
        words.extend(named.or((before.ends_with("hard ") && why.contains("vector")).then_some("VECTTBL")));
    }
    if let Some((_, why)) = small.split_once("cause:") {
        words.extend(NRF5.iter().find(|w| why.contains(w.0)).map(|w| w.1));
        if why.contains("execute an undefined instruction") {
            c.notes.push("\"The processor has attempted to execute an undefined instruction\" is the message for two bits in the nRF5 SDK: IACCVIOL (instruction access violation) and UNDEFINSTR (undefined instruction). Which one it was cannot be determined. Add the value of CFSR.".into());
        }
    }
    for (title, reg, valid) in [("the bus fault occurred address is", Reg::Bfar, "BFARVALID"), ("bus fault address:", Reg::Bfar, "BFARVALID"), ("the memory management fault occurred address is", Reg::Mmfar, "MMARVALID"), ("memmanage fault address:", Reg::Mmfar, "MMARVALID")] {
        if let Some(v) = small.split_once(title).and_then(|(_, r)| tokens(r).first().and_then(plain_word)) {
            words.insert(valid);
            return Some((v, reg));
        }
    }
    None
}

/// Where the eight saved registers can begin in these words. A saved pc is even. A saved xPSR has its Thumb bit set, and
/// its bits that are never used are 0 (DDI 0403E.e, figure B1-1). lr is odd, also when it is an EXC_RETURN.
fn begins(words: &[Word], no_thumb: bool) -> Vec<usize> {
    let fits = |w: &[Word]| w[6].value & 1 == 0 && w[5].value & 1 == 1 && w[7].value & 0x00e0_0000 == 0 && (no_thumb || w[7].value >> 24 & 1 == 1);
    words.windows(8).take(MOST_BEFORE).enumerate().filter(|w| fits(w.1)).map(|w| w.0).collect()
}

/// Puts in the registers that the processor saved, from words that somebody read at a stack pointer. A handler may have
/// pushed some of its own in front of them. When it is not certain where they begin, there is no pc and no lr: those of the
/// handler must not stand in for them.
fn saved_frame(c: &mut Crash, blocks: &[Block]) {
    if blocks.is_empty() {
        return;
    }
    let process = c.get(Reg::ExcReturn).map(|v| v & 4 != 0);
    // After a jump without the Thumb bit it really is 0 in the saved xPSR.
    let no_thumb = c.get(Reg::Cfsr).is_some_and(|v| v >> 17 & 1 == 1);
    let right: Vec<&Block> = blocks.iter().filter(|b| b.process.is_none() || process.is_none() || b.process == process).collect();
    let found: Vec<(&Block, usize)> = right.iter().flat_map(|b| begins(&b.words, no_thumb).into_iter().map(move |n| (*b, n))).collect();
    IN_FRAME.iter().for_each(|r| _ = c.regs.remove(r));
    let (block, at) = match found[..] {
        [one] => one,
        _ => {
            let how = if right.is_empty() {
                "EXC_RETURN shows that the frame is on the other stack.".to_string()
            } else if right.iter().all(|b| b.words.len() < 8) {
                "The dump has fewer than eight words.".into()
            } else if found.is_empty() {
                "There is no position at which lr, pc and xPSR are consistent. The handler may have pushed more words first, or this is a different stack.".into()
            } else if process.is_none() && [Some(true), Some(false)].iter().all(|p| found.iter().any(|f| f.0.process == *p)) {
                "There is one on the main stack and one on the process stack. EXC_RETURN shows which of them belongs to the fault, but it is not printed in the text, so it is not guessed.".into()
            } else {
                format!("It could begin at {} different positions.", found.len())
            };
            c.careful.push(format!("The exception frame was not found in the stack dump. {how} So pc and lr are unknown. {}", ask_for_words(c.get(Reg::ExcReturn))));
            return;
        }
    };
    c.regs.extend(IN_FRAME.into_iter().zip(&block.words[at..]).map(|(r, w)| (r, w.value)));
    (c.saved, c.lr_saved) = (true, true);
    if at > 0 {
        c.notes.push(format!("The exception frame begins {at} {} after the first one. The handler had pushed something first.", if at == 1 { "word" } else { "words" }));
    }
    if c.stack.is_empty() && block.words.len() > at + 8 {
        c.stack = block.words[at..].to_vec();
    }
}

/// What a person has to type to get the saved registers, with the stack that EXC_RETURN names.
pub fn ask_for_words(exc_return: Option<u32>) -> String {
    let stack = match exc_return.map(|v| v & 4 != 0) {
        Some(true) => "x/16xw $psp in GDB, because EXC_RETURN shows that the frame is on the process stack",
        Some(false) => "x/16xw $msp in GDB, because EXC_RETURN shows that the frame is on the main stack",
        None => "x/16xw $msp in GDB, or x/16xw $psp if bit 2 of EXC_RETURN is 1",
    };
    format!("Read 16 words at the stack pointer: {stack}. Paste the output together with that command, or put \"frame:\" before it. The handler may have pushed a few words first. Kernel searches for the exception frame after them.")
}

/// Whether all its bits exist.
fn is_cfsr(v: u32) -> bool {
    bits::set(bits::Status::Cfsr, v, None).1.is_empty()
}

fn two_ways(hex: u32, ten: u32) -> String {
    format!("{ten} can be hexadecimal, {hex:#010x}, or decimal, {ten:#010x}. Write it with 0x")
}

/// "<cause: escalated busfault (precise data access error) at location: 0x48000008> @ 0x10ae", in small letters.
fn probe_rs(cause: &str, words: &mut BTreeSet<&'static str>, found: &mut Found) {
    let memory = cause.contains("memmanage");
    if cause.contains("escalated") {
        words.insert("FORCED");
    }
    if let Some(w) = CAUSES.iter().find(|w| cause.contains(w.0)) {
        words.insert(if memory && !w.1.is_empty() || w.2.is_empty() { w.1 } else { w.2 });
    }
    let after = |mark: &str| cause.split_once(mark).and_then(|(_, r)| tokens(r).first().and_then(plain_word));
    if let Some(v) = after("at location:") {
        words.insert(if memory { "MMARVALID" } else { "BFARVALID" });
        found.keep(if memory { Reg::Mmfar } else { Reg::Bfar }, 1, v);
    }
    if let Some(v) = after("> @") {
        found.keep(Reg::Pc, 1, v);
    }
}

/// `sp+0x10:`, `[SP + 16]:`. The offset and the number of tokens before the words.
fn offset(t: &[Tok]) -> Option<(u32, usize)> {
    let open = usize::from(t.first() == Some(&Tok::Sign('[')));
    if !matches!(t.get(open), Some(Tok::Word(w)) if w == "sp" || w == "psp" || w == "msp") || t.get(open + 1) != Some(&Tok::Sign('+')) {
        return None;
    }
    let Some(Tok::Word(w)) = t.get(open + 2) else { return None };
    let off = match w.strip_prefix("0x") { Some(h) => u32::from_str_radix(h, 16), None => w.parse() }.ok()?;
    let mut n = open + 3;
    while matches!(t.get(n), Some(Tok::Sign(']' | ':' | '='))) { n += 1 }
    Some((off, n))
}

/// MMFSR, BFSR and UFSR are the parts of CFSR.
fn join_parts(c: &mut Crash) {
    let mut whole = 0;
    let mut any = false;
    for (r, shift, size) in [(Reg::Mmfsr, 0, 0xff), (Reg::Bfsr, 8, 0xff), (Reg::Ufsr, 16, 0xffff)] {
        let Some(v) = c.get(r) else { continue };
        if v > size {
            c.notes.push(format!("{} is {v:#x}, but the register has only {} bits. The value was not used.", r.name(), if size == 0xff { 8 } else { 16 }));
            continue;
        }
        any = true;
        whole |= v << shift;
        if let Some(all) = c.get(Reg::Cfsr).filter(|all| all >> shift & size != v) {
            c.notes.push(format!("{} is {v:#x} in the text, but CFSR has {:#x} in that part. CFSR was used.", r.name(), all >> shift & size));
        }
    }
    if any && !c.regs.contains_key(&Reg::Cfsr) {
        c.regs.insert(Reg::Cfsr, whole);
        let missing: Vec<String> = [Reg::Mmfsr, Reg::Bfsr, Reg::Ufsr].iter().filter(|r| !c.regs.contains_key(r)).map(|r| r.name()).collect();
        if !missing.is_empty() {
            c.notes.push(format!("CFSR was assembled from its parts, but {} was not found in the text. A fault shown there would be missing here.", missing.join(" and ")));
        }
    }
}

/// Without the numbers, the names of the bits have to do. With them, both have to say the same.
fn by_words(c: &mut Crash, words: BTreeSet<&'static str>) {
    let all: BTreeSet<&'static str> = c.said.union(&words).copied().collect();
    for (reg, of) in [(Reg::Cfsr, bits::Status::Cfsr), (Reg::Hfsr, bits::Status::Hfsr)] {
        let names: Vec<_> = all.iter().filter_map(|n| find(n)).filter(|b| b.of == of).collect();
        if let Some(v) = c.get(reg) {
            for b in names.iter().filter(|b| v >> b.bit & 1 == 0) {
                c.notes.push(format!("The text names {}, but that bit is not set in {} = {v:#010x}. One of the two is wrong. The number was used.", b.name, reg.name()));
            }
        } else if !names.is_empty() {
            c.regs.insert(reg, names.iter().fold(0, |v, b| v | 1 << b.bit));
            c.by_words.insert(reg);
        }
    }
}

/// The stack from the lowest address up, and only the part that was in use.
fn order(c: &mut Crash) {
    c.words = c.stack.iter().copied().filter(|w| w.at.is_some()).collect();
    if c.stack.iter().any(|w| w.at.is_none()) {
        return;
    }
    c.stack.sort_by_key(|w| w.at);
    c.stack.dedup();
    let Some(sp) = c.get(Reg::Sp) else { return };
    // The run of addresses that sp points into. Another stack in the same text belongs to something else.
    let Some(here) = c.stack.iter().position(|w| w.at == Some(sp & !3)) else {
        if !c.stack.is_empty() {
            c.notes.push(format!("sp is {sp:#010x}, but the stack dump has no word at that address. All words were searched."));
        }
        return;
    };
    let mut end = here + 1;
    while end < c.stack.len() && c.stack[end].at.zip(c.stack[end - 1].at).is_some_and(|(a, b)| a.wrapping_sub(b) == 4) { end += 1 }
    let left = c.stack.len() - (end - here);
    c.stack = c.stack[here..end].to_vec();
    if left > 0 {
        c.notes.push(format!("{left} words of memory are below sp or on a different stack. They were not used."));
    }
}

#[cfg(test)]
mod tests {
    /// Every second byte of UTF-16 stayed as a NUL, and no register was found.
    #[test]
    fn a_text_saved_as_utf16_is_read() {
        let t = super::super::sample::TEXT;
        for (mark, bytes) in [([0xff, 0xfe], u16::to_le_bytes as fn(u16) -> [u8; 2]), ([0xfe, 0xff], u16::to_be_bytes)] {
            let wide: Vec<u8> = mark.into_iter().chain(t.encode_utf16().flat_map(bytes)).collect();
            let text = super::text_of(&wide).unwrap();
            assert_eq!(text, t);
            assert!(!super::read(&text).is_empty());
        }
    }

    /// The gate's second change: the build ID as tools really print it. "sha1" in brackets, "0x" and bytes with colons
    /// were read as no ID, and the page then said "not proven" though the ID was there.
    #[test]
    fn a_build_id_is_read_however_it_is_spelled() {
        let id = "5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c";
        for line in [
            format!("build id: {id}"),
            format!("build id (sha1): {id}"),
            format!("buildid[sha1]={id}, stripped"),
            format!("build id: 0x{id}"),
            format!("build-id {}", id.as_bytes().chunks(2).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join(":")),
        ] {
            assert_eq!(super::cut_id(&line).map(|c| c.0).as_deref(), Some(id), "{line}");
        }
        assert_eq!(super::cut_id("build id 0123456789abcdef pc 0x0800").map(|c| c.0).as_deref(), Some("0123456789abcdef"));
        assert_eq!(super::cut_id("build id: a1b2"), None);
        assert_eq!(super::cut_id("no id here 0123456789abcdef"), None);
    }
}

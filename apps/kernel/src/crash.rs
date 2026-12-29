//! From a crash of a Cortex-M chip to the line in the source: the registers as somebody pasted them, and the ELF of the
//! build. What the bits say is in [`bits`], the reading of the text in [`read`], the ELF in [`program`], and [`say`]
//! makes the page.
//!
//! It never names a cause. It says what the processor refused and where, which of it is sure, and what does not follow.

pub mod bits;
pub mod calls;
pub mod coredump;
pub(crate) mod crashcatcher;
pub(crate) mod espdump;
pub mod espidf;
pub(crate) mod flash;
pub mod picture;
pub mod program;
pub mod read;
pub mod sample;
pub mod say;
pub mod tasks;
pub mod vars;

use std::path::{Path, PathBuf};

use bits::{Arch, Bit, Pc, Status, STKOF, is_exc_return, region};
use calls::{Calls, How};
use flash::Says;
use program::{At, Call, Frame, Place, Program};
use read::{Crash, Reg};
use tasks::Tasks;
use vars::Item;

/// How many core dumps a text holds: those of Zephyr, and the different ones of CrashCatcher. [`read::read`] takes one of them,
/// so whoever shows it has to say how many more there are.
pub fn dumps(text: &str) -> usize {
    text.matches("#CD:BEGIN#").count() + crashcatcher::others(text).map_or(0, |n| n + 1)
}

/// Places from the stack that are shown.
const MOST_MAYBE: usize = 60;

#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub name: String,
    pub value: String,
    pub text: String,
    /// Whether it can be relied on: yes, no, or not known.
    pub sure: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lines {
    pub path: PathBuf,
    /// The number of the first one.
    pub first: u32,
    pub hit: u32,
    pub text: Vec<String>,
    /// The file was written after the ELF, so the line may have moved.
    pub newer: bool,
}

/// An address of the crash and what it is in the program.
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    pub name: String,
    pub value: u32,
    pub place: Option<Place>,
    /// What it stands for, in one sentence.
    pub means: String,
    pub remarks: Vec<String>,
    pub lines: Option<Lines>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Build {
    NoElf,
    /// By its build ID, or by the program memory of the chip.
    Same,
    Other,
    /// Something in the crash does not fit this ELF.
    Doubtful,
    /// Nothing speaks against it, and nothing proves it.
    Unproven,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub line: String,
    pub arch: Option<Arch>,
    pub processor: String,
    pub bits: Vec<&'static Bit>,
    pub addresses: Vec<Fact>,
    pub pc: Option<Spot>,
    pub lr: Option<Spot>,
    /// pc looks like one of the fault handler itself.
    pub live: bool,
    /// The call in front of lr goes to the function that pc lies in.
    pub called: bool,
    /// The calls that the ELF's frame information and the dump confirm.
    pub calls: Calls,
    /// The arguments and locals of each of them.
    pub vars: Vec<Vec<Item>>,
    /// The variables that a person asked for (`vars::show`).
    pub shown: Vec<Item>,
    /// Every task, when the ELF has Zephyr or FreeRTOS.
    pub tasks: Option<Tasks>,
    /// Calls that may have been open, from the words of the stack.
    pub maybe: Vec<Spot>,
    /// More of them than are shown.
    pub more: usize,
    pub build: Build,
    pub build_text: String,
    /// The program memory proved the build, and no build ID in the text did.
    pub by_memory: bool,
    /// What stopped the program when it was no fault of the processor, as Zephyr's core dump says it.
    pub stopped: Option<&'static str>,
    /// Why the registers that the fault saved may be wrong, although no bit says so. Then no call and no local is taken from them.
    pub spoiled: Option<String>,
    /// Where the memory and the ELF have different bytes, although the program does not change them.
    pub(crate) differs: flash::Differs,
    /// What speaks against this ELF.
    pub signs: Vec<String>,
    /// What else the values say.
    pub remarks: Vec<String>,
    /// What to be careful with.
    pub warns: Vec<String>,
    pub not: Vec<String>,
    pub missing: Vec<String>,
}

impl Answer {
    /// The stack address that a possible caller was read from.
    fn at(m: &Spot) -> Option<u32> {
        u32::from_str_radix(m.name.strip_prefix("0x")?, 16).ok()
    }

    /// Whether a possible caller is one of the confirmed calls.
    pub fn is_confirmed(&self, m: &Spot) -> bool {
        Answer::at(m).is_some_and(|at| self.calls.all.iter().any(|s| s.from == Some(at)))
    }

    /// The possible callers that the confirmed calls leave open: those above the last stack pointer that is known. A word below
    /// it lies in the frame of a confirmed call, and is old or no return address.
    pub fn open(&self) -> Vec<&Spot> {
        if self.calls.whole {
            return vec![];
        }
        let sp = self.calls.all.last().and_then(|s| s.sp);
        self.maybe.iter().filter(|m| !self.is_confirmed(m) && Answer::at(m).zip(sp).is_none_or(|(at, sp)| at >= sp)).collect()
    }
}

/// What the registers say, with the ELF when there is one. `chosen` is the processor when the person named it.
pub fn look(c: &Crash, p: Option<&Program>, chosen: Option<Arch>, sources: &[PathBuf]) -> Answer {
    let own = by_software(c, p);
    let c = own.as_ref().unwrap_or(c);
    let arch = chosen.or(p.and_then(|p| p.arch));
    let mut a = Answer { line: String::new(), arch, processor: String::new(), bits: vec![], addresses: vec![], pc: None, lr: None, live: false, called: false, calls: Calls::default(), vars: vec![], shown: vec![], tasks: None, maybe: vec![], more: 0, build: Build::NoElf, build_text: String::new(), by_memory: false, stopped: c.reason.and_then(coredump::stopped), spoiled: None, differs: flash::Differs::default(), signs: vec![], remarks: vec![], warns: vec![], not: vec![], missing: vec![] };
    a.processor = match (chosen, p.and_then(|p| p.arch)) {
        (Some(x), Some(y)) if x != y => {
            a.warns.push(format!("You selected {}, but the ELF was built for {}. The bits were decoded for {}.", x.name(), y.name(), x.name()));
            format!("{}, as selected", x.name())
        }
        (Some(x), _) => format!("{}, as selected", x.name()),
        (None, Some(y)) => format!("{}, from the ELF", y.name()),
        (None, None) => {
            a.missing.push("The processor is unknown: no ELF was selected, or it does not name one. The bits were decoded as for a Cortex-M3, M4, M7 or M33. A Cortex-M0, M0+ or M23 does not have these registers. Select the core.".into());
            "not known".into()
        }
    };
    a.warns.extend(c.careful.iter().cloned());
    a.remarks.extend(c.told.iter().cloned());
    faults(c, &mut a);
    build(c, p, &mut a);
    addresses(c, p.filter(|_| a.build != Build::Other), &mut a);
    if let Some(v) = c.get(Reg::ExcReturn) {
        match bits::exc_return(v, arch) {
            Ok(t) => a.remarks.push(format!("EXC_RETURN {v:#010x}: {t}")),
            Err(t) => a.warns.push(t),
        }
    } else if let Some(v) = c.get(Reg::Lr).filter(|v| is_exc_return(*v)) {
        match from_a_handler(v, c) {
            Some(t) => a.remarks.push(t),
            None => a.missing.push(format!("lr = {v:#010x} is an EXC_RETURN, but the text does not show whose it is: that of the fault, or that of an interrupt whose handler was running. The EXC_RETURN of the fault is not printed by name, so the mode and the stack that it came from are not guessed. Add the value that lr had at the start of the fault handler as \"EXC_RETURN: ...\".")),
        }
    }
    if let Some(x) = c.get(Reg::Xpsr) {
        if let Some(e) = bits::exception(x) {
            a.remarks.push(format!("The exception number in xPSR shows that the handler of {e} was running."));
        }
        // A frame that was not saved has no xPSR that means something.
        if x >> 24 & 1 == 0 && !a.bits.iter().any(|b| b.pc == Pc::NoFrame) {
            a.remarks.push("The Thumb bit in the stacked xPSR is 0, but a Cortex-M only runs with it set. Either a branch went to an address with its lowest bit clear, or a handler that returned used a corrupt or incorrectly built exception frame on the task's stack.".into());
        }
    }
    places(c, p, sources, &mut a);
    a.calls = match p {
        None => Calls::none("no ELF was selected"),
        Some(_) if a.build == Build::Other => Calls::none("this ELF is another build"),
        Some(_) if a.build == Build::Doubtful => Calls::none("something in the crash does not fit this ELF"),
        Some(_) if a.live => Calls::none("these look like the registers of the fault handler, not those of the crash"),
        Some(_) if a.bits.iter().any(|b| b.pc == Pc::NoFrame) => Calls::none("the fault did not save the registers correctly"),
        Some(_) if !c.saved => Calls::none("the text does not say that these are the registers that the fault saved"),
        Some(p) => calls::walk(c, p, arch),
    };
    if let Some(p) = p {
        // That there is no debug information at all is said by the ELF's own notes.
        if let Some(why) = p.info().err().filter(|_| !p.section("info").is_empty() && !a.calls.all.is_empty()) {
            a.missing.push(format!("The variables were not read: {why}."));
        }
        if matches!(a.build, Build::Same | Build::Unproven) {
            a.tasks = tasks::of(c, p, arch, &a);
            let over = a.tasks.iter().flat_map(|t| &t.all).filter(|t| t.overflowed()).map(|t| format!("The stack of the task {} has overflowed: its stack pointer is below the beginning of its stack.", say::task_name(t))).collect::<Vec<_>>();
            a.warns.extend(over);
        }
    }
    a.spoiled = spoiled(c, p, &a);
    if let Some(why) = a.spoiled.clone() {
        let none = Calls::none(&why);
        for t in a.tasks.iter_mut().flat_map(|t| &mut t.all).filter(|t| t.running && !t.calls.all.is_empty()) {
            (t.calls, t.vars) = (none.clone(), vec![]);
        }
        if !a.calls.all.is_empty() {
            a.calls = none;
        }
        if let Some(pc) = &mut a.pc {
            pc.means = "The registers that the fault saved may be wrong, and this pc is one of them.".into();
        }
        if let Some(lr) = &mut a.lr {
            lr.means = "The registers that the fault saved may be wrong, and this lr is one of them.".into();
        }
        a.warns.push(format!("The place and the call stack are not proven: {why}."));
    }
    if let Some(p) = p {
        let loose = vars::unproven(c, p, a.tasks.as_ref());
        a.vars = a.calls.all.iter().map(|s| vars::of(c, p, s, &loose, &a.differs)).collect();
        for (at, long) in loose {
            // What a file with the program itself shows is said with the build.
            if flash::range(p).is_some_and(|(from, to)| u64::from(at) < to && from < u64::from(at) + long) {
                continue;
            }
            // The stack is what the words are taken from when it is in this file. msp and psp name only saved registers.
            let stack = c.code_sp.or(c.stack.first().and_then(|w| w.at)).filter(|v| *v >= at && u64::from(*v - at) < long);
            let pointers = if c.code_sp.is_none() && stack.is_some() { "msp and psp, as the debugger prints them, or " } else { "" };
            a.remarks.push(format!("Nothing shows that the RAM file at {at:#010x} is of this crash and begins at that address, so what was read from it is not proven. Add {pointers}words of its memory with their addresses to the text: in GDB, x/32xw {:#010x} prints them. At least two of them have to be different and not 0.", stack.unwrap_or(at)));
        }
    }
    missing(c, p, &mut a);
    a.line = headline(c, &a);
    a
}

/// The crash without its kind of fault, when the software itself gave the number that names it. With ARCH_EXCEPT Zephyr runs an
/// SVC, and takes the number from the r0 that this saved (`hard_fault` in `arch/arm/core/cortex_m/fault.c`). Such a number can be any.
fn by_software(c: &Crash, p: Option<&Program>) -> Option<Crash> {
    let denied = coredump::denied(c).is_some();
    let n = c.reason.filter(|n| (denied || c.by_words.contains(&Reg::Cfsr)) && c.get(Reg::R(0)) == Some(*n))?;
    let before = (c.get(Reg::Pc)? & !1).checked_sub(2)?;
    if p?.half(before)? >> 8 != 0xdf {
        return None;
    }
    let mut c = c.clone();
    // A value of the register itself stays.
    if c.by_words.remove(&Reg::Cfsr) {
        c.regs.remove(&Reg::Cfsr);
    }
    c.careful.push(format!("The software gave the number {n} itself: right before pc is an SVC instruction, and r0 has that number. So it does not show a fault of the processor. Look for the ARCH_EXCEPT at this place in your code."));
    Some(c)
}

/// Why the registers that the fault saved may be wrong, as a part of a sentence. None when nothing speaks against them, or when a
/// fault bit says it already.
///
/// The number in a core dump of Zephyr names one fault. An error while the registers were saved can be behind it
/// (`coredump::by_reason`), and then pc and lr are old bytes of the stack. So they count only when they fit the program.
fn spoiled(c: &Crash, p: Option<&Program>, a: &Answer) -> Option<String> {
    let n = c.reason?;
    if n == coredump::OVERFLOW {
        return Some("the stack overflowed, so the registers that were saved on it may be wrong".into());
    }
    let has = |k: Pc| a.bits.iter().any(|b| b.pc == k);
    if a.live || has(Pc::NoFrame) {
        return None;
    }
    let (pc, lr, xpsr) = (c.get(Reg::Pc)? & !1, c.get(Reg::Lr)?, c.get(Reg::Xpsr)?);
    let thread = xpsr & 0x1ff == 0;
    let odd = || {
        // Without the Thumb bit the processor gives exactly this one fault.
        if xpsr >> 24 & 1 == 0 && !a.bits.iter().any(|b| b.name == "INVSTATE") {
            return Some("the Thumb bit of the saved xPSR is 0".to_string());
        }
        // What does not fit an ELF that is in doubt is said with the build.
        let p = p.filter(|_| matches!(a.build, Build::Same | Build::Unproven))?;
        if !has(Pc::Target) && !matches!(p.at(pc), At::Instruction | At::Code) {
            return Some(format!("the saved pc {pc:#010x} is not at an instruction of this ELF"));
        }
        // A compiler may use lr for other values once it is on the stack. Then the stack has the caller.
        let returns = lr & 1 == 1 && !is_exc_return(lr) && p.call_before(lr).is_some();
        if !returns && lr != u32::MAX && !(is_exc_return(lr) && !thread) && a.calls.all.len() < 2 {
            return Some(format!("the saved lr {lr:#010x} is not a return address in this ELF"));
        }
        let t = a.tasks.iter().flat_map(|t| &t.all).find(|t| t.running && thread)?;
        let sp = c.code_sp.or(t.sp)?;
        // The eight registers lie right below the stack pointer.
        let outside = t.start.is_some_and(|start| sp.checked_sub(32).is_none_or(|from| from < start)) || t.end.is_some_and(|end| sp > end);
        outside.then(|| format!("the saved registers lie below {sp:#010x}, outside of the stack of the task {}", say::task_name(t)))
    };
    odd().map(|why| format!("{why}, so what the fault saved may be wrong"))
}

/// The mode that a fault came from when lr is an EXC_RETURN and nothing says that it is the one of the fault. None when it is
/// not certain that a handler was running.
fn from_a_handler(lr: u32, c: &Crash) -> Option<String> {
    let x = c.get(Reg::Xpsr);
    // 3 to 7 can be the number of the fault handler itself, when xPSR was read in it.
    let running = x.filter(|x| !matches!(x & 0x1ff, 3..=7)).and_then(bits::exception);
    let (why, whose) = match running {
        Some(e) => (format!("The exception number in xPSR shows that the handler of {e} was running"), format!("the EXC_RETURN of {e}")),
        // In thread mode xPSR has the number 0. With such an lr one of the two is wrong.
        None if c.lr_saved && x.is_none_or(|x| x & 0x1ff != 0) => ("The stacked lr is an EXC_RETURN, so a handler was running".into(), "the EXC_RETURN of the interrupt that was taken".into()),
        None => return None,
    };
    // DDI 0403E, B1.3.1 and table B1-1: in handler mode the processor uses the main stack pointer.
    Some(format!("The fault came from handler mode, and the exception frame is on the main stack (MSP). {why}, and a handler always uses the main stack. lr = {lr:#010x} is {whose}, not of the fault. The fault's own EXC_RETURN is not printed."))
}

fn faults(c: &Crash, a: &mut Answer) {
    let given = [Reg::Cfsr, Reg::Hfsr, Reg::Sfsr].iter().any(|r| c.regs.contains_key(r));
    if let Some(x) = a.arch.filter(|x| !x.tells()) {
        if given && [Reg::Cfsr, Reg::Hfsr, Reg::Sfsr].iter().any(|r| c.get(*r).is_some_and(|v| v != 0)) {
            a.warns.push(format!("A {} has no CFSR and no HFSR. The values in the text are from a different processor, or were not read from these registers. They were not used.", x.name()));
        }
        a.remarks.push(format!("A {} does not report the type of fault. Every fault there is a HardFault.", x.name()));
        return;
    }
    for (r, of) in [(Reg::Cfsr, Status::Cfsr), (Reg::Hfsr, Status::Hfsr), (Reg::Sfsr, Status::Sfsr)] {
        let Some(v) = c.get(r) else { continue };
        let (set, unknown) = bits::set(of, v, a.arch);
        a.bits.extend(set);
        if !unknown.is_empty() {
            let n = unknown.iter().map(u8::to_string).collect::<Vec<_>>().join(", ");
            a.warns.push(format!("{} = {v:#010x} has bit {n} set, which is reserved on this processor. Check that the number was copied correctly.", of.name()));
        }
    }
    let has = |n: &str| a.bits.iter().any(|b| b.name == n);
    let kinds = a.bits.iter().filter(|b| b.pc != Pc::Flag && b.of != Status::Hfsr).count();
    if let Some(n) = c.reason.filter(|n| *n != coredump::OVERFLOW && c.by_words.contains(&Reg::Cfsr)) {
        a.warns.push(format!("The core dump has no CFSR and no HFSR. The kind of fault is from the number {n} that Zephyr gave it. That is one fault: any further fault bits, and the fault address, are not in the dump. So it does not rule out that saving the registers failed too."));
    } else if !c.by_words.is_empty() {
        a.warns.push(format!("The text gives no value for {}. The bits were decoded from the fault messages in the text.", c.by_words.iter().map(|r| r.name()).collect::<Vec<_>>().join(" and ")));
    }
    if let Some(why) = coredump::denied(c) {
        a.warns.push(format!("The kind of fault is not known: {why}."));
    }
    if has("FORCED") && kinds == 0 {
        a.warns.push(if c.regs.contains_key(&Reg::Cfsr) { "HFSR shows an escalated fault, but no CFSR bit is set. CFSR may have been cleared before it was read.".into() } else { "HFSR shows an escalated fault. CFSR would show which one, but it was not found in the text. Add the value of CFSR.".to_string() });
    }
    if c.get(Reg::Cfsr) == Some(0) && c.get(Reg::Hfsr) == Some(0) {
        a.warns.push("CFSR and HFSR are both 0. They show no fault: either there was none, or the registers were cleared before they were read.".into());
    }
    if kinds > 1 {
        a.warns.push(format!("{kinds} fault bits are set. They are sticky until software clears them, so some may come from an earlier fault."));
    }
    if has("PRECISERR") && has("IMPRECISERR") {
        a.warns.push("A precise and an imprecise bus fault are both set. The stacked pc belongs to the precise one.".into());
    }
    if has(STKOF) && a.arch.is_none() {
        a.remarks.push("STKOF exists only on Armv8-M, for example on a Cortex-M33.".into());
    }
}

fn addresses(c: &Crash, p: Option<&Program>, a: &mut Answer) {
    if a.arch.is_some_and(|x| !x.tells()) {
        return;
    }
    let sets = |names: &[&str]| a.bits.iter().any(|b| names.contains(&b.name));
    let mut out = vec![];
    for (r, flag, status, from) in [(Reg::Mmfar, "MMARVALID", Reg::Cfsr, &["DACCVIOL", "MLSPERR"][..]), (Reg::Bfar, "BFARVALID", Reg::Cfsr, &["PRECISERR", "LSPERR"][..]), (Reg::Sfar, "SFARVALID", Reg::Sfsr, &["AUVIOL", "LSPERR"][..])] {
        let (name, value) = (r.name(), c.get(r));
        let shown = value.map_or(String::new(), |v| format!("{v:#010x}"));
        if !c.regs.contains_key(&status) {
            if value.is_some() {
                out.push(Fact { name, value: shown, text: format!("Whether this is the fault address cannot be determined: {} was not found in the text. Add its value.", status.name()), sure: None });
            }
        } else if !sets(&[flag]) && c.by_words.contains(&status) && !c.clear.contains(flag) {
            if let Some(v) = value {
                out.push(Fact { name, value: shown, text: format!("The text does not show whether this address is valid: it gives no value for {} and does not name {flag}. If it is valid: {}", status.name(), about(v, c, p)), sure: None });
            }
        } else if !sets(&[flag]) {
            if value.is_some() {
                out.push(Fact { name, value: shown, text: format!("Not the address of this fault. {flag} is not set, so ignore this value."), sure: Some(false) });
            }
        } else if let Some(v) = value {
            let mut t = about(v, c, p);
            let sure = sets(from) && !c.twice.contains(&r);
            if !sets(from) {
                t = format!("{flag} is set, but no fault bit that goes with an address is set. The address may be from an earlier fault. {t}");
            }
            out.push(Fact { name, value: shown, text: t, sure: sure.then_some(true) });
        } else {
            out.push(Fact { text: format!("{flag} is set, so {name} holds the fault address, but {name} was not found in the text. Add its value."), name, value: shown, sure: None });
        }
    }
    a.addresses = out;
}

/// What can be said of a data address that could not be reached.
fn about(v: u32, c: &Crash, p: Option<&Program>) -> String {
    // The regions are those of the architecture. Only the ELF knows something of this one program, and nobody here knows
    // the chip.
    let mut t = vec![format!("By the Cortex-M address map it is in {}", region(v))];
    let here = p.map(|p| p.at(v & !1));
    if let Some((n, o)) = p.and_then(|p| p.object(v)) {
        t.push(format!("in this ELF that is {n} + {o}"));
    } else if let Some(At::Part(n)) = &here {
        t.push(format!("in this ELF it is in section {n}"));
    } else if here.as_ref().is_some_and(|h| *h != At::Nowhere) {
        t.push("in this ELF it is in the code".into());
    } else if matches!(v, 0..0x4000_0000 | 0x6000_0000..0xa000_0000) {
        t[0] += if here.is_some() { ". No section of this ELF is there, and whether this chip has memory there was not checked" } else { ". Whether this chip has memory there was not checked" };
    }
    if v < 0x1000 {
        t.push("an address this low often means a null pointer plus a struct or array offset".into());
    }
    let near: Vec<String> = c.regs.iter().filter_map(|(r, x)| match r { Reg::R(_) if *x > 0xfff && v >= *x && v - x < 0x1000 => Some(if v == *x { format!("{} has the same value", r.name()) } else { format!("it is {} + {:#x}", r.name(), v - x) }), _ => None }).take(3).collect();
    t.extend(near);
    if let Some(s) = as_text(v) {
        t.push(format!("its four bytes are the ASCII text \"{s}\", which can happen when a string overwrites a pointer"));
    }
    t.join("; ") + "."
}

/// Four bytes that are all letters, digits or common signs, in the order in which they lie in memory.
fn as_text(v: u32) -> Option<String> {
    let b = v.to_le_bytes();
    let fine = |b: &u8| b.is_ascii_alphanumeric() || b" .,:;-_/=%!?".contains(b);
    (b.iter().all(fine) && b.iter().filter(|b| b.is_ascii_alphanumeric()).count() >= 3).then(|| String::from_utf8_lossy(&b).into_owned())
}

fn build(c: &Crash, p: Option<&Program>, a: &mut Answer) {
    let Some(p) = p else { return };
    (a.build, a.build_text) = match (c.build_id.as_str(), p.build_id.as_str()) {
        ("", "") => (Build::Unproven, "Nothing proves that this ELF is the program that ran. It has no build ID. Link with --build-id and print the ID along with the registers, so that the two can be compared.".into()),
        ("", id) => (Build::Unproven, format!("Nothing proves that this ELF is the program that ran. Its build ID is {id}. If the device can print its own, add it to the text as \"build id: ...\".")),
        (id, "") => (Build::Unproven, format!("The text has the build ID {id}, but this ELF has none, so they cannot be compared. Nothing proves that it is the program that ran.")),
        (x, y) if x == y => (Build::Same, format!("The build IDs match: {y}.")),
        (x, y) if y.starts_with(x) => (Build::Same, format!("The first {} digits of the build ID match: {y}.", x.len())),
        (x, y) => (Build::Other, format!("This is a different build. The crash has build ID {x}, and this ELF has {y}. No function or line is shown. Select the ELF of the build that crashed.")),
    };
    let says = flash::says(c, p);
    a.differs = flash::differs(c, p);
    a.warns.extend(a.differs.text(matches!(says, Says::Same(_))));
    match (a.build, says) {
        (Build::Unproven, Says::Nothing) => a.build_text += " Or read out the program memory of the chip: a file of it is compared with this ELF.",
        (Build::Unproven, Says::Open(t)) => a.build_text += &format!(" {t}"),
        // The crash names a build, and this ELF does not say that it is that one. The memory is read later than the crash.
        (Build::Unproven, Says::Same(t)) if !c.build_id.is_empty() => {
            a.build_text = format!("The text has the build ID {}, and this ELF has none, so they cannot be compared. {t} But the crash may be from the build with that ID, and the chip may have been programmed since. Select the ELF that has this build ID. If the text is not a build ID of the linker but, for example, a version or a commit, remove that line from the text.", c.build_id);
        }
        (Build::Unproven, Says::Same(t)) => (a.build, a.build_text, a.by_memory) = (Build::Same, t, true),
        (Build::Unproven, Says::Other(t)) => (a.build, a.build_text) = (Build::Other, format!("{t} No function or line is shown. Select the ELF of the build that crashed.")),
        // The text has the right ID, and the chip has another program.
        (Build::Same, Says::Other(t)) | (Build::Same | Build::Unproven, Says::Doubt(t)) => {
            a.build = Build::Doubtful;
            a.signs.push(t);
        }
        (Build::Same, Says::Same(t)) => a.build_text += &format!(" {t}"),
        _ => {}
    }
}

fn places(c: &Crash, p: Option<&Program>, sources: &[PathBuf], a: &mut Answer) {
    let p = p.filter(|_| a.build != Build::Other);
    let pc = c.get(Reg::Pc);
    let lr = c.get(Reg::Lr);
    // The stack without the frame that the processor saved, which has the same eight words.
    let frame: Vec<Option<u32>> = [Reg::R(0), Reg::R(1), Reg::R(2), Reg::R(3), Reg::R(12), Reg::Lr, Reg::Pc, Reg::Xpsr].iter().map(|r| c.get(*r)).collect();
    let is_frame = pc.is_some() && lr.is_some() && c.stack.len() >= 8 && frame.iter().zip(&c.stack).all(|(r, w)| r.is_none_or(|r| r == w.value));
    let skip = if !is_frame { 0 } else if c.get(Reg::ExcReturn).is_some_and(|v| v & 0x10 == 0) { 26 } else { 8 };
    let calls: Vec<(String, u32, Call)> = p.map_or(vec![], |p| c.stack.iter().enumerate().skip(skip).filter(|(_, w)| w.value & 1 == 1 && !is_exc_return(w.value)).filter_map(|(i, w)| Some((w.at.map_or_else(|| format!("word {}", i + 1), |a| format!("{a:#010x}")), w.value, p.call_before(w.value)?))).collect());
    let unsure = calls.iter().any(|c| !c.2.sure);
    a.more = calls.len().saturating_sub(MOST_MAYBE);

    let lr_call = p.zip(lr).filter(|(_, v)| v & 1 == 1 && !is_exc_return(*v)).and_then(|(p, v)| p.call_before(v));
    // A call is looked up at the call, and what is no call just before the address that lr has.
    let mut ask: Vec<u32> = vec![pc.unwrap_or(0) & !1, lr_call.map_or_else(|| (lr.unwrap_or(0) & !1).saturating_sub(2), |c| c.at), lr_call.and_then(|c| c.to).unwrap_or(0)];
    ask.extend(calls.iter().take(MOST_MAYBE).map(|c| c.2.at));
    let found = p.map(|p| p.places(&ask));
    let at = |i: usize| found.as_ref().map(|f| f[i].clone());
    let name = |p: &Option<Place>| p.as_ref().and_then(|p| p.function.as_ref()).map(|f| f.0.clone());
    let inner = lr.is_some_and(is_exc_return);
    // A fault inside of HardFault stops the processor for good and saves nothing, so a saved xPSR does not have the number 3.
    // The same when a function that the handler called goes back into it.
    let into = name(&at(1)).filter(|n| lr_call.is_some() && is_handler(n));
    a.live = !c.saved && pc.is_some() && (c.get(Reg::Xpsr).is_some_and(|x| x & 0x1ff == 3) || into.is_some());

    if let Some(v) = pc {
        let place = at(0).filter(|p| p.function.is_some() || !p.frames.is_empty());
        let (mut remarks, mut signs) = (vec![], vec![]);
        if is_exc_return(v) {
            remarks.push("This is an EXC_RETURN value, not an address.".into());
        } else {
            if v & 1 == 1 {
                remarks.push("Its lowest bit only marks Thumb state and is ignored.".into());
            }
            where_is(v & !1, p, &mut remarks, &mut signs);
        }
        remarks.extend(also(&place));
        let words = read::ask_for_words(c.get(Reg::ExcReturn));
        if let Some(n) = name(&place).filter(|n| !c.saved && is_handler(n)) {
            a.live = true;
            a.warns.push(format!("pc is in {n}. If that is the fault handler, these are its own registers, not the stacked ones. {words}"));
        } else if a.live {
            a.warns.push(format!("These look like the fault handler's own registers, not the registers at the crash: {}. {words}", into.map_or_else(|| "xPSR shows that HardFault was running".to_string(), |n| format!("lr returns into {n}"))));
        } else if inner && !c.saved {
            a.warns.push(format!("lr is an EXC_RETURN. Either the fault occurred in a handler that had not made a call yet, or these are the fault handler's own registers, and pc is a place in that handler. In that case: {words}"));
        }
        a.signs.extend(signs);
        let lines = place.as_ref().and_then(|x| source(x.frames.first()?, p?, sources));
        a.pc = Some(Spot { name: "pc".into(), value: v, means: if a.live { "Most likely a place in the fault handler, where the registers were read, not the place of the crash.".into() } else { pc_means(a) }, place, remarks, lines });
    }
    if let Some(v) = lr {
        let mut remarks = vec![];
        let place = at(1).filter(|p| !inner && (p.function.is_some() || !p.frames.is_empty()));
        let own = name(&at(0));
        let means = if inner {
            "This is an EXC_RETURN value, not a return address.".to_string()
        } else if v == u32::MAX {
            "The reset value of lr. No call had been made yet.".into()
        } else if let Some(k) = lr_call {
            remarks.extend(also(&place));
            if !k.sure {
                remarks.push(UNSURE.into());
            }
            let begins = |p: Option<Place>| p.and_then(|p| Some(p.address - p.function.as_ref()?.1));
            let goes_to = name(&at(2)).filter(|_| k.to.is_some());
            let here = goes_to.is_some() && own == goes_to && begins(at(0)) == begins(at(2));
            a.called = here && k.sure && k.to == begins(at(0));
            let same = own.is_some() && own == name(&place);
            // What is known about lr is one sentence: a caller is not named first and taken back below.
            match goes_to {
                Some(n) if here => remarks.push(format!("That call goes to {n}, and pc is in that function.")),
                Some(n) if same => remarks.push(format!("That call goes to {n}, and pc is not in that function. Most likely it has already returned.")),
                Some(n) if own.is_none() => remarks.push(format!("That call goes to {n}.")),
                _ => {}
            }
            match name(&at(2)).filter(|_| k.to.is_some() && own.is_some() && !here) {
                _ if same => "The last call made by this same function. It does not show the caller.".into(),
                Some(n) => format!("lr returns to just after a call to {n}, but pc is not in that function. Most likely that call has already returned, and lr does not show the caller. It does only if that function jumped to the one at pc without a call of its own (tail call)."),
                None => "lr returns to just after this call. This is the caller, unless the function at pc had already made a call of its own.".into(),
            }
        } else if p.is_some() {
            let mut found = vec![];
            if v & 1 == 0 {
                found.push("Its lowest bit is 0, but a return address has it set".to_string());
            } else if matches!(p.map(|p| p.at(v & !1)), Some(At::Nowhere | At::Part(_))) {
                found.push("It does not point to code in this ELF".into());
            } else if p.map(|p| p.at(v & !1)) == Some(At::Code) {
                found.push(format!("The bytes before it are not a call. {UNSURE}").trim_end_matches('.').into());
            } else {
                found.push("This ELF has no call right before this address".into());
                a.signs.push(format!("lr = {v:#010x} does not follow a call in this ELF. That is a sign of a different build, unless the compiler was using lr for something else at that point."));
            }
            format!("Not a return address in this ELF. {}. Compilers also use lr for other values.", found.join(" "))
        } else {
            "The return address of a call, with the lowest bit set for Thumb. The call is right before it.".into()
        };
        let place = place.filter(|_| lr_call.is_some() || p.is_none());
        let lines = place.as_ref().and_then(|x| source(x.frames.first()?, p?, sources));
        a.lr = Some(Spot { name: "lr".into(), value: v, place, means, remarks, lines });
    }
    a.maybe = calls.into_iter().take(MOST_MAYBE).enumerate().map(|(i, (name, value, _))| Spot { name, value, place: at(i + 3), means: "Possible caller, not confirmed.".into(), remarks: vec![], lines: None }).collect();
    if unsure && !a.maybe.is_empty() {
        a.warns.push(format!("{UNSURE} So more of the possible callers from the stack may not be calls at all."));
    }
    // A build ID is printed by the chip that crashed. The program memory is read later, maybe from a chip with a new program.
    if !a.signs.is_empty() && (a.build == Build::Unproven || a.by_memory) {
        if a.by_memory {
            a.by_memory = false;
            a.build_text += " But something in the crash does not fit this ELF, so the chip may have been programmed again before it was read out.";
        }
        a.build = Build::Doubtful;
    }
}

/// Whether a function is a fault handler, by its name.
pub fn is_handler(name: &str) -> bool {
    // "default" has "fault" in it.
    let n = name.to_lowercase().replace('_', "");
    n.contains("defaulthandler") || n.replace("default", "").contains("fault")
}

const UNSURE: &str = "This ELF is stripped, or has no symbols for this code, so the start of each instruction cannot be determined for certain.";

/// "Also called ADC_Handler and 2 more": every handler that nobody wrote has the name of one loop, and an interrupt that
/// never came must not be looked for.
fn also(p: &Option<Place>) -> Option<String> {
    let n = &p.as_ref()?.also;
    let more = if n.len() > 1 { format!(" and {} more", n.len() - 1) } else { String::new() };
    Some(format!("This code also has the name {}{more}. The address does not show which of the names applies.", n.first()?))
}

/// The text of the registers as it was last loaded from a file or saved in a report. A dump holds memory, so it is never
/// stored without being asked: instead a person is asked before typed text is lost.
#[derive(Debug, Default)]
pub struct Kept(String);

impl Kept {
    pub fn keep(&mut self, text: &str) {
        self.0 = text.into();
    }

    /// Whether this text exists only here.
    pub fn would_lose(&self, text: &str) -> bool {
        !text.trim().is_empty() && text != self.0
    }
}

/// What is odd about the place that pc points to.
fn where_is(v: u32, p: Option<&Program>, remarks: &mut Vec<String>, signs: &mut Vec<String>) {
    let outside = |what: &str| {
        let more = match v {
            0..0x100 => "A call through a null function pointer ends up near here.",
            0x2000_0000..0x4000_0000 => "This is RAM. Code runs there only if the program copies it there.",
            0..0x2000_0000 => "Unused flash is erased and reads as FF. A bootloader or a second program could also be there.",
            0x6000_0000..0xa000_0000 => "Code can run there. Some chips have their external flash there.",
            _ => "No code is expected there.",
        };
        format!("{what} By the Cortex-M address map it is in {}. {more}", region(v))
    };
    let Some(p) = p else {
        if !(0x100..0x2000_0000).contains(&v) {
            remarks.push(outside("").trim_start().into());
        }
        return;
    };
    match p.at(v) {
        At::Instruction | At::Code => match p.half(v) {
            Some(h) if h >> 8 == 0xde || (h & 0xfff0 == 0xf7f0 && p.half(v + 2).is_some_and(|h| h >> 12 == 0xa)) => remarks.push("The ELF has a UDF instruction there, which is undefined on purpose. Compilers and panic handlers put it where a program must not continue.".into()),
            Some(h) if h >> 8 == 0xbe => remarks.push("The ELF has a breakpoint instruction (BKPT) there.".into()),
            Some(0xffff) => remarks.push("The ELF has only FF bytes there, like erased flash.".into()),
            _ => {}
        },
        At::Inside => signs.push(format!("pc = {v:#010x} is in the middle of an instruction of this ELF. A processor does not stop there. That is a sign of a different build, or of a jump to a wrong address.")),
        At::Constants => signs.push(format!("pc = {v:#010x} is in constant data between the functions of this ELF, not in an instruction. That is a sign of a different build, or of a jump to a wrong address.")),
        At::Part(n) => remarks.push(outside(&format!("It points into {n}, which does not hold code."))),
        At::Nowhere => remarks.push(outside("It is outside every section of this ELF.")),
    }
}

fn pc_means(a: &Answer) -> String {
    let has = |k: Pc| a.bits.iter().any(|b| b.pc == k);
    if a.stopped.is_some() {
        "The code that was running when Zephyr stopped it.".into()
    } else if a.arch.is_some_and(|x| !x.tells()) {
        "If the fault is tied to an instruction, this is that instruction.".into()
    } else if has(Pc::NoFrame) {
        "The registers were not stacked correctly. This pc may be wrong.".into()
    } else if has(Pc::Here) {
        "The faulting instruction.".into()
    } else if has(Pc::Target) {
        "The address the processor tried to execute. The jump that led here is somewhere else. lr may show where.".into()
    } else if has(Pc::Later) {
        "Not the faulting instruction. The fault happened some instructions earlier, possibly in a function that has already returned.".into()
    } else if a.bits.is_empty() {
        "Without CFSR, the meaning of this pc cannot be determined. Add the value of CFSR.".into()
    } else {
        "The code that was running. The manual does not tie this pc to the fault.".into()
    }
}

fn missing(c: &Crash, p: Option<&Program>, a: &mut Answer) {
    let tells = a.arch.is_none_or(Arch::tells);
    for (r, why) in [(Reg::Cfsr, "the type of fault"), (Reg::Hfsr, "whether another fault escalated to this hard fault")] {
        if tells && a.stopped.is_none() && !c.regs.contains_key(&r) {
            a.missing.push(format!("{} was not found in the text. It shows {why}.", r.name()));
        }
    }
    for (r, why) in [(Reg::Pc, "where the program was"), (Reg::Lr, "the return address of the last call")] {
        if !c.regs.contains_key(&r) {
            a.missing.push(format!("The stacked {} was not found in the text. It shows {why}.", r.name()));
        }
    }
    match p {
        None => a.missing.push("No ELF was selected, so no function or line can be shown.".into()),
        Some(p) => a.missing.extend(p.notes.iter().cloned()),
    }
    if c.stack.is_empty() {
        a.missing.push("No stack dump was found in the text. Adding one could show more of the call stack.".into());
    }
    a.missing.extend([&a.pc, &a.lr].into_iter().flatten().filter_map(|s| Some(format!("{}: {}", s.name, s.place.as_ref().map(|p| &p.why).filter(|w| !w.is_empty())?))));

    let has = |n: &str| a.bits.iter().any(|b| b.name == n);
    a.not.push("The root cause. The bits show what the processor rejected, not what led to it.".into());
    if has("IMPRECISERR") && !has("PRECISERR") {
        a.not.push("Which load or store it was. If you can reproduce the crash on a Cortex-M4, set DISDEFWBUF in ACTLR. It makes these faults precise but slows the code down (ST PM0214 Rev 10, ACTLR).".into());
    }
    if a.pc.as_ref().is_some_and(|p| p.place.is_some()) && a.bits.iter().any(|b| b.pc == Pc::Here) {
        a.not.push("That the bug is in this line. The bad value may come from elsewhere: a buffer overrun, a use after free, another task.".into());
    }
    if let Some(e) = c.get(Reg::Xpsr).and_then(bits::exception).filter(|_| p.is_some() && !a.calls.all.iter().any(|s| s.how == How::Interrupted)) {
        a.not.push(format!("Which code the handler of {e} interrupted. An interrupt is not a call, so that code is not listed here."));
    }
    if !a.open().is_empty() {
        a.not.push("That the possible call stack is correct. Old return addresses stay on the stack until they are overwritten.".into());
    }
}

/// Whether a file belongs to the compiler, its libraries, CMSIS or a package that was downloaded, by its folders.
fn is_library(file: &str) -> bool {
    let f = file.replace('\\', "/").to_lowercase();
    let mut parts: Vec<&str> = f.split('/').collect();
    let name = parts.pop().unwrap_or("");
    let folder = |p: &&str| matches!(*p, "newlib" | "libgcc" | "picolibc" | "cmsis" | "cmsis_5" | "cmsis_6") || ["newlib-", "picolibc-", "gcc-arm-none-eabi-"].iter().any(|x| p.strip_prefix(x).is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit())));
    ["/rustc/", "/rust/deps/"].iter().any(|x| f.starts_with(x))
        || ["/rustlib/src/", "registry/src/index.crates.io-", "registry/src/github.com-", "cargo/git/checkouts/", "/arm-none-eabi/include/", "/lib/gcc/", "lib/builtins/"].iter().any(|x| f.contains(x))
        || parts.iter().any(folder)
        || ["core_cm", "cmsis_"].iter().any(|x| name.strip_prefix(x).is_some_and(|v| v.ends_with(".h") && (*x == "cmsis_" || v.starts_with(|c: char| c.is_ascii_digit()))))
}

/// When pc lies in a library, or in code without a line: the nearest function that does not. First the functions that the
/// place was inlined in, then the call at lr, then the calls from the stack. Only the first is certain, and lr when the call
/// there goes to the function of pc.
fn nearest(a: &Answer, at: &Place) -> Option<String> {
    let own = |p: &Place| p.frames.iter().find(|f| f.line > 0 && !is_library(&f.file)).map(Frame::text);
    if at.frames.first().is_some_and(|f| f.line > 0 && !is_library(&f.file)) {
        return None;
    }
    if let Some(f) = own(at) {
        return Some(format!("inlined into {f}"));
    }
    // Without a saved frame lr is no more of the crash than pc is, and inside the handler they are both the handler's own.
    if a.live || a.spoiled.is_some() || a.bits.iter().any(|b| b.pc == Pc::NoFrame) {
        return None;
    }
    let of = |s: &Spot| s.place.as_ref().and_then(own);
    match a.lr.as_ref().and_then(of) {
        Some(f) if a.called => Some(format!("called from {f}")),
        f => Some(format!("possibly called from {}", f.or_else(|| a.maybe.iter().find_map(of))?)),
    }
}

fn headline(c: &Crash, a: &Answer) -> String {
    if c.is_empty() {
        return "No registers found in the text.".into();
    }
    let kinds: Vec<&str> = a.bits.iter().map(|b| b.short).filter(|s| !s.is_empty()).collect();
    let mut t = match (kinds.is_empty(), a.arch.is_some_and(|x| !x.tells())) {
        (true, _) if a.stopped.is_some() => a.stopped.unwrap_or_default().to_string(),
        (_, true) => "Hard fault. This processor does not report the type".to_string(),
        (true, _) if a.bits.is_empty() => "Fault type unknown".into(),
        (true, _) => "Hard fault, type unknown".into(),
        _ if kinds.len() > 2 => format!("{}; and {} more", kinds[0], kinds.len() - 1),
        _ => kinds.join("; "),
    };
    if let Some(why) = a.stopped.filter(|_| !kinds.is_empty() && c.reason == Some(coredump::OVERFLOW)) {
        t = format!("{why}; {t}");
    }
    if let Some(f) = a.addresses.iter().find(|f| f.sure == Some(true)) {
        t += &format!(", address {}", f.value);
    }
    if let Some(p) = a.pc.as_ref() {
        let sure = !a.live && a.spoiled.is_none() && a.bits.iter().any(|b| b.pc == Pc::Here) && !a.bits.iter().any(|b| b.pc == Pc::NoFrame);
        t += &match &p.place {
            Some(x) if sure => format!(", in {}", x.first()),
            Some(x) => format!(". pc is in {}", x.first()),
            None => format!(". pc is {:#010x}", p.value),
        };
        if let Some(f) = p.place.as_ref().and_then(|x| nearest(a, x)) {
            t += &format!(", {f}");
        }
    }
    // With the ELF of a different build every name in this line is wrong, so the doubt is in the same line.
    t + match a.build {
        Build::Unproven => ". Build not proven.",
        Build::Doubtful => ". May be a different build.",
        Build::Other => ". Different build.",
        Build::NoElf | Build::Same => ".",
    }
}

/// A few lines of the source, when the file is on this computer. The ELF names a path, so only files that look like
/// source are opened, and none over the network.
fn source(f: &Frame, p: &Program, folders: &[PathBuf]) -> Option<Lines> {
    const KINDS: [&str; 14] = ["c", "h", "cpp", "cc", "cxx", "hpp", "hh", "hxx", "inl", "ipp", "s", "asm", "rs", "ino"];
    let plain = f.file.replace('\\', "/");
    if f.line == 0 || !KINDS.contains(&plain.rsplit('.').next()?.to_lowercase().as_str()) {
        return None;
    }
    let parts: Vec<&str> = plain.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
    // With its name alone it could be another file: every project has a main.c.
    let ends = parts.len().saturating_sub(1).max(1);
    let near: Vec<&Path> = p.path.iter().flat_map(|p| p.ancestors().skip(1).take(4)).collect();
    let direct = (!plain.starts_with("//")).then(|| PathBuf::from(&plain)).filter(|p| p.is_absolute());
    // The longest end of the path that is found under a folder: the project may have been moved since.
    let below = folders.iter().map(PathBuf::as_path).chain(near).flat_map(|d| (0..ends).map(move |i| (d, i))).filter(|(_, i)| !parts[*i..].contains(&"..")).map(|(d, i)| d.join(parts[i..].join("/")));
    let path = direct.into_iter().chain(below).find(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() < 8 << 20))?;
    let newer = std::fs::metadata(&path).ok()?.modified().ok().zip(p.modified).is_some_and(|(s, e)| s > e);
    let text = String::from_utf8_lossy(&std::fs::read(&path).ok()?).into_owned();
    let first = f.line.saturating_sub(4).max(1);
    let lines: Vec<String> = text.lines().skip(first as usize - 1).take((f.line - first) as usize + 4).map(|l| l.replace('\t', "    ").chars().take(200).collect()).collect();
    (lines.len() > (f.line - first) as usize).then_some(Lines { path, first, hit: f.line, text: lines, newer })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sample with one thing of its places changed: pc in read_sensor inlined in temperature, lr in show_all, and
    /// Reset_Handler on the stack.
    fn line(change: impl Fn(&mut Answer)) -> String {
        let p = Program::read("a.elf", include_bytes!("../crash-sample/thermometer.elf").to_vec()).unwrap();
        let c = read::read(sample::TEXT);
        let mut a = look(&c, Some(&p), None, &[]);
        change(&mut a);
        headline(&c, &a).strip_prefix("Precise bus fault on a load or store, address 0x706d6574").unwrap().to_string()
    }

    fn library(s: &mut Option<Spot>, n: usize) {
        for f in s.as_mut().unwrap().place.as_mut().unwrap().frames.iter_mut().take(n) {
            f.file = "/rustc/7f2fc33da6633f5a764ddc263c769b6b2873d167/library/core/src/ptr/mod.rs".into();
        }
    }

    #[test]
    fn a_place_in_a_library_is_named_with_the_nearest_function_that_is_none() {
        assert_eq!(line(|_| ()), ", in read_sensor, main.c:26.");
        assert_eq!(line(|a| library(&mut a.pc, 1)), ", in read_sensor, mod.rs:26, inlined into temperature, main.c:34.");
        assert_eq!(line(|a| library(&mut a.pc, 2)), ", in read_sensor, mod.rs:26, called from show_all, main.c:42.");
        // Prebuilt libraries of C mostly have no lines at all.
        let bare = |a: &mut Answer| a.pc.as_mut().unwrap().place = Some(Place { function: Some(("memcpy".into(), 4)), ..Place::default() });
        assert_eq!(line(bare), ", in memcpy + 4, called from show_all, main.c:42.");
        // lr that may be left from before is only a possible one, and so is what comes from the stack.
        assert_eq!(line(|a| { library(&mut a.pc, 2); a.called = false }), ", in read_sensor, mod.rs:26, possibly called from show_all, main.c:42.");
        assert_eq!(line(|a| { library(&mut a.pc, 2); library(&mut a.lr, 1) }), ", in read_sensor, mod.rs:26, possibly called from Reset_Handler, main.c:55.");
        assert_eq!(line(|a| { library(&mut a.pc, 2); a.lr = None; a.maybe.clear() }), ", in read_sensor, mod.rs:26.");
        // Registers of the handler itself say nothing about who called.
        assert_eq!(line(|a| { library(&mut a.pc, 2); a.live = true }), ". pc is in read_sensor, mod.rs:26.");
    }

    #[test]
    fn files_of_a_library_are_known_by_their_folder() {
        for f in [
            "/rustc/7f2f/library/core/src/ptr/mod.rs",
            "/rustc/7f2f/library\\core\\src\\ptr\\mod.rs",
            "/home/a/.rustup/toolchains/nightly/lib/rustlib/src/rust/library/core/src/ptr/mod.rs",
            "../../../../../../newlib/libc/string/memset.c",
            "/build/reproducible-path/newlib-4.5.0.20241231/build/arm-none-eabi/thumb/v6-m/nofp/../../x.c",
            "../../../../../../libgcc/config/arm/lib1funcs.S",
            "C:\\work\\Drivers\\CMSIS\\Include\\core_cm4.h",
            "core/CMSIS_5/CMSIS/Core/Include/cmsis_gcc.h",
            "inc/core_cm33.h",
            "C:\\Users\\a\\.cargo\\registry\\src\\index.crates.io-6f17d22bba15001f\\cortex-m-0.7.7\\src\\lib.rs",
            "/cargo/registry/src/index.crates.io-6f17d22bba15001f/ryu-1.0.23/src/lib.rs",
            "/home/a/.cargo/git/checkouts/embassy-1/2/src/lib.rs",
            "/opt/gcc-arm-none-eabi-10.3/arm-none-eabi/include/stdlib.h",
            "/usr/lib/gcc/arm-none-eabi/13.2.1/include/arm_acle.h",
            "compiler-rt/lib/builtins/arm/divsi3.S",
        ] {
            assert!(is_library(f), "{f}");
        }
        for f in [
            "",
            "main.c",
            "src/cases.rs",
            "/home/a/library/src/main.rs",
            "library/books.c",
            "/home/a/cmsis_dap_probe/src/main.c",
            "C:\\work\\newlibrary\\main.c",
            "/home/a/rustc/main.rs",
            "registry/src/main.rs",
            "src/core_cmd.c",
            "Core/Src/main.c",
            "/home/a/git/checkouts/app/main.c",
            "/work/build/arm-none-eabi/../src/main.c",
        ] {
            assert!(!is_library(f), "{f}");
        }
    }
}

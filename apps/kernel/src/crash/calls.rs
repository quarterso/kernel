//! The confirmed calls of a crash: each is undone by what the ELF says of its frame (`.debug_frame`), with the registers
//! and the memory of the dump, and each return address has to stand behind a call to the function below it.
//!
//! A register or a word that the dump does not have is not known. It is never taken as zero, and never as the value that it
//! had in the function below. Where one is needed and not known, the confirmed part ends and says so.

use addr2line::gimli::{self, CfaRule, LittleEndian, Register, RegisterRule, UnwindSection};

use super::bits::{Arch, is_exc_return};
use super::program::{At, Call, Place, Program};
use super::read::{Crash, Reg};

/// Calls that are followed.
const MOST: usize = 64;
const SP: usize = 13;
const LR: usize = 14;

/// How a function of the list was left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// It crashed there.
    Crashed,
    /// It made the call to the function below.
    Called,
    /// An exception came, and the handler below ran.
    Interrupted,
    /// The RTOS had given the processor to another task, and this one was to go on there.
    Switched,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub how: How,
    /// The instruction it was at: the one at pc, or the call.
    pub at: u32,
    /// pc in this function. After a call it is where the call returns to.
    pub pc: u32,
    pub sp: Option<u32>,
    /// Where this return address was read from the stack. None: it was in a register.
    pub from: Option<u32>,
    /// r0 to r15 as they were there. None: not known.
    pub regs: [Option<u32>; 16],
    /// What its frame is counted from: the stack pointer of its caller. None: not known.
    pub cfa: Option<u32>,
    pub place: Place,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Calls {
    /// The function that crashed first.
    pub all: Vec<Step>,
    /// It goes back to where the program or the task begins.
    pub whole: bool,
    /// Why the list ends there, as a sentence.
    pub end: String,
}

impl Calls {
    /// No call was looked for, and why.
    pub fn none(why: &str) -> Calls {
        Calls { all: vec![], whole: false, end: format!("No call was confirmed: {why}.") }
    }
}

/// A function's call undone.
struct Up {
    /// What its frame is counted from, which is the stack pointer of the caller.
    cfa: Option<u32>,
    /// The registers of the caller. lr is the return address.
    regs: [Option<u32>; 16],
    /// Where the return address stood.
    from: Option<u32>,
    /// The register that the frame is counted from.
    base: usize,
}

fn add(v: u32, n: i64) -> u32 {
    i64::from(v).wrapping_add(n) as u32
}

/// The caller of the function at `at`, by the ELF's `.debug_frame`.
fn undo(frame: &[u8], at: u32, regs: &[Option<u32>; 16], word: &dyn Fn(u32) -> Option<u32>) -> Result<Up, String> {
    let none = || format!("the ELF does not say how the code at {at:#010x} keeps its return address");
    let odd = || format!("the frame of the code at {at:#010x} is of a kind that is not read");
    let mut section = gimli::DebugFrame::new(frame, LittleEndian);
    section.set_address_size(4);
    let bases = gimli::BaseAddresses::default();
    let mut fits = None;
    let mut entries = section.entries(&bases);
    while let Some(e) = entries.next().map_err(|_| odd())? {
        let gimli::CieOrFde::Fde(part) = e else { continue };
        let fde = part.parse(gimli::DebugFrame::cie_from_offset).map_err(|_| odd())?;
        // A function that the linker threw out keeps its entry, as if it began at 0.
        if fde.initial_address() == 0 || !fde.contains(u64::from(at)) {
            continue;
        }
        if fits.is_some() {
            return Err(format!("the ELF says in two ways how the code at {at:#010x} keeps its return address"));
        }
        fits = Some(fde);
    }
    let fde = fits.ok_or_else(none)?;
    if fde.cie().return_address_register() != Register(LR as u16) {
        return Err(odd());
    }
    let mut ctx = gimli::UnwindContext::new();
    let row = fde.unwind_info_for_address(&section, &bases, &mut ctx, u64::from(at)).map_err(|_| none())?;
    let of = |r: Register| regs.get(usize::from(r.0)).copied().flatten();
    let (cfa, base) = match row.cfa() {
        CfaRule::RegisterAndOffset { register, offset } if usize::from(register.0) < 16 => (of(*register).map(|v| add(v, *offset)), usize::from(register.0)),
        _ => return Err(odd()),
    };
    // A call may change r0 to r3 and r12, so the caller's are not known.
    let mut out = [None; 16];
    let mut from = None;
    for n in (4..12usize).chain([LR]) {
        out[n] = match row.register(Register(n as u16)) {
            None | Some(RegisterRule::SameValue) => regs[n],
            Some(RegisterRule::Offset(o)) => {
                let place = cfa.map(|c| add(c, o));
                if n == LR {
                    from = place;
                }
                place.and_then(word)
            }
            Some(RegisterRule::ValOffset(o)) => cfa.map(|c| add(c, o)),
            Some(RegisterRule::Register(r)) => of(r),
            _ => None,
        };
    }
    out[SP] = cfa;
    Ok(Up { cfa, regs: out, from, base })
}

/// The bytes that an exception puts on the stack, by its EXC_RETURN. None when it cannot be told.
pub(crate) fn frame_size(exc_return: Option<u32>, p: &Program, arch: Option<Arch>) -> Option<u32> {
    let old = matches!(arch, Some(Arch::V6 | Arch::V7));
    match exc_return {
        // Armv8-M can save more registers below these, and the secure state more of the FPU's.
        Some(v) if !old && v & 0x20 == 0 => None,
        Some(v) if v & 0x10 != 0 => Some(32),
        Some(v) if !old && v & 0x40 != 0 => None,
        Some(_) => Some(104),
        None if !p.floats || arch.is_some_and(|a| !a.tells()) => Some(32),
        None => None,
    }
}

/// The word that keeps the stack even to 8 bytes, by bit 9 of the saved xPSR.
fn pad(xpsr: u32) -> u32 {
    if xpsr & 1 << 9 != 0 { 4 } else { 0 }
}

/// The stack pointer of the code that crashed: it lies above the registers that the fault saved.
fn start(c: &Crash, p: &Program, arch: Option<Arch>) -> Result<u32, String> {
    if let Some(sp) = c.code_sp {
        return Ok(sp);
    }
    let at = c.stack.first().and_then(|w| w.at).ok_or("there are no stack words with their addresses, so the stack pointer is not known")?;
    let saved = [Reg::R(0), Reg::R(1), Reg::R(2), Reg::R(3), Reg::R(12), Reg::Lr, Reg::Pc, Reg::Xpsr];
    let fits = saved.iter().enumerate().all(|(i, r)| match (c.get(*r), c.stack.get(i)) {
        (Some(v), Some(w)) => w.value == v && w.at == Some(at.wrapping_add(4 * i as u32)),
        _ => false,
    });
    if !fits {
        return Err("the stack words do not begin with the eight registers that the fault saved, so the stack pointer is not known".into());
    }
    let exc = c.get(Reg::ExcReturn).filter(|_| !c.twice.contains(&Reg::ExcReturn));
    let size = frame_size(exc, p, arch).ok_or("it is not known whether the fault saved the registers of the FPU too, so the stack pointer is not known. The value of EXC_RETURN shows it")?;
    Ok(at.wrapping_add(size + pad(c.get(Reg::Xpsr).unwrap_or(0))))
}

/// Follows the calls from the function that crashed. The caller has to know that the ELF may be used for this dump, and
/// that the registers are those that the fault saved.
pub fn walk(c: &Crash, p: &Program, arch: Option<Arch>) -> Calls {
    let mut all = vec![];
    let end = follow(c, p, arch, &mut all);
    told(p, all, end)
}

/// The calls of a task that did not run. The core has put its first eight registers on the stack at `frame`, and all of them
/// together take `size` bytes there. `kept` is its r4 to r11.
pub(crate) fn of_task(c: &Crash, p: &Program, arch: Option<Arch>, frame: u32, size: Option<u32>, kept: [Option<u32>; 8]) -> Calls {
    let mut regs = [None; 16];
    regs[4..12].copy_from_slice(&kept);
    let mut all = vec![];
    let end = saved(c, p, frame, size, &mut regs).and_then(|pc| {
        all.push(Step { how: How::Switched, at: pc, pc, sp: regs[SP], from: Some(frame.wrapping_add(24)), regs, cfa: None, place: Place::default() });
        climb(c, p, arch, "how much was saved for it is not known, so its stack pointer is not known", &mut all)
    });
    told(p, all, end)
}

/// Where the registers of the interrupted code are, when the core was halted in a handler.
pub(crate) struct Left {
    pub(crate) at: u32,
    /// EXC_RETURN of the handler.
    pub(crate) exc: u32,
    /// r4 to r11 as they were before the handler.
    pub(crate) kept: [Option<u32>; 8],
}

/// Undoes the calls of the handler that the registers of `c` are in, up to where the core had saved the others.
pub(crate) fn left(c: &Crash, p: &Program, arch: Option<Arch>) -> Result<Left, String> {
    let mut all = vec![];
    let end = follow(c, p, arch, &mut all);
    if let Some(n) = all.iter().position(|s| s.how == How::Interrupted) {
        all.truncate(n);
    }
    let end = end.unwrap_or_else(|why| why);
    let Some(last) = all.last() else { return Err(end) };
    let up = undo(p.frame_info(), last.at, &last.regs, &|at| c.word(at))?;
    let Some(exc) = up.regs[LR].filter(|v| is_exc_return(*v)) else { return Err(end) };
    let at = if exc & 4 != 0 { c.psp.ok_or("the text gives no psp")? } else { up.cfa.ok_or("the stack pointer of the handler is not known")? };
    let mut kept = [None; 8];
    kept.copy_from_slice(&up.regs[4..12]);
    Ok(Left { at, exc, kept })
}

/// Puts the registers that the core saved at `from` in their places, and gives pc. `size` is all that it saved there.
fn saved(c: &Crash, p: &Program, from: u32, size: Option<u32>, regs: &mut [Option<u32>; 16]) -> Result<u32, String> {
    let mut w = [0u32; 8];
    for (i, v) in w.iter_mut().enumerate() {
        *v = c.word(from.wrapping_add(4 * i as u32)).ok_or_else(|| format!("its saved registers are at {from:#010x}, and the dump does not hold that memory"))?;
    }
    let pc = w[6] & !1;
    if w[7] >> 24 & 1 == 0 || p.at(pc) != At::Instruction || p.function_at(pc).is_none() {
        return Err(format!("the pc {pc:#010x} among its saved registers at {from:#010x} is at no instruction of this ELF"));
    }
    for (n, v) in [0, 1, 2, 3, 12, LR].into_iter().zip(w) {
        regs[n] = Some(v);
    }
    (regs[SP], regs[15]) = (size.map(|n| from.wrapping_add(n + pad(w[7]))), Some(pc));
    Ok(pc)
}

/// The list with its places, and its end as a sentence.
fn told(p: &Program, mut all: Vec<Step>, end: Result<String, String>) -> Calls {
    let (whole, end) = match end {
        Ok(why) => (true, format!("The list is whole: {why}.")),
        Err(why) => (false, format!("The confirmed part ends here: {why}.")),
    };
    let at: Vec<u32> = all.iter().map(|s| s.at).collect();
    for (s, place) in all.iter_mut().zip(p.places(&at)) {
        s.place = place;
    }
    Calls { all, whole, end }
}

/// The function that crashed, and then its callers.
fn follow(c: &Crash, p: &Program, arch: Option<Arch>, all: &mut Vec<Step>) -> Result<String, String> {
    let known = |r: Reg| c.get(r).filter(|_| !c.twice.contains(&r));
    let pc = known(Reg::Pc).ok_or("the dump does not give one value for pc")? & !1;
    if p.function_at(pc).is_none() {
        return Err(format!("pc {pc:#010x} is in no function of this ELF"));
    }
    let mut regs = [None; 16];
    for n in 0..13u8 {
        if c.kept || !(4..12).contains(&n) {
            regs[usize::from(n)] = known(Reg::R(n));
        }
    }
    let sp = start(c, p, arch);
    regs[SP] = sp.as_ref().ok().copied();
    regs[LR] = known(Reg::Lr).filter(|_| c.lr_saved);
    regs[15] = Some(pc);
    all.push(Step { how: How::Crashed, at: pc, pc, sp: regs[SP], from: None, regs, cfa: None, place: Place::default() });
    climb(c, p, arch, sp.err().as_deref().unwrap_or_default(), all)
}

/// The callers of the last function of the list. Why the list is whole then, or why it ends. `no_sp` says why the stack
/// pointer of the first one is not known, when it is not.
fn climb(c: &Crash, p: &Program, arch: Option<Arch>, no_sp: &str, all: &mut Vec<Step>) -> Result<String, String> {
    let word = |at: u32| c.word(at);
    let begins = p.function_at(p.entry & !1);
    loop {
        let (at, regs) = match all.last() { Some(s) => (s.at, s.regs), None => return Err("there is no function".into()) };
        let here = p.function_at(at).ok_or_else(|| format!("{at:#010x} is in no function of this ELF"))?;
        let name = &here.name;
        // Without an ENTRY in its linker script an ELF names the first function of its code there, whatever that is.
        let first = begins.as_ref().is_some_and(|b| b.at == here.at) && !p.is_called(here.at);
        // Zephyr starts each thread in this function, and nothing calls it.
        if name == "z_thread_entry" {
            return Ok("each thread of Zephyr begins in z_thread_entry".into());
        }
        if all.len() == MOST {
            return Err(format!("there are more than {MOST} calls"));
        }
        let up = match undo(p.frame_info(), at, &regs, &word) {
            Ok(up) => up,
            Err(_) if first => return Ok(format!("the program begins in {name}")),
            Err(why) => return Err(why),
        };
        let fits = up.cfa.filter(|to| to % 4 == 0 && regs[SP].is_none_or(|sp| *to >= sp));
        if let Some(s) = all.last_mut() {
            s.cfa = fits;
        }
        // Where a program begins there is no return address: no handler that ran, and no call from another function.
        let from_another = |k: Call| k.sure && k.to.is_none_or(|t| t == here.at) && p.function_at(k.at).is_none_or(|f| f.at != here.at);
        if first && !up.regs[LR].is_some_and(|back| is_exc_return(back) || p.call_before(back).is_some_and(from_another)) {
            return Ok(format!("the program begins in {name}"));
        }
        let Some(back) = up.regs[LR] else {
            return Err(match (up.cfa, up.from) {
                (None, _) if up.base == SP && !no_sp.is_empty() => format!("the return address of {name} is on the stack, and {no_sp}"),
                (None, _) => format!("the frame of {name} is counted from r{}, and the dump does not give the value that it had there", up.base),
                (_, Some(from)) => format!("the return address of {name} is at {from:#010x}, and the dump does not hold that memory"),
                _ => format!("the return address of {name} was in lr, and its value there is not known"),
            });
        };
        if up.cfa.zip(regs[SP]).is_some_and(|(to, sp)| to < sp || to % 4 != 0) {
            return Err(format!("the stack does not fit the frame of {name}"));
        }
        if is_exc_return(back) {
            // It is the handler of an exception: the core saved eight registers before it.
            let from = match (back & 4 != 0, c.psp) {
                (true, None) => return Err(format!("{name} interrupted a task that ran on its own stack, and the dump does not show where that stack is")),
                (true, Some(psp)) => psp,
                (false, _) => up.cfa.ok_or("the stack pointer is not known")?,
            };
            let size = frame_size(Some(back), p, arch).ok_or_else(|| format!("how much was saved before {name} is not known"))?;
            let mut regs = up.regs;
            let pc = saved(c, p, from, Some(size), &mut regs).map_err(|why| format!("{name} interrupted other code: {why}"))?;
            all.push(Step { how: How::Interrupted, at: pc, pc, sp: regs[SP], from: Some(from.wrapping_add(24)), regs, cfa: None, place: Place::default() });
            continue;
        }
        let to = back & !1;
        // FreeRTOS gives each task this function to return to, and nothing calls the task.
        if p.function_at(to).is_some_and(|f| f.at == to && f.name == "prvTaskExitError") {
            return Ok(format!("{name} is the function of a FreeRTOS task"));
        }
        let call = p.call_before(back).filter(|k| k.sure && back & 1 == 1).ok_or_else(|| format!("{back:#010x} stands where {name} has its return address, and this ELF has no call before it"))?;
        if let Some(goes) = call.to.filter(|t| *t != here.at && !p.jumps(*t, &here)) {
            let other = p.function_at(goes).map_or_else(|| format!("{goes:#010x}"), |f| f.name);
            return Err(format!("{back:#010x} stands where {name} has its return address, but the call before it goes to {other}"));
        }
        // A function that never returns does not keep lr, and then a call of its own has left its return address there.
        if call.to.is_none() && up.from.is_none() && p.function_at(call.at).is_some_and(|f| f.at == here.at) {
            return Err(format!("lr is left from a call that {name} made itself, so it does not show who called {name}"));
        }
        let mut regs = up.regs;
        // The call itself put the return address into lr.
        (regs[LR], regs[15]) = (None, Some(to));
        all.push(Step { how: How::Called, at: call.at, pc: to, sp: up.cfa, from: up.from, regs, cfa: None, place: Place::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crash::read::read;

    const SAMPLE: &[u8] = include_bytes!("../../crash-sample/thermometer.elf");
    const TEXT: &str = include_str!("../../crash-sample/crash.txt");

    fn sample() -> Program {
        Program::read("a.elf", SAMPLE.to_vec()).unwrap()
    }

    fn listed(c: &Calls) -> Vec<(String, u32, Option<u32>)> {
        c.all.iter().map(|s| (s.place.text(), s.pc, s.sp)).collect()
    }

    /// An entry of `.debug_frame` for a function that keeps r7 and lr at the top of its frame, and counts it from r7.
    fn entry(from: u32, size: u32, frame: u8) -> Vec<u8> {
        let mut b = vec![];
        b.extend(20u32.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend(from.to_le_bytes());
        b.extend(size.to_le_bytes());
        // def_cfa r7 + frame; r7 at CFA - 8; lr at CFA - 4.
        b.extend([0x0c, 7, frame, 0x87, 2, 0x8e, 1, 0]);
        b
    }

    fn table(all: &[Vec<u8>]) -> Vec<u8> {
        let mut b = vec![16, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 4, 0, 4, 0, 1, 0x7c, 14, 0x0c, 13, 0, 0, 0];
        all.iter().for_each(|e| b.extend(e));
        b
    }

    /// The full unwind of an STM32F303 program that probe-rs publishes: record, poll, main, Reset_Handler with
    /// pc 0x08000112, 0x08000156, 0x080000b2, 0x08000088 and the stack pointers 0x20009f98, 0x20009fd0, 0x20009fe0,
    /// 0x20009ff0 (each caller's pc there is its return address less 2).
    /// https://raw.githubusercontent.com/probe-rs/probe-rs/master/probe-rs-debug/src/snapshots/probe_rs_debug__debug_info__test__stm32f303_gcc-13.3.1_full_unwind.snap
    /// The frame table and the stack words are written here from those numbers; it is not the ELF itself.
    #[test]
    fn the_published_unwind_of_an_stm32f303_comes_out() {
        let t = table(&[entry(0x0800_0080, 0x10, 16), entry(0x0800_00a0, 0x20, 16), entry(0x0800_00f0, 0x40, 56), entry(0x0800_0150, 0x10, 16)]);
        let stack = [(0x2000_9fc8, 0x2000_9fd0), (0x2000_9fcc, 0x0800_0159), (0x2000_9fd8, 0x2000_9fe0), (0x2000_9fdc, 0x0800_00b5), (0x2000_9fe8, 0x2000_9ff0), (0x2000_9fec, 0x0800_008b)];
        let word = |at: u32| stack.iter().find(|w| w.0 == at).map(|w| w.1);
        let mut regs = [None; 16];
        (regs[7], regs[SP]) = (Some(0x2000_9f98), Some(0x2000_9f98));
        let (mut at, mut got) = (0x0800_0112, vec![(0x0800_0112, 0x2000_9f98)]);
        for _ in 0..3 {
            let up = undo(&t, at, &regs, &word).unwrap();
            at = (up.regs[LR].unwrap() & !1) - 2;
            got.push((at, up.cfa.unwrap()));
            regs = up.regs;
            regs[LR] = None;
        }
        assert_eq!(got, [(0x0800_0112, 0x2000_9f98), (0x0800_0156, 0x2000_9fd0), (0x0800_00b2, 0x2000_9fe0), (0x0800_0088, 0x2000_9ff0)]);
        // The published stack ends at 0x2000a000, where Reset_Handler has its frame. What is above is not in the words.
        let last = undo(&t, at, &regs, &word).unwrap();
        assert_eq!((last.cfa, last.regs[LR], last.from), (Some(0x2000_a000), None, Some(0x2000_9ffc)));

        // Without r7 nothing of the caller is known, though sp is.
        let mut thin = [None; 16];
        thin[SP] = Some(0x2000_9f98);
        let up = undo(&t, 0x0800_0112, &thin, &word).unwrap();
        assert_eq!((up.cfa, up.regs, up.base), (None, [None; 16], 7));
        // An address without an entry, and one with two.
        assert!(undo(&t, 0x0800_0200, &regs, &word).is_err());
        assert!(undo(&table(&[entry(0x0800_0080, 0x10, 16), entry(0x0800_0080, 0x10, 56)]), 0x0800_0088, &regs, &word).is_err());
    }

    /// Worked out by hand: show_all pushes r4, r5, r6 and lr below its 0x20005000, and calls temperature at 0x08000072.
    #[test]
    fn the_sample_goes_back_to_where_the_program_begins() {
        let calls = walk(&read(TEXT), &sample(), Some(Arch::V7));
        assert_eq!(listed(&calls), [("read_sensor, main.c:26, inlined into temperature, main.c:34".to_string(), 0x0800_0050, Some(0x2000_4ff0)), ("show_all, main.c:42".into(), 0x0800_0076, Some(0x2000_4ff0)), ("Reset_Handler, main.c:55".into(), 0x0800_009a, Some(0x2000_5000))]);
        assert_eq!((calls.whole, calls.end.as_str(), calls.all[2].from), (true, "The list is whole: the program begins in Reset_Handler.", Some(0x2000_4ffc)));
        // The frame of each function is counted from the stack pointer of its caller.
        assert_eq!((calls.all[0].cfa, calls.all[1].cfa), (Some(0x2000_4ff0), Some(0x2000_5000)));
    }

    #[test]
    fn a_thin_dump_ends_the_confirmed_part_and_says_why() {
        let p = sample();
        let of = |t: &str| walk(&read(t), &p, Some(Arch::V7));
        let names = |c: &Calls| c.all.iter().map(|s| s.place.function.as_ref().unwrap().0.clone()).collect::<Vec<_>>();
        // No stack: the return address of temperature is still in lr, and that of show_all is on the stack.
        let c = of(TEXT.split("Stack\n").next().unwrap());
        assert_eq!((names(&c), c.whole), (vec!["temperature".to_string(), "show_all".into()], false));
        assert!(c.end.contains("The confirmed part ends here: the return address of show_all is on the stack, and there are no stack words"), "{}", c.end);
        // The last line of the stack is missing: the word is named, and it is not zero.
        let c = of(TEXT.split("  20004ff8").next().unwrap());
        assert_eq!((names(&c).len(), c.whole), (2, false));
        assert!(c.end.contains("is at 0x20004ffc, and the dump does not hold that memory"), "{}", c.end);
        // Without EXC_RETURN nobody knows how much the fault saved: this ELF may use the FPU.
        let c = of(&TEXT.replace("EXC_RETURN = 0xfffffff9", ""));
        assert_eq!((names(&c).len(), c.whole), (2, false));
        assert!(c.end.contains("EXC_RETURN"), "{}", c.end);
    }

    /// What must not pass: words that look like return addresses and are not the ones of these functions.
    #[test]
    fn a_return_address_that_does_not_fit_is_not_confirmed() {
        let p = sample();
        // 0x08000077 is behind a call, but to temperature and not to show_all.
        let c = walk(&read(&TEXT.replace("00000000 0800009b", "00000000 08000077")), &p, Some(Arch::V7));
        assert_eq!((c.all.len(), c.whole), (2, false));
        assert!(c.end.contains("but the call before it goes to temperature"), "{}", c.end);
        // 0x08000099 is behind no call.
        let c = walk(&read(&TEXT.replace("00000000 0800009b", "00000000 08000099")), &p, Some(Arch::V7));
        assert_eq!((c.all.len(), c.whole), (2, false));
        assert!(c.end.contains("has no call before it"), "{}", c.end);
        // lr of the crash itself is no return address.
        let c = walk(&read(&TEXT.replace("08000077", "08000060")), &p, Some(Arch::V7));
        assert_eq!((c.all.len(), c.whole), (1, false));
    }

    /// What must not pass: GNU ld names the first function of the code as the entry when the linker script has no ENTRY. The
    /// program does not begin in a function that another one calls.
    #[test]
    fn an_entry_that_is_called_is_not_where_the_program_begins() {
        let mut p = sample();
        for entry in [0x0800_0041, 0x0800_005f] {
            p.entry = entry;
            let c = walk(&read(TEXT), &p, Some(Arch::V7));
            assert_eq!((c.all.len(), c.whole), (3, false), "{}", c.end);
            assert!(c.end.contains("the return address of Reset_Handler was in lr"), "{}", c.end);
        }
    }

    /// What must not pass: a function that never returns does not keep lr, so lr can be left from a call of its own. Here
    /// temperature gets a BLX r3 (0x4798) at 0x08000054, and lr is the address behind it.
    #[test]
    fn lr_from_a_call_of_the_function_itself_names_no_caller() {
        let mut b = SAMPLE.to_vec();
        let at = b.windows(6).position(|w| w == [0x11, 0x68, 0x40, 0x68, 0x12, 0x68]).unwrap();
        b[at + 4..at + 6].copy_from_slice(&[0x98, 0x47]);
        let p = Program::read("a.elf", b).unwrap();
        assert_eq!(p.call_before(0x0800_0057).map(|k| (k.at, k.to)), Some((0x0800_0054, None)));
        let c = walk(&read(&TEXT.replace("08000077", "08000057")), &p, Some(Arch::V7));
        assert_eq!((c.all.len(), c.whole), (1, false));
        assert!(c.end.contains("a call that temperature made itself"), "{}", c.end);
    }

    /// A fault inside a handler that had interrupted temperature. The handler keeps nothing on the stack, so the eight
    /// registers that the interrupt saved begin at its stack pointer, 0x20004fd0, and temperature had sp 32 bytes higher.
    #[test]
    fn a_handler_goes_back_to_what_it_interrupted() {
        let regs = "EXC_RETURN = 0xfffffff1\nStacked registers\n  r0 = 0x00000000  r1 = 0x00000000\n  r2 = 0x00000000  r3 = 0x00000000\n  r12 = 0x00000000  xpsr = 0x21000010\n  lr = 0xfffffff9  pc = 0x0800008e\n";
        let own = "Stack\n  20004fb0: 00000000 00000000\n  20004fb8: 00000000 00000000\n  20004fc0: 00000000 fffffff9\n  20004fc8: 0800008e 21000010\n";
        let below = TEXT.split("Stack\n").nth(1).unwrap();
        let c = walk(&read(&format!("{regs}{own}{below}")), &sample(), Some(Arch::V7));
        let got: Vec<(How, u32, Option<u32>)> = c.all.iter().map(|s| (s.how, s.pc, s.sp)).collect();
        assert_eq!(got, [(How::Crashed, 0x0800_008e, Some(0x2000_4fd0)), (How::Interrupted, 0x0800_0050, Some(0x2000_4ff0)), (How::Called, 0x0800_0076, Some(0x2000_4ff0)), (How::Called, 0x0800_009a, Some(0x2000_5000))], "{}", c.end);
        assert!(c.whole, "{}", c.end);
        // The interrupt came while a task ran on its own stack: where that is, the dump does not show.
        let c = walk(&read(&format!("{regs}{own}{below}").replace("fffffff9", "fffffffd")), &sample(), Some(Arch::V7));
        assert_eq!((c.all.len(), c.whole), (1, false));
        assert!(c.end.contains("a task that ran on its own stack"), "{}", c.end);
        // With PSP in the dump it is known: here the task's registers lie at the same place.
        let mut told = read(&format!("{regs}{own}{below}").replace("fffffff9", "fffffffd"));
        told.psp = Some(0x2000_4fd0);
        let c = walk(&told, &sample(), Some(Arch::V7));
        assert_eq!((c.all.len(), c.whole), (4, true), "{}", c.end);
    }

    #[test]
    fn the_size_of_a_frame_is_known_or_not() {
        let p = sample();
        assert!(p.floats);
        assert_eq!(frame_size(Some(0xffff_fff9), &p, Some(Arch::V7)), Some(32));
        assert_eq!(frame_size(Some(0xffff_ffe9), &p, Some(Arch::V7)), Some(104));
        assert_eq!(frame_size(None, &p, Some(Arch::V7)), None);
        assert_eq!(frame_size(None, &p, Some(Arch::V6)), Some(32));
        // Armv8-M with more registers below the frame.
        assert_eq!(frame_size(Some(0xffff_ffd9), &p, Some(Arch::V8Main)), None);
    }
}

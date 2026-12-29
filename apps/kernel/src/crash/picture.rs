//! A crash without a core dump: the registers as a debugger prints them, and the RAM as a file of plain bytes with its address
//! (`dump binary memory` in GDB, `savebin` of a J-Link, `dump_image` of OpenOCD).
//!
//! Whose the registers are decides everything here. When the core was halted in a fault handler they are the handler's own, and
//! those of the crash lie in the RAM, where the processor put them (DDI 0403E, B1.5.6). They are looked for by undoing the
//! handler's calls, or at PSP when EXC_RETURN names it, and never by a search for words that look right. When it was halted
//! elsewhere they are those of the code at pc. When the text calls them saved, their eight words have to lie in the RAM once.
//!
//! What does not fit is not used, and it is said. Then no variable and no task is read from the file either. A file that fits, but
//! that could lie at another address just as well, is `loose`: its values are shown as not proven. Each file has to show its own
//! address: one that holds the saved registers says nothing of the file beside it.
//!
//! A file with a part of the program itself is no RAM. It is compared with the ELF (`crash::flash`), and that shows its address.

use std::collections::BTreeSet;

use super::bits::{Arch, exception, is_exc_return};
use super::calls::{self, Left};
use super::flash::{self, Says};
use super::program::{At, Program};
use super::read::{Crash, IN_FRAME, Reg, Word, stacks};

/// Words from the stack that are shown as possible callers.
const STACK_WORDS: usize = 128;

/// Here the registers of the core begin, which lie at the same address on every chip (DDI 0403E, table B3-1).
const SYSTEM: u32 = 0xe000_0000;

/// A part of the memory, as it was read out.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub name: String,
    pub at: u32,
    pub bytes: Vec<u8>,
}

/// "ram.bin@0x20000000": the file and its address.
pub fn place(word: &str) -> Result<(&str, u32), String> {
    let no = || format!("{word}: write a memory file with its address, such as ram.bin@0x20000000");
    let (file, at) = word.rsplit_once('@').filter(|w| !w.0.is_empty()).ok_or_else(no)?;
    Ok((file, address(at).ok_or_else(no)?))
}

/// An address. Only hexadecimal with 0x, so that nobody has to guess.
pub fn address(t: &str) -> Option<u32> {
    let t = t.trim();
    let digits = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))?;
    // from_str_radix takes a sign too.
    u32::from_str_radix(digits, 16).ok().filter(|_| digits.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Why a file with program memory is no plain copy of it, and how to make one. Compared as it is, it would look like a different build.
///
/// A vector table can begin with the byte of ':' or 'S', so for the two kinds of text all of the file has to be text.
pub(crate) fn not_plain(x: &Picture, p: &Program) -> Option<String> {
    // As far as the first line goes: so many hexadecimal digits behind its mark, in pairs.
    let line = |mark: usize, least: usize| {
        let digits = x.bytes.get(mark..).unwrap_or_default().iter().take_while(|b| !b.is_ascii_whitespace()).collect::<Vec<_>>();
        x.bytes.is_ascii() && digits.len() >= least && digits.len() % 2 == 0 && digits.iter().all(|b| b.is_ascii_hexdigit())
    };
    let made = |kind: &str, format: &str| format!("{} is {kind} file, and the program memory has to be plain bytes. If it was read out of the chip, this makes them: arm-none-eabi-objcopy -I {format} -O binary {} flash.bin. The address is then the lowest one in that file", x.name, x.name);
    match x.bytes[..] {
        [0x7f, b'E', b'L', b'F', ..] => {
            let ends = flash::span(p).map_or_else(|| "START END".to_string(), |(from, to)| format!("{from:#010x} {to:#010x}"));
            Some(format!("{} is an ELF file. That is the build, and not what the chip holds. Read the program memory out of the chip as plain bytes. In GDB: dump binary memory flash.bin {ends}", x.name))
        }
        // The two words that begin each block of a UF2 file (github.com/microsoft/uf2): 0x0a324655 and 0x9e5d5157.
        [b'U', b'F', b'2', b'\n', 0x57, 0x51, 0x5d, 0x9e, ..] => Some(format!("{} is a UF2 file, and the program memory has to be plain bytes. Read the program memory out of the chip as plain bytes", x.name)),
        // Length, address, kind and sum: five bytes at least.
        [b':', ..] if line(1, 10) => Some(made("an Intel HEX", "ihex")),
        // Length, address and sum: four bytes at least.
        [b'S', b'0'..=b'9', ..] if line(2, 8) => Some(made("a Motorola S-record", "srec")),
        _ => None,
    }
}

/// Puts pictures of the memory beside the registers of a text, and finds the registers of the crash.
pub fn add(c: &mut Crash, text: &str, all: &[Picture], p: Option<&Program>, chosen: Option<Arch>) -> Result<(), String> {
    for x in all {
        if x.bytes.is_empty() {
            return Err(format!("{} is empty", x.name));
        }
        if u64::from(x.at) + x.bytes.len() as u64 > 1 << 32 {
            return Err(format!("{} does not fit at {:#010x}: it goes on behind the last address", x.name, x.at));
        }
    }
    if all.is_empty() || c.regs.is_empty() {
        return Ok(());
    }
    if let Some(p) = p {
        // A file of the RAM is not asked: its bytes can be those of such a file that the program holds.
        if let Some(why) = all.iter().filter(|x| flash::touches(p, x.at, &x.bytes)).find_map(|x| not_plain(x, p)) {
            return Err(why);
        }
    }
    c.files.extend(all.iter().map(|x| (x.name.clone(), quarter_report::sha256(&x.bytes))));
    let (program, all): (Vec<&Picture>, Vec<&Picture>) = all.iter().partition(|x| x.at < SYSTEM && p.is_some_and(|p| flash::touches(p, x.at, &x.bytes)));
    c.memory.extend(program.iter().map(|x| (x.at, x.bytes.clone())));
    c.loose.extend(program.iter().filter(|x| p.is_some_and(|p| flash::shows_nothing(p, x.at, &x.bytes))).map(|x| (x.at, x.bytes.len() as u64)));
    if all.is_empty() {
        return Ok(());
    }
    let same = agree(c, &all);
    let own = c.memory.len();
    c.memory.extend(all.iter().map(|x| (x.at, x.bytes.clone())));
    c.fault_registers();
    let (msp, psp) = stacks(text);
    c.psp = c.psp.or(psp);
    // The places of another build would find other registers.
    let p = p.filter(|p| c.build_id.is_empty() || p.build_id.is_empty() || p.build_id.starts_with(&c.build_id)).filter(|p| !matches!(flash::says(c, p), Says::Other(_)));
    let arch = chosen.or(p.and_then(|p| p.arch));
    let found = match same {
        // A core dump says itself where its registers are from.
        Ok(same) if c.code_sp.is_some() => Ok((same, vec![])),
        Ok(same) => (if c.saved { saved(c, msp) } else { halted(c, msp, p, arch) }).map(|places| (same, places)),
        Err(why) => Err(why),
    };
    match found {
        Ok((same, mut places)) => {
            // Files that differ there give no value for it, and then none of them is tied.
            places.retain(|(at, n)| c.bytes(*at, *n as usize).is_ok());
            let holds = |x: &Picture| places.iter().any(|(at, n)| *at >= x.at && u64::from(*at) + u64::from(*n) <= u64::from(x.at) + x.bytes.len() as u64);
            let loose: Vec<(u32, u64)> = all.iter().zip(same).filter(|(x, same)| x.at < SYSTEM && !*same && !holds(x)).map(|(x, _)| (x.at, x.bytes.len() as u64)).collect();
            c.loose.extend(loose);
        }
        // Its bytes would be shown as values of the crash.
        Err(why) => {
            c.memory.truncate(own);
            c.notes.push(format!("{why} Nothing else was read from {} either.", all.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(" and ")));
        }
    }
    Ok(())
}

/// Address and length of memory whose place the text confirms.
type Sure = Vec<(u32, u32)>;

/// Holds the files against the stack words of the text, which begin at what the processor saved. Those are the same until the
/// code goes on. Gives for each file whether that shows its address: two different words that are not 0. The other words of the
/// text can show it too, when all of them are the same in the file. They may be of another moment, so a difference is no error.
fn agree(c: &Crash, all: &[&Picture]) -> Result<Vec<bool>, String> {
    let has = |x: &Picture, w: &Word| -> Option<u32> {
        let from = w.at.filter(|at| *at < SYSTEM)?.checked_sub(x.at)? as usize;
        Some(u32::from_le_bytes(*x.bytes.get(from..)?.first_chunk::<4>()?))
    };
    let mut out = vec![];
    for x in all {
        for w in &c.stack {
            if let (Some(at), Some(v)) = (w.at, has(x, w).filter(|v| *v != w.value)) {
                return Err(format!("{} has {v:#010x} at {at:#010x}, and the stack in the text has {:#010x} there. The RAM is of another moment, or its address is wrong.", x.name, w.value));
            }
        }
        let shows = |words: &[Word]| {
            let both: Vec<(u32, u32)> = words.iter().filter_map(|w| Some((w.value, has(x, w)?))).collect();
            both.iter().all(|(a, b)| a == b) && both.iter().map(|b| b.0).filter(|v| *v != 0).collect::<BTreeSet<_>>().len() >= 2
        };
        out.push(shows(&c.stack) || shows(&c.words));
    }
    Ok(out)
}

/// Where the eight registers that the processor saves lie in the memory, one behind the other.
fn frames(c: &Crash) -> Result<Vec<u32>, String> {
    let mut b = Vec::with_capacity(32);
    for r in IN_FRAME {
        let v = c.get(r).filter(|_| !c.twice.contains(&r)).ok_or_else(|| format!("The text does not give one value for {}, so the registers of the crash were not looked for in the RAM.", r.name()))?;
        b.extend(v.to_le_bytes());
    }
    let mut out: Vec<u32> = c.memory.iter().flat_map(|(at, m)| {
        let first = (at.wrapping_neg() & 3) as usize;
        let b = &b;
        (first..m.len().saturating_sub(31)).step_by(4).filter(move |i| m[*i..*i + 32] == b[..]).map(move |i| at + i as u32)
    }).collect();
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

fn words(c: &Crash, from: u32) -> Vec<Word> {
    (0..STACK_WORDS as u32).map_while(|i| from.checked_add(4 * i).and_then(|at| Some(Word { at: Some(at), value: c.word(at)? }))).collect()
}

/// Whether msp or psp of the text is this address of the saved registers. An sp beside them does not count: one handler prints
/// the address of the saved registers as sp, and another one that of the code, 32 bytes or more above it. So a file whose address
/// is wrong by those bytes would fit it.
fn named(c: &Crash, msp: Option<u32>, at: u32) -> bool {
    [msp, c.psp].contains(&Some(at))
}

/// The text says that these are the registers that the fault saved. With their place the stack above them is known. Gives the
/// place when the text confirms it, as the other functions here do.
fn saved(c: &mut Crash, msp: Option<u32>) -> Result<Sure, String> {
    let text = c.stack.first().is_some_and(|w| w.at.is_some());
    // The text has the stack itself, or only words of another part of the memory. Then msp or psp has to say where the stack is.
    let all = if text {
        match frames(c).unwrap_or_default().into_iter().find(|at| named(c, msp, *at) && !c.stack.iter().any(|w| w.at == Some(*at))) {
            Some(at) => vec![at],
            None => return Ok(vec![]),
        }
    } else {
        frames(c)?
    };
    let at = match all[..] {
        [at] => at,
        [] => return Err("The registers that the fault saved are not in the RAM one behind the other. The RAM is of another moment, or its address is wrong. So no stack was read.".into()),
        // Old ones stay in the RAM until they are overwritten.
        _ => {
            let named: Vec<u32> = all.iter().copied().filter(|at| Some(*at) == msp || Some(*at) == c.psp).collect();
            match named[..] {
                [at] => at,
                _ => return Err(format!("The registers that the fault saved are in the RAM at {} places, and neither msp nor psp says which one counts. So no stack was read.", all.len())),
            }
        }
    };
    c.told.push(format!("The registers that the fault saved are in the RAM at {at:#010x}."));
    c.stack = words(c, at);
    Ok(if named(c, msp, at) { vec![(at, 32)] } else { vec![] })
}

/// The registers are those of a core that was halted.
fn halted(c: &mut Crash, msp: Option<u32>, p: Option<&Program>, arch: Option<Arch>) -> Result<Sure, String> {
    let one = |c: &Crash, r: Reg| c.get(r).filter(|_| !c.twice.contains(&r));
    let xpsr = one(c, Reg::Xpsr).ok_or("The text does not give one value for xPSR. It says whether the core was in a fault handler, so whose the registers are is not known.")?;
    let sp = one(c, Reg::Sp);
    let number = xpsr & 0x1ff;
    let fault = matches!(number, 3..=7);
    // A handler that prints the saved registers, and does not say so. sp is then the frame's own address, or it is not there.
    if !fault {
        if let Some(at) = frames(c).ok().and_then(|f| match f[..] { [at] => Some(at), _ => None }).filter(|at| sp.is_none_or(|sp| sp <= *at)) {
            (c.saved, c.lr_saved) = (true, true);
            c.told.push(format!("The registers of the text are in the RAM at {at:#010x}, one behind the other, as the processor saves them. So they are those that the fault saved."));
            c.stack = words(c, at);
            return Ok(if named(c, msp, at) { vec![(at, 32)] } else { vec![] });
        }
    }
    let sp = sp.ok_or("The text does not give one value for sp, so the stack was not read.")?;
    if one(c, Reg::Pc).is_none() {
        return Err("The text does not give one value for pc, so the stack was not read.".into());
    }
    if let (Some(m), Some(s)) = (msp, c.psp) {
        if sp != m && sp != s {
            return Err(format!("sp is {sp:#010x}, which is neither msp ({m:#010x}) nor psp ({s:#010x}). The registers are not of one moment, so the stack was not read."));
        }
    }
    let given = one(c, Reg::ExcReturn).or(one(c, Reg::Lr)).filter(|v| is_exc_return(*v));
    // They are those of the code at pc, whatever that is.
    (c.saved, c.lr_saved, c.kept, c.code_sp) = (true, true, true, Some(sp));
    if !fault {
        c.told.push(match exception(xpsr) {
            Some(e) => format!("The core was halted in the handler of {e}, and the registers are those of the code there."),
            None => "The core was halted outside of every handler, and the registers are those of the code there.".into(),
        });
        c.stack = words(c, sp);
        // A return address that was read from the RAM stands behind a call to the function below it.
        return Ok(p.map(|p| calls::walk(c, p, arch)).unwrap_or_default().all.iter().filter_map(|s| Some((s.from?, 4))).collect());
    }
    let found = match (p.map(|p| calls::left(c, p, arch)), given, c.psp) {
        (Some(Ok(l)), g, _) => match g.filter(|g| *g != l.exc) {
            Some(g) => Err(format!("EXC_RETURN is {g:#010x} in the text and {:#010x} by the stack", l.exc)),
            None => Ok((l, true)),
        },
        // No handler changes PSP before it switches the task.
        (_, Some(exc), Some(psp)) if exc & 4 != 0 => Ok((Left { at: psp, exc, kept: [None; 8] }, false)),
        (Some(Err(why)), ..) => Err(why),
        (None, ..) => Err("the ELF of this build is needed to find it".into()),
    };
    let done = found.and_then(|(l, kept)| take(c, p, arch, &l, kept));
    done.map_err(|why| {
        (c.saved, c.lr_saved, c.kept, c.code_sp) = (false, false, false, None);
        format!("The core was halted in a fault handler, and where the registers of the crash are is not known: {why}.")
    })
}

/// Puts the registers that the fault saved in place of those of its handler.
fn take(c: &mut Crash, p: Option<&Program>, arch: Option<Arch>, l: &Left, kept: bool) -> Result<Sure, String> {
    let b = c.bytes(l.at, 32)?;
    let w: Vec<u32> = b.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
    if w.iter().all(|w| *w == 0) {
        return Err(format!("the words at {:#010x} are all 0", l.at));
    }
    // DDI 0403E, B1.5.8: bit 3 of EXC_RETURN is 1 when the code ran in thread mode, and there the number of the exception is 0.
    if (l.exc & 8 != 0) != (w[7] & 0x1ff == 0) {
        return Err(format!("the words at {:#010x} do not fit EXC_RETURN {:#010x}. Was the RAM read at the same moment?", l.at, l.exc));
    }
    let handler = c.get(Reg::Pc).and_then(|pc| p?.function_at(pc & !1)).map_or(String::new(), |f| format!(" {}", f.name));
    for n in 0..13 {
        c.regs.remove(&Reg::R(n));
        c.twice.remove(&Reg::R(n));
    }
    c.regs.extend(IN_FRAME.into_iter().zip(w.iter().copied()));
    c.regs.extend((4u8..).zip(l.kept).filter_map(|(n, v)| Some((Reg::R(n), v?))));
    c.regs.insert(Reg::ExcReturn, l.exc);
    c.kept = kept;
    c.code_sp = p.and_then(|p| calls::frame_size(Some(l.exc), p, arch)).map(|n| l.at.wrapping_add(n + if w[7] >> 9 & 1 == 1 { 4 } else { 0 }));
    match c.code_sp {
        Some(sp) => _ = c.regs.insert(Reg::Sp, sp),
        None => _ = c.regs.remove(&Reg::Sp),
    }
    c.stack = words(c, l.at);
    c.told.push(format!("The registers of the text are those of the fault handler{handler}. Those of the crash were read from the RAM at {:#010x}, where the processor saved them.", l.at));
    // Words of another address or moment have no instruction as pc, and no call before lr.
    let code = w[7] >> 24 & 1 == 1 && w[6] & 1 == 0 && p.is_none_or(|p| p.at(w[6]) == At::Instruction);
    let sure = code || w[5] & 1 == 1 && p.is_some_and(|p| p.call_before(w[5]).is_some());
    Ok(if sure { vec![(l.at, 32)] } else { vec![] })
}

#[cfg(test)]
mod tests {
    use super::super::read::read;
    use super::super::vars::{State, show};
    use super::super::{Answer, look};
    use super::*;

    const TEXT: &str = include_str!("../../crash-sample/crash.txt");
    /// The core halted at the first instruction of Fault_Handler, as GDB's `info registers` prints it. The numbers are those of
    /// `crash-sample/crash.txt`, by hand: the frame of 32 bytes begins at 0x20004fd0. show_all(5) was at i = 4.
    const HALTED: &str = "r0             0x0                 0\nr1             0x1                 1\nr2             0x2                 2\nr3             0x3                 3\nr4             0x5                 5\nr5             0x4                 4\nr6             0x0                 0\nr7             0x0                 0\nr8             0x0                 0\nr9             0x0                 0\nr10            0x0                 0\nr11            0x0                 0\nr12            0xc                 12\nsp             0x20004fd0          0x20004fd0\nlr             0xfffffff9          4294967289\npc             0x800008e           0x800008e <Fault_Handler>\nxpsr           0x21000003          553648131\nmsp            0x20004fd0          0x20004fd0\npsp            0x20003000          0x20003000\nbuild id 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c\n";

    fn sample() -> Program {
        Program::read("a.elf", include_bytes!("../../crash-sample/thermometer.elf").to_vec()).unwrap()
    }

    fn picture(at: u32, words: &[u32]) -> Picture {
        Picture { name: "ram.bin".into(), at, bytes: words.iter().flat_map(|w| w.to_le_bytes()).collect() }
    }

    /// The RAM from 0x20004f00 to its end, with what the sample has on its stack.
    fn ram() -> Picture {
        let mut w = vec![0u32; 64];
        w[52..60].copy_from_slice(&[0x0800_00dc, 0x0800_00bc, 0x706d_6574, 0, 0, 0x0800_0077, 0x0800_0050, 0x2100_0000]);
        w[63] = 0x0800_009b;
        picture(0x2000_4f00, &w)
    }

    /// The whole RAM of 0x5000 bytes. `shown[1]`, whose address is 0x20000004, is 42. In a file that is said to begin 0x100 too low,
    /// its place has 7.
    fn full(at: u32) -> Picture {
        let mut bytes = vec![0; 0x5000];
        (bytes[4], bytes[0x104]) = (42, 7);
        bytes[0x4f00..].copy_from_slice(&ram().bytes);
        Picture { name: "ram.bin".into(), at, bytes }
    }

    /// `shown[1]`, as a person asks for it.
    fn asked(c: &Crash) -> (State, String) {
        let p = sample();
        let mut a = look(c, Some(&p), None, &[]);
        show(c, Some(&p), &mut a, &["shown[1]".to_string()]);
        (a.shown[0].state, a.shown[0].text.clone())
    }

    /// SCB from CFSR to BFAR: CFSR, HFSR, DFSR, MMFAR, BFAR (DDI 0403E, table B3-4).
    fn scb() -> Picture {
        picture(0xe000_ed28, &[0x8200, 0x4000_0000, 8, 0x706d_6574, 0x706d_6574])
    }

    fn opened(text: &str, all: &[Picture]) -> (Crash, Answer) {
        let (mut c, p) = (read(text), sample());
        add(&mut c, text, all, Some(&p), None).unwrap();
        let a = look(&c, Some(&p), None, &[]);
        (c, a)
    }

    /// The answer has to be that of the sample, whose registers a fault handler printed.
    #[test]
    fn a_core_that_was_halted_in_the_fault_handler_gives_the_crash() {
        let (c, a) = opened(HALTED, &[ram(), scb()]);
        let printed = look(&read(TEXT), Some(&sample()), None, &[]);
        assert_eq!(a.line, printed.line);
        let place = |a: &Answer| a.calls.all.iter().map(|s| (s.how, s.pc, s.sp, s.place.text())).collect::<Vec<_>>();
        assert_eq!((place(&a), a.calls.whole), (place(&printed), true), "{}", a.calls.end);
        assert_eq!((c.get(Reg::R(0)), c.get(Reg::Cfsr), c.get(Reg::ExcReturn), c.code_sp), (Some(0x0800_00dc), Some(0x8200), Some(0xffff_fff9), Some(0x2000_4ff0)));
        // The handler had not changed r4 and r5, so they are those of show_all.
        let of = |n: &str| a.vars[1].iter().find(|v| v.name == n).unwrap().value();
        assert_eq!((of("count"), of("i")), ("5".into(), "4".into()));
        assert!(a.remarks.iter().any(|r| r.contains("those of the fault handler Fault_Handler")), "{:?}", a.remarks);
        assert_eq!(c.files.len(), 2);
    }

    /// The task ran on its own stack: psp shows where its registers are, with the ELF and without it.
    #[test]
    fn the_registers_of_a_task_are_at_psp() {
        let text = HALTED.replace("fffffff9", "fffffffd").replace("0x20004fd0", "0x20004f10").replace("0x20003000", "0x20004fd0");
        let (c, a) = opened(&text, &[ram(), scb()]);
        assert_eq!((c.get(Reg::Pc), a.calls.whole), (Some(0x0800_0050), true), "{:?} {}", c.notes, a.calls.end);
        let mut c = read(&text);
        add(&mut c, &text, &[ram()], None, None).unwrap();
        assert_eq!((c.saved, c.kept, c.get(Reg::Pc), c.get(Reg::R(4))), (true, false, Some(0x0800_0050), None));
    }

    /// A handler printed the saved registers and no stack. They lie in the RAM once, and above them is the stack.
    #[test]
    fn printed_registers_are_found_in_the_ram() {
        let text = TEXT.split("Stack\n").next().unwrap();
        let printed = look(&read(TEXT), Some(&sample()), None, &[]);
        assert!(!look(&read(text), Some(&sample()), None, &[]).calls.whole);
        let (_, a) = opened(text, &[ram()]);
        assert_eq!((&a.calls, a.calls.whole), (&printed.calls, true));
        // An older copy of them, and nothing that says which one counts.
        let old = picture(0x2000_2000, &[0x0800_00dc, 0x0800_00bc, 0x706d_6574, 0, 0, 0x0800_0077, 0x0800_0050, 0x2100_0000]);
        let (c, a) = opened(text, &[ram(), old.clone()]);
        assert!(!a.calls.whole && c.notes.iter().any(|n| n.contains("at 2 places")), "{:?}", c.notes);
        let (_, a) = opened(&format!("{text}msp = 0x20004fd0\n"), &[ram(), old]);
        assert_eq!(a.calls, printed.calls);
    }

    /// Halted in the code itself, for example in an endless loop: the registers are its own.
    #[test]
    fn a_core_that_was_halted_in_the_code_has_its_own_registers() {
        let text = "r0 = 0x080000dc\nr1 = 0x080000bc\nr2 = 0x706d6574\nr3 = 0x00000000\nr4 = 0x00000005\nr5 = 0x00000004\nr12 = 0x00000000\nsp = 0x20004ff0\nlr = 0x08000077\npc = 0x08000050\nxPSR = 0x21000000\n";
        let (c, a) = opened(text, &[ram()]);
        assert_eq!((c.code_sp, a.calls.all.len(), a.calls.whole), (Some(0x2000_4ff0), 3, true), "{:?} {}", c.notes, a.calls.end);
        assert!(a.vars[1].iter().any(|v| v.name == "count" && v.value() == "5"));
        // The return address of show_all was read from the RAM and stands behind a call. 0x100 off there is none.
        let (c, a) = opened(text, &[full(0x2000_0000)]);
        assert_eq!((a.calls.whole, asked(&c)), (true, (State::Read, "42".into())));
        let (c, a) = opened(text, &[full(0x1fff_ff00)]);
        assert_eq!((a.calls.whole, asked(&c).0), (false, State::NotProven));
    }

    /// Without msp and psp the registers are found at any address that is given, right or wrong. The calls are the same, as they
    /// are counted from there, and a variable of the whole program is not.
    #[test]
    fn a_ram_that_nothing_ties_to_the_crash_proves_no_variable() {
        let text = TEXT.split("Stack\n").next().unwrap();
        let msp = format!("{text}msp = 0x20004fd0\n");
        for (text, at, want, has) in [
            (text, 0x2000_0000, State::NotProven, "42, by a memory file"),
            (text, 0x1fff_ff00, State::NotProven, "7, by a memory file"),
            (&msp, 0x1fff_ff00, State::NotProven, "7, by a memory file"),
            (&msp, 0x2000_0000, State::Read, "42"),
            // The text has the stack itself, and the file has the same words there, or it does not reach it.
            (TEXT, 0x2000_0000, State::Read, "42"),
            (TEXT, 0x1fff_ff00, State::NotProven, "7, by a memory file"),
        ] {
            let (c, a) = opened(text, &[full(at)]);
            let got = asked(&c);
            assert!(a.calls.whole && got.0 == want && got.1.starts_with(has), "{at:#010x} {want:?}: {got:?} {:?} {}", c.notes, a.calls.end);
            assert_eq!(a.remarks.iter().any(|r| r.contains("Nothing shows that the RAM file")), want == State::NotProven, "{:?}", a.remarks);
        }
    }

    /// A handler can print the address of the saved registers as sp, or that of the code above them. A file whose address is
    /// wrong by those 32 bytes fits one of the two.
    #[test]
    fn an_sp_beside_the_saved_registers_ties_no_ram() {
        let text = TEXT.split("Stack\n").next().unwrap();
        for (line, at) in [("sp = 0x20004fd0", 0x1fff_ffe0), ("sp = 0x20004ff0", 0x2000_0020), ("sp = 0x20004fd0", 0x2000_0000)] {
            let (c, a) = opened(&format!("{text}{line}\n"), &[full(at)]);
            assert_eq!((c.loose.clone(), a.calls.whole), (vec![(at, 0x5000)], true), "{line} {at:#010x}: {:?} {}", c.notes, a.calls.end);
            assert_ne!(asked(&c).0, State::Read, "{line} {at:#010x}");
        }
        for line in ["msp = 0x20004fd0", "sp = 0x20004ff0\npsp = 0x20004fd0"] {
            let (c, _) = opened(&format!("{text}{line}\n"), &[full(0x2000_0000)]);
            assert_eq!((c.loose.len(), asked(&c)), (0, (State::Read, "42".into())), "{line}");
        }
    }

    /// The file with the stack fits. That does not show the address of the file beside it, which was read 0x100 further on. Words
    /// of its own memory in the text do.
    #[test]
    fn a_ram_file_does_not_prove_the_one_beside_it() {
        let (good, wrong) = (picture(0x2000_0000, &[0, 42, 5, 0]), picture(0x2000_0000, &[0, 7, 9, 0]));
        let words = "0x20000000:\t0x00000000\t0x0000002a\t0x00000005\t0x00000000\n";
        let stack = "0x20004fd0:\t0x080000dc\t0x080000bc\t0x706d6574\t0x00000000\n";
        let msp = format!("{}msp = 0x20004fd0\n", TEXT.split("Stack\n").next().unwrap());
        for text in [HALTED, msp.as_str()] {
            for (more, data, want, value) in [("", &wrong, State::NotProven, "7, by a memory file"), ("", &good, State::NotProven, "42, by a memory file"), (words, &good, State::Read, "42")] {
                let (c, a) = opened(&format!("{text}{more}"), &[ram(), data.clone()]);
                let got = asked(&c);
                assert!(a.calls.whole && got.0 == want && got.1.starts_with(value), "{want:?}: {got:?} {:?} {}", c.notes, a.calls.end);
                assert_eq!(a.remarks.iter().any(|r| r.contains("the RAM file at 0x20000000") && r.contains("x/32xw 0x20000000")), want == State::NotProven, "{:?}", a.remarks);
            }
        }
        // The same with the words of both files, and with one file for all of the RAM.
        let (c, a) = opened(&format!("{HALTED}{words}{stack}"), &[ram(), good]);
        assert_eq!((a.calls.whole, asked(&c)), (true, (State::Read, "42".into())), "{:?}", c.notes);
        let (c, a) = opened(HALTED, &[full(0x2000_0000)]);
        assert_eq!((a.calls.whole, asked(&c)), (true, (State::Read, "42".into())), "{:?}", c.notes);
    }

    /// Halted in Reset_Handler, which has no return address. msp and psp are there and cannot tie the file. Stack words can, and
    /// that is what the page asks for.
    #[test]
    fn a_core_that_was_halted_without_a_caller_needs_stack_words() {
        let text = "r0 = 0x00000001\nr1 = 0x00000002\nr2 = 0x00000003\nr3 = 0x00000004\nr12 = 0x00000000\nsp = 0x20004fd0\nlr = 0x0800009b\npc = 0x0800009a\nxPSR = 0x21000000\nmsp = 0x20004fd0\npsp = 0x00000000\n";
        let (c, a) = opened(text, &[full(0x2000_0000)]);
        assert_eq!(asked(&c).0, State::NotProven, "{:?}", c.notes);
        assert!(a.remarks.iter().any(|r| r.contains("x/32xw 0x20004fd0") && !r.contains("msp")), "{:?}", a.remarks);
        let with = format!("{text}(gdb) x/4xw 0x20004fd0\n0x20004fd0:\t0x080000dc\t0x080000bc\t0x706d6574\t0x00000000\n");
        let (c, a) = opened(&with, &[full(0x2000_0000)]);
        assert_eq!(asked(&c), (State::Read, "42".into()), "{:?} {:?}", c.notes, a.remarks);
        // At a wrong address the words are others.
        let (c, _) = opened(&with, &[full(0x2000_0100)]);
        assert_eq!(asked(&c).0, State::NotInDump, "{:?}", c.notes);
    }

    /// The file has other words where the text has the stack. Its values are of another address or moment.
    #[test]
    fn a_ram_that_differs_from_the_stack_of_the_text_is_not_used() {
        let (c, a) = opened(TEXT, &[full(0x2000_0100)]);
        assert!(c.notes.iter().any(|n| n.contains("at 0x20004fd0, and the stack in the text has 0x080000dc there")), "{:?}", c.notes);
        assert!(a.calls.whole && c.memory.is_empty(), "{}", a.calls.end);
        assert_eq!(asked(&c).0, State::NotInDump);
    }

    /// What must not happen: calls from registers and a RAM that do not belong together.
    #[test]
    fn what_does_not_fit_gives_no_calls_and_says_why() {
        let wrong = Picture { at: 0x2000_0f00, ..ram() };
        let mut other = full(0x2000_0000);
        // The saved xPSR has the number 16, but EXC_RETURN goes back to thread mode.
        other.bytes[0x4f00 + 59 * 4] = 16;
        // The whole RAM at a wrong address, below it and above it.
        let (low, high) = (full(0x1fff_ff00), full(0x2000_0100));
        let nowhere = HALTED.replace("fffffff9", "fffffffd");
        let two = HALTED.replace("msp            0x20004fd0          0x20004fd0", "msp            0x20004f00          0x20004f00");
        let without = HALTED.replace("xpsr           0x21000003          553648131\n", "");
        for (text, ram, why) in [(HALTED, wrong, "does not hold the memory at 0x20004fd0"), (HALTED, other, "do not fit EXC_RETURN"), (HALTED, low, "does not hold the memory at 0x20004fd0"), (HALTED, high, "at 0x20004fd0 are all 0"), (nowhere.as_str(), ram(), "does not hold the memory at 0x20003000"), (two.as_str(), full(0x2000_0000), "neither msp"), (without.as_str(), full(0x2000_0000), "one value for xPSR")] {
            let (c, a) = opened(text, &[ram]);
            assert!(!c.saved && a.calls.all.is_empty(), "{why}: {:?}", a.calls);
            assert!(c.notes.iter().any(|n| n.contains(why) && n.contains("Nothing else was read from ram.bin")), "{why}: {:?}", c.notes);
            // And no variable is read from a file that does not fit.
            assert_eq!(asked(&c).0, State::NotInDump, "{why}");
        }
        let (c, _) = opened(HALTED, &[full(0x2000_0000)]);
        assert_eq!(asked(&c), (State::Read, "42".into()));
    }

    /// By the places of another build the handler's calls would be undone in a wrong way.
    #[test]
    fn another_build_finds_no_registers() {
        let text = HALTED.replace("5e1f0c0d", "00000000");
        let (c, a) = opened(&text, &[ram()]);
        assert!(!c.saved && a.calls.all.is_empty() && c.notes.iter().any(|n| n.contains("the ELF of this build is needed")), "{:?}", c.notes);
    }

    /// The first 16 bytes of the sample's vector table as Intel HEX and as S-record. The sums are worked out by hand: the bytes of the
    /// first line add up to 0, and those of the second to 0xff.
    #[test]
    fn a_file_of_the_program_has_to_be_plain_bytes() {
        let p = sample();
        let file = |at: u32, bytes: &[u8]| Picture { name: "flash.x".into(), at, bytes: bytes.to_vec() };
        let elf = include_bytes!("../../crash-sample/thermometer.elf");
        let hex = b":1000000000500020930000088F0000088F000008B7\r\n:00000001FF\r\n";
        let srec = b"S113000000500020930000088F0000088F000008B3\nS9030000FC\n";
        // The first words of a block of a UF2 file, and the address that its bytes are for.
        let uf2 = [0x0a32_4655u32, 0x9e5d_5157, 0x0000_2000, 0x0800_0000].map(u32::to_le_bytes).concat();
        for (bytes, why) in [(&elf[..], "is an ELF file"), (&uf2[..], "is a UF2 file"), (&hex[..], "objcopy -I ihex -O binary flash.x flash.bin"), (&srec[..], "objcopy -I srec -O binary flash.x flash.bin")] {
            let said = add(&mut read(TEXT), TEXT, &[file(0x0800_0000, bytes)], Some(&p), None);
            assert!(said.as_ref().is_err_and(|e| e.contains(why)), "{why}: {said:?}");
            // In the RAM such bytes can be what the program itself holds.
            assert_eq!(add(&mut read(TEXT), TEXT, &[file(0x2000_0000, bytes)], Some(&p), None), Ok(()), "{why}");
        }
        // Plain bytes that begin in the same way: with others behind them, or without the digits.
        for bytes in [&[&hex[..], &[0xff, 0x80]].concat()[..], b":Hello, world", b"S1 is a switch", b":", b"S"] {
            assert_eq!(not_plain(&file(0x0800_0000, bytes), &p), None, "{bytes:?}");
        }
    }

    #[test]
    fn a_file_needs_an_address_that_can_be_read_in_one_way() {
        assert_eq!(place("a@b/ram.bin@0x20000000"), Ok(("a@b/ram.bin", 0x2000_0000)));
        for no in ["ram.bin", "ram.bin@20000000", "ram.bin@0x", "ram.bin@0x+1", "@0x20000000", "ram.bin@0x100000000"] {
            assert!(place(no).is_err(), "{no}");
        }
        let mut c = read(HALTED);
        assert!(add(&mut c, HALTED, &[Picture { bytes: vec![], ..ram() }], None, None).is_err());
        assert!(add(&mut c, HALTED, &[picture(0xffff_fffc, &[0, 0])], None, None).is_err());
    }
}

//! The dump of CrashCatcher, a fault handler for a Cortex-M that prints its dump as hexadecimal text or writes it as bytes.
//!
//! The layout is that of its source (`Core/src/CrashCatcher.c`, version 3.0): the letters "cC", 3 and 0; a word of flags, whose
//! bit 0 says that the registers of the FPU follow; r0 to r12, sp, lr, pc and xPSR of the code that crashed, msp and psp, and
//! the PSR in the handler; s0 to s31 and FPSCR; and then each part of the memory with its first address and the one behind it.
//! sp is already the one above what the processor saved. The fault registers are a part of the memory, at 0xe000ed28.

use std::collections::BTreeSet;

use super::bits::exception;
use super::read::{Crash, Reg, Word, bytes_of_line, without_colors};

/// What a dump begins with.
pub(crate) const BEGINS: [u8; 4] = [b'c', b'C', 3, 0];
/// What stands at the very end when the handler's own stack was too small.
const OVERFLOWED: [u8; 4] = [0xac, 0xce, 0x55, 0xed];
const STACK_WORDS: usize = 128;

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// The bytes of everything in a text that begins as a dump does.
fn blocks(text: &str) -> impl Iterator<Item = Vec<u8>> + '_ {
    let mut lines = text.lines().map(bytes_of_line);
    std::iter::from_fn(move || {
        let mut out = lines.by_ref().flatten().find(|b| b.starts_with(&BEGINS))?;
        // An empty line has no bytes, and is passed over. The first line that is something else ends the dump.
        lines.by_ref().map_while(|l| l).for_each(|b| out.extend(b));
        Some(out)
    })
}

/// One word of a stack can be the same four bytes. Only the flags 0 and 1 exist.
fn is_dump(b: &[u8]) -> bool {
    matches!(u32_at(b, 4), Some(0 | 1))
}

/// The bytes of the dump in a text. None when there is none.
fn bytes(text: &str) -> Option<Vec<u8>> {
    blocks(text).next().filter(|b| is_dump(b))
}

/// How many different dumps come after the one that is read. CrashCatcher can print one dump again and again, so the same bytes
/// again do not count. One that is cut counts, because it can be of a different crash. None when no dump of CrashCatcher is read.
pub(crate) fn others(text: &str) -> Option<usize> {
    let text = without_colors(text);
    let mut all = blocks(&text);
    let first = all.next().filter(|b| is_dump(b))?;
    Some(all.filter(|b| *b != first).collect::<BTreeSet<_>>().len())
}

/// The crash in a text that has such a dump, or why it cannot be read. None when there is none.
pub(super) fn read(text: &str) -> Option<Result<Crash, String>> {
    bytes(text).map(|b| open(&b))
}

fn open(b: &[u8]) -> Result<Crash, String> {
    let cut = || "The CrashCatcher dump is cut: not all of its registers are there.".to_string();
    let word = |i: usize| u32_at(b, 8 + 4 * i).ok_or_else(cut);
    let mut c = Crash { saved: true, lr_saved: true, kept: true, ..Crash::default() };
    for n in 0..13u8 {
        c.regs.insert(Reg::R(n), word(n.into())?);
    }
    let (sp, psp, handler) = (word(13)?, word(18)?, word(19)?);
    c.regs.extend([(Reg::Sp, sp), (Reg::Lr, word(14)?), (Reg::Pc, word(15)?), (Reg::Xpsr, word(16)?)]);
    (c.code_sp, c.psp) = (Some(sp), Some(psp));
    if let Some(e) = exception(handler) {
        c.told.push(format!("The handler that made the dump was that of {e}."));
    }
    let mut at = 8 + 4 * 20;
    if u32_at(b, 4) == Some(1) {
        at += 4 * 33;
        if b.len() < at {
            return Err(cut());
        }
    }
    while at < b.len() {
        if b[at..] == OVERFLOWED {
            // A note, and not only a warning: any value of the memory can be wrong, so the whole answer stays open.
            c.notes.push("The stack of CrashCatcher itself has overflowed, so values that lay behind it may be wrong. Make CRASH_CATCHER_STACK_WORD_COUNT larger.".into());
            break;
        }
        let (Some(from), Some(end)) = (u32_at(b, at), u32_at(b, at + 4)) else {
            c.notes.push("The CrashCatcher dump is cut in the address of a part of its memory.".into());
            break;
        };
        let Some(n) = end.checked_sub(from) else {
            c.notes.push(format!("The CrashCatcher dump is damaged: a part of its memory begins at {from:#010x} and ends before that, at {end:#010x}. What follows was not read."));
            break;
        };
        let rest = &b[at + 8..];
        let have = rest.len().min(n as usize);
        if have > 0 {
            c.memory.push((from, rest[..have].to_vec()));
        }
        if have < n as usize {
            c.notes.push(format!("The CrashCatcher dump is cut: the memory from {from:#010x} has {n} bytes, and {have} of them are there."));
            break;
        }
        at += 8 + have;
    }
    c.fault_registers();
    c.stack = (0..STACK_WORDS as u32).map_while(|i| sp.checked_add(4 * i).and_then(|at| Some(Word { at: Some(at), value: c.word(at)? }))).collect();
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::super::look;
    use super::super::program::Program;
    use super::super::read::read;
    use super::*;

    fn hex(words: &[u32]) -> String {
        words.iter().flat_map(|w| w.to_le_bytes()).map(|b| format!("{b:02X}")).collect()
    }

    /// The example in the README of CrashDebug, by the values that it prints for it. The README shortens the RAM with dots, so it
    /// is filled with zeros here. msp and psp are made up.
    fn example() -> String {
        let regs = [hex(&[1, 0x1000_7d58, 0x1000_7f64, 0xffff_ffff]), hex(&[0x1000_013c, 0x5678_abcd, 0x1234_5678, 0, 0x4002_c000, 0x7f, 0xfb9b_e15f, 0xacf7_3fff]), hex(&[0x1000_00dc]), hex(&[0x1000_7f68]), hex(&[0x21d, 0x23c, 0x8100_0000]), hex(&[0x1000_7f48, 0]), hex(&[0x8000_0003])].join("\r\n");
        let ram = format!("{}\r\n", "00".repeat(16)).repeat(0x800);
        let scb = hex(&[0x8200, 0x4000_0000, 8, 0xffff_ffff, 0xffff_ffff]);
        format!("**CRASH ENCOUNTERED**\r\nEnable logging and then press any key to start dump.\r\n\r\n63430300\r\n00000000\r\n{regs}\r\n{}\r\n{ram}{}\r\n{scb}\r\n\r\nEnd of dump\r\n", hex(&[0x1000_0000, 0x1000_8000]), hex(&[0xe000_ed28, 0xe000_ed3c]))
    }

    #[test]
    fn the_published_example_gives_its_registers_and_its_fault() {
        let c = read(&example());
        let of = |r: Reg| c.get(r).unwrap();
        assert_eq!([of(Reg::R(0)), of(Reg::R(4)), of(Reg::R(10)), of(Reg::R(12)), of(Reg::Sp), of(Reg::Lr), of(Reg::Pc), of(Reg::Xpsr)], [1, 0x1000_013c, 0xfb9b_e15f, 0x1000_00dc, 0x1000_7f68, 0x21d, 0x23c, 0x8100_0000]);
        assert_eq!((of(Reg::Cfsr), of(Reg::Hfsr), of(Reg::Bfar)), (0x8200, 0x4000_0000, 0xffff_ffff));
        assert_eq!((c.memory[0].0, c.memory[0].1.len(), c.notes.len()), (0x1000_0000, 0x8000, 0));
        let a = look(&c, None, None, &[]);
        let names: Vec<&str> = a.bits.iter().map(|b| b.name).collect();
        assert!(names.contains(&"PRECISERR") && names.contains(&"BFARVALID") && names.contains(&"FORCED"), "{names:?}");
        assert!(c.told[0].contains("HardFault"));
    }

    /// The sample's crash in this form: the calls have to be the same as from its printed registers.
    fn sample(ram: &str) -> String {
        let regs = hex(&[0x0800_00dc, 0x0800_00bc, 0x706d_6574, 0, 5, 4, 0, 0, 0, 0, 0, 0, 0, 0x2000_4ff0, 0x0800_0077, 0x0800_0050, 0x2100_0000, 0x2000_4fd0, 0, 3]);
        format!("build id 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c\n63430300\n00000000\n{regs}\n{ram}\n{}{}\n", hex(&[0xe000_ed28, 0xe000_ed3c]), hex(&[0x8200, 0x4000_0000, 8, 0x706d_6574, 0x706d_6574]))
    }

    #[test]
    fn a_dump_gives_the_calls_and_the_variables() {
        let p = Program::read("a.elf", include_bytes!("../../crash-sample/thermometer.elf").to_vec()).unwrap();
        let ram = hex(&[0x2000_4ff0, 0x2000_5000, 0, 0, 0, 0x0800_009b]);
        let (a, printed) = (look(&read(&sample(&ram)), Some(&p), None, &[]), look(&read(include_str!("../../crash-sample/crash.txt")), Some(&p), None, &[]));
        let pcs = |a: &super::super::Answer| a.calls.all.iter().map(|s| (s.pc, s.sp)).collect::<Vec<_>>();
        assert_eq!((pcs(&a), a.calls.whole, a.build, &a.line), (pcs(&printed), true, printed.build, &printed.line), "{}", a.calls.end);
        assert!(a.vars[1].iter().any(|v| v.name == "count" && v.value() == "5"));
        // Without the word that holds the return address the list ends there.
        let ram = hex(&[0x2000_4ff0, 0x2000_4ffc, 0, 0, 0]);
        let a = look(&read(&sample(&ram)), Some(&p), None, &[]);
        assert!(!a.calls.whole && a.calls.end.contains("the dump does not hold that memory"), "{}", a.calls.end);
    }

    #[test]
    fn a_dump_that_is_cut_or_damaged_says_so() {
        let whole = example();
        // In the registers: nothing of it is used.
        let c = read(&whole[..whole.find("DC000010").unwrap()]);
        assert!(c.is_empty() && c.careful[0].contains("is cut"), "{:?}", c.careful);
        // In the RAM: the registers are good, and what is missing is said.
        let from = whole.find("0000001000800010").unwrap();
        let c = read(&whole[..from + 18 + 34 * 16]);
        assert_eq!((c.get(Reg::Pc), c.memory[0].1.len(), c.get(Reg::Cfsr)), (Some(0x23c), 256, None));
        assert!(c.notes.iter().any(|n| n.contains("has 32768 bytes, and 256 of them are there")), "{:?}", c.notes);
        // A part that ends before it begins.
        let c = read(&whole.replace("0000001000800010", "0080001000000010"));
        assert!(c.memory.is_empty() && c.notes.iter().any(|n| n.contains("is damaged")), "{:?}", c.notes);
        let c = read(&whole.replace("\r\n\r\nEnd of dump", "\r\nACCE55ED\r\nEnd of dump"));
        assert!(c.careful.is_empty() && c.notes.len() == 1 && c.notes[0].contains("stack of CrashCatcher itself"), "{:?}", c.notes);
    }

    /// pc is 0x23c in the first dump and 0x240 in the other one.
    #[test]
    fn a_different_dump_behind_the_first_one_is_counted_and_a_repeat_is_not() {
        let a = example();
        let b = a.replace("1D0200003C020000", "1D02000040020000");
        assert_ne!(a, b);
        assert_eq!((others(&a), others(&format!("{a}{a}{a}")), others("pc = 0x08000050\n")), (Some(0), Some(0), None));
        // The other one is printed twice too, and is one dump.
        let text = format!("{a}{a}{b}{b}");
        assert_eq!((others(&text), read(&text).get(Reg::Pc)), (Some(1), Some(0x23c)));
        // Cut behind its registers, and behind its first line.
        let cut = &b[..b.find("0000001000800010").unwrap()];
        assert_eq!((others(&format!("{a}{cut}")), others(&format!("{a}63430300\r\n"))), (Some(1), Some(1)));
        // With the colours of a terminal around the first line of the other one.
        assert_eq!(others(&format!("{a}{}", b.replace("63430300", "\u{1b}[1;31m63430300\u{1b}[0m"))), Some(1));
    }

    /// With the FPU 33 words more stand before the memory.
    #[test]
    fn the_registers_of_the_fpu_are_passed_over() {
        let psr = hex(&[0x8000_0003]);
        let text = example().replace("63430300\r\n00000000", "63430300\r\n01000000").replacen(&psr, &format!("{psr}\r\n{}", hex(&[7; 33])), 1);
        let c = read(&text);
        assert_eq!((c.memory[0].0, c.get(Reg::Cfsr), c.notes.len()), (0x1000_0000, Some(0x8200), 0));
    }

    /// The same four bytes as a word of a pasted stack are no dump.
    #[test]
    fn a_word_that_looks_like_the_beginning_is_no_dump() {
        let c = read("pc = 0x08000050\nStack:\n63430300\n08000077\n");
        assert_eq!((c.get(Reg::Pc), c.stack.len()), (Some(0x0800_0050), 2));
    }
}

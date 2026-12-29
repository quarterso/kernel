//! Core dumps, not only pastes (next version, feature 8): a Zephyr core dump that the board printed on its serial log,
//! as `#CD:` lines (https://docs.zephyrproject.org/latest/services/debugging/coredump.html), read into the same
//! [`Crash`] that a paste gives, so the page and the report are the same.
//!
//! The layout follows Zephyr's own reader, `scripts/coredump/coredump_parser/log_parser.py` and its Cortex-M part: a file
//! header ("ZE", version, target, pointer size, flag, reason), an architecture block ('A') with r0 to r3, r12, lr, pc,
//! xpsr and sp (version 2 adds r4 to r11, version 3 says whether they were saved), and memory blocks ('M': first and end
//! address, then the bytes). Newer dumps can have threads ('T'), the registers of other cores ('F') and a CRC-32 of all
//! that stands before it ('C'), which is checked. In the flash partition a header of its own ("CD") with the length and a
//! sum of the bytes stands before the dump (`subsys/debug/coredump/coredump_backend_flash_partition.c`). No real dump
//! has passed yet: [`crate::unproven`] says so on every page.

use super::bits;
use super::read::{Crash, Reg, Word, cut_id, read};

/// The note on the sp of older versions of Zephyr. Nothing is missing when the stack pointer can be worked out from it.
pub(crate) const AT_FRAME: &str = "In this Zephyr core dump, sp is the address of the exception frame";

/// The note that the kind of fault is not in the dump itself.
pub(crate) const NO_STATUS: &str = "Read from a Zephyr core dump";

/// The bits of CFSR behind the numbers that the Cortex-M port of Zephyr gives its faults. Read on 25 December 2026 in the source of
/// Zephyr: `include/zephyr/fatal_types.h` has K_ERR_ARCH_START = 16, `include/zephyr/arch/arm/arch.h` counts on from there in
/// `enum k_fatal_error_reason_arch` (MemManage, bus fault, usage fault), and `arch/arm/core/cortex_m/fault.c` gives the number for
/// each bit. The number of a kind that Zephyr could not tell closer has no bit, and 37 and up are secure faults and other processors.
///
/// It is the number of one fault. `fault.c` looks at the bits one after the other and a later one overwrites the number of an
/// earlier one: an error while the registers were saved is looked at first, so 19 or 25 can hide it. `super::spoiled` holds the saved
/// registers against the program for that reason.
const ARM_REASONS: [&str; 21] = [
    "", "MSTKERR", "MUNSTKERR", "DACCVIOL", "IACCVIOL", "MLSPERR",
    "", "STKERR", "UNSTKERR", "PRECISERR", "IMPRECISERR", "IBUSERR", "LSPERR",
    "", "DIVBYZERO", "UNALIGNED", "STKOF", "NOCP", "INVPC", "INVSTATE", "UNDEFINSTR",
];

/// The number for a stack that overflowed. What the fault saved on that stack may be wrong.
pub(crate) const OVERFLOW: u32 = 2;

/// What the numbers of `enum k_fatal_error_reason` say that are the same on every processor and no fault of it. 0 is a fault that
/// is not told closer, and 1 an interrupt without a handler.
pub(crate) fn stopped(reason: u32) -> Option<&'static str> {
    match reason {
        OVERFLOW => Some("Stack overflow, found by Zephyr"),
        3 => Some("Kernel oops of Zephyr: the software stopped its own thread"),
        4 => Some("Kernel panic of Zephyr: the software stopped itself, for example after a failed assertion"),
        _ => None,
    }
}

fn bit_of(n: u32) -> Option<&'static bits::Bit> {
    (n as usize).checked_sub(16).and_then(|i| ARM_REASONS.get(i)).and_then(|name| bits::find(name))
}

/// The value of CFSR from the memory. When the crash has only the bit of the number, that is no value of the register, so the real one
/// takes its place. False when the crash has a value of its own.
pub(crate) fn real_cfsr(c: &mut Crash, v: u32) -> bool {
    if !c.by_words.contains(&Reg::Cfsr) || c.reason.is_none_or(|n| n == OVERFLOW) {
        return false;
    }
    c.by_words.remove(&Reg::Cfsr);
    c.regs.insert(Reg::Cfsr, v);
    if denied(c).is_none() {
        c.reason = None;
    }
    true
}

/// The number in the dump names a fault whose bit is not set in the CFSR of the memory: a part of a sentence. Zephyr clears those
/// bits when it handled the fault (`fault.c`), so the memory may be of a later moment, and a different bit in it of a different fault.
pub(crate) fn denied(c: &Crash) -> Option<String> {
    let n = c.reason.filter(|_| !c.by_words.contains(&Reg::Cfsr))?;
    let (b, v) = (bit_of(n)?, c.get(Reg::Cfsr)?);
    let what = if v == 0 { "shows no fault bit" } else { "does not have that bit" };
    (v >> b.bit & 1 == 0).then(|| format!("the core dump has the number {n} of Zephyr, which names {}, but CFSR in the memory is {v:#010x} and {what}. It may have been cleared or changed before it was read", b.name))
}

/// The kind of fault by the number in the dump, when neither the dump nor its log has the fault registers. That the stack
/// overflowed is not in those registers, so that number counts beside them too.
fn by_reason(c: &mut Crash) {
    if c.regs.contains_key(&Reg::Cfsr) {
        c.reason = c.reason.filter(|n| *n == OVERFLOW);
    }
    let Some(n) = c.reason else { return };
    let bit = bit_of(n);
    if let Some(b) = bit {
        c.regs.insert(Reg::Cfsr, 1 << b.bit);
        c.by_words.insert(Reg::Cfsr);
    }
    if bit.is_some() || stopped(n).is_some() {
        c.notes.retain(|x| !x.starts_with(NO_STATUS));
    }
}

/// Words of the stack that are taken, from sp up.
const STACK_WORDS: usize = 128;

/// The bytes between `#CD:BEGIN#` and `#CD:END#`, from a log that may have other lines around and between them.
pub fn zephyr_bytes(log: &str) -> Result<Vec<u8>, String> {
    let mut lines = log.lines().map(|l| l.trim()).skip_while(|l| !l.ends_with("#CD:BEGIN#"));
    if lines.next().is_none() {
        return Err("There is no Zephyr core dump in this text: no #CD:BEGIN# line.".into());
    }
    let mut out = vec![];
    for l in lines {
        if l.ends_with("#CD:END#") {
            return Ok(out);
        }
        let Some(hex) = l.split("#CD:").nth(1) else { continue };
        if hex.starts_with("ERROR") {
            return Err("The board said that writing the core dump failed (#CD:ERROR).".into());
        }
        if hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("A line of the core dump is not hexadecimal: {}", hex.chars().take(40).collect::<String>()));
        }
        out.extend((0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0)));
    }
    Err("The core dump ends before its #CD:END# line: the log was cut.".into())
}

/// A core dump as bytes, written as the log lines that [`zephyr_bytes`] reads.
pub(crate) fn as_log(b: &[u8]) -> String {
    let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
    format!("#CD:BEGIN#\n#CD:{hex}\n#CD:END#\n")
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The dump in a Zephyr flash partition that was read out as it is. The header is 16 bytes: "CD", version, length, flags, the
/// sum of the bytes and an error. The dump begins at the next multiple of the flash's write size, which the header does not
/// give: it is where a dump begins whose bytes have that sum.
pub fn partition(b: &[u8]) -> Result<&[u8], String> {
    let cut = || "the Zephyr flash partition is cut: it is shorter than its header says".to_string();
    if b.get(..2) != Some(b"CD") {
        return Err("this is no Zephyr flash partition: it does not begin with CD".into());
    }
    let (version, size, sum, error) = (u16_at(b, 2).ok_or_else(cut)?, u32_at(b, 4).ok_or_else(cut)? as usize, u16_at(b, 10).ok_or_else(cut)?, u32_at(b, 12).ok_or_else(cut)?);
    if version != 1 {
        return Err(format!("the header of the Zephyr flash partition has version {version}, and only version 1 is read"));
    }
    if error != 0 {
        return Err(format!("the board wrote down that saving this core dump failed (error {})", error as i32));
    }
    if size < 12 {
        return Err("the Zephyr flash partition holds no core dump: its length is too small".into());
    }
    let mut begins = false;
    for from in (4..=12).map(|n| 1usize << n) {
        if b.get(from..from + 2) != Some(b"ZE") {
            continue;
        }
        begins = true;
        let Some(dump) = from.checked_add(size).and_then(|end| b.get(from..end)) else { continue };
        if dump.iter().fold(0u16, |s, x| s.wrapping_add(u16::from(*x))) == sum {
            return Ok(dump);
        }
    }
    let long = b.len() >= size.saturating_add(16);
    Err(if !long { cut() } else if begins { "the bytes of the core dump in the Zephyr flash partition do not have the sum that its header says: it is cut or damaged".into() } else { "no core dump begins behind the header of the Zephyr flash partition".into() })
}

/// CRC-32 (IEEE), as Zephyr's `crc32_ieee`.
fn crc32(b: &[u8]) -> u32 {
    !b.iter().fold(u32::MAX, |c, x| (0..8).fold(c ^ u32::from(*x), |c, _| if c & 1 == 1 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 }))
}

const SHORT: &str = "The core dump is shorter than its own header says.";

/// The parts of a core dump: the registers with the version of their block, and the memory from each address.
struct Blocks<'a> {
    regs: Option<(u16, &'a [u8])>,
    memory: Vec<(u32, &'a [u8])>,
    /// The bytes of the threads block.
    threads: &'a [u8],
}

/// Takes a core dump of a 32-bit chip apart, whatever processor it is of, and holds it against its CRC when it has one.
fn blocks(b: &[u8]) -> Result<Blocks<'_>, String> {
    let short = || SHORT.to_string();
    if b.get(..2) != Some(b"ZE") {
        return Err("This is not a Zephyr core dump: it does not begin with ZE.".into());
    }
    // Pointer size as a power of two of bits: 5 is 32 bits.
    if b.get(6) != Some(&5) {
        return Err("Only core dumps of 32-bit chips are read.".into());
    }
    if b.len() < 12 {
        return Err(short());
    }
    let mut checked = false;
    let mut out = Blocks { regs: None, memory: vec![], threads: &[] };
    let mut at = 12;
    while at < b.len() {
        match b[at] {
            b'A' => {
                let version = u16_at(b, at + 1).ok_or_else(short)?;
                let n = u16_at(b, at + 3).ok_or_else(short)? as usize;
                out.regs = Some((version, b.get(at + 5..at + 5 + n).ok_or_else(short)?));
                at += 5 + n;
            }
            b'M' => {
                let (from, end) = (u32_at(b, at + 3).ok_or_else(short)?, u32_at(b, at + 7).ok_or_else(short)?);
                let n = end.checked_sub(from).ok_or("A memory block of the core dump ends before it begins.")? as usize;
                out.memory.push((from, b.get(at + 11..at + 11 + n).ok_or_else(short)?));
                at += 11 + n;
            }
            // Newer Zephyr adds a block about its threads ('T'): the bytes of its variable `_kernel`, whose address is only in the
            // ELF (dump_threads_metadata in subsys/debug/coredump/coredump_core.c).
            b'T' => {
                let n = u16_at(b, at + 3).ok_or_else(short)? as usize;
                out.threads = b.get(at + 5..at + 5 + n).ok_or_else(short)?;
                at += 5 + n;
            }
            // The registers of another core, which had not crashed.
            b'F' => {
                let n = u16_at(b, at + 3).ok_or_else(short)? as usize;
                b.get(at..at + 13 + n).ok_or_else(short)?;
                at += 13 + n;
            }
            // The CRC of everything before it.
            b'C' => {
                let version = u16_at(b, at + 1).ok_or_else(short)?;
                if version != 1 {
                    return Err(format!("The CRC block of the core dump has version {version}, and only version 1 is read."));
                }
                if u32_at(b, at + 3).ok_or_else(short)? != crc32(&b[..at]) {
                    return Err("The CRC of the core dump does not fit its bytes: it is cut or damaged.".into());
                }
                checked = true;
                at += 7;
                // As Zephyr's own reader: what stands behind the CRC is not covered by it.
                if at < b.len() {
                    return Err("The core dump goes on behind its CRC, which does not cover those bytes.".into());
                }
            }
            other => return Err(format!("The core dump has a block of a kind that is not known: {:?}.", other as char)),
        }
    }
    if b[7] & 1 == 1 && !checked {
        return Err("The core dump says that a CRC stands at its end, and there is none: it is cut.".into());
    }
    Ok(out)
}

/// Whether a dump says that it is of a RISC-V.
pub(crate) fn is_riscv(b: &[u8]) -> bool {
    b.starts_with(b"ZE") && u16_at(b, 4) == Some(4)
}

/// Where a 32-bit RISC-V was when it crashed, by Zephyr's `arch/riscv/core/coredump.c`: version 1 of the block has 18
/// registers and pc is the last, version 3 has x0 to x31 and then pc.
pub(crate) fn riscv_pc(b: &[u8]) -> Result<u32, String> {
    let (version, regs) = blocks(b)?.regs.ok_or("The core dump has no registers.")?;
    let last = match version {
        1 => 17,
        3 => 32,
        v => return Err(format!("The registers of this RISC-V core dump have version {v}, and only 1 and 3 are read.")),
    };
    if regs.len() != 4 * (last + 1) {
        return Err(format!("The registers of this RISC-V core dump take {} bytes, and version {version} has {}.", regs.len(), 4 * (last + 1)));
    }
    u32_at(regs, 4 * last).ok_or_else(|| SHORT.to_string())
}

/// A Zephyr core dump of a 32-bit Cortex-M, as the crash page reads it.
pub fn zephyr(log: &str) -> Result<Crash, String> {
    let b = zephyr_bytes(log)?;
    let short = || SHORT.to_string();
    if b.get(..2) != Some(b"ZE") {
        return Err("This is not a Zephyr core dump: it does not begin with ZE.".into());
    }
    // The code of the target: 3 is Cortex-M. Another one has other registers in the same block.
    let target = u16_at(&b, 4).ok_or_else(short)?;
    if target != 3 && b.get(6) == Some(&5) {
        let name = ["unknown", "x86", "x86-64", "Cortex-M", "RISC-V", "Xtensa", "ARM64", "Hexagon"].get(usize::from(target)).copied().unwrap_or("unknown");
        return Err(format!("Only core dumps of a Cortex-M are read. This one is of another processor ({name}, target {target})."));
    }
    let reason = u32_at(&b, 8).ok_or_else(short)?;
    let Blocks { regs, memory, threads } = blocks(&b)?;
    let mut c = Crash { threads: threads.to_vec(), reason: Some(reason), ..Crash::default() };
    if let Some((version, regs)) = regs {
        let word = |i: usize| u32_at(regs, i * 4);
        let order = [Reg::R(0), Reg::R(1), Reg::R(2), Reg::R(3), Reg::R(12), Reg::Lr, Reg::Pc, Reg::Xpsr, Reg::Sp];
        for (i, r) in order.into_iter().enumerate() {
            c.regs.insert(r, word(i).ok_or_else(short)?);
        }
        // Version 3 says whether r4 to r11 were saved. When they were not, zeros stand there.
        // Version 2 cannot say it, and only a Zephyr with CONFIG_EXTRA_EXCEPTION_INFO saves them: eight zeros are no values.
        let saved = if version > 2 { word(17).ok_or_else(short)? != 0 } else { version == 2 && (9..17).any(|i| word(i).is_some_and(|v| v != 0)) };
        if saved {
            c.kept = true;
            for k in 0..8 {
                if let Some(v) = word(9 + k) {
                    c.regs.insert(Reg::R(4 + k as u8), v);
                }
            }
        }
    }
    if !c.regs.contains_key(&Reg::Pc) {
        return Err("The core dump has no registers.".into());
    }
    // The registers of the block are the ones the exception saved: pc is where the code was.
    (c.saved, c.lr_saved) = (true, true);
    let sp = c.regs[&Reg::Sp];
    if let Some((from, bytes)) = memory.iter().find(|(from, bytes)| sp >= *from && ((sp - from) as usize) < bytes.len()) {
        let skip = (sp - from) as usize;
        c.stack = bytes[skip..].chunks_exact(4).take(STACK_WORDS).enumerate().map(|(i, w)| Word { at: Some(sp + 4 * i as u32), value: u32::from_le_bytes([w[0], w[1], w[2], w[3]]) }).collect();
    } else {
        c.notes.push("The core dump holds no memory at sp, so the stack was not read.".into());
    }
    c.memory = memory.iter().map(|(from, b)| (*from, b.to_vec())).collect();
    // Older versions of Zephyr write the address of the saved registers as sp, newer ones the stack pointer of the code that
    // crashed, which lies above them. The dump itself shows which: by where the saved registers are.
    let frame: Vec<Option<u32>> = [Reg::R(0), Reg::R(1), Reg::R(2), Reg::R(3), Reg::R(12), Reg::Lr, Reg::Pc, Reg::Xpsr].iter().map(|r| c.get(*r)).collect();
    let at = |from: u32| (0..8u32).all(|i| c.word(from.wrapping_add(4 * i)).is_some_and(|v| Some(v) == frame[i as usize]));
    let pad: u32 = if c.regs[&Reg::Xpsr] & 1 << 9 != 0 { 4 } else { 0 };
    let mut below = [32u32, 104].iter().any(|n| at(sp.wrapping_sub(n + pad))).then_some(sp);
    // Before October 2026 Zephyr left out the word that evens the stack on an Armv8-M.
    if below.is_none() && [32u32, 104].iter().any(|n| at(sp.wrapping_sub(*n))) {
        below = Some(sp.wrapping_add(pad));
    }
    // Version 3 of the registers is newer than that change. A frame with a word to even it out was still written in another way.
    let newer = regs.is_some_and(|r| r.0 >= 3) && pad == 0;
    let begins = below.is_none() && !c.stack.is_empty() && c.stack.iter().zip(&frame).all(|(w, r)| Some(w.value) == *r);
    if begins {
        c.notes.push(format!("{AT_FRAME} (sp = {sp:#010x}) that the fault saved (r0 to r3, r12, lr, pc, xPSR), not the stack pointer of the code that was running. That one lies above the frame: 32 bytes higher for a basic frame, more with floating point or alignment. The stack words begin with the frame."));
    } else if below.is_some() || newer {
        c.code_sp = below.or(Some(sp));
    } else {
        c.notes.push(format!("Whether sp ({sp:#010x}) is the stack pointer of the code that was running is not known. Older versions of Zephyr write the address of the exception frame there, and the frame was not found in the dump."));
    }
    c.notes.push(format!("{NO_STATUS} (reason {reason}). It has no fault status registers: CFSR and HFSR are not in it."));
    Ok(c)
}

/// A core dump with what its log says, and the kind of fault by the number in the dump when the log does not say it.
pub(crate) fn with_log(log: &str) -> Result<Crash, String> {
    let mut c = beside(log)?;
    by_reason(&mut c);
    Ok(c)
}

/// A core dump with what the log says of the same fault. Zephyr prints the kind of fault before the dump, which has none
/// (`arch/arm/core/cortex_m/fault.c`, `kernel/fatal.c`). The lines are used only when their pc is the pc of the dump: a log
/// can hold several crashes. The build ID is the last one that was printed before the dump.
fn beside(log: &str) -> Result<Crash, String> {
    let mut c = zephyr(log)?;
    let lines: Vec<&str> = log.lines().take_while(|l| !l.trim().ends_with("#CD:BEGIN#")).collect();
    if let Some((id, _)) = lines.iter().rev().find_map(|l| cut_id(&l.to_lowercase())) {
        c.build_id = id;
    }
    // From behind the crash or the start before this one.
    let ends = |l: &&str| l.contains("ZEPHYR FATAL ERROR");
    let from = lines.iter().rposition(ends).and_then(|last| lines[..last].iter().rposition(|l| ends(l) || l.contains("*** Booting Zephyr"))).map_or(0, |n| n + 1);
    let Some(first) = lines[from..].iter().position(|l| { let l = l.to_lowercase(); l.contains("fault *****") || l.contains("fault! exc #") }) else { return Ok(c) };
    let said = read(&lines[from + first..].join("\n"));
    let here = c.regs[&Reg::Pc];
    match said.get(Reg::Pc) {
        Some(v) if v == here && !said.twice.contains(&Reg::Pc) => {}
        Some(v) if v == here => {
            c.notes.push("The fault lines before the core dump were not used: they give more than one pc.".into());
            return Ok(c);
        }
        Some(v) => {
            c.notes.push(format!("The fault lines before the core dump were not used: their pc is {v:#010x}, and the pc of the dump is {here:#010x}. They are of another crash."));
            return Ok(c);
        }
        None => {
            c.notes.push("The fault lines before the core dump were not used: they give no pc, so nothing shows that they are of the same crash.".into());
            return Ok(c);
        }
    }
    for r in [Reg::Cfsr, Reg::Hfsr, Reg::Mmfar, Reg::Bfar, Reg::Sfsr, Reg::Sfar, Reg::ExcReturn] {
        if let Some(v) = said.get(r) {
            c.regs.insert(r, v);
        }
        if said.by_words.contains(&r) {
            c.by_words.insert(r);
        }
        if said.twice.contains(&r) {
            c.twice.insert(r);
        }
    }
    if c.regs.contains_key(&Reg::Cfsr) {
        c.notes.retain(|n| !n.starts_with(NO_STATUS));
    }
    (c.said, c.clear) = (said.said, said.clear);
    c.notes.extend(said.notes);
    c.careful.extend(said.careful);
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dump made by the layout above: header, architecture block version 2, and one memory block at sp.
    fn dump(regs: &[u32], sp: u32, stack: &[u32]) -> String {
        let mut b: Vec<u8> = b"ZE".to_vec();
        b.extend(2u16.to_le_bytes());
        b.extend(3u16.to_le_bytes());
        b.extend([5, 0]);
        b.extend(0u32.to_le_bytes());
        b.push(b'A');
        b.extend(2u16.to_le_bytes());
        b.extend(((regs.len() * 4) as u16).to_le_bytes());
        regs.iter().for_each(|r| b.extend(r.to_le_bytes()));
        b.push(b'M');
        b.extend(1u16.to_le_bytes());
        b.extend(sp.to_le_bytes());
        b.extend((sp + 4 * stack.len() as u32).to_le_bytes());
        stack.iter().for_each(|w| b.extend(w.to_le_bytes()));
        let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let lines: Vec<String> = hex.as_bytes().chunks(64).map(|c| format!("#CD:{}", std::str::from_utf8(c).unwrap())).collect();
        format!("*** Booting Zephyr ***\nE: >>> ZEPHYR FATAL ERROR 0\n#CD:BEGIN#\n{}\n#CD:END#\nmore log\n", lines.join("\n"))
    }

    #[test]
    fn a_zephyr_core_dump_in_a_log_gives_the_registers_and_the_stack() {
        let mut regs = vec![0x080000dc, 0x080000bc, 0x706d6574, 0, 0, 0x08000077, 0x08000050, 0x21000000, 0x20004fd0];
        regs.extend((4..12).map(|r| r as u32));
        let c = zephyr(&dump(&regs, 0x20004fd0, &[0x080000dc, 0x080000bc, 0x706d6574])).unwrap();
        assert_eq!((c.get(Reg::Pc), c.get(Reg::Lr), c.get(Reg::Sp), c.get(Reg::R(4)), c.get(Reg::R(11))), (Some(0x08000050), Some(0x08000077), Some(0x20004fd0), Some(4), Some(11)));
        assert!(c.saved);
        assert_eq!(c.stack.iter().map(|w| (w.at, w.value)).collect::<Vec<_>>(), [(Some(0x20004fd0), 0x080000dc), (Some(0x20004fd4), 0x080000bc), (Some(0x20004fd8), 0x706d6574)]);
        assert!(c.notes.iter().any(|n| n.contains("no fault status registers")));
    }

    #[test]
    fn a_long_dump_in_the_serial_log_is_found_and_read_as_a_paste_would_be() {
        let mut regs = vec![0x080000dc, 0x080000bc, 0x706d6574, 0, 0, 0x08000077, 0x08000050, 0x21000000, 0x20004000];
        regs.extend((4..12).map(|r| r as u32));
        // 4 KB of stack: far more lines than a screen.
        let stack: Vec<u32> = (0..1024).map(|i| if i == 5 { 0x08000077 } else { i }).collect();
        let text = dump(&regs, 0x20004000, &stack);
        let mut log: Vec<String> = (0..30).map(|i| format!("temp={i}")).collect();
        log.extend(text.lines().map(String::from));
        assert!(log.len() > 100);
        let found = crate::monitor::fault(&log).expect("the dump is found in the log");
        let c = super::super::read::read(&found);
        assert_eq!((c.get(Reg::Pc), c.get(Reg::Lr)), (Some(0x08000050), Some(0x08000077)));
        assert!(c.careful.is_empty(), "{:?}", c.careful);
        // A threads block of newer Zephyr is passed over.
        let mut b = zephyr_bytes(&text).unwrap();
        b.extend([b'T', 1, 0, 4, 0, 9, 9, 9, 9]);
        let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
        assert!(zephyr(&format!("#CD:BEGIN#\n#CD:{hex}\n#CD:END#")).is_ok());
    }

    #[test]
    fn a_cut_or_broken_dump_is_said_and_never_read_half() {
        let full = dump(&[1, 2, 3, 4, 5, 6, 7, 8, 9], 0x2000_0000, &[1]);
        assert!(zephyr("no dump here").unwrap_err().contains("no #CD:BEGIN#"));
        assert!(zephyr(full.split("#CD:END#").next().unwrap()).unwrap_err().contains("cut"));
        assert!(zephyr("#CD:BEGIN#\n#CD:ERROR CANNOT DUMP#\n#CD:END#").unwrap_err().contains("failed"));
        assert!(zephyr("#CD:BEGIN#\n#CD:5a45\n#CD:END#").is_err());
        assert!(zephyr("#CD:BEGIN#\n#CD:4142\n#CD:END#").unwrap_err().contains("not a Zephyr core dump"));
    }

    #[test]
    fn the_crc_the_target_and_the_saved_flag_of_newer_dumps_count() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let log = |b: &[u8]| format!("#CD:BEGIN#\n#CD:{}\n#CD:END#\n", b.iter().map(|x| format!("{x:02x}")).collect::<String>());
        // Version 3: 17 registers, "not saved" and an offset.
        let mut regs: Vec<u32> = (1..=17).collect();
        regs.extend([0, 0]);
        let mut b = zephyr_bytes(&dump(&regs, 9, &[1])).unwrap();
        b[13] = 3;
        let c = zephyr(&log(&b)).unwrap();
        assert_eq!((c.get(Reg::Pc), c.get(Reg::R(4))), (Some(7), None));
        // Another core (F), then the CRC that the flag announces.
        b[7] = 1;
        assert!(zephyr(&log(&b)).unwrap_err().contains("there is none"));
        b.extend([b'F', 1, 0, 4, 0, 1, 0, 0, 0, 0, 0, 0, 0x20, 9, 9, 9, 9]);
        let sum = crc32(&b);
        b.extend([b'C', 1, 0]);
        b.extend(sum.to_le_bytes());
        assert!(zephyr(&log(&b)).is_ok());
        let more = [&b[..], &[b'T', 1, 0, 0, 0]].concat();
        assert!(zephyr(&log(&more)).unwrap_err().contains("goes on behind its CRC"));
        b[17] ^= 1;
        assert!(zephyr(&log(&b)).unwrap_err().contains("CRC"));
        // RISC-V has other registers in the same block.
        b[4] = 4;
        assert!(zephyr(&log(&b)).unwrap_err().contains("RISC-V"));
    }

    /// Zephyr's "sp" in a core dump is where the exception frame lies, not the sp of the code that was running.
    #[test]
    fn the_sp_of_a_zephyr_dump_is_said_to_be_the_exception_frame() {
        let mut regs = vec![0x080000dc, 0x080000bc, 0x706d6574, 0, 0, 0x08000077, 0x08000050, 0x21000000, 0x20004fd0];
        regs.extend((4..12).map(|r| r as u32));
        let c = zephyr(&dump(&regs, 0x20004fd0, &[0x080000dc, 0x080000bc, 0x706d6574])).unwrap();
        let note = c.notes.iter().find(|n| n.contains("exception frame")).expect("a note on sp");
        assert!(note.contains("0x20004fd0") && note.contains("not the stack pointer"), "{note}");
        assert_eq!(c.code_sp, None);
    }

    /// Since 2024 Zephyr writes the stack pointer of the code itself (z_arm_set_fault_sp in
    /// arch/arm/include/cortex_m/exception.h: the frame + 32, + 72 with the FPU's registers, and 4 more by bit 9 of xPSR).
    #[test]
    fn the_sp_of_a_newer_zephyr_dump_is_the_one_of_the_code() {
        let frame = [0x080000dc, 0x080000bc, 0x706d6574, 0, 0, 0x08000077, 0x08000050, 0x21000000];
        let regs = |sp: u32| [&frame[..], &[sp], &[0; 8]].concat();
        let stack = [&frame[..], &[7, 8, 9, 0x0800009b]].concat();
        let c = zephyr(&dump(&regs(0x20004ff0), 0x20004fd0, &stack)).unwrap();
        assert_eq!((c.code_sp, c.stack[0].value, c.word(0x20004ffc), c.word(0x20005000)), (Some(0x20004ff0), 7, Some(0x0800009b), None));
        assert!(!c.notes.iter().any(|n| n.contains("exception frame")), "{:?}", c.notes);
        // Eight zeros for r4 to r11 are no values, or a frame would be counted from 0.
        assert_eq!((c.kept, c.get(Reg::R(4)), c.get(Reg::R(7))), (false, None, None));
        // The dump begins at sp, so nothing shows which of the two it is.
        let c = zephyr(&dump(&regs(0x20004ff0), 0x20004ff0, &[7, 8, 9, 0x0800009b])).unwrap();
        assert_eq!(c.code_sp, None);
        assert!(c.notes.iter().any(|n| n.contains("is not known")), "{:?}", c.notes);
    }

    /// Bit 9 of xPSR: a word evens the stack above the saved registers. Zephyr counts it since October 2026 on an Armv8-M
    /// too, and before that sp was the address right behind the eight registers. The stack pointer of the code is the same.
    #[test]
    fn the_word_that_evens_the_stack_is_counted_once() {
        let frame = [0x080000dc, 0x080000bc, 0x706d6574, 0, 0, 0x08000077, 0x08000050, 0x21000200];
        let stack = [&frame[..], &[0, 8, 9, 0x0800009b]].concat();
        for sp in [0x20004ff0, 0x20004ff4] {
            let regs = [&frame[..], &[sp], &[0; 8]].concat();
            assert_eq!(zephyr(&dump(&regs, 0x20004fd0, &stack)).unwrap().code_sp, Some(0x20004ff4), "{sp:#x}");
        }
        // With the registers of the FPU the frame has 26 words: 104 bytes.
        let stack = [&frame[..], &[0; 18], &[0, 8]].concat();
        let regs = [&frame[..], &[0x20005004], &[0; 8]].concat();
        assert_eq!(zephyr(&dump(&regs, 0x20004f98, &stack)).unwrap().code_sp, Some(0x20005004));
    }

    /// The lines as Zephyr prints them before a dump (arch/arm/core/cortex_m/fault.c and arch/arm/core/fatal.c).
    fn lines(pc: &str, address: &str) -> String {
        format!("[00:00:14.237,609] <err> os: ***** BUS FAULT *****\n[00:00:14.243,408] <err> os:   Precise data bus error\n[00:00:14.249,481] <err> os:   BFAR Address: {address}\n[00:00:14.255,798] <err> os: r0/a1:  0x080000dc  r1/a2:  0x080000bc  r2/a3:  0x706d6574\n[00:00:14.265,045] <err> os: r3/a4:  0x00000000 r12/ip:  0x00000000 r14/lr:  0x08000077\n[00:00:14.274,261] <err> os:  xpsr:  0x21000000\n[00:00:14.279,846] <err> os: Faulting instruction address (r15/pc): {pc}\n[00:00:14.281,000] <err> os: >>> ZEPHYR FATAL ERROR 25: Unknown error on CPU 0\n[00:00:14.282,000] <err> os: Current thread: 0x20000a30 (main)\n")
    }

    fn logged(before: &str) -> Crash {
        let regs = [&[0x080000dc, 0x080000bc, 0x706d6574, 0, 0, 0x08000077, 0x08000050, 0x21000000, 0x20004fd0][..], &[0; 8]].concat();
        let text = dump(&regs, 0x20004fd0, &[0x080000dc, 0x080000bc, 0x706d6574]);
        read(&format!("{before}{}", &text[text.find("#CD:BEGIN#").unwrap()..]))
    }

    /// PRECISERR and BFARVALID are bits 9 and 15 of CFSR (Arm DDI 0403E.e, B3.2.15): 0x8200.
    #[test]
    fn the_fault_lines_before_a_dump_give_the_kind_of_fault() {
        let c = logged(&lines("0x08000050", "0x706d6574"));
        assert_eq!((c.get(Reg::Cfsr), c.get(Reg::Bfar), c.by_words.contains(&Reg::Cfsr)), (Some(0x8200), Some(0x706d6574), true));
        assert!(!c.notes.iter().any(|n| n.contains("no fault status registers")), "{:?}", c.notes);
        // Of two crashes in one log the last one before the dump counts.
        let c = logged(&(lines("0x08000060", "0x11111110") + "#### rebooting\n" + &lines("0x08000050", "0x706d6574")));
        assert_eq!((c.get(Reg::Cfsr), c.get(Reg::Bfar)), (Some(0x8200), Some(0x706d6574)));
        // The build ID is the last one that was printed before the dump.
        let c = logged("build id: 1111111111111111\n*** Booting Zephyr OS ***\nbuild id: 5e1f0c0de0fa5e45\n");
        assert_eq!(c.build_id, "5e1f0c0de0fa5e45");
    }

    /// A log as a terminal saves it: Zephyr colours its error lines, and the codes stand around the marks of the dump too.
    #[test]
    fn a_log_with_colours_is_read_as_one_without() {
        let regs = [&[0x080000dc, 0x080000bc, 0x706d6574, 0, 0, 0x08000077, 0x08000050, 0x21000000, 0x20004fd0][..], &[0; 8]].concat();
        let text = dump(&regs, 0x20004fd0, &[0x080000dc, 0x080000bc, 0x706d6574]);
        let log = format!("{}{}", lines("0x08000050", "0x706d6574"), &text[text.find("#CD:BEGIN#").unwrap()..]);
        let coloured: String = log.lines().map(|l| format!("\u{1b}[1;31m{l}\u{1b}[0m\r\n")).collect();
        assert_eq!(read(&coloured), read(&log));
        assert_eq!(read(&coloured).get(Reg::Cfsr), Some(0x8200));
    }

    /// The short form of Zephyr (CONFIG_FAULT_DUMP=1) gives the three parts of CFSR as numbers: BFSR 0x82 is 0x8200.
    #[test]
    fn the_short_fault_lines_count_too() {
        let c = logged("E: Fault! EXC #5\nE: MMFSR: 0x0, BFSR: 0x82, UFSR: 0x0\nE: Faulting instruction address (r15/pc): 0x08000050\nE: >>> ZEPHYR FATAL ERROR 25: Unknown error on CPU 0\n");
        assert_eq!((c.get(Reg::Cfsr), c.by_words.len()), (Some(0x8200), 0), "{:?}", c.notes);
    }

    /// By hand from the enum in `include/zephyr/arch/arm/arch.h`, which begins at 16, and the numbers of the bits in CFSR (Arm DDI
    /// 0403E.e, B3.2.15). The first of each of the three groups is the one that is not told closer.
    #[test]
    fn each_number_of_zephyr_is_the_bit_that_its_source_gives_it_for() {
        let bit = |n: u32| {
            let mut c = Crash { reason: Some(n), ..Crash::default() };
            by_reason(&mut c);
            c.get(Reg::Cfsr).map(u32::trailing_zeros)
        };
        let memory = [(16, None), (17, Some(4)), (18, Some(3)), (19, Some(1)), (20, Some(0)), (21, Some(5))];
        let bus = [(22, None), (23, Some(12)), (24, Some(11)), (25, Some(9)), (26, Some(10)), (27, Some(8)), (28, Some(13))];
        let usage = [(29, None), (30, Some(25)), (31, Some(24)), (32, Some(20)), (33, Some(19)), (34, Some(18)), (35, Some(17)), (36, Some(16))];
        for (n, want) in memory.into_iter().chain(bus).chain(usage) {
            assert_eq!(bit(n), want, "{n}");
        }
        // Zephyr's own numbers, the secure faults behind the usage faults, and what is not known.
        for n in [0, 1, 2, 3, 4, 15, 37, 44, 45, u32::MAX] {
            assert_eq!(bit(n), None, "{n}");
        }
    }

    /// What must not pass: lines of another crash, or of no crash that can be told.
    #[test]
    fn fault_lines_of_another_crash_are_not_joined() {
        for (before, why) in [
            (lines("0x08000060", "0x706d6574"), "their pc is 0x08000060, and the pc of the dump is 0x08000050"),
            ("***** BUS FAULT *****\n  Precise data bus error\n  BFAR Address: 0x706d6574\n".to_string(), "they give no pc"),
        ] {
            let c = logged(&before);
            assert_eq!((c.get(Reg::Cfsr), c.get(Reg::Bfar), c.by_words.len()), (None, None, 0));
            assert!(c.notes.iter().any(|n| n.contains(why)) && c.notes.iter().any(|n| n.contains("no fault status registers")), "{:?}", c.notes);
        }
        // Without such lines nothing is said of them.
        assert!(!logged("temp=23.5\n").notes.iter().any(|n| n.contains("fault lines")));
    }
}

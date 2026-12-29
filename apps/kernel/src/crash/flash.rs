//! Whether the program memory of the chip holds the program of an ELF. Most projects for a Cortex-M print no build ID, and then
//! this is what proves that the ELF is the build that ran: each byte that the ELF loads is compared with the byte at the same
//! address, read out as a file (`crash::picture`) or saved in the core dump itself.
//!
//! An address is the one that a part is loaded to, not the one that it runs at: the first values of `.data` lie in the flash.
//! What is missing is named and never counted as the same. Code that is loaded into the RAM has to be there too. It can be changed
//! there, so a difference in it is no proof of a different build.

use super::program::{Loaded, Program};
use super::read::Crash;

/// So many bytes at the beginning of the program can be written after the link: the header of an image for MCUboot, or the
/// checksum in the vector table of an NXP LPC. The ELF has 0 there. Such a word is no difference, and it is said.
const HEAD: u32 = 32;

/// With fewer bytes than these a file shows nothing of its address.
const FEW: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Says {
    /// Nothing of the program is in the memory that the crash has.
    Nothing,
    Same(String),
    Other(String),
    /// The build ID is that of the ELF, and the code is not.
    Doubt(String),
    /// It proves nothing, and why.
    Open(String),
}

#[derive(Default)]
struct Found {
    /// Bytes that the ELF loads, and those of them that are the same in the memory.
    all: usize,
    same: usize,
    /// Bytes of code that the memory holds.
    code: usize,
    /// The first address with another byte, and how many there are.
    code_differs: Option<(u32, usize)>,
    data_differs: Option<(u32, usize)>,
    /// The same for what is loaded into the RAM.
    ram_differs: Option<(u32, usize)>,
    /// From, and up to. Not in the memory.
    missing: Vec<(u64, u64)>,
    /// Some of that is loaded into the RAM.
    ram_missing: bool,
    /// Words of [`HEAD`] that were written after the link.
    head: bool,
    /// The memory has two values for one address.
    two: bool,
    /// The build ID where this ELF has its own.
    id: Option<String>,
    /// The first byte of code in the memory, and whether another one follows.
    first: Option<u8>,
    varied: bool,
}

impl Found {
    fn lacks(&mut self, from: u64, to: u64) {
        match self.missing.last_mut() {
            // The few bytes between two parts are read along.
            Some(l) if from >= l.1 && from - l.1 < 64 => l.1 = to,
            _ => self.missing.push((from, to)),
        }
    }

    fn nothing(&self) -> bool {
        self.same == 0 && !self.head && self.id.is_none() && self.code_differs.is_none() && self.data_differs.is_none() && self.ram_differs.is_none()
    }

    /// The one value that all code reads as, when it is what an erased or a protected chip gives, and not what the ELF has.
    fn blank(&self) -> Option<u8> {
        self.first.filter(|v| self.code_differs.is_some() && !self.varied && matches!(v, 0 | 0xff))
    }
}

/// What the memory has at these addresses. None when it has nothing there.
fn held(memory: &[(u32, &[u8])], at: u32, n: usize, two: &mut bool) -> Option<Vec<Option<u8>>> {
    let (from, to) = (u64::from(at), u64::from(at) + n as u64);
    let mut out: Option<Vec<Option<u8>>> = None;
    for (start, b) in memory {
        let start = u64::from(*start);
        let (a, z) = (start.max(from), (start + b.len() as u64).min(to));
        if a >= z {
            continue;
        }
        let out = out.get_or_insert_with(|| vec![None; n]);
        for i in a..z {
            let (v, place) = (b[(i - start) as usize], &mut out[(i - from) as usize]);
            *two |= place.is_some_and(|old| old != v);
            *place = Some(v);
        }
    }
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// The ID that the memory has where the note of the ELF has its own. The twelve bytes with the lengths and the kind of the note,
/// and the name GNU behind them, have to be the same, or it is no such note.
fn id_at(want: &[u8], got: &[Option<u8>], id: &str) -> Option<String> {
    let own: Vec<u8> = (0..id.len()).step_by(2).map(|i| u8::from_str_radix(id.get(i..i + 2)?, 16).ok()).collect::<Option<_>>()?;
    if own.is_empty() {
        return None;
    }
    let note = [&b"GNU\0"[..], &own].concat();
    let from = want.windows(note.len()).position(|w| w == note)?.checked_sub(12)?;
    let there: Vec<u8> = got.get(from..from + 12 + note.len())?.iter().copied().collect::<Option<_>>()?;
    (there[..16] == want[from..from + 16]).then(|| hex(&there[16..]))
}

/// The first address of the program outside of the RAM.
fn begins(p: &Program) -> Option<u32> {
    p.loaded().filter(|(l, _)| !l.note && !l.ram).map(|(l, _)| l.at).min()
}

/// Whether this byte of a part is in a word that can be written after the link ([`HEAD`]).
fn after_link(l: &Loaded, want: &[u8], i: usize, begins: Option<u32>) -> bool {
    let at = l.at + i as u32;
    let zero = || i.checked_sub((at & 3) as usize).and_then(|from| want.get(from..from + 4)) == Some(&[0; 4][..]);
    !l.ram && begins.and_then(|b| at.checked_sub(b)).is_some_and(|n| n < HEAD) && zero()
}

fn compare(memory: &[(u32, &[u8])], p: &Program) -> Found {
    let mut f = Found::default();
    let begins = begins(p);
    for (l, want) in p.loaded() {
        let got = held(memory, l.at, want.len(), &mut f.two);
        if l.note {
            // Many linker scripts leave the notes out of the image, so one that is missing is no gap.
            if let Some(id) = got.and_then(|g| id_at(want, &g, &p.build_id)) {
                f.id = Some(id);
            }
            continue;
        }
        f.all += want.len();
        let Some(got) = got else {
            f.lacks(u64::from(l.at), u64::from(l.at) + want.len() as u64);
            f.ram_missing |= l.ram;
            continue;
        };
        for (i, (w, g)) in want.iter().zip(got).enumerate() {
            let at = l.at + i as u32;
            let Some(g) = g else {
                f.lacks(u64::from(at), u64::from(at) + 1);
                f.ram_missing |= l.ram;
                continue;
            };
            if l.code {
                f.code += 1;
                f.varied |= f.first.is_some_and(|first| first != g);
                f.first = f.first.or(Some(g));
            }
            if *w == g {
                f.same += 1;
            } else if after_link(l, want, i, begins) {
                f.head = true;
            } else {
                let differs = if l.ram { &mut f.ram_differs } else if l.code { &mut f.code_differs } else { &mut f.data_differs };
                *differs = Some(differs.map_or((at, 1), |(first, n)| (first, n + 1)));
            }
        }
    }
    f
}

/// Where the memory of a crash has other bytes than the ELF, in what the program itself does not change. The build can be the right
/// one all the same: a checksum or settings may have been written after the link, or the chip was programmed again after the crash.
/// So a value that is read there is not proven.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Differs {
    /// From, and up to, by address.
    parts: Vec<(u64, u64)>,
    /// Of the constants: the first address, and how many bytes. Words of [`HEAD`] are not counted.
    constants: Option<(u64, u64)>,
    head: bool,
}

impl Differs {
    /// The first of these addresses where the two have different bytes.
    pub(crate) fn within(&self, at: u32, n: usize) -> Option<u32> {
        let (from, to) = (u64::from(at), u64::from(at) + n as u64);
        let next = self.parts.get(self.parts.partition_point(|part| part.1 <= from))?;
        (next.0 < to).then(|| next.0.max(from) as u32)
    }

    /// What the page says of it. `told` is whether the words at the beginning are said with the build.
    pub(crate) fn text(&self, told: bool) -> Option<String> {
        let mut out = vec![];
        if let Some((at, n)) = self.constants {
            let is = if n == 1 { "1 byte of the constants is".to_string() } else { format!("{n} bytes of the constants are") };
            out.push(format!("In the memory that was read out, {is} not the same as in this ELF, the first one at {at:#010x}. A checksum or settings may have been written there after the link, or the chip was programmed or erased after the crash."));
        }
        if self.head && !(told && out.is_empty()) {
            out.push(head_text());
        }
        if out.is_empty() {
            return None;
        }
        out.push("A value that is read from such bytes is Not checked. This does not change the result for values from the rest of the memory.".into());
        Some(out.join(" "))
    }
}

fn head_text() -> String {
    format!("Words in the first {HEAD} bytes of the program that are 0 in the ELF have different values, as after signing for MCUboot or with a checksum of the vector table.")
}

/// All of a memory counts here, also where two parts of it have different values, and words of the text with their addresses.
pub(crate) fn differs(c: &Crash, p: &Program) -> Differs {
    fn one_more(all: &mut Vec<(u64, u64)>, at: u64) {
        match all.last_mut() {
            Some(l) if l.1 == at => l.1 = at + 1,
            _ => all.push((at, at + 1)),
        }
    }
    fn joined(mut all: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
        all.sort_unstable();
        let mut out: Vec<(u64, u64)> = vec![];
        for (from, to) in all {
            match out.last_mut() {
                Some(l) if from <= l.1 => l.1 = l.1.max(to),
                _ => out.push((from, to)),
            }
        }
        out
    }
    let words: Vec<(u32, [u8; 4])> = c.stack.iter().filter_map(|w| Some((w.at?, w.value.to_le_bytes()))).collect();
    let memory: Vec<(u32, &[u8])> = c.memory.iter().map(|(at, b)| (*at, b.as_slice())).chain(words.iter().map(|(at, b)| (*at, b.as_slice()))).collect();
    let (begins, mut parts, mut constants, mut head) = (begins(p), vec![], vec![], false);
    for (l, want) in p.loaded().filter(|(l, _)| !l.varies) {
        let own = u64::from(l.at);
        for (at, b) in &memory {
            let at = u64::from(*at);
            for i in own.max(at)..(own + want.len() as u64).min(at + b.len() as u64) {
                let n = (i - own) as usize;
                if want[n] == b[(i - at) as usize] {
                    continue;
                }
                one_more(&mut parts, i);
                if l.note || l.code {
                    continue;
                }
                if after_link(l, want, n, begins) {
                    head = true;
                } else {
                    one_more(&mut constants, i);
                }
            }
        }
    }
    let constants = joined(constants);
    let count: u64 = constants.iter().map(|(from, to)| to - from).sum();
    Differs { parts: joined(parts), constants: constants.first().map(|first| (first.0, count)), head }
}

/// What the memory of a crash says of this ELF.
pub(crate) fn says(c: &Crash, p: &Program) -> Says {
    let memory: Vec<(u32, &[u8])> = c.memory.iter().map(|(at, b)| (*at, b.as_slice())).collect();
    let f = compare(&memory, p);
    if f.nothing() {
        return Says::Nothing;
    }
    if p.cut {
        return Says::Open("The program memory was not compared: this ELF is cut off or damaged, or too large, so not all bytes of the program were read from it.".into());
    }
    if f.two {
        return Says::Open("The program memory was not compared: two parts of it have different values for one address.".into());
    }
    if let Some(id) = f.id.as_ref().filter(|id| **id != p.build_id) {
        return Says::Other(format!("This is a different build. The program memory has build ID {id}, and this ELF has {}.", p.build_id));
    }
    let bytes = |n: usize| if n == 1 { "1 byte".to_string() } else { format!("{n} bytes") };
    if let Some(v) = f.blank() {
        return Says::Open(format!("The program memory proves nothing: its code reads as {v:02x} everywhere. The chip was erased, or it is protected from being read."));
    }
    if let Some((at, n)) = f.code_differs {
        let what = format!("Of {} of code that were read out, {n} {} not the same as in this ELF, the first one at {at:#010x}.", bytes(f.code), if n == 1 { "is" } else { "are" });
        return if f.id.is_some() { Says::Doubt(format!("The build ID in the program memory is that of this ELF, but the code is not. {what} The memory may be damaged, or a part of it was written again.")) } else { Says::Other(format!("This is a different build, or the address of the memory file is wrong. {what}")) };
    }
    let since = "It is the program that crashed, unless the chip was programmed again before it was read out.";
    let head = if f.head { format!(" {}", head_text()) } else { String::new() };
    if let Some(id) = &f.id {
        return Says::Same(format!("The build ID in the program memory is that of this ELF: {id}.{head} {since}"));
    }
    if let Some((at, n)) = f.ram_differs {
        return Says::Open(format!("Of what this ELF loads into the RAM, {} {} not the same in the memory, the first one at {at:#010x}. It may have been changed there while the program ran, or this is a different build.", bytes(n), if n == 1 { "is" } else { "are" }));
    }
    if let Some((at, n)) = f.data_differs {
        return Says::Open(format!("In the program memory {} of the constants {} not the same as in this ELF, the first one at {at:#010x}. This may be a different build, or something was written there after the link.", bytes(n), if n == 1 { "is" } else { "are" }));
    }
    if !f.missing.is_empty() {
        let more = if f.missing.len() > 3 { format!(", and {} more parts", f.missing.len() - 3) } else { String::new() };
        let ram = if f.ram_missing { " This ELF loads a part of the program into the RAM. Read out the RAM at these addresses too, and add it as a file." } else { "" };
        let parts: Vec<String> = f.missing.iter().take(3).map(|(a, z)| format!("{a:#010x} up to {z:#010x}")).collect();
        return Says::Open(format!("The program memory was not read out whole: {} of {} are there, and they are the same as in this ELF. Missing: {}{more}.{ram}", f.same, bytes(f.all), parts.join(", ")));
    }
    Says::Same(format!("The program memory is the same as in this ELF: all {} that it loads.{head} {since}", bytes(f.all)))
}

/// Whether a file with memory holds a part of the program that is loaded outside of the RAM.
pub(crate) fn touches(p: &Program, at: u32, bytes: &[u8]) -> bool {
    p.loaded().any(|(l, b)| !l.ram && meets(l.at, b, at, bytes))
}

/// The same with what is loaded into the RAM.
pub(crate) fn covers(p: &Program, at: u32, bytes: &[u8]) -> bool {
    p.loaded().any(|(l, b)| meets(l.at, b, at, bytes))
}

fn meets(a: u32, x: &[u8], b: u32, y: &[u8]) -> bool {
    u64::from(a) < u64::from(b) + y.len() as u64 && u64::from(b) < u64::from(a) + x.len() as u64
}

/// Whether a file holds so little of the program that its address is not shown by it, or only what a protected chip gives. Code
/// that differs is said with the build. Constants that differ in a file without code show no address: zeros alone can match.
pub(crate) fn shows_nothing(p: &Program, at: u32, bytes: &[u8]) -> bool {
    let f = compare(&[(at, bytes)], p);
    f.id.is_none() && (f.same < FEW || f.code == 0 && f.data_differs.is_some()) || f.blank().is_some()
}

/// The first address of the program and the one behind its last byte, outside of the RAM. None when all of it is in the RAM.
pub(crate) fn range(p: &Program) -> Option<(u64, u64)> {
    ends(p, false)
}

/// The same, and where a program lies that is all in the RAM.
pub(crate) fn span(p: &Program) -> Option<(u64, u64)> {
    ends(p, false).or_else(|| ends(p, true))
}

fn ends(p: &Program, ram: bool) -> Option<(u64, u64)> {
    let ends = || p.loaded().filter(|(l, _)| !l.note && (ram || !l.ram)).map(|(l, b)| (u64::from(l.at), u64::from(l.at) + b.len() as u64));
    Some((ends().map(|e| e.0).min()?, ends().map(|e| e.1).max()?))
}

#[cfg(test)]
mod tests {
    use super::super::read::Reg;
    use super::super::{Build, look};
    use super::*;

    const SAMPLE: &[u8] = include_bytes!("../../crash-sample/thermometer.elf");
    /// Linked by GCC and GNU ld (`crash-sample`). By `objdump -h`: .text 72 bytes at 0x08000000, .rodata 28 at 0x08000048,
    /// both from 0x10000 in the file, .data 4 bytes at 0x08010064 from 0x10064 on, and the note with the build ID at 0x8000.
    const GCC: &[u8] = include_bytes!("../../crash-sample/release-debug.elf");

    fn of(elf: &[u8], memory: &[(u32, &[u8])]) -> Says {
        let c = Crash { memory: memory.iter().map(|(at, b)| (*at, b.to_vec())).collect(), ..Crash::default() };
        says(&c, &Program::read("a.elf", elf.to_vec()).unwrap())
    }

    /// The flash of the sample, put together by the offsets that `objdump -h` prints: .vectors 64 bytes at 0x08000000 from 0x238,
    /// .text 92 at 0x08000040 from 0x1b4, .rodata 40 at 0x080000bc from 0x210. Between them it is erased.
    fn flash() -> Vec<u8> {
        let mut b = vec![0xff; 0x100];
        for (at, from, n) in [(0, 0x238, 64), (0x40, 0x1b4, 92), (0xbc, 0x210, 40)] {
            b[at..at + n].copy_from_slice(&SAMPLE[from..from + n]);
        }
        b
    }

    #[test]
    fn the_whole_program_in_the_memory_is_the_same_build() {
        // 64 + 92 + 40 bytes.
        assert!(matches!(of(SAMPLE, &[(0x0800_0000, &flash())]), Says::Same(t) if t.contains("all 196 bytes")));
        // In two files, cut in the middle of .text.
        let b = flash();
        assert!(matches!(of(SAMPLE, &[(0x0800_0000, &b[..0x61]), (0x0800_0061, &b[0x61..])]), Says::Same(_)));
        assert_eq!(of(SAMPLE, &[(0x2000_0000, &b)]), Says::Nothing);
        assert_eq!(of(SAMPLE, &[]), Says::Nothing);
    }

    #[test]
    fn one_other_byte_is_never_the_same_build() {
        let with = |at: usize, v: u8| { let mut b = flash(); b[at] ^= v; of(SAMPLE, &[(0x0800_0000, &b)]) };
        // Code: at 0x08000050 the sample crashed.
        assert!(matches!(with(0x50, 1), Says::Other(t) if t.contains("Of 92 bytes of code that were read out, 1 is not") && t.contains("0x08000050")));
        // Constants, and the vector table behind the place of a header.
        for at in [0xbc, 0xe3, 0x3c] {
            assert!(matches!(with(at, 1), Says::Open(t) if t.contains(&format!("the first one at 0x{:08x}", 0x0800_0000 + at))), "{at:#x}");
        }
        // The first two words of the vector table are the stack and the start, and not 0.
        assert!(matches!(with(4, 1), Says::Open(_)));
        // What is erased between two parts is no part of the program.
        assert!(matches!(with(0x9e, 1), Says::Same(_)));
    }

    /// NXP UM10360 (LPC17xx), "Criterion for Valid User Code": the word at 0x1c makes the first eight words of the vector table add
    /// up to 0. The tool that writes the flash puts it there, and the ELF has 0. By hand from the sample's vector table:
    /// 0x20005000 + 0x08000093 + 5 * 0x0800008f = 0x5000535e, and 0x100000000 - 0x5000535e = 0xafffaca2.
    #[test]
    fn a_checksum_in_the_vector_table_is_no_other_build() {
        let mut b = flash();
        assert_eq!(b[0x1c..0x20], [0; 4], "the test needs a word that is 0 in the ELF");
        b[0x1c..0x20].copy_from_slice(&0xafff_aca2u32.to_le_bytes());
        assert!(matches!(of(SAMPLE, &[(0x0800_0000, &b)]), Says::Same(t) if t.contains("checksum of the vector table")));
    }

    #[test]
    fn what_is_missing_is_named_and_proves_nothing() {
        let b = flash();
        assert!(matches!(of(SAMPLE, &[(0x0800_0000, &b[..0xbc])]), Says::Open(t) if t.contains("156 of 196 bytes are there") && t.contains("Missing: 0x080000bc up to 0x080000e4.")));
        assert!(matches!(of(SAMPLE, &[(0x0800_0000, &b[..0xe3])]), Says::Open(t) if t.contains("Missing: 0x080000e3 up to 0x080000e4.")));
        // Two files that do not agree.
        let mut other = b.clone();
        other[0x50] ^= 1;
        assert!(matches!(of(SAMPLE, &[(0x0800_0000, &b), (0x0800_0000, &other)]), Says::Open(t) if t.contains("two parts of it have different values")));
    }

    /// A chip that is protected gives zeros or ones to a debugger. That is no other build.
    #[test]
    fn a_protected_or_erased_chip_proves_nothing() {
        for v in [0, 0xff] {
            assert!(matches!(of(SAMPLE, &[(0x0800_0000, &[v; 0x100])]), Says::Open(t) if t.contains("protected from being read")), "{v}");
            let p = Program::read("a.elf", SAMPLE.to_vec()).unwrap();
            assert!(shows_nothing(&p, 0x0800_0000, &[v; 0x100]) && !shows_nothing(&p, 0x0800_0000, &flash()), "{v}");
        }
    }

    /// The program header says where the first values of .data are loaded to. Here it is moved to 0x08000064, right behind .rodata,
    /// as the linker script of a real chip does it, and the address that .data runs at stays another one.
    #[test]
    fn the_first_values_of_the_variables_are_looked_for_where_they_are_loaded_to() {
        // From the file: .text, .rodata and .data lie one behind the other there too.
        let flash = &GCC[0x1_0000..0x1_0068];
        assert!(matches!(of(GCC, &[(0x0800_0000, flash)]), Says::Open(t) if t.contains("Missing: 0x08010064 up to 0x08010068")));
        let word = |i: usize| u32::from_le_bytes(GCC[i..i + 4].try_into().unwrap());
        let mut moved = GCC.to_vec();
        // The program headers of 32 bytes begin where 0x1c says. Offset in the file is their second word, and the address for loading the fourth.
        let header = (0..4).map(|n| word(0x1c) as usize + 32 * n).find(|h| word(h + 4) == 0x1_0064).unwrap();
        moved[header + 12..header + 16].copy_from_slice(&0x0800_0064u32.to_le_bytes());
        assert!(matches!(of(&moved, &[(0x0800_0000, flash)]), Says::Same(t) if t.contains("all 104 bytes")));
        let mut other = flash.to_vec();
        other[0x64] ^= 1;
        assert!(matches!(of(&moved, &[(0x0800_0000, &other)]), Says::Open(t) if t.contains("0x08000064")));
    }

    #[test]
    fn a_build_id_in_the_program_memory_counts() {
        let note = &GCC[0x8000..0x8024];
        assert!(matches!(of(GCC, &[(0x8000, note)]), Says::Same(t) if t.contains("5743e17d29a308e10f2535c673d9c3cc03a896d6")));
        let mut other = note.to_vec();
        other[35] = 0;
        assert!(matches!(of(GCC, &[(0x8000, &other)]), Says::Other(t) if t.contains("5743e17d29a308e10f2535c673d9c3cc03a89600")));
        // The ID fits and the code does not.
        let mut code = GCC[0x1_0000..0x1_0048].to_vec();
        code[0x10] ^= 1;
        assert!(matches!(of(GCC, &[(0x8000, note), (0x0800_0000, &code)]), Says::Doubt(t) if t.contains("0x08000010")));
        // Something else is written there.
        assert_eq!(of(GCC, &[(0x8000, &[0xff; 36])]), Says::Nothing);
    }

    /// The sample with sections at other addresses. The section headers of 40 bytes begin where the word at 32 says, the half word at 48
    /// says how many there are, and the fourth word of each is its address. Its variables stay at 0x20000000.
    fn moved(places: &[(u32, u32)]) -> Vec<u8> {
        let word = |i: usize| u32::from_le_bytes(SAMPLE[i..i + 4].try_into().unwrap());
        let (from, n) = (word(32) as usize, usize::from(u16::from_le_bytes([SAMPLE[48], SAMPLE[49]])));
        let mut b = SAMPLE.to_vec();
        for (old, new) in places {
            let at = (0..n).map(|i| from + 40 * i + 12).find(|at| word(*at) == *old).unwrap();
            b[at..at + 4].copy_from_slice(&new.to_le_bytes());
        }
        b
    }

    /// The code is loaded into the RAM and the constants into the flash. The constants alone are 64 + 40 bytes, and prove no code.
    #[test]
    fn code_that_is_loaded_into_the_ram_has_to_be_there_too() {
        let elf = moved(&[(0x0800_0040, 0x2000_0040)]);
        let f = flash();
        assert!(matches!(of(&elf, &[(0x0800_0000, &f)]), Says::Open(t) if t.contains("104 of 196 bytes") && t.contains("Missing: 0x20000040 up to 0x2000009c.") && t.contains("into the RAM")));
        let mut code = f[0x40..0x9c].to_vec();
        assert!(matches!(of(&elf, &[(0x0800_0000, &f), (0x2000_0040, &code)]), Says::Same(t) if t.contains("all 196 bytes")));
        // The RAM can be written, so another byte there is no proof of a different build.
        code[0x10] ^= 1;
        assert!(matches!(of(&elf, &[(0x0800_0000, &f), (0x2000_0040, &code)]), Says::Open(t) if t.contains("1 byte is not the same") && t.contains("0x20000050")));
        // A file of the RAM keeps its part: the registers of the crash are looked for in it.
        let p = Program::read("a.elf", elf).unwrap();
        assert!(!touches(&p, 0x2000_0040, &code) && covers(&p, 0x2000_0040, &code) && touches(&p, 0x0800_0000, &f));
        assert_eq!(range(&p), Some((0x0800_0000, 0x0800_00e4)));
    }

    /// Some chips have their flash at 0x30000000. The variables of the sample are at 0x20000000, so what is there is no RAM.
    #[test]
    fn a_program_in_a_flash_at_0x30000000_gets_an_answer() {
        let elf = moved(&[(0x0800_0000, 0x3000_0000), (0x0800_0040, 0x3000_0040), (0x0800_00bc, 0x3000_00bc)]);
        let mut f = flash();
        assert!(matches!(of(&elf, &[(0x3000_0000, &f)]), Says::Same(t) if t.contains("all 196 bytes")));
        assert!(touches(&Program::read("a.elf", elf.clone()).unwrap(), 0x3000_0000, &f));
        f[0x50] ^= 1;
        assert!(matches!(of(&elf, &[(0x3000_0000, &f)]), Says::Other(t) if t.contains("0x30000050")));
    }

    /// A program that a debugger loads into the RAM, with its variables beside it.
    #[test]
    fn a_program_that_is_all_in_the_ram_is_compared_there() {
        let elf = moved(&[(0x0800_0000, 0x2000_1000), (0x0800_0040, 0x2000_1040), (0x0800_00bc, 0x2000_10bc)]);
        let mut f = flash();
        assert!(matches!(of(&elf, &[(0x2000_1000, &f)]), Says::Same(_)));
        f[0x50] ^= 1;
        assert!(matches!(of(&elf, &[(0x2000_1000, &f)]), Says::Open(t) if t.contains("0x20001050")));
        let p = Program::read("a.elf", elf).unwrap();
        assert_eq!((range(&p), span(&p)), (None, Some((0x2000_1000, 0x2000_10e4))));
    }

    /// The crash names a build, and the ELF has no ID that could be that one. The chip may have been programmed since.
    #[test]
    fn a_printed_build_id_that_the_elf_lacks_keeps_the_build_open() {
        let mut p = Program::read("a.elf", SAMPLE.to_vec()).unwrap();
        p.build_id.clear();
        let mut c = super::super::read::read(super::super::sample::TEXT);
        c.memory.push((0x0800_0000, flash()));
        let a = look(&c, Some(&p), None, &[]);
        assert!(a.build == Build::Unproven && !a.by_memory, "{}", a.build_text);
        for part in ["5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c", "this ELF has none", "all 196 bytes", "remove that line"] {
            assert!(a.build_text.contains(part), "{part}: {}", a.build_text);
        }
        // Without that line the memory proves the build, as before.
        c.build_id.clear();
        let a = look(&c, Some(&p), None, &[]);
        assert!(a.build == Build::Same && a.by_memory, "{}", a.build_text);
    }

    /// The flash has the build ID and all of the code, and one byte of .rodata, at 0x08000048, is different. That is the right build
    /// still, and the page has to say the difference: the ID was enough for it before, and nothing was said.
    #[test]
    fn constants_that_differ_are_said_beside_a_build_id_that_matches() {
        let p = Program::read("a.elf", GCC.to_vec()).unwrap();
        let mut b = GCC[0x1_0000..0x1_0064].to_vec();
        let of = |b: &[u8]| Crash { memory: vec![(0x8000, GCC[0x8000..0x8024].to_vec()), (0x0800_0000, b.to_vec())], ..Crash::default() };
        assert_eq!(differs(&of(&b), &p), Differs::default());
        assert_eq!(Differs::default().text(false), None);
        b[0x48] ^= 1;
        let c = of(&b);
        assert!(matches!(says(&c, &p), Says::Same(_)));
        let d = differs(&c, &p);
        let text = d.text(true).unwrap();
        assert!(text.contains("1 byte of the constants is not the same as in this ELF, the first one at 0x08000048"), "{text}");
        assert_eq!((d.within(0x0800_0044, 8), d.within(0x0800_0044, 4), d.within(0x0800_0049, 4)), (Some(0x0800_0048), None, None));
        let a = look(&c, Some(&p), None, &[]);
        assert!(a.build == Build::Same && a.warns.contains(&text), "{:?}", a.warns);
        // Two parts of the memory that do not agree: the byte counts once, and it counts although one of the two is that of the ELF.
        b[0x4c] ^= 1;
        let mut two = of(&b);
        two.memory.push(c.memory[1].clone());
        assert!(differs(&two, &p).text(true).unwrap().contains("2 bytes of the constants are not the same as in this ELF, the first one at 0x08000048"));
    }

    /// The checksum of `a_checksum_in_the_vector_table_is_no_other_build`. It is said with the build, or here when the build does not.
    #[test]
    fn a_word_that_was_written_after_the_link_is_no_proven_value() {
        let p = Program::read("a.elf", SAMPLE.to_vec()).unwrap();
        let mut b = flash();
        b[0x1c..0x20].copy_from_slice(&0xafff_aca2u32.to_le_bytes());
        let d = differs(&Crash { memory: vec![(0x0800_0000, b)], ..Crash::default() }, &p);
        assert_eq!((d.within(0x0800_001c, 4), d.within(0x0800_0018, 4)), (Some(0x0800_001c), None));
        assert!(d.text(true).is_none() && d.text(false).unwrap().contains("checksum of the vector table"));
    }

    /// A file that is no whole ELF any more has no whole program. The section headers are at the end of the file, so a shorter
    /// file is no ELF at all. Here the size of .rodata, the fourth section, goes behind the end instead.
    #[test]
    fn a_cut_elf_proves_nothing() {
        let size = u32::from_le_bytes(SAMPLE[32..36].try_into().unwrap()) as usize + 3 * 40 + 20;
        assert_eq!(SAMPLE[size..size + 4], 40u32.to_le_bytes(), "the size of .rodata");
        let mut cut = SAMPLE.to_vec();
        cut[size..size + 4].copy_from_slice(&0x1_0000u32.to_le_bytes());
        assert!(matches!(of(&cut, &[(0x0800_0000, &flash())]), Says::Open(t) if t.contains("cut off or damaged")));
    }

    /// Constants alone have no code that shows their address, so one other byte in them leaves their values unproven.
    #[test]
    fn a_file_with_constants_alone_that_differ_shows_nothing() {
        let p = Program::read("a.elf", SAMPLE.to_vec()).unwrap();
        let mut b = flash()[0xbc..0xe4].to_vec();
        assert!(!shows_nothing(&p, 0x0800_00bc, &b));
        b[4] ^= 1;
        assert!(shows_nothing(&p, 0x0800_00bc, &b));
    }

    /// The memory is read after the crash, and the chip may have been programmed again, so what does not fit the ELF counts.
    #[test]
    fn a_sign_against_the_elf_outweighs_the_program_memory() {
        let p = Program::read("a.elf", SAMPLE.to_vec()).unwrap();
        let mut c = super::super::read::read(super::super::sample::TEXT);
        c.build_id.clear();
        c.memory.push((0x0800_0000, flash()));
        let a = look(&c, Some(&p), None, &[]);
        assert!(a.build == Build::Same && a.by_memory, "{}", a.build_text);
        // In front of 0x08000050 is an add and no call, so this is no return address.
        c.regs.insert(Reg::Lr, 0x0800_0051);
        let a = look(&c, Some(&p), None, &[]);
        assert!(a.build == Build::Doubtful && !a.by_memory && a.calls.all.is_empty(), "{:?}", a.signs);
    }

    /// The build ID of the text says yes and the program memory says no: neither is believed, and no function is confirmed.
    #[test]
    fn a_program_memory_that_speaks_against_the_build_id_is_a_doubt() {
        let p = Program::read("a.elf", SAMPLE.to_vec()).unwrap();
        let mut c = super::super::read::read(super::super::sample::TEXT);
        assert_eq!(look(&c, Some(&p), None, &[]).build, Build::Same);
        let mut b = flash();
        c.memory.push((0x0800_0000, b.clone()));
        let a = look(&c, Some(&p), None, &[]);
        assert!(a.build == Build::Same && !a.by_memory && a.calls.whole, "{}", a.build_text);
        b[0x50] ^= 1;
        c.memory[0].1 = b;
        let a = look(&c, Some(&p), None, &[]);
        assert!(a.build == Build::Doubtful && a.calls.all.is_empty() && a.signs.iter().any(|s| s.contains("0x08000050")), "{:?}", a.signs);
    }
}

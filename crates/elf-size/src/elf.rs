//! The program itself. ELF as in the System V ABI, https://gabi.xinuos.com/ (chapters "ELF Header", "Section Header
//! Table", "Symbol Table", "Program Header"): 32 and 64 bits, both byte orders.

use std::path::Path;

const MAX_SECTIONS: usize = 200_000;
const MAX_SEGMENTS: usize = 256;
const MAX_SYMBOLS: usize = 8_000_000;
/// A longer name is cut.
const MAX_NAME: usize = 4096;
/// Many symbols may point at one long name, so a small file can ask for a lot of memory.
const MAX_NAMES: usize = 128 << 20;

const WRITE: u64 = 1;
const ALLOC: u64 = 2;
const EXEC: u64 = 4;
const TLS: u64 = 0x400;
const NOBITS: u32 = 8;
/// Lists of functions to call at the start and the end: .init_array, .fini_array, .preinit_array.
const LISTS: std::ops::RangeInclusive<u32> = 14..=16;
const ARM: u16 = 40;
const AVR: u16 = 83;
/// Where avr-gcc puts what is neither flash nor RAM: EEPROM at 0x810000, then fuses, lock bits and signature.
const AVR_APART: u64 = 0x81_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// One compiled file, not linked yet: it has sizes, but no addresses.
    Object,
    Program,
    Shared,
    Other,
}

/// What a section is for, told by its flags and not by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    Code,
    /// Only read: constants, tables, the text in quotes.
    Constant,
    /// Writable, and begins with values from the image.
    Data,
    /// Takes room when the program runs and none in the image: .bss, stack, heap.
    Zero,
    /// Not in the memory of the chip: debug information and comments.
    NotLoaded,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub name: String,
    pub class: Class,
    /// Where it is while the program runs.
    pub address: u64,
    /// Where its bytes are stored, which is another place for what the start code copies into RAM.
    pub load: u64,
    /// In bytes.
    pub size: u64,
    /// In bytes. 1 when it does not matter.
    pub align: u64,
    /// It takes its size of the image, the flash of a microcontroller.
    pub flash: bool,
    /// It takes its size of the RAM. See [`Elf`] for how that is told.
    pub ram: bool,
    pub(crate) flags: u64,
    pub(crate) kind: u32,
}

impl Section {
    /// Thread-local zeros are only a template, and other sections lie at the same addresses.
    pub(crate) fn takes_addresses(&self) -> bool {
        self.class != Class::NotLoaded && !(self.kind == NOBITS && self.flags & TLS != 0)
    }
    pub(crate) fn executable(&self) -> bool {
        self.flags & EXEC != 0
    }
    pub(crate) fn writable(&self) -> bool {
        self.flags & WRITE != 0
    }
}

/// A part of the file that is loaded in one go (PT_LOAD).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub offset: u64,
    pub address: u64,
    pub load: u64,
    /// Bytes in the file.
    pub stored: u64,
    /// Bytes in memory.
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Function,
    Object,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Binding {
    Global,
    Weak,
    /// Seen only in its own file.
    Local,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    /// As the linker knows it. C++ and Rust names are not made readable here.
    pub name: String,
    /// For Arm functions without the lowest bit, which only says Thumb. In an [`Form::Object`] it counts from the
    /// beginning of the section. For a thread-local one it is the place in the template, where `nm` counts from its
    /// beginning.
    pub address: u64,
    /// In bytes. 0 is usual for names from assembly and linker scripts.
    pub size: u64,
    pub what: What,
    pub binding: Binding,
    /// In [`Elf::sections`]. None for a plain number.
    pub section: Option<usize>,
    /// The source file as the compiler wrote it down. Only local symbols have one; the map knows more.
    pub file: Option<String>,
}

/// What a program is made of.
///
/// What counts as RAM: everything that is zeroed, and everything whose place in the image is not where it runs, since
/// something has to copy it. Data that runs where it is stored counts too, unless the program copies other sections:
/// then the image is in flash, and "writable" is only a flag. The lists of functions for the start and the end
/// (`.init_array`) are flagged as writable too, but nobody writes them, so they count as RAM only when they are copied.
#[derive(Debug, Clone, PartialEq)]
pub struct Elf {
    /// 32 or 64.
    pub bits: u8,
    pub big_endian: bool,
    /// The number that ELF gives the processor, `e_machine`.
    pub machine: u16,
    pub form: Form,
    pub entry: u64,
    /// The first one, with no name, is left out.
    pub sections: Vec<Section>,
    pub segments: Vec<Segment>,
    /// Without undefined ones, file names, section names and the marks of the Arm and RISC-V tools ($t, $d, $x).
    pub symbols: Vec<Symbol>,
    /// What is odd about the file but did not stop the reading.
    pub notes: Vec<String>,
}

struct Bytes<'a> {
    all: &'a [u8],
    big: bool,
    wide: bool,
}

impl<'a> Bytes<'a> {
    fn part(&self, at: u64, size: u64) -> Option<&'a [u8]> {
        self.all.get(usize::try_from(at).ok()?..usize::try_from(at.checked_add(size)?).ok()?)
    }
    fn number(&self, at: u64, size: u64) -> Result<u64, String> {
        let b = self.part(at, size).ok_or("The file ends too early: it is cut off or damaged.")?;
        let add = |n: u64, b: &u8| n << 8 | u64::from(*b);
        Ok(if self.big { b.iter().fold(0, add) } else { b.iter().rev().fold(0, add) })
    }
    fn half(&self, at: u64) -> Result<u16, String> {
        Ok(self.number(at, 2)? as u16)
    }
    fn word(&self, at: u64) -> Result<u32, String> {
        Ok(self.number(at, 4)? as u32)
    }
    /// An address or a size: 4 bytes in a 32-bit file, 8 in the other. `at` for both.
    fn long(&self, base: u64, narrow: u64, wide: u64) -> Result<u64, String> {
        if self.wide { self.number(base.saturating_add(wide), 8) } else { self.number(base.saturating_add(narrow), 4) }
    }
}

/// Names out of a string table, with a limit on all of them together.
struct Names {
    left: usize,
}

impl Names {
    fn get(&mut self, table: &[u8], at: u32) -> Result<String, String> {
        let rest = table.get(at as usize..).unwrap_or_default();
        let rest = &rest[..rest.len().min(MAX_NAME)];
        let name = &rest[..rest.iter().position(|b| *b == 0).unwrap_or(rest.len())];
        self.left = self.left.checked_sub(name.len()).ok_or("The names in this file are too long to be real.")?;
        Ok(String::from_utf8_lossy(name).into_owned())
    }
}

struct Header {
    name: u32,
    kind: u32,
    flags: u64,
    address: u64,
    offset: u64,
    size: u64,
    link: u32,
    align: u64,
    each: u64,
}

/// `at + i * each`, which a hostile file can push past the end of the numbers.
fn nth(at: u64, i: usize, each: u64) -> u64 {
    at.saturating_add((i as u64).saturating_mul(each))
}

impl Elf {
    pub fn open(path: &Path) -> Result<Elf, String> {
        Elf::read(&crate::bytes_of(path, crate::MAX_ELF)?).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn read(all: &[u8]) -> Result<Elf, String> {
        if !all.starts_with(b"\x7fELF") {
            return Err("This is not an ELF file. A .hex or .bin has no sections or names: take the .elf (or .axf, .out) that it was made from.".into());
        }
        let (wide, big) = match (all.get(4), all.get(5)) {
            (Some(w @ (1 | 2)), Some(b @ (1 | 2))) => (*w == 2, *b == 2),
            _ => return Err("The beginning of this ELF file is damaged.".into()),
        };
        let b = Bytes { all, big, wide };
        let form = match b.half(16)? {
            1 => Form::Object,
            2 => Form::Program,
            3 => Form::Shared,
            _ => Form::Other,
        };
        let machine = b.half(18)?;
        let entry = b.long(0, 24, 24)?;
        let (segments_at, sections_at) = (b.long(0, 28, 32)?, b.long(0, 32, 40)?);
        let h = if wide { 54 } else { 42 };
        let (segment_each, mut segment_count) = (b.half(h)?, usize::from(b.half(h + 2)?));
        let (section_each, mut section_count) = (b.half(h + 4)?, usize::from(b.half(h + 6)?));
        let mut names_in = u32::from(b.half(h + 8)?);
        let mut notes = Vec::new();

        if sections_at == 0 {
            return Err("This ELF file has no table of sections, so there is nothing to tell apart in it.".into());
        }
        if u64::from(section_each) < if wide { 64 } else { 40 } {
            return Err("The table of sections is damaged.".into());
        }
        let header = |i: usize| -> Result<Header, String> {
            let at = nth(sections_at, i, section_each.into());
            Ok(Header {
                name: b.word(at)?,
                kind: b.word(at.saturating_add(4))?,
                flags: b.long(at, 8, 8)?,
                address: b.long(at, 12, 16)?,
                offset: b.long(at, 16, 24)?,
                size: b.long(at, 20, 32)?,
                link: b.word(at.saturating_add(if wide { 40 } else { 24 }))?,
                align: b.long(at, 32, 48)?,
                each: b.long(at, 36, 56)?,
            })
        };
        // Numbers that do not fit in the header stand in the first section.
        let first = header(0)?;
        if section_count == 0 {
            section_count = usize::try_from(first.size).unwrap_or(usize::MAX);
        }
        if names_in == 0xffff {
            names_in = first.link;
        }
        if segment_count == 0xffff {
            segment_count = b.word(sections_at.saturating_add(if wide { 44 } else { 28 }))? as usize;
        }
        if section_count > MAX_SECTIONS || segment_count > MAX_SEGMENTS {
            return Err(format!("It says that it has {section_count} sections and {segment_count} segments. More than {MAX_SECTIONS} and {MAX_SEGMENTS} are not read."));
        }

        let mut segments = Vec::new();
        if segment_count > 0 && u64::from(segment_each) < if wide { 56 } else { 32 } {
            return Err("The table of segments is damaged.".into());
        }
        for i in 0..segment_count {
            let at = nth(segments_at, i, segment_each.into());
            if b.word(at)? == 1 {
                segments.push(Segment {
                    offset: b.long(at, 4, 8)?,
                    address: b.long(at, 8, 16)?,
                    load: b.long(at, 12, 24)?,
                    stored: b.long(at, 16, 32)?,
                    size: b.long(at, 20, 40)?,
                });
            }
        }
        // Some linkers leave the place of storage out, which is then 0 everywhere.
        if segments.iter().all(|s| s.load == 0) {
            segments.iter_mut().for_each(|s| s.load = s.address);
        }

        let headers = (0..section_count).map(header).collect::<Result<Vec<_>, _>>()?;
        let content = |h: &Header| if h.kind == NOBITS { None } else { b.part(h.offset, h.size) };
        let mut names = Names { left: MAX_NAMES };
        let name_table = headers.get(names_in as usize).and_then(content).unwrap_or_default();
        if name_table.is_empty() && section_count > 1 {
            notes.push("The names of the sections are missing.".into());
        }
        let apart = |at: u64| machine == AVR && at >= AVR_APART;
        let mut sections = Vec::with_capacity(section_count.saturating_sub(1));
        for h in headers.iter().skip(1) {
            let name = names.get(name_table, h.name)?;
            let class = match h.flags {
                f if f & ALLOC == 0 => Class::NotLoaded,
                _ if h.kind == NOBITS => Class::Zero,
                f if f & EXEC != 0 => Class::Code,
                f if f & WRITE != 0 => Class::Data,
                _ => Class::Constant,
            };
            if h.kind != NOBITS && h.size > 0 && content(h).is_none() && notes.len() < 20 {
                notes.push(format!("The bytes of {name} are not all in the file: it is cut off or damaged."));
            }
            let stored = !matches!(class, Class::NotLoaded | Class::Zero);
            let load = segments
                .iter()
                .find(|s| {
                    stored
                        && h.offset >= s.offset
                        && h.offset - s.offset <= s.stored.saturating_sub(h.size)
                        && h.size <= s.stored
                        && h.address >= s.address
                        && h.address - s.address == h.offset - s.offset
                })
                .map_or(h.address, |s| s.load.saturating_add(h.address - s.address));
            sections.push(Section {
                name,
                class,
                address: h.address,
                load,
                size: h.size,
                align: h.align.max(1),
                flash: stored && !apart(h.address),
                ram: !apart(h.address) && (class == Class::Zero || (stored && load != h.address)),
                flags: h.flags,
                kind: h.kind,
            });
        }
        if !sections.iter().any(|s| s.flash && s.ram && s.size > 0) {
            sections.iter_mut().filter(|s| s.class == Class::Data && !apart(s.address) && !LISTS.contains(&s.kind)).for_each(|s| s.ram = true);
        }

        let symbols = symbols(&b, &headers, machine, form, &mut names, &mut notes)?;
        Ok(Elf { bits: if wide { 64 } else { 32 }, big_endian: big, machine, form, entry, sections, segments, symbols, notes })
    }

    /// The usual name of the processor, or its number.
    pub fn processor(&self) -> String {
        let name = match self.machine {
            3 => "x86",
            8 => "MIPS",
            20 => "PowerPC",
            21 => "PowerPC 64",
            ARM => "Arm",
            62 => "x86-64",
            83 => "AVR",
            94 => "Xtensa",
            105 => "MSP430",
            183 => "Arm 64",
            243 => "RISC-V",
            n => return format!("processor {n}"),
        };
        name.into()
    }

    /// Every named piece of memory once, by section and address. Of several names for the same bytes the global one is
    /// taken, then the first in the alphabet. Names without a size are left out.
    pub fn pieces(&self) -> Vec<&Symbol> {
        let mut all: Vec<&Symbol> = self.symbols.iter().filter(|s| s.size > 0 && s.section.is_some()).collect();
        all.sort_by(|a, b| {
            (a.section, a.address, a.size, a.binding, &a.name).cmp(&(b.section, b.address, b.size, b.binding, &b.name))
        });
        all.dedup_by_key(|s| (s.section, s.address, s.size));
        all
    }

    /// For each section the bytes that no symbol with a size claims: padding, text in quotes, and assembly.
    pub fn unnamed(&self) -> Vec<u64> {
        let mut ranges: Vec<Vec<(u64, u64)>> = vec![Vec::new(); self.sections.len()];
        for s in self.pieces() {
            let Some(i) = s.section else { continue };
            let from = if self.form == Form::Object { 0 } else { self.sections[i].address };
            let end = from.saturating_add(self.sections[i].size);
            let (a, b) = (s.address.clamp(from, end), s.address.saturating_add(s.size).clamp(from, end));
            ranges[i].push((a, b - a));
        }
        ranges.into_iter().zip(&self.sections).map(|(r, s)| s.size.saturating_sub(crate::covered(r))).collect()
    }
}

fn symbols(
    b: &Bytes,
    headers: &[Header],
    machine: u16,
    form: Form,
    names: &mut Names,
    notes: &mut Vec<String>,
) -> Result<Vec<Symbol>, String> {
    let find = |kind: u32| headers.iter().position(|h| h.kind == kind);
    let Some(at) = find(2).or_else(|| find(11)) else {
        notes.push("This program has no names in it (it was stripped), so only sections can be told.".into());
        return Ok(Vec::new());
    };
    let h = &headers[at];
    if h.kind == 11 {
        notes.push("This program was stripped: only the names that others may call are left.".into());
    }
    let least = if b.wide { 24 } else { 16 };
    if h.each < least {
        return Err("The table of symbols is damaged.".into());
    }
    let count = h.size / h.each;
    if count > MAX_SYMBOLS as u64 {
        return Err(format!("It says that it has {count} symbols. More than {MAX_SYMBOLS} are not read."));
    }
    if b.part(h.offset, h.size).is_none() {
        notes.push("The table of symbols is not all in the file, so it was left out.".into());
        return Ok(Vec::new());
    }
    let strings = headers.get(h.link as usize).and_then(|s| b.part(s.offset, s.size)).unwrap_or_default();
    // For files with more sections than fit in 16 bits.
    let wider = headers.iter().find(|x| x.kind == 18 && x.link as usize == at);
    // A thread-local symbol counts from the beginning of the template (System V ABI, "Symbol Table", STT_TLS).
    let template = headers.iter().filter(|h| h.flags & (TLS | ALLOC) == TLS | ALLOC).map(|h| h.address).min().unwrap_or(0);
    let mut out = Vec::new();
    let mut file: Option<String> = None;
    for i in 1..count as usize {
        let at = nth(h.offset, i, h.each);
        let (info, index) = if b.wide { (at + 4, at + 6) } else { (at + 12, at + 14) };
        let info = b.number(info, 1)?;
        let index = match b.half(index)? {
            0xffff => wider.and_then(|w| b.word(nth(w.offset, i, 4)).ok()).map(|n| n as usize),
            n if n >= 0xff00 => None,
            n => Some(n as usize),
        };
        let kind = info & 15;
        // Undefined here, or a section.
        if kind == 3 || index == Some(0) {
            continue;
        }
        let name = names.get(strings, b.word(at)?)?;
        if kind == 4 {
            file = Some(name).filter(|n| !n.is_empty());
            continue;
        }
        let mark = name.strip_prefix('$').and_then(|n| n.chars().next()).is_some_and(|c| "atdx".contains(c));
        if name.is_empty() || (kind == 0 && mark) {
            continue;
        }
        let address = b.long(at, 4, 8)?;
        let binding = match info >> 4 {
            0 => Binding::Local,
            2 => Binding::Weak,
            _ => Binding::Global,
        };
        let file = if binding == Binding::Local { file.clone() } else { None };
        names.left = names
            .left
            .checked_sub(file.as_ref().map_or(0, String::len))
            .ok_or("The names in this file are too long to be real.")?;
        out.push(Symbol {
            name,
            address: match kind {
                2 if machine == ARM => address & !1,
                6 if form != Form::Object => address.saturating_add(template),
                _ => address,
            },
            size: b.long(at, 8, 16)?,
            what: match kind {
                2 | 10 => What::Function,
                1 | 5 | 6 => What::Object,
                _ => What::Other,
            },
            binding,
            section: index.filter(|n| *n < headers.len()).map(|n| n - 1),
            file,
        });
    }
    Ok(out)
}

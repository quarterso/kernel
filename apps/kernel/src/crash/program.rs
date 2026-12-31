//! The ELF of a build: what lies at an address, as function and source line, and whether the address can be one that a
//! crash leaves behind. The lines come from DWARF 2 to 5 through `addr2line` and `gimli`. Nothing in the file is run.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use addr2line::gimli::{self, EndianSlice, LittleEndian};
use object::elf::{self, FileHeader32};
use object::read::elf::{ElfFile32, FileHeader, ProgramHeader, SectionHeader};
use object::{Endianness, Object, ObjectSection, ObjectSymbol, SymbolKind};

use super::bits::Arch;
use crate::debug_info::Info;

const MAX: u64 = 512 << 20;
/// Of all the debug information after it was unpacked.
const MAX_UNPACKED: usize = 512 << 20;
/// The parts of the debug information that `gimli` is given.
const USED: [&str; 14] = ["frame", "abbrev", "addr", "info", "line", "line_str", "ranges", "rnglists", "str", "str_offsets", "aranges", "types", "loc", "loclists"];
/// Inlined functions shown for one address.
const MAX_FRAMES: usize = 64;

/// Of the program that is compared with what a chip holds.
const MAX_LOADED: usize = 64 << 20;

/// No program lies there: it is the region of the chip's maker, where no code may run (Arm DDI 0403E.e, table B3-2). Not
/// the last address, or a long function would come round to the first ones.
const NOWHERE: u32 = 0xf000_0000;

type Slice<'a> = EndianSlice<'a, LittleEndian>;
/// Section of the debug information, place in it, and what stands there now.
type Moves = Vec<(&'static str, usize, u32)>;

#[derive(Debug, Clone, PartialEq)]
pub struct Named {
    pub at: u32,
    pub size: u32,
    /// As the linker knows it.
    pub raw: String,
    /// It gives way to another one of the same name. Chip makers name one loop so for every handler.
    pub weak: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Code {
    at: u32,
    bytes: std::ops::Range<usize>,
}

/// A part of the program that is written to the chip, at the address that it is loaded to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Loaded {
    pub(crate) at: u32,
    bytes: std::ops::Range<usize>,
    pub(crate) code: bool,
    /// A note, such as the one with the build ID.
    pub(crate) note: bool,
    /// It is loaded into the RAM, where it can be changed.
    pub(crate) ram: bool,
    /// It holds variables that run where they are loaded to, so other bytes there are their values.
    pub(crate) varies: bool,
}

/// Where a Cortex-M has its RAM (Arm DDI 0403E.e, table B3-1). Some chips have flash there too, for example at 0x30000000.
const RAM: std::ops::Range<u32> = 0x2000_0000..0x4000_0000;

/// One function at an address. The first is the innermost, the ones after it took it in.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frame {
    pub function: String,
    pub file: String,
    pub line: u32,
}

impl Frame {
    /// "trigger_crash, main.c:123".
    pub fn text(&self) -> String {
        match self.short() { s if s.is_empty() => self.function.clone(), s => format!("{}, {s}", self.function) }
    }

    /// "main.c:123", or nothing.
    pub fn short(&self) -> String {
        if self.line == 0 { return String::new() }
        format!("{}:{}", self.file.rsplit(['/', '\\']).next().unwrap_or(&self.file), self.line)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Place {
    pub address: u32,
    /// From the table of symbols: the function, and how far into it.
    pub function: Option<(String, u32)>,
    /// Other names for the same code.
    pub also: Vec<String>,
    pub frames: Vec<Frame>,
    /// Why there is no line, or what is wrong with the place.
    pub why: String,
}

impl Place {
    /// "trigger_crash, main.c:123", with the functions that were inlined there.
    pub fn text(&self) -> String {
        if self.frames.is_empty() {
            return self.function.as_ref().map_or_else(|| format!("{:#010x}", self.address), |(n, o)| format!("{n} + {o}"));
        }
        self.frames.iter().map(Frame::text).collect::<Vec<_>>().join(", inlined into ")
    }

    /// The innermost function with its line.
    pub fn first(&self) -> String {
        self.frames.first().map_or_else(|| self.text(), Frame::text)
    }
}

/// Where an address lies.
#[derive(Debug, Clone, PartialEq)]
pub enum At {
    /// At the beginning of an instruction.
    Instruction,
    /// In the middle of an instruction.
    Inside,
    /// In numbers or texts that lie between the functions.
    Constants,
    /// In code of which the ELF does not tell where the instructions begin.
    Code,
    /// In a part of the program that is no code, with its name.
    Part(String),
    Nowhere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Call {
    pub at: u32,
    /// Whether it is known that an instruction begins there. In a stripped ELF it is not.
    pub sure: bool,
    /// Where it goes to, when the instruction says so itself.
    pub to: Option<u32>,
}

/// A function of the symbol table. The size is 0 when the ELF does not have it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Function {
    pub(crate) name: String,
    pub(crate) at: u32,
    pub(crate) size: u32,
}

#[derive(Debug)]
pub struct Program {
    pub name: String,
    pub path: Option<PathBuf>,
    pub sha256: String,
    pub arch: Option<Arch>,
    /// "Cortex-M4", as the ELF has it.
    pub cpu: String,
    /// Whether its code may use the registers of an FPU, so that a fault may save them too. Also when the ELF does not say it.
    pub floats: bool,
    /// Where the program begins, as the ELF has it.
    pub entry: u32,
    /// In hexadecimal digits. Empty when there is none.
    pub build_id: String,
    pub modified: Option<std::time::SystemTime>,
    /// What is odd about the file.
    pub notes: Vec<String>,
    all: Vec<u8>,
    code: Vec<Code>,
    /// Parts that the program cannot write, code too: their bytes on the chip are those of the file.
    constants: Vec<Code>,
    /// What is written to the chip, by address (`crash::flash`). Variables that begin in the RAM itself are not in it.
    loaded: Vec<Loaded>,
    /// Not all bytes of these parts are in the file, or they are too many.
    pub(crate) cut: bool,
    /// Parts that are loaded and are no code: name, address, size.
    parts: Vec<Named>,
    functions: Vec<Named>,
    objects: Vec<Named>,
    /// Where instructions (true) and data between them (false) begin.
    marks: Vec<(u32, bool)>,
    debug: BTreeMap<String, Debug>,
    /// Variables and types, read when they are first asked for.
    info: OnceLock<Result<Info, String>>,
}

#[derive(Debug)]
enum Debug {
    Stored(std::ops::Range<usize>),
    Unpacked(Vec<u8>),
}

fn unpack(h: &object::read::CompressedFileRange, all: &[u8], left: &mut usize) -> Result<Vec<u8>, &'static str> {
    if h.format != object::CompressionFormat::Zlib {
        return Err("its compression is not supported");
    }
    let from = usize::try_from(h.offset).map_err(|_| "it is damaged")?;
    let packed = usize::try_from(h.compressed_size).ok().and_then(|n| all.get(from..from.checked_add(n)?)).ok_or("it is cut off")?;
    let mut out = vec![];
    flate2::read::ZlibDecoder::new(packed).take(*left as u64 + 1).read_to_end(&mut out).map_err(|_| "it is damaged")?;
    *left = left.checked_sub(out.len()).ok_or("together with the other sections it is too large")?;
    Ok(out)
}

impl Program {
    pub fn open(path: &Path) -> Result<Program, String> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let say = |e: std::io::Error| format!("Could not open {name}: {e}.");
        let meta = std::fs::metadata(path).map_err(say)?;
        // Looked at before it is opened: opening a pipe would wait for ever.
        if !meta.is_file() {
            return Err(format!("{name} is not a file."));
        }
        if meta.len() > MAX {
            return Err(format!("{name} is larger than {} MB, the limit.", MAX >> 20));
        }
        let mut all = vec![];
        std::fs::File::open(path).map_err(say)?.take(MAX).read_to_end(&mut all).map_err(say)?;
        let mut p = Program::read(&name, all)?;
        (p.path, p.modified) = (Some(path.to_path_buf()), meta.modified().ok());
        Ok(p)
    }

    pub fn read(name: &str, all: Vec<u8>) -> Result<Program, String> {
        Program::limited(name, all, MAX_UNPACKED)
    }

    /// `left` is how many bytes the packed sections may have together.
    fn limited(name: &str, all: Vec<u8>, mut left: usize) -> Result<Program, String> {
        let no = |why: &str| Err(format!("{name}: {why}"));
        if !all.starts_with(b"\x7fELF") {
            return no("this is not an ELF file. A .hex, .bin or .uf2 has no symbols or line information. Select the .elf (or .axf, .out) it was made from.");
        }
        if all.get(4) == Some(&2) {
            return no("this is a program for a 64-bit processor, not for a Cortex-M.");
        }
        if all.get(5) == Some(&2) {
            return no("this is a big-endian ELF. Only little-endian is supported.");
        }
        let Ok(f) = ElfFile32::<Endianness>::parse(&*all) else { return no("the beginning of this ELF file is damaged or cut off.") };
        let e = f.endian();
        let machine = f.elf_header().e_machine(e);
        if machine != elf::EM_ARM {
            return no(&format!("this program is not for Arm (ELF calls its processor {}). Only Cortex-M is supported.", machine.0));
        }
        if f.elf_header().e_type(e) == elf::ET_REL {
            return no("this is an object file (.o), not the linked program, so it has no addresses yet. Select the linked ELF.");
        }
        let mut notes = vec![];
        let (mut code, mut parts, mut constants, mut debug) = (vec![], vec![], vec![], BTreeMap::new());
        let (mut arch, mut cpu, mut floats) = (None, String::new(), true);
        let (mut loaded, mut cut): (Vec<Loaded>, bool) = (vec![], false);
        // The blocks of 16 MB that hold variables. What is loaded into one of them is in the RAM.
        let mut written: HashSet<u32> = HashSet::new();
        for s in f.sections() {
            let sname = s.name().unwrap_or_default().to_string();
            let h = s.elf_section_header();
            let flags = h.sh_flags(e);
            let (at, size) = (s.address() as u32, u32::try_from(s.size()).unwrap_or(u32::MAX));
            let range = s.file_range().and_then(|(o, n)| Some(usize::try_from(o).ok()?..usize::try_from(o.checked_add(n)?).ok()?));
            let whole = range.as_ref().is_none_or(|r| r.end <= all.len());
            if !whole && notes.len() < 20 {
                notes.push(format!("The bytes of {sname} are not all in the file: it is cut off or damaged."));
            }
            if u64::from(flags.0) & u64::from(elf::SHF_ALLOC.0) != 0 {
                let (holds_code, writes) = (flags.0 & elf::SHF_EXECINSTR.0 != 0, flags.0 & elf::SHF_WRITE.0 != 0);
                if writes && size > 0 {
                    written.insert(at >> 24);
                }
                if let Some(r) = range.clone().filter(|r| !r.is_empty()) {
                    // The program header says where a part is loaded to. The first values of variables lie in the flash, and run in the RAM.
                    let (from, long) = (r.start as u64, r.len() as u64);
                    let to = f.elf_program_headers().iter().take(256).filter(|x| x.p_type(e) == elf::PT_LOAD).find_map(|x| {
                        let (offset, held, runs) = (u64::from(x.p_offset(e)), u64::from(x.p_filesz(e)), u64::from(x.p_vaddr(e)));
                        (from >= offset && from + long <= offset + held && runs + (from - offset) == u64::from(at)).then(|| u64::from(x.p_paddr(e)) + (from - offset))
                    });
                    let to = to.unwrap_or(u64::from(at));
                    match u32::try_from(to).ok().filter(|to| u64::from(*to) + long <= 1 << 32) {
                        // The program has changed them since. Code there counts, also when it can be written.
                        Some(to) if writes && !holds_code && to == at && RAM.contains(&to) => {}
                        Some(to) => {
                            cut |= !whole;
                            loaded.push(Loaded { at: to, bytes: r, code: holds_code, note: h.sh_type(e) == elf::SHT_NOTE, ram: false, varies: writes && to == at });
                        }
                        // Code without a place that can be compared is not left out in silence.
                        None => cut |= holds_code,
                    }
                }
                // What lies in the RAM is copied there, and can be changed later.
                if let Some(r) = range.clone().filter(|_| whole && flags.0 & elf::SHF_WRITE.0 == 0 && !RAM.contains(&at)) {
                    constants.push(Code { at, bytes: r });
                }
                match range {
                    Some(r) if flags.0 & elf::SHF_EXECINSTR.0 != 0 && whole => code.push(Code { at, bytes: r }),
                    _ => parts.push(Named { at, size, raw: sname, weak: false }),
                }
            } else if let Some(n) = sname.strip_prefix(".debug_").filter(|n| USED.contains(n)) {
                match s.compressed_file_range() {
                    Ok(c) if c.format != object::CompressionFormat::None => match unpack(&c, &all, &mut left) {
                        Ok(b) => _ = debug.insert(n.to_string(), Debug::Unpacked(b)),
                        Err(why) => notes.push(format!("{sname} was not read: {why}.")),
                    },
                    _ => if let Some(r) = range.filter(|_| whole) { debug.insert(n.to_string(), Debug::Stored(r)); },
                }
            } else if h.sh_type(e) == elf::SHT_ARM_ATTRIBUTES {
                (arch, cpu, floats) = attributes(s.data().unwrap_or_default());
                floats |= arch.is_none();
            }
        }
        code.sort_by_key(|c: &Code| c.at);
        loaded.sort_by_key(|l| l.at);
        for l in &mut loaded {
            l.ram = RAM.contains(&l.at) && written.contains(&(l.at >> 24));
        }
        // Of a damaged file each section can claim the same bytes again.
        if loaded.iter().map(|l| l.bytes.len()).fold(0, usize::saturating_add) > MAX_LOADED {
            loaded.clear();
            cut = true;
        }
        if code.iter().all(|c| c.bytes.is_empty()) {
            return no("there is no code in this ELF file. It may hold only debug information, or only data.");
        }
        let (mut functions, mut objects, mut marks) = (vec![], vec![], vec![]);
        for s in f.symbols() {
            let (Ok(raw), at) = (s.name(), s.address() as u32) else { continue };
            if s.is_undefined() || raw.is_empty() {
                continue;
            }
            // $t, $t.12: instructions begin here, $d: data.
            match raw.strip_prefix('$').map(|r| r.split('.').next().unwrap_or("")) {
                Some("t" | "a" | "x") => marks.push((at & !1, true)),
                Some("d") => marks.push((at, false)),
                _ => match s.kind() {
                    SymbolKind::Text => functions.push(Named { at: at & !1, size: s.size() as u32, raw: raw.into(), weak: s.is_weak() }),
                    SymbolKind::Data if s.size() > 0 => objects.push(Named { at, size: s.size() as u32, raw: raw.into(), weak: s.is_weak() }),
                    _ => {}
                },
            }
        }
        functions.sort_by(|a, b| (a.at, b.size, a.weak, &a.raw).cmp(&(b.at, a.size, b.weak, &b.raw)));
        functions.dedup();
        objects.sort_by_key(|o| o.at);
        marks.sort();
        marks.dedup();
        if functions.is_empty() {
            notes.push("This ELF is stripped, so it has no function names. Use the ELF from before stripping.".into());
        }
        if !debug.contains_key("info") || !debug.contains_key("line") {
            notes.push("This ELF has no debug information, so no source line can be shown. Build with -g and keep the .elf. The program on the chip stays the same size.".into());
        }
        let build_id = f.build_id().ok().flatten().map(|b| b.iter().map(|b| format!("{b:02x}")).collect()).unwrap_or_default();
        let mut p = Program { name: name.into(), path: None, sha256: quarter_report::sha256(&all), arch, cpu, floats, entry: f.elf_header().e_entry(e), build_id, modified: None, notes, code, constants, loaded, cut, parts, functions, objects, marks, debug, info: OnceLock::new(), all };
        p.leave_out_dropped();
        Ok(p)
    }

    /// Functions that the linker threw out stay in the debug information of GNU ld, as if they began at address 0. When
    /// the flash begins there too, as on an nRF52, they would give their lines to the functions that really are there.
    /// In a copy they are moved to [`NOWHERE`].
    fn leave_out_dropped(&mut self) {
        let low = self.code.iter().any(|c| !c.bytes.is_empty() && c.at < 1 << 20);
        if !low || self.functions.first().is_some_and(|f| f.at == 0) {
            return;
        }
        // Section, place in it, and what stands there now.
        let mut moves: Moves = vec![];
        // Damaged debug information is told when a place is looked up.
        let _ = self.dropped(&mut moves);
        for (name, at, old) in moves {
            if !matches!(self.debug.get(name), Some(Debug::Unpacked(_))) {
                let copy = self.section(name).to_vec();
                self.debug.insert(name.into(), Debug::Unpacked(copy));
            }
            if let Some(Debug::Unpacked(b)) = self.debug.get_mut(name) {
                if let Some(b) = b.get_mut(at..at.saturating_add(4)) { b.copy_from_slice(&NOWHERE.wrapping_add(old).to_le_bytes()) }
            }
        }
        // A second list of the same ranges, with the same zeros.
        self.debug.remove("aranges");
    }

    /// Every address in the debug information that says 0 for a whole file, a function, or a run of lines.
    fn dropped(&self, moves: &mut Moves) -> Result<(), gimli::Error> {
        let dwarf = self.dwarf()?;
        // Places in a list of ranges where a walk was before. From there on it would find the same again.
        let (mut seen, mut seen_5) = (HashSet::new(), HashSet::new());
        let mut units = dwarf.units();
        while let Some(h) = units.next()? {
            let from = h.debug_info_offset().map_or(0, |o| o.0);
            let unit = dwarf.unit(h)?;
            let mut e = unit.entries_raw(None)?;
            while !e.is_empty() {
                let Some(abbrev) = e.read_abbreviation()? else { continue };
                let (mut low, mut high, mut ranges) = (None, None, None);
                for spec in abbrev.attributes() {
                    let here = from.saturating_add(e.next_offset().0);
                    let v = e.read_attribute(*spec)?;
                    match (v.name(), v.value()) {
                        (gimli::DW_AT_low_pc, gimli::AttributeValue::Addr(0)) => low = Some(("info", here, 0)),
                        (gimli::DW_AT_low_pc, gimli::AttributeValue::DebugAddrIndex(i)) if dwarf.address(&unit, i)? == 0 => low = Some(("addr", unit.addr_base.0.saturating_add(i.0.saturating_mul(4)), 0)),
                        // DWARF 2 and 3 have the end as an address, and not as a length.
                        (gimli::DW_AT_high_pc, gimli::AttributeValue::Addr(x)) => high = Some(("info", here, x as u32)),
                        (gimli::DW_AT_ranges, x) => ranges = dwarf.attr_ranges_offset(&unit, x)?,
                        _ => {}
                    }
                }
                if abbrev.tag() != gimli::DW_TAG_subprogram && abbrev.tag() != gimli::DW_TAG_compile_unit {
                    continue;
                }
                match ranges {
                    Some(o) if unit.header.version() >= 5 => self.dropped_in_list(o.0, &mut seen_5, moves),
                    Some(o) if unit.low_pc == 0 => {
                        let pair = |i: usize| self.section("ranges").get(i..i.checked_add(8)?).map(|b| (u32::from_le_bytes([b[0], b[1], b[2], b[3]]), u32::from_le_bytes([b[4], b[5], b[6], b[7]])));
                        let mut i = o.0;
                        // A pair that was read lies inside the section, so i + 4 and i + 8 cannot overflow; a hostile start is refused by pair.
                        while let Some((a, z)) = pair(i).filter(|p| *p != (0, 0) && seen.insert(i)) {
                            if a == 0 { moves.extend([("ranges", i, a), ("ranges", i + 4, z)]) }
                            i += 8;
                        }
                    }
                    // With ranges, the low end of a file is only what they count from.
                    None => if let Some(l) = low { moves.extend(std::iter::once(l).chain(high)) },
                    _ => {}
                }
            }
            if let Some(l) = &unit.line_program {
                // "The address is now 0": the begin of a run of lines.
                const ZERO: &[u8] = &[0, 5, 2, 0, 0, 0, 0];
                let run = l.header().raw_program_buf().slice();
                let from = run.as_ptr() as usize - self.section("line").as_ptr() as usize;
                moves.extend(run.windows(7).enumerate().filter(|w| w.1 == ZERO).map(|w| ("line", from + w.0 + 3, 0)));
            }
        }
        Ok(())
    }

    /// A list of ranges of DWARF 5: section 7.25 of the standard, "Range List Table".
    fn dropped_in_list(&self, mut at: usize, seen: &mut HashSet<usize>, moves: &mut Moves) {
        let b = self.section("rnglists");
        let word = |i: usize| b.get(i..i + 4).map_or(1, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let number = |mut i: usize| { while b.get(i).is_some_and(|b| b & 0x80 != 0) { i += 1 } i + 1 };
        while let Some(kind) = b.get(at).filter(|_| seen.insert(at)) {
            at = match kind {
                1 => number(at + 1),
                2..=4 => number(number(at + 1)),
                5 => at + 5,
                6 => {
                    if word(at + 1) == 0 { moves.extend([("rnglists", at + 1, 0), ("rnglists", at + 5, word(at + 5))]) }
                    at + 9
                }
                7 => {
                    if word(at + 1) == 0 { moves.push(("rnglists", at + 1, 0)) }
                    number(at + 5)
                }
                _ => return,
            };
        }
    }

    pub(crate) fn dwarf(&self) -> Result<gimli::Dwarf<Slice<'_>>, gimli::Error> {
        gimli::Dwarf::load(|id| Ok(EndianSlice::new(self.section(id.name().trim_start_matches(".debug_")), LittleEndian)))
    }

    /// `.debug_frame`: how each function keeps the registers of its caller. Empty when there is none.
    pub(crate) fn frame_info(&self) -> &[u8] {
        self.section("frame")
    }

    /// Variables and types, by the debug information. Or why there are none.
    pub(crate) fn info(&self) -> Result<&Info, &str> {
        self.info.get_or_init(|| Info::of(self)).as_ref().map_err(String::as_str)
    }

    /// Bytes that the program cannot change, such as a constant in the flash. None where the ELF has none, or two.
    pub(crate) fn constant(&self, at: u32, n: usize) -> Option<&[u8]> {
        let mut parts = self.constants.iter().filter_map(|c| {
            let i = at.checked_sub(c.at)? as usize;
            self.all.get(c.bytes.clone())?.get(i..i.checked_add(n)?)
        });
        parts.next().filter(|_| parts.next().is_none())
    }

    /// The parts that are written to the chip, with their bytes.
    pub(crate) fn loaded(&self) -> impl Iterator<Item = (&Loaded, &[u8])> {
        self.loaded.iter().filter_map(move |l| Some((l, self.all.get(l.bytes.clone())?)))
    }

    /// Address and size of a variable of the symbol table. None when there is no such name, or more than one.
    pub(crate) fn symbol(&self, name: &str) -> Option<(u32, u32)> {
        let mut all = self.objects.iter().filter(|o| o.raw == name).map(|o| (o.at, o.size));
        let first = all.next()?;
        all.all(|o| o == first).then_some(first)
    }

    /// The parts of the RAM that hold variables of the program, from and to, joined where they are near. Some chips have RAM from
    /// 0x10000000 on too, as the CCM of an STM32F4, and others have their flash there: what the program cannot change is none.
    pub(crate) fn ram(&self) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = vec![];
        let low = |o: &Named| (0x1000_0000..RAM.start).contains(&o.at) && self.constant(o.at, o.size as usize).is_none();
        for o in self.objects.iter().filter(|o| RAM.contains(&o.at) || low(o)) {
            let end = o.at.saturating_add(o.size);
            match out.last_mut() {
                Some(l) if o.at <= l.1.saturating_add(64) => l.1 = l.1.max(end),
                _ => out.push((o.at, end)),
            }
        }
        out
    }

    /// Address and size of the variable that an address lies in.
    pub(crate) fn extent(&self, at: u32) -> Option<(u32, u32)> {
        let n = self.objects.partition_point(|o| o.at <= at);
        self.objects[..n].iter().rev().take(16).find(|o| at - o.at < o.size).map(|o| (o.at, o.size))
    }

    pub(crate) fn section(&self, name: &str) -> &[u8] {
        match self.debug.get(name) {
            Some(Debug::Stored(r)) => self.all.get(r.clone()).unwrap_or_default(),
            Some(Debug::Unpacked(v)) => v,
            None => &[],
        }
    }

    /// Two bytes of the code as they lie in the ELF.
    pub fn half(&self, at: u32) -> Option<u16> {
        let c = &self.code[self.code.partition_point(|c| c.at <= at).checked_sub(1)?];
        let i = (at - c.at) as usize;
        Some(u16::from_le_bytes(self.all.get(c.bytes.clone())?.get(i..i.checked_add(2)?)?.try_into().ok()?))
    }

    /// Whether parts of the program are loaded to one place one after the other, so nobody knows which one ran.
    fn shared(&self, at: u32) -> bool {
        self.code.iter().filter(|c| at >= c.at && ((at - c.at) as usize) < c.bytes.len()).count() > 1
    }

    /// All names of the function at an address. One that is not weak comes first.
    fn functions(&self, at: u32) -> &[Named] {
        // Names without a size reach to the next one, and only inside of code.
        if self.half(at & !1).is_none() || self.shared(at) {
            return &[];
        }
        let n = self.functions.partition_point(|f| f.at <= at);
        let Some(last) = self.functions[..n].iter().rev().take(4096).position(|f| f.size > 0 && at - f.at < f.size).map(|back| n - 1 - back).or_else(|| n.checked_sub(1).filter(|i| self.functions[*i].size == 0)) else { return &[] };
        let same = |f: &&Named| (f.at, f.size) == (self.functions[last].at, self.functions[last].size);
        let first = last + 1 - self.functions[..=last].iter().rev().take_while(same).count();
        &self.functions[first..=last]
    }

    fn function(&self, at: u32) -> Option<&Named> {
        self.functions(at).first()
    }

    /// The variable that an address lies in, such as the array that was overrun.
    pub fn object(&self, at: u32) -> Option<(String, u32)> {
        let n = self.objects.partition_point(|o| o.at <= at);
        self.objects[..n].iter().rev().take(16).find(|o| at - o.at < o.size).map(|o| (plain_name(&o.raw), at - o.at))
    }

    /// Where an even address lies.
    pub fn at(&self, at: u32) -> At {
        if self.half(at).is_none() {
            return self.parts.iter().find(|p| at >= p.at && at - p.at < p.size).map_or(At::Nowhere, |p| At::Part(p.raw.clone()));
        }
        if self.shared(at) {
            return At::Code;
        }
        let mark = self.marks[..self.marks.partition_point(|m| m.0 <= at)].last();
        if let Some((_, false)) = mark {
            return At::Constants;
        }
        let from = match (mark, self.function(at)) {
            (Some(m), Some(f)) => m.0.max(f.at),
            (Some(m), None) => m.0,
            (None, Some(f)) => f.at,
            (None, None) => return At::Code,
        };
        let mut i = from;
        while i < at {
            let Some(h) = self.half(i) else { return At::Code };
            // The end is worked out wide, so an instruction that ends exactly at the top of memory is still walked.
            let next = u64::from(i) + if wide(h) { 4 } else { 2 };
            // This one reaches the top of memory, and `at` is after its start: it is inside it.
            let Ok(next) = u32::try_from(next) else { return At::Inside };
            i = next;
        }
        if i == at { At::Instruction } else { At::Inside }
    }

    /// The call that returns to this address: BL in front of it, or BLX with a register.
    pub fn call_before(&self, back: u32) -> Option<Call> {
        let back = back & !1;
        // Some(false) where nothing tells where the instructions begin.
        let begins = |at: u32| match self.at(at) { At::Instruction => Some(true), At::Code => Some(false), _ => None };
        let bl = back.checked_sub(4).and_then(|at| Some((at, self.half(at)?, self.half(at + 2)?)));
        if let Some((at, a, b, sure)) = bl.filter(|(_, a, b)| a >> 11 == 0b11110 && b & 0xd000 == 0xd000).and_then(|(at, a, b)| Some((at, a, b, begins(at)?))) {
            return Some(Call { at, sure, to: Some(back.wrapping_add_signed(far(a, b))) });
        }
        let at = back.checked_sub(2)?;
        // BLX Rm, and BLXNS Rm of Armv8-M.
        if self.half(at)? & 0xff83 == 0x4780 { Some(Call { at, sure: begins(at)?, to: None }) } else { None }
    }

    /// The function of the symbol table at an address.
    pub(crate) fn function_at(&self, at: u32) -> Option<Function> {
        self.function(at).map(|f| Function { name: plain_name(&f.raw), at: f.at, size: f.size })
    }

    /// Whether a BL of the program goes to this address.
    pub(crate) fn is_called(&self, to: u32) -> bool {
        self.code.iter().any(|c| {
            let bytes = self.all.get(c.bytes.clone()).unwrap_or_default();
            bytes.windows(4).step_by(2).enumerate().any(|(i, w)| {
                let (a, b) = (u16::from_le_bytes([w[0], w[1]]), u16::from_le_bytes([w[2], w[3]]));
                let back = c.at.wrapping_add(2 * i as u32 + 4);
                a >> 11 == 0b11110 && b & 0xd000 == 0xd000 && back.wrapping_add_signed(far(a, b)) == to && self.call_before(back).is_some_and(|k| k.sure)
            })
        })
    }

    /// Whether the function that begins at `from` has a jump into another one. Then it goes there without a call of its own
    /// (tail call), and the return address is still the one of its caller.
    pub(crate) fn jumps(&self, from: u32, to: &Function) -> bool {
        let Some(f) = self.function_at(from).filter(|f| f.at == from) else { return false };
        let into = |t: u32| t == to.at || t > to.at && t - to.at < to.size;
        let mut i = f.at;
        while i - f.at < f.size {
            let Some(a) = self.half(i) else { return false };
            // Numbers between the instructions.
            if let Some((_, false)) = self.marks[..self.marks.partition_point(|m| m.0 <= i)].last() {
                let Some(next) = i.checked_add(2) else { return false };
                i = next;
                continue;
            }
            // B in its encodings T2, T4 and T3 (DDI 0403E.e, A7.7.12).
            let (long, step) = if wide(a) { (self.half(i.wrapping_add(2)), 4) } else { (None, 2) };
            let goes = match long {
                None if a >> 11 == 0b11100 => Some((i32::from(a & 0x7ff) << 21) >> 20),
                Some(b) if a >> 11 == 0b11110 && b & 0xd000 == 0x9000 => Some(far(a, b)),
                Some(b) if a >> 11 == 0b11110 && b & 0xd000 == 0x8000 && a >> 7 & 7 != 7 => {
                    let (s, j1, j2) = (u32::from(a >> 10 & 1), u32::from(b >> 13 & 1), u32::from(b >> 11 & 1));
                    let n = s << 20 | j2 << 19 | j1 << 18 | u32::from(a & 0x3f) << 12 | u32::from(b & 0x7ff) << 1;
                    Some(((n << 11) as i32) >> 11)
                }
                _ => None,
            };
            if goes.is_some_and(|n| into(i.wrapping_add(4).wrapping_add_signed(n))) {
                return true;
            }
            let Some(next) = i.checked_add(step) else { return false };
            i = next;
        }
        false
    }

    /// Function and line for each address.
    pub fn places(&self, addresses: &[u32]) -> Vec<Place> {
        let ctx = self.dwarf().and_then(addr2line::Context::from_dwarf);
        addresses.iter().map(|at| self.place(ctx.as_ref().ok(), *at)).collect()
    }

    fn place(&self, ctx: Option<&addr2line::Context<Slice>>, at: u32) -> Place {
        let names = self.functions(at);
        let mut p = Place { address: at, ..Place::default() };
        let call_it = |p: &mut Place, n: usize| if let Some(f) = names.get(n) {
            p.function = Some((plain_name(&f.raw), at - f.at));
            p.also = names.iter().enumerate().filter(|x| x.0 != n).map(|x| plain_name(&x.1.raw)).collect();
        };
        call_it(&mut p, 0);
        if self.shared(at) {
            p.why = "The ELF has more than one section that is loaded to this address at different times (an overlay). Which one was loaded cannot be determined, so no function or line is shown.".into();
            return p;
        }
        if self.half(at & !1).is_none() || self.section("info").is_empty() {
            return p;
        }
        match ctx.ok_or(()).and_then(|c| frames(c, at).map_err(|_| ())) {
            Err(()) => p.why = "The debug information for this address is damaged.".into(),
            Ok((f, ranges)) => {
                // Both tables have to mean the same function, or the line is of another one.
                let name = f.last().map_or("", |f| f.function.as_str());
                let named = names.iter().position(|s| plain_name(&s.raw) == name);
                let same = name.is_empty() || ranges.iter().any(|r| (r.0..r.1).contains(&at) && (names.is_empty() || named.is_some() || r.0 == names[0].at));
                if let Some(n) = named.filter(|_| same) {
                    call_it(&mut p, n);
                }
                if same {
                    p.frames = f;
                    if p.frames.len() == 1 && p.frames[0].function.is_empty() {
                        p.frames[0].function = p.function.as_ref().map(|f| f.0.clone()).unwrap_or_default();
                    }
                } else {
                    p.why = format!("The debug information names {} here, but the symbol table names {}. No line is shown.", f.last().map_or("", |f| &f.function), p.function.as_ref().map_or("", |f| &f.0));
                }
                if p.why.is_empty() && p.frames.first().is_none_or(|f| f.line == 0) {
                    p.why = "The debug information has no line for this address. Libraries are often built without it.".into();
                }
            }
        }
        p
    }
}

/// The functions at an address, and the addresses from and to which the outermost of them goes.
type Found = (Vec<Frame>, Vec<(u32, u32)>);

fn frames(ctx: &addr2line::Context<Slice>, at: u32) -> Result<Found, gimli::Error> {
    let (mut out, mut where_to, mut entry) = (vec![], vec![], None);
    let mut all = ctx.find_frames(at.into()).skip_all_loads()?;
    while let Some(f) = all.next()? {
        if out.len() == MAX_FRAMES {
            break;
        }
        let function = f.function.as_ref().and_then(|n| n.raw_name().ok()).map(|n| plain_name(&n)).unwrap_or_default();
        let (file, line) = f.location.map(|l| (l.file.unwrap_or_default().to_string(), l.line.unwrap_or(0))).unwrap_or_default();
        out.push(Frame { function, line: if file.is_empty() { 0 } else { line }, file });
        entry = f.dw_die_offset;
    }
    // addr2line 0.27 takes the names of files from the first unit that has the address, also when the function is in
    // another one. So the function is looked for in that first unit: when it is not there, its ranges are missing here.
    if let (Some(o), Some(u)) = (entry, ctx.find_dwarf_and_unit(at.into()).skip_all_loads()) {
        if let Ok(e) = u.unit.entry(o) {
            let mut ranges = u.dwarf.die_ranges(u.unit, &e)?;
            while let Some(r) = ranges.next()? {
                where_to.push((r.begin as u32 & !1, r.end as u32));
            }
        }
    }
    Ok((out, where_to))
}

/// Which processor the ELF was built for: Tag_CPU_arch and Tag_CPU_name of the "Addenda to, and Errata in, the ABI for
/// the Arm Architecture", build attributes of the vendor aeabi. And Tag_FP_arch: whether its code may use an FPU.
fn attributes(d: &[u8]) -> (Option<Arch>, String, bool) {
    let read = || -> object::read::Result<(Option<Arch>, String, bool)> {
        let (mut arch, mut profile, mut cpu, mut floats) = (0, 0, String::new(), false);
        let mut parts = object::read::elf::AttributesSection::<FileHeader32<Endianness>>::new(Endianness::Little, d)?.subsections()?;
        while let Some(p) = parts.next()? {
            if p.vendor() != b"aeabi" {
                continue;
            }
            let mut groups = p.subsubsections();
            while let Some(g) = groups.next()? {
                // Only what holds for the whole file.
                if g.tag().0 != 1 {
                    continue;
                }
                let mut r = g.attributes();
                while let Some(tag) = r.read_tag()? {
                    match tag {
                        4 | 5 => {
                            let n = String::from_utf8_lossy(r.read_string()?).into_owned();
                            if tag == 5 { cpu = n }
                        }
                        32 => { r.read_integer()?; r.read_string()?; }
                        6 => arch = r.read_integer()?,
                        7 => profile = r.read_integer()?,
                        10 => floats = r.read_integer()? != 0,
                        t if t > 32 && t % 2 == 1 => _ = r.read_string()?,
                        _ => _ = r.read_integer()?,
                    }
                }
            }
        }
        Ok((Arch::of_tag(arch, profile), cpu, floats))
    };
    read().unwrap_or_default()
}

/// How far BL, and B in its longest form, go from the address four behind them.
fn far(a: u16, b: u16) -> i32 {
    let (s, j1, j2) = (u32::from(a >> 10 & 1), u32::from(b >> 13 & 1), u32::from(b >> 11 & 1));
    let far = s << 24 | (1 ^ j1 ^ s) << 23 | (1 ^ j2 ^ s) << 22 | u32::from(a & 0x3ff) << 12 | u32::from(b & 0x7ff) << 1;
    ((far << 7) as i32) >> 7
}

fn wide(half: u16) -> bool {
    half >> 11 >= 0b11101
}

/// A name of C++ or Rust as it stands in the source, without the types of its arguments. One that is written in a way
/// that is not read here stays as the linker has it.
pub fn plain_name(raw: &str) -> String {
    if let Ok(d) = rustc_demangle::try_demangle(raw) {
        return format!("{d:#}");
    }
    cpp(raw).unwrap_or_else(|| raw.to_string())
}

/// `_ZN4Uart4sendEPKhj` is `Uart::send`. Templates and operators are left as they are.
fn cpp(raw: &str) -> Option<String> {
    let s = raw.strip_prefix("_Z")?;
    let (mut s, nested) = match s.strip_prefix('N') { Some(r) => (r.trim_start_matches(['K', 'V', 'r']), true), None => (s.strip_prefix('L').unwrap_or(s), false) };
    let mut names: Vec<&str> = vec![];
    loop {
        if let Some(r) = s.strip_prefix("12_GLOBAL__N_1") {
            names.push("(anonymous namespace)");
            s = r;
        } else if nested && s.starts_with('L') && s[1..].starts_with(|c: char| c.is_ascii_digit()) {
            // A name that only its own file sees, such as a static function in a namespace.
            s = &s[1..];
        } else if s.starts_with(|c: char| c.is_ascii_digit()) {
            let n = s.find(|c: char| !c.is_ascii_digit())?;
            let end = n.checked_add(s[..n].parse().ok()?)?;
            names.push(s.get(n..end)?);
            s = &s[end..];
            if !nested { break }
        } else if nested && s.starts_with('E') {
            break;
        } else if nested && names.last().is_some() && ["C1", "C2", "C3", "C4"].iter().any(|c| s.starts_with(c)) {
            names.push(names[names.len() - 1]);
            s = &s[2..];
        } else {
            return None;
        }
    }
    // A template names its types behind the name, and they would be lost.
    if names.is_empty() || (!nested && s.starts_with('I')) { None } else { Some(names.join("::")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GCC writes the ranges of a file as "from here, so many bytes", one for each function, dropped or not.
    #[test]
    fn dropped_functions_are_found_in_a_list_of_ranges() {
        let mut p = Program::read("a", include_bytes!("../../tests/crash/dropped-dwarf5.elf").to_vec()).unwrap();
        let list = [5, 1, 0, 0, 0, 7, 0, 0, 0, 0, 0xe0, 1, 7, 0x40, 0, 0, 0, 0x10, 6, 0, 0, 0, 0, 0x60, 0, 0, 0, 4, 0x81, 1, 2, 3, 1, 2, 1, 9, 7, 0, 0, 0, 0, 5, 0, 7, 0, 0, 0, 0, 5];
        p.debug.insert("rnglists".into(), Debug::Unpacked(list.to_vec()));
        let mut moves = vec![];
        p.dropped_in_list(0, &mut Default::default(), &mut moves);
        assert_eq!(moves, [("rnglists", 6, 0), ("rnglists", 19, 0), ("rnglists", 23, 0x60), ("rnglists", 37, 0)]);
        // A list that is cut off ends.
        for n in 0..list.len() {
            p.debug.insert("rnglists".into(), Debug::Unpacked(list[..n].to_vec()));
            p.dropped_in_list(0, &mut Default::default(), &mut vec![]);
        }
    }

    /// An ELF for Arm with these sections. Code lies at 0x100.
    fn made(sections: &[(&str, u32, Vec<u8>)]) -> Vec<u8> {
        let mut names = vec![0u8];
        let (mut body, mut rows) = (vec![0u8; 52], vec![0u8; 40]);
        let mut all: Vec<(&str, u32, Vec<u8>)> = vec![(".text", 6, vec![0; 64])];
        all.extend(sections.iter().cloned());
        let count = all.len() + 2;
        for (i, (name, flags, data)) in all.into_iter().chain([(".shstrtab", 0, vec![])]).enumerate() {
            let at = names.len() as u32;
            names.extend(name.bytes().chain([0]));
            let data = if i + 2 == count { names.clone() } else { data };
            for v in [at, if i + 2 == count { 3 } else { 1 }, flags, if i == 0 { 0x100 } else { 0 }, body.len() as u32, data.len() as u32, 0, 0, 1, 0] {
                rows.extend(u32::to_le_bytes(v));
            }
            body.extend(data);
        }
        let mut head = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0\x02\0\x28\0\x01\0\0\0\0\0\0\0\0\0\0\0".to_vec();
        head.extend((body.len() as u32).to_le_bytes());
        head.extend([0, 0, 0, 5, 52, 0, 32, 0, 0, 0, 40, 0]);
        head.extend([(count as u16).to_le_bytes(), (count as u16 - 1).to_le_bytes()].concat());
        body[..52].copy_from_slice(&head);
        [body, rows].concat()
    }

    /// Code and constants lie at 0x10000000 here, as in an RP2040, and variables in the RAM above and in one at 0x10010000.
    #[test]
    fn the_ram_of_a_program_is_where_its_variables_are() {
        let mut p = Program::read("a", made(&[])).unwrap();
        p.constants[0].at = 0x1000_0000;
        let object = |at, size| Named { at, size, raw: "x".into(), weak: false };
        p.objects = vec![object(0x1000_0010, 16), object(0x1001_0000, 8), object(0x2000_0000, 4), object(0x2000_0040, 4), object(0x2000_0041, 1), object(0x2000_0085, 4), object(0x4000_0000, 4)];
        // 0x20000004 and 64 more is 0x20000044, so the second is near. 0x20000044 and 64 more is 0x20000084, one short of the last.
        assert_eq!(p.ram(), [(0x1001_0000, 0x1001_0008), (0x2000_0000, 0x2000_0044), (0x2000_0085, 0x2000_0089)]);
        p.objects.clear();
        assert!(p.ram().is_empty());
    }

    /// 20,000 functions that all point into one list of ranges, each a little further: 16 GB from a file of 200 KB.
    #[test]
    fn a_small_file_does_not_take_all_memory() {
        let (functions, pairs) = (20_000u32, 12_500u32);
        let mut info = vec![4, 0, 0, 0, 0, 0, 4, 1, 0, 0, 0, 0];
        (0..functions).for_each(|i| { info.push(2); info.extend((i % pairs * 8).to_le_bytes()) });
        info.push(0);
        let info = [(info.len() as u32).to_le_bytes().to_vec(), info].concat();
        // A unit with low_pc, and functions with ranges.
        let abbrev = vec![1, 0x11, 1, 0x11, 1, 0, 0, 2, 0x2e, 0, 0x55, 0x17, 0, 0, 0];
        let ranges: Vec<u8> = (0..pairs).flat_map(|_| [0, 0, 0, 0, 1, 0, 0, 0]).collect();
        let mut p = Program::read("x", made(&[(".debug_info", 0, info.clone()), (".debug_abbrev", 0, abbrev), (".debug_ranges", 0, ranges.clone()), (".debug_line", 0, vec![])])).unwrap();
        // Opening it has moved them already.
        assert_ne!(p.section("ranges"), &ranges[..]);
        p.debug.extend([("ranges".into(), Debug::Unpacked(ranges)), ("info".into(), Debug::Unpacked(info))]);
        let mut moves = vec![];
        p.dropped(&mut moves).unwrap();
        assert!(moves.len() > 1000 && moves.len() <= 2 * pairs as usize + functions as usize, "{}", moves.len());
        // The same for the lists of DWARF 5.
        p.debug.insert("rnglists".into(), Debug::Unpacked([7, 0, 0, 0, 0, 1].repeat(pairs as usize)));
        let (mut moves, mut seen) = (vec![], Default::default());
        (0..functions as usize).for_each(|i| p.dropped_in_list(i % pairs as usize * 6, &mut seen, &mut moves));
        assert!(moves.len() <= pairs as usize, "{}", moves.len());
    }

    /// An older library with DWARF 4 beside new code with DWARF 5. Their lists lie in two sections, at the same offset.
    #[test]
    fn lists_of_two_versions_do_not_hide_each_other() {
        let unit = |head: &[u8]| { let b = [head, &[1, 0, 0, 0, 0, 2, 12, 0, 0, 0, 0]].concat(); [(b.len() as u32).to_le_bytes().to_vec(), b].concat() };
        let info = [unit(&[4, 0, 0, 0, 0, 0, 4]), unit(&[5, 0, 1, 4, 0, 0, 0, 0])].concat();
        let abbrev = vec![1, 0x11, 1, 0x11, 1, 0, 0, 2, 0x2e, 0, 0x55, 0x17, 0, 0, 0];
        let ranges = [vec![0; 16], 0x60u32.to_le_bytes().to_vec(), vec![0; 8]].concat();
        let lists = [vec![0; 12], vec![7, 0, 0, 0, 0, 0x60, 0]].concat();
        let p = Program::read("x", made(&[(".debug_info", 0, info), (".debug_abbrev", 0, abbrev), (".debug_ranges", 0, ranges), (".debug_rnglists", 0, lists), (".debug_line", 0, vec![])])).unwrap();
        assert_eq!(&p.section("ranges")[12..16], &NOWHERE.to_le_bytes());
        assert_eq!(&p.section("rnglists")[13..17], &NOWHERE.to_le_bytes());
    }

    #[test]
    fn packed_sections_have_one_limit_together_and_only_those_that_are_read() {
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::best());
        z.write_all(&vec![0; 1 << 20]).unwrap();
        // Elf32_Chdr: zlib, the size, the alignment.
        let block = [1u32.to_le_bytes(), (1u32 << 20).to_le_bytes(), 1u32.to_le_bytes()].concat().into_iter().chain(z.finish().unwrap()).collect::<Vec<u8>>();
        let names: Vec<String> = (0..9).map(|i| format!(".debug_x{i}")).chain([".debug_str".into(), ".debug_info".into(), ".debug_line".into()]).collect();
        let file = made(&names.iter().map(|n| (n.as_str(), 0x800, block.clone())).collect::<Vec<_>>());
        let p = Program::read("x", file.clone()).unwrap();
        assert_eq!(p.debug.keys().collect::<Vec<_>>(), ["info", "line", "str"]);
        let p = Program::limited("x", file, 2 << 20).unwrap();
        assert_eq!(p.debug.len(), 2);
        assert!(p.notes.iter().any(|n| n.contains("too large")), "{:?}", p.notes);
    }

    /// Two parts of a program that are loaded to one place, one after the other.
    #[test]
    fn code_that_shares_its_address_gives_no_line() {
        let mut p = Program::read("a", include_bytes!("../../tests/crash/dropped-dwarf4.elf").to_vec()).unwrap();
        p.code.push(p.code[0].clone());
        let x = &p.places(&[0x50])[0];
        assert!(x.frames.is_empty() && x.function.is_none() && x.why.contains("more than one section"), "{x:?}");
        assert_eq!(p.at(0x50), At::Code);
    }

    #[test]
    fn names_are_read_as_in_the_source() {
        // As c++filt says, without the arguments.
        for (raw, plain) in [
            ("_ZN10WiFiSocket11ReceiveDataEt", "WiFiSocket::ReceiveData"), ("_ZN13NetworkBuffer8FindLastEPS_", "NetworkBuffer::FindLast"), ("_Z5setupv", "setup"),
            ("_ZN4UartC2Ev", "Uart::Uart"), ("_ZNK4Uart4busyEv", "Uart::busy"), ("_ZN12_GLOBAL__N_14tickEv", "(anonymous namespace)::tick"),
            ("main", "main"), ("_ZN3FooIiE3barEv", "_ZN3FooIiE3barEv"), ("_Z3maxIiET_S0_S0_", "_Z3maxIiET_S0_S0_"), ("_ZN99x", "_ZN99x"), ("_Z", "_Z"), ("_ZN4Uartaaaa", "_ZN4Uartaaaa"),
            ("_ZN4core3ptr13read_volatile17h0123456789abcdefE", "core::ptr::read_volatile"),
        ] {
            assert_eq!(plain_name(raw), plain);
        }
    }

    /// A DWARF64 unit whose list of ranges lies at the very end of the address space: the walk added 8 to it unchecked.
    #[test]
    fn a_hostile_offset_of_ranges_does_not_panic() {
        for at in [u64::MAX - 7, u64::MAX - 3, u64::MAX, 1 << 63, 0xffff_ffff] {
            // DWARF64 header: 0xffffffff, a 64-bit length, version 4, a 64-bit offset into abbrev, address size 4.
            let mut body = vec![4, 0];
            body.extend(0u64.to_le_bytes());
            body.push(4);
            // The unit: low_pc 0, and ranges at a 64-bit offset.
            body.push(1);
            body.extend(0u32.to_le_bytes());
            body.extend(at.to_le_bytes());
            body.push(0);
            let mut info = vec![0xff, 0xff, 0xff, 0xff];
            info.extend((body.len() as u64).to_le_bytes());
            info.extend(body);
            let abbrev = vec![1, 0x11, 1, 0x11, 1, 0x55, 0x17, 0, 0, 0];
            let mut p = Program::read("x", made(&[(".debug_info", 0, info.clone()), (".debug_abbrev", 0, abbrev), (".debug_ranges", 0, vec![0; 16]), (".debug_line", 0, vec![])])).unwrap();
            p.debug.insert("info".into(), Debug::Unpacked(info));
            let mut moves = vec![];
            let _ = p.dropped(&mut moves);
            assert!(moves.is_empty(), "{at:#x}: {moves:?}");
        }
    }

    /// Code that ends at the top of the address space: stepping over a wide instruction there must not overflow.
    #[test]
    fn code_at_the_top_of_memory_does_not_overflow() {
        let mut p = Program::read("a", made(&[])).unwrap();
        let start = 0xffff_ffc0u32;
        let r = p.code[0].bytes.clone();
        // A 32-bit Thumb instruction in the last four bytes.
        p.all[r.start + 60..r.start + 64].copy_from_slice(&[0x00, 0xf0, 0x00, 0xf8]);
        p.code[0].at = start;
        p.functions.push(Named { at: start, size: 64, raw: "f".into(), weak: false });
        for at in [0xffff_fffcu32, 0xffff_fffe, 0xffff_ffff, 0xffff_fffa] {
            let _ = p.at(at);
        }
        let _ = p.call_before(0xffff_ffff);
        let _ = p.call_before(0xffff_fffe);
    }
}

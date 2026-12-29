//! Bytes of flash and RAM: of the whole program, for each compiled file, and for each memory of the chip.

use std::collections::HashMap;

use crate::{Class, Elf, Map, Section};

/// Bytes. `flash` and `ram` are the same bytes counted by place: what the start code copies is in both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Use {
    pub code: u64,
    pub constant: u64,
    pub data: u64,
    pub zero: u64,
    pub flash: u64,
    /// Without what the program takes later from the heap, and the stack only if the linker script keeps room for it.
    pub ram: u64,
}

impl Use {
    fn add(&mut self, k: Kind, bytes: u64) {
        let part = match k.class {
            Class::Code => &mut self.code,
            Class::Constant => &mut self.constant,
            Class::Data => &mut self.data,
            Class::Zero => &mut self.zero,
            Class::NotLoaded => return,
        };
        *part = part.saturating_add(bytes);
        if k.flash {
            self.flash = self.flash.saturating_add(bytes);
        }
        if k.ram {
            self.ram = self.ram.saturating_add(bytes);
        }
    }
}

#[derive(Clone, Copy)]
struct Kind {
    class: Class,
    flash: bool,
    ram: bool,
}

impl From<&Section> for Kind {
    fn from(s: &Section) -> Kind {
        Kind { class: s.class, flash: s.flash, ram: s.ram }
    }
}

/// All sections together. Gaps between sections are not in it; [`region_use`] has them.
pub fn total(elf: &Elf) -> Use {
    let mut u = Use::default();
    elf.sections.iter().for_each(|s| u.add(s.into(), s.size));
    u
}

/// The three numbers that the program `size` prints, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Berkeley {
    pub text: u64,
    pub data: u64,
    pub bss: u64,
}

/// The sums of `size`, by the rule of `berkeley_sum` in GNU binutils (binutils/size.c): what is code or only read is
/// "text", what has bytes in the file is "data", and the rest is "bss".
pub fn berkeley(elf: &Elf) -> Berkeley {
    let mut b = Berkeley::default();
    for s in elf.sections.iter().filter(|s| s.class != Class::NotLoaded) {
        let part = if s.executable() || !s.writable() {
            &mut b.text
        } else if s.class == Class::Zero {
            &mut b.bss
        } else {
            &mut b.data
        };
        *part = part.saturating_add(s.size);
    }
    b
}

/// A memory of the chip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub name: String,
    pub origin: u64,
    /// In bytes.
    pub length: u64,
}

fn number(s: &str) -> Option<u64> {
    let s = s.trim();
    let (s, times) = match s.strip_suffix(['K', 'k']) {
        Some(s) => (s, 1 << 10),
        None => s.strip_suffix(['M', 'm']).map_or((s, 1), |s| (s, 1 << 20)),
    };
    let n = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => u64::from_str_radix(h, 16).ok()?,
        None => s.parse().ok()?,
    };
    n.checked_mul(times)
}

impl Region {
    /// As a person types it: `FLASH=0x08000000+512K`. K is 1024 bytes and M is 1024 K, as in linker scripts.
    pub fn parse(s: &str) -> Result<Region, String> {
        let read = || {
            let (name, rest) = s.split_once('=')?;
            let (origin, length) = rest.split_once('+')?;
            let name = name.trim();
            (!name.is_empty()).then_some(Region { name: name.into(), origin: number(origin)?, length: number(length)? })
        };
        read().ok_or_else(|| format!("\"{s}\" is not a memory. Write it like FLASH=0x08000000+512K."))
    }
}

/// How full a memory is, in bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionUse {
    pub region: Region,
    /// Under a section.
    pub used: u64,
    /// From the beginning to the end of the last section, gaps included: "Used Size" of `ld --print-memory-usage`.
    pub reach: u64,
    /// What does not fit.
    pub over: u64,
}

impl RegionUse {
    /// How much of the length is reached, in percent.
    pub fn percent(&self) -> Option<f64> {
        (self.region.length > 0).then(|| self.reach as f64 / self.region.length as f64 * 100.0)
    }
}

/// How full each memory is. What is copied at the start counts where it is stored and where it runs. Also gives the names
/// of sections that begin in none of the memories.
pub fn region_use(elf: &Elf, regions: &[Region]) -> (Vec<RegionUse>, Vec<String>) {
    let mut ranges: Vec<Vec<(u64, u64)>> = vec![Vec::new(); regions.len()];
    let mut outside = Vec::new();
    for s in elf.sections.iter().filter(|s| s.takes_addresses() && s.size > 0) {
        let stored = (s.flash && s.load != s.address).then_some(s.load);
        let mut missed = false;
        for at in [Some(s.address), stored].into_iter().flatten() {
            match regions.iter().position(|r| at >= r.origin && at - r.origin < r.length) {
                Some(i) => ranges[i].push((at, s.size)),
                None => missed = true,
            }
        }
        if missed {
            outside.push(s.name.clone());
        }
    }
    let full = regions.iter().zip(ranges).map(|(r, ranges)| {
        let end = ranges.iter().map(|(a, n)| a.saturating_add(*n)).max().unwrap_or(r.origin);
        let reach = end - r.origin;
        RegionUse { region: r.clone(), used: crate::covered(ranges), reach, over: reach.saturating_sub(r.length) }
    });
    (full.collect(), outside)
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileUse {
    /// As in the map: `build/main.o`, `libc.a(memcpy.o)`, or `<internal>` for what lld made itself.
    pub name: String,
    pub bytes: Use,
}

impl FileUse {
    /// The library that it came out of, if it did.
    pub fn library(&self) -> Option<&str> {
        self.name.strip_suffix(')')?.rsplit_once('(').map(|(l, _)| l)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Files {
    /// The largest first, by flash and RAM together. Only files that gave something to the memory of the chip.
    pub files: Vec<FileUse>,
    /// In the sections but of no file: padding, and room that the linker script keeps, as for a stack.
    pub rest: Use,
    /// There was no program to ask, so what a section is for was told by its name.
    pub guessed: bool,
    pub notes: Vec<String>,
}

/// The first note of [`by_file`] when the map is of another build.
pub const UNFIT: &str = "This map does not fit this program. Are they from the same build?";

/// Bytes for each compiled file. The files and `rest` add up to [`total`].
pub fn by_file(elf: &Elf, map: &Map) -> Files {
    let mut exact: HashMap<(&str, u64), usize> = HashMap::new();
    let mut named: HashMap<&str, usize> = HashMap::new();
    for (i, s) in elf.sections.iter().enumerate() {
        exact.entry((&s.name, s.address)).or_insert(i);
        named.entry(&s.name).or_insert(i);
    }
    let mut notes = Vec::new();
    let mut seen = vec![false; elf.sections.len()];
    let kinds: Vec<Option<Kind>> = map
        .sections
        .iter()
        .map(|o| {
            let found = exact.get(&(o.name.as_str(), o.address)).or_else(|| named.get(o.name.as_str()));
            let Some(i) = found.copied().filter(|i| !seen[*i]) else {
                if o.size > 0 && !unloaded(&o.name) {
                    notes.push(format!("{} is in the map and not in the program.", o.name));
                }
                return None;
            };
            seen[i] = true;
            let s = &elf.sections[i];
            if s.class != Class::NotLoaded && s.size != o.size {
                notes.push(format!("{} has {} bytes in the program and {} in the map.", s.name, s.size, o.size));
            }
            Some(s.into())
        })
        .collect();
    for (s, _) in elf.sections.iter().zip(&seen).filter(|(s, seen)| !**seen && s.class != Class::NotLoaded && s.size > 0) {
        notes.push(format!("{} is in the program and not in the map.", s.name));
    }
    if !notes.is_empty() {
        notes.insert(0, UNFIT.into());
        notes.truncate(20);
    }
    gather(map, &kinds, false, notes)
}

/// The same with only a map at hand. What a section is for is then a guess by its name.
pub fn files_of_map(map: &Map) -> Files {
    let kinds: Vec<_> = map
        .sections
        .iter()
        .map(|o| {
            let begins = |all: &[&str]| all.iter().any(|b| o.name.starts_with(b));
            let class = if unloaded(&o.name) {
                return None;
            } else if begins(&[".bss", ".sbss", ".tbss", ".noinit", ".stack", ".heap", "._user_heap_stack"]) {
                Class::Zero
            } else if begins(&[".data", ".sdata", ".tdata"]) {
                Class::Data
            } else if begins(&[".text", ".init", ".fini", ".plt"]) && !begins(&[".init_array", ".fini_array"]) {
                Class::Code
            } else {
                Class::Constant
            };
            let copied = o.load.is_some_and(|l| l != o.address);
            Some(Kind { class, flash: class != Class::Zero, ram: copied || matches!(class, Class::Zero | Class::Data) })
        })
        .collect();
    gather(map, &kinds, true, Vec::new())
}

fn unloaded(name: &str) -> bool {
    [".debug", ".comment", ".stab", ".symtab", ".strtab", ".shstrtab", ".line", ".note.GNU-stack"]
        .iter()
        .any(|b| name.starts_with(b))
        || name.ends_with(".attributes")
}

fn gather(map: &Map, kinds: &[Option<Kind>], guessed: bool, mut notes: Vec<String>) -> Files {
    let mut files = vec![Use::default(); map.files.len()];
    let mut left: Vec<u64> = map.sections.iter().map(|s| s.size).collect();
    let mut short = vec![false; left.len()];
    for p in &map.pieces {
        let Some(kind) = kinds[p.section] else { continue };
        // Never more than the section has, so the sum stays right for a damaged map too.
        let bytes = p.size.min(left[p.section]);
        short[p.section] |= bytes < p.size;
        left[p.section] -= bytes;
        files[p.file].add(kind, bytes);
    }
    for (s, _) in map.sections.iter().zip(&short).filter(|(_, short)| **short).take(20) {
        notes.push(format!("The files give more to {} than it has, so some of its bytes may stand at the wrong file.", s.name));
    }
    let mut rest = Use::default();
    for (kind, left) in kinds.iter().zip(left) {
        if let Some(kind) = kind {
            rest.add(*kind, left);
        }
    }
    let mut files: Vec<FileUse> = files
        .into_iter()
        .zip(&map.files)
        .filter(|(u, _)| *u != Use::default())
        .map(|(bytes, name)| FileUse { name: name.clone(), bytes })
        .collect();
    files.sort_by(|a, b| {
        let size = |f: &FileUse| f.bytes.flash.saturating_add(f.bytes.ram);
        size(b).cmp(&size(a)).then_with(|| a.name.cmp(&b.name))
    });
    Files { files, rest, guessed, notes }
}

//! What the linker wrote down of its work: which piece of which compiled file went where. The maps of GNU ld
//! (`-Wl,-Map=firmware.map`) and of LLVM lld (the same flag, and `-C link-arg=-Map=firmware.map` for Rust).

use std::collections::HashMap;
use std::path::Path;

use crate::Region;

const MAX_REGIONS: usize = 256;
const MAX_SECTIONS: usize = 200_000;
const MAX_PIECES: usize = 8_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Linker {
    Gnu,
    Lld,
}

/// A section of the finished program.
#[derive(Debug, Clone, PartialEq)]
pub struct OutSection {
    pub name: String,
    pub address: u64,
    /// Where it is stored, when the map says so.
    pub load: Option<u64>,
    /// In bytes.
    pub size: u64,
}

/// What one compiled file gave to a section.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// In [`Map::sections`].
    pub section: usize,
    /// In [`Map::files`].
    pub file: usize,
    /// What it was called in the compiled file. With `-ffunction-sections` the function is in it.
    pub name: String,
    pub address: u64,
    /// In bytes.
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Map {
    pub linker: Linker,
    /// The memories of the linker script. lld does not write them.
    pub regions: Vec<Region>,
    pub sections: Vec<OutSection>,
    /// `main.o`, or `libc.a(memcpy.o)` for one out of a library.
    pub files: Vec<String>,
    /// Without empty ones.
    pub pieces: Vec<Piece>,
}

fn hex(s: &str) -> Option<u64> {
    u64::from_str_radix(s.strip_prefix("0x")?, 16).ok()
}

/// The first word of a line and all after it.
fn word(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    s.split_at(s.find(char::is_whitespace).unwrap_or(s.len()))
}

/// "0x08000000 0x1c main.o": address, size, and the rest.
fn place(s: &str) -> Option<(u64, u64, &str)> {
    let (a, s) = word(s);
    let (n, s) = word(s);
    Some((hex(a)?, hex(n)?, s.trim()))
}

struct Builder {
    map: Map,
    known: HashMap<String, usize>,
    /// It has more than is read: a small line takes much more room in memory than in the file.
    full: bool,
}

impl Builder {
    fn section(&mut self, name: &str, address: u64, load: Option<u64>, size: u64) {
        if self.map.sections.len() == MAX_SECTIONS {
            self.full = true;
            return;
        }
        self.map.sections.push(OutSection { name: name.into(), address, load, size });
    }
    fn piece(&mut self, name: &str, address: u64, size: u64, file: &str) {
        if size == 0 || file.is_empty() || self.map.sections.is_empty() {
            return;
        }
        if self.full || self.map.pieces.len() == MAX_PIECES {
            self.full = true;
            return;
        }
        let file = match self.known.get(file) {
            Some(i) => *i,
            None => {
                self.map.files.push(file.into());
                self.known.insert(file.into(), self.map.files.len() - 1);
                self.map.files.len() - 1
            }
        };
        self.map.pieces.push(Piece { section: self.map.sections.len() - 1, file, name: name.into(), address, size });
    }
    fn end(self) -> Result<Map, String> {
        if self.full {
            return Err(format!("More than {MAX_SECTIONS} sections or {MAX_PIECES} pieces are not read."));
        }
        Ok(self.map)
    }
}

impl Map {
    pub fn open(path: &Path) -> Result<Map, String> {
        let all = crate::bytes_of(path, crate::MAX_MAP)?;
        Map::read(&String::from_utf8_lossy(&all)).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn read(text: &str) -> Result<Map, String> {
        let mut lines = text.lines();
        let mut regions = Vec::new();
        let mut in_regions = false;
        while let Some(line) = lines.next() {
            let t = line.trim();
            if t.starts_with("VMA") && t.ends_with("Symbol") && t.contains("LMA") {
                return lld(lines).end();
            }
            if t == "Linker script and memory map" {
                return gnu(lines, regions).end();
            }
            if t == "Memory Configuration" {
                in_regions = true;
            } else if in_regions && let Some((origin, length, _)) = place(word(t).1) {
                let name = word(t).0;
                if name != "*default*" && regions.len() < MAX_REGIONS {
                    regions.push(Region { name: name.into(), origin, length });
                }
            }
        }
        Err("This is not a map of GNU ld or LLVM lld. For GNU tools in another language, link with LC_ALL=C. The maps of Keil and IAR are not read.".into())
    }
}

fn start(linker: Linker, regions: Vec<Region>) -> Builder {
    let map = Map { linker, regions, sections: Vec::new(), files: Vec::new(), pieces: Vec::new() };
    Builder { map, known: HashMap::new(), full: false }
}

/// Sections begin at the edge, pieces after one space. A name that is too long stands on a line of its own.
fn gnu(lines: std::str::Lines, regions: Vec<Region>) -> Builder {
    let mut b = start(Linker::Gnu, regions);
    let mut waiting: Option<(&str, bool)> = None;
    for line in lines {
        if line.trim_end() == "Cross Reference Table" {
            break;
        }
        let depth = line.len() - line.trim_start_matches(' ').len();
        let (name, outer, rest) = if depth < 2 {
            let (name, rest) = word(line);
            if rest.trim().is_empty() {
                waiting = (!name.is_empty() && !name.starts_with('*') && !name.contains('(')).then_some((name, depth == 0));
                continue;
            }
            waiting = None;
            (name, depth == 0, rest)
        } else {
            match waiting.take() {
                Some((name, outer)) => (name, outer, line),
                None => continue,
            }
        };
        let Some((address, size, rest)) = place(rest) else { continue };
        if outer {
            let load = rest.strip_prefix("load address ").and_then(|r| hex(word(r).0));
            b.section(name, address, load, size);
        } else if !name.starts_with('*') {
            b.piece(name, address, size, rest);
        }
    }
    b
}

/// Four numbers, and then the depth says what it is: a section, a piece of one, or a symbol.
fn lld(lines: std::str::Lines) -> Builder {
    let mut b = start(Linker::Lld, Vec::new());
    for line in lines {
        let mut rest = line;
        let mut numbers = [0u64; 3];
        let mut good = true;
        for n in &mut numbers {
            let (w, r) = word(rest);
            rest = r;
            match u64::from_str_radix(w, 16) {
                Ok(v) => *n = v,
                Err(_) => good = false,
            }
        }
        // The fourth is how it is aligned.
        rest = word(rest).1;
        let rest = rest.strip_prefix(' ').unwrap_or(rest);
        let name = rest.trim();
        if !good || name.is_empty() {
            continue;
        }
        let [address, load, size] = numbers;
        match rest.len() - rest.trim_start_matches(' ').len() {
            // "stack_top = ..." is a line of the linker script.
            0 if !name.contains(char::is_whitespace) => b.section(name, address, Some(load), size),
            8 => {
                if let Some((file, inner)) = name.strip_suffix(')').and_then(|n| n.rsplit_once(":(")) {
                    b.piece(inner, address, size, file);
                }
            }
            _ => {}
        }
    }
    b
}

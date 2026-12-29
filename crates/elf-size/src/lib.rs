//! Where the memory of a firmware goes. It reads the program (ELF), the map that the linker wrote (GNU ld and LLVM lld)
//! and the stack files of the compiler (`.su`), and tells two builds apart. All sizes are in bytes.
//!
//! Every file is treated as somebody else's: there are limits, nothing is run, and a damaged file is an error or a note
//! in plain words.
//!
//! The README beside it says how the numbers were checked and what is not here.

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

mod compare;
mod elf;
mod map;
mod memory;
mod stack;

pub use compare::{Change, Difference, FileChange, compare, compare_files, compare_stacks, plain_name};
pub use elf::{Binding, Class, Elf, Form, Section, Segment, Symbol, What};
pub use map::{Linker, Map, OutSection, Piece};
pub use memory::{Berkeley, FileUse, Files, Region, RegionUse, UNFIT, Use, berkeley, by_file, files_of_map, region_use, total};
pub use stack::{Frame, Growth, Stacks};

use std::io::Read;
use std::path::Path;

/// Programs larger than this are refused, in bytes.
pub const MAX_ELF: u64 = 512 << 20;
/// Maps larger than this are refused, in bytes.
pub const MAX_MAP: u64 = 256 << 20;

/// All of a file, or why not. Never more than the limit, whatever the file says of itself.
fn bytes_of(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let say = |e: std::io::Error| format!("{} does not open: {e}", path.display());
    // Looked at before it is opened: opening a pipe would wait for ever.
    if !std::fs::metadata(path).map_err(say)?.is_file() {
        return Err(format!("{} is not a file.", path.display()));
    }
    let mut all = Vec::new();
    std::fs::File::open(path).map_err(say)?.take(limit + 1).read_to_end(&mut all).map_err(say)?;
    if all.len() as u64 > limit {
        return Err(format!("{} is larger than {} MiB, the most that is read.", path.display(), limit >> 20));
    }
    Ok(all)
}

/// How many addresses lie under any of the ranges (from, size). Two that lie over each other count once.
fn covered(mut ranges: Vec<(u64, u64)>) -> u64 {
    ranges.sort_unstable();
    let (mut sum, mut until) = (0u64, 0u64);
    for (from, size) in ranges {
        let end = from.saturating_add(size);
        sum = sum.saturating_add(end.saturating_sub(from.max(until)));
        until = until.max(end);
    }
    sum
}

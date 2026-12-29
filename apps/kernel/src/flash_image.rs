//! `kernel-cli flash-image IMAGE --server HOST:PORT [--base ADDRESS] [--yes]` (row 35): writes an image that is already built
//! into the flash of a chip, through the GDB server of the probe that you name, and reads it back. Nothing is built.
//!
//! The image is an ELF (its sections, at the addresses that they are loaded to), an Intel HEX or S-record file whose checksums
//! hold, or a binary with `--base`. The server says which memory is flash and how large its sectors are
//! (`qXfer:memory-map:read`); an image that does not lie in it whole is refused before anything is erased. Without `--yes` only
//! the plan is shown and nothing is changed. With it the sectors under the image are erased and written (`vFlashErase`,
//! `vFlashWrite`, `vFlashDone`). It passes only when the chip gives back every byte of the image.

use std::time::Duration;

use object::read::elf::{ElfFile32, ProgramHeader};
use object::{Endianness, Object, ObjectSection, SectionFlags};

use crate::field::{self, Line, Out, answer, verdict};
use crate::rsp::Server;

pub const USAGE: &str = "kernel-cli flash-image IMAGE --server HOST:PORT [--base ADDRESS] [--yes] [--json]\n\n  IMAGE     an ELF, Intel HEX or S-record file, or a binary\n  --server  the GDB server of the probe that is to write it (OpenOCD, J-Link, pyOCD, ST-LINK)\n  --base    where a binary goes, such as 0x08000000\n  --yes     erase and write; without it the plan is shown and nothing is changed\n\nExit 0 written and read back the same, 3 it is not in the chip as it should be, 5 nothing was written, 2 bad input.";

/// The bytes of one `vFlashWrite`. Escaped they are at most twice as many.
const PART: usize = 512;
/// Erasing a large chip takes many seconds.
const PATIENCE: Duration = Duration::from_secs(120);
const MOST: u64 = 64 * 1024 * 1024;

type Blocks = Vec<(u64, Vec<u8>)>;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// What an ELF loads, at the addresses that it is loaded to.
fn sections(bytes: &[u8], name: &str) -> Result<Blocks, String> {
    let f = ElfFile32::<Endianness>::parse(bytes).map_err(|e| format!("{name}: not an ELF file of a 32-bit chip ({e})"))?;
    let e = f.endian();
    let mut out: Blocks = vec![];
    for s in f.sections() {
        let alloc = matches!(s.flags(), SectionFlags::Elf { sh_flags, .. } if sh_flags.0 & object::elf::SHF_ALLOC.0 != 0);
        let Some((from, size)) = s.file_range().filter(|r| alloc && r.1 > 0) else { continue };
        let what = s.name().unwrap_or("a section").to_string();
        let at = f.elf_program_headers().iter().filter(|p| p.p_type(e) == object::elf::PT_LOAD).find_map(|p| {
            let (offset, held) = (u64::from(p.p_offset(e)), u64::from(p.p_filesz(e)));
            (from >= offset && from + size <= offset + held).then(|| u64::from(p.p_paddr(e)) + (from - offset))
        });
        let at = at.ok_or_else(|| format!("{name}: {what} is in no part of the file that is loaded"))?;
        let data = s.data().map_err(|x| format!("{name}: {what} cannot be read ({x})"))?;
        out.push((at, data.to_vec()));
    }
    if out.is_empty() {
        return Err(format!("{name}: no section is loaded to a chip"));
    }
    out.sort_by_key(|b| b.0);
    if let Some(w) = out.windows(2).find(|w| w[0].0 + w[0].1.len() as u64 > w[1].0) {
        return Err(format!("{name}: two sections are loaded to {:#010x}", w[1].0));
    }
    Ok(out)
}

/// A region of flash and the size of its sectors.
pub(crate) struct Flash {
    from: u64,
    to: u64,
    sector: u64,
}

fn number(t: &str) -> Option<u64> {
    let t = t.trim();
    t.strip_prefix("0x").map_or_else(|| t.parse().ok(), |h| u64::from_str_radix(h, 16).ok())
}

/// The flash that the server knows, by its memory map.
pub(crate) fn flash(s: &mut Server) -> Result<Vec<Flash>, String> {
    let mut text = String::new();
    loop {
        let t = s.ask(&format!("qXfer:memory-map:read::{:x},400", text.len()))?;
        let last = t.starts_with('l');
        let part = t.strip_prefix(['l', 'm']).ok_or("the GDB server does not say where the chip has flash")?;
        text += part;
        if last {
            break;
        }
        if part.is_empty() || text.len() > 1024 * 1024 {
            return Err("the GDB server's memory map has no end".into());
        }
    }
    // The document type in front of it is not read.
    let from = text.find("<memory-map").ok_or("the GDB server's memory map is not one")?;
    let doc = roxmltree::Document::parse(&text[from..]).map_err(|e| format!("the GDB server's memory map cannot be read: {e}"))?;
    let mut out = vec![];
    for m in doc.descendants().filter(|n| n.has_tag_name("memory") && n.attribute("type") == Some("flash")) {
        let value = |k: &str| m.attribute(k).and_then(number);
        let sector = m.children().find(|p| p.attribute("name") == Some("blocksize")).and_then(|p| p.text()).and_then(number);
        let region = value("start").zip(value("length")).zip(sector).and_then(|((from, length), sector)| Some(Flash { from, to: from.checked_add(length)?, sector }));
        out.push(region.filter(|f| f.sector > 0 && f.to > f.from && f.to <= 1 << 32).ok_or("the GDB server's memory map has a flash without its size or its sectors")?);
    }
    out.sort_by_key(|f| f.from);
    if out.windows(2).any(|w| w[0].to > w[1].from) {
        return Err("the GDB server's memory map has two flash regions at one place".into());
    }
    if out.is_empty() { Err("the GDB server knows no flash of this chip".into()) } else { Ok(out) }
}

/// The sectors under the image, joined where they touch: from, to. Never over two regions, which GDB does not do either.
fn sectors(image: &Blocks, flash: &[Flash]) -> Result<Vec<(u64, u64)>, String> {
    let mut out: Vec<(u64, u64)> = vec![];
    for (at, data) in image {
        let (mut from, end) = (*at, at + data.len() as u64);
        while from < end {
            let f = flash.iter().find(|f| (f.from..f.to).contains(&from)).ok_or_else(|| format!("the image has bytes for {from:#010x}, where the chip has no flash that the server knows"))?;
            let to = end.min(f.to);
            let first = f.from + (from - f.from) / f.sector * f.sector;
            let last = (f.from + (to - f.from).div_ceil(f.sector) * f.sector).min(f.to);
            match out.last_mut() {
                Some(o) if first < o.1 || first == o.1 && first != f.from => o.1 = o.1.max(last),
                _ => out.push((first, last)),
            }
            from = to;
        }
    }
    Ok(out)
}

fn ok(s: &mut Server, packet: &[u8], what: &str) -> Result<(), String> {
    match s.ask_bytes(packet)?.as_str() {
        "OK" => Ok(()),
        "" => Err(format!("the GDB server does not know how to {what}")),
        t => Err(format!("the GDB server did not {what} ({})", crate::semihost::shown(t.as_bytes()))),
    }
}

fn write(s: &mut Server, image: &Blocks, sectors: &[(u64, u64)]) -> Result<(), String> {
    for (from, to) in sectors {
        ok(s, format!("vFlashErase:{from:x},{:x}", to - from).as_bytes(), &format!("erase {from:#010x} to {to:#010x}"))?;
    }
    for (at, data) in image {
        for (i, part) in data.chunks(PART).enumerate() {
            let here = at + (i * PART) as u64;
            let mut p = format!("vFlashWrite:{here:x}:").into_bytes();
            for b in part {
                match b {
                    b'}' | b'#' | b'$' | b'*' => p.extend([b'}', b ^ 0x20]),
                    _ => p.push(*b),
                }
            }
            ok(s, &p, &format!("write {} bytes at {here:#010x}", part.len()))?;
        }
    }
    ok(s, b"vFlashDone", "end the writing")
}

/// Whether an address lies in the flash.
pub(crate) fn holds(flash: &[Flash], at: u32) -> bool {
    flash.iter().any(|f| (f.from..f.to).contains(&u64::from(at)))
}

/// Changes halfwords in the flash: each sector with one of them is read, erased, written with the change and read back. Gives
/// how many sectors that were.
pub(crate) fn patch(s: &mut Server, flash: &[Flash], changes: &[(u32, [u8; 2])]) -> Result<usize, String> {
    let mut image: Blocks = changes.iter().map(|(at, new)| (u64::from(*at), new.to_vec())).collect();
    image.sort();
    let mut whole: Blocks = vec![];
    for (at, new) in image {
        let f = flash.iter().find(|f| (f.from..f.to).contains(&at)).ok_or_else(|| format!("{at:#010x} is not in the flash"))?;
        let from = f.from + (at - f.from) / f.sector * f.sector;
        if whole.last().is_none_or(|w| w.0 != from) {
            let size = f.sector.min(f.to - from);
            whole.push((from, s.all(from as u32, size as usize)?));
        }
        if let Some(w) = whole.last_mut() {
            let i = (at - from) as usize;
            w.1.get_mut(i..i + 2).ok_or("a halfword lies over the edge of a sector")?.copy_from_slice(&new);
        }
    }
    let sectors: Vec<(u64, u64)> = whole.iter().map(|w| (w.0, w.0 + w.1.len() as u64)).collect();
    s.patience(PATIENCE)?;
    write(s, &whole, &sectors)?;
    for (at, data) in &whole {
        if s.all(*at as u32, data.len())? != *data {
            return Err(format!("the sector at {at:#010x} does not read back as it was written"));
        }
    }
    s.patience(Duration::from_secs(5))?;
    Ok(whole.len())
}

/// Writes an ELF, HEX or S-record file into the flash and reads it back, for a command that has the person's yes already.
pub(crate) fn download(s: &mut Server, path: &str) -> Result<u64, String> {
    let name = field::name_of(path);
    let bytes = std::fs::read(path).map_err(|e| format!("{path} cannot be read: {e}"))?;
    let image = if bytes.starts_with(b"\x7fELF") { sections(&bytes, &name)? } else { crate::hexview::image(&bytes, None).map_err(|e| format!("{name}: {e}"))? };
    let total: u64 = image.iter().map(|b| b.1.len() as u64).sum();
    if total > MOST {
        return Err(format!("{name} has more than 64 MiB for the chip"));
    }
    let flash = flash(s)?;
    let sectors = sectors(&image, &flash)?;
    s.patience(PATIENCE)?;
    write(s, &image, &sectors)?;
    let line = held(s, &image, total);
    match line.v.answer {
        quarter_report::Answer::Held => Ok(total),
        _ => Err(format!("{name} is not in the chip as it should be: {} {}", line.v.found, line.note)),
    }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["server", "base"], &["yes", "json"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let at = o.need("server", USAGE)?;
    let name = field::name_of(path);
    let size = std::fs::metadata(path).map_err(|e| format!("{path} cannot be read: {e}"))?.len();
    if size > 4 * MOST {
        return Err(format!("{name} is larger than 256 MiB"));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{path} cannot be read: {e}"))?;
    let image = if bytes.starts_with(b"\x7fELF") {
        if o.one("base")?.is_some() {
            return Err("--base is for a binary: an ELF has its own addresses".into());
        }
        sections(&bytes, &name)?
    } else {
        crate::hexview::image(&bytes, o.one("base")?).map_err(|e| format!("{name}: {e}"))?
    };
    let total: u64 = image.iter().map(|b| b.1.len() as u64).sum();
    if total > MOST {
        return Err(format!("{name} has more than 64 MiB for the chip"));
    }
    let mut s = Server::connect(at)?;
    let flash = flash(&mut s)?;
    let sectors = sectors(&image, &flash)?;
    let erased: u64 = sectors.iter().map(|x| x.1 - x.0).sum();
    let list = |v: &mut dyn Iterator<Item = (u64, u64)>| v.map(|(a, b)| format!("{a:#010x} to {:#010x}", b - 1)).collect::<Vec<_>>().join(", ");
    let mut facts = vec![
        ("Server".to_string(), at.to_string()),
        ("The image".to_string(), format!("{total} bytes, {}", list(&mut image.iter().map(|b| (b.0, b.0 + b.1.len() as u64))))),
        ("Sectors to erase".to_string(), format!("{erased} bytes, {}", list(&mut sectors.iter().copied()))),
    ];
    let mut lines = vec![];
    if !o.flag("yes") {
        lines.push(Line::open("Written", "nothing was changed: add --yes to erase these sectors and write the image"));
    } else {
        s.patience(PATIENCE)?;
        match write(&mut s, &image, &sectors) {
            Err(e) => lines.push(Line::new(verdict("Written", None, e, None, None, "", answer(false)), "the flash can be erased or half written: do not rely on what is in it")),
            Ok(()) => {
                facts.push(("Written".to_string(), format!("{total} bytes")));
                lines.push(held(&mut s, &image, total));
            }
        }
    }
    let notes = vec![
        "What else was in the erased sectors is gone. The chip is not reset: kernel-cli reset-halt or its reset button starts the new program.".to_string(),
        "No real probe or chip was tried with this command yet, only a stand-in.".to_string(),
    ];
    let out = Out { title: format!("Flash {name}"), head: vec![], facts, lines, notes, differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

/// Whether the chip gives back the image.
fn held(s: &mut Server, image: &Blocks, total: u64) -> Line {
    let what = "The chip has every byte of the image";
    for (at, data) in image {
        // The image is at most 32 bits of addresses: it lies in the flash.
        match s.all(*at as u32, data.len()) {
            Err(e) => return Line::open(what, format!("it was written and could not be read back: {e}")),
            Ok(b) => {
                if let Some(i) = b.iter().zip(data).position(|(a, b)| a != b) {
                    return Line::new(verdict(what, None, format!("{:#010x} has {:#04x} and should have {:#04x}", at + i as u64, b[i], data[i]), None, None, "", answer(false)), "");
                }
            }
        }
    }
    Line::new(verdict(what, None, format!("{total} bytes read back"), None, None, "", answer(true)), "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sectors_are_joined_inside_of_one_region_only() {
        let flash = [Flash { from: 0, to: 0x400, sector: 0x100 }, Flash { from: 0x400, to: 0x1400, sector: 0x400 }];
        // From the small sectors into the large ones, and two blocks in sectors that touch.
        let image: Blocks = vec![(0x3f0, vec![0; 32]), (0x900, vec![0; 4])];
        assert_eq!(sectors(&image, &flash), Ok(vec![(0x300, 0x400), (0x400, 0xc00)]));
        assert!(sectors(&vec![(0x13ff, vec![0; 2])], &flash).is_err());
    }
}

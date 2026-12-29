//! Core dumps of ESP-IDF, as they lie in the `coredump` partition of the flash, or as text between CORE DUMP START and END on
//! the serial port (`components/espcoredump`). A header (length, version with the number of the chip, and more in some
//! versions) stands before a core file in ELF, and a CRC-32 or SHA-256 of all of it behind. The core file has a note
//! CORE for each task with its registers, one that says which task crashed, and the start of the SHA-256 of the app's ELF.
//!
//! Read: the ELF format, versions 1.0 to 1.4, of Xtensa and RISC-V chips. The older format that is no ELF is refused. Tried
//! with dumps of real chips from Espressif's own tests (`apps/kernel-cli/tests/data/esp-coredump`).

use sha2::{Digest, Sha256};

use crate::sign_image::base64;

pub(crate) struct Dump {
    pub pc: u32,
    /// What the chip said about the panic, or the cause that it wrote down.
    pub why: String,
    /// The start of the SHA-256 of the ELF that ran, as the chip has it.
    pub elf_sha: String,
}

/// The chips by the number in the version, in the order of ESP-IDF's `esp_chip_info.h`.
const CHIPS: [u32; 13] = [0, 2, 5, 9, 12, 13, 16, 18, 20, 23, 25, 28, 32];
const XTENSA: u16 = 0x5e;
const RISCV: u16 = 243;

fn word(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn half(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

/// Whether the bytes begin as a dump does.
pub(crate) fn begins(b: &[u8]) -> bool {
    let (Some(size), Some(version)) = (word(b, 0), word(b, 4)) else { return false };
    matches!(version & 0xffff, 0x0001..=0x0003 | 0x0100..=0x0104) && CHIPS.contains(&(version >> 16)) && (64..=64 << 20).contains(&size)
}

/// A cause of the Xtensa (EXCCAUSE), by the names that ESP-IDF prints. From 64 on ESP-IDF has reasons of its own.
fn cause(n: u32) -> String {
    let name = match n {
        0 => "IllegalInstruction",
        2 => "InstructionFetchError",
        3 => "LoadStoreError",
        6 => "IntegerDivideByZero",
        9 => "LoadStoreAlignment",
        20 => "InstrFetchProhibited",
        28 => "LoadProhibited",
        29 => "StoreProhibited",
        _ => return format!("cause {n}"),
    };
    name.to_string()
}

pub(crate) fn read(b: &[u8]) -> Result<Dump, String> {
    let cut = || "the ESP-IDF core dump is cut: it is shorter than it says".to_string();
    let (size, version) = (word(b, 0).ok_or_else(cut)? as usize, word(b, 4).ok_or_else(cut)? & 0xffff);
    let (head, crc) = match version {
        0x0100 => (20, true),
        0x0101 => (20, false),
        0x0102 => (24, true),
        0x0103 => (24, false),
        0x0104 => (12, false),
        _ => return Err("the core dump of ESP-IDF is in its older format, which is no ELF and is not read".into()),
    };
    let all = b.get(..size).ok_or_else(cut)?;
    let (body, sum) = all.split_at(size.checked_sub(if crc { 4 } else { 32 }).ok_or_else(cut)?);
    let right = if crc {
        let mut c = flate2::Crc::new();
        c.update(body);
        c.sum().to_le_bytes() == *sum
    } else {
        Sha256::digest(body).as_slice() == sum
    };
    if !right {
        return Err("the bytes of the ESP-IDF core dump do not have the sum at its end: it is cut or damaged".into());
    }
    core(body.get(head..).ok_or_else(cut)?).ok_or_else(|| "the core file in the ESP-IDF core dump is not one that is known, or does not say which task crashed".to_string())
}

/// The core file: the registers of the task that crashed, and what is said about it.
fn core(e: &[u8]) -> Option<Dump> {
    let machine = half(e, 18)?;
    if !e.starts_with(b"\x7fELF\x01\x01") || !matches!(machine, XTENSA | RISCV) {
        return None;
    }
    let (table, each, many) = (word(e, 28)? as usize, usize::from(half(e, 42)?), usize::from(half(e, 44)?));
    // Each task by its number, with its pc.
    let mut tasks: Vec<(u32, u32)> = vec![];
    let (mut extra, mut said, mut sha): (Option<&[u8]>, Option<String>, Option<String>) = (None, None, None);
    for i in 0..many {
        let at = table.checked_add(i * each)?;
        if word(e, at)? != 4 {
            continue;
        }
        let from = word(e, at + 4)? as usize;
        let mut notes = e.get(from..from.checked_add(word(e, at + 16)? as usize)?)?;
        while notes.len() >= 12 {
            let (name, size, kind) = (word(notes, 0)? as usize, word(notes, 4)? as usize, word(notes, 8)?);
            let data = 12usize.checked_add(name.checked_next_multiple_of(4)?)?;
            let desc = notes.get(data..data.checked_add(size)?)?;
            // Older versions count the zeros behind the name to it.
            let name = String::from_utf8_lossy(notes.get(12..12 + name)?).trim_end_matches('\0').to_string();
            match (name.as_str(), kind) {
                // On both kinds of processor the number of the task is at 24, and the registers begin with pc at 72.
                ("CORE", 1) => tasks.push((word(desc, 24)?, word(desc, 72)?)),
                ("ESP_EXTRA_INFO", 677) => extra = Some(desc),
                ("ESP_CORE_DUMP_INFO", 8266) => sha = Some(String::from_utf8_lossy(desc.get(4..)?).trim_end_matches('\0').to_lowercase()),
                ("ESP_PANIC_DETAILS", 679) => said = Some(String::from_utf8_lossy(desc).trim_end_matches('\0').trim().to_string()),
                _ => {}
            }
            notes = notes.get(data.checked_add(size.checked_next_multiple_of(4)?)?..).unwrap_or_default();
        }
    }
    let extra = extra?;
    let crashed = word(extra, 0)?;
    let pc = tasks.iter().find(|t| t.0 == crashed)?.1;
    let why = match said.filter(|s| !s.is_empty()) {
        Some(s) => s.split_whitespace().collect::<Vec<_>>().join(" "),
        // Behind the task stands the number of the register EXCCAUSE (232), and its value.
        None if machine == XTENSA && word(extra, 4) == Some(232) => cause(word(extra, 8)?),
        None => "no cause in it".into(),
    };
    let elf_sha = sha.filter(|s| s.len() >= 8 && s.bytes().all(|b| b.is_ascii_hexdigit()))?;
    Some(Dump { pc, why, elf_sha })
}

/// The dump in lines of base64, each packed by itself. A line may have the time of the log before it.
fn unpacked(lines: &[&str]) -> Option<Vec<u8>> {
    let mut out = vec![];
    for l in lines {
        if let Some(w) = l.split_whitespace().last() {
            out.extend(base64(w)?);
        }
    }
    Some(out)
}

/// Every dump in a text: between its START and its END, or a file that is nothing but one.
pub(crate) fn in_text(text: &str) -> Vec<Result<Dump, String>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = vec![];
    let mut rest = &lines[..];
    while let Some(start) = rest.iter().position(|l| l.contains("CORE DUMP START")) {
        rest = &rest[start + 1..];
        let end = rest.iter().position(|l| l.contains("CORE DUMP END") || l.contains("CORE DUMP START"));
        out.push(match end.filter(|e| rest[*e].contains("CORE DUMP END")) {
            None => Err("a core dump of ESP-IDF has no CORE DUMP END: the log was cut".into()),
            Some(e) => unpacked(&rest[..e]).ok_or_else(|| "a line of the ESP-IDF core dump is not base64: something else was printed into it".to_string()).and_then(|b| read(&b)),
        });
        rest = &rest[end.unwrap_or(rest.len())..];
    }
    if out.is_empty() && lines.iter().all(|l| l.split_whitespace().count() <= 1) {
        out.extend(unpacked(&lines).filter(|b| begins(b)).map(|b| read(&b)));
    }
    out
}

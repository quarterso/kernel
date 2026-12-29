//! `kernel-cli crash-blobs`: what came back from the field, read in one go. A file may be a core dump of Zephyr (Cortex-M or
//! RISC-V) or of ESP-IDF (`crash::espdump`) as bytes, a flash partition with one read out as it is (its own header and sum are
//! checked), a log with such dumps, or a log with the fault handler's `KFAULT1` lines. The crashes are grouped by the function
//! they happened in. A dump of ESP-IDF says which ELF ran: with another one it is not named.

use std::collections::BTreeMap;
use std::path::Path;

use crate::crash::bits::{Status, set};
use crate::crash::coredump::{as_log, is_riscv, partition, riscv_pc, zephyr, zephyr_bytes};
use crate::crash::espdump;
use crate::crash::read::Reg;
use crate::elf_names::Names;
use crate::field;

pub const USAGE: &str = "kernel-cli crash-blobs FILE-OR-FOLDER ... [--elf ELF]\n\nExit 0 every file read, 5 a file or a dump was not read, 2 bad input.\nWith --elf the functions are named; that this ELF is the one that ran is taken on your word, but for dumps of ESP-IDF, which say it.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

struct Seen {
    pc: Option<u32>,
    why: String,
    /// The start of the SHA-256 of the ELF that ran, when the dump says it.
    elf_sha: Option<String>,
}

fn esp(d: espdump::Dump) -> Seen {
    Seen { pc: Some(d.pc), why: format!("ESP-IDF, {}", d.why), elf_sha: Some(d.elf_sha) }
}

fn zephyr_dump(text: &str) -> Result<Seen, String> {
    let b = zephyr_bytes(text)?;
    let pc = if is_riscv(&b) {
        Some(riscv_pc(&b)?)
    } else {
        let c = zephyr(text)?;
        if let Some(w) = c.careful.iter().find(|w| w.contains("cut") || w.contains("short")) {
            return Err(w.clone());
        }
        c.get(Reg::Pc)
    };
    let reason = b.get(8..12).map_or(u32::MAX, |x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]));
    let why = match reason {
        0 => "CPU exception",
        1 => "spurious interrupt",
        2 => "stack check failed",
        3 => "kernel oops",
        4 => "kernel panic",
        _ => "other reason",
    };
    Ok(Seen { pc, why: format!("Zephyr, {why}"), elf_sha: None })
}

/// Every dump in one file; what could not be read is an error of its own.
fn read(bytes: &[u8]) -> Vec<Result<Seen, String>> {
    let raw = |b: &[u8]| zephyr_dump(&as_log(b));
    if bytes.starts_with(b"ZE") {
        return vec![raw(bytes)];
    }
    // The flash partition backend puts a header of its own before the dump. A text that begins with these letters is a log.
    if bytes.starts_with(b"CD") && bytes.contains(&0) {
        return vec![partition(bytes).and_then(raw)];
    }
    if espdump::begins(bytes) {
        return vec![espdump::read(bytes).map(esp)];
    }
    let text = String::from_utf8_lossy(bytes);
    let mut out: Vec<Result<Seen, String>> = espdump::in_text(&text).into_iter().map(|d| d.map(esp)).collect();
    let starts: Vec<usize> = text.match_indices("#CD:BEGIN#").map(|m| m.0).collect();
    for (i, &from) in starts.iter().enumerate() {
        out.push(zephyr_dump(&text[from..starts.get(i + 1).copied().unwrap_or(text.len())]));
    }
    // A `#CD:` line outside a BEGIN and its END is of a dump whose start is gone: a log that began in the middle of it.
    let (mut inside, mut orphan) = (false, false);
    for line in text.lines().filter(|l| l.contains("#CD:")) {
        if line.contains("#CD:BEGIN#") {
            (inside, orphan) = (true, false);
        } else if !inside && !orphan {
            orphan = true;
            out.push(Err("a core dump whose beginning is cut off: #CD: lines stand outside BEGIN and END".into()));
        }
        if line.contains("#CD:END#") {
            (inside, orphan) = (false, false);
        }
    }
    for line in text.split_inclusive('\n').filter(|l| l.contains("KFAULT1")) {
        out.push(match crate::fault_handler::record(line) {
            Some(w) => {
                let bits: Vec<&str> = set(Status::Cfsr, w[11], None).0.iter().map(|b| b.name).filter(|n| !n.ends_with("VALID")).collect();
                Ok(Seen { pc: (w[15] & 1 == 0).then_some(w[7]), why: format!("fault record, {}", if bits.is_empty() { "no CFSR bit".to_string() } else { bits.join(" ") }), elf_sha: None })
            }
            None => Err("a KFAULT1 record is cut or damaged".into()),
        });
    }
    out
}

fn files(at: &Path, depth: u8, out: &mut Vec<std::path::PathBuf>, lost: &mut Vec<String>) {
    match std::fs::symlink_metadata(at) {
        Ok(m) if m.is_file() => out.push(at.to_path_buf()),
        Ok(m) if m.is_dir() && depth < 8 => match std::fs::read_dir(at).and_then(|d| d.map(|e| e.map(|e| e.path())).collect::<std::io::Result<Vec<_>>>()) {
            Ok(mut all) => {
                all.sort();
                for p in all {
                    files(&p, depth + 1, out, lost);
                }
            }
            Err(e) => lost.push(format!("{}: the folder was not read ({e})", at.display())),
        },
        _ => lost.push(format!("{}: not read (missing, a link, or too deep)", at.display())),
    }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["elf"], &[], USAGE)?;
    if o.pos.is_empty() {
        return Err(USAGE.into());
    }
    let names = o.one("elf")?.map(Names::read).transpose()?;
    let ours = o.one("elf")?.map(|p| std::fs::read(p).map(|b| quarter_report::sha256(&b)).map_err(|e| format!("{p}: {e}"))).transpose()?;
    let (mut list, mut lost) = (vec![], vec![]);
    for p in &o.pos {
        files(Path::new(p), 0, &mut list, &mut lost);
    }
    let mut groups: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    let mut crashes = 0;
    for f in &list {
        let shown = crate::place::shown(f);
        let found = match std::fs::metadata(f) {
            Ok(m) if m.len() <= 64 << 20 => std::fs::read(f).map_err(|e| e.to_string()),
            _ => Err("larger than 64 MiB or unreadable".into()),
        };
        let found = match found {
            Ok(b) => read(&b),
            Err(e) => vec![Err(e)],
        };
        if found.is_empty() {
            lost.push(format!("{shown}: no core dump and no fault record in it"));
        }
        for one in found {
            match one {
                Ok(Seen { elf_sha: Some(sha), .. }) if ours.as_ref().is_some_and(|o| !o.starts_with(&sha)) => lost.push(format!("{shown}: it is of another build than this ELF: the SHA-256 of its own begins with {sha}")),
                Ok(s) => {
                    crashes += 1;
                    let at = match (s.pc, &names) {
                        (None, _) => "(no registers)".to_string(),
                        (Some(a), Some(n)) => n.find(u64::from(a & !1)).map_or(format!("0x{a:08x} (in no function of this ELF)"), |(f, _)| f.to_string()),
                        (Some(a), None) => format!("0x{a:08x}"),
                    };
                    groups.entry((at, s.why)).or_default().push(shown.clone());
                }
                Err(e) => lost.push(format!("{shown}: {e}")),
            }
        }
    }
    let mut rows: Vec<_> = groups.into_iter().collect();
    rows.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    let mut t = format!("{crashes} crash(es) in {} file(s), {} group(s)\n", list.len(), rows.len());
    for ((at, why), in_files) in &rows {
        t += &format!("  {} x  {at}  ({why})\n       first in {}\n", in_files.len(), in_files[0]);
    }
    for l in lost.iter().take(20) {
        t += &format!("Not checked: {l}\n");
    }
    if lost.len() > 20 {
        t += &format!("Not checked: and {} more\n", lost.len() - 20);
    }
    Ok((t, if lost.is_empty() && crashes > 0 { 0 } else { 5 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A log that begins inside a dump, then holds one with its BEGIN: one lost dump is told, and only one.
    #[test]
    fn a_dump_with_its_start_cut_off_is_told() {
        let lost = |log: &str| read(log.as_bytes()).iter().filter(|r| matches!(r, Err(e) if e.contains("beginning is cut off"))).count();
        assert_eq!(lost("#CD:5a45\n#CD:0102\n#CD:END#\n#CD:BEGIN#\n#CD:5a45\n#CD:END#\n"), 1);
        assert_eq!(read(b"#CD:5a45\n#CD:END#\n").len(), 1);
        assert_eq!(lost("uart: #CD:BEGIN#\n#CD:5a45\n#CD:END#\n"), 0);
    }
}

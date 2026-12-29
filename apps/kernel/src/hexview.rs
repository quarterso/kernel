//! View a binary, an Intel HEX or an S-record file: `kernel-cli hexview FILE [--base 0x08000000] [--find "DE AD BE EF"] [--find-text TEXT] [--dump 0x08000000 --length 64]`.
//!
//! The format is read from the file (a first character `:` is Intel HEX, `S` and a digit is S-record, anything else a binary) or named with
//! `--format bin|ihex|srec`. A binary has no addresses: it is placed at `--base` (default 0, and then the addresses shown are offsets
//! in the file). `--base` is refused for the other two.
//!
//! What it says of an Intel HEX or S-record file, each one a line that passes or fails:
//! - Checksums: each record is summed as its format says (HEX: all bytes including the check byte add up to 0 modulo 256;
//!   S-record: the check byte is the complement of the sum of the count, address and data bytes). A bad one is told with its line
//!   and the byte that it should have been. The data of such a record is still shown, and is not to be trusted.
//! - Records well formed: a line that does not start with `:` (or `S`), digits that are not hex in pairs, a length that says
//!   another size than the record has, a record type that is not known, an address record of the wrong size.
//! - The end record (HEX: type 01; S-record: S7, S8 or S9): a file without it may be cut off; records after it are told.
//! - The data does not overlap: two records that write the same address (the one that starts at the lower address stands, or the first in the file when both start at the same one).
//! - Data in the file: a file with no data is a failure.
//! - A count record (S5, S6) that does not match the number of data records before it.
//!
//! Then the address range (first to last byte, with the bytes that are there), the blocks, the gaps between them (told, and not
//! a failure: a firmware has gaps), the start address and the header text of an S-record file. A binary has no checksums, so that line is
//! Not checked. `--find` takes bytes as hex ("DE AD BE EF", "0xDE,0xAD", "DEADBEEF") and `--find-text` plain text; each match is
//! told with its address (the first 20), and exit is 1 when something is found and nothing failed. A match never reaches over a gap.
//! `--dump ADDR --length N` writes N bytes (at most 4096) from ADDR, 16 to a row, with ".." where the file has no byte.
//! The address in HEX is 32 bits at most, as the format has it.
//!
//! Exit 0 all pass (and nothing found), 1 something was found, 3 one failed, 5 one not checked, 2 bad input.

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli hexview FILE [--format bin|ihex|srec] [--base ADDR] [--find \"DE AD BE EF\"] [--find-text TEXT] [--dump ADDR --length N] [--json]\n\n  FILE         a binary, an Intel HEX file or an S-record file\n  --base       where a binary starts (without it, addresses are offsets from 0)\n  --find       bytes to look for, in hex\n  --find-text  text to look for\n  --dump       from this address; with --length bytes (at most 4096)\n\nExit 0 all pass, 1 found, 3 a check failed, 5 not checked (a binary has no checksums), 2 bad input.";

const MAX_FILE: u64 = 256 * 1024 * 1024;

struct Rec {
    addr: u64,
    data: Vec<u8>,
    line: usize,
}

#[derive(Default)]
struct Parsed {
    recs: Vec<Rec>,
    records: usize,
    bad_sum: Vec<(usize, String)>,
    malformed: Vec<(usize, String)>,
    ended: bool,
    after_end: Option<usize>,
    entry: Option<u64>,
    header: Option<String>,
    count_wrong: Option<(usize, String)>,
}

fn hex(v: u64) -> String {
    format!("0x{v:08x}")
}

fn bytes_of(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn sum(b: &[u8]) -> u8 {
    b.iter().fold(0u8, |a, x| a.wrapping_add(*x))
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, x| (a << 8) | u64::from(*x))
}

fn intel(text: &str) -> Parsed {
    let mut p = Parsed::default();
    let mut base = 0u64;
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let l = raw.trim();
        if l.is_empty() {
            continue;
        }
        let Some(rest) = l.strip_prefix(':') else {
            p.malformed.push((n, "the line does not start with :".into()));
            continue;
        };
        let Some(b) = bytes_of(rest) else {
            p.malformed.push((n, "the record is not hex digits in pairs".into()));
            continue;
        };
        if b.len() < 5 {
            p.malformed.push((n, "the record is too short".into()));
            continue;
        }
        p.records += 1;
        if p.ended {
            p.after_end.get_or_insert(n);
        }
        let len = usize::from(b[0]);
        if b.len() != len + 5 {
            p.malformed.push((n, format!("the length field says {len} data bytes and the record has {}", b.len() - 5)));
            continue;
        }
        if sum(&b) != 0 {
            let want = sum(&b[..b.len() - 1]).wrapping_neg();
            p.bad_sum.push((n, format!("the check byte should be {want:02X} and is {:02X}", b[b.len() - 1])));
        }
        let at = be(&b[1..3]);
        let data = &b[4..4 + len];
        match b[3] {
            0 => p.recs.push(Rec { addr: base + at, data: data.to_vec(), line: n }),
            1 => {
                if len != 0 {
                    p.malformed.push((n, "the end record has data".into()));
                }
                p.ended = true;
            }
            2 if len == 2 => base = be(data) << 4,
            3 if len == 4 => p.entry = Some((be(&data[..2]) << 4) + be(&data[2..])),
            4 if len == 2 => base = be(data) << 16,
            5 if len == 4 => p.entry = Some(be(data)),
            2 | 3 | 4 | 5 => p.malformed.push((n, format!("a record of type {:02X} has the wrong size ({len} bytes)", b[3]))),
            t => p.malformed.push((n, format!("the record type {t:02X} is not known"))),
        }
    }
    p
}

fn srec(text: &str) -> Parsed {
    let mut p = Parsed::default();
    let mut data_records = 0u64;
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let l = raw.trim();
        if l.is_empty() {
            continue;
        }
        let kind = l.as_bytes().get(1).copied().unwrap_or(0);
        if !l.starts_with('S') || !kind.is_ascii_digit() {
            p.malformed.push((n, "the line does not start with S and a digit".into()));
            continue;
        }
        let Some(b) = bytes_of(&l[2..]) else {
            p.malformed.push((n, "the record is not hex digits in pairs".into()));
            continue;
        };
        if b.len() < 4 {
            p.malformed.push((n, "the record is too short".into()));
            continue;
        }
        p.records += 1;
        if p.ended {
            p.after_end.get_or_insert(n);
        }
        let count = usize::from(b[0]);
        if b.len() != count + 1 {
            p.malformed.push((n, format!("the count says {count} bytes after it and the record has {}", b.len() - 1)));
            continue;
        }
        let last = b[b.len() - 1];
        let want = !sum(&b[..b.len() - 1]);
        if last != want {
            p.bad_sum.push((n, format!("the check byte should be {want:02X} and is {last:02X}")));
        }
        let alen = match kind {
            b'0' | b'1' | b'5' | b'9' => 2,
            b'2' | b'6' | b'8' => 3,
            b'3' | b'7' => 4,
            t => {
                p.malformed.push((n, format!("the record type S{} is not known", t as char)));
                continue;
            }
        };
        if b.len() < alen + 2 {
            p.malformed.push((n, "the record is too short for its address".into()));
            continue;
        }
        let addr = be(&b[1..1 + alen]);
        let data = &b[1 + alen..b.len() - 1];
        match kind {
            b'0' => p.header = Some(data.iter().map(|c| if c.is_ascii_graphic() || *c == b' ' { *c as char } else { '.' }).collect()),
            b'1' | b'2' | b'3' => {
                data_records += 1;
                p.recs.push(Rec { addr, data: data.to_vec(), line: n });
            }
            b'5' | b'6' => {
                if addr != data_records && p.count_wrong.is_none() {
                    p.count_wrong = Some((n, format!("the count record says {addr} and {data_records} data records came before it")));
                }
            }
            _ => {
                p.entry = Some(addr);
                p.ended = true;
            }
        }
    }
    p
}

/// Contiguous blocks, sorted; and the overlaps found while joining (address, bytes, line of the later record).
fn blocks(recs: &[Rec]) -> (Vec<(u64, Vec<u8>)>, Vec<(u64, u64, usize)>) {
    let mut order: Vec<&Rec> = recs.iter().filter(|r| !r.data.is_empty()).collect();
    order.sort_by_key(|r| r.addr);
    let (mut out, mut overlaps): (Vec<(u64, Vec<u8>)>, Vec<(u64, u64, usize)>) = (vec![], vec![]);
    for r in order {
        let mut merged = false;
        if let Some((s, d)) = out.last_mut() {
            let end = *s + d.len() as u64;
            if r.addr <= end {
                if r.addr < end {
                    overlaps.push((r.addr, (end - r.addr).min(r.data.len() as u64), r.line));
                }
                let skip = (end - r.addr) as usize;
                if skip < r.data.len() {
                    d.extend_from_slice(&r.data[skip..]);
                }
                merged = true;
            }
        }
        if !merged {
            out.push((r.addr, r.data.clone()));
        }
    }
    (out, overlaps)
}

/// The blocks of a file that is to go into a chip: an Intel HEX or S-record file without any fault, or a binary with its place.
pub(crate) fn image(bytes: &[u8], base: Option<&str>) -> Result<Vec<(u64, Vec<u8>)>, String> {
    let mut first = bytes.iter().copied().skip_while(|b| b.is_ascii_whitespace());
    let kind = (first.next(), first.next());
    let ihex = kind.0 == Some(b':');
    let text = std::str::from_utf8(bytes).ok().filter(|_| ihex || kind.0 == Some(b'S') && kind.1.is_some_and(|d| d.is_ascii_digit()));
    if let Some(base) = base {
        if text.is_some() {
            return Err("--base is for a binary: this file has its own addresses".into());
        }
        let at = address("--base", base)?;
        if bytes.is_empty() || at.checked_add(bytes.len() as u64).is_none_or(|end| end > 1 << 32) {
            return Err("it is empty, or does not fit behind --base".into());
        }
        return Ok(vec![(at, bytes.to_vec())]);
    }
    let text = text.ok_or("a binary does not say where it goes: give --base")?;
    let p = if ihex { intel(text) } else { srec(text) };
    if let Some((line, why)) = p.bad_sum.iter().chain(&p.malformed).chain(&p.count_wrong).next() {
        return Err(format!("line {line}: {why}"));
    }
    if !p.ended || p.after_end.is_some() {
        return Err("its end record is missing or is not the last one: the file may be cut".into());
    }
    let (out, overlaps) = blocks(&p.recs);
    if let Some((at, _, line)) = overlaps.first() {
        return Err(format!("line {line} writes {} once more", hex(*at)));
    }
    if out.is_empty() { Err("it has no data".into()) } else { Ok(out) }
}

fn byte_at(blocks: &[(u64, Vec<u8>)], a: u64) -> Option<u8> {
    let i = blocks.partition_point(|(s, _)| *s <= a);
    let (s, d) = blocks.get(i.checked_sub(1)?)?;
    d.get(usize::try_from(a - s).ok()?).copied()
}

fn address(name: &str, s: &str) -> Result<u64, String> {
    let t = s.trim();
    let v = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        if h.is_empty() || h.len() > 16 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("{name}: \"{s}\" is not an address"));
        }
        u64::from_str_radix(h, 16).map_err(|_| format!("{name}: \"{s}\" is not an address"))?
    } else {
        let v = field::fixed(t, 0).map_err(|e| format!("{name}: {e}"))?;
        u64::try_from(v).map_err(|_| format!("{name}: {s} is not an address"))?
    };
    Ok(v)
}

fn pattern(s: &str) -> Result<Vec<u8>, String> {
    let mut out = vec![];
    for tok in s.split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.is_empty()) {
        let t = tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")).unwrap_or(tok);
        out.extend(bytes_of(t).ok_or_else(|| format!("--find: \"{tok}\" is not bytes in hex: write pairs of digits such as DE AD BE EF"))?);
    }
    if out.is_empty() {
        return Err("--find: no bytes".into());
    }
    Ok(out)
}

fn find_all(blocks: &[(u64, Vec<u8>)], pat: &[u8]) -> Vec<u64> {
    let mut out = vec![];
    for (s, d) in blocks {
        let mut from = 0usize;
        while from + pat.len() <= d.len() {
            match memchr::memmem::find(&d[from..], pat) {
                Some(i) => {
                    out.push(s + (from + i) as u64);
                    from += i + 1;
                }
                None => break,
            }
        }
    }
    out
}

fn list(at: &[u64]) -> String {
    let shown: Vec<String> = at.iter().take(20).map(|a| hex(*a)).collect();
    format!("{} at {}{}", at.len(), shown.join(", "), if at.len() > 20 { format!(" and {} more", at.len() - 20) } else { String::new() })
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["format", "base", "find", "find-text", "dump", "length"], &["json"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let name = field::name_of(file);
    let meta = std::fs::metadata(file).map_err(|e| format!("{file} cannot be read: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{file} is not a file"));
    }
    if meta.len() > MAX_FILE {
        return Err(format!("{file} is larger than 256 MiB"));
    }
    let bytes = std::fs::read(file).map_err(|e| format!("{file} cannot be read: {e}"))?;
    if bytes.is_empty() {
        return Err(format!("{file} is empty"));
    }
    let first = bytes.iter().copied().find(|b| !b.is_ascii_whitespace());
    let second = bytes.iter().copied().skip_while(|b| b.is_ascii_whitespace()).nth(1);
    let kind = match o.one("format")? {
        Some("bin") => "bin",
        Some("ihex") => "ihex",
        Some("srec") => "srec",
        Some(other) => return Err(format!("--format {other}: write bin, ihex or srec")),
        None => match (first, second) {
            (Some(b':'), _) => "ihex",
            (Some(b'S'), Some(d)) if d.is_ascii_digit() => "srec",
            _ => "bin",
        },
    };
    let base = o.one("base")?.map(|b| address("--base", b)).transpose()?;
    if base.is_some() && kind != "bin" {
        return Err("--base is for a binary file: an Intel HEX or S-record file carries its own addresses".into());
    }
    let find = o.one("find")?.map(pattern).transpose()?;
    let find_text = match o.one("find-text")? {
        Some("") => return Err("--find-text is empty".into()),
        Some(t) => Some(t.as_bytes().to_vec()),
        None => None,
    };
    let dump = o.one("dump")?.map(|d| address("--dump", d)).transpose()?;
    let length = o.one("length")?.map(|l| -> Result<usize, String> {
        let v = field::fixed(l, 0).map_err(|e| format!("--length: {e}"))?;
        if !(1..=4096).contains(&v) {
            return Err(format!("--length: {l} is not between 1 and 4096"));
        }
        Ok(v as usize)
    }).transpose()?;
    if dump.is_some() != length.is_some() {
        return Err("--dump ADDR and --length N go together".into());
    }

    let parsed = match kind {
        "bin" => {
            let b = base.unwrap_or(0);
            if b.checked_add(bytes.len() as u64).is_none() {
                return Err("--base and the size of the file pass the largest 64-bit address".into());
            }
            Parsed { recs: vec![Rec { addr: b, data: bytes.clone(), line: 0 }], records: 1, ..Parsed::default() }
        }
        other => {
            let text = String::from_utf8(bytes.clone()).map_err(|_| format!("{file} is not text (not UTF-8), so it is not a hex file. Use --format bin for a binary"))?;
            if other == "ihex" { intel(&text) } else { srec(&text) }
        }
    };
    let (blocks, overlaps) = blocks(&parsed.recs);
    let total: u64 = blocks.iter().map(|(_, d)| d.len() as u64).sum();

    let mut lines = vec![];
    let mut facts = vec![];
    let format_name = match kind {
        "ihex" => "Intel HEX".to_string(),
        "srec" => "S-record".to_string(),
        _ => match base {
            Some(b) => format!("binary, placed at {}", hex(b)),
            None => "binary (the addresses are offsets from the start of the file)".to_string(),
        },
    };
    facts.push(("format".to_string(), format_name));
    let place = |l: &(usize, String)| format!("line {}: {}", l.0, l.1);
    if kind == "bin" {
        lines.push(Line::open("Checksums", "a raw binary has none"));
    } else {
        let n = parsed.records;
        let ok = parsed.bad_sum.is_empty();
        let found = if ok { format!("{n} records, all good") } else { format!("{} of {n} records are wrong, the first at {}", parsed.bad_sum.len(), place(&parsed.bad_sum[0])) };
        lines.push(Line::new(verdict("Checksums", Some(parsed.bad_sum.len() as f64), found, None, Some(0.0), "", answer(ok)), if ok { String::new() } else { "the data of such a record is shown, and is not to be trusted".to_string() }));
        let ok = parsed.malformed.is_empty();
        let found = if ok { "none".to_string() } else { format!("{} records, the first at {}", parsed.malformed.len(), place(&parsed.malformed[0])) };
        lines.push(Line::new(verdict("Records are well formed", Some(parsed.malformed.len() as f64), found, None, Some(0.0), "", answer(ok)), String::new()));
        let what = if kind == "ihex" { "End of file record" } else { "End record (S7, S8 or S9)" };
        let (ok, found, note) = match (parsed.ended, parsed.after_end) {
            (false, _) => (false, "missing".to_string(), "the file may be cut off".to_string()),
            (true, Some(l)) => (false, format!("records come after it, from line {l}"), String::new()),
            (true, None) => (true, "there, and last".to_string(), String::new()),
        };
        lines.push(Line::new(verdict(what, None, found, None, None, "", answer(ok)), note));
        let ok = overlaps.is_empty();
        let found = if ok { "none".to_string() } else { let first = overlaps[0]; format!("{} overlaps, the first of {} bytes at {} (line {})", overlaps.len(), first.1, hex(first.0), first.2) };
        lines.push(Line::new(verdict("Data does not overlap", Some(overlaps.len() as f64), found, None, Some(0.0), "", answer(ok)), if ok { String::new() } else { "the record that starts at the lower address stands".to_string() }));
        if let Some(c) = &parsed.count_wrong {
            lines.push(Line::new(verdict("Count record", None, format!("line {}: {}", c.0, c.1), None, None, "", answer(false)), String::new()));
        }
        lines.push(Line::new(verdict("Data in the file", Some(total as f64), format!("{total} bytes"), Some(1.0), None, "B", answer(total > 0)), String::new()));
    }
    facts.push(("records".to_string(), parsed.records.to_string()));
    match (blocks.first(), blocks.last()) {
        (Some(f), Some(l)) => {
            let end = l.0 + l.1.len() as u64;
            facts.push(("address range".to_string(), format!("{} to {} ({} bytes from the first to the last, {total} of them in the file)", hex(f.0), hex(end - 1), end - f.0)));
            facts.push(("blocks".to_string(), blocks.len().to_string()));
            let gaps: Vec<String> = blocks.windows(2).map(|w| (w[0].0 + w[0].1.len() as u64, w[1].0)).filter(|(a, b)| b > a).map(|(a, b)| format!("{} to {} ({} bytes)", hex(a), hex(b - 1), b - a)).collect();
            let shown: Vec<&str> = gaps.iter().take(10).map(String::as_str).collect();
            facts.push(("gaps".to_string(), if gaps.is_empty() { "none".to_string() } else { format!("{}: {}{}", gaps.len(), shown.join("; "), if gaps.len() > 10 { format!("; and {} more", gaps.len() - 10) } else { String::new() }) }));
        }
        _ => facts.push(("address range".to_string(), "no data".to_string())),
    }
    if let Some(e) = parsed.entry {
        facts.push(("start address".to_string(), hex(e)));
    }
    if let Some(h) = &parsed.header {
        facts.push(("header".to_string(), h.clone()));
    }
    let mut differs = false;
    if let Some(p) = &find {
        let at = find_all(&blocks, p);
        differs |= !at.is_empty();
        let label = p.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ");
        facts.push((format!("found {label}"), if at.is_empty() { "none".to_string() } else { list(&at) }));
    }
    if let Some(p) = &find_text {
        let at = find_all(&blocks, p);
        differs |= !at.is_empty();
        facts.push((format!("found text {:?}", String::from_utf8_lossy(p)), if at.is_empty() { "none".to_string() } else { list(&at) }));
    }
    let mut head = vec![];
    if let (Some(a), Some(n)) = (dump, length) {
        head.push(format!("Bytes from {} ({} of them):", hex(a), n));
        let mut row = 0usize;
        while row < n {
            let cells: Vec<Option<u8>> = (row..(row + 16).min(n)).map(|k| a.checked_add(k as u64).and_then(|x| byte_at(&blocks, x))).collect();
            let hexes: Vec<String> = cells.iter().map(|c| c.map_or("..".to_string(), |b| format!("{b:02x}"))).collect();
            let text: String = cells.iter().map(|c| c.map_or(' ', |b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' })).collect();
            head.push(format!("{}: {:<47} |{text}|", hex(a + row as u64), hexes.join(" ")));
            row += 16;
        }
    }
    let out = Out {
        title: format!("Hex view of {name}"),
        head,
        facts,
        lines,
        notes: vec!["checksums as the format says them; where two records overlap, the record that starts at the lower address stands; a search never reaches over a gap".into()],
        differs,
    };
    Ok(field::finish(&out, o.flag("json")))
}

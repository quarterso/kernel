//! Are two builds of the same source the same binary: `kernel-cli same-build A B [--json]`.
//!
//! The two files are compared byte for byte (and by SHA-256). When they are the same, that is said, and the compiler that each
//! ELF records in its `.comment` section is held against the other (a build is only said to have its tools recorded when the
//! file says which they are). When they differ:
//! - for two ELF files, which sections differ (by name: a size that differs, or the number of bytes that differ and where the
//!   first is), which functions and objects of the symbol table have other bytes, and which are in one file only;
//! - for other files (a `.bin`), the size, the number of bytes that differ and the first one.
//!
//! A likely cause is named only when the bytes show it: in the sections that differ, the printable texts (6 characters or more)
//! that are in one file only are taken, and when one text of A and one text of B each look like a date or a time (`Dec 22 2026`,
//! `10:11:12`, `2026-12-22`) the cause is "a date or time text"; when each looks like a path (three or more `/` or `\\`), "a path".
//! The texts are shown. A build ID section that differs is said, and when it is the only section that differs, the ID was not made
//! from the contents (it is a hash of them when the linker is asked for one). Nothing else is guessed: a difference in the code
//! has no cause named, and the output says so.
//!
//! Exit 0 same bytes and the compiler recorded the same in both, 5 same bytes and the compiler record could not be read (not an
//! ELF, no `.comment`), 1 the bytes differ, 3 the bytes differ and so do the compilers they record, 2 bad input.
//! Two files that differ have a FAIL row "Same binary", so the last line never says that all checks pass.
//! The compiler comparison is of the strings in `.comment`: same strings, same compiler. Two builds on two machines can have the
//! same compiler string and still differ; the cause section says what the bytes show.

use std::collections::{BTreeMap, BTreeSet};

use object::{Object, ObjectSection, ObjectSymbol, SymbolKind};
use quarter_report::Answer;
use sha2::{Digest, Sha256};

use crate::field::{self, Line, Out, verdict};

pub const USAGE: &str = "kernel-cli same-build A B [--json]\n\nCompares two builds of the same source: same bytes or not, and where they differ (by section and symbol for ELF), a likely cause named only when the bytes show it, and the compiler each ELF records in .comment.\n\nExit 0 same and the compiler recorded the same, 5 same but the compiler cannot be read, 1 they differ, 3 they differ and the compilers differ, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

const MAX: u64 = 256 * 1024 * 1024;
/// How many symbols are listed; the rest are counted.
const LIST: usize = 200;

fn read(path: &str) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{path} cannot be read: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{path} is not a file"));
    }
    if meta.len() > MAX {
        return Err(format!("{path} is larger than 256 MiB"));
    }
    let b = std::fs::read(path).map_err(|e| format!("{path} cannot be read: {e}"))?;
    if b.is_empty() {
        return Err(format!("{path} is empty"));
    }
    Ok(b)
}

fn hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

struct Sec {
    size: u64,
    addr: u64,
    data: Vec<u8>,
}

struct Elf {
    secs: BTreeMap<String, Sec>,
    syms: BTreeMap<String, (String, Vec<u8>)>,
    comment: Option<Vec<String>>,
}

fn strings_of(data: &[u8]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut cur = String::new();
    for &b in data.iter().chain(std::iter::once(&0u8)) {
        if (0x20..0x7f).contains(&b) || b == b'\t' {
            cur.push(b as char);
        } else {
            if cur.len() >= 6 {
                out.insert(std::mem::take(&mut cur));
            }
            cur.clear();
        }
    }
    out
}

fn digit(b: u8) -> bool {
    b.is_ascii_digit()
}

fn is_time(s: &str) -> bool {
    let b = s.as_bytes();
    let clock = b.windows(8).any(|w| digit(w[0]) && digit(w[1]) && w[2] == b':' && digit(w[3]) && digit(w[4]) && w[5] == b':' && digit(w[6]) && digit(w[7]));
    let iso = b.windows(10).any(|w| w[..4].iter().all(|c| digit(*c)) && w[4] == b'-' && digit(w[5]) && digit(w[6]) && w[7] == b'-' && digit(w[8]) && digit(w[9]));
    let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].iter().any(|m| {
        s.match_indices(m).any(|(i, _)| {
            let rest = s[i + 3..].trim_start_matches(' ');
            let day: String = rest.chars().take_while(char::is_ascii_digit).collect();
            let after = rest[day.len()..].strip_prefix(' ');
            (1..=2).contains(&day.len()) && after.is_some_and(|a| a.len() >= 4 && a.as_bytes()[..4].iter().all(|c| digit(*c)))
        })
    });
    clock || iso || month
}

fn is_path(s: &str) -> bool {
    !is_time(s) && (s.matches('/').count() >= 3 || s.matches('\\').count() >= 3) && s.bytes().any(|b| b.is_ascii_alphabetic())
}

fn kind(s: &str) -> Option<&'static str> {
    if is_time(s) { Some("a date or time text") } else if is_path(s) { Some("a path") } else { None }
}

fn parse(name: &str, all: &[u8]) -> Result<Elf, String> {
    let f = object::File::parse(all).map_err(|e| format!("{name} could not be read as an ELF: {e}"))?;
    let mut secs: BTreeMap<String, Sec> = BTreeMap::new();
    let mut by_index = BTreeMap::new();
    for s in f.sections() {
        let base = s.name().unwrap_or("").to_string();
        if base.is_empty() {
            continue;
        }
        let key = (1..).map(|n| if n == 1 { base.clone() } else { format!("{base}#{n}") }).find(|k| !secs.contains_key(k)).unwrap_or(base);
        let data = s.data().map(<[u8]>::to_vec).unwrap_or_default();
        by_index.insert(s.index().0, key.clone());
        secs.insert(key, Sec { size: s.size(), addr: s.address(), data });
    }
    let mut syms: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();
    for s in f.symbols() {
        if !matches!(s.kind(), SymbolKind::Text | SymbolKind::Data) || s.size() == 0 {
            continue;
        }
        let (Some(idx), Ok(n)) = (s.section_index(), s.name()) else { continue };
        let Some(sec_name) = by_index.get(&idx.0) else { continue };
        let sec = &secs[sec_name];
        let (Some(off), Ok(len)) = (s.address().checked_sub(sec.addr), usize::try_from(s.size())) else { continue };
        let Ok(off) = usize::try_from(off) else { continue };
        if off.checked_add(len).is_none_or(|end| end > sec.data.len()) || n.is_empty() {
            continue;
        }
        let key = (1..).map(|k| if k == 1 { n.to_string() } else { format!("{n}#{k}") }).find(|k| !syms.contains_key(k)).unwrap_or_else(|| n.to_string());
        syms.insert(key, (sec_name.clone(), sec.data[off..off + len].to_vec()));
    }
    // A section with no text in it records no compiler.
    let comment = secs.get(".comment").map(|c| {
        let mut v: Vec<String> = vec![];
        for part in c.data.split(|b| *b == 0) {
            let t = String::from_utf8_lossy(part).trim().to_string();
            if !t.is_empty() && !v.contains(&t) {
                v.push(t);
            }
        }
        v
    }).filter(|v| !v.is_empty());
    Ok(Elf { secs, syms, comment })
}

/// The first byte that differs, and how many differ, of two stretches of the same length.
fn byte_diff(a: &[u8], b: &[u8]) -> (usize, usize) {
    let first = a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(0);
    (first, a.iter().zip(b).filter(|(x, y)| x != y).count())
}

fn differ(n: usize) -> String {
    if n == 1 { "1 byte differs".to_string() } else { format!("{n} bytes differ") }
}

fn causes(a: &BTreeSet<String>, b: &BTreeSet<String>) -> Vec<String> {
    let (only_a, only_b): (Vec<&String>, Vec<&String>) = (a.difference(b).collect(), b.difference(a).collect());
    let mut out = vec![];
    for k in ["a date or time text", "a path"] {
        let (x, y) = (only_a.iter().find(|s| kind(s) == Some(k)), only_b.iter().find(|s| kind(s) == Some(k)));
        if let (Some(x), Some(y)) = (x, y) {
            out.push(format!("likely cause, {k}: \"{x}\" in A and \"{y}\" in B"));
        }
    }
    out
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &[], &["json"], USAGE)?;
    let files = o.files(2, USAGE)?;
    let (a, b) = (read(&files[0])?, read(&files[1])?);
    if let (Ok(x), Ok(y)) = (crate::place::real(&files[0]), crate::place::real(&files[1])) {
        if x == y {
            return Err(format!("{} and {} are one file, so no second build was compared", files[0], files[1]));
        }
    }
    let (na, nb) = (field::name_of(&files[0]), field::name_of(&files[1]));
    let (ea, eb) = (a.starts_with(b"\x7fELF"), b.starts_with(b"\x7fELF"));
    let (pa, pb) = (if ea { Some(parse(&na, &a)?) } else { None }, if eb { Some(parse(&nb, &b)?) } else { None });
    let same = a == b;
    let mut head = vec![];
    let facts = vec![("A".to_string(), format!("{na}, {} bytes, sha256 {}", a.len(), hex(&a))), ("B".to_string(), format!("{nb}, {} bytes, sha256 {}", b.len(), hex(&b)))];
    let mut lines = vec![];
    // Without this row the last line would count the compiler alone, and say PASS for two builds that differ.
    if !same {
        lines.push(Line::new(verdict("Same binary", None, format!("{} bytes and {} bytes, and they differ", a.len(), b.len()), None, None, "", Answer::Crossed), ""));
    }
    // The compiler each ELF records.
    let what = "Compiler recorded in .comment";
    match (&pa, &pb) {
        (Some(x), Some(y)) => match (&x.comment, &y.comment) {
            (Some(c), Some(d)) if c == d => lines.push(Line::new(verdict(what, None, c.join("; "), None, None, "", Answer::Held), "the same in both")),
            (Some(c), Some(d)) => lines.push(Line::new(verdict(what, None, format!("A: {}; B: {}", c.join("; "), d.join("; ")), None, None, "", Answer::Crossed), "the two builds record other compilers")),
            _ => lines.push(Line::open(what, format!("there is no .comment section in {}, or no text in it, so the compiler is not recorded", if x.comment.is_none() { &na } else { &nb }))),
        },
        _ => lines.push(Line::open(what, format!("{} is not an ELF file, so it has no .comment section", if pa.is_none() { &na } else { &nb }))),
    }
    if same {
        head.push(format!("Same binary: the {} bytes are the same.", a.len()));
    } else {
        head.push(format!("The files differ: {} bytes and {} bytes.", a.len(), b.len()));
        let mut texts = (BTreeSet::new(), BTreeSet::new());
        match (&pa, &pb) {
            (Some(x), Some(y)) => {
                let names: BTreeSet<&String> = x.secs.keys().chain(y.secs.keys()).collect();
                let mut differing: Vec<&String> = vec![];
                for n in names {
                    match (x.secs.get(n), y.secs.get(n)) {
                        (Some(s), None) => head.push(format!("section {n}: only in A ({} bytes)", s.size)),
                        (None, Some(s)) => head.push(format!("section {n}: only in B ({} bytes)", s.size)),
                        (Some(s), Some(t)) if s.size != t.size || s.data.len() != t.data.len() => {
                            head.push(format!("section {n}: {} bytes in A and {} bytes in B (the size differs, so the bytes are not compared one for one)", s.size, t.size));
                            differing.push(n);
                        }
                        (Some(s), Some(t)) if s.data != t.data => {
                            let (first, count) = byte_diff(&s.data, &t.data);
                            head.push(format!("section {n}: same size {} bytes, {}, the first at offset 0x{first:x} (address 0x{:x})", s.size, differ(count), s.addr + first as u64));
                            differing.push(n);
                        }
                        _ => {}
                    }
                }
                if differing.is_empty() && head.len() == 1 {
                    head.push("No section differs in its bytes or size: the difference is in the headers or the layout of the file.".to_string());
                }
                // Symbols.
                let keys: BTreeSet<&String> = x.syms.keys().chain(y.syms.keys()).collect();
                let mut sym_lines = vec![];
                for k in keys {
                    match (x.syms.get(k), y.syms.get(k)) {
                        (Some((s, _)), None) => sym_lines.push(format!("symbol {k}: only in A (in {s})")),
                        (None, Some((s, _))) => sym_lines.push(format!("symbol {k}: only in B (in {s})")),
                        (Some((s, p)), Some((_, q))) if p != q => sym_lines.push(format!("symbol {k}: other bytes (in {s}, {} and {} bytes)", p.len(), q.len())),
                        _ => {}
                    }
                }
                if sym_lines.is_empty() {
                    head.push("No function or object of the symbol table has other bytes.".to_string());
                } else {
                    let more = sym_lines.len().saturating_sub(LIST);
                    head.extend(sym_lines.into_iter().take(LIST));
                    if more > 0 {
                        head.push(format!("and {more} more symbols differ (not listed)"));
                    }
                }
                for n in &differing {
                    let (s, t) = (&x.secs[*n], &y.secs[*n]);
                    texts.0.extend(strings_of(&s.data));
                    texts.1.extend(strings_of(&t.data));
                }
                if let Some(n) = differing.iter().find(|n| n.starts_with(".note.gnu.build-id")) {
                    head.push(if differing.len() == 1 { format!("the build ID ({n}) is the only section that differs: it was not made from the contents of the build") } else { format!("the build ID ({n}) differs, as it does when it is a hash of contents that differ") });
                }
            }
            _ => {
                if a.len() == b.len() {
                    let (first, count) = byte_diff(&a, &b);
                    head.push(format!("same size, {}, the first at offset 0x{first:x}. This is not an ELF pair, so sections and symbols cannot be named", differ(count)));
                } else {
                    head.push("the sizes differ, and this is not an ELF pair, so sections and symbols cannot be named".to_string());
                }
                texts = (strings_of(&a), strings_of(&b));
            }
        }
        let found = causes(&texts.0, &texts.1);
        if found.is_empty() {
            head.push("No likely cause is named: the bytes show no date, time or path text that differs.".to_string());
        } else {
            head.extend(found);
        }
    }
    let out = Out { title: format!("Same build? {na} and {nb}"), head, facts, lines, notes: vec!["byte for byte and by SHA-256; a cause is named only from a date, time or path text that differs in the sections that differ".into()], differs: !same };
    if same {
        return Ok(field::finish(&out, o.flag("json")));
    }
    // The row of the bytes fails in both, and the exit code tells whether the compilers differ too.
    let compilers = out.lines.iter().any(|l| l.v.what == what && l.v.answer == Answer::Crossed);
    Ok(field::finish_as(&out, o.flag("json"), if compilers { 3 } else { 1 }))
}

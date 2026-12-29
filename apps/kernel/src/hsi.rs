//! Hardware-software interface specification (row 139): `kernel-cli hsi --signals SIGNALS.csv [--interrupts IRQ.csv]
//! [--memory MEMORY.csv] [--elf ELF] --out HSI.md`.
//!
//! SIGNALS.csv: `signal,pin,direction,level,reset-state,active,peripheral,description` (direction in, out, inout, analog,
//! power). IRQ.csv: `interrupt,source,priority,latency,handler`. MEMORY.csv: `region,start,size,use` (numbers decimal or
//! 0x). The document is written from them, and what a specification must not have is held: two signals on a pin or of one
//! name, an output with no state at reset, an empty cell, regions that overlap, and with `--elf` a handler that the build
//! does not have.
//!
//! With `--board FILE.kicad_pcb --ref U1` the signals are held against the board: each pin of the specification is a pad of
//! U1 (by its number, or by a name in its pin function, such as PA5 in "PA5/SPI1_SCK") on a net with the signal's name, and
//! each named net on U1 is in the specification. A pad on a net that nobody named and that is not in it is Not checked.

use std::collections::BTreeMap;
use std::path::Path;

use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet::{self, Sheet, md};

pub const USAGE: &str = "kernel-cli hsi --signals SIGNALS.csv [--interrupts IRQ.csv] [--memory MEMORY.csv] [--elf ELF] [--board FILE.kicad_pcb --ref U1] [--out HSI.md] [--json]\n\n  SIGNALS.csv  signal,pin,direction,level,reset-state,active,peripheral,description\n  IRQ.csv      interrupt,source,priority,latency,handler\n  MEMORY.csv   region,start,size,use\n  --board      the KiCad board, with the reference of the chip: each signal is held against its net\n\nExit 0 complete, 3 a conflict or a gap, 5 something is not checked, 2 bad input.";

const SIGNALS: [&str; 8] = ["signal", "pin", "direction", "level", "reset-state", "active", "peripheral", "description"];
const IRQ: [&str; 5] = ["interrupt", "source", "priority", "latency", "handler"];
const MEM: [&str; 4] = ["region", "start", "size", "use"];

fn number(s: &str) -> Option<u64> {
    s.strip_prefix("0x").map_or_else(|| s.parse().ok(), |h| u64::from_str_radix(h, 16).ok())
}

fn section(title: &str, s: &Sheet, columns: &[&str]) -> String {
    let mut t = format!("\n## {title}\n\n| {} |\n|{}\n", columns.join(" | "), "---|".repeat(columns.len()));
    for r in &s.rows {
        t += &format!("| {} |\n", columns.iter().map(|c| md(s.get(r, c))).collect::<Vec<_>>().join(" | "));
    }
    t
}

/// A name of a net or a signal as it is compared: without the sheet in front and the sign for "active low", in capitals.
fn plain(s: &str) -> String {
    s.rsplit('/').next().unwrap_or(s).trim_start_matches("~{").trim_end_matches('}').to_uppercase()
}

/// The specification against the pads of the chip on the board.
fn on_board(path: &str, chip: &str, sig: &Sheet) -> Result<Vec<Line>, String> {
    if !path.ends_with(".kicad_pcb") {
        return Err(format!("--board is a .kicad_pcb file, not {path}"));
    }
    let text = field::read_text(path)?;
    let d = quarter_board::kicad::read(&text).map_err(|e| format!("{path}: {e}"))?;
    let unnamed = crate::parts::unnamed(&text, chip).map_err(|e| format!("{path}: {e}"))?;
    let pads: Vec<_> = d.pads.iter().filter(|p| p.part == chip).collect();
    if pads.is_empty() {
        return Err(format!("{path} has no pad of {chip} on a net with a name"));
    }
    let fits = |pad: &quarter_board::kicad::Pad, pin: &str| pad.pad.eq_ignore_ascii_case(pin) || pad.pin.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|w| w.eq_ignore_ascii_case(pin));
    let mut out = vec![];
    let mut right = 0;
    for r in &sig.rows {
        let (name, pin) = (sig.get(r, "signal"), sig.get(r, "pin"));
        if name.is_empty() || pin.is_empty() {
            continue;
        }
        let what = format!("Signal {name} on the board");
        let mine: Vec<_> = pads.iter().filter(|p| fits(p, pin)).collect();
        if mine.is_empty() {
            out.push(Line::new(verdict(&what, None, format!("{chip} has no pin {pin} on a net with a name"), None, None, "", answer(false)), ""));
        } else if let Some(p) = mine.iter().find(|p| plain(&p.net) != plain(name)) {
            out.push(Line::new(verdict(&what, None, format!("pin {pin} is on the net {}", p.net), None, None, "", answer(false)), ""));
        } else {
            right += 1;
        }
    }
    let mut left: Vec<&str> = pads.iter().filter(|p| !sig.rows.iter().any(|r| !sig.get(r, "pin").is_empty() && fits(p, sig.get(r, "pin")))).map(|p| p.net.as_str()).collect();
    left.sort_unstable();
    left.dedup();
    for n in left {
        out.push(Line::new(verdict(&format!("Net {n}"), None, format!("on {chip}, and not in the specification"), None, None, "", answer(false)), ""));
    }
    if out.is_empty() {
        out.push(Line::new(verdict("Signals on the board", None, format!("{right}, each on its net at {chip}"), None, None, "", answer(true)), ""));
    }
    // A wire that nobody named may still carry a signal.
    for p in unnamed.iter().filter(|p| !sig.rows.iter().any(|r| !sig.get(r, "pin").is_empty() && fits(p, sig.get(r, "pin")))) {
        out.push(Line::open(&format!("Pad {} of {chip}", p.pad), format!("wired to {}, a net that nobody named, and not in the specification", p.net)));
    }
    Ok(out)
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["signals", "interrupts", "memory", "elf", "board", "ref", "out"], &["json"], USAGE)?;
    o.files(0, USAGE)?;
    let sig = sheet::read(o.need("signals", USAGE)?, &SIGNALS, &[])?;
    let irq = o.one("interrupts")?.map(|p| sheet::read(p, &IRQ, &[])).transpose()?;
    let mem = o.one("memory")?.map(|p| sheet::read(p, &MEM, &[])).transpose()?;
    let elf = o.one("elf")?.map(|p| quarter_elf_size::Elf::open(Path::new(p))).transpose()?;
    let mut lines = vec![];
    let fail = |what: String, found: String| Line::new(verdict(&what, None, found, None, None, "", answer(false)), "");
    for (s, columns) in [(Some(&sig), &SIGNALS[..]), (irq.as_ref(), &IRQ[..]), (mem.as_ref(), &MEM[..])] {
        let Some(s) = s else { continue };
        for r in &s.rows {
            let gaps: Vec<&str> = columns.iter().copied().filter(|c| s.get(r, c).is_empty()).collect();
            if !gaps.is_empty() {
                lines.push(fail(format!("{} line {}", s.name, r.line), format!("not written: {}", gaps.join(", "))));
            }
        }
    }
    for column in ["signal", "pin"] {
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for r in &sig.rows {
            let v = sig.get(r, column).to_uppercase();
            if v.is_empty() {
                continue;
            }
            if let Some(first) = seen.insert(v.clone(), r.line) {
                lines.push(fail(format!("{column} {v}"), format!("in line {first} and line {}", r.line)));
            }
        }
    }
    for r in &sig.rows {
        let d = sig.get(r, "direction");
        if !d.is_empty() && !["in", "out", "inout", "analog", "power"].contains(&d) {
            lines.push(Line::open(&format!("Signal {}", sig.get(r, "signal")), format!("the direction \"{d}\" is not known")));
        }
    }
    if let Some(m) = &mem {
        let mut ranges: Vec<(u64, u64, &str)> = vec![];
        for r in &m.rows {
            let name = m.get(r, "region");
            match (number(m.get(r, "start")), number(m.get(r, "size"))) {
                (Some(a), Some(n)) if n > 0 && a.checked_add(n).is_some() => {
                    for (b, e, other) in &ranges {
                        if a < *e && *b < a + n {
                            lines.push(fail(format!("Region {name}"), format!("overlaps {other}")));
                        }
                    }
                    ranges.push((a, a + n, name));
                }
                _ => lines.push(Line::open(&format!("Region {name}"), "start or size is not a number above 0, so overlaps are not held")),
            }
        }
    }
    if let Some(i) = &irq {
        for r in &i.rows {
            let h = i.get(r, "handler");
            if h.is_empty() {
                continue;
            }
            match &elf {
                None => lines.push(Line::open(&format!("Handler {h}"), "no --elf: not looked for in the build")),
                Some(e) => {
                    let mine: Vec<_> = e.symbols.iter().filter(|s| s.name == h && s.section.is_some()).collect();
                    let strong = mine.iter().any(|s| s.binding != quarter_elf_size::Binding::Weak);
                    let default = mine.iter().find_map(|s| e.symbols.iter().find(|d| d.address == s.address && d.section == s.section && d.name != h && d.name.to_lowercase().contains("default")));
                    if mine.is_empty() {
                        lines.push(fail(format!("Handler {h}"), "the build has no such symbol".into()));
                    } else if let Some(d) = default {
                        lines.push(fail(format!("Handler {h}"), format!("it is only another name of {}: nobody wrote this handler", d.name)));
                    } else if !strong {
                        lines.push(Line::open(&format!("Handler {h}"), "the symbol is weak: it may be a library's empty default"));
                    }
                }
            }
        }
    }
    let mut board_said = vec![];
    match (o.one("board")?, o.one("ref")?) {
        (None, None) => {}
        (Some(b), Some(chip)) => board_said = on_board(b, chip, &sig)?,
        _ => return Err("--board and --ref go together".into()),
    }
    if irq.is_none() {
        lines.push(Line::open("Interrupts", "no --interrupts file: the specification has none"));
    }
    if mem.is_none() {
        lines.push(Line::open("Memory", "no --memory file: the specification has no memory map"));
    }
    if lines.is_empty() {
        lines.push(Line::new(verdict("Specification", None, "complete, no conflict".into(), None, None, "", answer(true)), ""));
    }
    lines.extend(board_said);
    let mut head = vec![];
    if let Some(out) = o.one("out")? {
        let mut doc = String::from("# Hardware-software interface specification\n");
        doc += &section("Signals", &sig, &SIGNALS);
        if let Some(i) = &irq {
            doc += &section("Interrupts", i, &IRQ);
        }
        if let Some(m) = &mem {
            doc += &section("Memory map", m, &MEM);
        }
        doc += "\n## Open points\n\n";
        let open: Vec<String> = lines.iter().filter(|l| !matches!(l.v.answer, quarter_report::Answer::Held)).map(|l| format!("- {}: {}{}\n", md(&l.v.what), md(&l.v.found), md(&l.note))).collect();
        doc += &if open.is_empty() { "None.\n".to_string() } else { open.concat() };
        sheet::write_new(Path::new(out), doc.as_bytes())?;
        head.push(format!("The specification is in {out}."));
    }
    let out = Out { title: "Hardware-software interface specification".into(), head, facts: vec![("signals".into(), sig.rows.len().to_string())], lines, notes: vec!["without --board the signals are not held against the hardware; levels, latencies and what each signal means are yours".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

//! Part compatibility and second-source parts (row 80): `kernel-cli part-check PARTS.csv --needs NEEDS.csv --part NAME...
//! [--instead-of NAME] [--pins PINS.csv] [--elf ELF]`.
//!
//! PARTS.csv (typed from the datasheets): `part,parameter,value,unit`. A value is a number, a range `1.7..3.6`, or a word.
//! NEEDS.csv (what the design asks): `parameter,rule,value,unit`, rule one of `covers` (the part's range holds LOW..HIGH),
//! `>=`, `<=`, `=`. PINS.csv: `part,pin,function`; every pin of the part that is replaced must have the same function.
//! With `--elf` the flash and RAM of the build are two needs more, held against the parameters `flash` and `ram`
//! (units B, KB = 1000, KiB = 1024, MB, MiB: the smaller reading, so a doubt never passes).
//! Units must be the same word: nothing is converted. A missing parameter is Not checked, never a PASS.
//! With `--board FILE.kicad_pcb --ref U1` the board itself is asked: U1 has to be the part that `--instead-of` names, every
//! pad of it that is on a net has to stand in PINS.csv, and both parts need the parameter `package`, the same for both.

use std::collections::BTreeMap;

use quarter_report::Answer;

use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet;

pub const USAGE: &str = "kernel-cli part-check PARTS.csv --needs NEEDS.csv --part NAME [--part NAME] [--instead-of NAME] [--pins PINS.csv] [--board FILE.kicad_pcb --ref U1] [--elf ELF] [--json]\n\n  PARTS.csv  part,parameter,value,unit (a number, a range 1.7..3.6, or a word)\n  NEEDS.csv  parameter,rule,value,unit (rule: covers, >=, <=, =)\n  --pins     part,pin,function; needs --instead-of, the part that the board was drawn for\n  --board    the KiCad board that the part sits on, with its reference; needs --instead-of and --pins\n  --elf      the build must fit the parameters flash and ram of the part\n\nExit 0 every part holds every need, 3 one does not, 5 something is not checked, 2 bad input.";

type Params = BTreeMap<String, BTreeMap<String, (String, String)>>;

fn range(s: &str) -> Result<(f64, f64), String> {
    let (a, b) = s.split_once("..").ok_or_else(|| format!("\"{s}\" is not a range LOW..HIGH"))?;
    let (a, b) = (field::float(a)?, field::float(b)?);
    if a > b { Err(format!("\"{s}\": the low end is above the high end")) } else { Ok((a, b)) }
}

/// Does `have` (the part) hold `rule want`?
fn holds(rule: &str, want: &str, have: &str) -> Result<bool, String> {
    match rule {
        "covers" => {
            let ((wl, wh), (hl, hh)) = (range(want)?, range(have)?);
            Ok(hl <= wl && hh >= wh)
        }
        ">=" => Ok(field::float(have)? >= field::float(want)?),
        "<=" => Ok(field::float(have)? <= field::float(want)?),
        "=" => Ok(match (field::float(have), field::float(want)) {
            (Ok(a), Ok(b)) => a == b,
            _ => have.eq_ignore_ascii_case(want),
        }),
        r => Err(format!("the rule \"{r}\" is not known: write covers, >=, <= or =")),
    }
}

fn bytes_in(unit: &str) -> Option<f64> {
    match unit {
        "B" => Some(1.0),
        "KB" | "kB" => Some(1000.0),
        "KiB" => Some(1024.0),
        "MB" => Some(1_000_000.0),
        "MiB" => Some(1_048_576.0),
        _ => None,
    }
}

/// What the board has at this place: the names that stand beside the part, and its pads with the net of each.
struct Place {
    names: Vec<String>,
    pads: Vec<(String, String)>,
}

/// The pads of a part that are wired to a net that nobody named, such as "Net-(U1-PB3)". The board reader leaves them out.
pub(crate) fn unnamed(text: &str, reference: &str) -> Result<Vec<quarter_board::kicad::Pad>, String> {
    let root = quarter_board::kicad::parse(text)?;
    let mut out = vec![];
    for f in root.items().iter().filter(|n| matches!(n.name(), "footprint" | "module")) {
        let mine = f.all("property").any(|p| p.at(1).eq_ignore_ascii_case("Reference") && p.at(2) == reference) || f.all("fp_text").any(|t| t.at(1) == "reference" && t.at(2) == reference);
        for p in f.all("pad").filter(|_| mine) {
            let net = p.all("net").next().map(|n| if n.at(2).is_empty() { n.at(1) } else { n.at(2) }).unwrap_or_default();
            if net.starts_with("Net-(") {
                out.push(quarter_board::kicad::Pad { part: reference.into(), pad: p.at(1).into(), pin: p.all("pinfunction").next().map(|n| n.at(1).to_string()).unwrap_or_default(), net: net.into() });
            }
        }
    }
    Ok(out)
}

fn place(path: &str, reference: &str) -> Result<Place, String> {
    if !path.ends_with(".kicad_pcb") {
        return Err(format!("--board is a .kicad_pcb file, not {path}: a schematic does not say which pad is wired"));
    }
    let text = field::read_text(path)?;
    let d = quarter_board::kicad::read(&text).map_err(|e| format!("{path}: {e}"))?;
    let more = unnamed(&text, reference).map_err(|e| format!("{path}: {e}"))?;
    let mut at = d.rows.iter().skip(1).filter(|r| r.first().is_some_and(|x| x == reference));
    let row = at.next().ok_or_else(|| format!("{path} has no part {reference}"))?;
    if at.next().is_some() {
        return Err(format!("{path} has more than one part {reference}"));
    }
    // The value and the part number.
    let names = [1, 3].iter().filter_map(|i| row.get(*i)).filter(|n| !n.is_empty()).cloned().collect();
    Ok(Place { names, pads: d.pads.iter().chain(&more).filter(|p| p.part == reference).map(|p| (p.pad.clone(), p.net.clone())).collect() })
}

/// Whether the board fits the swap: its part is the old one, its wired pads are in the pin table, and the package is one.
fn on_board(p: &Place, reference: &str, base: &str, name: &str, old: &BTreeMap<String, String>, have: [Option<&(String, String)>; 2]) -> Vec<Line> {
    let mut out = vec![];
    let what = format!("{reference} on the board");
    if p.names.iter().any(|n| n.eq_ignore_ascii_case(base)) {
        out.push(Line::new(verdict(&what, None, format!("it is {base}"), None, None, "", Answer::Held), ""));
    } else {
        out.push(Line::new(verdict(&what, None, format!("it is {}, not {base}", if p.names.is_empty() { "without a name".to_string() } else { p.names.join(", ") }), None, None, "", Answer::Crossed), ""));
    }
    if p.pads.is_empty() {
        out.push(Line::open(&format!("{reference} pads"), "no pad of it is on a net"));
    }
    for (pad, net) in p.pads.iter().filter(|(pad, _)| !old.contains_key(pad)) {
        out.push(Line::open(&format!("{reference} pad {pad}"), format!("the board wires it to {net}, and the pins file has no pin {pad} of {base}")));
    }
    let what = format!("{name} package");
    out.push(match have {
        [Some(a), Some(b)] if !a.0.is_empty() && !b.0.is_empty() => Line::new(verdict(&what, None, format!("{}; {base} has {}", b.0, a.0), None, None, "", answer(a.0.eq_ignore_ascii_case(&b.0))), "the footprint of the board is drawn for one package"),
        _ => Line::open(&what, "the parts file does not give the parameter package for both parts"),
    });
    out
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["needs", "part", "instead-of", "pins", "board", "ref", "elf"], &["json"], USAGE)?;
    let table = sheet::read(&o.files(1, USAGE)?[0], &["part", "parameter", "value", "unit"], &[])?;
    let mut parts: Params = BTreeMap::new();
    for r in &table.rows {
        let (p, q, v, u) = (table.get(r, "part"), table.get(r, "parameter").to_lowercase(), table.get(r, "value"), table.get(r, "unit"));
        if p.is_empty() || q.is_empty() {
            return Err(format!("{}: line {}: the part and the parameter are needed", table.name, r.line));
        }
        if parts.entry(p.to_string()).or_default().insert(q.clone(), (v.to_string(), u.to_string())).is_some() {
            return Err(format!("{}: line {}: {p} has {q} twice", table.name, r.line));
        }
    }
    let needs = sheet::read(o.need("needs", USAGE)?, &["parameter", "rule", "value", "unit"], &[])?;
    let wanted = o.many("part");
    if wanted.is_empty() {
        return Err(format!("--part NAME is needed: the part or parts to judge\n\n{USAGE}"));
    }
    let base = o.one("instead-of")?;
    let used = match o.one("elf")? {
        Some(p) => Some(quarter_elf_size::total(&quarter_elf_size::Elf::open(std::path::Path::new(p))?)),
        None => None,
    };
    let pins = match o.one("pins")? {
        Some(p) => Some(sheet::read(p, &["part", "pin", "function"], &[])?),
        None => None,
    };
    if pins.is_some() && base.is_none() {
        return Err("--pins needs --instead-of, the part that the board was drawn for".into());
    }
    let board = match (o.one("board")?, o.one("ref")?) {
        (None, None) => None,
        (Some(_), Some(_)) if pins.is_none() => return Err("--board needs --instead-of and --pins".into()),
        (Some(b), Some(r)) => Some((place(b, r)?, r)),
        _ => return Err("--board and --ref go together".into()),
    };
    let mut lines = vec![];
    for name in &wanted {
        let Some(have) = parts.get(*name) else {
            lines.push(Line::open(&format!("{name}"), "the part is not in the parts file"));
            continue;
        };
        for r in &needs.rows {
            let (q, rule, want, unit) = (needs.get(r, "parameter").to_lowercase(), needs.get(r, "rule"), needs.get(r, "value"), needs.get(r, "unit"));
            let what = format!("{name} {q} {rule} {want} {unit}");
            if want.is_empty() {
                lines.push(Line::open(&what, "the need has no value"));
                continue;
            }
            let Some((v, u)) = have.get(&q).filter(|x| !x.0.is_empty()) else {
                lines.push(Line::open(&what, "the parts file does not give it for this part"));
                continue;
            };
            if u != unit {
                lines.push(Line::open(&what, format!("the part's unit is \"{u}\" and the need's is \"{unit}\": nothing is converted")));
                continue;
            }
            lines.push(match holds(rule, want, v) {
                Ok(ok) => Line::new(verdict(&what, None, format!("the part gives {v} {u}"), None, None, "", answer(ok)), ""),
                Err(e) => Line::open(&what, e),
            });
        }
        if let Some(use_) = &used {
            for (q, bytes) in [("flash", use_.flash), ("ram", use_.ram)] {
                let what = format!("{name} {q} holds the build ({bytes} B)");
                lines.push(match have.get(q) {
                    None => Line::open(&what, format!("the parts file does not give {q} for this part")),
                    Some((v, u)) => match (field::float(v), bytes_in(u)) {
                        (Ok(n), Some(k)) => Line::new(verdict(&what, None, format!("the part gives {v} {u}"), None, None, "", answer(n * k >= bytes as f64)), "without the heap and stack that the program takes while it runs"),
                        _ => Line::open(&what, format!("{v} {u} is not a size (B, KB, KiB, MB, MiB)")),
                    },
                });
            }
        }
        let Some(base) = base.filter(|b| b != name) else { continue };
        let Some(old) = parts.get(base) else {
            lines.push(Line::open(&format!("{name} instead of {base}"), format!("{base} is not in the parts file")));
            continue;
        };
        for (q, (v, u)) in old {
            match have.get(q) {
                None => lines.push(Line::open(&format!("{name} {q}"), format!("{base} gives {v} {u} and nothing is written for {name}"))),
                Some((nv, nu)) if (nv, nu) != (v, u) && !needs.rows.iter().any(|r| needs.get(r, "parameter").eq_ignore_ascii_case(q)) => {
                    lines.push(Line::open(&format!("{name} {q}"), format!("differs from {base} ({nv} {nu} against {v} {u}) and no need says whether that matters")));
                }
                _ => {}
            }
        }
        let Some(p) = &pins else {
            lines.push(Line::open(&format!("{name} pinout against {base}"), "no --pins file"));
            continue;
        };
        let of = |part: &str| -> Result<BTreeMap<String, String>, String> {
            let mut m = BTreeMap::new();
            for r in p.rows.iter().filter(|r| p.get(r, "part") == part) {
                if m.insert(p.get(r, "pin").to_string(), p.get(r, "function").to_string()).is_some() {
                    return Err(format!("{}: line {}: the pin is there twice for {part}", p.name, r.line));
                }
            }
            Ok(m)
        };
        let (a, b) = (of(base)?, of(name)?);
        if let Some((p, reference)) = &board {
            lines.extend(on_board(p, reference, base, name, &a, [old.get("package"), have.get("package")]));
        }
        if a.is_empty() || b.is_empty() {
            lines.push(Line::open(&format!("{name} pinout against {base}"), format!("the pins file has no pins of {}", if a.is_empty() { base } else { name })));
            continue;
        }
        let mut wrong = 0;
        for (pin, f) in &a {
            let g = b.get(pin).map_or("", String::as_str);
            if f.is_empty() || g.is_empty() {
                wrong += 1;
                lines.push(Line::open(&format!("{name} pin {pin}"), format!("{base} has \"{f}\", {name} has \"{g}\": a function is not written")));
            } else if !f.eq_ignore_ascii_case(g) {
                wrong += 1;
                lines.push(Line::new(verdict(&format!("{name} pin {pin}"), None, format!("{g}; {base} has {f}"), None, None, "", Answer::Crossed), ""));
            }
        }
        for (pin, g) in b.iter().filter(|(pin, _)| !a.contains_key(*pin)) {
            wrong += 1;
            lines.push(Line::open(&format!("{name} pin {pin}"), format!("{name} has \"{g}\" and {base} lists no such pin")));
        }
        if wrong == 0 {
            lines.push(Line::new(verdict(&format!("{name} pinout against {base}"), None, format!("{} pins, the same functions", a.len()), None, None, "", Answer::Held), ""));
        }
    }
    let out = Out { title: "Part compatibility".into(), head: vec![], facts: vec![("needs".into(), needs.rows.len().to_string())], lines, notes: vec!["the values are the ones typed into the files: check them against the datasheets; a part that passes holds the needs written here, and no other".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

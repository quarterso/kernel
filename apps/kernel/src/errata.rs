//! Silicon errata for the chip revision (row 78): `kernel-cli errata ERRATA.csv --chip NAME --revision REV [--uses LIST]
//! [--repo FOLDER]`.
//!
//! ERRATA.csv is typed from the vendor's errata sheet: `id,chip,revisions,peripheral,summary,status,where`. `revisions` is a
//! list with semicolons, or `all`. `status` is `done` (the workaround is in the code, `where` names the file), `not-needed`
//! (`where` gives the reason), `open`, or empty. An erratum of this chip and revision must be `done` or `not-needed`, unless
//! `--uses` is given and its peripheral is not in it. With `--repo` the file of a `done` one must be there and must have the
//! erratum's id written in it. That shows the record, not that the workaround works.
//!
//! An erratum of a peripheral that is not in `--uses` is held against the code too: when a source file of the project
//! (vendor folders left out) names that peripheral, the answer is Not checked and not "not used".
//!
//! `--idcode VALUE --ids IDS.csv` finds the revision from the number that the chip gives about itself. IDS.csv, typed from
//! the reference manual: `chip,mask,value,revision`; the row whose value is the number under its mask names the revision.

use std::path::{Component, Path, PathBuf};

use quarter_report::Answer;

use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet;

pub const USAGE: &str = "kernel-cli errata ERRATA.csv --chip NAME --revision REV | --idcode VALUE --ids IDS.csv [--uses SPI1,I2C,...] [--repo FOLDER] [--json]\n\n  ERRATA.csv  id,chip,revisions,peripheral,summary,status,where (status: done, not-needed, open)\n  --uses      the peripherals the product uses; errata of others are listed as not used\n  --repo      the file named in where must be in this folder and must hold the id; the code is held against --uses\n  --idcode    the identity number read from the chip, 0x...\n  IDS.csv     chip,mask,value,revision (from the reference manual)\n\nExit 0 every erratum that applies is handled, 3 one is open, 5 something is not checked, 2 bad input.";

/// A file below the folder: no `..`, no absolute path, and no link that leads out.
fn inside(root: &Path, rel: &str) -> Result<std::path::PathBuf, String> {
    let p = Path::new(rel);
    if rel.is_empty() || p.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(format!("{rel} is not a path inside the project"));
    }
    let real = crate::place::real(root.join(p)).map_err(|e| format!("{rel}: {e}"))?;
    let top = crate::place::real(root).map_err(|e| format!("{}: {e}", root.display()))?;
    if real.starts_with(top) { Ok(real) } else { Err(format!("{rel} leads out of the project")) }
}

/// The peripherals that a product can do without. The core, clocks, power, memories, DMA, GPIO and anything else are
/// never left out: they are used without being named.
const OPTIONAL: [&str; 24] = ["i2c", "i2s", "spi", "qspi", "octospi", "uart", "usart", "lpuart", "can", "fdcan", "adc", "dac", "usb", "eth", "sdio", "sdmmc", "tim", "lptim", "comp", "opamp", "lcd", "ltdc", "dcmi", "rng"];

/// The family of a peripheral: `SPI2` is `spi`. A product that says CAN may mean the FDCAN, and UART the USART or LPUART.
fn base(s: &str) -> String {
    let s = s.trim().trim_end_matches(|c: char| c.is_ascii_digit()).to_lowercase();
    let family = [("fdcan", "can"), ("usart", "uart"), ("lpuart", "uart"), ("lptim", "tim"), ("octospi", "qspi"), ("sdio", "sdmmc")];
    family.iter().find(|(from, _)| *from == s).map_or(s.clone(), |(_, to)| (*to).to_string())
}

/// The names of a cell such as "I2C/SPI", each as its family.
fn names_of(cell: &str) -> Vec<String> {
    cell.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty()).map(base).filter(|s| !s.is_empty()).collect()
}

/// Left out only when every name in the cell ("I2C/SPI") is an optional peripheral that `--uses` does not have. SPI1,
/// SPI and SPI2 are taken for one.
fn left_out(uses: &[String], cell: &str) -> bool {
    let used: Vec<String> = uses.iter().map(|u| base(u)).collect();
    let names = names_of(cell);
    !names.is_empty() && names.iter().all(|n| !used.contains(n) && OPTIONAL.iter().any(|o| base(o) == *n))
}

/// Whether a chip cell that is not `chip` may still mean it: a family name (`STM32F4`, `STM32F4xx`) or a list such as
/// `STM32F405/407`.
fn may_mean(cell: &str, chip: &str) -> bool {
    let (cell, chip) = (cell.to_ascii_lowercase(), chip.to_ascii_lowercase());
    cell.contains(&chip)
        || chip.contains(&cell)
        || cell.split(|c: char| !c.is_ascii_alphanumeric()).enumerate().any(|(i, p)| {
            let short = i > 0 && p.len() >= 2 && chip.ends_with(p);
            let family = p.len() >= 5 && p.len() <= chip.len() && p.bytes().zip(chip.bytes()).all(|(a, b)| a == b || a == b'x');
            short || family
        })
}

/// Folders whose code is the vendor's or was built: a driver that is there is not a peripheral that is used.
const NOT_OWN: [&str; 13] = [".git", "build", "Drivers", "Middlewares", "vendor", "third_party", "third-party", "external", "managed_components", ".pio", "node_modules", "target", "cmake-build-debug"];

const SOURCE: [&str; 9] = ["c", "h", "cpp", "cc", "cxx", "hpp", "ino", "s", "rs"];

/// The C words of a text without its comments. A text in quotes stays: a word in it only makes the answer more careful.
fn code_words(text: &str) -> Vec<String> {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("/*").into_iter().chain(rest.find("//")).min() {
        plain.push_str(&rest[..i]);
        plain.push(' ');
        let block = rest[i..].starts_with("/*");
        rest = &rest[i + 2..];
        rest = match rest.find(if block { "*/" } else { "\n" }) {
            Some(e) => &rest[if block { e + 2 } else { e }..],
            None => "",
        };
    }
    plain.push_str(rest);
    plain.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// The peripherals that a C word may name, as their families: `HAL_ADC_Start`, `ADC1`, `i2c_param_config`, `spi1`, and the
/// names that Arduino has for them. A plain word in small letters, such as `can`, names none.
fn named_by(word: &str) -> Vec<String> {
    let arduino = match word {
        "Wire" | "Wire1" => Some("i2c"),
        "Serial" | "Serial1" | "Serial2" | "Serial3" => Some("uart"),
        "analogRead" => Some("adc"),
        _ => None,
    };
    let whole = word.contains('_') || word.bytes().any(|b| b.is_ascii_digit()) || !word.bytes().any(|b| b.is_ascii_lowercase());
    word.split('_').filter(|s| whole && s.len() > 1).map(base).chain(arduino.map(String::from)).collect()
}

/// Each source file of the project's own with the peripherals that it names, and the files that could not be read.
type Named = Vec<(PathBuf, Vec<String>)>;

fn peripherals_in_code(root: &Path) -> Result<(Named, Vec<String>), String> {
    let w = crate::walk::walk(&[root.to_string_lossy().into_owned()], &NOT_OWN, Some(&SOURCE))?;
    let (mut out, mut unread) = (vec![], w.problems.clone());
    unread.extend(w.links.iter().filter(|l| Path::new(l).extension().is_none_or(|x| SOURCE.iter().any(|s| x.eq_ignore_ascii_case(s)))).map(|l| format!("{l} (a link)")));
    for f in &w.files {
        let Ok(bytes) = std::fs::read(f) else {
            unread.push(f.display().to_string());
            continue;
        };
        let mut names: Vec<String> = code_words(&String::from_utf8_lossy(&bytes)).iter().flat_map(|w| named_by(w)).collect();
        names.sort();
        names.dedup();
        out.push((f.strip_prefix(root).unwrap_or(f).to_path_buf(), names));
    }
    Ok((out, unread))
}

fn number(s: &str) -> Option<u32> {
    let t = s.trim();
    t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).map_or_else(|| t.parse().ok(), |h| u32::from_str_radix(&h.replace('_', ""), 16).ok())
}

/// The revision that the chip's own number means, from the table of the reference manual.
fn revision_of(path: &str, chip: &str, id: &str) -> Result<String, String> {
    let id = number(id).ok_or("--idcode is a number, such as 0x10036413")?;
    let t = sheet::read(path, &["chip", "mask", "value", "revision"], &[])?;
    let mut found: Vec<&str> = vec![];
    for r in t.rows.iter().filter(|r| t.get(r, "chip").eq_ignore_ascii_case(chip)) {
        let (Some(mask), Some(value)) = (number(t.get(r, "mask")), number(t.get(r, "value"))) else {
            return Err(format!("{}: line {}: the mask and the value are numbers, such as 0xFFFF0FFF", t.name, r.line));
        };
        if mask == 0 || value & !mask != 0 || t.get(r, "revision").is_empty() {
            return Err(format!("{}: line {}: the mask is 0, the value has bits that the mask leaves out, or no revision is written", t.name, r.line));
        }
        if id & mask == value && !found.contains(&t.get(r, "revision")) {
            found.push(t.get(r, "revision"));
        }
    }
    match found.as_slice() {
        [one] => Ok((*one).to_string()),
        [] => Err(format!("{}: no row of {chip} has the number 0x{id:08X}: is it this chip, and is the table whole?", t.name)),
        _ => Err(format!("{}: 0x{id:08X} is of more than one revision of {chip}: {}", t.name, found.join(", "))),
    }
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["chip", "revision", "uses", "repo", "idcode", "ids"], &["json"], USAGE)?;
    let t = sheet::read(&o.files(1, USAGE)?[0], &["id", "chip", "revisions", "peripheral", "summary", "status", "where"], &[])?;
    let chip = o.need("chip", USAGE)?;
    let from_chip = match (o.one("idcode")?, o.one("ids")?) {
        (None, None) => None,
        (Some(id), Some(table)) => Some(revision_of(table, chip, id)?),
        _ => return Err("--idcode and --ids go together".into()),
    };
    let rev = match (o.one("revision")?, &from_chip) {
        (Some(said), Some(read)) if !said.eq_ignore_ascii_case(read) => return Err(format!("--revision says {said}, and the number of the chip is of revision {read}")),
        (Some(said), _) => said,
        (None, Some(read)) => read.as_str(),
        (None, None) => o.need("revision", USAGE)?,
    };
    let uses: Option<Vec<String>> = o.one("uses")?.map(|u| u.split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect());
    let repo = o.one("repo")?.map(Path::new);
    if uses.as_ref().is_some_and(Vec::is_empty) {
        return Err("--uses is empty: name the peripherals, or leave it out".into());
    }
    let mut lines = vec![];
    // The code is only asked when something may be left out because of it.
    let code = match (repo, &uses) {
        (Some(root), Some(_)) => Some(peripherals_in_code(root)?),
        _ => None,
    };
    let mut seen: Vec<String> = vec![];
    // Chip names of rows that are left out and may still mean this chip.
    let mut near: Vec<&str> = vec![];
    let (mut of_chip, mut rev_named, mut specific, mut apply) = (0, false, false, 0);
    for r in &t.rows {
        let id = t.get(r, "id");
        if id.is_empty() || t.get(r, "chip").is_empty() {
            return Err(format!("{}: line {}: the id and the chip are needed", t.name, r.line));
        }
        let cell = t.get(r, "chip");
        if !cell.eq_ignore_ascii_case(chip) {
            if may_mean(cell, chip) && !near.contains(&cell) {
                near.push(cell);
            }
            continue;
        }
        if seen.iter().any(|s| s == id) {
            return Err(format!("{}: line {}: {id} is there twice for {chip}", t.name, r.line));
        }
        seen.push(id.to_string());
        of_chip += 1;
        let what = format!("Erratum {id}: {}", t.get(r, "summary"));
        let revs = sheet::items(t.get(r, "revisions"));
        if revs.is_empty() {
            lines.push(Line::open(&what, "no revisions are written for it"));
            continue;
        }
        if let Some(x) = revs.iter().find(|x| !x.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')) {
            lines.push(Line::open(&what, format!("the revisions \"{x}\" are not read: write each one, with semicolons between them")));
            continue;
        }
        let named = revs.iter().any(|x| x.eq_ignore_ascii_case(rev));
        rev_named |= named;
        specific |= revs.iter().any(|x| !x.eq_ignore_ascii_case("all"));
        if !named && !revs.iter().any(|x| x.eq_ignore_ascii_case("all")) {
            continue;
        }
        apply += 1;
        let per = t.get(r, "peripheral");
        if uses.as_ref().is_some_and(|u| left_out(u, per)) {
            let held = |note: &str| Line::new(verdict(&what, None, format!("{per} is not in --uses"), None, None, "", Answer::Held), note);
            lines.push(match &code {
                None => held("on your word that the product does not use it"),
                Some((_, unread)) if !unread.is_empty() => Line::open(&what, format!("{per} is not in --uses, and not every source file could be read: {}", unread.join(", "))),
                Some((files, _)) if files.is_empty() => Line::open(&what, format!("{per} is not in --uses, and --repo has no source file of your own to hold that against")),
                Some((files, _)) => {
                    let names = names_of(per);
                    match files.iter().find(|(_, n)| names.iter().any(|x| n.contains(x))) {
                        Some((f, _)) => Line::open(&what, format!("{per} is not in --uses, and {} names it: is it used?", crate::place::shown(f))),
                        None => held("and no source file of your own names it"),
                    }
                }
            });
            continue;
        }
        let (status, at) = (t.get(r, "status"), t.get(r, "where"));
        let held = |ok: bool, found: String, note: &str| Line::new(verdict(&what, None, found, None, None, "", answer(ok)), note);
        lines.push(match status {
            "" | "open" => held(false, format!("applies to revision {rev} and is {}", if status.is_empty() { "not decided" } else { "open" }), ""),
            "not-needed" if at.is_empty() => Line::open(&what, "not-needed without a reason in where"),
            "not-needed" => held(true, format!("not needed: {at}"), "your reason, not checked by Kernel"),
            "done" if at.is_empty() => Line::open(&what, "done without the file in where"),
            "done" => match repo {
                None => Line::open(&what, format!("said to be done in {at}: give --repo to look for it")),
                Some(root) => match inside(root, at).and_then(|p| std::fs::read(&p).map_err(|e| format!("{at}: {e}"))) {
                    Err(e) => held(false, e, ""),
                    Ok(b) => {
                        // The id as a whole word: ES1 is not found in ES12.
                        let text = String::from_utf8_lossy(&b);
                        let found = text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-' || c == '.')).any(|w| w.trim_end_matches('.') == id);
                        held(found, if found { format!("done in {at}, which names {id}") } else { format!("{at} does not name {id}") }, "the record is there; Kernel does not prove that the workaround works")
                    }
                },
            },
            s => Line::open(&what, format!("the status \"{s}\" is not known (done, not-needed, open)")),
        });
    }
    if !near.is_empty() {
        lines.push(Line::open("Chip names", format!("rows for {} were not held against {chip}: if one of them means it, write {chip} in the row", near.join(", "))));
    }
    if of_chip == 0 {
        lines.push(Line::open("Errata", format!("the file has no erratum of {chip}")));
    } else if specific && !rev_named {
        lines.push(Line::open("Revision", format!("no row of {chip} names revision {rev}: is it the sheet that covers this revision, and is the revision written as the sheet writes it?")));
    }
    let out = Out { title: format!("Errata of {chip} revision {rev}"), head: vec![], facts: vec![("errata of the chip".into(), of_chip.to_string()), ("apply to this revision".into(), apply.to_string())], lines, notes: vec!["only the errata typed into the file are held: read the vendor's newest errata sheet".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

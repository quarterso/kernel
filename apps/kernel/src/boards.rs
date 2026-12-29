//! What changed on a KiCad board as a whole. A schematic is often many files, and a part that moved from one sheet to
//! another did not leave the board. So the sheets of one board are put together before two versions are compared.

use std::collections::{BTreeMap, BTreeSet};

use quarter_explain::{Line, Sort, Told};
use quarter_board::kicad::{Drawing, read};
use quarter_board::value::same_value;

use crate::files::Files;
use crate::machine::{Changed, family};

/// Larger drawings are not read, and that is said.
const LARGEST: u64 = 40 << 20;

/// What is said of a changed drawing.
pub enum Said {
    /// What changed on its board, and which chips are still on it.
    Here(Told, BTreeSet<String>),
    /// The board is told at this file.
    With(String),
}

/// One board with all its sheets, or one layout.
#[derive(Default)]
struct Board {
    files: BTreeSet<String>,
    /// Value, footprint, part number, and a mark when it is not fitted, by the name on the board. More than one only when a name was given twice.
    parts: BTreeMap<String, Vec<[String; 4]>>,
    /// What else stands beside each part.
    fields: BTreeMap<String, BTreeMap<String, String>>,
    nets: BTreeSet<String>,
    /// The pads on each net that a person named.
    pads: BTreeMap<String, BTreeSet<String>>,
    refused: Option<String>,
    notes: Vec<String>,
}

pub fn is_drawing(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    (p.ends_with(".kicad_sch") || p.ends_with(".kicad_pcb")) && !p.contains("-backups/") && !p.contains("_autosave-")
}

fn layout(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".kicad_pcb")
}

/// "hw/main.kicad_sch" and "../power.kicad_sch" are "power.kicad_sch".
fn beside(path: &str, sheet: &str) -> String {
    let mut at: Vec<&str> = path.split('/').collect();
    at.pop();
    let sheet = sheet.replace('\\', "/");
    for s in sheet.split('/') {
        match s {
            ".." => _ = at.pop(),
            "." | "" => {}
            s => at.push(s),
        }
    }
    at.join("/")
}

fn boards(files: &Files) -> BTreeMap<String, Board> {
    let mut all: BTreeMap<String, Result<Drawing, String>> = BTreeMap::new();
    files.each(is_drawing, LARGEST, |p, b| {
        let d = if crate::told::is_elsewhere(&b) { Err("the content is in Git LFS, and the history here has only a pointer".into()) } else { String::from_utf8(b).map_err(|_| "it is not plain UTF-8 text".to_string()).and_then(|t| read(&t)) };
        all.insert(p.into(), d);
    });
    for p in files.names().iter().filter(|p| is_drawing(p)) {
        all.entry(p.clone()).or_insert_with(|| Err(format!("it is over {} MB or could not be read", LARGEST >> 20)));
    }
    let sheets = |p: &str| all.get(p).and_then(|d| d.as_ref().ok()).map(|d| d.sheets.iter().map(|s| beside(p, s)).collect::<Vec<_>>()).unwrap_or_default();
    let below: BTreeSet<String> = all.keys().flat_map(|p| sheets(p)).collect();
    let mut out = BTreeMap::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    // Sheets that show each other in a ring have no top, so what is left over begins a board too.
    for top in all.keys().filter(|p| !below.contains(*p)).chain(all.keys()) {
        if seen.contains(top) {
            continue;
        }
        let mut b = Board::default();
        let mut next = vec![top.clone()];
        while let Some(p) = next.pop() {
            if !b.files.insert(p.clone()) {
                b.notes.push(format!("{p} is used more than once on this board. Its parts and nets are counted once."));
                continue;
            }
            match all.get(&p) {
                Some(Ok(d)) => {
                    b.add(d);
                    for s in sheets(&p) {
                        if all.contains_key(&s) { next.push(s) } else { b.refused.get_or_insert(format!("{p} shows the sheet {s}, which is not there")); }
                    }
                }
                Some(Err(e)) => _ = b.refused.get_or_insert(if p == *top { e.clone() } else { format!("its sheet {p} could not be read: {e}") }),
                None => {}
            }
        }
        seen.extend(b.files.iter().cloned());
        b.notes.sort();
        b.notes.dedup();
        out.insert(top.clone(), b);
    }
    out
}

impl Board {
    fn add(&mut self, d: &Drawing) {
        for r in &d.rows[1..] {
            let v = self.parts.entry(r[0].clone()).or_default();
            v.push([r[1].clone(), r[2].clone(), r[3].clone(), if r[4].is_empty() { String::new() } else { UNFITTED.into() }]);
            v.sort();
        }
        self.fields.extend(d.fields.iter().map(|(n, f)| (n.clone(), f.clone())));
        self.nets.extend(d.nets.iter().cloned());
        for p in &d.pads {
            self.pads.entry(p.net.clone()).or_default().insert(format!("{}.{}", p.part, p.pad));
        }
    }

    fn chips(&self) -> BTreeSet<String> {
        self.parts.values().flatten().flat_map(|p| [&p[0], &p[2]]).filter_map(|n| family(n)).collect()
    }
}

const UNFITTED: &str = "marked do not fit (DNP)";

/// More parts than this with the same change of a field are told in one line.
const MANY: usize = 4;

/// Every field of the parts that are on both sides, by its own name. A field that came to many parts at once, or that
/// got the same new value on many, is one line.
fn fields(a: &Board, b: &Board) -> (usize, Vec<Line>) {
    let single = |x: &Board, n: &str| x.parts.get(n).is_some_and(|v| v.len() == 1);
    let mut all: BTreeMap<(&str, &str, &str), Vec<&str>> = BTreeMap::new();
    for (n, x) in a.fields.iter().filter(|(n, _)| single(a, n) && single(b, n)) {
        let Some(y) = b.fields.get(n) else { continue };
        for k in x.keys().chain(y.keys()).collect::<BTreeSet<_>>() {
            let (p, q) = (x.get(k).map_or("", String::as_str), y.get(k).map_or("", String::as_str));
            if p != q {
                all.entry((k, p, q)).or_default().push(n);
            }
        }
    }
    // Each such field with its values, and the parts that have each.
    type Of<'a> = BTreeMap<&'a str, Vec<(&'a str, &'a [&'a str])>>;
    let (mut came, mut went): (Of, Of) = Default::default();
    for ((k, p, q), v) in &all {
        if p.is_empty() { came.entry(k).or_default().push((q, v)) } else if q.is_empty() { went.entry(k).or_default().push((p, v)) }
    }
    let size = |v: &[(&str, &[&str])]| v.iter().map(|x| x.1.len()).sum::<usize>();
    let list = |v: &[&str]| { let mut v = v.to_vec(); v.sort_unstable(); v.join(", ") };
    let (mut count, mut out) = (0, vec![]);
    for (of, sort, word) in [(&came, Sort::Added, "only added"), (&went, Sort::Removed, "only removed")] {
        for (k, v) in of.iter().filter(|(_, v)| size(v) > MANY) {
            count += size(v);
            let said = v.iter().map(|(value, parts)| format!("{value} ({})", list(parts))).collect::<Vec<_>>().join(", ");
            let (before, after) = if sort == Sort::Added { (String::new(), said) } else { (said, String::new()) };
            out.push(Line { sort, what: format!("{} parts", size(v)), field: format!("{k}, {word}"), before, after });
        }
    }
    let told = |k: &str, p: &str, q: &str| (p.is_empty() && size(&came[k]) > MANY) || (q.is_empty() && size(&went[k]) > MANY);
    for ((k, p, q), v) in all.iter().filter(|((k, p, q), _)| !told(k, p, q)) {
        count += v.len();
        if v.len() > MANY {
            out.push(Line { sort: Sort::Changed, what: format!("{} parts", v.len()), field: format!("{k}, of {}", list(v)), before: p.to_string(), after: q.to_string() });
        } else {
            out.extend(v.iter().map(|n| Line { sort: Sort::Changed, what: n.to_string(), field: k.to_string(), before: p.to_string(), after: q.to_string() }));
        }
    }
    (count, out)
}

/// Parts that a schematic and its layout call by the same name and give another value, and how many were compared.
pub struct Layout {
    pub board: String,
    pub layout: String,
    pub compared: usize,
    /// "U3: ICM-42688-P in the schematic, ICM-20602 on the layout"
    pub differ: Vec<String>,
    pub refused: Option<String>,
}

/// Every schematic against the layout that has its name, in one version.
fn against_layouts(is: &BTreeMap<String, Board>) -> Vec<Layout> {
    is.iter().filter(|(n, _)| !layout(n)).filter_map(|(n, a)| {
        let (stem, _) = n.rsplit_once('.')?;
        let (other, b) = is.iter().find(|(o, _)| layout(o) && o.rsplit_once('.').map(|o| o.0) == Some(stem))?;
        let mut l = Layout { board: n.clone(), layout: other.clone(), compared: 0, differ: vec![], refused: a.refused.clone().or(b.refused.clone()) };
        if l.refused.is_none() {
            for (r, x, y) in a.parts.iter().filter_map(|(r, x)| Some((r, &x[..], &b.parts.get(r)?[..]))) {
                let ([x], [y]) = (x, y) else { continue };
                l.compared += 1;
                if !same_value(&x[0], &y[0]) {
                    l.differ.push(format!("{r}: {} in the schematic, {} on the layout", if x[0].is_empty() { "no value" } else { &x[0] }, if y[0].is_empty() { "no value" } else { &y[0] }));
                }
            }
        }
        Some(l)
    }).collect()
}

fn described(p: &[String; 4]) -> String {
    p.iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(", ")
}

/// Everything that is different, and the same in one sentence.
fn compare(a: &Board, b: &Board, layout: bool) -> (String, Vec<Line>) {
    let line = |sort, what: &str, field: &str, before: String, after: String| Line { sort, what: what.into(), field: field.into(), before, after };
    let (mut lines, mut other) = (vec![], vec![]);
    let (mut came, mut went): (Vec<(&String, &[String; 4])>, Vec<_>) = (vec![], vec![]);
    let names: BTreeSet<&String> = a.parts.keys().chain(b.parts.keys()).collect();
    let mut changed = 0;
    for n in names {
        match (a.parts.get(n).map_or(&[][..], Vec::as_slice), b.parts.get(n).map_or(&[][..], Vec::as_slice)) {
            ([x], [y]) => {
                for (i, field) in ["value", "footprint", "part", "do not fit (DNP)"].into_iter().enumerate().filter(|(i, _)| x[*i] != y[*i]) {
                    if i == 0 && same_value(&x[0], &y[0]) {
                        other.push(line(Sort::Look, n, "same value, different format", x[0].clone(), y[0].clone()));
                    } else {
                        changed += 1;
                        let say = |p: &[String; 4]| if i < 3 { p[i].clone() } else if p[3].is_empty() { "not marked".into() } else { "marked".into() };
                        lines.push(line(Sort::Changed, n, field, say(x), say(y)));
                    }
                }
                if x[..3] != y[..3] && x[3] == y[3] && !x[3].is_empty() {
                    other.push(line(Sort::Look, n, "do not fit (DNP)", "marked".into(), "marked".into()));
                }
            }
            (x, y) => {
                // A name that was given twice: what is on both sides is the same part.
                let mut rest = y.to_vec();
                for p in x {
                    match rest.iter().position(|r| r == p) { Some(i) => _ = rest.remove(i), None => went.push((n, p)) }
                }
                came.extend(y.iter().filter(|p| rest.iter().position(|r| r == *p).map(|i| rest.remove(i)).is_some()).map(|p| (n, p)));
            }
        }
    }
    let (new, gone): (Vec<_>, Vec<_>) = (b.nets.difference(&a.nets).collect(), a.nets.difference(&b.nets).collect());
    let mut joined = vec![];
    for (n, x) in &a.pads {
        let Some(y) = b.pads.get(n).filter(|y| *y != x) else { continue };
        let list = |v: Vec<&String>| v.into_iter().cloned().collect::<Vec<_>>().join(", ");
        let (left, came) = (list(x.difference(y).collect()), list(y.difference(x).collect()));
        let or = |s: String, none: &str| if s.is_empty() { none.into() } else { s };
        let stayed = match x.intersection(y).count() { 1 => "1 other stayed".to_string(), n => format!("{n} others stayed") };
        joined.push(line(Sort::Changed, n, &format!("pins that left or joined ({stayed})"), or(left, "none left"), or(came, "none joined")));
    }
    let (more, others) = fields(a, b);
    let said: Vec<String> = [(changed, "change to a part", "changes to parts"), (more, "change to another field", "changes to other fields"), (came.len(), "part added", "parts added"), (went.len(), "part removed", "parts removed"), (new.len(), "net name added", "net names added"), (gone.len(), "net name removed", "net names removed"), (joined.len(), "net joins other pins", "nets join other pins")]
        .iter().filter(|x| x.0 > 0).map(|(n, one, many)| format!("{n} {}", if *n == 1 { one } else { many })).collect();
    lines.extend(came.iter().map(|(n, p)| line(Sort::Added, n, "", String::new(), described(p))));
    lines.extend(went.iter().map(|(n, p)| line(Sort::Removed, n, "", described(p), String::new())));
    // Never empty: that would read as a net with no pins. The wires of a schematic are not followed.
    let pins = |b: &Board, n: &str| if !layout { "pins not checked".into() } else { b.pads.get(n).filter(|p| !p.is_empty()).map_or("no pins".into(), |p| p.iter().cloned().collect::<Vec<_>>().join(", ")) };
    let net = if layout { "net" } else { "net name" };
    lines.extend(new.iter().map(|n| line(Sort::Added, n, net, String::new(), pins(b, n))));
    lines.extend(gone.iter().map(|n| line(Sort::Removed, n, net, pins(a, n), String::new())));
    lines.extend(joined);
    lines.extend(others);
    lines.extend(other);
    (if said.is_empty() { "Same parts, fields and net names. Something else in the drawing changed".into() } else { said.join(", ") }, lines)
}

/// What is said of every changed drawing among `changed`.
pub fn told(before: &Files, after: &Files, changed: &[Changed]) -> (BTreeMap<String, Said>, Vec<Layout>) {
    let mut out: BTreeMap<String, Said> = BTreeMap::new();
    let drawn: BTreeSet<&str> = changed.iter().map(|c| c.path.as_str()).filter(|p| is_drawing(p)).collect();
    if drawn.is_empty() {
        return (out, vec![]);
    }
    let (mut was, is) = (boards(before), boards(after));
    let nothing = Board::default();
    for (name, b) in &is {
        let mut notes = vec![];
        // A board whose file has a new name, when it is the only one that went and the only one that came.
        let a = was.remove(name).or_else(|| {
            let same = |p: &&String| layout(p) == layout(name);
            let went: Vec<String> = was.keys().filter(same).filter(|p| !is.contains_key(*p)).cloned().collect();
            let came = is.keys().filter(same).filter(|p| !before.has(p)).count();
            let old = went.first().filter(|_| went.len() == 1 && came == 1 && !before.has(name))?.clone();
            notes.push(format!("Compared with {old}. That file was removed, and this is the only one added."));
            was.remove(&old)
        });
        tell(&mut out, &drawn, name, a.as_ref().unwrap_or(&nothing), b, notes);
    }
    for (name, a) in was.iter().filter(|(n, _)| !is.contains_key(*n)) {
        // It became a sheet of another board: its parts are told there.
        match is.iter().find(|(_, b)| b.files.contains(name)) {
            Some((top, _)) if drawn.contains(name.as_str()) => _ = out.entry(name.clone()).or_insert(Said::With(top.clone())),
            Some(_) => {}
            None => tell(&mut out, &drawn, name, a, &nothing, vec![]),
        }
    }
    (out, against_layouts(&is))
}

fn tell(out: &mut BTreeMap<String, Said>, drawn: &BTreeSet<&str>, name: &str, a: &Board, b: &Board, notes: Vec<String>) {
    let here: Vec<&str> = a.files.union(&b.files).map(String::as_str).filter(|f| drawn.contains(f)).collect();
    let free = |p: &&&str| !matches!(out.get(**p), Some(Said::Here(..)));
    let Some(holder) = here.iter().find(|p| **p == name).or_else(|| here.iter().find(free)).map(|p| p.to_string()) else { return };
    let mut not_checked = notes;
    let refused = [&a.refused, &b.refused].into_iter().zip(["before", "after"]).find_map(|(r, when)| r.as_ref().map(|r| format!("{when}, {r}")));
    let (headline, lines) = if refused.is_some() { Default::default() } else { compare(a, b, layout(name)) };
    if refused.is_none() {
        not_checked.extend(a.notes.iter().chain(&b.notes).cloned().collect::<BTreeSet<_>>());
        for (n, _) in a.parts.iter().chain(&b.parts).filter(|(n, _)| n.ends_with('?')).collect::<BTreeMap<_, _>>() {
            not_checked.push(format!("Parts named {n} have no number yet, so they cannot be distinguished. Annotate the schematic."));
        }
        let marked = |x: &Board| x.parts.values().flatten().any(|p| !p[3].is_empty());
        if layout(name) && !a.parts.is_empty() && marked(b) && !marked(a) {
            not_checked.push("No part was marked do not fit (DNP) in the layout before. A layout from an older KiCad may not support the mark. Check the schematic to see whether it is new.".into());
        }
        not_checked.push(if layout(name) { "Positions of parts and tracks, zones, layers, design rules and unnamed nets were not compared.".into() } else { "The pins that the wires connect, and the drawing of the symbols, were not compared.".into() });
    }
    for p in here.iter().filter(|p| **p != holder) {
        out.entry(p.to_string()).or_insert(Said::With(holder.clone()));
    }
    let told = Told { by: "Voltage".into(), file: if layout(name) { "circuit board" } else { "schematic" }.into(), headline, lines, more: 0, not_checked, refused };
    if let Some(Said::Here(first, chips)) = out.get_mut(&holder) {
        // One sheet in two boards.
        first.not_checked.push(format!("{name} also uses this sheet. Changes are not shown separately for it."));
        chips.extend(b.chips());
        return;
    }
    out.insert(holder, Said::Here(told, b.chips()));
}

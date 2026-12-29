//! The review of changes over every discipline. A change rarely stays in one file: a sensor is swapped on the board, and the
//! firmware still talks to the old one. Each app's engine tells its own files; here they are put beside each other,
//! and what one of them says is looked for in all the others.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use quarter_explain::{Sort, Told};
use quarter_link::{Kind, kind_of};
use quarter_shell::theme::AppId;
use serde::Serialize;

use crate::boards::{self, Said};
use crate::files::{Files, MOST};
use crate::told::{self, Since};

/// A changed file, as the app that knows it tells it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Piece {
    pub path: String,
    /// Added, changed or deleted.
    pub state: &'static str,
    pub kind: Option<&'static str>,
    /// The earlier file that a new one was compared with.
    pub against: Option<String>,
    pub told: Option<Told>,
    /// The file where the changes of this one are told: the top sheet of a board, for one of its other sheets.
    pub with: Option<String>,
    /// Chips that are on the board all the same. A question about one of them would be a false alarm.
    #[serde(skip)]
    pub still: BTreeSet<String>,
}

/// The files of one discipline.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Part {
    #[serde(skip)]
    pub app: AppId,
    pub name: &'static str,
    pub pieces: Vec<Piece>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Place {
    pub path: String,
    /// From 1. 0 is the file as a whole.
    pub line: usize,
    pub text: String,
}

impl Place {
    /// "fw/imu.c:12"
    pub fn at(&self) -> String {
        if self.line == 0 { self.path.clone() } else { format!("{}:{}", self.path, self.line) }
    }
}

/// Something that two files of the machine say differently, or that one of them should say and does not.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Finding {
    pub title: String,
    pub detail: String,
    /// The file that made it worth asking.
    pub from: String,
    pub places: Vec<Place>,
    /// Files, or settings, that are not in `places`.
    pub more: usize,
    /// Of the title, the detail and every place with its words, also those behind `more`. An acceptance is for this and
    /// not for the title. Line numbers are not in it: they move when something else in the file changes.
    pub mark: String,
    /// The name under which an acceptance is kept. It stays when the words that are shown get better, and so does `mark`:
    /// otherwise every accepted finding would be open again after an update.
    #[serde(skip)]
    pub(crate) name: String,
}

impl Finding {
    /// With all its places. The first few are shown. The title and the detail are also what an acceptance is kept under, so
    /// these words never change here. `shown` gives better ones.
    fn new(title: String, detail: String, from: String, all: Vec<Place>, seen: &str) -> Finding {
        let mut words = format!("{title}\0{detail}\0{seen}\0");
        all.iter().for_each(|p| words += &format!("{}\0{}\0", p.path, p.text));
        let mark = quarter_report::sha256(words.as_bytes())[..32].to_string();
        let more = all.len().saturating_sub(PLACES);
        Finding { name: title.clone(), title, detail, from, places: all.into_iter().take(PLACES).collect(), more, mark }
    }

    fn shown(self, title: String, detail: String) -> Finding {
        Finding { title, detail, ..self }
    }

    pub fn key(&self) -> &str {
        if self.name.is_empty() { &self.title } else { &self.name }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Machine {
    pub parts: Vec<Part>,
    /// Projects of their own inside this one, with their commits before and after.
    pub inner: Vec<crate::release::Inner>,
    pub findings: Vec<Finding>,
    /// What is worth knowing and asks for nothing: a list of changes that names the part it says was replaced.
    pub notes: Vec<String>,
    /// What was looked at, and what was not. Always shown: silence would read as "all is well".
    pub checked: Vec<String>,
    pub not_checked: Vec<String>,
}

/// The state of a file of which nobody can say whether it changed.
pub const UNREAD: &str = "not checked";

/// A changed file and how: the caller knows it from the checkpoint or from Git.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub path: String,
    pub state: &'static str,
}

/// What Git sees changed since the last commit.
pub fn since_commit(s: &crate::git::Status) -> Vec<Changed> {
    use crate::git::Mark;
    let state = |f: &crate::git::Changed| match f.open.or(f.staged) {
        Some(Mark::Added | Mark::Untracked) => "added",
        Some(Mark::Deleted) => "deleted",
        _ => "changed",
    };
    s.files.iter().map(|f| Changed { path: f.path.clone(), state: state(f) }).collect()
}

/// Files above this are not searched for names.
const LARGEST: u64 = 1024 * 1024;
const PLACES: usize = 6;

impl Machine {
    /// Whether there is more to it than code.
    pub fn is_more_than_code(&self) -> bool {
        self.parts.iter().any(|p| p.app != AppId::Kernel)
    }
}

fn part_name(a: AppId) -> &'static str {
    match a {
        AppId::Kernel => "Code",
        AppId::Voltage => "Board",
        AppId::Pilot => "Flight",
        AppId::Statics => "Frame",
        AppId::Entropy => "Test data",
        AppId::Control => "Control",
        AppId::Wave => "Optics",
        AppId::Hub => "Other",
    }
}

/// Puts the changed files of a span side by side and looks for what does not fit together.
pub fn review(root: &Path, changed: &[Changed], from: &Since, to: Option<&Since>) -> Machine {
    let mut parts: BTreeMap<usize, Part> = BTreeMap::new();
    let mut unread = vec![];
    let mut open = |at: Option<&Since>, when: &str| Files::of(root, at).unwrap_or_else(|e| {
        unread.push(format!("Could not read the project {when}, so names were not searched for and boards were not compared: {e}"));
        Files::none()
    });
    let index = open(to, "after the change");
    let (mut drawn, mut layouts) = (BTreeMap::new(), vec![]);
    if changed.iter().any(|f| boards::is_drawing(&f.path)) {
        let before = open(Some(from), "before the change");
        if unread.is_empty() {
            (drawn, layouts) = boards::told(&before, &index, changed);
        }
    }
    for f in changed {
        let full = root.join(&f.path);
        // Only these need a look inside to know what they are.
        let inside = [".csv", ".tsv", ".part", ".obj", ".asc", ".bag"].iter().any(|e| f.path.to_ascii_lowercase().ends_with(e));
        let head = if inside { index.head(&f.path) } else { vec![] };
        let kind = kind_of(Path::new(&f.path), &head);
        let app = kind.map_or(AppId::Kernel, Kind::app);
        let mut told = (f.state == "changed").then(|| told::told(root, &f.path, from, to)).flatten();
        let mut beside = None;
        // A new flight or run says little alone. The one before it, in the same folder, is what to hold it against.
        if f.state == "added" && to.is_none() && matches!(kind, Some(Kind::FlightLog | Kind::Metrics | Kind::Capture)) {
            beside = the_one_before(root, &f.path, kind);
            told = beside.as_ref().and_then(|b| quarter_explain::explain(Path::new(&f.path), &small(&root.join(b))?, &small(&full)?));
        }
        let (mut with, mut still) = (None, BTreeSet::new());
        match drawn.remove(&f.path) {
            Some(Said::Here(t, chips)) => (told, still) = (Some(t), chips),
            Some(Said::With(top)) => (told, with) = (None, Some(top)),
            None => {}
        }
        let order = AppId::ALL.iter().position(|a| *a == app).unwrap_or(9);
        let part = parts.entry(order).or_insert_with(|| Part { app, name: part_name(app), pieces: vec![] });
        part.pieces.push(Piece { path: f.path.clone(), state: f.state, against: beside.filter(|_| told.is_some()), kind: kind.map(Kind::name), told, with, still });
    }
    let mut m = Machine { parts: parts.into_values().collect(), ..Machine::default() };
    m.not_checked.append(&mut unread);
    let (ask, unasked) = questions(&m);
    let boards = m.parts.iter().any(|p| matches!(p.app, AppId::Voltage | AppId::Statics));
    let (looked, left) = look(&index, &ask, &mut m);
    let mut checked = if ask.is_empty() { "No names were searched for in the other files.".to_string() } else {
        let names: Vec<&str> = ask.iter().map(|q| q.shown.as_str()).collect();
        format!("Searched for {} in {looked} other text files.", names.join(", "))
    };
    if !unasked.is_empty() {
        checked += &format!(" Not searched for: {unasked}.");
        m.not_checked.push(format!("Removed from a board or a BOM, or replaced, but not searched for in the other files, because the names are too generic: {unasked}."));
    }
    if boards {
        m.checked.push(checked);
    }
    if !ask.is_empty() {
        m.checked.push("Not searched for names: pictures, archives, programs, models, libraries, layouts and other files that are not written by hand.".into());
        if index.is_capped() {
            m.not_checked.push(format!("This project has more than {MOST} files. The rest were not searched."));
        }
        if !left.is_empty() {
            m.not_checked.push(format!("Not searched for the names of parts and nets, because they are over 1 MB or could not be read: {}.", left.join(", ")));
        }
    }
    against_layouts(layouts, &mut m);
    let unseen = crate::release::unseen(root, from, to);
    let inner = !unseen.inner.is_empty();
    m.inner = unseen.inner;
    m.not_checked.extend(unseen.words);
    settings(&index, &mut m);
    evidence(&index, &mut m);
    pins(&index, &mut m);
    let moved = |f: &dyn Fn(&Piece) -> bool, a: AppId| m.parts.iter().filter(|p| p.app == a).flat_map(|p| &p.pieces).any(f);
    if moved(&|p| boards::is_drawing(&p.path), AppId::Voltage) && !moved(&|p| is_code(&p.path), AppId::Kernel) && !inner && index.names().iter().any(|p| is_code(p)) {
        m.not_checked.push("The board changed but no code did. Whether the firmware still matches the board was not checked.".into());
    }
    for p in m.parts.iter().flat_map(|p| &p.pieces) {
        match (&p.told, p.kind) {
            (Some(t), _) => {
                let side = |r: &str| [(" in file a", " in the file before"), (" in file b", " in the file after")].iter().find_map(|(a, b)| Some(format!("{}{b}", r.strip_suffix(a)?))).unwrap_or_else(|| r.to_string());
                m.not_checked.extend(t.refused.iter().map(|r| format!("{}: not compared, because {}.", p.path, side(r))));
                m.not_checked.extend(t.not_checked.iter().map(|n| format!("{}: {n}", p.path)));
            }
            (None, _) if p.state == UNREAD => m.not_checked.push(format!("{}: not compared. One of its two versions could not be read, or the time limit was reached.", p.path)),
            (None, Some(kind)) if p.state == "changed" && p.with.is_none() => m.not_checked.push(format!("{}: this {kind} changed. Comparing this file type is not supported yet.", p.path)),
            _ => {}
        }
    }
    m
}

/// A layout that has another part than its schematic is made with the wrong one.
fn against_layouts(all: Vec<boards::Layout>, m: &mut Machine) {
    for l in all {
        if let Some(e) = l.refused {
            m.not_checked.push(format!("{} and its layout {} were not compared with each other: {e}.", l.board, l.layout));
        } else if l.differ.is_empty() {
            m.checked.push(format!("The {} parts in both {} and its layout have the same values.", l.compared, l.board));
        } else {
            let n = l.differ.len();
            let better = format!("{n} {} a different value in the layout than in the schematic {}", if n == 1 { "part has" } else { "parts have" }, l.board);
            let title = format!("{n} {} another value on the layout than in the schematic {}", if n == 1 { "part has" } else { "parts have" }, l.board);
            m.findings.push(Finding::new(title, format!("{} was not made from the schematic as it is.", l.layout), l.board, l.differ.into_iter().map(|text| Place { path: l.layout.clone(), line: 0, text }).collect(), "").shown(better, format!("{} does not match the current schematic.", l.layout)));
        }
    }
}

fn small(p: &Path) -> Option<Vec<u8>> {
    (p.metadata().ok()?.len() <= quarter_explain::LARGEST as u64).then(|| std::fs::read(p).ok()).flatten()
}

/// The file of the same kind that comes right before this one by name in its folder: flight-011 for flight-012.
fn the_one_before(root: &Path, path: &str, kind: Option<Kind>) -> Option<String> {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let ext = Path::new(name).extension()?.to_os_string();
    let mut names: Vec<String> = std::fs::read_dir(root.join(dir)).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.as_str() < name && Path::new(n).extension() == Some(&ext)).collect();
    names.sort();
    names.into_iter().rev().take(5).map(|n| if dir.is_empty() { n } else { format!("{dir}/{n}") }).find(|p| told::known(&root.join(p)) == kind)
}

/// A name that left the machine in one file, and may still be in others.
struct Question {
    shown: String,
    /// How it is looked for: small letters and digits only.
    key: String,
    now: Option<String>,
    from: String,
    what: &'static str,
}

/// The part of a part number that code writes: "ICM-42688-P" is icm42688, "STM32F405RGT6" is stm32f405. `None` for a
/// value such as 100nF or 10k, which says nothing about which part it is.
pub(crate) fn family(name: &str) -> Option<String> {
    let first = name.split([',', ' ', '/']).next().unwrap_or_default();
    let key: Vec<char> = first.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
    let letters = key.iter().take_while(|c| c.is_ascii_alphabetic()).count();
    if letters < 2 {
        return common(&key).or_else(|| mixed(first, &key));
    }
    // Letters and digits take turns. The last digits with at least three in a row end the name; a package code after
    // them is the buyer's matter.
    let (mut end, mut run) = (0, 0);
    for (i, c) in key.iter().enumerate() {
        run = if c.is_ascii_digit() { run + 1 } else { 0 };
        if run >= 3 {
            end = i + 1;
        }
    }
    if end >= 5 { Some(key[..end].iter().collect()) } else { mixed(first, &key) }
}

/// Letters, digits, letters, digits: W25Q128JVSIQ, DS18B20, UA78M33CKCS. Not Conn_01x04, R_0402_1005Metric or M3x10.
fn mixed(first: &str, key: &[char]) -> Option<String> {
    let (mut at, mut runs) = (0, [0; 4]);
    for (i, n) in runs.iter_mut().enumerate() {
        *n = key[at..].iter().take_while(|c| if i % 2 == 0 { c.is_ascii_alphabetic() } else { c.is_ascii_digit() }).count();
        at += *n;
    }
    let size = runs[2] == 1 && key.get(runs[0] + runs[1]) == Some(&'x');
    (runs.iter().all(|n| *n > 0) && runs[0] <= 4 && runs[1] + runs[3] >= 3 && !size && !first.contains('_')).then(|| key[..at].iter().collect())
}

/// The same for a part with a name on the board. Of a chip, one letter and four digits are enough: A4988 as U2.
fn family_of(part: &str, name: &str) -> Option<String> {
    let key: Vec<char> = name.split([',', ' ', '/']).next().unwrap_or_default().chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
    let chip = ["U", "IC"].iter().any(|p| part.strip_prefix(p).is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit())));
    family(name).or_else(|| (chip && key.len() >= 5 && key[0].is_ascii_alphabetic() && key[1..5].iter().all(char::is_ascii_digit)).then(|| key[..5].iter().collect()))
}

/// Names that begin with a digit are mostly values. These are not: logic chips such as 74LS07 and 74HC595D, and diodes and
/// transistors such as 1N4148 and 2N7002.
fn common(key: &[char]) -> Option<String> {
    let run = |from: usize, f: fn(&char) -> bool| key[from..].iter().take_while(|c| f(c)).count();
    let digits = run(0, char::is_ascii_digit);
    let letters = run(digits, char::is_ascii_alphabetic);
    let number = run(digits + letters, char::is_ascii_digit);
    let logic = matches!(key, ['5' | '7', '4', ..]) && digits == 2 && (1..=5).contains(&letters) && number >= 2;
    let diode = matches!(key, ['1'..='3', 'n', ..]) && letters == 1 && number >= 4;
    (logic || diode).then(|| key[..digits + letters + number].iter().collect())
}

/// The name of a net as a schematic or a layout has it. Of a schematic the pins are not known.
pub(crate) fn is_net(field: &str) -> bool {
    matches!(field, "net" | "net name")
}

/// What to look for, and in words what was left out of it.
fn questions(m: &Machine) -> (Vec<Question>, String) {
    let mut out: Vec<Question> = vec![];
    // Each plain name with the parts that had it, nets, and values such as 10k.
    let (mut plain, mut nets, mut values) = (BTreeMap::<String, BTreeSet<String>>::new(), BTreeSet::new(), BTreeSet::new());
    let mut still_there = BTreeMap::<String, BTreeSet<String>>::new();
    for p in m.parts.iter().filter(|p| matches!(p.app, AppId::Voltage | AppId::Statics)).flat_map(|p| &p.pieces) {
        let Some(t) = &p.told else { continue };
        // The plain lines of a file whose app is not installed say nothing of parts or nets, so nothing is asked of them.
        let told: Vec<&quarter_explain::Line> = t.lines.iter().filter(|l| l.field != quarter_explain::PLAIN).collect();
        // A part that only moved to another place on the board did not leave it.
        let mut still: Vec<String> = told.iter().filter(|l| l.sort != Sort::Removed).filter_map(|l| family_of(&l.what, &l.after)).collect();
        still.extend(p.still.iter().cloned());
        for l in told {
            if l.sort == Sort::Removed && is_net(&l.field) {
                let key: String = l.what.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
                // "SDA" and "EN" are in every driver. A name with two parts is this board's own.
                if key.len() < 5 || !l.what.contains(['_', '-', '.']) {
                    nets.insert(l.what.clone());
                } else if !out.iter().any(|q| q.key == key) {
                    out.push(Question { shown: l.what.clone(), key, now: None, from: p.path.clone(), what: "net" });
                }
            } else if matches!(l.sort, Sort::Changed | Sort::Removed) && matches!(l.field.as_str(), "value" | "part" | "") && !l.before.is_empty() {
                let shown = l.before.split(',').next().unwrap_or_default().trim().to_string();
                let Some(key) = family_of(&l.what, &l.before) else {
                    if quarter_board::value::parse_eng(&shown).is_some() { values.insert((p.path.clone(), l.what.clone(), shown)); } else { plain.entry(shown).or_default().insert(l.what.clone()); }
                    continue;
                };
                if still.iter().any(|s| s.starts_with(&key) || key.starts_with(s.as_str())) {
                    still_there.entry(shown).or_default().insert(l.what.clone());
                    continue;
                }
                let now = (l.sort == Sort::Changed).then(|| l.after.clone());
                if !out.iter().any(|q| q.key == key) {
                    out.push(Question { shown, key, now, from: p.path.clone(), what: "part" });
                }
            }
        }
    }
    let list = |v: &BTreeMap<String, BTreeSet<String>>| v.iter().map(|(n, of)| format!("{n} ({})", of.iter().cloned().collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join(", ");
    let mut said = vec![];
    if !plain.is_empty() {
        said.push(list(&plain));
    }
    if !nets.is_empty() {
        said.push(format!("the {} {}", if nets.len() == 1 { "net" } else { "nets" }, nets.into_iter().collect::<Vec<_>>().join(", ")));
    }
    // The same part in a schematic and on its layout is one.
    let values: BTreeSet<(String, String)> = values.into_iter().map(|(_, r, v)| (r, v)).collect();
    if let Some((_, first)) = values.first() {
        said.push(if values.len() == 1 { format!("1 plain value, {first}") } else { format!("{} plain values such as {first}", values.len()) });
    }
    if !still_there.is_empty() {
        said.push(format!("{}, which other parts on the board still are", list(&still_there)));
    }
    (out, said.join("; "))
}

/// Text files of the project that a person writes: what a search for a name is worth looking through.
fn is_text(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    !matches!(
        ext,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "svg" | "pdf" | "zip" | "gz" | "bin" | "elf" | "hex" | "o" | "a" | "so" | "dll" | "exe" | "ulg" | "step" | "stp" | "stl" | "3mf" | "lock" | "sum" | "map" | "woff" | "woff2" | "ttf" | "db" | "sqlite" | "parquet" | "vcd" | "fst" | "kicad_pcb" | "kicad_sym" | "kicad_mod" | "lib" | "dcm" | "gbr" | "drl"
    ) && !name.ends_with(".min.js")
        && name != "package-lock.json"
}

/// Looks for every question's name in the other files, whatever is between its letters: ICM-20602, icm20602, ICM_20602.
/// Gives how many files were searched, and which were not.
fn look(files: &Files, ask: &[Question], m: &mut Machine) -> (usize, Vec<String>) {
    if ask.is_empty() {
        return (0, vec![]);
    }
    // Every line that has the name, whatever else is shown of it.
    let mut seen: Vec<String> = vec![String::new(); ask.len()];
    // For each question: the first place in each file with how many there are, and whether the new name is anywhere.
    let mut hits: Vec<(Vec<(Place, usize)>, bool)> = ask.iter().map(|_| (vec![], false)).collect();
    // Whether every place only tells of the change: it is in a list of changes, or its line names the new part too.
    let mut told = vec![true; ask.len()];
    let new: Vec<Option<String>> = ask.iter().map(|q| q.now.as_deref().and_then(family)).collect();
    let mut looked = 0;
    let left = files.each(is_text, LARGEST, |path, bytes| {
        let text = crate::files::words(&bytes);
        looked += 1;
        for (n, line) in text.lines().enumerate() {
            let plain: String = line.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
            for (i, q) in ask.iter().enumerate() {
                hits[i].1 |= new[i].as_ref().is_some_and(|k| plain.contains(k.as_str())) && path != q.from;
                if path == q.from || !plain.contains(q.key.as_str()) || (q.what == "net" && !whole(line, &q.shown)) {
                    continue;
                }
                told[i] &= is_prose(path) && (is_changelog(path) || new[i].as_ref().is_some_and(|k| plain.contains(k.as_str())));
                seen[i] += &format!("{path}\0{}\0", line.trim());
                match hits[i].0.last_mut().filter(|(p, _)| p.path == path) {
                    Some((_, n)) => *n += 1,
                    None => hits[i].0.push((Place { path: path.into(), line: n + 1, text: line.trim().chars().take(160).collect() }, 1)),
                }
            }
        }
    });
    for (((q, (mut found, new_is_there)), seen), told) in ask.iter().zip(hits).zip(seen).zip(told) {
        if found.is_empty() {
            continue;
        }
        let n = if found.len() == 1 { "1 other file".to_string() } else { format!("{} other files", found.len()) };
        // Code that talks to the old part breaks. A document that names it is only out of date.
        found.sort_by_key(|(p, _)| if is_code(&p.path) { 0 } else if is_prose(&p.path) { 2 } else { 1 });
        let only_prose = found.iter().all(|(p, _)| is_prose(&p.path));
        let places: Vec<Place> = found.into_iter().map(|(p, n)| Place { text: if n > 1 { format!("{}   ({n} lines)", p.text) } else { p.text }, ..p }).collect();
        let detail = match (&q.now, q.what) {
            (_, "net") => format!("{} has no net of this name any more.", q.from),
            (Some(now), _) if new_is_there => format!("{} has {now} in its place, which is named elsewhere too.", q.from),
            (Some(now), _) => format!("{} has {now} in its place, which no other file names.", q.from),
            (None, _) => format!("It is gone from {}.", q.from),
        };
        let detail = if only_prose { format!("{detail} Only documents name it, and no code.") } else { detail };
        let documents = if places.len() == 1 { "1 document".to_string() } else { format!("{} documents", places.len()) };
        let change = match (&q.now, q.what) {
            (_, "net") => format!("This net name was removed from {}.", q.from),
            (Some(now), _) => format!("Replaced by {now} in {}.", q.from),
            (None, _) => format!("Removed from {}.", q.from),
        };
        if told {
            let change = match (&q.now, q.what) {
                (_, "net") => format!("The net name {} was removed from {}.", q.shown, q.from),
                (Some(now), _) => format!("{} was replaced by {now} in {}.", q.shown, q.from),
                (None, _) => format!("{} was removed from {}.", q.shown, q.from),
            };
            let at = places.iter().take(PLACES).map(Place::at).collect::<Vec<_>>().join(", ");
            let more = if places.len() > PLACES { format!(" and {} more", places.len() - PLACES) } else { String::new() };
            m.notes.push(format!("{change} The old name is still in {documents}: {at}{more}. No code file that was searched names it."));
            continue;
        }
        let (title, change) = if only_prose { (format!("{} is still named in {documents}", q.shown), format!("{change} Check whether {} out of date.", if places.len() == 1 { "it is" } else { "they are" })) } else { (format!("{} is still named in {n}", q.shown), change) };
        m.findings.push(Finding::new(format!("{} is still named in {n}", q.shown), detail, q.from.clone(), places, &seen).shown(title, change));
    }
    (looked, left)
}

/// Whether a name stands by itself in a line, whatever case it is in. Code in camelCase names the net IMU_CS as
/// `imuCs` or `kImuCsPin`: where a small letter is followed by a large one, a new word begins.
fn whole(line: &str, name: &str) -> bool {
    let mut split = String::with_capacity(line.len() + 8);
    let mut before = ' ';
    for c in line.chars() {
        if c.is_ascii_uppercase() && before.is_ascii_lowercase() {
            split.push('_');
        }
        split.push(c);
        before = c;
    }
    let (l, n) = (split.to_ascii_lowercase(), name.to_ascii_lowercase().replace(['-', '.'], "_"));
    let l = l.replace(['-', '.'], "_");
    let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    l.match_indices(&n).any(|(i, _)| !word(l[..i].chars().next_back()) && !word(l[i + n.len()..].chars().next()))
}

/// Settings of the vehicle that the project writes down: QGroundControl's and PX4's parameter files.
pub(crate) fn written_settings(path: &str, text: &str) -> Option<BTreeMap<String, (f64, usize)>> {
    let name = path.to_ascii_lowercase();
    if !name.ends_with(".params") && !name.ends_with(".param") && !name.ends_with(".parm") {
        return None;
    }
    let mut out = BTreeMap::new();
    for (i, l) in text.lines().enumerate().filter(|(_, l)| !l.starts_with('#')) {
        let w: Vec<&str> = l.split(['\t', ',', ' ']).filter(|w| !w.is_empty()).collect();
        // "1 1 MC_ROLL_P 6.5 9" from QGroundControl, or "MC_ROLL_P,6.5" from Mission Planner.
        let pair = match w[..] {
            [_, _, n, v, _] => Some((n, v)),
            [n, v] => Some((n, v)),
            _ => None,
        };
        if let Some((n, v)) = pair.and_then(|(n, v)| Some((n, v.parse::<f64>().ok()?))) {
            out.insert(n.to_string(), (v, i + 1));
        }
    }
    (!out.is_empty()).then_some(out)
}

/// A setting written down and the one flown are the same, up to the six digits that a flight log keeps (it stores
/// 32-bit numbers). The difference is measured against the size of the values: 0.00004 and 0.00012 differ, however
/// small both are.
fn same_setting(written: f64, flown: f64) -> bool {
    (flown - written).abs() <= (1e-6 * written.abs().max(flown.abs())).max(1e-12)
}

/// A flown value with its own digits: as the log's 32-bit number when that is what it is, never rounded away.
pub(crate) fn flown_value(f: f64) -> String {
    if (f as f32) as f64 == f { format!("{}", f as f32) } else { format!("{f}") }
}

/// The newest flight that came with the change, against the settings the project writes down.
fn settings(files: &Files, m: &mut Machine) {
    let Some(log) = m.parts.iter().filter(|p| p.app == AppId::Pilot).flat_map(|p| &p.pieces).rev().find(|p| p.state != "deleted" && p.path.to_ascii_lowercase().ends_with(".ulg")).map(|p| p.path.clone()) else { return };
    let Some(bytes) = files.read(&log, quarter_explain::LARGEST as u64) else { return };
    // Pilot reads the settings a flight was flown with. Without it, that is said, and nothing is compared.
    let flown = match quarter_explain::flight_params(&bytes, quarter_link::cards_dir().as_deref()) {
        Ok(p) if !p.is_empty() => p,
        Ok(_) => return,
        Err(why) => {
            if files.names().iter().any(|p| p.to_ascii_lowercase().contains(".par")) {
                m.not_checked.push(format!("The settings in {log} were not held against the settings files: {why}."));
            }
            return;
        }
    };
    for path in files.names().iter().filter(|p| p.to_ascii_lowercase().contains(".par")) {
        let Some(wrote) = files.text(path, LARGEST).and_then(|t| written_settings(path, &t)) else { continue };
        let (mut places, mut same) = (vec![], 0);
        for (name, (v, line)) in &wrote {
            let Some(f) = flown.get(name) else { continue };
            if same_setting(*v, *f) {
                same += 1;
            } else {
                places.push(Place { path: path.clone(), line: *line, text: format!("{name}: {v} here, {} in the flight", flown_value(*f)) });
            }
        }
        if places.is_empty() {
            if same > 0 {
                m.checked.push(format!("The {same} settings in both {log} and {path} have the same values."));
            }
            continue;
        }
        let n = places.len();
        m.findings.push(Finding::new(format!("The flight used {n} {} than {path} says", if n == 1 { "other setting" } else { "other settings" }), format!("{log} has the settings that were really flown."), log.clone(), places, "").shown(format!("{n} {} in the flight {} from {path}", if n == 1 { "setting" } else { "settings" }, if n == 1 { "differs" } else { "differ" }), format!("{log} has the settings used in the flight.")));
    }
}

/// A number in the code against the pin that its net has on the board, whenever one of the two changed.
fn pins(files: &Files, m: &mut Machine) {
    if !m.parts.iter().any(|p| matches!(p.app, AppId::Voltage | AppId::Kernel)) {
        return;
    }
    let known = crate::known::Known::read(files);
    // A board that could not be read has pins that nobody looked at. Its pins in the code are not checked, and never pass.
    if !known.unread.is_empty() && files.names().iter().any(|p| is_code(p)) {
        let n = known.unread.len();
        m.not_checked.push(format!("Pin numbers in the code were not checked against {}, because {} could not be read.", known.unread.join(", "), if n == 1 { "it" } else { "they" }));
    }
    let (wrong, right, left, unsure) = known.pins(files);
    if !left.is_empty() {
        m.not_checked.push(format!("Pin numbers were not checked in code files over 1 MB or that could not be read: {}.", left.join(", ")));
    }
    if !unsure.is_empty() {
        let n = unsure.len();
        let more = if n > 8 { format!("; and {} more", n - 8) } else { String::new() };
        m.not_checked.push(format!("{n} {} in the code {} not checked against the board: {}{more}.", if n == 1 { "pin" } else { "pins" }, if n == 1 { "was" } else { "were" }, unsure.iter().take(8).cloned().collect::<Vec<_>>().join("; ")));
    }
    if !wrong.is_empty() {
        let n = wrong.len();
        m.findings.push(Finding::new(format!("{n} {} in the code {} another number than on the board", if n == 1 { "pin" } else { "pins" }, if n == 1 { "has" } else { "have" }), "The name is the same, and the number is not. One of the two is old.".into(), known.board.clone().unwrap_or_default(), wrong, "").shown(format!("{n} {} in the code {} a different number than on the board", if n == 1 { "pin" } else { "pins" }, if n == 1 { "has" } else { "have" }), "Same name, different number. One of the two is out of date.".into()));
    } else if right > 0 {
        m.checked.push(format!("{right} {} in the code {} the same number as in {}.", if right == 1 { "pin" } else { "pins" }, if right == 1 { "has" } else { "have" }, known.board.as_deref().unwrap_or("the board")));
    }
}

/// Code or board changed: is there a flight or a test of it?
fn evidence(files: &Files, m: &mut Machine) {
    let moved = |a: AppId| m.parts.iter().find(|p| p.app == a).map_or(0, |p| p.pieces.len());
    let code = m.parts.iter().filter(|p| p.app == AppId::Kernel).flat_map(|p| &p.pieces).filter(|p| is_code(&p.path)).count();
    if code == 0 && moved(AppId::Voltage) == 0 {
        return;
    }
    let what = match (code > 0, moved(AppId::Voltage) > 0) {
        (true, true) => "The code and the board",
        (true, false) => "The code",
        _ => "The board",
    };
    for (kind, one, app) in [(Kind::FlightLog, "flight log", AppId::Pilot), (Kind::Metrics, "test result", AppId::Entropy)] {
        if moved(app) > 0 {
            continue;
        }
        let of_kind = |p: &&String| {
            let e = p.rsplit_once('.').map_or("", |(_, e)| e).to_ascii_lowercase();
            matches!(e.as_str(), "ulg" | "csv" | "json") && kind_of(Path::new(p.as_str()), &if e == "csv" { files.head(p) } else { vec![] }) == Some(kind)
        };
        // Only a project that keeps such files is asked for a new one.
        // A commit does not say when a file was written. There the last by its name is taken: flight-012 after flight-011.
        let newest = files.names().iter().filter(of_kind).map(|p| (files.written(p), p)).max();
        if let Some((_, path)) = newest {
            // What has no flight is this code and this board, and not the next one.
            let of: String = m.parts.iter().filter(|p| matches!(p.app, AppId::Kernel | AppId::Voltage)).flat_map(|p| &p.pieces).filter(|p| p.kind.is_some() || is_code(&p.path)).filter_map(|p| files.read(&p.path, quarter_explain::LARGEST as u64).map(|b| quarter_report::sha256(&b))).collect();
            m.findings.push(Finding::new(format!("No {one} came with this change"), format!("{what} changed, and the newest {one} here is from before."), path.clone(), vec![Place { path: path.clone(), line: 1, text: format!("The newest {one}") }], &of).shown(format!("No new {one} with this change"), format!("{what} changed, but the newest {one} here is older.")));
        }
    }
}

/// CHANGELOG.md, changes.txt, release-notes.rst and the like, by the name of the file.
fn is_changelog(path: &str) -> bool {
    let name: String = path.rsplit('/').next().unwrap_or(path).rsplit_once('.').map_or("", |n| n.0).chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    matches!(name.as_str(), "changelog" | "changes" | "changelist" | "history" | "releasenotes" | "revisionhistory" | "news")
}

fn is_prose(path: &str) -> bool {
    let e = path.rsplit_once('.').map_or("", |(_, e)| e).to_ascii_lowercase();
    matches!(e.as_str(), "md" | "txt" | "rst" | "adoc" | "html" | "tex")
}

pub(crate) fn is_code(path: &str) -> bool {
    let e = path.rsplit_once('.').map_or("", |(_, e)| e).to_ascii_lowercase();
    matches!(e.as_str(), "c" | "h" | "cc" | "cpp" | "hpp" | "ino" | "rs" | "py" | "s" | "dts" | "overlay" | "v" | "sv" | "vhd" | "go" | "zig" | "m")
}

/// A file in one line: what its app says of it, or how it changed.
pub fn said(x: &Piece) -> String {
    if let Some(top) = &x.with {
        return format!("{}. The changes on this board are listed under {top}", x.state);
    }
    match (&x.told, &x.against) {
        (Some(t), _) if t.refused.is_some() => format!("{}, and could not be compared", x.state),
        (Some(t), Some(b)) => format!("{}. Against {}: {}", x.state, b.rsplit('/').next().unwrap_or(b), t.headline),
        (Some(t), None) => t.headline.clone(),
        (None, _) => x.state.to_string(),
    }
}

/// Two values for a narrow row: a long beginning that both have is cut, never the place where they differ.
pub fn apart(before: &str, after: &str) -> (String, String) {
    let same = before.chars().zip(after.chars()).take_while(|(a, b)| a == b).count();
    if before.is_empty() || after.is_empty() || same <= 12 || before.chars().count().max(after.chars().count()) <= 20 {
        return (before.into(), after.into());
    }
    let cut = |s: &str| format!("…{}", s.chars().skip(same - 6).collect::<String>());
    (cut(before), cut(after))
}

/// "Review of changes: board and code"
pub fn heading(m: &Machine) -> String {
    let names: Vec<String> = m.parts.iter().map(|p| p.name.to_lowercase()).collect();
    match &names[..] {
        [] => "Review of changes".into(),
        [one] => format!("Review of changes: {one}"),
        [first @ .., last] => format!("Review of changes: {} and {last}", first.join(", ")),
    }
}

/// The review as text for a pull request, an issue or a chat.
pub fn letter(m: &Machine, title: &str) -> String {
    let mut s = format!("## {title}\n");
    if !m.findings.is_empty() {
        s += "\n**Inconsistencies**\n";
        for f in &m.findings {
            s += &format!("- **{}.** {}\n", f.title, f.detail);
            for p in &f.places {
                s += &format!("  - `{}` {}\n", p.at(), p.text.replace('`', "'"));
            }
            if f.more > 0 {
                s += &format!("  - and {} more\n", f.more);
            }
        }
    }
    for p in &m.parts {
        s += &format!("\n**{}**\n", p.name);
        for x in p.pieces.iter().take(40) {
            s += &format!("- `{}` {}\n", x.path, said(x));
            for l in x.told.iter().flat_map(|t| &t.lines).filter(|l| l.sort != Sort::Look).take(12) {
                let field = if l.field.is_empty() || l.field == quarter_explain::PLAIN { String::new() } else { format!(" {}", l.field) };
                s += &match l.sort {
                    Sort::Added => format!("  - {}{field} added {}\n", l.what, l.after),
                    Sort::Removed => format!("  - {}{field} removed {}\n", l.what, l.before),
                    _ => format!("  - {}{field}: {} → {}\n", l.what, l.before, l.after),
                };
            }
        }
        if p.pieces.len() > 40 {
            s += &format!("- and {} more files\n", p.pieces.len() - 40);
        }
    }
    let list = |s: &mut String, name: &str, v: &[String]| {
        if !v.is_empty() {
            *s += &format!("\n**{name}**\n");
            s.extend(v.iter().take(20).map(|n| format!("- {n}\n")));
        }
    };
    list(&mut s, "Notes", &m.notes);
    list(&mut s, "Checked", &m.checked);
    list(&mut s, "Not checked", &m.not_checked);
    s
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_small_setting_flown_three_times_larger_is_not_the_same() {
        assert!(!super::same_setting(0.00004, 0.00012), "MC_ROLLRATE_D 0.00004 against 0.00012 was called the same");
        assert!(super::same_setting(6.5, 6.5) && super::same_setting(0.1, 0.1f32 as f64) && super::same_setting(0., 0.));
        assert!(!super::same_setting(0.15, 0.1501) && !super::same_setting(0., 1e-9));
        assert_eq!((super::flown_value(0.00012f32 as f64), super::flown_value(0.000123456789)), ("0.00012".to_string(), "0.000123456789".to_string()));
    }
    use super::*;
    use std::process::Command;




}

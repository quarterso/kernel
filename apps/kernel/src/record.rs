//! The record of a review: what changed in each field's own words, which request it came from, what a person decided
//! about it, and what nobody checked. It is a page to keep beside the machine, to print, or to send.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use quarter_explain::Sort;
use quarter_report::{Cell, Part, Report, Table};
use serde::{Deserialize, Serialize};

use crate::machine::{Finding, Machine, Piece, is_code, is_net, said};
use crate::release::Facts;
use crate::threads::{self, Threads};
use crate::told::Since;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Kept,
    PutBack,
}

/// A decision is about one version of a file. When the file changes again, the decision no longer counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub choice: Choice,
    /// Git's own name for the content, or "gone" for a file that is not there.
    pub version: String,
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub day: String,
}

/// A finding that a person accepted as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fine {
    /// The mark of the finding that was accepted: of its words and of every place. Another finding can have the same
    /// title.
    #[serde(default)]
    pub mark: String,
    /// May be empty: then the record says that none was given.
    pub why: String,
    pub by: String,
    pub day: String,
}

/// What a person decided, file by file and finding by finding. It is kept in the person's own data folder and never in
/// the project, so no project can bring its own sign-off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decided {
    /// The span that this is about. Another one begins empty.
    pub span: String,
    pub files: BTreeMap<String, Mark>,
    /// Findings that are fine as they are, by their key.
    pub fine: BTreeMap<String, Fine>,
    /// Who decides now.
    #[serde(skip)]
    pub me: String,
    /// The name that the project's own Git settings give, when it is another one.
    #[serde(skip)]
    pub other: Option<String>,
    /// What lies in the project itself about this span, in words. It is never counted.
    #[serde(skip)]
    pub foreign: Option<String>,
    /// Files that were decided, and that cannot be read now. They stay, and do not count.
    #[serde(skip)]
    pub unsure: BTreeSet<String>,
}

/// What is kept for one project.
#[derive(Default, Serialize, Deserialize)]
struct Book {
    /// The name that the person chose for this project, when it is not their usual one.
    #[serde(default)]
    name: Option<String>,
    /// What was decided in each span, the newest last.
    #[serde(default)]
    spans: Vec<Decided>,
}

/// More spans than anyone goes back to.
const SPANS: usize = 200;

impl Book {
    fn file(root: &Path) -> Option<PathBuf> {
        crate::release::apart(root)
    }

    fn open(f: &Path) -> Result<Book, String> {
        match std::fs::read(f) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("Could not read {}, so it is not overwritten: {e}", f.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Book::default()),
            Err(e) => Err(format!("{}: {e}", f.display())),
        }
    }

    /// Writes a new file under a name that nobody can know before, and puts it in the place of the old one.
    fn write(&self, f: &Path) -> Result<(), String> {
        let dir = f.parent().ok_or("it has no folder")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let text = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let fresh = f.with_extension(format!("{}-{now}.new", std::process::id()));
        let made = std::fs::OpenOptions::new().write(true).create_new(true).open(&fresh).and_then(|mut to| std::io::Write::write_all(&mut to, &text));
        made.and_then(|()| std::fs::rename(&fresh, f)).map_err(|e| {
            let _ = std::fs::remove_file(&fresh);
            e.to_string()
        })
    }
}

/// Decisions that lie in the project's own Git folder, as Kernel 0.0.5 kept them and as anybody can put them there.
fn foreign(root: &Path, span: &str) -> Option<String> {
    let f = root.join(".git/quarter-review.json");
    // Not through a link, and not a file without an end.
    if !f.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() < 4 << 20) {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(f).ok()?).ok()?;
    let all = v.as_array().cloned().unwrap_or_else(|| vec![v]);
    let one = all.iter().find(|d| d["span"] == span)?;
    let n = |k: &str| one[k].as_object().map_or(0, |o| o.len());
    if n("files") + n("fine") == 0 {
        return None;
    }
    Some(format!("Decisions came with the project, in .git/quarter-review.json: {} about files and {} about findings. Who made them cannot be determined here, so none of them is counted.", n("files"), n("fine")))
}

impl Decided {
    pub fn read(root: &Path, span: &str) -> Decided {
        let book = Book::file(root).and_then(|f| Book::open(&f).ok()).unwrap_or_default();
        let old = book.spans.into_iter().find(|d| d.span == span);
        let theirs = asked_git(root, &["config", "user.name"]).filter(|s| !s.is_empty());
        let me = book.name.unwrap_or_else(who);
        Decided { other: theirs.filter(|t| *t != me), me, foreign: foreign(root, span), ..old.unwrap_or_else(|| Decided { span: span.into(), ..Decided::default() }) }
    }

    /// The person says which name stands for them in this project, such as one that they use at work.
    pub fn call_me(root: &Path, name: &str) -> Result<(), String> {
        let f = Book::file(root).ok_or("Kernel's data folder was not found")?;
        let mut book = Book::open(&f)?;
        book.name = Some(name.into());
        book.write(&f)
    }

    /// Drops what was decided about another version of a file, or about a finding that is not the same any more. A file
    /// that was put back is no longer a change, so it stays although it is not in the list. One whose version is not
    /// known now stays too, as not sure.
    pub fn only_current(mut self, versions: &BTreeMap<String, String>, m: &Machine) -> Decided {
        let here: BTreeSet<&String> = m.parts.iter().flat_map(|p| &p.pieces).map(|p| &p.path).collect();
        self.unsure = self.files.keys().filter(|p| here.contains(p) && !versions.contains_key(*p)).cloned().collect();
        let unsure = &self.unsure;
        self.files.retain(|p, m| versions.get(p).map_or(m.choice == Choice::PutBack || unsure.contains(p), |v| *v == m.version));
        self.fine.retain(|t, f| m.findings.iter().find(|x| x.key() == t).is_none_or(|x| x.mark == f.mark));
        self
    }

    /// Whether this very finding was accepted, and by whom.
    pub fn accepted(&self, f: &Finding) -> Option<&Fine> {
        self.fine.get(f.key()).filter(|x| x.mark == f.mark)
    }

    pub fn set(&mut self, path: String, choice: Choice, version: String) {
        self.files.insert(path, Mark { choice, version, by: self.me.clone(), day: quarter_report::today() });
    }

    /// Takes a finding as it is, with the reason that the person typed, which may be none.
    pub fn accept(&mut self, f: &Finding, why: &str) {
        self.fine.insert(f.key().to_string(), Fine { mark: f.mark.clone(), why: why.trim().into(), by: self.me.clone(), day: quarter_report::today() });
    }

    pub fn write(&self, root: &Path) -> Result<(), String> {
        let f = Book::file(root).ok_or("Kernel's data folder was not found")?;
        let mut book = Book::open(&f)?;
        book.spans.retain(|d| d.span != self.span);
        book.spans.push(self.clone());
        book.spans.drain(..book.spans.len().saturating_sub(SPANS));
        book.write(&f)
    }
}

/// Files above this are asked for one by one.
const LOT: u64 = 64 << 20;

/// Git's name for each file: as it is on the disk now, or as it was at the end of a span. Anyone can check one with
/// `git hash-object FILE`. A file that is not there is "gone", and one that cannot be read is not in the answer.
pub fn versions(root: &Path, paths: &[String], at: Option<&Since>) -> BTreeMap<String, String> {
    if let Some(Since::Folder(f)) = at {
        return versions(f, paths, None);
    }
    if let Some(at) = at {
        let mut out: BTreeMap<String, String> = paths.iter().map(|p| (p.clone(), "gone".to_string())).collect();
        for some in paths.chunks(100) {
            let mut args = vec!["ls-tree", "-r", "-z", at.rev(), "--"];
            args.extend(some.iter().map(|p| p.as_str()));
            for one in asked_git(root, &args).unwrap_or_default().split('\0') {
                if let Some((v, p)) = one.split_once('\t').and_then(|(head, p)| Some((head.rsplit(' ').next()?, p))) {
                    out.insert(p.to_string(), v.to_string());
                }
            }
        }
        return out;
    }
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    let (mut here, mut large): (Vec<&String>, Vec<&String>) = (vec![], vec![]);
    for p in paths.iter().filter(|p| !p.contains('\n')) {
        match root.join(p).symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => _ = out.insert(p.clone(), "gone".into()),
            // A project of its own inside this one: its version is its commit.
            Ok(m) if m.is_dir() => _ = crate::release::commit_in(&root.join(p)).map(|c| out.insert(p.clone(), c)),
            Ok(m) if m.len() > LOT => large.push(p),
            Ok(_) => here.push(p),
            Err(_) => {}
        }
    }
    // A very large file takes its time, and must not take that of the others.
    for p in large {
        if let Ok(v) = quarter_engine::git::reads(root).within(std::time::Duration::from_secs(900)).text(&["hash-object", "--", p]) {
            out.insert(p.clone(), v.trim().into());
        }
    }
    for some in here.chunks(100) {
        let mut args = vec!["hash-object", "--"];
        args.extend(some.iter().map(|p| p.as_str()));
        let said = asked_git(root, &args).unwrap_or_default();
        let ids: Vec<&str> = said.lines().collect();
        if ids.len() == some.len() {
            out.extend(some.iter().zip(ids).map(|(p, v)| ((*p).clone(), v.to_string())));
            continue;
        }
        // One that cannot be read ends the whole answer. So each is asked for by itself, and only that one stays open.
        for p in some {
            if let Some(v) = asked_git(root, &["hash-object", "--", p]).filter(|v| !v.is_empty()) {
                out.insert((*p).clone(), v);
            }
        }
    }
    out
}

/// The name of a span, for what was decided in it: after a new commit a person begins anew.
pub fn span(root: &Path, from: &Since, to: Option<&Since>) -> String {
    let id = |s: &Since| if let Since::Folder(f) = s { format!("folder {}", f.display()) } else { asked_git(root, &["rev-parse", "--short=12", s.rev()]).unwrap_or_else(|| s.rev().to_string()) };
    format!("{}..{}", id(from), to.map(id).unwrap_or_default())
}

/// When a span began, in milliseconds since 1970.
pub fn began(root: &Path, from: &Since) -> u64 {
    // A folder does not say when it was made, so no request is taken to be later than it.
    if matches!(from, Since::Folder(_)) {
        return u64::MAX;
    }
    asked_git(root, &["log", "-1", "--format=%ct", from.rev()]).and_then(|s| s.parse::<u64>().ok()).map_or(0, |s| s * 1000)
}

/// The person's name, from their own Git settings. Never from those of the project, which can come from anybody.
pub fn who() -> String {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).filter(|h| h.is_absolute());
    home.and_then(|h| asked_git(&h, &["config", "user.name"])).filter(|s| !s.is_empty()).unwrap_or_else(|| "someone without a name in Git".into())
}

fn asked_git(root: &Path, args: &[&str]) -> Option<String> {
    quarter_engine::git::reads(root).text(args).ok().map(|t| t.trim().to_string())
}

/// Where a change came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reason {
    pub agent: &'static str,
    /// The request, in the person's own words.
    pub asked: String,
    /// Milliseconds since 1970.
    pub time: u64,
}

/// The requests that led to edits of these files since a moment, the newest last. Commands that wrote a file are not
/// edits and are not found here.
pub fn reasons(root: &Path, all: &Threads, paths: &[String], since: u64) -> BTreeMap<String, Vec<Reason>> {
    let mut out: BTreeMap<String, Vec<Reason>> = BTreeMap::new();
    for p in paths {
        let full = threads::plain(&root.join(p).to_string_lossy());
        let mut found: Vec<(u64, &Path, u64)> = vec![];
        for (file, t) in &all.all {
            for e in t.edits.iter().filter(|e| e.file == full && e.time >= since) {
                let Some(turn) = e.turn.and_then(|i| t.turns.get(i)) else { continue };
                if !found.iter().any(|f| f.1 == file && f.2 == turn.at) {
                    found.push((turn.time, file, turn.at));
                }
            }
        }
        found.sort();
        let list: Vec<Reason> = found.into_iter().filter_map(|(time, file, at)| {
            let words = threads::request(&threads::line_at(file, at)?)?;
            let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
            let short = if words.chars().count() > 280 { format!("{}…", words.chars().take(280).collect::<String>()) } else { words };
            Some(Reason { agent: if threads::agent_of(file) == "codex" { "Codex" } else { "Claude Code" }, asked: short, time })
        }).collect();
        if !list.is_empty() {
            out.insert(p.clone(), list);
        }
    }
    out
}

pub struct Record<'a> {
    pub project: &'a str,
    /// "since the last commit"
    pub span: &'a str,
    /// Who looked, and when, as a person reads it.
    pub by: &'a str,
    pub when: &'a str,
    pub machine: &'a Machine,
    pub decided: &'a Decided,
    pub reasons: &'a BTreeMap<String, Vec<Reason>>,
    pub versions: &'a BTreeMap<String, String>,
    pub facts: &'a Facts,
}

/// How many files are decided, and how many there are.
pub fn done(m: &Machine, d: &Decided) -> (usize, usize) {
    let all: Vec<&String> = m.parts.iter().flat_map(|p| &p.pieces).map(|p| &p.path).collect();
    (all.iter().filter(|p| d.files.contains_key(**p) && !d.unsure.contains(**p)).count(), all.len())
}

/// The files that were put back and are therefore no change any more.
pub fn put_back<'a>(m: &Machine, d: &'a Decided) -> Vec<&'a String> {
    let here = |p: &str| m.parts.iter().flat_map(|x| &x.pieces).any(|x| x.path == p);
    d.files.iter().filter(|(p, m)| m.choice == Choice::PutBack && !here(p)).map(|(p, _)| p).collect()
}

fn choice(d: &Decided, path: &str) -> &'static str {
    match d.files.get(path).map(|m| m.choice) {
        Some(_) if d.unsure.contains(path) => "Not confirmed. The file cannot be read now",
        Some(Choice::Kept) => "Accepted",
        Some(Choice::PutBack) => "Put back",
        None => "Not decided",
    }
}

impl Record<'_> {
    /// Files that were put back are no longer among the changes, and belong in the record all the same.
    fn put_back(&self) -> Vec<&String> {
        put_back(self.machine, self.decided)
    }

    /// The first letters of the version that was looked at, as Git shortens them.
    fn version(&self, path: &str) -> Option<&str> {
        self.versions.get(path).filter(|v| *v != "gone").map(|v| v.get(..12).unwrap_or(v))
    }

    fn summary(&self) -> String {
        let (done, all) = done(self.machine, self.decided);
        let open = self.machine.findings.iter().filter(|f| self.decided.accepted(f).is_none()).count();
        let back = self.put_back().len();
        let mut v = vec![format!("{done} of {all} changed files decided")];
        if back > 0 {
            v.push(format!("{back} put back"));
        }
        v.push(match open { 0 if self.machine.findings.is_empty() => "no inconsistencies found in what is checked here".into(), 0 => "every finding accepted".into(), 1 => "1 inconsistency still open".into(), n => format!("{n} inconsistencies still open") });
        v.join(", ")
    }

    pub fn markdown(&self) -> String {
        let mut s = format!("# Review of {}\n\nChanges {}. Reviewed by {} on {}.\n\n**{}.**\n", self.project, self.span, self.by, self.when, self.summary());
        let tick = |t: &str| t.replace('`', "'");
        if !self.machine.findings.is_empty() {
            s += "\n## Inconsistencies\n";
            for f in &self.machine.findings {
                let fine = self.decided.accepted(f);
                s += &format!("\n### {}{}\n{}\n", if fine.is_some() { "Accepted: " } else { "Open: " }, f.title, f.detail);
                if let Some(f) = fine {
                    s += &format!("\n{}\n", accepted(f));
                }
                f.places.iter().for_each(|p| s += &format!("- `{}` {}\n", p.at(), tick(&p.text)));
                if f.more > 0 {
                    s += &format!("- and {} more\n", f.more);
                }
            }
        }
        for p in &self.machine.parts {
            s += &format!("\n## {}\n", p.name);
            for x in &p.pieces {
                s += &format!("\n### `{}`: {}\n{}\n", x.path, choice(self.decided, &x.path).to_lowercase(), said(x));
                for l in x.told.iter().flat_map(|t| &t.lines).filter(|l| l.sort != Sort::Look) {
                    let field = if l.field == quarter_explain::PLAIN { "" } else { l.field.as_str() };
                    let what = [l.what.as_str(), field].join(" ").trim().to_string();
                    s += &match l.sort { Sort::Added => format!("- {what}: added {}\n", l.after), Sort::Removed => format!("- {what}: removed {}\n", l.before), _ => format!("- {what}: {} → {}\n", l.before, l.after) };
                }
                if let Some(v) = self.version(&x.path) {
                    s += &format!("- version `{v}`\n");
                }
                for r in self.reasons.get(&x.path).into_iter().flatten() {
                    s += &format!("\n> Asked of {}: {}\n", r.agent, r.asked);
                }
            }
        }
        let list = |s: &mut String, name: &str, v: &mut dyn Iterator<Item = String>| {
            let v: Vec<String> = v.collect();
            if !v.is_empty() {
                *s += &format!("\n## {name}\n\n");
                v.iter().for_each(|n| *s += &format!("- {n}\n"));
            }
        };
        list(&mut s, "Put back", &mut self.put_back().into_iter().map(|p| format!("`{p}`")));
        list(&mut s, "Notes", &mut self.machine.notes.iter().cloned());
        list(&mut s, "Checked", &mut self.machine.checked.iter().cloned());
        list(&mut s, "Not checked", &mut self.machine.not_checked.iter().cloned());
        s + "\nMade by Kernel. A version is the Git hash of the reviewed file (`git hash-object FILE`). This report shows what changed and what was decided. It does not show that the machine is acceptable.\n"
    }

    /// The same as the page and the workbook that every Quarter app hands in: what does not fit together first, then what
    /// changed, then what nobody looked at.
    pub fn report(&self, company: &str) -> Report {
        let (m, d, f) = (self.machine, self.decided, self.facts);
        let s = |x: &str| Cell::from(x);
        let row = |v: &[&str]| v.iter().map(|x| Cell::from(*x)).collect::<Vec<_>>();
        let table = |title: &str, head: &[&str], rows: Vec<Vec<Cell>>| Table { title: title.into(), head: head.iter().map(|h| h.to_string()).collect(), rows };
        let id = |v: &BTreeMap<String, String>, p: &str| v.get(p).map_or("unknown".to_string(), |v| if v == "gone" { "not present".into() } else { v.get(..10).unwrap_or(v).into() });
        let decision = |p: &str| match d.files.get(p) {
            Some(x) => [choice(d, p), if x.by.is_empty() { "" } else { " by " }, &x.by].concat(),
            None => "Not decided".into(),
        };
        let mut parts = vec![Part::Head("Inconsistencies".into())];
        if m.findings.is_empty() {
            parts.push(Part::Text("No inconsistencies found in what is checked here: names of removed parts and nets, pin numbers, settings, flights and tests. This does not prove that everything is consistent.".into()));
        }
        for x in &m.findings {
            let state = d.accepted(x).map_or("Open. Not accepted.".to_string(), accepted);
            parts.push(Part::Item { title: x.title.clone(), about: x.detail.clone(), notes: vec![state] });
            parts.push(Part::List(x.places.iter().map(|p| if p.line == 0 { format!("{}: {}", p.path, p.text) } else { format!("{}, line {}: {}", p.path, p.line, p.text) }).chain((x.more > 0).then(|| format!("And {} more.", x.more))).collect()));
        }
        if !m.findings.is_empty() {
            let rows = m.findings.iter().flat_map(|x| {
                let fine = d.accepted(x);
                let one = move |path: &str, line: Option<usize>, text: &str| vec![s(&x.title), s(&x.detail), s(path), line.filter(|l| *l > 0).map_or(Cell::Empty, |l| Cell::Value(l as f64, "")), s(text), s(if fine.is_some() { "Accepted" } else { "Open" }), s(fine.map_or("", |f| &f.by)), s(fine.map_or("", |f| if f.why.is_empty() { "No reason given" } else { &f.why }))];
                let rest = (x.more > 0).then(|| one("", None, &format!("And {} more", x.more)));
                x.places.iter().map(|p| one(&p.path, Some(p.line), &p.text)).chain(rest).collect::<Vec<_>>()
            }).collect();
            parts.push(Part::Sheet(table("Findings", &["Finding", "Detail", "File", "Line", "Text", "State", "Accepted by", "Reason"], rows)));
        }
        if !m.notes.is_empty() {
            parts.push(Part::Head("Notes".into()));
            parts.push(Part::List(m.notes.clone()));
        }
        // A table that is too long for paper is in the workbook, and the page says so.
        let put = |parts: &mut Vec<Part>, t: Table| if t.rows.len() > LONG {
            parts.push(Part::Head(t.title.clone()));
            parts.push(Part::Text(format!("{} lines, too many for this report. All of them are in the Excel workbook.", t.rows.len())));
            parts.push(Part::Sheet(t));
        } else {
            parts.push(Part::Table(t));
        };
        let mut not_read: Vec<String> = vec![];
        for p in &m.parts {
            let mut told: Vec<(&Piece, &quarter_explain::Told)> = p.pieces.iter().filter_map(|x| Some((x, x.told.as_ref().filter(|t| t.refused.is_none())?))).collect();
            // What a person drew comes before the layout that was made from it.
            told.sort_by_key(|(_, t)| t.file == "circuit board");
            for (x, t) in told {
                let rows: Vec<_> = t.lines.iter().map(|l| {
                    let plain = if l.field == quarter_explain::PLAIN { "" } else { l.field.as_str() };
                    let field = match (l.sort, plain) { (Sort::Added, "") => "added", (Sort::Removed, "") => "removed", (Sort::Added, f) if is_net(f) => "net name added", (Sort::Removed, f) if is_net(f) => "net name removed", (_, f) => f };
                    row(&[&l.what, field, &l.before, &l.after])
                }).collect();
                if !rows.is_empty() {
                    put(&mut parts, table(&format!("{}: {}", p.name, x.path.rsplit('/').next().unwrap_or(&x.path)), &["Item", "Change", "Before", "After"], rows));
                } else {
                    parts.push(Part::Head(format!("{}: {}", p.name, x.path.rsplit('/').next().unwrap_or(&x.path))));
                }
                parts.push(Part::Text(format!("{}, {}. Git hash: {} before, {} after. {}.", x.path, said(x).trim_end_matches('.'), id(&f.before, &x.path), id(&f.after, &x.path), decision(&x.path))));
                if t.more > 0 {
                    not_read.push(format!("{}: {} more changes not in the table. Open the file in {} to see all of them.", x.path, t.more, t.by));
                }
            }
        }
        let all: Vec<(&str, &Piece)> = m.parts.iter().flat_map(|p| p.pieces.iter().map(move |x| (p.name, x))).collect();
        let lines = |x: &Piece| match f.lines.get(&x.path) {
            Some(Some((a, r))) => [Cell::Shown(f64::from(*a), a.to_string()), Cell::Shown(f64::from(*r), r.to_string())],
            _ => [Cell::Empty, Cell::Empty],
        };
        let file = |x: &Piece| { let [a, r] = lines(x); vec![s(&x.path), s(x.state), a, r, s(&id(&f.before, &x.path)), s(&id(&f.after, &x.path)), s(&decision(&x.path))] };
        let head = &["File", "Change", "Lines added", "Lines removed", "Git hash before", "Git hash after", "Decided"];
        let code: Vec<_> = all.iter().filter(|(_, x)| x.kind.is_none() && is_code(&x.path)).map(|(_, x)| file(x)).collect();
        if !code.is_empty() {
            put(&mut parts, table("Code", head, code));
            parts.push(Part::Text("For code, only the changed lines are counted. Their function was not checked.".into()));
        }
        let other: Vec<_> = all.iter().filter(|(_, x)| x.told.as_ref().is_none_or(|t| t.refused.is_some()) && !(x.kind.is_none() && is_code(&x.path))).map(|(_, x)| file(x)).collect();
        if !other.is_empty() {
            put(&mut parts, table("Other files", head, other));
        }
        let why: Vec<_> = self.reasons.iter().flat_map(|(p, v)| v.iter().map(move |r| vec![s(p), s(r.agent), s(&r.asked)])).collect();
        if !why.is_empty() {
            put(&mut parts, table("Requests to agents", &["File", "Agent", "Request"], why));
        }
        if !f.notes.is_empty() {
            put(&mut parts, table("Commit messages", &["Date", "Author", "Message"], f.notes.iter().map(|n| row(&[&n.day, &n.by, &n.what])).collect()));
        }
        let back = self.put_back();
        if !back.is_empty() {
            parts.push(Part::Head("Put back".into()));
            parts.push(Part::List(back.into_iter().cloned().collect()));
        }
        if !m.checked.is_empty() {
            parts.push(Part::Head("Checks made".into()));
            parts.push(Part::List(m.checked.clone()));
        }
        parts.push(Part::Sheet(table("All files", &["Part", "File", "Change", "Lines added", "Lines removed", "Git hash before", "Git hash after", "Decided"], all.iter().map(|(p, x)| [vec![s(p)], file(x)].concat()).collect())));
        not_read.splice(..0, f.warnings.iter().cloned());
        // What is not looked at inside a file that was compared stands at the end, once for all files that it is true of.
        let mut limits: Vec<(&String, Vec<&str>)> = vec![];
        for (_, x) in &all {
            for n in x.told.iter().flat_map(|t| &t.not_checked) {
                match limits.iter_mut().find(|l| l.0 == n) { Some(l) => l.1.push(&x.path), None => limits.push((n, vec![&x.path])) }
            }
        }
        let inside = |n: &str| all.iter().any(|(_, x)| x.told.iter().flat_map(|t| &t.not_checked).any(|t| n.strip_prefix(x.path.as_str()).and_then(|r| r.strip_prefix(": ")) == Some(t)));
        not_read.extend(m.not_checked.iter().filter(|n| !inside(n)).cloned());
        if !limits.is_empty() {
            let at = parts.len() - 1;
            parts.insert(at, Part::Head("Not checked in the compared files".into()));
            parts.insert(at + 1, Part::List(limits.iter().map(|(n, files)| format!("{n} ({})", files.join(", "))).collect()));
        }
        // What the person has to know about the decisions themselves.
        not_read.splice(..0, d.foreign.iter().cloned().chain(d.other.iter().map(|n| format!("The project's own Git settings give the user name \"{n}\". That name was not used."))));
        // A version that Git could not work out, of a file that has to be there.
        let closed: Vec<&str> = all.iter().filter(|(_, x)| x.state != "deleted" && !f.after.contains_key(&x.path) && !m.inner.iter().any(|i| i.path == x.path)).map(|(_, x)| x.path.as_str()).collect();
        if !closed.is_empty() {
            not_read.push(format!("Could not read these files, so their version is unknown and their content was not checked: {}.", closed.join(", ")));
        }
        // Only that they changed is known of these.
        let shut: Vec<&str> = all.iter().filter(|(_, x)| x.kind.is_none() && x.state != "deleted" && f.lines.get(&x.path) == Some(&None)).map(|(_, x)| x.path.as_str()).collect();
        if !shut.is_empty() {
            not_read.push(format!("Not text, or too large. These files changed, but what changed in them was not determined: {}.", shut.join(", ")));
        }
        let old: Vec<&str> = all.iter().map(|(_, x)| x.path.as_str()).filter(|p| p.to_ascii_lowercase().ends_with(".sch")).collect();
        if !old.is_empty() {
            not_read.push(format!("Schematics of KiCad 5 or of a different program are not supported and were not compared: {}.", old.join(", ")));
        }
        not_read.push("Whether the machine works, is acceptable, or is consistent in anything that is not named here.".into());
        let mut seen = std::collections::BTreeSet::new();
        not_read.retain(|n| seen.insert(n.clone()));
        let mut settings = vec![("Project".to_string(), self.project.to_string()), ("Compared".into(), self.span.into()), ("Reviewed by".into(), self.by.into())];
        settings.extend([("Commit before", &f.commits.0), ("Commit after", &f.commits.1)].into_iter().filter(|c| !c.1.is_empty()).map(|(n, v)| (n.to_string(), v.clone())));
        Report {
            title: format!("Review of {}", self.project),
            company: company.into(),
            made_by: format!("Kernel {}", env!("CARGO_PKG_VERSION")),
            date: quarter_report::today(),
            summary: format!("Changes {}. {}.", self.span, self.summary()),
            not_read,
            sentences: true,
            parts,
            how: [
                "The two versions were read from the project's history or its folders. Nothing in the project was built, run or sent, and none of its files were changed.",
                "The review compares names, not meaning. A part, net or setting with a different name in the code than on the board is not found.",
                "The sheets of one schematic are compared together, part by part, by reference designator: R1 with R1. The same value in a different format, such as 0.1uF and 100nF, is listed but not counted as a change.",
                "The Git hash of a file is calculated from its content (git hash-object FILE), so anyone can check which version was reviewed. Files that an app compared are also listed with their SHA-256.",
            ].map(String::from).to_vec(),
            settings,
            sources: f.sources.clone(),
            last_word: "This report shows what changed and what was decided. It does not show that the machine is acceptable or correct. That is for the engineer to decide.".into(),
            unproven: crate::unproven(),
            ..Report::default()
        }
    }
}

/// More lines than this are for Excel, not for paper.
const LONG: usize = 400;

/// "Accepted by A. Person on 2026-12-15: only in a comment."
pub fn accepted(f: &Fine) -> String {
    let who = [if f.by.is_empty() { "" } else { " by " }, &f.by, if f.day.is_empty() { "" } else { " on " }, &f.day].concat();
    if f.why.is_empty() { format!("Accepted{who}. No reason given.") } else { format!("Accepted{who}. Reason: {}", f.why) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::{Finding, Part, Place};
    use crate::threads::tests as made;

    fn machine() -> Machine {
        Machine {
            parts: vec![Part { app: quarter_shell::theme::AppId::Kernel, name: "Code", pieces: vec![Piece { path: "fw/imu.c".into(), state: "changed", ..Piece::default() }, Piece { path: "fw/<b>.c".into(), state: "added", ..Piece::default() }] }],
            findings: vec![Finding { title: "The firmware still names ICM-20602".into(), detail: "The board has another part now.".into(), from: "hw/bom.csv".into(), places: vec![Place { path: "fw/imu.c".into(), line: 12, text: "if (id < 5 && `x`)".into() }], more: 2, ..Finding::default() }],
            checked: vec!["Looked for ICM-20602.".into()],
            not_checked: vec!["fw/<b>.c: nothing.".into()],
            ..Machine::default()
        }
    }




}

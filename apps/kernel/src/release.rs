//! Two versions of a project by the names that people know: a release, a day, or the folder as it is now. And what Git
//! can say about the way from one to the other. Git is only asked (`quarter_engine::git::reads`): nothing is checked
//! out, no hook or other program of the project starts, and nothing is fetched.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::NaiveDate;
use quarter_engine::git::reads;
use quarter_report::Source;

use crate::files::Files;
use crate::machine::{Changed, Machine, UNREAD};
use crate::told::Since;

/// One version to choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// "v1.5.0", "5 December 2025", "The folder as it is now".
    pub name: String,
    /// The last thing that was written about it.
    pub about: String,
    /// 2025-12-05, or nothing.
    pub day: String,
    /// `None` is the folder as it is now.
    pub at: Option<Since>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choices {
    /// What the project calls its releases (Git's tags), the newest first.
    pub releases: Vec<Version>,
    /// The state at the end of each day on which something came to the line that is open now, the newest first. A commit
    /// of another branch counts from the day on which it was merged.
    pub days: Vec<Version>,
    /// What is missing in this copy, to say beside the list.
    pub note: Option<String>,
}

pub fn now() -> Version {
    Version { name: "The folder as it is now".into(), about: "Including all uncommitted changes".into(), day: String::new(), at: None }
}

pub fn folder(old: &Path) -> Version {
    Version { name: old.file_name().unwrap_or(old.as_os_str()).to_string_lossy().into_owned(), about: format!("Older copy in {}", old.display()), day: String::new(), at: Some(Since::Folder(old.into())) }
}

/// "5 December 2025"
fn long(day: &str) -> String {
    NaiveDate::parse_from_str(day, "%Y-%m-%d").map_or_else(|_| day.into(), |d| d.format("%-d %B %Y").to_string())
}

/// "from v1.4.0 to v1.5.0", as it stands behind "What changed".
pub fn span(before: &str, after: &str) -> String {
    format!("from {before} to {}", if after == now().name { "the folder as it is now" } else { after })
}

fn is_whole(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The releases and days of a project. An error says what a person can do instead.
pub fn choices(root: &Path) -> Result<Choices, String> {
    const ELSE: &str = "Select a folder with an older copy of the project instead.";
    if !root.join(".git").exists() {
        return Err(format!("This folder has no Git history, so it has no older versions. {ELSE}"));
    }
    let git = reads(root);
    let log = git.text(&["log", "-n5000", "-z", "--first-parent", "--format=%H%x1f%cI%x1f%s", "HEAD"]).map_err(|e| {
        if e.contains("unknown revision") || e.contains("does not have any commits") || e.contains("bad revision") || e.contains("ambiguous argument") { format!("There are no commits here, so there is no older version. {ELSE}") } else { format!("Could not read the Git history: {e}. {ELSE}") }
    })?;
    let mut out = Choices::default();
    let mut seen = BTreeSet::new();
    for c in log.split('\0') {
        let p: Vec<&str> = c.splitn(3, '\x1f').collect();
        let [id, when, what] = p[..] else { continue };
        let Some(day) = when.get(..10).filter(|d| is_whole(id) && seen.insert(d.to_string())) else { continue };
        out.days.push(Version { name: long(day), about: format!("{} {what}", &id[..7]), day: day.into(), at: Some(Since::Version(id.into())) });
    }
    // A name in front of "^{}" is the commit behind a signed or annotated tag.
    let tags = git.text(&["for-each-ref", "--format=%(refname:strip=2)%00%(objecttype)%00%(objectname)%00%(*objecttype)%00%(*objectname)%00%(creatordate:short)%00%(contents:subject)%00", "refs/tags"])?;
    let mut parts = tags.split('\0').map(|s| s.trim_start_matches('\n'));
    while let (Some(name), Some(kind), Some(id), Some(kind2), Some(id2), Some(day), Some(what)) = (parts.next(), parts.next(), parts.next(), parts.next(), parts.next(), parts.next(), parts.next()) {
        let id = if kind == "commit" { id } else if kind2 == "commit" { id2 } else { continue };
        if is_whole(id) {
            out.releases.push(Version { name: name.into(), about: what.into(), day: day.into(), at: Some(Since::Version(id.into())) });
        }
    }
    // Of two on one day, the one with the higher name is the later one: v1.10 after v1.9, and v1.5.0 after v1.5.0-rc1.
    out.releases.sort_by(|a, b| b.day.cmp(&a.day).then_with(|| later(&b.name).cmp(&later(&a.name))).then_with(|| b.name.cmp(&a.name)));
    if git.text(&["rev-parse", "--is-shallow-repository"]).is_ok_and(|s| s.trim() == "true") {
        out.note = Some("This is a shallow clone with only the newest part of the history. Older releases may be missing. Use a full clone to see them.".into());
    } else if out.releases.is_empty() {
        out.note = Some("This project has no tagged releases. Select a date.".into());
    }
    Ok(out)
}

fn numbers(name: &str) -> Vec<u64> {
    name.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect()
}

/// A name as it sorts among releases, the later one higher: its numbers, whether it is final, and what comes behind the word
/// of a release that is not ("rc1", "beta.2"). For a final one the word is the letter behind its number, if it has one.
fn later(name: &str) -> (Vec<u64>, bool, String, Vec<u64>) {
    const NOT_FINAL: [&str; 11] = ["a", "alpha", "b", "beta", "c", "dev", "nightly", "pre", "preview", "rc", "snapshot"];
    let low = name.to_ascii_lowercase();
    let mut digit = false;
    let mut from = 0;
    // The letter of a release made after the numbered one, as in 1.0.2a.
    let mut patch = String::new();
    while let Some(c) = low[from..].chars().next() {
        let word: String = low[from..].chars().take_while(char::is_ascii_alphabetic).collect();
        // Only behind the version: the "pre" of "preview-app-1.2" is a part of the project's name.
        // A single letter needs a number behind it: 1.5a1 is an alpha, and 1.0.2a is the release after 1.0.2.
        let whole = word.len() > 1 || low[from + word.len()..].starts_with(|c: char| c.is_ascii_digit());
        if digit && whole && NOT_FINAL.contains(&word.as_str()) {
            return (numbers(&low[..from]), false, word.clone(), numbers(&low[from..]));
        }
        if word.len() == 1 && !whole && low[..from].ends_with(|c: char| c.is_ascii_digit()) {
            patch.clone_from(&word);
        }
        digit |= c.is_ascii_digit();
        from += word.len().max(if word.is_empty() { c.len_utf8() } else { 0 });
    }
    (numbers(&low), true, patch, vec![])
}

/// What most people want first: from the last release to now, or between the last two when nothing came after it.
pub fn usual(root: &Path, c: &Choices) -> (Option<Version>, Version) {
    let clean = crate::git::status(root).is_ok_and(|s| s.files.is_empty());
    let newest = c.days.first().and_then(|d| d.at.clone());
    match &c.releases[..] {
        [last, rest @ ..] if clean && last.at == newest => match rest.iter().find(|r| r.at != last.at) {
            Some(before) => (Some(before.clone()), last.clone()),
            None => (None, last.clone()),
        },
        [last, ..] => (Some(last.clone()), now()),
        [] => (c.days.get(usize::from(clean)).cloned(), now()),
    }
}

fn date(words: &str) -> Option<NaiveDate> {
    let w = words.split_whitespace().collect::<Vec<_>>().join(" ");
    ["%Y-%m-%d", "%d %B %Y", "%d %b %Y", "%B %d %Y", "%B %d, %Y", "%b %d %Y", "%b %d, %Y", "%d.%m.%Y"].iter().find_map(|f| NaiveDate::parse_from_str(&w, f).ok()).filter(|d| d.format("%Y").to_string().len() == 4)
}

/// A version by what a person types: "v1.5.0", "1.5.0", "last release", "2024-03-01", "1 March 2024", "now".
pub fn find(root: &Path, c: &Choices, words: &str) -> Result<Version, String> {
    let w = words.trim();
    let low = w.to_lowercase();
    match low.as_str() {
        "" => return Err("Type the name of a release or a date.".into()),
        "now" | "today" | "the folder as it is now" => return Ok(now()),
        "last release" | "the last release" | "latest" => {
            // A candidate is not a release yet. It is only given, under its own name, when there is nothing else.
            return c.releases.iter().find(|r| later(&r.name).1).or(c.releases.first()).cloned().ok_or_else(|| "This project has no tagged releases. Select a date.".into());
        }
        _ => {}
    }
    let named = |f: &dyn Fn(&str) -> bool| { let mut v = c.releases.iter().filter(|r| f(&r.name)); v.next().filter(|_| v.next().is_none()).cloned() };
    let bare = |s: &str| s.trim_start_matches(|c: char| !c.is_ascii_digit()).to_string();
    if let Some(v) = named(&|n| n == w).or_else(|| named(&|n| n.to_lowercase() == low)).or_else(|| low.starts_with(|c: char| c.is_ascii_digit()).then(|| named(&|n| bare(n) == low)).flatten()) {
        return Ok(v);
    }
    if let Some(d) = date(w) {
        // The day that each commit has where it was made, as the list of days has it. Git's own --until takes the time zone of
        // this computer, and would give a commit another day than the list does.
        let said = reads(root).text(&["log", "-z", "--first-parent", "--format=%H%x1f%cI%x1f%s", "HEAD"])?;
        let last = d.format("%Y-%m-%d").to_string();
        let found = said.split('\0').find(|c| c.split('\x1f').nth(1).and_then(|w| w.get(..10)).is_some_and(|day| day <= last.as_str()));
        let p: Vec<&str> = found.unwrap_or_default().trim().splitn(3, '\x1f').collect();
        let [id, when, what] = p[..] else {
            return Err(format!("The history here begins after {}. Its first date is {}.", d.format("%-d %B %Y"), c.days.last().map_or("unknown", |d| &d.name)));
        };
        let day = when.get(..10).unwrap_or_default();
        return Ok(Version { name: d.format("%-d %B %Y").to_string(), about: if day == d.to_string() { format!("{} {what}", &id[..7]) } else { format!("Last change before that date, {}: {} {what}", long(day), &id[..7]) }, day: day.into(), at: Some(Since::Version(id.into())) });
    }
    if w.len() >= 7 && w.len() <= 64 && w.bytes().all(|b| b.is_ascii_hexdigit()) {
        let said = reads(root).text(&["log", "-1", "--format=%H%x1f%cI%x1f%s", w, "--"]).unwrap_or_default();
        if let [id, when, what] = said.trim().splitn(3, '\x1f').collect::<Vec<_>>()[..] {
            return Ok(Version { name: w.into(), about: what.into(), day: when.get(..10).unwrap_or_default().into(), at: Some(Since::Version(id.into())) });
        }
    }
    if w.matches('/').count() == 2 && w.bytes().all(|b| b.is_ascii_digit() || b == b'/') {
        return Err(format!("{w} can be two dates. Write it as 2024-03-01."));
    }
    let some: Vec<&str> = c.releases.iter().take(5).map(|r| r.name.as_str()).collect();
    Err(format!("No release or date \"{w}\" found.{}", if some.is_empty() { " Write a date as 2024-03-01.".into() } else { format!(" Releases are {}{}.", some.join(", "), if c.releases.len() > 5 { " and others" } else { "" }) }))
}

/// How long files of two folders are compared. What is left then is named as not compared.
const PATIENCE: Duration = Duration::from_secs(120);

/// A project of its own inside this one, which Git calls a submodule.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Inner {
    pub path: String,
    /// Its commit, or nothing when it was not there.
    pub before: String,
    pub after: String,
}

/// What the list of changed files cannot show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unseen {
    pub inner: Vec<Inner>,
    /// Each a sentence for the person.
    pub words: Vec<String>,
}

/// The commit that a project inside this one stands on. `None` when its folder was never filled.
pub(crate) fn commit_in(dir: &Path) -> Option<String> {
    dir.join(".git").symlink_metadata().ok()?;
    reads(dir).text(&["rev-parse", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|s| is_whole(s))
}

/// The first dozen, and how many more there are.
fn few(v: &[String]) -> String {
    let more = v.len().saturating_sub(12);
    format!("{}{}", v[..v.len().min(12)].join(", "), if more > 0 { format!(" and {more} more") } else { String::new() })
}

pub fn unseen(root: &Path, from: &Since, to: Option<&Since>) -> Unseen {
    let mut out = Unseen::default();
    if matches!(from, Since::Folder(_)) || matches!(to, Some(Since::Folder(_))) {
        out.words.extend(ignored(root, from, to));
        return out;
    }
    let git = reads(root);
    // "160000 commit ID<tab>PATH" of a commit, "160000 ID 0<tab>PATH" of the list for the next one.
    let inner = |args: &[&str]| -> BTreeMap<String, String> {
        let said = git.text(args).unwrap_or_default();
        said.split('\0').filter_map(|l| l.strip_prefix("160000 ")?.split_once('\t')).filter_map(|(h, p)| Some((p.to_string(), h.split(' ').find(|w| is_whole(w))?.to_string()))).collect()
    };
    let tree = |rev: &str| inner(&["ls-tree", "-r", "-z", "--full-tree", rev]);
    let before = tree(from.rev());
    let after = match to {
        Some(t) => tree(t.rev()),
        None => inner(&["ls-files", "-s", "-z"]).into_iter().map(|(p, id)| { let now = commit_in(&root.join(&p)).unwrap_or(id); (p, now) }).collect(),
    };
    for p in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
        let of = |v: &BTreeMap<String, String>| v.get(p).cloned().unwrap_or_default();
        let one = Inner { path: p.clone(), before: of(&before), after: of(&after) };
        let name = |id: &str| if id.is_empty() { "not present" } else { id.get(..10).unwrap_or(id) }.to_string();
        let moved = if one.before == one.after { format!("commit {} in both versions", name(&one.after)) } else { format!("commit {} before, {} after", name(&one.before), name(&one.after)) };
        out.words.push(format!("{p} is a submodule: {moved}. {}", if to.is_none() { "Its changes were not compared, and uncommitted changes in it are not detected." } else { "Its changes were not compared, and it was not searched for names." }));
        out.inner.push(one);
    }
    if to.is_none() {
        // A small letter, or an S: the person told Git to take a file for unchanged.
        let hidden: Vec<String> = git.text(&["ls-files", "-v", "-z"]).unwrap_or_default().split('\0').filter_map(|l| l.split_once(' ')).filter(|(t, _)| *t == "S" || t.starts_with(|c: char| c.is_ascii_lowercase())).map(|(_, p)| p.to_string()).collect();
        if !hidden.is_empty() {
            out.words.push(format!("Marked in Git as assume-unchanged or skip-worktree, so a change in them is not detected: {}.", few(&hidden)));
        }
        let left: Vec<String> = git.text(&["ls-files", "-o", "-i", "--exclude-standard", "--directory", "-z"]).unwrap_or_default().split('\0').filter(|l| !l.is_empty()).map(String::from).collect();
        if !left.is_empty() {
            out.words.push(format!("Git ignores {} here (.gitignore), so they were not compared: {}.", if left.len() == 1 { "1 file or folder".to_string() } else { format!("{} files and folders", left.len()) }, few(&left)));
        }
    }
    out
}

/// Files that the project's own list of what to ignore keeps out of the comparison of two folders, and that are not the
/// same in both.
fn ignored(root: &Path, from: &Since, to: Option<&Since>) -> Vec<String> {
    let folder = |s: Option<&Since>| match s { None => Some(root.to_path_buf()), Some(Since::Folder(f)) => Some(f.clone()), _ => None };
    let (Some(a), Some(b)) = (folder(Some(from)), folder(to)) else { return vec![] };
    let (Ok(x), Ok(y)) = (Files::of(root, Some(from)), Files::of(root, to)) else { return vec![] };
    let ((p, p_all), (q, q_all)) = (everything(&a), everything(&b));
    let (p, q) = (Files::plain(&a, p), Files::plain(&b, q));
    let until = Instant::now() + PATIENCE / 2;
    let mut differ: Vec<&String> = vec![];
    for n in p.names().iter().chain(q.names().iter().filter(|n| !p.has(n))).filter(|n| !x.has(n) && !y.has(n)) {
        if !(p.has(n) && q.has(n)) || p.same(&q, n, until) != Some(true) {
            differ.push(n);
        }
    }
    let mut out = vec![];
    if !(p_all && q_all) {
        out.push(format!("One of the folders has more than {ALL} files with those that .gitignore names, so not all of those were compared."));
    }
    if differ.is_empty() {
        return out;
    }
    // A folder that has only ignored files is one name with a count.
    let mut tops: BTreeMap<String, Vec<&String>> = BTreeMap::new();
    for n in differ {
        let top = n.match_indices('/').map(|(i, _)| &n[..i]).find(|d| { let d = format!("{d}/"); !x.names().iter().chain(y.names()).any(|f| f.starts_with(&d)) });
        tops.entry(top.unwrap_or(n).to_string()).or_default().push(n);
    }
    let said: Vec<String> = tops.into_iter().flat_map(|(top, v)| if v.len() > 5 { vec![format!("{top} ({} files)", v.len())] } else { v.into_iter().cloned().collect() }).collect();
    out.push(format!("Listed in .gitignore, so not compared, but different in the two folders: {}.", few(&said)));
    out
}

/// More files than this in one folder are not looked through.
const ALL: usize = 200_000;

/// Every file below a folder but Git's own, also those that are ignored, and whether that was all of them. Links are
/// not followed.
fn everything(root: &Path) -> (Vec<String>, bool) {
    let (mut out, mut next) = (vec![], vec![root.to_path_buf()]);
    while let Some(d) = next.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Some(t) = e.file_type().ok().filter(|_| e.file_name() != ".git") else { continue };
            if t.is_dir() {
                next.push(e.path());
            } else if t.is_file() {
                out.extend(e.path().strip_prefix(root).ok().and_then(Path::to_str).map(|n| n.replace('\\', "/")));
            }
            if out.len() >= ALL {
                return (out, false);
            }
        }
    }
    (out, true)
}

/// Every file that is not the same in both versions.
pub fn changed(root: &Path, from: &Since, to: Option<&Since>) -> Result<Vec<Changed>, String> {
    let mut out: BTreeMap<String, &'static str> = BTreeMap::new();
    if matches!(from, Since::Folder(_)) || matches!(to, Some(Since::Folder(_))) {
        let (a, b) = (Files::of(root, Some(from))?, Files::of(root, to)?);
        if a.is_capped() || b.is_capped() {
            return Err(format!("One of the two folders has more than {} files. Select the project folder itself.", crate::files::MOST));
        }
        for n in a.names().iter().filter(|n| !b.has(n)) {
            out.insert(n.clone(), "deleted");
        }
        let until = Instant::now() + PATIENCE;
        for n in b.names() {
            if !a.has(n) {
                out.insert(n.clone(), "added");
                continue;
            }
            match a.same(&b, n, until) {
                Some(true) => {}
                Some(false) => _ = out.insert(n.clone(), "changed"),
                None => _ = out.insert(n.clone(), UNREAD),
            }
        }
    } else {
        let mut args = vec!["diff", "--raw", "--no-abbrev", "-z", "--no-renames", from.rev()];
        args.extend(to.map(Since::rev));
        args.push("--");
        let said = reads(root).text(&args)?;
        let mut p = said.split('\0');
        // Git goes by the time of a file here, and does not look into it: one that was written again with the same text counts as
        // changed. It gives such a file no name of its version (only zeros), so those are looked into below.
        let mut unsure: Vec<String> = vec![];
        while let (Some(s), Some(path)) = (p.next().filter(|s| !s.is_empty()), p.next()) {
            // ":100644 100644 <version before> <version now> M"
            let w: Vec<&str> = s.trim_start_matches(':').split(' ').collect();
            let state = w.last().copied().unwrap_or("");
            if matches!(w[..], [mode, now, _, version, "M"] if mode == now && mode.starts_with("100") && version.bytes().all(|b| b == b'0')) {
                unsure.push(path.into());
            }
            out.insert(path.into(), match state.as_bytes().first() { Some(b'A') => "added", Some(b'D') => "deleted", _ => "changed" });
        }
        if to.is_none() && !unsure.is_empty() {
            let (was, now) = (crate::record::versions(root, &unsure, Some(from)), crate::record::versions(root, &unsure, None));
            for f in unsure.iter().filter(|f| was.get(*f).is_some_and(|v| v != "gone" && now.get(*f) == Some(v))) {
                out.remove(f);
            }
        }
        if to.is_none() {
            let new = crate::git::status(root)?;
            for f in new.files.iter().filter(|f| f.open == Some(crate::git::Mark::Untracked)) {
                // Git took it out of its list, and the file is still there: it is the old one, or a changed one.
                out.insert(f.path.clone(), if out.contains_key(&f.path) { "changed" } else { "added" });
            }
        }
    }
    Ok(out.into_iter().map(|(path, state)| Changed { path, state }).collect())
}

/// One thing that was written when something was committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub day: String,
    pub by: String,
    pub what: String,
}

/// What Git knows of the way between two versions, for the report.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    /// Lines added and removed in each file. `None` for one that is not text, or that was not counted.
    pub lines: BTreeMap<String, Option<(u32, u32)>>,
    /// Git's name for each changed file before, and after.
    pub before: BTreeMap<String, String>,
    pub after: BTreeMap<String, String>,
    pub notes: Vec<Note>,
    /// What a person has to know about the two versions themselves.
    pub warnings: Vec<String>,
    /// The files that an app compared, with their SHA-256.
    pub sources: Vec<Source>,
    /// The commits that the two versions are.
    pub commits: (String, String),
}

/// Files above this have their lines not counted between two folders.
const COUNTED: usize = 1 << 20;

pub fn facts(root: &Path, m: &Machine, from: &Since, to: Option<&Since>) -> Facts {
    let mut f = Facts::default();
    let pieces: Vec<_> = m.parts.iter().flat_map(|p| &p.pieces).collect();
    let paths: Vec<String> = pieces.iter().map(|p| p.path.clone()).collect();
    (f.before, f.after) = (crate::record::versions(root, &paths, Some(from)), crate::record::versions(root, &paths, to));
    let folders = matches!(from, Since::Folder(_)) || matches!(to, Some(Since::Folder(_)));
    for p in &pieces {
        let compared = p.told.as_ref().is_some_and(|t| t.refused.is_none()) || p.with.is_some();
        if !compared && !folders {
            continue;
        }
        let (old, new) = (crate::told::one(root, &p.path, Some(from)), crate::told::one(root, &p.path, to));
        for (b, when) in [(&old, "before"), (&new, "after")].into_iter().filter(|_| compared) {
            if let Some(b) = b {
                f.sources.push(Source { name: format!("{}, {when}", p.path), sha256: quarter_report::sha256(b) });
            }
        }
        if folders {
            // A file that should be there and gave nothing has no count, and is never counted against nothing.
            let (gone, came) = (p.state == "deleted", p.state == "added");
            f.lines.insert(p.path.clone(), match (&old, &new) {
                (Some(a), Some(b)) => count(a, b),
                (None, Some(b)) if came => count(&[], b),
                (Some(a), None) if gone => count(a, &[]),
                _ => None,
            });
        }
    }
    if folders {
        return f;
    }
    let git = reads(root);
    let mut args = vec!["diff", "--numstat", "-z", "--no-renames", from.rev()];
    args.extend(to.map(Since::rev));
    args.push("--");
    let counted = git.text(&args);
    if let Err(e) = &counted {
        f.warnings.push(format!("Lines added and removed were not counted. Git failed: {e}."));
    }
    for l in counted.unwrap_or_default().split('\0') {
        if let [a, r, path] = l.splitn(3, '\t').collect::<Vec<_>>()[..] {
            f.lines.insert(path.into(), a.parse().ok().zip(r.parse().ok()));
        }
    }
    // Git has no count for a file that it does not know yet.
    for p in pieces.iter().filter(|p| p.state == "added" && !f.lines.contains_key(&p.path)).collect::<Vec<_>>() {
        if let Some(b) = crate::told::one(root, &p.path, to) {
            f.lines.insert(p.path.clone(), count(&[], &b));
        }
    }
    let end = to.map_or("HEAD", Since::rev);
    let id = |r: &str| git.text(&["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")]).map(|s| s.trim().to_string()).unwrap_or_default();
    f.commits = (id(from.rev()), to.map(|t| id(t.rev())).unwrap_or_default());
    if matches!(from, Since::Checkpoint(_)) || matches!(to, Some(Since::Checkpoint(_))) {
        return f;
    }
    let log = |a: &str, b: &str| git.text(&["log", "-n2000", "-z", "--no-merges", "--format=%cs%x1f%an%x1f%s", &format!("{a}..{b}"), "--"]).unwrap_or_default();
    let notes = |t: String| t.split('\0').filter_map(|c| { let p: Vec<&str> = c.splitn(3, '\x1f').collect(); let [day, by, what] = p[..] else { return None }; Some(Note { day: day.into(), by: by.into(), what: what.into() }) }).collect::<Vec<_>>();
    f.notes = notes(log(from.rev(), end));
    let lost = notes(log(end, from.rev())).len();
    if lost > 0 {
        f.warnings.push(if f.notes.is_empty() { "The version before is newer than the version after. The two may be swapped.".into() } else { format!("The histories of the two versions have diverged: {lost} {} in the version before but not in the version after.", if lost == 1 { "commit is" } else { "commits are" }) });
    }
    f
}

/// Lines added and removed, when both are text of a size that is quick to compare.
fn count(a: &[u8], b: &[u8]) -> Option<(u32, u32)> {
    if a.len().max(b.len()) > COUNTED || a.contains(&0) || b.contains(&0) {
        return None;
    }
    let (a, b) = (std::str::from_utf8(a).ok()?, std::str::from_utf8(b).ok()?);
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let ops = similar::capture_diff_slices_deadline(similar::Algorithm::Myers, &a, &b, Some(std::time::Instant::now() + std::time::Duration::from_secs(1)));
    Some(ops.iter().filter(|o| o.tag() != similar::DiffTag::Equal).fold((0, 0), |(p, q), o| (p + o.new_range().len() as u32, q + o.old_range().len() as u32)))
}

/// Where what was decided about a project is kept: in the person's own data folder, by the place of the project.
pub(crate) fn apart(root: &Path) -> Option<PathBuf> {
    use sha2::{Digest, Sha256};
    // Only a name is made of it, so it stays as the system writes it: what was kept under that name is found again.
    let full = root.canonicalize().ok()?;
    let name: String = Sha256::digest(full.to_string_lossy().as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
    Some(crate::api::data_dir()?.join("reviews").join(format!("{name}.json")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_comes_after_its_candidates() {
        let mut v = ["v1.5.0", "v1.5.0-rc1", "v1.10.0-beta.2", "v1.5.0-rc10", "v1.5.0-rc2", "v1.4.9", "v1.5.0-1", "v1.10.0-alpha", "v1.5.1rc1"];
        v.sort_by_key(|n| later(n));
        assert_eq!(v, ["v1.4.9", "v1.5.0-rc1", "v1.5.0-rc2", "v1.5.0-rc10", "v1.5.0", "v1.5.0-1", "v1.5.1rc1", "v1.10.0-alpha", "v1.10.0-beta.2"]);
        assert!(later("1.5a1") < later("1.5") && later("1.0.2") < later("1.0.2a"));
        assert!(later("beta-app-1.2").1, "the word is in the project's name");
    }
}

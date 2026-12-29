//! What changed in a vendor SDK upgrade (row 115): `kernel-cli sdk-diff OLD NEW [--repo PROJECT] [--out FILE]`.
//!
//! Every file of the two folders is compared by its bytes: added, removed, changed (with the lines added and taken out).
//! With `--repo` it also says which changed or removed headers the project includes (by file name), and which `#define`
//! and function names of them are gone and still stand in the project's sources. This finds by text, so it can only warn:
//! two folders that differ are never PASS. `--out` writes the line differences into a new file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use similar::{ChangeTag, TextDiff};

use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet;

pub const USAGE: &str = "kernel-cli sdk-diff OLD_FOLDER NEW_FOLDER [--repo PROJECT] [--out DIFF.txt] [--json]\n\nExit 0 the two are the same, 3 the project uses a name that is gone or includes a removed header, 5 they differ (read the list), 2 bad input.";

/// The files below a folder, by their path in it. Links are refused: they can lead anywhere.
fn files(root: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))? {
            let e = e.map_err(|e| format!("{}: {e}", d.display()))?;
            let (p, kind) = (e.path(), e.file_type().map_err(|e| e.to_string())?);
            if e.file_name() == ".git" {
                continue;
            }
            if kind.is_dir() {
                todo.push(p);
            } else if kind.is_file() {
                let rel = p.strip_prefix(root).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
                out.insert(rel, p);
                if out.len() > 100_000 {
                    return Err(format!("{}: more than 100,000 files", root.display()));
                }
            } else {
                return Err(format!("{} is a link or a special file: it is not followed, so the folders cannot be compared", p.display()));
            }
        }
    }
    if out.is_empty() {
        return Err(format!("{} has no files", root.display()));
    }
    Ok(out)
}

fn read(p: &Path) -> Result<Vec<u8>, String> {
    if std::fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?.len() > 64 << 20 {
        return Err(format!("{} is larger than 64 MiB", p.display()));
    }
    std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'))
}

/// The names a header gives: of its `#define` lines, and every word just before a `(`.
fn names(text: &str) -> BTreeSet<String> {
    const NOT: [&str; 6] = ["if", "for", "while", "switch", "return", "sizeof"];
    let mut out = BTreeSet::new();
    for l in text.lines() {
        if let Some(d) = l.trim_start().strip_prefix('#').map(str::trim_start).and_then(|r| r.strip_prefix("define")) {
            out.extend(words(d).next().map(str::to_string));
        }
        for (i, _) in l.match_indices('(') {
            let head = l[..i].trim_end();
            let start = head.rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(0, |j| j + head[j..].chars().next().map_or(1, char::len_utf8));
            let w = &head[start..];
            if w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && !NOT.contains(&w) {
                out.insert(w.to_string());
            }
        }
    }
    out
}

fn header(p: &str) -> bool {
    [".h", ".hpp", ".hh", ".inc"].iter().any(|e| p.to_lowercase().ends_with(e))
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo", "out"], &["json"], USAGE)?;
    let dirs = o.files(2, USAGE)?;
    let (a, b) = (files(Path::new(&dirs[0]))?, files(Path::new(&dirs[1]))?);
    // The project's own sources: the SDK folders are left out when they stand inside it.
    let mut project: Vec<(String, String)> = vec![];
    if let Some(repo) = o.one("repo")? {
        let skip: Vec<PathBuf> = dirs.iter().filter_map(|d| crate::place::real(d).ok()).collect();
        let root = Path::new(repo);
        for (rel, p) in files(root)? {
            let low = rel.to_lowercase();
            if [".c", ".h", ".cpp", ".cc", ".hpp", ".cxx", ".s", ".ino"].iter().any(|e| low.ends_with(e)) && !crate::place::real(&p).is_ok_and(|c| skip.iter().any(|s| c.starts_with(s))) {
                project.push((rel, String::from_utf8_lossy(&read(&p)?).into_owned()));
            }
        }
    }
    let included: BTreeSet<String> = project
        .iter()
        .flat_map(|(_, t)| t.lines())
        .filter_map(|l| l.trim_start().strip_prefix('#').map(str::trim_start).and_then(|r| r.strip_prefix("include")))
        .filter_map(|r| r.trim().get(1..).and_then(|r| r.split(['"', '>']).next()).and_then(|p| p.rsplit('/').next()).map(str::to_string))
        .collect();
    let used: BTreeSet<&str> = project.iter().flat_map(|(_, t)| words(t)).collect();
    let (mut added, mut removed, mut changed, mut same) = (vec![], vec![], vec![], 0usize);
    let mut diff = String::new();
    let (mut new_names, mut gone): (BTreeSet<String>, BTreeMap<String, String>) = (BTreeSet::new(), BTreeMap::new());
    for (rel, p) in &b {
        if header(rel) {
            new_names.extend(names(&String::from_utf8_lossy(&read(p)?)));
        }
        if !a.contains_key(rel) {
            added.push(rel.clone());
        }
    }
    for (rel, p) in &a {
        let old = read(p)?;
        let new = match b.get(rel) {
            Some(q) => Some(read(q)?),
            None => None,
        };
        if new.as_ref() == Some(&old) {
            same += 1;
            continue;
        }
        let old_text = String::from_utf8_lossy(&old);
        if header(rel) {
            for n in names(&old_text) {
                gone.entry(n).or_insert_with(|| rel.clone());
            }
        }
        match new {
            None => removed.push(rel.clone()),
            Some(new) => {
                if old.contains(&0) || new.contains(&0) {
                    changed.push((rel.clone(), "binary".to_string()));
                    continue;
                }
                let new_text = String::from_utf8_lossy(&new);
                let d = TextDiff::from_lines(old_text.as_ref(), new_text.as_ref());
                let (mut plus, mut minus) = (0, 0);
                for c in d.iter_all_changes() {
                    match c.tag() {
                        ChangeTag::Insert => plus += 1,
                        ChangeTag::Delete => minus += 1,
                        ChangeTag::Equal => {}
                    }
                }
                if o.one("out")?.is_some() {
                    diff += &d.unified_diff().header(&format!("old/{rel}"), &format!("new/{rel}")).to_string();
                }
                changed.push((rel.clone(), format!("+{plus} -{minus} lines")));
            }
        }
    }
    let base = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    let mut head = vec![];
    for (w, list) in [("Added", &added), ("Removed", &removed)] {
        head.extend(list.iter().map(|p| format!("{w}: {p}")));
    }
    head.extend(changed.iter().map(|(p, n)| format!("Changed: {p} ({n})")));
    let mut lines = vec![];
    for p in removed.iter().filter(|p| header(p) && included.contains(&base(p)) && !b.keys().any(|q| base(q) == base(p))) {
        lines.push(Line::new(verdict(&format!("Header {p}"), None, "removed, and the project includes a header of this name".into(), None, None, "", answer(false)), ""));
    }
    for (n, from) in gone.iter().filter(|(n, _)| !new_names.contains(*n) && used.contains(n.as_str())) {
        let at: Vec<&str> = project.iter().filter(|(_, t)| words(t).any(|w| w == n)).map(|(p, _)| p.as_str()).take(3).collect();
        lines.push(Line::new(verdict(&format!("Name {n}"), None, format!("was in {from}, is in no header of the new SDK, and stands in {}", at.join(", ")), None, None, "", answer(false)), ""));
    }
    let differ = added.len() + removed.len() + changed.len();
    if differ == 0 {
        lines.push(Line::new(verdict("Upgrade", None, format!("all {same} files are the same bytes"), None, None, "", answer(true)), ""));
    } else {
        for (p, _) in changed.iter().filter(|(p, _)| included.contains(&base(p))) {
            lines.push(Line::open(&format!("Header {p}"), "changed, and the project includes it: read the difference"));
        }
        lines.push(Line::open("Upgrade", if o.one("repo")?.is_some() { "the folders differ; names are found by text, so no finding here does not mean the upgrade is safe: build and test" } else { "the folders differ; give --repo to see what the project uses of it" }));
    }
    if let Some(out) = o.one("out")? {
        sheet::write_new(Path::new(out), diff.as_bytes())?;
        head.push(format!("The line differences are in {out}."));
    }
    let out = Out { title: "Vendor SDK: what changed".into(), head, facts: vec![("added".into(), added.len().to_string()), ("removed".into(), removed.len().to_string()), ("changed".into(), changed.len().to_string()), ("the same".into(), same.to_string())], lines, notes: vec![], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

//! Resolve merge conflicts: `kernel-cli conflicts [--repo DIR]` lists the files in conflict and each place in them with
//! both sides (and the base, when git wrote it). `kernel-cli conflicts --file PATH --take 1=ours,2=theirs,3=both
//! [--with 4=FILE] [--stage]` writes the choice for each named place and leaves the others as they are. `--stage` adds the
//! file to git, which marks it resolved; it is refused while a marker is left.
//!
//! Exit 0 no conflict is left, 3 one is left, 5 a file in conflict has no markers to read (one side deleted it, or it is
//! not text), 2 bad input. The merge or rebase itself is finished with git commit or git rebase --continue.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli conflicts [--repo DIR] [--json]\nkernel-cli conflicts --file PATH --take N=ours|theirs|both|base,... [--with N=FILE] [--stage] [--repo DIR]\n\n  --file   a file in conflict, from the project's top folder\n  --take   what to keep at place N (both is ours then theirs)\n  --with   at place N, the text of a file of yours\n  --stage  add the file to git when no marker is left; like git add, it runs the project's Git filters, so the folder has to be trusted in the Kernel window\n\nExit 0 none left, 3 one left, 5 one cannot be read, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

#[derive(Debug, Default, PartialEq)]
struct Hunk {
    /// Line of the `<<<<<<<` marker, from 1.
    line: usize,
    ours_name: String,
    theirs_name: String,
    ours: String,
    base: Option<String>,
    theirs: String,
}

#[derive(Debug)]
enum Part {
    Plain(String),
    Conflict(Hunk),
}

/// A marker is exactly seven of its sign, then the end of the line or a space.
fn marker<'a>(line: &'a str, sign: char) -> Option<&'a str> {
    let t = line.trim_end_matches(['\n', '\r']);
    let rest = t.strip_prefix(&sign.to_string().repeat(7))?;
    if rest.is_empty() { Some("") } else { rest.strip_prefix(' ') }
}

fn parse(text: &str) -> Result<Vec<Part>, String> {
    let mut parts = vec![];
    let mut plain = String::new();
    // 0 outside, 1 ours, 2 base, 3 theirs.
    let (mut at, mut h) = (0, Hunk::default());
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let n = i + 1;
        if let Some(name) = marker(line, '<') {
            if at != 0 {
                return Err(format!("line {n}: a conflict starts inside another"));
            }
            parts.push(Part::Plain(std::mem::take(&mut plain)));
            (at, h) = (1, Hunk { line: n, ours_name: name.to_string(), ..Hunk::default() });
        } else if at == 1 && marker(line, '|').is_some() {
            (at, h.base) = (2, Some(String::new()));
        } else if (at == 1 || at == 2) && marker(line, '=') == Some("") {
            at = 3;
        } else if at == 3 && marker(line, '=') == Some("") {
            return Err(format!("line {n}: a second ======= in the conflict of line {}: where one side ends and the other begins cannot be told. Edit this file by hand", h.line));
        } else if at == 0 && (marker(line, '>').is_some() || marker(line, '|').is_some()) {
            return Err(format!("line {n}: a conflict marker with no <<<<<<< before it: the file was half edited by hand"));
        } else if at == 3 && marker(line, '>').is_some() {
            h.theirs_name = marker(line, '>').unwrap_or_default().to_string();
            parts.push(Part::Conflict(std::mem::take(&mut h)));
            at = 0;
        } else {
            match at {
                0 => plain.push_str(line),
                1 => h.ours.push_str(line),
                2 => h.base.get_or_insert_default().push_str(line),
                _ => h.theirs.push_str(line),
            }
        }
    }
    if at != 0 {
        return Err(format!("the conflict in line {} is never closed", h.line));
    }
    parts.push(Part::Plain(plain));
    Ok(parts)
}

fn hunks(parts: &[Part]) -> impl Iterator<Item = &Hunk> {
    parts.iter().filter_map(|p| match p {
        Part::Conflict(h) => Some(h),
        Part::Plain(_) => None,
    })
}

fn render(h: &Hunk, eol: &str) -> String {
    let base = h.base.as_ref().map_or_else(String::new, |b| format!("|||||||{eol}{b}"));
    let name = |n: &str| if n.is_empty() { String::new() } else { format!(" {n}") };
    format!("<<<<<<<{}{eol}{}{base}======={eol}{}>>>>>>>{}{eol}", name(&h.ours_name), h.ours, h.theirs, name(&h.theirs_name))
}

/// Puts the choice in for each named place. Places that are not named stay with their markers.
fn resolve(parts: &[Part], take: &BTreeMap<usize, String>, eol: &str) -> (String, usize) {
    let (mut out, mut n, mut left) = (String::new(), 0, 0);
    for p in parts {
        match p {
            Part::Plain(t) => out.push_str(t),
            Part::Conflict(h) => {
                n += 1;
                match take.get(&n) {
                    Some(t) => out.push_str(t),
                    None => {
                        left += 1;
                        out.push_str(&render(h, eol));
                    }
                }
            }
        }
    }
    (out, left)
}

/// What happened to a file that does not stand on both sides, by the stages Git keeps of it: 1 the base, 2 ours, 3 theirs.
/// Without a base nobody deleted it: one side added it, or gave this name to another file.
fn one_sided(stages: &BTreeSet<u8>) -> &'static str {
    let has = |n: u8| stages.contains(&n);
    match (has(1), has(2), has(3)) {
        (true, true, _) => "theirs deleted it, ours changed it: keep it with git add, or drop it with git rm",
        (true, false, true) => "ours deleted it, theirs changed it: keep it with git add, or drop it with git rm",
        (true, false, false) => "both sides deleted it or gave it another name: look for the new names, then drop this one with git rm",
        (false, true, _) => "only ours has it, added or renamed to this name: keep it with git add, or drop it with git rm",
        (false, false, _) => "only theirs has it, added or renamed to this name: keep it with git add, or drop it with git rm",
    }
}

fn show(t: &str) -> String {
    if t.is_empty() { "    (nothing)\n".into() } else { t.lines().map(|l| format!("    {l}\n")).collect() }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo", "file", "take", "with"], &["json", "stage"], USAGE)?;
    o.files(0, USAGE)?;
    let start = o.one("repo")?.unwrap_or(".");
    let root = crate::api::top_folder(&std::path::absolute(start).map_err(|e| e.to_string())?);
    let git = quarter_engine::git::reads(&root);
    let first = |e: String| e.lines().next().unwrap_or("git did not answer").to_string();
    // Each line of `ls-files -u` is "mode hash stage<tab>path"; stage 1 is the base, 2 ours, 3 theirs.
    let unmerged = git.text(&["ls-files", "-u", "-z"]).map_err(first)?;
    let mut files = BTreeMap::<String, BTreeSet<u8>>::new();
    for rec in unmerged.split('\0').filter(|r| !r.is_empty()) {
        let (info, path) = rec.split_once('\t').ok_or("git ls-files gave a line that is not read")?;
        let stage = info.rsplit(' ').next().and_then(|s| s.parse().ok()).ok_or("git ls-files gave a line that is not read")?;
        files.entry(path.to_string()).or_default().insert(stage);
    }

    if let Some(file) = o.one("file")? {
        let takes = o.one("take")?;
        let with = o.many("with");
        if Path::new(file).is_absolute() || Path::new(file).components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return Err("--file is a path inside the project".into());
        }
        if !files.contains_key(file) {
            return Err(format!("{file} is not in conflict"));
        }
        // Every part of the path: a folder that is a link leads out of the project as well.
        let mut path = root.clone();
        for c in Path::new(file).components() {
            path.push(c);
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_symlink()) {
                return Err(format!("{file} is or goes through a link: resolve it with git"));
            }
        }
        let text = field::read_text(&path.to_string_lossy())?;
        let parts = parse(&text).map_err(|e| format!("{file}: {e}"))?;
        let count = hunks(&parts).count();
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let mut take = BTreeMap::new();
        let place = |n: &str| n.parse::<usize>().ok().filter(|n| (1..=count).contains(n)).ok_or_else(|| format!("{file} has places 1 to {count}, not {n}"));
        for part in takes.map(|t| t.split(',').collect::<Vec<_>>()).unwrap_or_default() {
            let (n, how) = part.split_once('=').ok_or_else(|| format!("--take \"{part}\" is not like 1=ours"))?;
            let n = place(n)?;
            let h = hunks(&parts).nth(n - 1).ok_or("no such place")?;
            let t = match how {
                "ours" => h.ours.clone(),
                "theirs" => h.theirs.clone(),
                "both" => format!("{}{}", h.ours, h.theirs),
                "base" => h.base.clone().ok_or("git wrote no base for this place (set merge.conflictStyle to diff3)")?,
                v => return Err(format!("--take is ours, theirs, both or base, not {v}")),
            };
            if take.insert(n, t).is_some() {
                return Err(format!("place {n} is chosen twice"));
            }
        }
        for part in with {
            let (n, from) = part.split_once('=').ok_or_else(|| format!("--with \"{part}\" is not like 1=FILE"))?;
            let mut t = std::fs::read_to_string(from).map_err(|e| format!("{from} cannot be read: {e}"))?;
            if !t.is_empty() && !t.ends_with('\n') {
                t += eol;
            }
            if take.insert(place(n)?, t).is_some() {
                return Err(format!("place {n} is chosen twice"));
            }
        }
        if take.is_empty() && !o.flag("stage") {
            return Err("name a choice with --take or --with, or use --stage".into());
        }
        let (out, left) = resolve(&parts, &take, eol);
        if o.flag("stage") && left > 0 {
            return Err(format!("{left} of {count} places in {file} would still be in conflict: nothing was written or staged"));
        }
        if o.flag("stage") {
            // A lone ======= that neither side had is what is left of a marker.
            let dividers = |t: &str| t.lines().filter(|l| marker(l, '=') == Some("")).count();
            let side = |n: u8| git.text(&["cat-file", "-p", &format!(":{n}:{file}")]).map_or(0, |t| dividers(&t));
            if dividers(&out) > side(2).max(side(3)) {
                return Err(format!("{file} would hold a ======= line that neither side has: a marker is left. Nothing was written or staged"));
            }
            // `git add` runs the filters that the project's Git settings name. Asked before the file is written, so that a
            // refusal changes nothing.
            crate::run_task::trusted(&root)?;
        }
        if !take.is_empty() {
            std::fs::write(&path, out).map_err(|e| format!("{file} cannot be written: {e}"))?;
        }
        let mut said = format!("{file}: {} of {count} places resolved, {left} left\n", take.len());
        if o.flag("stage") {
            crate::git::stage(&root, &[file.to_string()]).map_err(first)?;
            said += &format!("{file} is staged. Finish with git commit (or git rebase --continue) when no file is left.\n");
        }
        return Ok((said, if left == 0 { 0 } else { 3 }));
    }
    if o.one("take")?.is_some() || o.flag("stage") {
        return Err("--take and --stage go with --file PATH".into());
    }
    let mut lines = vec![];
    let mut body = String::new();
    for (file, stages) in &files {
        let what = format!("{file} is resolved");
        if !(stages.contains(&2) && stages.contains(&3)) {
            lines.push(Line::open(&what, one_sided(stages)));
            continue;
        }
        let read = field::read_text(&root.join(file).to_string_lossy()).and_then(|t| parse(&t));
        let parts = match read {
            Ok(p) => p,
            Err(e) => {
                lines.push(Line::open(&what, e));
                continue;
            }
        };
        let count = hunks(&parts).count();
        for (i, h) in hunks(&parts).enumerate() {
            body += &format!("{file} place {} (line {})\n  ours {}\n{}", i + 1, h.line, h.ours_name, show(&h.ours));
            if let Some(b) = &h.base {
                body += &format!("  base\n{}", show(b));
            }
            body += &format!("  theirs {}\n{}", h.theirs_name, show(&h.theirs));
        }
        if count == 0 {
            lines.push(Line::open(&what, "no markers are left in it, or it is not text: check it and git add it"));
        } else {
            lines.push(Line::new(verdict(&what, None, format!("{count} places in conflict"), None, None, "", answer(false)), ""));
        }
    }
    if files.is_empty() {
        lines.push(Line::new(verdict("No merge conflict", None, "git has no unmerged file".into(), None, None, "", answer(true)), ""));
    }
    let out = Out { title: "Merge conflicts".into(), head: vec![], facts: vec![("files in conflict".into(), files.len().to_string())], lines, notes: vec![], differs: false };
    let (text, code) = field::finish(&out, o.flag("json"));
    Ok((if o.flag("json") { text } else { format!("{body}{text}") }, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `a.c` renamed to `b.c` by us and to `c.c` by them: Git keeps stage 1 of a.c, 2 of b.c and 3 of c.c.
    #[test]
    fn a_file_renamed_on_both_sides_is_told_as_it_was() {
        let of = |s: &[u8]| one_sided(&s.iter().copied().collect());
        assert!(of(&[1]).starts_with("both sides deleted it"));
        assert!(of(&[2]).starts_with("only ours has it"));
        assert!(of(&[3]).starts_with("only theirs has it"));
        assert!(of(&[1, 2]).starts_with("theirs deleted it, ours changed it"));
        assert!(of(&[1, 3]).starts_with("ours deleted it, theirs changed it"));
    }
}

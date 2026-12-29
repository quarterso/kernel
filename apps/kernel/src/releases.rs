//! Release notes and the version record with its board and bootloader matrix (row 120):
//! `kernel-cli release-notes --releases RELEASES.csv --version V --tested TESTED.csv [--image FILE] [--repo FOLDER] [--out NOTES.md]`.
//!
//! RELEASES.csv, oldest first: `version,date,sha256,boards,bootloaders,notes,tag` (boards and bootloaders: lists with
//! semicolons). TESTED.csv: `version,board,bootloader,result,date`, result `pass` or `fail`. Every board of the release
//! with every bootloader of it needs a test row: no row is Not checked, a fail is FAIL (the newest date counts).
//! `--image` is held against the recorded SHA-256. `--repo` adds the commits between the tag of the release before and this
//! one's (git, read only).

use std::path::Path;

use sha2::{Digest, Sha256};

use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet::{self, md};

pub const USAGE: &str = "kernel-cli release-notes --releases RELEASES.csv --version V --tested TESTED.csv [--image FILE] [--repo FOLDER] [--out NOTES.md] [--json]\n\n  RELEASES.csv  version,date,sha256,boards,bootloaders,notes,tag\n  TESTED.csv    version,board,bootloader,result,date\n\nExit 0 every combination passed and the record is whole, 3 one failed or the image differs, 5 something is not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["releases", "version", "tested", "image", "repo", "out"], &["json"], USAGE)?;
    o.files(0, USAGE)?;
    let rel = sheet::read(o.need("releases", USAGE)?, &["version", "date", "sha256", "boards", "bootloaders", "notes", "tag"], &[])?;
    let tested = sheet::read(o.need("tested", USAGE)?, &["version", "board", "bootloader", "result", "date"], &[])?;
    let version = o.need("version", USAGE)?;
    let hits: Vec<usize> = (0..rel.rows.len()).filter(|i| rel.get(&rel.rows[*i], "version") == version).collect();
    let [at] = hits.as_slice() else { return Err(format!("{}: {} rows of version {version}, one is needed", rel.name, hits.len())) };
    let r = &rel.rows[*at];
    let g = |c: &str| rel.get(r, c);
    let mut lines = vec![];
    let line = |what: String, found: String, ok: bool| Line::new(verdict(&what, None, found, None, None, "", answer(ok)), "");
    for c in ["date", "notes"] {
        if g(c).is_empty() {
            lines.push(Line::open(c, format!("the record has no {c}")));
        }
    }
    let want = g("sha256").to_lowercase();
    let want_ok = want.len() == 64 && want.bytes().all(|b| b.is_ascii_hexdigit());
    match o.one("image")? {
        _ if !want_ok => lines.push(Line::open("Image", "the record has no SHA-256 of 64 hex digits")),
        None => lines.push(Line::open("Image", "no --image: the file was not held against the record")),
        Some(p) => {
            let bytes = std::fs::read(p).map_err(|e| format!("{p}: {e}"))?;
            let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            lines.push(line("Image".into(), if got == want { format!("SHA-256 {got}") } else { format!("SHA-256 {got}, recorded {want}") }, got == want && !bytes.is_empty()));
        }
    }
    let (boards, loaders) = (sheet::items(g("boards")), sheet::items(g("bootloaders")));
    if boards.is_empty() || loaders.is_empty() {
        lines.push(Line::open("Matrix", "the release names no boards or no bootloaders"));
    }
    let mut matrix = format!("| Board | {} |\n|---|{}\n", loaders.iter().map(|l| format!("bootloader {}", md(l))).collect::<Vec<_>>().join(" | "), "---|".repeat(loaders.len()));
    for t in &tested.rows {
        let (v, b, l, res, date) = (tested.get(t, "version"), tested.get(t, "board"), tested.get(t, "bootloader"), tested.get(t, "result"), tested.get(t, "date"));
        if res != "pass" && res != "fail" {
            return Err(format!("{}: line {}: the result is pass or fail, not \"{res}\"", tested.name, t.line));
        }
        if chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() {
            return Err(format!("{}: line {}: the date is YYYY-MM-DD", tested.name, t.line));
        }
        if v == version && !(boards.contains(&b) && loaders.contains(&l)) {
            lines.push(Line::open(&format!("Test of {b} with {l}"), "the release does not name this board or bootloader"));
        }
    }
    for b in &boards {
        matrix += &format!("| {} |", md(b));
        for l in &loaders {
            let mine: Vec<(chrono::NaiveDate, &str)> = tested.rows.iter().filter(|t| tested.get(t, "version") == version && tested.get(t, "board") == *b && tested.get(t, "bootloader") == *l).filter_map(|t| Some((chrono::NaiveDate::parse_from_str(tested.get(t, "date"), "%Y-%m-%d").ok()?, tested.get(t, "result")))).collect();
            let what = format!("Board {b} with bootloader {l}");
            let newest = mine.iter().map(|m| m.0).max();
            let cell = match newest {
                None => {
                    lines.push(Line::open(&what, "no test is written for it"));
                    "not tested".to_string()
                }
                Some(d) => {
                    // Two answers on the newest day: the fail counts.
                    let pass = mine.iter().filter(|m| m.0 == d).all(|m| m.1 == "pass");
                    let word = if pass { "pass" } else { "fail" };
                    lines.push(line(what, format!("{word} on {d}"), pass));
                    format!("{word} {d}")
                }
            };
            matrix += &format!(" {cell} |");
        }
        matrix += "\n";
    }
    let mut commits = String::new();
    if let Some(repo) = o.one("repo")? {
        let prev = at.checked_sub(1).map(|i| rel.get(&rel.rows[i], "tag"));
        let tag = g("tag");
        let plain = |t: &str| !t.is_empty() && !t.starts_with('-') && !t.contains("..") && !t.contains(char::is_whitespace);
        match prev {
            Some(p) if plain(p) && plain(tag) => {
                let range = format!("{p}..{tag}");
                match quarter_engine::git::reads(Path::new(repo)).text(&["log", "--no-merges", "--format=- %s (%h)", &range, "--"]) {
                    Ok(l) if l.trim().is_empty() => lines.push(Line::open("Commits", format!("none between {p} and {tag}"))),
                    Ok(l) => commits = format!("\n## Commits since {p}\n\n{}\n", l.trim_end()),
                    Err(e) => lines.push(Line::open("Commits", format!("git cannot list {range}: {e}"))),
                }
            }
            _ => lines.push(Line::open("Commits", "the release, or the one before it, has no tag in the record")),
        }
    }
    let notes = sheet::items(g("notes")).iter().map(|n| format!("- {n}\n")).collect::<String>();
    let mut head = vec![];
    if let Some(out) = o.one("out")? {
        let doc = format!("# Release {version}, {}\n\nImage SHA-256: {}\n\n## Changes\n\n{notes}\n## Tested boards and bootloaders\n\n{matrix}{commits}", g("date"), if want_ok { want.as_str() } else { "not recorded" });
        sheet::write_new(Path::new(out), doc.as_bytes())?;
        head.push(format!("The release notes are in {out}."));
    }
    let out = Out { title: format!("Release {version}"), head, facts: vec![("boards".into(), boards.join(", ")), ("bootloaders".into(), loaders.join(", "))], lines, notes: vec!["the test results are the ones written into TESTED.csv".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

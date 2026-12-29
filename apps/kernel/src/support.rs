//! Technical documentation and the support period of each product: `kernel-cli support PRODUCTS.csv`.
//!
//! ```text
//! product,release,placed,expected_use_years,support_until,keep_until,documents
//! pump,2.1,2026-03-01,8,2031-03-01,2036-03-01,docs/pump-2.1
//! ```
//!
//! The rules are those of the EU Cyber Resilience Act (Regulation 2024/2847, Article 13(8) and 13(13); read the law for
//! your case): the support period is at least 5 years from the day the product is placed on the market, or the expected
//! use time when that is shorter; the technical documentation is kept 10 years from that day, or to the end of the support
//! period when that is later. `documents` is a folder beside the file. `--record` writes its MANIFEST.sha256 (never over
//! one that is there); afterwards every file in the manifest must be there unchanged, so a kept set is shown to be the
//! one that was released. `--require NAME,NAME` names the documents each set must hold.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{Months, NaiveDate};
use sha2::{Digest, Sha256};

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli support PRODUCTS.csv [--record] [--require FILE,FILE] [--today DATE] [--json]\n\n  PRODUCTS  product,release,placed,expected_use_years,support_until,keep_until,documents\n  --record  write MANIFEST.sha256 into each documents folder that has none\n  --require files that each documents folder must hold\n  --today   the day to count from (default: today)\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

const HEAD: &str = "product,release,placed,expected_use_years,support_until,keep_until,documents";
const MANIFEST: &str = "MANIFEST.sha256";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn date(s: &str, what: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| format!("{what}: \"{s}\" is not a date like 2026-09-02"))
}

fn years(d: NaiveDate, n: u32) -> Result<NaiveDate, String> {
    d.checked_add_months(Months::new(n * 12)).ok_or_else(|| "a date is out of range".to_string())
}

/// Every file under the folder, by its path from it with `/`, with its SHA-256. A link is refused.
fn hashes(dir: &Path, at: &Path, out: &mut BTreeMap<String, String>) -> Result<(), String> {
    for e in std::fs::read_dir(at).map_err(|e| format!("{} cannot be read: {e}", at.display()))? {
        let p = e.map_err(|e| e.to_string())?.path();
        let meta = std::fs::symlink_metadata(&p).map_err(|e| e.to_string())?;
        if meta.is_symlink() {
            return Err(format!("{} is a link: the kept set must hold the files themselves", p.display()));
        }
        if meta.is_dir() {
            hashes(dir, &p, out)?;
            continue;
        }
        let name = p.strip_prefix(dir).unwrap_or(&p).to_string_lossy().replace('\\', "/");
        if name == MANIFEST {
            continue;
        }
        if out.len() >= 10_000 || meta.len() > 512 * 1024 * 1024 {
            return Err(format!("{} holds too much for this command", dir.display()));
        }
        let bytes = std::fs::read(&p).map_err(|e| format!("{} cannot be read: {e}", p.display()))?;
        out.insert(name, Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect());
    }
    Ok(())
}

/// A folder of documents lies inside the folder of the products file: not named by a full path or with `..`, and not
/// reached through a link.
fn inside(base: &Path, named: &str) -> Result<PathBuf, String> {
    use std::path::Component;
    let mut at = if base.as_os_str().is_empty() { PathBuf::from(".") } else { base.to_path_buf() };
    for c in Path::new(named).components() {
        match c {
            Component::Normal(x) => at.push(x),
            Component::CurDir => continue,
            _ => return Err(format!("the documents folder {named} must be a path inside the folder of the products file, without ..")),
        }
        if std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_symlink()) {
            return Err(format!("the documents folder {named} goes through a link"));
        }
    }
    Ok(at)
}

fn documents(dir: &Path, record: bool, require: &[&str]) -> Result<(Option<bool>, String), String> {
    if !dir.is_dir() {
        return Ok((Some(false), "the documents folder is not there".into()));
    }
    let mut now = BTreeMap::new();
    hashes(dir, dir, &mut now)?;
    if now.is_empty() {
        return Ok((Some(false), "the documents folder is empty".into()));
    }
    let missing: Vec<&&str> = require.iter().filter(|r| !now.contains_key(**r)).collect();
    if !missing.is_empty() {
        return Ok((Some(false), format!("required documents are not there: {}", missing.iter().map(|s| **s).collect::<Vec<_>>().join(", "))));
    }
    let manifest = dir.join(MANIFEST);
    if !manifest.exists() {
        if !record {
            return Ok((None, format!("{} files and no {MANIFEST}: run with --record at release", now.len())));
        }
        let text: String = now.iter().map(|(n, h)| format!("{h}  {n}\n")).collect();
        std::fs::OpenOptions::new().write(true).create_new(true).open(&manifest).and_then(|mut f| f.write_all(text.as_bytes())).map_err(|e| format!("{} cannot be made: {e}", manifest.display()))?;
        return Ok((Some(true), format!("{} files recorded now", now.len())));
    }
    let text = std::fs::read_to_string(&manifest).map_err(|e| format!("{} cannot be read: {e}", manifest.display()))?;
    if !text.ends_with('\n') {
        return Ok((None, format!("{MANIFEST} is cut off")));
    }
    let mut kept = BTreeMap::new();
    for l in text.lines() {
        let (h, n) = l.split_once("  ").filter(|(h, _)| h.len() == 64).ok_or_else(|| format!("{}: a line is not \"sha256  name\"", manifest.display()))?;
        kept.insert(n.to_string(), h.to_string());
    }
    let mut bad = vec![];
    for (n, h) in &kept {
        match now.get(n) {
            None => bad.push(format!("{n} is gone")),
            Some(x) if x != h => bad.push(format!("{n} was changed")),
            _ => {}
        }
    }
    if !bad.is_empty() {
        return Ok((Some(false), bad.join(", ")));
    }
    let added: Vec<&String> = now.keys().filter(|n| !kept.contains_key(*n)).collect();
    if !added.is_empty() {
        return Ok((None, format!("not in the manifest: {}", added.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))));
    }
    Ok((Some(true), format!("{} files as recorded", kept.len())))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["require", "today"], &["json", "record"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let name = field::name_of(file);
    let t = field::table(&field::read_text(file)?, &name)?;
    if t.head.join(",").to_lowercase() != HEAD {
        return Err(format!("{name}: the heading must be {HEAD}"));
    }
    let today = match o.one("today")? {
        Some(d) => date(d, "--today")?,
        None => date(&chrono::Utc::now().format("%Y-%m-%d").to_string(), "today")?,
    };
    let require: Vec<&str> = o.one("require")?.map(|v| v.split(',').collect()).unwrap_or_default();
    let base = Path::new(file).parent().map_or_else(PathBuf::new, Path::to_path_buf);
    for (n, c) in &t.rows {
        inside(&base, &c[6]).map_err(|e| format!("{name}: line {n}: {e}"))?;
    }
    let (mut lines, mut facts) = (vec![], vec![]);
    let mut seen = vec![];
    for (n, c) in &t.rows {
        let at = format!("{name}: line {n}");
        let id = format!("{} {}", c[0], c[1]);
        if seen.contains(&id) {
            return Err(format!("{at}: {id} is there twice"));
        }
        seen.push(id.clone());
        let placed = date(&c[2], &format!("{at}: placed"))?;
        let until = date(&c[4], &format!("{at}: support_until"))?;
        let keep = date(&c[5], &format!("{at}: keep_until"))?;
        let use_years: u32 = c[3].parse().ok().filter(|y| (1..=100).contains(y)).ok_or_else(|| format!("{at}: expected_use_years is a whole number from 1 to 100"))?;
        let least = years(placed, use_years.min(5))?;
        let why = if use_years < 5 { format!("the expected use of {use_years} years") } else { "5 years".into() };
        let ok = until >= least;
        lines.push(Line::new(verdict(&format!("{id}: support period"), None, format!("to {until}, at least to {least} ({why} from {placed})"), None, None, "", answer(ok)), ""));
        let keep_least = years(placed, 10)?.max(until);
        lines.push(Line::new(verdict(&format!("{id}: documentation is kept"), None, format!("to {keep}, at least to {keep_least}"), None, None, "", answer(keep >= keep_least)), ""));
        if c[6].is_empty() {
            lines.push(Line::open(&format!("{id}: technical documentation"), "no folder is named"));
        } else {
            let (held, said) = documents(&inside(&base, &c[6])?, o.flag("record"), &require)?;
            let what = format!("{id}: technical documentation");
            lines.push(match held {
                Some(ok) => Line::new(verdict(&what, None, said, None, None, "", answer(ok)), ""),
                None => Line::open(&what, said),
            });
        }
        let left = (until - today).num_days();
        facts.push((id, if left < 0 { format!("support ended {until}") } else { format!("supported for {left} more days, to {until}") }));
    }
    let out = Out { title: format!("Products and support {name}"), head: vec![format!("As of {today}.")], facts, lines, notes: vec!["periods by Regulation (EU) 2024/2847 Article 13; whether it applies to your product is for a person".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

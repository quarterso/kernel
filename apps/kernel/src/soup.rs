//! Third-party software with its known faults (row 131): `kernel-cli soup --repo FOLDER --list SOUP.csv [--faults
//! FAULTS.csv] [--out REGISTER.md]`.
//!
//! SOUP.csv: `name,version,path,supplier,purpose,faults-source,reviewed`. `faults-source` is where the known faults of it
//! are published, `reviewed` the date (YYYY-MM-DD) they were last read. FAULTS.csv: `name,version,id,description,effect,
//! decision,reason`, decision `fixed`, `not-affected`, `accepted` or `open`.
//! Held: every git submodule and every folder of `third_party`, `vendor`, `external`, `extern`, `components`, `lib`,
//! `libs`, `deps`, `managed_components`, `Middlewares`, `Drivers` and `.pio/libdeps/*` stands in the list; a version written in the folder (library.json,
//! library.properties, idf_component.yml) is the listed one; each listed item is complete, was reviewed, and each fault of
//! its version has a decision with a reason. An item with no known fault needs a row that says so, with the id `none`.
//!
//! Code that was copied into your own folders is found by its notice: with `--own "YOUR COMPANY"` each source file outside of
//! the listed folders whose copyright or SPDX notice names nobody of yours is a FAIL until it is listed. A file with no
//! notice cannot be told from your own: it is counted and Not checked, and without `--own` nothing was looked for, which is Not checked.

use std::path::Path;

use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet::{self, md};

pub const USAGE: &str = "kernel-cli soup --repo FOLDER --list SOUP.csv --own NAME [--own NAME] [--faults FAULTS.csv] [--max-age DAYS --today YYYY-MM-DD] [--out REGISTER.md] [--json]\n\n  SOUP.csv    name,version,path,supplier,purpose,faults-source,reviewed\n  FAULTS.csv  name,version,id,description,effect,decision,reason (decision: fixed, not-affected, accepted, open; id none: read, and none is known)\n  --own       your company as its copyright notices write it: a source file with another's notice has to be listed\n\nExit 0 complete, 3 something is missing or open, 5 something is not checked, 2 bad input.";

const HOLDERS: [&str; 11] = ["third_party", "third-party", "vendor", "external", "extern", "components", "managed_components", "lib", "libs", "deps", "Drivers"];

fn found(root: &Path) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = vec![];
    // PlatformIO keeps a folder of libraries for each environment.
    let mut holders: Vec<String> = HOLDERS.iter().chain(&["Middlewares"]).map(|h| (*h).to_string()).collect();
    let pio = root.join(".pio/libdeps");
    if pio.is_dir() {
        for e in std::fs::read_dir(&pio).map_err(|e| format!("{}: {e}", pio.display()))? {
            holders.push(format!(".pio/libdeps/{}", e.map_err(|e| e.to_string())?.file_name().to_string_lossy()));
        }
    }
    for h in holders {
        let d = root.join(&h);
        if !d.is_dir() {
            continue;
        }
        for e in std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))? {
            let e = e.map_err(|e| e.to_string())?;
            if e.path().is_dir() {
                out.push(format!("{h}/{}", e.file_name().to_string_lossy()));
            }
        }
    }
    let gm = root.join(".gitmodules");
    if gm.is_file() {
        let text = std::fs::read_to_string(&gm).map_err(|e| format!(".gitmodules: {e}"))?;
        out.extend(text.lines().filter_map(|l| l.trim().strip_prefix("path")).filter_map(|l| l.trim_start().strip_prefix('=')).map(|p| p.trim().to_string()));
    }
    out.sort();
    out.dedup();
    Ok(out)
}

pub(crate) fn version_in(dir: &Path) -> Option<String> {
    let clean = |v: &str| v.trim().trim_matches(['"', '\'']).trim_start_matches('v').to_string();
    let json = std::fs::read_to_string(dir.join("library.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(v) = json.as_ref().and_then(|v| v.get("version")).and_then(|v| v.as_str()) {
        return Some(clean(v));
    }
    for (file, key) in [("library.properties", "version="), ("idf_component.yml", "version:")] {
        let t = std::fs::read_to_string(dir.join(file)).unwrap_or_default();
        if let Some(v) = t.lines().find_map(|l| l.strip_prefix(key)) {
            return Some(clean(v));
        }
    }
    None
}

fn date(s: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

const SOURCE: [&str; 11] = ["c", "h", "cpp", "hpp", "cc", "cxx", "s", "ino", "rs", "py", "inc"];

/// The lines at the top of a file that say whose it is. A bare "Copyright" with no name after it is no notice, and behind the
/// first one only a line with a year is: "The above copyright notice" of a licence names nobody.
fn notices(text: &str) -> Vec<&str> {
    let year = |l: &str| l.split(|c: char| !c.is_ascii_digit()).any(|w| w.len() == 4 && (w.starts_with("19") || w.starts_with("20")));
    let mut out: Vec<&str> = vec![];
    for l in text.lines().take(60).map(|l| l.trim().trim_start_matches(['/', '*', '#', ';', '@', ' ', '-']).trim()).filter(|l| {
        let low = l.to_lowercase();
        ["copyright", "spdx-filecopyrighttext", "(c) ", "©"].iter().any(|k| low.find(k).is_some_and(|i| low[i + k.len()..].chars().any(char::is_alphabetic)))
    }) {
        if out.is_empty() || year(l) {
            out.push(l);
        }
    }
    out
}

/// The files with the notice of somebody else, how many have none, and what was not read.
fn copied(root: &Path, covered: &dyn Fn(&str) -> bool, own: &[&str]) -> Result<(Vec<(String, String)>, usize, Vec<String>), String> {
    let w = crate::walk::walk(&[root.to_string_lossy().into_owned()], &[".git", "node_modules", "target"], Some(&SOURCE))?;
    let (mut out, mut bare, mut unread) = (vec![], 0, w.problems.clone());
    unread.extend(w.links.iter().filter(|l| Path::new(l).extension().is_none_or(|x| SOURCE.iter().any(|s| x.eq_ignore_ascii_case(s)))).map(|l| format!("{l} (a link)")));
    for f in &w.files {
        let rel = f.strip_prefix(root).unwrap_or(f).to_string_lossy().replace('\\', "/");
        if covered(&rel) {
            continue;
        }
        let Ok(bytes) = std::fs::read(f) else {
            unread.push(rel);
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let all = notices(&text);
        if all.is_empty() {
            bare += 1;
        } else if let Some(n) = all.iter().find(|n| !own.iter().any(|o| n.to_lowercase().contains(&o.to_lowercase()))) {
            // One of yours above the notice of somebody else does not make the file yours.
            out.push((rel, n.chars().take(120).collect()));
        }
    }
    Ok((out, bare, unread))
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo", "list", "faults", "out", "max-age", "today", "own"], &["json"], USAGE)?;
    o.files(0, USAGE)?;
    let root = Path::new(o.need("repo", USAGE)?);
    if !root.is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    let list = sheet::read(o.need("list", USAGE)?, &["name", "version", "path", "supplier", "purpose", "faults-source", "reviewed"], &[])?;
    let faults = o.one("faults")?.map(|p| sheet::read(p, &["name", "version", "id", "description", "effect", "decision", "reason"], &[])).transpose()?;
    let age = match (o.one("max-age")?, o.one("today")?) {
        (None, None) => None,
        (Some(a), Some(t)) => Some((a.parse::<i64>().map_err(|_| "--max-age: days")?, date(t).ok_or("--today: YYYY-MM-DD")?)),
        _ => return Err("--max-age and --today go together".into()),
    };
    let norm = |p: &str| p.trim_start_matches("./").trim_end_matches('/').to_string();
    let mut lines = vec![];
    let fail = |what: &str, found: String| Line::new(verdict(what, None, found, None, None, "", answer(false)), "");
    let listed: Vec<String> = list.rows.iter().map(|r| norm(list.get(r, "path"))).collect();
    // One library stands under each PlatformIO environment: a listed copy covers another of the same name and version.
    let pio_name = |p: &str| p.strip_prefix(".pio/libdeps/").and_then(|r| r.split_once('/')).map(|(_, n)| n.to_string());
    let covered = |f: &str| listed.iter().any(|l| l == f || pio_name(f).is_some() && pio_name(l) == pio_name(f) && version_in(&root.join(l)) == version_in(&root.join(f)));
    for f in found(root)? {
        if !covered(&f) {
            lines.push(fail(&format!("Folder {f}"), "third-party code that is not in the list".into()));
        }
    }
    let mut facts = vec![("listed".to_string(), list.rows.len().to_string())];
    let own = o.many("own");
    if own.iter().any(|n| n.trim().len() < 2) {
        return Err("--own is the name in your copyright notices".into());
    }
    if own.is_empty() {
        lines.push(Line::open("Copied code", "not looked for in your own folders: give --own with the name in your notices"));
    } else {
        let is_listed = |f: &str| listed.iter().any(|l| !l.is_empty() && (f == l || f.starts_with(&format!("{l}/"))));
        // A folder of third-party code that is not listed is a line of its own already.
        let folders = found(root)?;
        let known = |f: &str| is_listed(f) || folders.iter().any(|d| f.starts_with(&format!("{d}/")));
        let (theirs, bare, unread) = copied(root, &known, &own)?;
        for (f, n) in theirs {
            lines.push(fail(&format!("File {f}"), format!("has the notice of somebody else and is not in the list: {n}")));
        }
        for f in unread {
            lines.push(Line::open(&f, "could not be read"));
        }
        if bare > 0 {
            lines.push(Line::open("Copied code", format!("{bare} source file(s) in your own folders have no notice, so whether they were copied cannot be told")));
        }
        facts.push(("source files of your own with no notice".into(), bare.to_string()));
    }
    let mut names: Vec<&str> = vec![];
    let mut register = String::from("# Third-party software (SOUP) and known faults\n\n| Name | Version | Path | Supplier | Purpose | Known faults published at | Reviewed |\n|---|---|---|---|---|---|---|\n");
    for r in &list.rows {
        let g = |c: &str| list.get(r, c);
        let (name, version, path) = (g("name"), g("version"), g("path"));
        if name.is_empty() {
            return Err(format!("{}: line {}: no name", list.name, r.line));
        }
        if names.contains(&name) {
            return Err(format!("{}: line {}: {name} is there twice", list.name, r.line));
        }
        names.push(name);
        register += &format!("| {} |\n", ["name", "version", "path", "supplier", "purpose", "faults-source", "reviewed"].map(|c| md(g(c))).join(" | "));
        let before = lines.len();
        let missing: Vec<&str> = ["version", "supplier", "purpose", "faults-source", "reviewed"].into_iter().filter(|c| g(c).is_empty()).collect();
        if !missing.is_empty() {
            lines.push(fail(name, format!("not written: {}", missing.join(", "))));
        }
        if !g("reviewed").is_empty() {
            match (date(g("reviewed")), age) {
                (None, _) => lines.push(Line::open(name, format!("the review date \"{}\" is not YYYY-MM-DD", g("reviewed")))),
                (Some(d), Some((_, today))) if d > today => lines.push(Line::open(name, format!("reviewed {d}, after today"))),
                (Some(d), Some((max, today))) if (today - d).num_days() > max => lines.push(fail(name, format!("last reviewed {d}, more than {max} days ago"))),
                _ => {}
            }
        }
        if !path.is_empty() {
            let inside = !Path::new(path).components().any(|c| !matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir));
            let dir = root.join(path);
            if !inside {
                lines.push(Line::open(name, format!("{path} is not a path inside the project")));
            } else if !dir.exists() {
                lines.push(fail(name, format!("{path} is not in the project")));
            } else if let Some(v) = version_in(&dir).filter(|v| *v != version.trim_start_matches('v') && !version.is_empty()) {
                lines.push(fail(name, format!("listed as {version}, the folder says {v}")));
            }
        }
        if let Some(fs) = &faults {
            if !fs.rows.iter().any(|f| fs.get(f, "name") == name) {
                lines.push(Line::open(name, "no row in the faults file: write its known faults, or a row with the id none if you read that there are none"));
            }
            for f in fs.rows.iter().filter(|f| fs.get(f, "name") == name) {
                let (fv, id, decision, reason) = (fs.get(f, "version"), fs.get(f, "id"), fs.get(f, "decision"), fs.get(f, "reason"));
                let what = format!("{name} {version} fault {id}");
                if fv.is_empty() {
                    lines.push(Line::open(&what, "no version is written for the fault"));
                } else if !sheet::items(fv).iter().any(|x| *x == "all" || x.trim_start_matches('v') == version.trim_start_matches('v')) {
                    lines.push(Line::open(&what, format!("written for version {fv}: is it in {version} too? Put the answer in the list of versions")));
                } else if !id.eq_ignore_ascii_case("none") {
                    match decision {
                        "" | "open" => lines.push(fail(&what, format!("no decision: {}", fs.get(f, "description")))),
                        "fixed" | "not-affected" | "accepted" if reason.is_empty() || fs.get(f, "effect").is_empty() => lines.push(fail(&what, format!("{decision} without its effect on the product and a reason"))),
                        "fixed" | "not-affected" | "accepted" => {}
                        d => lines.push(Line::open(&what, format!("the decision \"{d}\" is not known"))),
                    }
                }
            }
        }
        if lines.len() == before {
            lines.push(Line::new(verdict(name, None, format!("{version}: complete, reviewed {}", g("reviewed")), None, None, "", answer(true)), ""));
        }
    }
    if let Some(fs) = &faults {
        register += "\n## Known faults\n\n| Name | Version | Id | Fault | Effect on the product | Decision | Reason |\n|---|---|---|---|---|---|---|\n";
        for f in &fs.rows {
            register += &format!("| {} |\n", ["name", "version", "id", "description", "effect", "decision", "reason"].map(|c| md(fs.get(f, c))).join(" | "));
            if !names.contains(&fs.get(f, "name")) {
                lines.push(Line::open(&format!("Fault {}", fs.get(f, "id")), format!("{} is not in the list", fs.get(f, "name"))));
            }
        }
    } else {
        lines.push(Line::open("Known faults", "no --faults file: no fault was held against the list"));
    }
    let mut head = vec![];
    if let Some(out) = o.one("out")? {
        sheet::write_new(Path::new(out), register.as_bytes())?;
        head.push(format!("The register is in {out}."));
    }
    let out = Out { title: "Third-party software and its known faults".into(), head, facts, lines, notes: vec!["Kernel does not look the faults up: it holds what you read at each source; copied code whose notice was taken out is not found".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

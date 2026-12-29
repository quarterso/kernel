//! Architecture and detailed design by safety class (row 141): `kernel-cli design-doc ITEMS.csv [--requirements REQS.csv]
//! [--repo FOLDER] [--out DESIGN.md]`.
//!
//! ITEMS.csv: `item,parent,class,purpose,interfaces,requirements,design,source,segregation`. An item with no parent is the
//! system. A class is A, B or C (IEC 62304, as summarised from memory: check it against your copy of the standard). An item
//! with no class of its own takes the parent's. A lower class than the parent's needs its reason in `segregation`. Class B
//! and C items need interfaces. A unit (an item with no children) of class C needs a detailed design: `design` (text).
//! `source` lists files or folders with semicolons; with `--repo` they must be there, and each C, C++ or Rust source file
//! of the folders src, main, app and Core must belong to an item. REQS.csv: `id,text`; each must stand in an item.
//!
//! The architecture is held against the code too: when a C or C++ file of one item has an `#include "x.h"` of a header of
//! another item, the first one uses the second, and its `interfaces` have to name it. The document lists these uses. A header
//! of the project that no item has, and what Rust files use, are Not checked.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet::{self, md};

pub const USAGE: &str = "kernel-cli design-doc ITEMS.csv [--requirements REQS.csv] [--repo FOLDER] [--out DESIGN.md] [--json]\n\n  ITEMS.csv  item,parent,class,purpose,interfaces,requirements,design,source,segregation\n  REQS.csv   id,text\n\nExit 0 complete, 3 something is missing, 5 something is not checked, 2 bad input.";

fn sources(root: &Path) -> Result<Vec<String>, String> {
    let mut out = vec![];
    let mut todo: Vec<std::path::PathBuf> = ["src", "main", "app", "Core"].iter().map(|d| root.join(d)).filter(|d| d.is_dir()).collect();
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))? {
            let e = e.map_err(|e| e.to_string())?;
            let kind = e.file_type().map_err(|e| e.to_string())?;
            let rel = e.path().strip_prefix(root).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
            if kind.is_dir() {
                todo.push(e.path());
            } else if [".c", ".cpp", ".cc", ".cxx", ".rs", ".s", ".ino"].iter().any(|x| rel.to_lowercase().ends_with(x)) {
                out.push(rel);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The names in the `#include "..."` lines of a C or C++ file, without those that stand in a comment.
fn includes(text: &str) -> Vec<String> {
    let (mut out, mut inside) = (vec![], false);
    for l in text.lines() {
        let mut l = l;
        if inside {
            let Some((_, rest)) = l.split_once("*/") else { continue };
            (l, inside) = (rest, false);
        }
        if let Some(name) = l.trim_start().strip_prefix('#').and_then(|r| r.trim_start().strip_prefix("include")).and_then(|r| r.trim_start().strip_prefix('"')).and_then(|r| r.split('"').next()) {
            out.push(name.to_string());
        }
        // A comment that begins here and does not end here.
        let from = l.rfind("/*");
        inside = from.is_some_and(|i| !l[i..].contains("*/") && !l[..i].contains("//"));
    }
    out
}

/// Which item uses which, with the file that shows it. A header is looked for beside the file, then by its whole path or the
/// end of one; a name that fits headers of several items is given back as not clear.
type Uses = BTreeMap<(String, String), String>;

fn uses(root: &Path, owner: &dyn Fn(&str) -> Option<String>) -> Result<(Uses, Vec<String>), String> {
    let w = crate::walk::walk(&[root.to_string_lossy().into_owned()], &[".git", "build", "target", "node_modules"], Some(&["c", "h", "cpp", "hpp", "cc", "cxx", "ino"][..]))?;
    let mut unclear: Vec<String> = w.problems.iter().map(|p| format!("could not be read: {p}")).collect();
    let files: Vec<(String, &std::path::PathBuf)> = w.files.iter().map(|f| (f.strip_prefix(root).unwrap_or(f).to_string_lossy().replace('\\', "/"), f)).collect();
    let mut out = Uses::new();
    for (rel, at) in &files {
        let Some(from) = owner(rel) else { continue };
        let text = String::from_utf8_lossy(&std::fs::read(at).map_err(|e| format!("{rel}: {e}"))?).into_owned();
        for name in includes(&text) {
            let beside = rel.rsplit_once('/').map_or(name.clone(), |(d, _)| format!("{d}/{name}"));
            let end = format!("/{}", name.trim_start_matches("../"));
            let found: Vec<&str> = if files.iter().any(|f| f.0 == beside) { vec![beside.as_str()] } else { files.iter().map(|f| f.0.as_str()).filter(|f| *f == name || f.ends_with(&end)).collect() };
            if let Some(f) = found.iter().find(|f| owner(f).is_none()) {
                unclear.push(format!("{f} belongs to no item, so who uses it is not known ({rel} includes it)"));
                continue;
            }
            let owners: BTreeSet<String> = found.iter().filter_map(|f| owner(f)).collect();
            if owners.len() > 1 {
                unclear.push(format!("{rel} includes \"{name}\", which may be a header of {}", owners.iter().cloned().collect::<Vec<_>>().join(" or ")));
            } else if let Some(to) = owners.into_iter().next().filter(|to| *to != from) {
                out.entry((from.clone(), to)).or_insert_with(|| rel.clone());
            }
        }
    }
    Ok((out, unclear))
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["requirements", "repo", "out"], &["json"], USAGE)?;
    let t = sheet::read(&o.files(1, USAGE)?[0], &["item", "parent", "class", "purpose", "interfaces", "requirements", "design", "source", "segregation"], &[])?;
    let reqs = o.one("requirements")?.map(|p| sheet::read(p, &["id", "text"], &[])).transpose()?;
    let repo = o.one("repo")?.map(Path::new);
    let mut by: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, r) in t.rows.iter().enumerate() {
        let name = t.get(r, "item");
        if name.is_empty() || by.insert(name, i).is_some() {
            return Err(format!("{}: line {}: each item needs a name of its own", t.name, r.line));
        }
    }
    let roots = t.rows.iter().filter(|r| t.get(r, "parent").is_empty()).count();
    if roots != 1 {
        return Err(format!("{}: {roots} items have no parent: exactly one, the system", t.name));
    }
    for r in &t.rows {
        let mut at = r;
        for step in 0.. {
            let p = t.get(at, "parent");
            if p.is_empty() {
                break;
            }
            if step > t.rows.len() {
                return Err(format!("{}: line {}: the parents go round in a circle", t.name, r.line));
            }
            at = &t.rows[*by.get(p).ok_or_else(|| format!("{}: line {}: the parent {p} is not an item", t.name, at.line))?];
        }
    }
    // The class of each item, its own or the nearest above.
    let class_of = |i: usize| -> Result<(String, Option<String>), String> {
        let mut at = i;
        for _ in 0..=t.rows.len() {
            let r = &t.rows[at];
            let own = t.get(r, "class");
            if !own.is_empty() {
                return Ok((own.to_string(), (at != i).then(|| t.get(r, "item").to_string())));
            }
            let p = t.get(r, "parent");
            if p.is_empty() {
                return Ok((String::new(), None));
            }
            at = *by.get(p).ok_or_else(|| format!("{}: line {}: the parent {p} is not an item", t.name, r.line))?;
        }
        Err(format!("{}: the parents go round in a circle", t.name))
    };
    let mut lines = vec![];
    let fail = |what: String, found: &str| Line::new(verdict(&what, None, found.to_string(), None, None, "", answer(false)), "");
    let mut covered: BTreeSet<&str> = BTreeSet::new();
    let mut claimed: Vec<String> = vec![];
    let mut classes = vec![];
    for (i, r) in t.rows.iter().enumerate() {
        let g = |c: &str| t.get(r, c);
        let name = g("item");
        let unit = !t.rows.iter().any(|x| t.get(x, "parent") == name);
        let (class, _) = class_of(i)?;
        classes.push(class.clone());
        let what = format!("Item {name}");
        let before = lines.len();
        if !["A", "B", "C"].contains(&class.as_str()) {
            lines.push(Line::open(&what, format!("the class \"{class}\" is not A, B or C")));
        }
        let parent = g("parent");
        if !parent.is_empty() {
            let above = class_of(*by.get(parent).ok_or_else(|| format!("{}: line {}: the parent {parent} is not an item", t.name, r.line))?)?.0;
            if !class.is_empty() && !above.is_empty() && class < above && g("segregation").is_empty() {
                lines.push(fail(what.clone(), &format!("class {class} below a class {above} item, with no segregation reason")));
            }
        }
        if g("purpose").is_empty() {
            lines.push(fail(what.clone(), "no purpose"));
        }
        if class != "A" && g("interfaces").is_empty() {
            lines.push(fail(what.clone(), "no interfaces"));
        }
        if class == "C" && unit && g("design").is_empty() {
            lines.push(fail(what.clone(), "a class C unit with no detailed design"));
        }
        covered.extend(sheet::items(g("requirements")));
        for s in sheet::items(g("source")) {
            let s = s.trim_start_matches("./").trim_end_matches('/').to_string();
            if repo.is_some_and(|root| s.contains("..") || Path::new(&s).is_absolute() || !root.join(&s).exists()) {
                lines.push(fail(what.clone(), &format!("the source {s} is not in the project")));
            }
            claimed.push(s);
        }
        if unit && g("source").is_empty() {
            lines.push(fail(what.clone(), "a unit with no source files"));
        }
        if lines.len() == before {
            lines.push(Line::new(verdict(&what, None, format!("class {class}, complete"), None, None, "", answer(true)), ""));
        }
    }
    match &reqs {
        None => lines.push(Line::open("Requirements", "no --requirements file: it is not known that each is designed")),
        Some(q) => {
            let known: BTreeSet<&str> = q.rows.iter().map(|r| q.get(r, "id")).collect();
            for id in known.iter().filter(|i| !covered.contains(*i)) {
                lines.push(fail(format!("Requirement {id}"), "in no item"));
            }
            for id in covered.iter().filter(|i| !known.contains(*i)) {
                lines.push(fail(format!("Requirement {id}"), "named by an item and not in the requirements"));
            }
        }
    }
    let mut used_doc = String::new();
    match repo {
        None => lines.push(Line::open("Source files", "no --repo: the files were not held against the project")),
        Some(root) => {
            let all = sources(root)?;
            if all.is_empty() {
                lines.push(Line::open("Source files", "no source file in src, main, app or Core: nothing was held"));
            }
            // The item whose source names the file most closely.
            let owner = |f: &str| {
                let of = |r: &sheet::Row| sheet::items(t.get(r, "source")).into_iter().map(|s| s.trim_start_matches("./").trim_end_matches('/')).filter(|s| *s == f || f.starts_with(&format!("{s}/")) || f.rsplit_once('.').is_some_and(|(stem, ext)| ext.starts_with('h') && s.rsplit_once('.').is_some_and(|(x, _)| x == stem))).map(str::len).max();
                t.rows.iter().filter_map(|r| of(r).map(|n| (n, t.get(r, "item").to_string()))).max_by_key(|x| x.0).map(|x| x.1)
            };
            let (used, unclear) = uses(root, &owner)?;
            for ((from, to), file) in &used {
                let names = by.get(from.as_str()).map_or("", |i| t.get(&t.rows[*i], "interfaces"));
                let said = names.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')).any(|w| w.eq_ignore_ascii_case(to));
                if !said {
                    lines.push(fail(format!("Item {from}"), &format!("{file} includes a header of {to}, and its interfaces do not name {to}")));
                }
                used_doc += &format!("| {} | {} | {} |\n", md(from), md(to), md(file));
            }
            if let Some(f) = all.iter().find(|f| f.ends_with(".rs")) {
                lines.push(Line::open("Uses in the code", format!("`use` in Rust is not followed ({f}): hold the interfaces of these items yourself")));
            }
            for u in unclear {
                lines.push(Line::open("Uses in the code", u));
            }
            for f in all.iter().filter(|f| !claimed.iter().any(|c| *f == c || f.starts_with(&format!("{c}/")))) {
                lines.push(fail(format!("Source file {f}"), "belongs to no item"));
            }
        }
    }
    let mut head = vec![];
    if let Some(out) = o.one("out")? {
        let mut doc = String::from("# Software architecture and detailed design\n\n## Architecture\n\n| Item | Part of | Class | Purpose | Interfaces | Requirements | Segregation |\n|---|---|---|---|---|---|---|\n");
        for (i, r) in t.rows.iter().enumerate() {
            let g = |c: &str| md(t.get(r, c));
            doc += &format!("| {} | {} | {} | {} | {} | {} | {} |\n", g("item"), g("parent"), classes[i], g("purpose"), g("interfaces"), g("requirements"), g("segregation"));
        }
        if !used_doc.is_empty() {
            doc += &format!("\n## What uses what, from the code\n\n| Item | Uses | Seen in |\n|---|---|---|\n{used_doc}");
        }
        doc += "\n## Detailed design of the units\n";
        for (i, r) in t.rows.iter().enumerate().filter(|(_, r)| !t.rows.iter().any(|x| t.get(x, "parent") == t.get(r, "item"))) {
            let d = t.get(r, "design");
            doc += &format!("\n### {} (class {})\n\nSource: {}\n\n{}\n", md(t.get(r, "item")), classes[i], md(t.get(r, "source")), if d.is_empty() { "No detailed design written." } else { d });
        }
        sheet::write_new(Path::new(out), doc.as_bytes())?;
        head.push(format!("The document is in {out}."));
    }
    let out = Out { title: "Architecture and detailed design by safety class".into(), head, facts: vec![("items".into(), t.rows.len().to_string())], lines, notes: vec!["the class rules are a summary from memory, not the text of IEC 62304; whether a design is right is a reviewer's call".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

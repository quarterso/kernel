//! A requirement changes: what work and which tests follow. `kernel-cli impact OLD.csv NEW.csv --links LINKS.csv`.
//! The two requirement files and the links are those of `kernel-cli trace`. For each requirement that is new, changed or
//! gone it names the code to work on and the tests to run, and the other requirements that share that code, whose tests
//! are to be run again. `--plan FILE` writes it as a Markdown test plan with a box for each step.
//!
//! FAIL: a new or changed requirement with no code link (the work has no place) or no test link (a test is to be written),
//! and a requirement that is gone while links to it remain. A link to a file that is not there is a FAIL too.
//!
//! Exit 0 every change has its code and tests, 3 one has not, 2 bad input.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli impact OLD.csv NEW.csv --links LINKS.csv [--root DIR] [--plan FILE.md] [--json]\n\n  OLD, NEW  requirement files with a column id, before and after the change\n  --links   CSV requirement,kind,target (as kernel-cli trace)\n  --root    the folder the targets are relative to (default: that of the links file)\n  --plan    write the work and test plan here (a file that is there is not written over)\n\nExit 0 all pass, 3 one failed, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// id to each other column and its value.
type Reqs = BTreeMap<String, BTreeMap<String, String>>;

fn reqs(path: &str) -> Result<Reqs, String> {
    let name = field::name_of(path);
    let t = field::table(&field::read_text(path)?, &name)?;
    let id = t.head.iter().position(|h| h.eq_ignore_ascii_case("id")).ok_or_else(|| format!("{name}: there is no column id"))?;
    let mut out = Reqs::new();
    for (n, c) in &t.rows {
        if c[id].is_empty() || c[id].contains(char::is_whitespace) {
            return Err(format!("{name}: line {n}: an id has no spaces and is not empty"));
        }
        let rest = t.head.iter().enumerate().filter(|(i, _)| *i != id).map(|(i, h)| (h.to_lowercase(), c[i].clone())).collect();
        if out.insert(c[id].clone(), rest).is_some() {
            return Err(format!("{name}: line {n}: {} is there twice", c[id]));
        }
    }
    Ok(out)
}

#[derive(Default)]
struct Linked {
    code: BTreeSet<String>,
    tests: BTreeSet<String>,
}

fn links(path: &str) -> Result<BTreeMap<String, Linked>, String> {
    let name = field::name_of(path);
    let t = field::table(&field::read_text(path)?, &name)?;
    if t.head.iter().map(|h| h.to_lowercase()).collect::<Vec<_>>() != ["requirement", "kind", "target"] {
        return Err(format!("{name}: the heading must be requirement,kind,target"));
    }
    let mut out = BTreeMap::<String, Linked>::new();
    for (n, c) in &t.rows {
        let l = out.entry(c[0].clone()).or_default();
        match c[1].as_str() {
            "code" => l.code.insert(c[2].clone()),
            "test" => l.tests.insert(c[2].clone()),
            v => return Err(format!("{name}: line {n}: the kind is code or test, not \"{v}\"")),
        };
    }
    Ok(out)
}

fn file_of(target: &str) -> &str {
    target.split("::").next().unwrap_or(target)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["links", "root", "plan"], &["json"], USAGE)?;
    let pos = o.files(2, USAGE)?;
    let (old, new) = (reqs(&pos[0])?, reqs(&pos[1])?);
    let links_path = o.need("links", USAGE)?;
    let links = links(links_path)?;
    let root = o.one("root")?.map(PathBuf::from).unwrap_or_else(|| Path::new(links_path).parent().map_or_else(PathBuf::new, Path::to_path_buf));
    let there = |t: &str| {
        let f = file_of(t);
        quarter_engine::reach::beside(&root, f).is_file()
    };
    let ids: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    let (mut lines, mut work, mut run_tests, mut again) = (vec![], vec![], BTreeSet::new(), BTreeMap::<String, BTreeSet<String>>::new());
    let mut touched_files = BTreeSet::new();
    let mut changed_ids = BTreeSet::new();
    let none = Linked::default();
    for id in ids {
        let (kind, how) = match (old.get(id), new.get(id)) {
            (None, Some(n)) => ("new", n.values().cloned().collect::<Vec<_>>().join("; ")),
            (Some(_), None) => ("removed", String::new()),
            (Some(a), Some(b)) if a != b => {
                let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
                let diff = keys.iter().filter(|k| a.get(**k) != b.get(**k)).map(|k| format!("{k}: \"{}\" is now \"{}\"", a.get(*k).map_or("", String::as_str), b.get(*k).map_or("", String::as_str))).collect::<Vec<_>>().join("; ");
                ("changed", diff)
            }
            _ => continue,
        };
        changed_ids.insert(id.clone());
        let l = links.get(id).unwrap_or(&none);
        touched_files.extend(l.code.iter().map(|c| file_of(c).to_string()));
        let gone: Vec<&String> = l.code.iter().chain(&l.tests).filter(|t| !there(t)).collect();
        let list = |s: &BTreeSet<String>| if s.is_empty() { "none".to_string() } else { s.iter().cloned().collect::<Vec<_>>().join(" ") };
        let found = format!("{}code: {}; tests: {}", if how.is_empty() { String::new() } else { format!("{how}. ") }, list(&l.code), list(&l.tests));
        let mut bad = vec![];
        if kind == "removed" {
            if !l.code.is_empty() || !l.tests.is_empty() {
                bad.push("links to it remain: take out the code and the tests, then the links".to_string());
            }
        } else {
            if l.code.is_empty() {
                bad.push("no code link: the work has no place yet".into());
            }
            if l.tests.is_empty() {
                bad.push("no test link: a test is to be written".into());
            }
        }
        bad.extend(gone.iter().map(|g| format!("{g} is not there")));
        lines.push(Line::new(verdict(&format!("{id} ({kind})"), None, found, None, None, "", answer(bad.is_empty())), bad.join(", ")));
        work.push((id.clone(), kind, how, l.code.clone(), l.tests.clone()));
        run_tests.extend(l.tests.iter().cloned());
    }
    for (id, l) in &links {
        if changed_ids.contains(id) || !new.contains_key(id) {
            continue;
        }
        if l.code.iter().any(|c| touched_files.contains(file_of(c))) {
            again.insert(id.clone(), l.tests.clone());
        }
    }
    let regression: BTreeSet<String> = again.values().flatten().filter(|t| !run_tests.contains(*t)).cloned().collect();
    let mut facts = vec![
        ("requirements".to_string(), format!("{} before, {} after, {} new, changed or removed", old.len(), new.len(), work.len())),
        ("files to work on".to_string(), if touched_files.is_empty() { "none".into() } else { touched_files.iter().cloned().collect::<Vec<_>>().join(" ") }),
        ("tests of the changes".to_string(), if run_tests.is_empty() { "none".into() } else { run_tests.iter().cloned().collect::<Vec<_>>().join(" ") }),
        ("tests to run again (same code)".to_string(), if regression.is_empty() { "none".into() } else { format!("{} (of {})", regression.iter().cloned().collect::<Vec<_>>().join(" "), again.keys().cloned().collect::<Vec<_>>().join(" ")) }),
    ];
    if work.is_empty() {
        lines.push(Line::new(verdict("Requirements", None, "nothing changed".into(), None, None, "", answer(true)), ""));
    }
    if let Some(plan) = o.one("plan")? {
        let mut md = format!("# Work and test plan: {} to {}\n", field::name_of(&pos[0]), field::name_of(&pos[1]));
        for (id, kind, how, code, tests) in &work {
            md += &format!("\n## {id} ({kind})\n\n");
            if !how.is_empty() {
                md += &format!("{how}\n\n");
            }
            let verb = if *kind == "removed" { "Take out" } else { "Change" };
            for c in code {
                md += &format!("- [ ] {verb} {c}\n");
            }
            if code.is_empty() && *kind != "removed" {
                md += "- [ ] Decide where the code goes and add the link\n";
            }
            for t in tests {
                md += &format!("- [ ] {} {t}\n", if *kind == "removed" { "Take out test" } else { "Update and run" });
            }
            if tests.is_empty() && *kind != "removed" {
                md += "- [ ] Write a test and add the link\n";
            }
        }
        if !again.is_empty() {
            md += "\n## Run again, they share the code\n\n";
            for (id, tests) in &again {
                md += &format!("- [ ] {id}: {}\n", if tests.is_empty() { "no test linked".to_string() } else { tests.iter().cloned().collect::<Vec<_>>().join(" ") });
            }
        }
        use std::io::Write;
        std::fs::OpenOptions::new().write(true).create_new(true).open(plan).and_then(|mut f| f.write_all(md.as_bytes())).map_err(|e| format!("{plan} cannot be made: {e}"))?;
        facts.push(("plan written".into(), plan.to_string()));
    }
    let out = Out { title: "Impact of the requirement change".into(), head: vec![], facts, lines, notes: vec!["work and tests come from the links: code that no link names is not seen".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

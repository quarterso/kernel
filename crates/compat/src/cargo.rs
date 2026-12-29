//! `Cargo.toml`: build, test, and a run task per program and example.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::Os;
use crate::glob::Glob;
use crate::io;
use crate::shell::line;
use crate::task::{Task, TaskGroup, TaskSource};

/// Enough for any real workspace; it bounds what a `**` member can cost.
const MAX_MEMBERS: usize = 2000;

pub fn tasks(root: &Path, text: &str, os: Os, notes: &mut Vec<String>) -> Vec<Task> {
    let main: Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            notes.push(format!("Skipped Cargo.toml: {}.", one_line(&e)));
            return Vec::new();
        }
    };
    let workspace = main.get("workspace").and_then(Value::as_table);
    let task = |name: String, words: &[&str], group| Task::new(TaskSource::Cargo, name, line(os, words), root, group);
    // With a root package, plain `cargo build` covers that package only.
    let all: &[&str] = if workspace.is_some() && main.contains_key("package") { &["--workspace"] } else { &[] };
    let mut out = vec![
        task("cargo: build".into(), &[&["cargo", "build"], all].concat(), TaskGroup::Build),
        task("cargo: test".into(), &[&["cargo", "test"], all].concat(), TaskGroup::Test),
    ];
    let mut packages = Vec::new();
    if main.contains_key("package") {
        packages.push((root.to_path_buf(), main.clone()));
    }
    for dir in workspace.map(|w| members(root, w)).unwrap_or_default() {
        let file = dir.join("Cargo.toml");
        match io::read_text(&file).map(|t| t.map(|t| t.parse::<Table>())) {
            Ok(Some(Ok(t))) => packages.push((dir, t)),
            Ok(Some(Err(e))) => notes.push(format!("Skipped {}: {}.", file.display(), one_line(&e))),
            Ok(None) => {}
            Err(e) => notes.push(format!("Skipped {e}.")),
        }
    }
    for (dir, t) in &packages {
        let Some(name) = t.get("package").and_then(|p| p.get("name")).and_then(Value::as_str) else { continue };
        let package: &[&str] = if workspace.is_some() { &["-p", name] } else { &[] };
        for (flag, word, found) in [("--bin", "run", bins(dir, t, name)), ("--example", "example", examples(dir, t))] {
            for (target, features) in found {
                let mut words = [&["cargo", "run"], package, &[flag, &target]].concat();
                if !features.is_empty() {
                    words.extend(["--features", &features]);
                }
                out.push(task(format!("cargo: {word} {target}"), &words, TaskGroup::Run));
            }
        }
    }
    out
}

/// A TOML error is several lines with a drawing of the place. Keep the facts.
pub fn one_line(e: &toml::de::Error) -> String {
    let text = e.to_string();
    let first = text.lines().next().unwrap_or_default().trim_start_matches("TOML parse error at ");
    format!("{} ({first})", e.message())
}

fn members(root: &Path, w: &Table) -> Vec<PathBuf> {
    let list = |k: &str| -> Vec<String> {
        let all = w.get(k).and_then(Value::as_array).into_iter().flatten();
        all.filter_map(Value::as_str).map(|s| s.trim_start_matches("./").trim_end_matches('/').to_string()).collect()
    };
    let out_of: Vec<Glob> = list("exclude").iter().filter_map(|e| Glob::new(e).ok()).collect();
    let mut out = Vec::new();
    for m in list("members") {
        let mut dirs = vec![root.to_path_buf()];
        for part in m.split('/').filter(|p| !p.is_empty() && *p != ".") {
            if !part.contains(['*', '?', '[']) {
                dirs = dirs.iter().map(|d| io::join(d, part)).collect();
                continue;
            }
            let Ok(g) = Glob::new(part) else { break };
            let next =
                dirs.iter().flat_map(|d| io::list(d)).filter(|p| g.matches_file(&io::file_name(p)) && p.is_dir());
            dirs = next.take(MAX_MEMBERS).collect();
        }
        out.extend(dirs);
    }
    let inside = |p: &PathBuf| p.strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    let mut seen = BTreeSet::from([root.to_path_buf()]);
    out.retain(|p| !out_of.iter().any(|g| g.matches(&inside(p))) && seen.insert(p.clone()));
    out.truncate(MAX_MEMBERS);
    out
}

/// Name, and the features it cannot be built without.
type Target = (String, String);

/// Targets named in the manifest first, then the ones Cargo finds by itself.
fn targets(t: &Table, key: &str, found: Vec<String>) -> Vec<Target> {
    let named = t.get(key).and_then(Value::as_array).into_iter().flatten();
    let mut out: Vec<Target> = named
        .filter_map(|b| {
            let features =
                b.get("required-features").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
            Some((b.get("name")?.as_str()?.to_string(), features.collect::<Vec<_>>().join(",")))
        })
        .collect();
    let paths: Vec<String> = t
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| Some(io::file_stem(Path::new(b.get("path")?.as_str()?))))
        .collect();
    for f in found {
        // A file that a named target uses is that target, not one more.
        if !out.iter().any(|(n, _)| *n == f) && !paths.contains(&f) {
            out.push((f, String::new()));
        }
    }
    out
}

/// `x.rs` and `x/main.rs` in a folder are targets named `x`.
fn in_folder(dir: &Path) -> Vec<String> {
    let all = io::list(dir).into_iter();
    all.filter(|p| if p.is_dir() { p.join("main.rs").is_file() } else { io::has_ext(p, "rs") })
        .map(|p| if p.is_dir() { io::file_name(&p) } else { io::file_stem(&p) })
        .collect()
}

fn auto(t: &Table, key: &str) -> bool {
    t.get("package").and_then(|p| p.get(key)).and_then(Value::as_bool) != Some(false)
}

fn bins(dir: &Path, t: &Table, package: &str) -> Vec<Target> {
    let mut found = Vec::new();
    if auto(t, "autobins") {
        let named_main = t
            .get("bin")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|b| b.get("path").and_then(Value::as_str) == Some("src/main.rs"));
        if dir.join("src/main.rs").is_file() && !named_main {
            found.push(package.to_string());
        }
        found.extend(in_folder(&dir.join("src/bin")));
    }
    targets(t, "bin", found)
}

fn examples(dir: &Path, t: &Table) -> Vec<Target> {
    let found = if auto(t, "autoexamples") { in_folder(&dir.join("examples")) } else { Vec::new() };
    targets(t, "example", found)
}

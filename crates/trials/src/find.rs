//! Which test tools a project has, by its files alone. Nothing of the project is started here: somebody may only have
//! opened it to look.

use std::path::{Path, PathBuf};

use quarter_cdev::wsl::{Place, place_of};
use serde_json::Value;

use crate::{Kit, Suite};

/// Folders that tools fill by themselves, and those with tests that are wrong on purpose.
const SKIP: &[&str] = &["node_modules", "target", "venv", ".venv", "env", "__pycache__", "dist", "vendor", "third_party", "fixtures", "__fixtures__", "testdata"];

fn folders(d: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).filter(|e| { let n = e.file_name().to_string_lossy().into_owned(); !n.starts_with('.') && !SKIP.contains(&n.as_str()) }).map(|e| e.path()).collect();
    v.sort();
    v.truncate(200);
    v
}

fn text(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

/// What stands above a folder, and may have its tests already.
#[derive(Clone, Default)]
struct Above {
    /// The folder of a Cargo.toml, whether it is a workspace, and what it leaves out.
    cargo: Option<(bool, Vec<PathBuf>)>,
    /// Python tests are found. Told so by pytest's own settings, or only by a folder of tests.
    python: Option<bool>,
    js: bool,
}

pub fn find(root: &Path) -> Vec<Suite> {
    // In the Linux inside Windows, names are those of Linux.
    let unix = !cfg!(windows) || matches!(place_of(root), Place::Wsl(_));
    let (mut out, mut todo): (Vec<Suite>, _) = (vec![], vec![(root.to_path_buf(), 0, Above::default())]);
    while let Some((dir, deep, mut above)) = todo.pop() {
        let has = |n: &str| dir.join(n).is_file();
        let mut add = |kit, with: String, args: Vec<String>, env: Vec<(String, String)>| out.push(Suite { kit, dir: dir.clone(), with, args, env });
        if has("Cargo.toml") {
            let t: toml::Table = text(&dir.join("Cargo.toml")).parse().unwrap_or_default();
            let work = t.get("workspace").and_then(|w| w.as_table());
            // A crate below belongs to the workspace above it, if that one does not leave it out.
            if work.is_some() || above.cargo.as_ref().is_none_or(|(w, not)| !w || not.iter().any(|n| dir.starts_with(n))) {
                // With a package at the top, cargo tests that one alone if it is not told otherwise.
                let all = work.is_some_and(|w| !w.contains_key("default-members")) && t.contains_key("package");
                add(Kit::Cargo, "cargo".into(), if all { vec!["--workspace".into()] } else { vec![] }, vec![]);
                let not = work.and_then(|w| w.get("exclude")).and_then(|e| e.as_array()).into_iter().flatten().filter_map(|e| e.as_str()).map(|e| dir.join(e)).collect();
                above.cargo = Some((work.is_some(), not));
            }
        }
        if has("go.mod") {
            add(Kit::Go, "go".into(), vec![], vec![]);
        }
        // Settings of pytest count for all below them. Without them, a folder with a project file of its own is one for itself.
        let own = ["pyproject.toml", "setup.py", "setup.cfg", "pytest.ini"].iter().any(|n| has(n));
        if above.python.is_none_or(|told| !told && own) {
            let told = has("pytest.ini") || ["pyproject.toml", "setup.cfg", "tox.ini"].iter().any(|n| { let t = text(&dir.join(n)); t.contains("[tool.pytest") || t.contains("[tool:pytest]") || t.contains("[pytest]") });
            let mut files = tests_of(&dir);
            for d in folders(&dir).iter().filter(|d| told || own || has("conftest.py") || d.ends_with("tests") || d.ends_with("test")) {
                below(d, 4, told, &mut files);
            }
            if !files.is_empty() {
                let (with, packages) = python_of(&dir, unix);
                // By what the tests say, and by what is there. Asking the interpreter would start a program of the project.
                let pytest = told || packages.is_some_and(|p| p.join("pytest").is_dir()) || has("conftest.py") || dir.join("tests/conftest.py").is_file()
                    || ["pyproject.toml", "setup.cfg", "requirements.txt", "requirements-dev.txt", "dev-requirements.txt", "Pipfile"].iter().any(|n| text(&dir.join(n)).contains("pytest"))
                    || files.iter().take(60).any(|f| text(f).lines().any(|l| ["import pytest", "from pytest", "def test_", "async def test_"].iter().any(|w| l.starts_with(w))));
                add(if pytest { Kit::Pytest } else { Kit::Unittest }, with, vec![], vec![]);
                above.python = Some(told);
            }
        }
        if has("package.json") && !above.js {
            let p: Value = serde_json::from_str(&text(&dir.join("package.json"))).unwrap_or_default();
            let script = p["scripts"]["test"].as_str().unwrap_or("");
            for (name, kit) in [("vitest", Kit::Vitest), ("jest", Kit::Jest)] {
                let theirs = words_of(script, name);
                // A project of many packages starts their tests from the top, and each package says how.
                if theirs.is_none() && !(script.is_empty() && ["devDependencies", "dependencies"].iter().any(|d| p[d][name].is_string())) {
                    continue;
                }
                let file = if unix { name.to_string() } else { format!("{name}.cmd") };
                if let Some(bin) = dir.ancestors().take(6).map(|d| d.join("node_modules/.bin").join(&file)).find(|b| b.exists()) {
                    let (args, env) = theirs.unwrap_or_default();
                    above.js = !script.is_empty();
                    add(kit, bin.to_string_lossy().into_owned(), args, env);
                    break;
                }
            }
        }
        if has("platformio.ini") && dir.join("test").is_dir() {
            add(Kit::PlatformIo, "pio".into(), vec![], vec![]);
        }
        if has("CTestTestfile.cmake") {
            // Only the first line of the many that say how it is built: "CMAKE_CONFIGURATION_TYPES:STRING=Debug;Release".
            let cache = text(&dir.join("CMakeCache.txt"));
            let kinds = cache.lines().find_map(|l| l.strip_prefix("CMAKE_CONFIGURATION_TYPES:")?.split_once('=')).map_or("", |x| x.1);
            let kind = kinds.split(';').find(|k| *k == "Debug").or(kinds.split(';').next()).unwrap_or("");
            add(Kit::Ctest, "ctest".into(), if kind.is_empty() { vec![] } else { vec!["-C".into(), kind.into()] }, vec![]);
            // Its folders have such a file too, and belong to it.
            continue;
        }
        if deep == 0 && let Some(target) = target_of(&dir) {
            add(Kit::Make, target.into(), vec![], vec![]);
        }
        if deep < 3 {
            todo.extend(folders(&dir).into_iter().rev().map(|d| (d, deep + 1, above.clone())));
        }
    }
    // A make that only starts one of the others would run everything twice.
    let others: Vec<Kit> = out.iter().map(|s| s.kit).filter(|k| *k != Kit::Make).collect();
    out.retain(|s| s.kit != Kit::Make || !starts_one_of(&recipe(&s.dir, &s.with), &others));
    out
}

fn makefile(d: &Path) -> String {
    ["GNUmakefile", "makefile", "Makefile"].iter().map(|n| d.join(n)).find(|f| f.is_file()).map_or(String::new(), |f| text(&f))
}

/// "test: a b" of a Makefile, and not "test := 1".
fn rule<'a>(l: &'a str, target: &str) -> Option<&'a str> {
    l.strip_prefix(target)?.trim_start().strip_prefix(':').filter(|r| !r.starts_with('='))
}

fn target_of(d: &Path) -> Option<&'static str> {
    let t = makefile(d);
    ["test", "check", "tests"].into_iter().find(|w| t.lines().any(|l| rule(l, w).is_some()))
}

/// The lines that make runs for a target, with those of the targets that it needs.
fn recipe(d: &Path, target: &str) -> String {
    let t = makefile(d);
    let mut out = String::new();
    let mut want = vec![target.to_string()];
    for _ in 0..8 {
        let Some(w) = want.pop() else { break };
        let mut on = false;
        for l in t.lines() {
            if let Some(needs) = rule(l, &w) {
                (on, _) = (true, want.extend(needs.split_whitespace().take(8).map(String::from)));
            } else if l.starts_with('\t') {
                if on { out.push_str(l); out.push('\n') }
            } else if !l.trim().is_empty() {
                on = false;
            }
        }
    }
    out
}

fn starts_one_of(line: &str, kits: &[Kit]) -> bool {
    kits.iter().any(|k| match k { Kit::Cargo => &["cargo test", "cargo nextest"][..], Kit::Pytest | Kit::Unittest => &["pytest", "unittest", "tox", "nox"], Kit::Go => &["go test", "gotestsum"], Kit::Ctest => &["ctest", "--target test", "ninja test"], Kit::Vitest | Kit::Jest => &["vitest", "jest", "npm test", "npm t", "npm run test", "pnpm test", "pnpm run test", "pnpm t", "yarn test", "yarn run test", "bun run test"], Kit::PlatformIo => &["pio test", "platformio test"], Kit::Make => &["make test", "make check", "make tests"] }.iter().any(|w| line.lines().any(|l| l.split(['&', ';', '|', '(', ')', '"', '\'']).any(|l| { let l = format!("{} ", l.trim().trim_start_matches('@')); l.starts_with(&format!("{w} ")) || l.contains(&format!(" {w} ")) || l.contains(&format!("/{w} ")) }))))
}

/// Whether a task, such as "npm test", only runs what the list has already.
pub fn covers(suites: &[Suite], line: &str, cwd: &Path) -> bool {
    let near: Vec<Kit> = suites.iter().filter(|s| cwd.starts_with(&s.dir) || s.dir.starts_with(cwd)).map(|s| s.kit).collect();
    let mut line = line.trim().to_string();
    // "make test" stands for what it starts.
    if let Some(t) = line.strip_prefix("make ").map(str::trim).filter(|t| !t.contains(' ')) {
        if near.contains(&Kit::Make) { return true }
        line = recipe(cwd, t);
    }
    starts_one_of(&line, &near)
}

fn is_test(n: &str) -> bool {
    n.ends_with(".py") && (n.starts_with("test_") || n.ends_with("_test.py"))
}

fn tests_of(d: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(d).into_iter().flatten().flatten().take(1000).filter(|e| is_test(&e.file_name().to_string_lossy())).map(|e| e.path()).collect()
}

/// Test files in a folder and those below, but not in a project of its own, if `all` does not say so.
fn below(d: &Path, deep: usize, all: bool, out: &mut Vec<PathBuf>) {
    if out.len() > 200 || !all && ["pyproject.toml", "setup.py"].iter().any(|n| d.join(n).is_file()) {
        return;
    }
    out.extend(tests_of(d));
    if deep > 0 {
        folders(d).iter().for_each(|d| below(d, deep - 1, all, out));
    }
}

/// The interpreter of the project's own environment with the folder of its packages, and else the one of the computer.
fn python_of(d: &Path, unix: bool) -> (String, Option<PathBuf>) {
    let inside = if unix { "bin/python" } else { "Scripts/python.exe" };
    // Its python is often a link that leads out of here, and in the Linux of Windows one that Windows cannot follow.
    let env = d.ancestors().take(3).flat_map(|d| [".venv", "venv", "env"].map(|v| d.join(v))).find(|v| v.join("pyvenv.cfg").is_file());
    let Some(env) = env else { return (if unix { "python3" } else { "python" }.into(), None) };
    let packages = if unix { std::fs::read_dir(env.join("lib")).into_iter().flatten().flatten().map(|e| e.path().join("site-packages")).find(|p| p.is_dir()) } else { Some(env.join("Lib/site-packages")) };
    (env.join(inside).to_string_lossy().into_owned(), packages)
}

type Words = (Vec<String>, Vec<(String, String)>);

/// What a script such as "NODE_OPTIONS=x jest --config y" gives to its tool. None when it does not start the tool.
fn words_of(script: &str, tool: &str) -> Option<Words> {
    let last = script.rsplit("&&").next()?.trim();
    if !last.split(|c: char| !(c.is_alphanumeric() || "_-".contains(c))).any(|w| w == tool) {
        return None;
    }
    // Anything that only a shell can read is left to the tool's own settings.
    let mut words: std::collections::VecDeque<String> = if last.contains(['"', '\'', '$', '`', '|', ';', '<', '>', '\\']) { return Some(Words::default()) } else { last.split_whitespace().map(String::from).collect() };
    let mut env = vec![];
    while let Some(w) = words.pop_front() {
        if w == "cross-env" || w == "npx" || w == "dotenv" || w == "--" { continue }
        if let Some((a, b)) = w.split_once('=').filter(|x| !x.0.starts_with('-') && x.0.chars().all(|c| c.is_alphanumeric() || c == '_')) {
            env.push((a.to_string(), b.to_string()));
        } else if w == "node" {
            // "node --experimental-vm-modules node_modules/jest/bin/jest.js": the flags of node.
            let mut flags = vec![];
            while words.front().is_some_and(|w| w.starts_with('-')) { flags.extend(words.pop_front()) }
            if !flags.is_empty() { env.push(("NODE_OPTIONS".into(), flags.join(" "))) }
        } else if w == tool || w.ends_with(&format!("/{tool}")) || w.ends_with(&format!("/{tool}.js")) || w.ends_with(&format!("/{tool}.mjs")) {
            break;
        } else {
            return Some(Words::default());
        }
    }
    let mut args = vec![];
    while let Some(w) = words.pop_front() {
        // It would wait for changes, or fail for too little coverage, or write in another form.
        if ["run", "watch", "dev", "--run", "-w", "--ui", "--json"].contains(&w.as_str()) || w.starts_with("--watch") || w.starts_with("--coverage") { continue }
        if w.starts_with("--reporter") || w.starts_with("--outputFile") {
            if !w.contains('=') { words.pop_front(); }
            continue;
        }
        args.push(w);
    }
    Some((args, env))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::place;

    fn found(n: &str, files: &[(&str, &str)]) -> Vec<(Kit, String)> {
        let d = place(n, files);
        let out = find(&d).iter().map(|s| (s.kit, s.dir.strip_prefix(&d).unwrap().to_string_lossy().replace('\\', "/"))).collect();
        std::fs::remove_dir_all(d).unwrap();
        out
    }

    #[test]
    fn a_project_says_what_tests_it_has() {
        let v = found("find", &[("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"crates/out\"]\n"), ("crates/a/Cargo.toml", "[package]\nname = \"a\"\n"), ("crates/out/Cargo.toml", "[package]\nname = \"out\"\n"), ("go/go.mod", ""), ("build/CTestTestfile.cmake", ""), ("build/sub/CTestTestfile.cmake", ""), ("fw/platformio.ini", ""), ("fw/test/a.c", ""), ("web/package.json", "{\"devDependencies\": {\"vitest\": \"1\"}}"), ("Makefile", "test: all\n\tcargo test\n")]);
        assert_eq!(v, [(Kit::Cargo, "".into()), (Kit::Ctest, "build".into()), (Kit::Cargo, "crates/out".into()), (Kit::PlatformIo, "fw".into()), (Kit::Go, "go".into())]);
        // A make that runs tests of its own stays beside the others.
        assert_eq!(found("both", &[("Makefile", "TEST := 1\ncheck : a\n\t./a\n"), ("tools/test_x.py", "def test_x(): pass\n")]), [(Kit::Make, "".into()), (Kit::Pytest, "tools".into())]);
        assert_eq!(found("needs", &[("Makefile", "test: lint unit\nunit:\n\t@python3 -m pytest -q\n"), ("tests/test_x.py", "")]), [(Kit::Unittest, "".into())]);
    }

    #[test]
    fn python_tests_run_from_the_top_of_their_project() {
        assert_eq!(found("deep", &[("tests/unit/test_a.py", "import pytest\n"), ("tests/more/test_b.py", "")]), [(Kit::Pytest, "".into())]);
        assert_eq!(found("src", &[("pyproject.toml", "[project]\n"), ("src/app/sums_test.py", "import unittest\n")]), [(Kit::Unittest, "".into())]);
        // Many projects in one folder, whose top has settings for other tools only.
        assert_eq!(found("mono", &[("pyproject.toml", "[tool.ruff]\n"), ("a/pyproject.toml", ""), ("a/tests/test_a.py", ""), ("b/setup.py", ""), ("b/tests/test_b.py", "")]), [(Kit::Unittest, "a".into()), (Kit::Unittest, "b".into())]);
        assert_eq!(found("told", &[("pyproject.toml", "[tool.pytest.ini_options]\n"), ("a/pyproject.toml", ""), ("a/tests/test_a.py", "")]), [(Kit::Pytest, "".into())]);
        assert!(found("bad", &[("tests/fixtures/test_a.py", ""), ("notes/a.py", "")]).is_empty());
    }

    #[test]
    fn scripts_of_javascript_say_how_they_start() {
        let w = |s: &str| words_of(s, "jest").map(|(a, e)| format!("{} | {}", a.join(" "), e.iter().map(|(a, b)| format!("{a}={b}")).collect::<Vec<_>>().join(" ")));
        assert_eq!(w("tsc -p . && cross-env CI=1 jest --config x.js --coverage --watchAll=false").as_deref(), Some("--config x.js | CI=1"));
        assert_eq!(w("node --experimental-vm-modules node_modules/.bin/jest -i").as_deref(), Some("-i | NODE_OPTIONS=--experimental-vm-modules"));
        assert_eq!(w("jest --reporters=default --outputFile a.json src").as_deref(), Some("src | "));
        assert_eq!((w("jest -t \"a b\"").as_deref(), w("mocha"), w("echo jest-like"), w("")), (Some(" | "), None, None, None));
        // The tool stands at the top, and each package says that it uses it.
        let v = found("hoisted", &[("package.json", "{\"devDependencies\": {\"vitest\": \"3\"}, \"scripts\": {\"test\": \"turbo run test\"}}"), ("node_modules/.bin/vitest", ""), ("node_modules/.bin/vitest.cmd", ""), ("packages/a/package.json", "{\"scripts\": {\"test\": \"vitest run\"}}"), ("packages/b/package.json", "{\"scripts\": {\"test\": \"mocha\"}}")]);
        assert_eq!(v, [(Kit::Vitest, "packages/a".into())]);
    }

    #[test]
    fn a_task_is_known_to_be_in_the_list() {
        let s = |kit, dir: &str| Suite { kit, dir: dir.into(), with: String::new(), args: vec![], env: vec![] };
        let v = [s(Kit::Cargo, "/p"), s(Kit::Vitest, "/p/web")];
        let c = |l: &str, d: &str| covers(&v, l, Path::new(d));
        assert!(c("cargo test", "/p") && c("npm test", "/p/web") && c("npm run test", "/p/web") && c("cd web && npm test", "/p"));
        assert!(!c("npm run test:e2e", "/p/web") && !c("mocha", "/p/web") && !c("npm test", "/q") && !c("go test ./...", "/p"));
    }
}

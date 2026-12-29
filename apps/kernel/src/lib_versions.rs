//! Which library versions a build used: `kernel-cli lib-versions [PROJECT] [--list FILE] [--declared-only] [--json]`.
//!
//! Read from the project folder (default `.`), whatever is there:
//! - `platformio.ini`: the `lib_deps` of each `[env:NAME]` (with `${section.key}`, `extends` and `[env]` followed), and
//!   `.pio/libdeps/ENV/LIB/library.json` or `library.properties`: the version that is installed, which is the version the build used;
//! - ESP-IDF: `dependencies.lock` (the versions the build resolved, with `idf` itself) and every `idf_component.yml` that is not under
//!   `managed_components`, `build` or `.pio` (what the project asks for);
//! - git submodules: `.gitmodules`, and the commit each path is at, read with `git ls-files -s` through `quarter_engine::git::reads`,
//!   which runs nothing that the project's own settings name (Not checked when git is not there, when the folder is not the top of its
//!   repository, where git reads `.gitmodules`, or when the project has a git setting that the door does not know);
//! - CMake: `FetchContent_Declare(NAME GIT_REPOSITORY ... GIT_TAG ...)` or `URL ... URL_HASH ...` in CMakeLists.txt and `*.cmake`.
//!
//! A version is pinned when it is an exact version (`1.2.3`, `v1.2.3`, `=1.2.3`), a version-shaped tag (`v1.2.3`, `1.2.3-rc1`) or a full
//! 40 digit commit, a submodule commit, a locked version, or a URL with a URL_HASH. It is floating, and the line FAILS, when it is a range
//! (`^1.2`, `~1.2`, `>=1`, `*`, `latest`), a branch name, no version at all, no GIT_TAG, a URL with no hash; a floating spec in
//! `idf_component.yml` is held by the lock when the lock has the library. It is Not checked when it is a variable (`${X}`), a link to a local
//! folder, a library that is installed but declared nowhere, or a pinned library that is not installed here (give `--declared-only` to hold
//! what is declared).
//!
//! `--list FILE` is the list that you type, one line each: `NAME required VERSION` or `NAME allowed VERSION VERSION ...` (a name is
//! compared in lower case, after the last `/`; a version without its `v`; a commit by its first 7 or more characters). A pinned library
//! that is not on the list is Not checked, one with another version FAILS, and a required library that was not found FAILS.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked (nothing found at all too), 2 bad input.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::field::{self, Line, Out, answer, verdict};
use crate::walk;

pub const USAGE: &str = "kernel-cli lib-versions [PROJECT] [--list FILE] [--declared-only] [--json]\n\n  PROJECT         the project folder (default .): platformio.ini and .pio/libdeps, dependencies.lock and idf_component.yml, .gitmodules, CMake FetchContent\n  --list FILE     one line each: NAME required VERSION | NAME allowed VERSION VERSION ...\n  --declared-only a pinned library that is not installed here, or does not tell its version, is held by what is declared\n\nA floating version (a range, a branch, no tag) FAILS.\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

enum Pin {
    Pinned(String),
    Floating(String),
    Unknown(String),
}

struct Entry {
    source: String,
    name: String,
    declared: Option<String>,
    pin: Pin,
    note: String,
}

fn version_shaped(s: &str) -> bool {
    let t = s.strip_prefix(['v', 'V']).unwrap_or(s);
    let b = t.as_bytes();
    let (mut i, mut groups) = (0usize, 0usize);
    loop {
        let st = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == st {
            break;
        }
        groups += 1;
        if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
            i += 1;
            continue;
        }
        break;
    }
    if groups == 0 {
        return false;
    }
    i == b.len() || (matches!(b[i], b'-' | b'+' | b'_') && t[i + 1..].bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b'+')))
}

fn commit(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn pinned_ref(s: &str) -> bool {
    commit(s) || version_shaped(s)
}

fn norm_name(n: &str) -> String {
    n.rsplit('/').next().unwrap_or(n).trim().to_lowercase()
}

fn norm_version(v: &str) -> String {
    let t = v.trim().trim_start_matches('=').trim();
    t.strip_prefix(['v', 'V']).unwrap_or(t).to_lowercase()
}

fn same_version(a: &str, b: &str) -> bool {
    // A last zero may be left out: 2.8 is 2.8.0. Only for a version of numbers and points.
    let short = |v: &str| -> String {
        let mut v = v;
        while v.bytes().all(|c| c.is_ascii_digit() || c == b'.') && v.ends_with(".0") {
            v = &v[..v.len() - 2];
        }
        v.to_string()
    };
    let (a, b) = (norm_version(a), norm_version(b));
    short(&a) == short(&b) || (a.len() >= 7 && b.len() >= 7 && a.bytes().all(|c| c.is_ascii_hexdigit()) && b.bytes().all(|c| c.is_ascii_hexdigit()) && (a.starts_with(&b) || b.starts_with(&a)))
}

fn unquote(s: &str) -> String {
    s.trim().trim_matches(|c| c == '"' || c == '\'').to_string()
}

// ---- the list

struct Rule {
    required: bool,
    versions: Vec<String>,
}

fn read_list(path: &str) -> Result<BTreeMap<String, Rule>, String> {
    let file = field::name_of(path);
    let text = field::read_text(path)?;
    if !text.ends_with('\n') {
        return Err(format!("{file}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    let mut out = BTreeMap::new();
    for (i, l) in text.lines().enumerate() {
        let n = i + 1;
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let w: Vec<&str> = t.split_whitespace().collect();
        if w.len() < 3 {
            return Err(format!("{file}: line {n}: write NAME required VERSION, or NAME allowed VERSION VERSION ..."));
        }
        let required = match w[1] {
            "required" => true,
            "allowed" => false,
            x => return Err(format!("{file}: line {n}: the word {x} is not known: write required or allowed")),
        };
        if required && w.len() != 3 {
            return Err(format!("{file}: line {n}: required takes one version, not {}", w.len() - 2));
        }
        let key = norm_name(w[0]);
        if out.contains_key(&key) {
            return Err(format!("{file}: line {n}: the library {} is on the list already", w[0]));
        }
        if w[2..].iter().any(|v| ["*", "latest"].contains(v) || v.starts_with(['^', '~', '<', '>'])) {
            return Err(format!("{file}: line {n}: a version on the list is an exact version, not a range"));
        }
        out.insert(key, Rule { required, versions: w[2..].iter().map(|s| s.to_string()).collect() });
    }
    if out.is_empty() {
        return Err(format!("{file}: no library is written"));
    }
    Ok(out)
}

// ---- PlatformIO

/// A line without its comment: PlatformIO takes a `;` or `#` after white space to start one.
fn before_comment(l: &str) -> &str {
    let mut space = false;
    for (i, c) in l.char_indices() {
        if space && (c == ';' || c == '#') {
            return &l[..i];
        }
        space = c.is_whitespace();
    }
    l
}

fn ini_sections(text: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut out: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let (mut sec, mut key): (String, Option<String>) = (String::new(), None);
    for l in text.lines().map(before_comment) {
        let t = l.trim();
        if t.is_empty() || t.starts_with(';') || t.starts_with('#') {
            continue;
        }
        if l.starts_with(|c: char| c.is_whitespace()) {
            if let Some(k) = &key {
                let e = out.entry(sec.clone()).or_default().entry(k.clone()).or_default();
                e.push('\n');
                e.push_str(t);
            }
            continue;
        }
        if let Some(s) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            sec = s.trim().to_string();
            key = None;
            out.entry(sec.clone()).or_default();
            continue;
        }
        if let Some((k, v)) = t.split_once(['=', ':']) {
            let k = k.trim().to_lowercase();
            out.entry(sec.clone()).or_default().insert(k.clone(), v.trim().to_string());
            key = Some(k);
        }
    }
    out
}

fn ini_get(secs: &BTreeMap<String, BTreeMap<String, String>>, sec: &str, key: &str, depth: usize) -> Option<String> {
    if depth > 6 {
        return None;
    }
    let s = secs.get(sec)?;
    if let Some(v) = s.get(key) {
        return Some(v.clone());
    }
    if let Some(ext) = s.get("extends") {
        for e in ext.split([',', '\n']).map(str::trim).filter(|e| !e.is_empty()) {
            if let Some(v) = ini_get(secs, e, key, depth + 1) {
                return Some(v);
            }
        }
    }
    if sec.starts_with("env:") {
        return ini_get(secs, "env", key, depth + 1);
    }
    None
}

/// `${section.key}` replaced by the value of that key (depth 5). Left as it is when it cannot be followed.
fn ini_expand(secs: &BTreeMap<String, BTreeMap<String, String>>, v: &str, depth: usize) -> String {
    let mut out = String::new();
    let mut rest = v;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let Some(e) = rest[i..].find('}') else { break };
        let refname = &rest[i + 2..i + e];
        let repl = refname.split_once('.').and_then(|(s, k)| if depth < 5 { ini_get(secs, s, &k.to_lowercase(), 0).map(|v| ini_expand(secs, &v, depth + 1)) } else { None });
        match repl {
            Some(r) => out.push_str(&r),
            None => out.push_str(&rest[i..i + e + 1]),
        }
        rest = &rest[i + e + 1..];
    }
    out.push_str(rest);
    out
}

fn split_deps(v: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for line in v.lines() {
        for piece in line.split(',') {
            let p = piece.trim();
            if p.is_empty() {
                continue;
            }
            if p.starts_with(['<', '>', '=', '~', '^']) || p.starts_with(|c: char| c.is_ascii_digit()) {
                if let Some(last) = out.last_mut() {
                    last.push(',');
                    last.push_str(p);
                    continue;
                }
            }
            out.push(p.to_string());
        }
    }
    out
}

/// A library of lib_deps: name, the spec as written, and what it comes to.
fn pio_entry(raw: &str) -> (String, Option<String>, Pin) {
    let r = raw.trim();
    if r.contains("${") {
        return (r.to_string(), Some(r.to_string()), Pin::Unknown("a reference that was not followed".into()));
    }
    if r.starts_with("symlink://") {
        return (norm_name(r.trim_start_matches("symlink://")), Some(r.to_string()), Pin::Unknown("a link to a local folder: its version is not known".into()));
    }
    let r2 = r.split_once('=').filter(|(n, rest)| !n.contains("://") && !n.contains('@') && (rest.contains("://") || rest.starts_with("git@"))).map_or(r, |(_, rest)| rest);
    if r2.contains("://") || r2.starts_with("git@") {
        let (url, gref) = r2.split_once('#').map_or((r2, None), |(u, g)| (u, Some(g)));
        let name = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url).trim_end_matches(".git").to_string();
        let pin = match gref {
            Some(g) if pinned_ref(g) => Pin::Pinned(g.to_string()),
            Some(g) => Pin::Floating(format!("the ref {g} is a branch or a name, not a version tag or a commit")),
            None => Pin::Floating("no #tag or #commit: it is the default branch".into()),
        };
        return (name, Some(r.to_string()), pin);
    }
    let (name, spec) = r2.split_once('@').map_or((r2, None), |(n, s)| (n.trim(), Some(s.trim())));
    let pin = match spec {
        None => Pin::Floating("no version is written: it is the newest".into()),
        Some(s) => {
            let t = s.trim_start_matches('=').trim();
            if version_shaped(t) { Pin::Pinned(t.to_string()) } else { Pin::Floating(format!("{s} is a range or a name, not an exact version")) }
        }
    };
    (name.to_string(), spec.map(String::from), pin)
}

struct Installed {
    env: String,
    folder: String,
    name: String,
    version: Option<String>,
}

fn read_installed(dir: &Path) -> Vec<Installed> {
    let mut out = vec![];
    let base = dir.join(".pio/libdeps");
    let Ok(envs) = std::fs::read_dir(&base) else { return out };
    let mut envs: Vec<PathBuf> = envs.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    envs.sort();
    for e in envs {
        let env = e.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let Ok(libs) = std::fs::read_dir(&e) else { continue };
        let mut libs: Vec<PathBuf> = libs.flatten().map(|l| l.path()).filter(|p| p.is_dir()).collect();
        libs.sort();
        for l in libs {
            let folder = l.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let (mut name, mut version) = (folder.clone(), None);
            if let Ok(t) = std::fs::read_to_string(l.join("library.json")) {
                if let Ok(Value::Object(o)) = serde_json::from_str::<Value>(&t) {
                    if let Some(Value::String(n)) = o.get("name") {
                        name = n.clone();
                    }
                    if let Some(Value::String(v)) = o.get("version") {
                        version = Some(v.clone());
                    }
                }
            } else if let Ok(t) = std::fs::read_to_string(l.join("library.properties")) {
                for line in t.lines() {
                    if let Some((k, v)) = line.split_once('=') {
                        match k.trim() {
                            "name" => name = v.trim().to_string(),
                            "version" => version = Some(v.trim().to_string()),
                            _ => {}
                        }
                    }
                }
            }
            out.push(Installed { env: env.clone(), folder, name, version });
        }
    }
    out
}

fn platformio(dir: &Path, declared_only: bool, facts: &mut Vec<(String, String)>, entries: &mut Vec<Entry>) -> Result<bool, String> {
    let ini = dir.join("platformio.ini");
    let installed = read_installed(dir);
    if !ini.is_file() && installed.is_empty() {
        return Ok(false);
    }
    let mut seen_installed = vec![false; installed.len()];
    if ini.is_file() {
        let text = std::fs::read_to_string(&ini).map_err(|e| format!("{} cannot be read: {e}", ini.display()))?;
        let secs = ini_sections(&text);
        let envs: Vec<&String> = secs.keys().filter(|s| s.starts_with("env:")).collect();
        facts.push(("platformio.ini".into(), format!("{} environment{}", envs.len(), if envs.len() == 1 { "" } else { "s" })));
        for env in envs {
            let short = env.trim_start_matches("env:");
            let Some(deps) = ini_get(&secs, env, "lib_deps", 0) else { continue };
            for raw in split_deps(&ini_expand(&secs, &deps, 0)) {
                let (name, spec, mut pin) = pio_entry(&raw);
                let key = norm_name(&name);
                let hit = installed.iter().position(|i| i.env == short && (norm_name(&i.name) == key || norm_name(&i.folder) == key));
                let mut note = String::new();
                let mut new_pin: Option<Pin> = None;
                if let Some(h) = hit {
                    seen_installed[h] = true;
                    let inst = &installed[h];
                    // A library file that names no version, or a version where a commit was asked for, does not show what is installed.
                    let silent = |why: String, d: &str| {
                        if declared_only {
                            Pin::Pinned(d.to_string())
                        } else {
                            Pin::Unknown(format!("installed, but {why}, so the version the build used is not known (--declared-only holds what is declared); declared {d}"))
                        }
                    };
                    match (&pin, &inst.version) {
                        (Pin::Pinned(d), None) => new_pin = Some(silent("its library file has no version".into(), d)),
                        (Pin::Pinned(d), Some(v)) if commit(d) && !commit(v) => new_pin = Some(silent(format!("its library file says {v}, which names no commit"), d)),
                        (Pin::Pinned(d), Some(v)) if !same_version(d, v) => new_pin = Some(Pin::Floating(format!("declared {d} but {v} is installed"))),
                        (Pin::Pinned(_), Some(v)) => {
                            new_pin = Some(Pin::Pinned(v.clone()));
                            note = "declared and installed agree".into();
                        }
                        (Pin::Floating(why), v) => new_pin = Some(Pin::Floating(format!("{why}{}", v.as_ref().map_or(String::new(), |v| format!("; {v} is installed now, and the next install may pick another"))))),
                        _ => {}
                    }
                } else if let Pin::Pinned(d) = &pin {
                    if declared_only {
                        note = "declared only (--declared-only): not installed here".into();
                    } else {
                        new_pin = Some(Pin::Unknown(format!("not installed in .pio/libdeps/{short}, so the version the build used was not read (--declared-only holds what is declared); declared {d}")));
                    }
                }
                if let Some(p) = new_pin {
                    pin = p;
                }
                entries.push(Entry { source: format!("platformio.ini, env {short}"), name, declared: spec, pin, note });
            }
        }
    }
    if !installed.is_empty() {
        facts.push((".pio/libdeps".into(), format!("{} installed librar{}", installed.len(), if installed.len() == 1 { "y" } else { "ies" })));
    }
    let declared_any = ini.is_file();
    for (i, inst) in installed.iter().enumerate() {
        if !seen_installed[i] {
            let pin = Pin::Unknown(if declared_any { "installed but not in the lib_deps of its environment, so nothing fixes its version".into() } else { "installed, and there is no platformio.ini to say what was asked for".into() });
            let note = inst.version.as_ref().map_or("no version in its library file".to_string(), |v| format!("installed version {v}"));
            entries.push(Entry { source: format!(".pio/libdeps, env {}", inst.env), name: inst.name.clone(), declared: None, pin, note });
        }
    }
    Ok(true)
}

// ---- ESP-IDF

fn yaml_lines(text: &str) -> Vec<(usize, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.split(" #").next().unwrap_or(l);
            let t = l.trim();
            if t.is_empty() || t.starts_with('#') {
                return None;
            }
            Some((l.len() - l.trim_start().len(), t.to_string()))
        })
        .collect()
}

fn read_lock(text: &str) -> Vec<(String, String)> {
    let (mut out, mut in_deps, mut cur): (Vec<(String, String)>, bool, Option<(String, Option<String>)>) = (vec![], false, None);
    let flush = |cur: &mut Option<(String, Option<String>)>, out: &mut Vec<(String, String)>| {
        // An entry with no version is kept with an empty one: a lock that is cut off loses its last version.
        if let Some((n, v)) = cur.take() {
            out.push((n, v.unwrap_or_default()));
        }
        *cur = None;
    };
    for (ind, t) in yaml_lines(text) {
        if ind == 0 {
            flush(&mut cur, &mut out);
            in_deps = t == "dependencies:";
        } else if in_deps && ind == 2 && t.ends_with(':') {
            flush(&mut cur, &mut out);
            cur = Some((unquote(t.trim_end_matches(':')), None));
        } else if in_deps && ind == 4 {
            if let (Some(v), Some(c)) = (t.strip_prefix("version:"), cur.as_mut()) {
                c.1 = Some(unquote(v));
            }
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// A manifest: (library, spec) and whether the library names a git or path source with no version.
fn read_manifest(text: &str) -> Vec<(String, Option<String>, Option<String>)> {
    let (mut out, mut in_deps): (Vec<(String, Option<String>, Option<String>)>, bool) = (vec![], false);
    for (ind, t) in yaml_lines(text) {
        if ind == 0 {
            in_deps = t == "dependencies:";
        } else if in_deps && ind == 2 {
            if let Some((n, v)) = t.split_once(':') {
                let v = unquote(v);
                out.push((unquote(n), if v.is_empty() { None } else { Some(v) }, None));
            }
        } else if in_deps && ind >= 4 {
            if let Some(last) = out.last_mut() {
                if let Some(v) = t.strip_prefix("version:") {
                    last.1 = Some(unquote(v));
                } else if let Some(g) = t.strip_prefix("git:").or_else(|| t.strip_prefix("path:")) {
                    last.2 = Some(format!("{} {}", t.split(':').next().unwrap_or(""), unquote(g)));
                }
            }
        }
    }
    out
}

fn skipped() -> [&'static str; 7] {
    [".git", "managed_components", "build", ".pio", "node_modules", "_deps", "target"]
}

fn esp_idf(dir: &Path, facts: &mut Vec<(String, String)>, entries: &mut Vec<Entry>, problems: &mut Vec<String>) -> Result<bool, String> {
    let lock_path = dir.join("dependencies.lock");
    let w = walk::walk(&[dir.display().to_string()], &skipped(), Some(&["yml"][..]))?;
    let manifests: Vec<&PathBuf> = w.files.iter().filter(|f| f.file_name().is_some_and(|n| n == "idf_component.yml")).collect();
    problems.extend(w.problems.iter().cloned());
    if !lock_path.is_file() && manifests.is_empty() {
        return Ok(false);
    }
    let lock: Vec<(String, String)> = if lock_path.is_file() { read_lock(&std::fs::read_to_string(&lock_path).map_err(|e| format!("{} cannot be read: {e}", lock_path.display()))?) } else { vec![] };
    let mut declared: BTreeMap<String, (String, Option<String>, Option<String>, String)> = BTreeMap::new();
    for m in &manifests {
        let text = std::fs::read_to_string(m).map_err(|e| format!("{} cannot be read: {e}", m.display()))?;
        for (n, spec, src) in read_manifest(&text) {
            declared.entry(n.to_lowercase()).or_insert((n, spec, src, crate::place::shown(m)));
        }
    }
    facts.push(("ESP-IDF".into(), format!("{} lock entr{}, {} manifest{}", lock.len(), if lock.len() == 1 { "y" } else { "ies" }, manifests.len(), if manifests.len() == 1 { "" } else { "s" })));
    let mut names: Vec<String> = lock.iter().map(|(n, _)| n.to_lowercase()).chain(declared.keys().cloned()).collect();
    names.sort();
    names.dedup();
    for key in names {
        let l = lock.iter().find(|(n, _)| n.to_lowercase() == key).map(|(_, v)| v.clone());
        let d = declared.get(&key);
        let name = d.map_or_else(|| lock.iter().find(|(n, _)| n.to_lowercase() == key).map(|(n, _)| n.clone()).unwrap_or_default(), |x| x.0.clone());
        let spec = d.and_then(|x| x.1.clone());
        // The component manager takes three numbers as that version alone, and `~1` behind them as a later packing of it.
        let exact = |s: &str| version_shaped(s.trim_start_matches('=')) && s.matches('.').count() >= 2;
        let (pin, note) = match (&l, &spec, d.and_then(|x| x.2.clone())) {
            (Some(v), _, _) if v.is_empty() => (Pin::Unknown("dependencies.lock has no version for it: the file may be cut off".into()), String::new()),
            (Some(v), _, _) if !v.bytes().any(|b| b.is_ascii_digit()) => (Pin::Unknown(format!("dependencies.lock has {v} for it, which is no version")), String::new()),
            // Of a git source the manifest names a tag and the lock the commit, so only a library of the registry is held to its number.
            (Some(v), Some(s), None) if exact(s) && !same_version(s, v.split('~').next().unwrap_or(v)) => (Pin::Unknown(format!("the manifest asks for {s} and dependencies.lock has {v}, so the lock is of another manifest")), String::new()),
            (Some(v), s, _) => (Pin::Pinned(v.clone()), s.as_ref().map_or("in the lock only (a dependency of a dependency)".to_string(), |s| format!("asked for {s}, locked to {v} by dependencies.lock"))),
            (None, Some(s), _) if version_shaped(s.trim_start_matches('=')) => (Pin::Pinned(s.trim_start_matches('=').to_string()), "exact in the manifest; there is no lock entry".to_string()),
            (None, Some(s), _) => (Pin::Floating(format!("{s} is a range and dependencies.lock has no entry for it")), String::new()),
            (None, None, Some(src)) => (Pin::Unknown(format!("a {src} with no version")), String::new()),
            (None, None, None) => (Pin::Floating("no version is written and there is no lock entry".into()), String::new()),
        };
        entries.push(Entry { source: "ESP-IDF".into(), name, declared: spec, pin, note });
    }
    Ok(true)
}

// ---- submodules

fn submodules(dir: &Path, facts: &mut Vec<(String, String)>, entries: &mut Vec<Entry>) -> Result<bool, String> {
    let gm = dir.join(".gitmodules");
    if !gm.is_file() {
        return Ok(false);
    }
    let text = std::fs::read_to_string(&gm).map_err(|e| format!("{} cannot be read: {e}", gm.display()))?;
    let mut subs: Vec<(String, String, Option<String>)> = vec![];
    let (mut name, mut path, mut branch): (Option<String>, String, Option<String>) = (None, String::new(), None);
    let mut push = |name: &mut Option<String>, path: &mut String, branch: &mut Option<String>, subs: &mut Vec<(String, String, Option<String>)>| {
        if let Some(n) = name.take() {
            subs.push((n, std::mem::take(path), branch.take()));
        }
    };
    for l in text.lines() {
        let t = l.trim();
        if let Some(s) = t.strip_prefix("[submodule").and_then(|r| r.strip_suffix(']')) {
            push(&mut name, &mut path, &mut branch, &mut subs);
            name = Some(s.trim().trim_matches('"').to_string());
        } else if let Some((k, v)) = t.split_once('=') {
            match k.trim() {
                "path" => path = v.trim().to_string(),
                "branch" => branch = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    push(&mut name, &mut path, &mut branch, &mut subs);
    facts.push((".gitmodules".into(), format!("{} submodule{}", subs.len(), if subs.len() == 1 { "" } else { "s" })));
    // Only through the door: it runs nothing that the project's own git settings name. Git reads `.gitmodules` only at the
    // top of a repository, so a folder below the top is told and not read; the door also drops GIT_CEILING_DIRECTORIES.
    let git = quarter_engine::git::reads(dir);
    let first = |e: String| e.lines().next().unwrap_or("").trim().to_string();
    let staged: Result<BTreeMap<String, String>, String> = git
        .text(&["rev-parse", "--show-prefix"])
        .map_err(first)
        .and_then(|prefix| match prefix.trim().trim_end_matches('/') {
            "" => Ok(()),
            below => Err(format!("this folder is {below} inside its git repository, and git reads .gitmodules only at the top")),
        })
        .and_then(|()| git.text(&["ls-files", "-s"]).map_err(first))
        .map(|out| {
            out.lines()
                .filter_map(|l| {
                    let (meta, p) = l.split_once('\t')?;
                    let mut w = meta.split_whitespace();
                    (w.next()? == "160000").then(|| (p.to_string(), w.next().unwrap_or("").to_string()))
                })
                .collect()
        });
    for (n, p, b) in subs {
        let pin = match &staged {
            Err(why) => Pin::Unknown(format!("the commit of the submodule was not read: {why}")),
            Ok(m) => match m.get(&p) {
                Some(sha) => Pin::Pinned(sha.clone()),
                None => Pin::Unknown(format!("the path {p} is not a submodule in the index of this repository")),
            },
        };
        let note = b.map_or(String::new(), |b| format!("tracks the branch {b} on an update with --remote; what is built is the commit"));
        entries.push(Entry { source: ".gitmodules".into(), name: if n.is_empty() { p } else { n }, declared: None, pin, note });
    }
    Ok(true)
}

// ---- CMake FetchContent

fn cmake_calls(text: &str) -> Vec<(usize, Vec<String>)> {
    let mut clean = String::new();
    for l in text.lines() {
        let mut cut = l.len();
        for (i, c) in l.char_indices() {
            if c == '#' && l[..i].matches('"').count() % 2 == 0 {
                cut = i;
                break;
            }
        }
        clean.push_str(&l[..cut]);
        clean.push('\n');
    }
    let low = clean.to_lowercase();
    let mut out = vec![];
    let mut from = 0usize;
    while let Some(i) = low[from..].find("fetchcontent_declare") {
        let at = from + i;
        let after = &clean[at + "fetchcontent_declare".len()..];
        let Some(open) = after.find('(') else { break };
        if !after[..open].trim().is_empty() {
            from = at + 1;
            continue;
        }
        let (mut depth, mut inq, mut end) = (0i32, false, None);
        for (k, c) in after[open..].char_indices() {
            match c {
                '"' => inq = !inq,
                '(' if !inq => depth += 1,
                ')' if !inq => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(open + k);
                        break;
                    }
                }
                _ => {}
            }
        }
        let line = clean[..at].matches('\n').count() + 1;
        match end {
            Some(e) => {
                out.push((line, after[open + 1..e].split_whitespace().map(unquote).collect()));
                from = at + "fetchcontent_declare".len() + e;
            }
            None => {
                out.push((line, vec!["(unclosed)".into()]));
                break;
            }
        }
    }
    out
}

fn cmake(dir: &Path, facts: &mut Vec<(String, String)>, entries: &mut Vec<Entry>, problems: &mut Vec<String>) -> Result<bool, String> {
    let w = walk::walk(&[dir.display().to_string()], &skipped(), Some(&["cmake", "txt"][..]))?;
    problems.extend(w.problems.iter().cloned());
    let mut files = 0usize;
    let mut found = 0usize;
    for f in w.files.iter().filter(|f| f.file_name().is_some_and(|n| n == "CMakeLists.txt") || f.extension().is_some_and(|e| e == "cmake")) {
        let Ok(text) = std::fs::read_to_string(f) else {
            problems.push(format!("{} cannot be read as text", f.display()));
            continue;
        };
        let calls = cmake_calls(&text);
        if calls.is_empty() {
            continue;
        }
        files += 1;
        for (line, toks) in calls {
            found += 1;
            let name = toks.first().cloned().unwrap_or_default();
            let get = |kw: &str| toks.iter().position(|t| t == kw).and_then(|i| toks.get(i + 1)).cloned();
            let source = format!("CMake FetchContent, {}:{line}", crate::place::shown(f));
            let (pin, declared) = if name == "(unclosed)" {
                (Pin::Unknown("the FetchContent_Declare( is never closed".into()), None)
            } else if let Some(tag) = get("GIT_TAG") {
                if tag.contains("${") { (Pin::Unknown(format!("GIT_TAG {tag} is a variable")), Some(tag)) } else if pinned_ref(&tag) { (Pin::Pinned(tag.clone()), Some(tag)) } else { (Pin::Floating(format!("GIT_TAG {tag} is a branch or a name, not a version tag or a commit")), Some(tag)) }
            } else if toks.iter().any(|t| t == "GIT_REPOSITORY") {
                (Pin::Floating("GIT_REPOSITORY with no GIT_TAG: it is the default branch".into()), None)
            } else if let Some(url) = get("URL") {
                let file = url.rsplit('/').next().unwrap_or(&url).to_string();
                if get("URL_HASH").is_some() || get("URL_MD5").is_some() { (Pin::Pinned(file), Some(url)) } else { (Pin::Floating("URL with no URL_HASH: the file may change".into()), Some(url)) }
            } else {
                (Pin::Unknown("neither GIT_TAG nor URL: the source is not read".into()), None)
            };
            entries.push(Entry { source, name, declared, pin, note: String::new() });
        }
    }
    if found > 0 {
        facts.push(("CMake FetchContent".into(), format!("{found} declaration{} in {files} file{}", if found == 1 { "" } else { "s" }, if files == 1 { "" } else { "s" })));
    }
    Ok(found > 0)
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["list"], &["json", "declared-only"], USAGE)?;
    if o.pos.len() > 1 {
        return Err(format!("one project folder at most, {} given\n\n{USAGE}", o.pos.len()));
    }
    let dir = PathBuf::from(o.pos.first().map_or(".", String::as_str));
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    let list = o.one("list")?.map(read_list).transpose()?;
    let (mut facts, mut entries, mut problems): (Vec<(String, String)>, Vec<Entry>, Vec<String>) = (vec![], vec![], vec![]);
    let mut any = false;
    any |= platformio(&dir, o.flag("declared-only"), &mut facts, &mut entries)?;
    any |= esp_idf(&dir, &mut facts, &mut entries, &mut problems)?;
    any |= submodules(&dir, &mut facts, &mut entries)?;
    any |= cmake(&dir, &mut facts, &mut entries, &mut problems)?;
    problems.sort();
    problems.dedup();
    let mut lines: Vec<Line> = problems.iter().map(|p| Line::open("Folder", p.clone())).collect();
    if !any {
        lines.push(Line::open("Sources", format!("none of platformio.ini or .pio/libdeps, dependencies.lock or idf_component.yml, .gitmodules, or a FetchContent_Declare was found in {}", dir.display())));
    }
    let mut rows = vec![];
    let mut seen_names: Vec<String> = vec![];
    for e in &entries {
        let key = norm_name(&e.name);
        seen_names.push(key.clone());
        let what = format!("Library {} ({})", e.name, e.source);
        let rule = list.as_ref().and_then(|l| l.get(&key));
        let (ans, found, note) = match &e.pin {
            Pin::Floating(why) => (answer(false), e.declared.clone().unwrap_or_else(|| "no version".into()), format!("floating: {why}")),
            Pin::Unknown(why) => (quarter_report::Answer::NotChecked(why.clone()), e.declared.clone().unwrap_or_default(), why.clone()),
            Pin::Pinned(v) => match (&list, rule) {
                (None, _) => (answer(true), v.clone(), format!("pinned (no --list: not held against allowed versions){}", if e.note.is_empty() { String::new() } else { format!("; {}", e.note) })),
                (Some(_), None) => {
                    let why = "it is not on the list, so it is neither allowed nor required".to_string();
                    (quarter_report::Answer::NotChecked(why.clone()), v.clone(), why)
                }
                (Some(_), Some(r)) => {
                    let ok = r.versions.iter().any(|a| same_version(a, v));
                    let words = if r.required { format!("required {}", r.versions[0]) } else { format!("allowed {}", r.versions.join(", ")) };
                    (answer(ok), v.clone(), if ok { format!("matches the list ({words})") } else { format!("not on the list: {words}") })
                }
            },
        };
        let used = match &e.pin {
            Pin::Pinned(v) => Some(v.clone()),
            _ => None,
        };
        rows.push(json!({"library": e.name, "source": e.source, "declared": e.declared, "used": used, "state": ans.word()}));
        lines.push(Line::new(verdict(&what, None, found, None, None, "", ans), note));
    }
    if let Some(l) = &list {
        for (k, r) in l {
            if r.required && !seen_names.contains(k) {
                lines.push(Line::new(verdict(&format!("Library {k}"), None, "not found".to_string(), None, None, "", answer(false)), format!("required {} on the list, and no source names it", r.versions[0])));
            }
        }
    }
    let out = Out {
        title: format!("Library versions of {}", dir.display()),
        head: vec![],
        facts,
        lines,
        notes: vec!["pinned is an exact version, a version tag, a 40 digit commit, a locked version or a hashed URL; a range, a branch or no version is floating and fails".into()],
        differs: false,
    };
    Ok(field::finish_with(&out, o.flag("json"), vec![("libraries", json!(rows))]))
}

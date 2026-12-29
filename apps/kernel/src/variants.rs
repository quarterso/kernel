//! The variants of one tree (boards, customers) and how they differ: `kernel-cli variants [PROJECT] [--rules FILE] [--json]`.
//!
//! Read from `platformio.ini` (each `[env:NAME]`, with `[env]`, `extends` and `${section.key}`) or from `CMakePresets.json`
//! (`configurePresets` with `inherits`; hidden ones are only bases). Nothing is run. Listed: each variant, what is the same in
//! all and what differs. `--rules FILE` holds every variant to a line each: `KEY must be VALUE`, `KEY must contain WORD`,
//! `KEY must not contain WORD`, `KEY must be set`. A value that needs the computer's environment (`${sysenv.X}`, `$env{X}`) is
//! Not checked. To build one variant, `kernel-cli run` lists its task. Exit 0 all pass, 3 one failed, 5 not checked, 2 bad input.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use quarter_report::Answer;
use serde_json::Value;

use crate::field::{self, Line, Out, answer, read_text, verdict};

pub const USAGE: &str = "kernel-cli variants [PROJECT] [--rules FILE] [--json]\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

type Keys = BTreeMap<String, String>;

struct Variant {
    name: String,
    keys: Keys,
    /// Why some value is not known.
    open: Vec<String>,
}

fn ini(text: &str) -> Result<BTreeMap<String, Keys>, String> {
    let mut all: BTreeMap<String, Keys> = BTreeMap::new();
    let (mut section, mut key) = (String::new(), String::new());
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(n) = line.strip_prefix('[') {
            section = n.strip_suffix(']').ok_or_else(|| format!("platformio.ini line {}: a [ without ]", i + 1))?.trim().to_string();
            if all.insert(section.clone(), Keys::new()).is_some() {
                return Err(format!("platformio.ini line {}: [{section}] is there twice", i + 1));
            }
            key.clear();
            continue;
        }
        let keys = all.get_mut(&section).ok_or_else(|| format!("platformio.ini line {}: a setting before any section", i + 1))?;
        // A line that is indented goes on the value above.
        if raw.starts_with([' ', '\t']) && !key.is_empty() {
            let v = keys.entry(key.clone()).or_default();
            if !v.is_empty() {
                v.push(' ');
            }
            v.push_str(strip(line));
            continue;
        }
        let (k, v) = line.split_once('=').or_else(|| line.split_once(':')).ok_or_else(|| format!("platformio.ini line {}: not KEY = VALUE", i + 1))?;
        key = k.trim().to_string();
        keys.insert(key.clone(), strip(v.trim()).to_string());
    }
    Ok(all)
}

/// A value without a comment at its end (` ;` or ` #`).
fn strip(v: &str) -> &str {
    let cut = [" ;", " #"].iter().filter_map(|m| v.find(m)).min().unwrap_or(v.len());
    v[..cut].trim_end()
}

fn resolve(all: &BTreeMap<String, Keys>, section: &str, seen: &mut BTreeSet<String>) -> Result<Keys, String> {
    if !seen.insert(section.to_string()) {
        return Err(format!("[{section}] extends itself"));
    }
    let own = all.get(section).ok_or_else(|| format!("there is no section [{section}]"))?;
    let mut out = if section.starts_with("env:") { all.get("env").cloned().unwrap_or_default() } else { Keys::new() };
    if let Some(bases) = own.get("extends") {
        for b in bases.split([',', ' ']).filter(|s| !s.is_empty()) {
            out.extend(resolve(all, b, seen)?);
        }
    }
    out.extend(own.clone());
    out.remove("extends");
    seen.remove(section);
    Ok(out)
}

fn fill(all: &BTreeMap<String, Keys>, mine: &Keys, env: &str, v: &str, depth: u8, open: &mut Vec<String>) -> String {
    let mut out = String::new();
    let mut rest = v;
    while let Some(i) = rest.find("${") {
        let Some(n) = rest[i..].find('}') else { break };
        out += &rest[..i];
        let name = &rest[i + 2..i + n];
        let found = match name.split_once('.') {
            Some(("this", "__env__" | "env")) | None if name == "PIOENV" || name == "this.__env__" => Some(env.to_string()),
            Some(("this", k)) => mine.get(k).cloned(),
            Some((s, k)) if s != "sysenv" && s != "platformio" => resolve(all, s, &mut BTreeSet::new()).ok().and_then(|m| m.get(k).cloned()),
            _ => None,
        };
        match found {
            Some(f) if depth < 8 => out += &fill(all, mine, env, &f, depth + 1, open),
            _ => {
                open.push(format!("${{{name}}} is not known here"));
                out += &rest[i..i + n + 1];
            }
        }
        rest = &rest[i + n + 1..];
    }
    out + rest
}

fn platformio(text: &str) -> Result<Vec<Variant>, String> {
    let all = ini(text)?;
    let extra = all.get("platformio").is_some_and(|p| p.contains_key("extra_configs"));
    let mut out = vec![];
    for section in all.keys().filter(|s| s.starts_with("env:")) {
        let name = section[4..].trim().to_string();
        let mine = resolve(&all, section, &mut BTreeSet::new())?;
        let mut open = if extra { vec!["extra_configs brings more files, which are not read".to_string()] } else { vec![] };
        let keys = mine.iter().map(|(k, v)| (k.clone(), fill(&all, &mine, &name, v, 0, &mut open))).collect();
        out.push(Variant { name, keys, open });
    }
    Ok(out)
}

fn presets(text: &str) -> Result<Vec<Variant>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("CMakePresets.json cannot be read: {e}"))?;
    let list = v["configurePresets"].as_array().ok_or("CMakePresets.json has no configurePresets")?;
    let by: BTreeMap<&str, &Value> = list.iter().filter_map(|p| Some((p["name"].as_str()?, p))).collect();
    fn keys(by: &BTreeMap<&str, &Value>, name: &str, depth: u8) -> Result<Keys, String> {
        let p = by.get(name).ok_or_else(|| format!("a preset inherits {name}, which is not in this file"))?;
        if depth > 16 {
            return Err(format!("{name} inherits itself"));
        }
        let mut out = Keys::new();
        let bases: Vec<&str> = match &p["inherits"] {
            Value::String(s) => vec![s],
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        // The first base wins over the later ones.
        for b in bases.iter().rev() {
            out.extend(keys(by, b, depth + 1)?);
        }
        for k in ["generator", "toolchainFile", "binaryDir"] {
            if let Some(s) = p[k].as_str() {
                out.insert(k.into(), s.into());
            }
        }
        for (k, v) in p["cacheVariables"].as_object().into_iter().flatten() {
            let v = v.get("value").unwrap_or(v);
            out.insert(k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string));
        }
        Ok(out)
    }
    let mut out = vec![];
    for p in list.iter().filter(|p| p["hidden"] != true) {
        let name = p["name"].as_str().ok_or("a preset without a name")?.to_string();
        let k = keys(&by, &name, 0)?;
        let mut open: Vec<String> = k.values().filter(|v| v.contains("$env{") || v.contains("$penv{")).map(|v| format!("{v} needs the environment of the computer")).collect();
        if !v["include"].is_null() {
            open.push("include brings more files, which are not read".into());
        }
        out.push(Variant { name, keys: k, open });
    }
    Ok(out)
}

/// The words of a value as a compiler gets them: quotes taken off, and `-D` joined to its name across any spaces.
fn flags(s: &str) -> String {
    let plain = s.replace(['"', '\''], "");
    let mut words = plain.split_whitespace();
    let mut out: Vec<String> = vec![];
    while let Some(w) = words.next() {
        out.push(if w == "-D" { format!("-D{}", words.next().unwrap_or("")) } else { w.to_string() });
    }
    out.join(" ")
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["rules"], &["json"], USAGE)?;
    let root = o.pos.first().map_or(".", String::as_str);
    let file = |n: &str| Path::new(root).join(n);
    let (source, variants) = if file("platformio.ini").is_file() {
        ("platformio.ini", platformio(&read_text(&file("platformio.ini").to_string_lossy())?)?)
    } else if file("CMakePresets.json").is_file() {
        ("CMakePresets.json", presets(&read_text(&file("CMakePresets.json").to_string_lossy())?)?)
    } else {
        return Err(format!("{root} has no platformio.ini and no CMakePresets.json"));
    };
    if variants.is_empty() {
        return Err(format!("{source} names no variant"));
    }
    let every: BTreeSet<&String> = variants.iter().flat_map(|v| v.keys.keys()).collect();
    let (mut same, mut differs) = (vec![], vec![]);
    for k in &every {
        let first = variants[0].keys.get(*k);
        if variants.iter().all(|v| v.keys.get(*k) == first) {
            same.push(format!("{k} = {}", first.map_or("", String::as_str)));
        } else {
            differs.push((k.as_str(), variants.iter().map(|v| format!("{}: {}", v.name, v.keys.get(*k).map_or("not set", String::as_str))).collect::<Vec<_>>().join(" | ")));
        }
    }
    let mut facts = vec![("Read".to_string(), source.to_string()), ("Variants".to_string(), variants.iter().map(|v| v.name.as_str()).collect::<Vec<_>>().join(", ")), ("The same in all".to_string(), if same.is_empty() { "nothing".into() } else { same.join("; ") })];
    facts.extend(differs.iter().map(|(k, v)| (format!("Differs: {k}"), v.clone())));
    let mut lines = vec![];
    if let Some(path) = o.one("rules")? {
        let text = read_text(path)?;
        for (i, raw) in text.lines().enumerate() {
            let rule = raw.trim();
            if rule.is_empty() || rule.starts_with('#') {
                continue;
            }
            let bad = || format!("{path} line {}: not KEY must [not] contain WORD, must be VALUE or must be set", i + 1);
            let (key, rest) = rule.split_once(" must ").ok_or_else(bad)?;
            let (negated, rest) = rest.strip_prefix("not ").map_or((false, rest), |r| (true, r));
            let (verb, word) = if rest == "be set" { ("set", "") } else if let Some(w) = rest.strip_prefix("contain ") { ("contain", w.trim()) } else if let Some(w) = rest.strip_prefix("be ") { ("be", w.trim()) } else { return Err(bad()) };
            if negated && verb != "contain" {
                return Err(bad());
            }
            let word = flags(word);
            let word = word.as_str();
            let holds = |h: Option<&String>| h.is_some_and(|h| flags(h).split_whitespace().any(|x| x == word));
            for v in &variants {
                let what = format!("{}: {rule}", v.name);
                let key = key.trim();
                let have = v.keys.get(key);
                let why = if let Some(w) = v.open.iter().find(|w| w.contains("brings more files")) {
                    Some(w.clone())
                } else if have.is_some_and(|h| h.contains('$')) {
                    Some(if v.open.is_empty() { "the value holds a variable that is not known here".into() } else { v.open.join("; ") })
                } else if have.is_some_and(|h| h.split_whitespace().any(|x| x.starts_with('!'))) {
                    Some("the value comes from a program that is run at build time".into())
                } else if key == "build_flags" && v.keys.contains_key("extra_scripts") {
                    Some("extra_scripts can change the flags at build time".into())
                } else if key == "build_flags" && verb == "contain" && holds(have) && holds(v.keys.get("build_unflags")) {
                    Some(format!("build_unflags takes {word} out again"))
                } else if verb != "set" && !variants.iter().any(|x| x.keys.contains_key(key)) {
                    Some(format!("no variant has a setting {key}: is it spelled right?"))
                } else {
                    None
                };
                if let Some(why) = why {
                    lines.push(Line::open(&what, why));
                    continue;
                }
                let ok = match verb {
                    "set" => have.is_some_and(|h| !h.is_empty()),
                    "be" => have.is_some_and(|h| flags(h) == word),
                    // `-D DEBUG` and `'-DDEBUG'` are `-DDEBUG`, and `-DDEBUG=1` holds `-DDEBUG`.
                    _ => have.is_some_and(|h| flags(h).split_whitespace().any(|x| x == word || x.strip_prefix(word).is_some_and(|r| r.starts_with('=')))) != negated,
                };
                let found = have.map_or_else(|| "not set".to_string(), Clone::clone);
                lines.push(Line::new(verdict(&what, None, found, None, None, "", answer(ok)), ""));
            }
        }
        if lines.is_empty() {
            return Err(format!("{path} holds no rule"));
        }
    } else {
        for v in variants.iter().filter(|v| !v.open.is_empty()) {
            lines.push(Line::new(verdict(&v.name, None, String::new(), None, None, "", Answer::NotChecked(v.open.join("; "))), ""));
        }
    }
    let out = Out { title: "Variants of one tree".into(), head: vec![], facts, lines, notes: vec!["The files are read, not run: a script that changes settings at build time is not seen.".into()], differs: false };
    Ok(field::finish_with(&out, o.flag("json"), vec![]))
}

//! Pick the board or environment to build for (row 17): `kernel-cli boards [--repo FOLDER] [--pick NAME [--build]]`.
//!
//! The choices are the project's own: each `[env:NAME]` of platformio.ini, each configure preset of CMakePresets.json and
//! CMakeUserPresets.json, and each profile of an Arduino sketch.yaml. Listing only reads. `--build` runs the project's
//! build, so it waits for the folder's trust, and it hands the name to the tool itself, not to a shell.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use crate::field;

pub const USAGE: &str = "kernel-cli boards [--repo FOLDER] [--pick NAME] [--build]\n\n  --pick   the environment, preset or profile: its build commands are printed\n  --build  with --pick: run them. Only in a folder trusted in the window\n\nExit 0 listed or built, 3 the build failed, 5 no choice was found or a file was left out, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

struct Choice {
    name: String,
    board: String,
    from: &'static str,
    default: bool,
    commands: Vec<Vec<String>>,
    /// Why the commands do not build the whole program.
    short: Option<String>,
}

fn words(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

/// The sections of an INI file: name, then key and value. An indented line goes on with the value above it.
pub(crate) fn ini(text: &str) -> Vec<(String, BTreeMap<String, String>)> {
    let mut out: Vec<(String, BTreeMap<String, String>)> = vec![];
    let mut key: Option<String> = None;
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let line = raw.split(" ;").next().unwrap_or("").split(" #").next().unwrap_or("").trim_end();
        let t = line.trim_start();
        if t.is_empty() || t.starts_with(';') || t.starts_with('#') {
            continue;
        }
        if let Some(name) = t.strip_prefix('[').and_then(|r| r.split(']').next()) {
            out.push((name.trim().to_string(), BTreeMap::new()));
            key = None;
            continue;
        }
        let Some((_, map)) = out.last_mut() else { continue };
        if line.starts_with([' ', '\t']) {
            let Some(k) = &key else { continue };
            if let Some(v) = map.get_mut(k) {
                v.push(' ');
                v.push_str(t);
            }
        } else if let Some((k, v)) = t.split_once('=') {
            key = Some(k.trim().to_string());
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    out
}

/// A key of a PlatformIO environment: its own, then of what it extends, then of `[env]`.
pub(crate) fn inherited<'a>(all: &'a [(String, BTreeMap<String, String>)], section: &str, key: &str, depth: u8) -> Option<&'a str> {
    let map = &all.iter().find(|s| s.0 == section)?.1;
    if let Some(v) = map.get(key) {
        return Some(v);
    }
    if depth < 8 {
        if let Some(v) = map.get("extends").into_iter().flat_map(|e| e.split([',', ' '])).filter(|s| !s.is_empty()).find_map(|s| inherited(all, s, key, depth + 1)) {
            return Some(v);
        }
    }
    all.iter().find(|s| s.0 == "env")?.1.get(key).map(String::as_str)
}

fn platformio(text: &str, out: &mut Vec<Choice>, left: &mut Vec<String>) {
    let all = ini(text);
    let top = all.iter().find(|s| s.0 == "platformio").map(|s| &s.1);
    if top.is_some_and(|m| m.contains_key("extra_configs")) {
        left.push("platformio.ini names more files in extra_configs: their environments are not listed".into());
    }
    let default: Vec<&str> = top.and_then(|m| m.get("default_envs")).map(|v| v.split([',', ' ']).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
    for (section, _) in &all {
        let Some(name) = section.strip_prefix("env:").map(str::trim).filter(|n| !n.is_empty()) else { continue };
        out.push(Choice {
            name: name.to_string(),
            board: inherited(&all, section, "board", 0).unwrap_or("").to_string(),
            from: "platformio.ini",
            default: default.contains(&name),
            commands: vec![words(&["pio", "run", "--environment", name])],
            short: None,
        });
    }
}

/// The configure presets, as the task list and the window read them too. One that is not read is named with the reason.
fn cmake(root: &Path, out: &mut Vec<Choice>, left: &mut Vec<String>) -> Result<(), String> {
    let read = quarter_compat::presets::read(root)?;
    left.extend(read.left);
    for p in read.list {
        let commands = p.commands();
        let short = (commands.len() < 2).then(|| "it has no build preset and no build folder Kernel can name, so it is configured only".to_string());
        out.push(Choice { name: p.name, board: p.board.unwrap_or_default(), from: "CMake presets", default: false, commands, short });
    }
    Ok(())
}

/// The profiles of an Arduino sketch.yaml, read by their indentation: `profiles:`, a name, then `fqbn:`.
fn arduino(text: &str, out: &mut Vec<Choice>) {
    let default = text.lines().find_map(|l| l.strip_prefix("default_profile:")).map(|v| v.trim().trim_matches(['"', '\'']).to_string());
    let indent = |l: &str| l.len() - l.trim_start().len();
    let (mut inside, mut step) = (false, 0);
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if indent(line) == 0 {
            inside = t == "profiles:";
            step = 0;
            continue;
        }
        if !inside {
            continue;
        }
        if step == 0 {
            step = indent(line);
        }
        if indent(line) == step {
            if let Some(name) = t.strip_suffix(':').map(|n| n.trim_matches(['"', '\''])) {
                out.push(Choice { name: name.to_string(), board: String::new(), from: "sketch.yaml", default: default.as_deref() == Some(name), commands: vec![words(&["arduino-cli", "compile", "--profile", name])], short: None });
            }
        } else if let Some(v) = t.strip_prefix("fqbn:") {
            if let Some(c) = out.last_mut().filter(|c| c.from == "sketch.yaml") {
                c.board = v.trim().trim_matches(['"', '\'']).to_string();
            }
        }
    }
}

/// An argument as a person would type it in a shell.
fn shown(a: &str) -> String {
    if !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:+=".contains(c)) { a.to_string() } else { format!("'{}'", a.replace('\'', "'\\''")) }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo", "pick"], &["build"], USAGE)?;
    o.files(0, USAGE)?;
    let root = std::path::absolute(o.one("repo")?.unwrap_or(".")).map_err(|e| e.to_string())?;
    if !root.is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    let read = |name: &str| -> Result<Option<String>, String> {
        let p: std::path::PathBuf = root.join(name);
        if !Path::new(&p).exists() {
            return Ok(None);
        }
        field::read_text(&p.to_string_lossy()).map(Some)
    };
    let (mut choices, mut left) = (vec![], vec![]);
    if let Some(t) = read("platformio.ini")? {
        platformio(&t, &mut choices, &mut left);
    }
    cmake(&root, &mut choices, &mut left)?;
    if let Some(t) = read("sketch.yaml")? {
        arduino(&t, &mut choices);
    }
    let Some(want) = o.one("pick")? else {
        if o.flag("build") {
            return Err(format!("--build goes with --pick\n\n{USAGE}"));
        }
        let mut out = String::new();
        for c in &choices {
            let board = if c.board.is_empty() { "board not written" } else { c.board.as_str() };
            out += &format!("{}\t{board}\t{}{}\n", c.name, c.from, if c.default { ", the default" } else { "" });
        }
        for l in &left {
            out += &format!("Not checked: {l}\n");
        }
        if choices.is_empty() {
            out += "No environment, preset or profile was found in platformio.ini, CMakePresets.json or sketch.yaml.\n";
        }
        return Ok((out, if choices.is_empty() || !left.is_empty() { 5 } else { 0 }));
    };
    let hits: Vec<&Choice> = choices.iter().filter(|c| c.name == want).collect();
    let c = match hits.as_slice() {
        [c] => *c,
        [] => {
            // A preset that is there and was not read says why, or it looks as if it were not there.
            let why = left.iter().find(|l| l.contains(&format!("the preset {want:?} is not read"))).map(|l| format!(": {l}")).unwrap_or_default();
            return Err(format!("there is no choice {want}{why}. See kernel-cli boards"));
        }
        _ => return Err(format!("{want} is in more than one file ({}), so it is not known which one is meant", hits.iter().map(|c| c.from).collect::<Vec<_>>().join(", "))),
    };
    // A name that starts with a dash would be read by the tool as an option.
    if c.name.starts_with('-') || c.commands.iter().any(|a| a.last().is_some_and(|l| l.starts_with('-'))) {
        return Err(format!("{want} starts with a dash and is not handed to a tool"));
    }
    let lines: String = c.commands.iter().map(|a| format!("{}\n", a.iter().map(|x| shown(x)).collect::<Vec<_>>().join(" "))).collect();
    let note = c.short.as_ref().map(|s| format!("Not checked: {s}.\n")).unwrap_or_default();
    if !o.flag("build") {
        return Ok((lines + &note, if c.short.is_some() { 5 } else { 0 }));
    }
    crate::run_task::trusted(&root)?;
    for a in &c.commands {
        // The output goes straight to the person as it comes.
        let status = Command::new(&a[0]).args(&a[1..]).current_dir(&root).status().map_err(|e| format!("{} could not start: {e}", a[0]))?;
        if !status.success() {
            return Ok((format!("The build for {want} failed: {} ended with {status}.\n", a[0]), 3));
        }
    }
    Ok((format!("{note}{want} was {}.\n", if c.short.is_some() { "configured, not built" } else { "built" }), if c.short.is_some() { 5 } else { 0 }))
}

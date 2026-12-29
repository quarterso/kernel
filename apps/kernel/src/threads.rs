//! The conversations behind a project's code. Claude Code keeps each one in a file in the person's home folder, and
//! only adds to its end. Kernel notes where in those files the requests and the edits are, so it can go from a line
//! of code to the words that led to it. It keeps places and file names, never the words, and sends nothing anywhere.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use memchr::memmem;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One request and all that came of it, up to the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    /// Where its line begins in the file.
    pub at: u64,
    /// Milliseconds since 1970.
    pub time: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub at: u64,
    pub time: u64,
    /// Its request in `turns`. An edit before any request has none.
    pub turn: Option<usize>,
    /// What the agent said last before it, in the same turn.
    pub said: Option<u64>,
    /// The whole path, as [`plain`] writes it. Empty for a command.
    pub file: String,
}

/// What is known about one conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    /// How far it was read.
    read: u64,
    pub turns: Vec<Turn>,
    pub edits: Vec<Edit>,
    /// Commands that can have written a file: agents often write whole files with one.
    #[serde(default)]
    pub commands: Vec<Edit>,
    #[serde(default)]
    said: Option<u64>,
    /// Where it was held, when the file says so and its folder does not.
    #[serde(default)]
    pub cwd: Option<String>,
}

impl Thread {
    /// Where the turn ends: at the next one, or at the end of what was read.
    pub fn end(&self, turn: usize) -> u64 {
        self.turns.get(turn + 1).map_or(self.read, |t| t.at)
    }
}

/// Written anew when the way it is made changes.
const VERSION: u32 = 2;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Shelf {
    version: u32,
    threads: BTreeMap<String, Thread>,
}

/// All conversations that can have touched a project, by the file each is in.
#[derive(Debug, Default)]
pub struct Threads {
    pub all: BTreeMap<PathBuf, Thread>,
}

/// A path that can be compared: forward slashes, and one way to write a Windows drive, also from inside WSL.
pub fn plain(path: &str) -> String {
    let p = path.replace('\\', "/");
    let p = p.strip_prefix("//?/").unwrap_or(&p);
    let drive = |d: &str, rest: &str| format!("{}:/{}", d.to_lowercase(), rest.to_lowercase());
    if let Some((d, rest)) = p.strip_prefix("/mnt/").and_then(|r| r.split_once('/')).filter(|(d, _)| d.len() == 1) {
        return drive(d, rest);
    }
    match p.split_once(":/") {
        Some((d, rest)) if d.len() == 1 => drive(d, rest),
        _ => p.to_string(),
    }
}

/// The folder name Claude Code uses for a project: every character that is not a letter or digit is a dash.
pub fn folder_name(root: &Path) -> String {
    root.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// The folders of conversations that were held in the project, in a folder above it, or in one inside it.
fn folders(home: &Path, root: &Path) -> Vec<PathBuf> {
    let above: Vec<String> = root.ancestors().take_while(|a| a.parent().is_some()).map(folder_name).collect();
    let inside = format!("{}-", folder_name(root));
    let mut v: Vec<PathBuf> = fs::read_dir(home.join(".claude/projects"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| above.iter().any(|a| a == n) || n.starts_with(&inside)))
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

/// Every conversation file in a folder, and those of the helpers an agent started.
fn files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let (p, kind) = (e.path(), e.file_type());
        if kind.as_ref().is_ok_and(|k| k.is_dir()) && depth < 5 {
            files(&p, depth + 1, out);
        } else if kind.is_ok_and(|k| k.is_file()) && p.extension().is_some_and(|x| x == "jsonl") && e.file_name() != "journal.jsonl" {
            out.push(p);
        }
    }
}

impl Threads {
    /// Reads what is new in this project's conversations. What was read before is kept in `data`, so only the first
    /// time takes long.
    pub fn read(home: &Path, data: &Path, root: &Path) -> Threads {
        let mut out = Threads::default();
        let mut places: Vec<(PathBuf, String)> = folders(home, root).into_iter().filter_map(|d| Some((d.clone(), d.file_name()?.to_str()?.to_string()))).collect();
        // Codex keeps its sessions by day, and each says in its first line where it was held.
        places.push((home.join(".codex/sessions"), "codex".into()));
        let here = plain(&root.to_string_lossy());
        let near = |cwd: &str| cwd == here || here.starts_with(&format!("{cwd}/")) || cwd.starts_with(&format!("{here}/"));
        for (dir, name) in places {
            let shelf = data.join("threads").join(format!("{name}.json"));
            let mut kept: Shelf = fs::read(&shelf).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(|s: &Shelf| s.version == VERSION).unwrap_or_default();
            let mut list = vec![];
            files(&dir, 0, &mut list);
            if list.is_empty() {
                continue;
            }
            let mut now = BTreeMap::new();
            let mut changed = false;
            for path in list {
                let Some(key) = path.strip_prefix(&dir).ok().and_then(|p| p.to_str()).map(String::from) else { continue };
                let mut t = kept.threads.remove(&key).unwrap_or_default();
                changed |= go_on(&path, &mut t);
                if name != "codex" || t.cwd.as_deref().is_some_and(near) {
                    out.all.insert(path, t.clone());
                }
                now.insert(key, t);
            }
            // Written only when there is something new to say, and whole or not at all.
            if changed && fs::create_dir_all(data.join("threads")).is_ok() {
                let fresh = shelf.with_extension(format!("new-{}", std::process::id()));
                let text = serde_json::to_vec(&Shelf { version: VERSION, threads: now }).unwrap_or_default();
                if fs::write(&fresh, text).is_ok() && fs::rename(&fresh, &shelf).is_err() {
                    let _ = fs::remove_file(&fresh);
                }
            }
        }
        out
    }

    /// The last request before a moment, in the conversations held in exactly this folder.
    pub fn asked_before(&self, root: &Path, time: u64) -> Option<(&Path, usize)> {
        let (own, here) = (folder_name(root), plain(&root.to_string_lossy()));
        self.all
            .iter()
            // A helper's first words are the agent's, so only the conversation itself counts.
            .filter(|(p, t)| t.cwd.as_deref() == Some(&here) || p.parent().and_then(|d| d.file_name()).is_some_and(|n| n.to_str() == Some(&own)))
            .filter_map(|(p, t)| t.turns.iter().rposition(|x| x.time <= time).map(|i| (p.as_path(), i, t.turns[i].time)))
            .max_by_key(|(.., at)| *at)
            .map(|(p, i, _)| (p, i))
    }
}

fn millis(v: &Value) -> u64 {
    v["timestamp"].as_str().and_then(crate::when_ms).unwrap_or(0)
}

/// Reads a conversation from where the last time ended. True when there was something worth keeping.
fn go_on(path: &Path, t: &mut Thread) -> bool {
    let Ok(mut f) = File::open(path) else { return false };
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    if size < t.read {
        *t = Thread::default(); // Another file under the same name.
    }
    if size == t.read || f.seek(SeekFrom::Start(t.read)).is_err() {
        return false;
    }
    let has = |line: &[u8], what: &str| memmem::find(line, what.as_bytes()).is_some();
    let mut from = BufReader::with_capacity(1 << 20, f);
    let mut line = Vec::new();
    loop {
        line.clear();
        match from.read_until(b'\n', &mut line) {
            Ok(n) if n > 0 && line.ends_with(b"\n") => {}
            _ => break, // The end, or a line that is being written right now.
        }
        let at = t.read;
        t.read += line.len() as u64;
        // Most lines are something else, and reading them whole would take minutes. These words rule those out.
        let edit = (has(&line, "\"structuredPatch\"") && has(&line, "\"filePath\"")) || has(&line, "\"FileChange\"") || has(&line, "\"patch_apply_end\"");
        let asked = has(&line, "\"queued_command\"") || (has(&line, "\"type\":\"user\"") && !has(&line, "\"tool_use_id\"")) || has(&line, "\"UserMessage\"") || has(&line, "\"user_message\"");
        let said = (has(&line, "\"type\":\"assistant\"") && has(&line, "\"type\":\"text\"")) || has(&line, "\"AgentMessage\"") || has(&line, "\"agent_message\"");
        let wrote = ["<<", "sed -i", "Set-Content", "Out-File", "tee ", "@'", "@\\\""].iter().any(|w| has(&line, w));
        let ran = wrote && (has(&line, "\"CommandExecution\"") || (has(&line, "\"type\":\"assistant\"") && ["\"name\":\"Bash\"", "\"name\":\"PowerShell\""].iter().any(|n| has(&line, n))));
        let first = t.cwd.is_none() && has(&line, "\"session_meta\"");
        if !(edit || asked || said || ran || first) {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else { continue };
        let turn = t.turns.len().checked_sub(1);
        if first && v["type"] == "session_meta" {
            t.cwd = v["payload"]["cwd"].as_str().map(plain);
        } else if edit && !patches(&v).is_empty() {
            let time = millis(&v);
            t.edits.extend(patches(&v).into_iter().map(|(file, ..)| Edit { at, time, turn, said: t.said, file: plain(&file) }));
        } else if asked && request(&v).is_some() {
            t.turns.push(Turn { at, time: millis(&v) });
            t.said = None;
        } else if said && words(&v).is_some() {
            t.said = Some(at);
        } else if ran && command(&v).is_some() {
            t.commands.push(Edit { at, time: millis(&v), turn, said: t.said, file: String::new() });
        }
    }
    true
}

/// The words of a request, if the line is one: from the person, or from another session that asked for something.
/// Notices that programs wrote are not.
pub fn request(v: &Value) -> Option<String> {
    let p = &v["payload"];
    if p.is_object() {
        let t = match p["item"]["type"].as_str() {
            Some("UserMessage") => p["item"]["content"].as_array()?.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n"),
            None if p["type"] == "user_message" => p["message"].as_str()?.to_string(),
            _ => return None,
        };
        return Some(t.trim().to_string()).filter(|t| !t.is_empty());
    }
    // What a person sends while the agent works is kept in another shape.
    let late = &v["attachment"];
    let sent_late = v["type"] == "attachment" && late["type"] == "queued_command";
    if !(v["type"] == "user" || sent_late) || v["isCompactSummary"] == true {
        return None;
    }
    let (origin, content) = if sent_late { (&late["origin"], &late["prompt"]) } else { (&v["origin"], &v["message"]["content"]) };
    let kind = origin["kind"].as_str();
    let peer = kind == Some("peer");
    if !matches!(kind, None | Some("human" | "peer")) || (v["isMeta"] == true && !peer) {
        return None;
    }
    let text = match content.as_str() {
        Some(t) => t.to_string(),
        None => content.as_array()?.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
    };
    let text = untagged(&text, peer);
    (!text.is_empty() && !text.starts_with("[Request interrupted") && !text.starts_with("[Image: ")).then_some(text)
}

/// Takes out what a program put around the person's words. A command shows as it was typed.
fn untagged(text: &str, peer: bool) -> String {
    let between = |t: &str, tag: &str| -> Option<String> {
        let (_, rest) = t.split_once(&format!("<{tag}>"))?;
        Some(rest.split_once(&format!("</{tag}>"))?.0.trim().to_string())
    };
    if let Some(name) = between(text, "command-name") {
        let args = between(text, "command-args").unwrap_or_default();
        return format!("{name} {args}").trim().to_string();
    }
    let mut left = text.trim();
    while left.starts_with('<') && !peer {
        let Some(name) = left[1..].split(['>', ' ', '\n']).next().filter(|n| n.contains('-') && n.chars().all(|c| c.is_ascii_lowercase() || c == '-')) else { break };
        // Words someone pasted are theirs. All else in such a tag was written by a program.
        if name == "pasted-content" {
            break;
        }
        match left.split_once(&format!("</{name}>")) {
            Some((_, rest)) => left = rest.trim_start(),
            None => return String::new(),
        }
    }
    if let Some((_, rest)) = left.split_once("<cross-session-message").filter(|_| peer) {
        let inside = rest.split_once('>').map_or(rest, |(_, r)| r);
        left = inside.split_once("</cross-session-message>").map_or(inside, |(i, _)| i);
    }
    left.trim().to_string()
}

/// One line of a conversation's file.
pub fn line_at(path: &Path, at: u64) -> Option<Value> {
    let mut f = File::open(path).ok()?;
    f.seek(SeekFrom::Start(at)).ok()?;
    let mut line = vec![];
    BufReader::new(f).read_until(b'\n', &mut line).ok()?;
    serde_json::from_slice(&line).ok()
}

/// A part of a file that an edit changed, with lines around it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Hunk {
    pub old_start: usize,
    pub new_start: usize,
    /// Each with ' ', '-' or '+'.
    pub lines: Vec<(char, String)>,
}

fn lines_of(v: &Value) -> Vec<Hunk> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|h| Hunk {
            old_start: h["oldStart"].as_u64().unwrap_or(1) as usize,
            new_start: h["newStart"].as_u64().unwrap_or(1) as usize,
            lines: h["lines"].as_array().into_iter().flatten().filter_map(Value::as_str).filter_map(marked).collect(),
        })
        .collect()
}

fn marked(l: &str) -> Option<(char, String)> {
    l.chars().next().filter(|c| " -+".contains(*c)).map(|c| (c, l[1..].to_string()))
}

/// The parts of a diff as `git` and Codex write it.
pub(crate) fn unified(text: &str) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = vec![];
    for l in text.lines() {
        if let Some(head) = l.strip_prefix("@@ -") {
            let mut n = head.split(['+', ' ', ',']).filter_map(|w| w.parse::<usize>().ok());
            let old_start = n.next().unwrap_or(1);
            let new_start = head.split_once('+').and_then(|(_, r)| r.split([',', ' ']).next()?.parse().ok()).unwrap_or(1);
            out.push(Hunk { old_start, new_start, lines: vec![] });
        } else if let Some(h) = out.last_mut() {
            // An empty line of the text can have lost its space.
            h.lines.extend(if l.is_empty() { Some((' ', String::new())) } else { marked(l) });
        }
    }
    out
}

/// One edit of one file: its changed parts, or the whole text of a file it wrote anew.
pub type Patch = (String, Vec<Hunk>, Option<String>);

/// Every file that a line of a conversation says was edited.
pub fn patches(v: &Value) -> Vec<Patch> {
    let r = &v["toolUseResult"];
    if let (Some(file), true) = (r["filePath"].as_str(), r["structuredPatch"].is_array()) {
        let hunks = lines_of(&r["structuredPatch"]);
        let whole = hunks.is_empty().then(|| r["content"].as_str().map(String::from)).flatten();
        return vec![(file.to_string(), hunks, whole)];
    }
    // Codex: the newer form first, then the one of older sessions.
    let p = &v["payload"];
    let item = &p["item"];
    let changes = match (p["type"].as_str(), item["type"].as_str()) {
        (Some("item_completed"), Some("FileChange")) if item["status"] != "failed" && item["status"] != "declined" => &item["changes"],
        (Some("patch_apply_end"), _) if p["success"] != false => &p["changes"],
        _ => return vec![],
    };
    changes
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(file, c)| match c["type"].as_str()? {
            "add" => Some((file.clone(), vec![], Some(c["content"].as_str()?.to_string()))),
            "update" => Some((c["move_path"].as_str().unwrap_or(file).to_string(), unified(c["unified_diff"].as_str()?), None)),
            _ => None,
        })
        .collect()
}

/// What one line's edit did to one file, named as [`plain`] writes it.
pub fn patch(v: &Value, file: &str) -> (Vec<Hunk>, Option<String>) {
    patches(v).into_iter().find(|(f, ..)| plain(f) == file).map(|(_, h, w)| (h, w)).unwrap_or_default()
}

/// Which agent held a conversation: the name of its program.
pub fn agent_of(path: &Path) -> &'static str {
    if path.components().any(|c| c.as_os_str() == ".codex") { "codex" } else { "claude" }
}

/// What to call the session to go on with it. Codex has the time of its start before its name.
pub fn session_id(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let id = if agent_of(path) == "codex" { stem.get(stem.len().checked_sub(36)?..)? } else { stem };
    Some(id.to_string())
}

/// The command an agent ran in this line, with its own words for it.
pub fn command(v: &Value) -> Option<(String, String)> {
    let item = &v["payload"]["item"];
    if item["type"] == "CommandExecution" {
        // `bash -lc LINE`: the line is what counts.
        let line = item["command"].as_array()?.last()?.as_str()?;
        return Some(("Ran a command".into(), line.into()));
    }
    if v["type"] != "assistant" {
        return None;
    }
    let p = v["message"]["content"].as_array()?.iter().find(|p| p["type"] == "tool_use" && matches!(p["name"].as_str(), Some("Bash" | "PowerShell")))?;
    Some((p["input"]["description"].as_str().unwrap_or("Ran a command").into(), p["input"]["command"].as_str()?.into()))
}

/// What the agent said in this line, if it said something.
pub fn words(v: &Value) -> Option<String> {
    let p = &v["payload"];
    if p.is_object() {
        let t = match p["item"]["type"].as_str() {
            Some("AgentMessage") => p["item"]["content"].as_array()?.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n"),
            None if p["type"] == "agent_message" => p["message"].as_str()?.to_string(),
            _ => return None,
        };
        return Some(t.trim().to_string()).filter(|t| !t.is_empty());
    }
    let t: Vec<&str> = v["message"]["content"].as_array()?.iter().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()).collect();
    let t = t.join("\n").trim().to_string();
    (!t.is_empty()).then_some(t)
}

/// One thing in a turn, as a person would tell it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Asked(String),
    Said(String),
    /// A command, with what the agent wrote about it.
    Ran { what: String, line: String },
    /// Files it only looked at.
    Looked(usize),
    Edited { file: String, hunks: Vec<Hunk>, whole: Option<String> },
}

/// The most a turn is read: a very long one shows its beginning, and says so.
const MOST: u64 = 48 * 1024 * 1024;

/// All of one turn, in order. True beside it when it was cut.
pub fn turn(path: &Path, t: &Thread, n: usize) -> (Vec<Step>, bool) {
    let mut out: Vec<Step> = vec![];
    let Some(start) = t.turns.get(n) else { return (out, false) };
    let long = t.end(n).saturating_sub(start.at);
    let Ok(mut f) = File::open(path) else { return (out, false) };
    if f.seek(SeekFrom::Start(start.at)).is_err() {
        return (out, false);
    }
    for line in BufReader::new(f.take(long.min(MOST))).split(b'\n').map_while(Result::ok) {
        let known = ["\"type\":\"user\"", "\"type\":\"assistant\"", "\"queued_command\"", "\"event_msg\""];
        if known.iter().all(|w| memmem::find(&line, w.as_bytes()).is_none()) {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else { continue };
        let edits = patches(&v);
        if !edits.is_empty() {
            out.extend(edits.into_iter().map(|(file, hunks, whole)| Step::Edited { file, hunks, whole }));
            continue;
        }
        if v["type"] != "assistant" {
            if let Some(t) = v["toolUseResult"].is_null().then(|| request(&v)).flatten() {
                out.push(Step::Asked(t));
            } else if v["payload"].is_object() {
                if let Some(t) = words(&v) {
                    out.push(Step::Said(t));
                } else if let Some((what, line)) = command(&v) {
                    out.push(Step::Ran { what, line });
                }
            }
            continue;
        }
        for p in v["message"]["content"].as_array().into_iter().flatten() {
            let i = &p["input"];
            match (p["type"].as_str(), p["name"].as_str()) {
                (Some("text"), _) => out.extend(p["text"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(|t| Step::Said(t.into()))),
                (Some("tool_use"), Some("Bash" | "PowerShell")) => out.push(Step::Ran { what: i["description"].as_str().unwrap_or("Ran a command").into(), line: i["command"].as_str().unwrap_or_default().into() }),
                (Some("tool_use"), Some("Read" | "Grep" | "Glob" | "LS")) => match out.last_mut() {
                    Some(Step::Looked(n)) => *n += 1,
                    _ => out.push(Step::Looked(1)),
                },
                (Some("tool_use"), Some("Task" | "Agent")) => out.push(Step::Ran { what: format!("Asked a helper: {}", i["description"].as_str().unwrap_or("no name")), line: String::new() }),
                _ => {}
            }
        }
    }
    (out, long > MOST)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// A conversation as Claude Code writes it, one line for each step.
    pub fn talk(lines: &[Value]) -> String {
        lines.iter().map(|l| format!("{l}\n")).collect()
    }

    pub fn asked(text: &str, time: &str) -> Value {
        json!({"type": "user", "timestamp": time, "origin": {"kind": "human"}, "message": {"role": "user", "content": text}})
    }

    pub fn said(text: &str) -> Value {
        json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}})
    }

    pub fn edited(file: &Path, time: &str, old_start: usize, new_start: usize, lines: &[&str]) -> Value {
        json!({"type": "user", "timestamp": time, "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t"}]}, "toolUseResult": {"filePath": file, "originalFile": null, "structuredPatch": [{"oldStart": old_start, "oldLines": 0, "newStart": new_start, "newLines": 0, "lines": lines}]}})
    }

    pub fn wrote(file: &Path, time: &str, text: &str) -> Value {
        json!({"type": "user", "timestamp": time, "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t"}]}, "toolUseResult": {"type": "create", "filePath": file, "content": text, "structuredPatch": []}})
    }

    #[test]
    fn programs_words_are_no_requests() {
        let q = |v: Value| request(&v);
        assert_eq!(q(asked("Fix it", "")).as_deref(), Some("Fix it"));
        assert_eq!(q(asked("<system-reminder>\nx\n</system-reminder>\nNow go", "")).as_deref(), Some("Now go"));
        assert_eq!(q(asked("<system-reminder>\nx\n</system-reminder>", "")), None);
        assert_eq!(q(asked("<command-message>loop</command-message>\n<command-name>/loop</command-name>\n<command-args>5m</command-args>", "")).as_deref(), Some("/loop 5m"));
        assert_eq!(q(asked("<div> is what I want", "")).as_deref(), Some("<div> is what I want"));
        assert_eq!(q(json!({"type": "user", "origin": {"kind": "task-notification"}, "message": {"content": "done"}})), None);
        let late = |kind: &str| json!({"type": "attachment", "attachment": {"type": "queued_command", "origin": {"kind": kind}, "prompt": [{"type": "text", "text": "Also this"}]}});
        assert_eq!((q(late("human")).as_deref(), q(late("task-notification"))), (Some("Also this"), None));
        assert_eq!(q(json!({"type": "user", "isCompactSummary": true, "message": {"content": "so far"}})), None);
        let peer = json!({"type": "user", "isMeta": true, "origin": {"kind": "peer"}, "message": {"content": "Another session sent:\n<cross-session-message from=\"x\">\nAdd tests\n</cross-session-message>\nnote"}});
        assert_eq!(q(peer).as_deref(), Some("Add tests"));
    }

    #[test]
    fn codex_says_the_same_things_in_its_own_words() {
        let item = |i: Value| json!({"timestamp": "2026-12-13T10:00:00.000Z", "type": "event_msg", "payload": {"type": "item_completed", "item": i}});
        assert_eq!(request(&item(json!({"type": "UserMessage", "content": [{"type": "text", "text": "Fix it"}]}))).as_deref(), Some("Fix it"));
        assert_eq!(words(&item(json!({"type": "AgentMessage", "content": [{"type": "Text", "text": "Done."}]}))).as_deref(), Some("Done."));
        assert_eq!(command(&item(json!({"type": "CommandExecution", "command": ["bash", "-lc", "cat > a.c <<E"]}))).unwrap().1, "cat > a.c <<E");
        let change = json!({"/w/a.c": {"type": "update", "unified_diff": "@@ -3,2 +4,3 @@ main\n a\n-b\n+c\n+d\n", "move_path": null}, "/w/b.c": {"type": "add", "content": "x\n"}, "/w/c.c": {"type": "delete", "content": "y"}});
        let p = patches(&item(json!({"type": "FileChange", "changes": change, "status": "completed"})));
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].1[0].old_start, p[0].1[0].new_start, p[0].1[0].lines.len(), p[1].2.as_deref()), (3, 4, 4, Some("x\n")));
        assert!(patches(&item(json!({"type": "FileChange", "changes": change, "status": "declined"}))).is_empty(), "the person said no");
        let old = json!({"type": "event_msg", "payload": {"type": "patch_apply_end", "success": true, "changes": change}});
        assert_eq!(patches(&old).len(), 2);
        let f = Path::new("/home/me/.codex/sessions/2026/11/23/rollout-2026-11-23T10-38-14-01a209b3-976a-7123-b12f-d85643b887ae.jsonl");
        assert_eq!((agent_of(f), session_id(f).as_deref()), ("codex", Some("01a209b3-976a-7123-b12f-d85643b887ae")));
    }

    #[test]
    fn a_path_has_one_form_on_windows_and_in_wsl() {
        assert_eq!(plain("C:\\Work\\A.c"), "c:/work/a.c");
        assert_eq!(plain("/mnt/c/Work/A.c"), "c:/work/a.c");
        assert_eq!(plain("\\\\?\\C:\\Work\\A.c"), "c:/work/a.c");
        assert_eq!(plain("/home/Me/A.c"), "/home/Me/A.c");
    }

    #[test]
    fn a_conversation_is_read_on_from_where_it_was() {
        let home = std::env::temp_dir().join(format!("kernel-threads-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let root = home.join("work/app");
        let dir = home.join(".claude/projects").join(folder_name(&root));
        fs::create_dir_all(dir.join("a/subagents")).unwrap();
        let (file, data) = (root.join("a.c"), home.join("data"));
        let first = talk(&[asked("Make it", "2026-12-13T10:00:00.000Z"), said("I write it."), wrote(&file, "2026-12-13T10:00:05.000Z", "int a;\n")]);
        // The last line is not finished yet: it must be read the next time.
        fs::write(dir.join("a.jsonl"), format!("{first}{{\"type\":\"us")).unwrap();
        fs::write(dir.join("a/subagents/h.jsonl"), talk(&[asked("Help", "2026-12-13T10:01:00.000Z")])).unwrap();
        let t = Threads::read(&home, &data, &root);
        assert_eq!(t.all.len(), 2);
        let a = &t.all[&dir.join("a.jsonl")];
        assert_eq!((a.turns.len(), a.edits.len()), (1, 1));
        assert_eq!((a.edits[0].turn, a.edits[0].said.is_some()), (Some(0), true));
        fs::write(dir.join("a.jsonl"), format!("{first}{}", talk(&[asked("And now?", "2026-12-13T11:00:00.000Z"), said("Done.")]))).unwrap();
        let t = Threads::read(&home, &data, &root);
        let a = &t.all[&dir.join("a.jsonl")];
        assert_eq!((a.turns.len(), a.edits.len()), (2, 1));
        assert_eq!(turn(&dir.join("a.jsonl"), a, 1), (vec![Step::Asked("And now?".into()), Step::Said("Done.".into())], false));
        let at = crate::when_ms("2026-12-13T10:30:00Z").unwrap();
        assert_eq!(t.asked_before(&root, at).map(|(_, i)| i), Some(0), "a helper's request is not the person's");
        // What is kept holds no words of the conversation.
        let kept = fs::read_dir(data.join("threads")).unwrap().flatten().map(|e| fs::read_to_string(e.path()).unwrap()).collect::<String>();
        assert!(!kept.contains("Make it") && !kept.contains("I write it") && kept.contains("a.c"));
        // A folder inside and one above count too, one beside does not.
        assert_eq!(Threads::read(&home, &data, &root.join("src")).all.len(), 2);
        assert_eq!(Threads::read(&home, &data, &home.join("work")).all.len(), 2);
        assert_eq!(Threads::read(&home, &data, &home.join("work/other")).all.len(), 0);
        fs::remove_dir_all(home).unwrap();
    }
}

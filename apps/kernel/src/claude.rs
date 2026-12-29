//! Claude Code's earlier sessions in a project, read from its own files in the person's home folder, so one
//! can be taken up again. Only read, only shown here, never sent anywhere.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::threads::folder_name;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Past {
    pub id: String,
    /// What the person asked first, or the title Claude Code gave it.
    pub title: String,
    /// Milliseconds since 1970 of the last line.
    pub last: u64,
    pub size: u64,
    pub path: PathBuf,
}

/// The newest sessions of this project. Reading stops early in each file, since they can be very long.
pub fn sessions(home: &Path, root: &Path, limit: usize) -> Vec<Past> {
    let dir = home.join(".claude").join("projects").join(folder_name(root));
    let mut files: Vec<(SystemTime, PathBuf, u64)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, e.path(), m.len()))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files
        .into_iter()
        .filter_map(|(t, p, size)| {
            let id = p.file_stem()?.to_str().filter(|i| i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))?.to_string();
            Some(Past { title: title(&p)?, id, last: t.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64, size, path: p.clone() })
        })
        .take(limit)
        .collect()
}

/// What a conversation is called: the title it got, or what was asked first.
pub fn title(path: &Path) -> Option<String> {
    let mut first = None;
    for line in BufReader::new(File::open(path).ok()?.take(2 * 1024 * 1024)).lines().take(400) {
        let Ok(v) = serde_json::from_str::<Value>(&line.ok()?) else { continue };
        if let Some(t) = ["customTitle", "aiTitle", "summary"].iter().find_map(|k| v[*k].as_str()) {
            return Some(clean(t));
        }
        if first.is_none() && v["type"] == "user" && v["isMeta"].as_bool() != Some(true) {
            let c = &v["message"]["content"];
            let t = c.as_str().or_else(|| c.as_array()?.iter().find_map(|p| p["text"].as_str()));
            // Lines that begin with a tag were written by a program, not by the person.
            first = t.filter(|t| !t.trim_start().starts_with('<')).map(clean).filter(|t| !t.is_empty());
        }
    }
    first
}

fn clean(t: &str) -> String {
    let one: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 120 { one.chars().take(117).collect::<String>() + "..." } else { one }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_sessions_are_named_by_what_was_asked() {
        let home = std::env::temp_dir().join(format!("kernel-claude-{}", std::process::id()));
        let root = Path::new("/home/me/my prj_asgn");
        assert_eq!(folder_name(root), "-home-me-my-prj-asgn");
        let dir = home.join(".claude/projects").join(folder_name(root));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a1.jsonl"), "{\"type\":\"user\",\"isMeta\":true,\"message\":{\"content\":\"no\"}}\nnot json\n{\"type\":\"user\",\"message\":{\"content\":\"<command>x</command>\"}}\n{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"Fix the   leak\\nin table.c\"}]}}\n").unwrap();
        fs::write(dir.join("b2.jsonl"), "{\"type\":\"user\",\"message\":{\"content\":\"hello\"}}\n{\"type\":\"ai-title\",\"aiTitle\":\"Hash table tests\"}\n").unwrap();
        fs::write(dir.join("empty.jsonl"), "").unwrap();
        let mut t: Vec<String> = sessions(&home, root, 10).into_iter().map(|s| s.title).collect();
        t.sort();
        assert_eq!(t, ["Fix the leak in table.c", "Hash table tests"]);
        assert!(sessions(&home, Path::new("/none"), 10).is_empty());
        fs::remove_dir_all(home).unwrap();
    }
}

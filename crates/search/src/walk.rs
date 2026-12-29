//! Which files belong to the project. The file list and the text search must agree on this.

use std::path::Path;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::{DirEntry, WalkBuilder};

/// A list of patterns as in .gitignore: `*.rs`, `src/`, `/top.txt`, `a/**/b`, `*.{c,h}`, `!keep.rs`.
pub(crate) struct Patterns(Gitignore);

impl Patterns {
    /// Skips what it cannot read and says so in `problems`.
    pub fn new(patterns: &[String], problems: &mut Vec<String>) -> Patterns {
        let mut builder = GitignoreBuilder::new("");
        for pattern in patterns.iter().map(|p| p.trim()) {
            let mut line = pattern.strip_prefix("./").unwrap_or(pattern).to_string();
            if cfg!(windows) {
                line = line.replace('\\', "/");
            }
            if line.starts_with('#') {
                line.insert(0, '\\');
            }
            if let Err(e) = builder.add_line(None, &line) {
                problems.push(format!("cannot read the pattern {pattern:?}: {e}"));
            }
        }
        Patterns(builder.build().unwrap_or_else(|e| {
            problems.push(format!("cannot use the patterns: {e}"));
            Gitignore::empty()
        }))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// True for the path itself and for anything in a folder that matches.
    pub fn has(&self, path: &str, is_dir: bool) -> bool {
        !path.is_empty() && self.0.matched_path_or_any_parents(path, is_dir).is_ignore()
    }
}

/// The path inside `root`, with forward slashes. None when the name is not valid text.
pub(crate) fn relative(root: &Path, path: &Path) -> Option<String> {
    let inner = path.strip_prefix(root).ok()?.to_str()?;
    Some(if cfg!(windows) { inner.replace('\\', "/") } else { inner.to_string() })
}

/// A .gitignore above the folder counts, as git has it, but not when it hides the folder itself.
/// People who keep their home folder in git ignore everything in it, and would see no files at all.
fn use_parents(root: &Path) -> bool {
    let Ok(root) = root.canonicalize() else { return false };
    if !root.ancestors().any(|dir| dir.join(".git").exists()) {
        return false;
    }
    for dir in root.ancestors() {
        if dir != root && Gitignore::new(dir.join(".gitignore")).0.matched_path_or_any_parents(&root, true).is_ignore() {
            return false;
        }
        if dir.join(".git").exists() {
            break;
        }
    }
    true
}

/// Gives every file to `on_file` in a fixed order until it returns false. `enter` can keep the walk
/// out of a file or folder. Links are not followed, so a loop of links cannot trap it.
pub(crate) fn walk(
    root: &Path,
    excludes: Patterns,
    enter: impl Fn(&str, bool) -> bool + Send + Sync + 'static,
    problems: &mut Vec<String>,
    mut on_file: impl FnMut(String, DirEntry) -> bool,
) {
    let base = root.to_path_buf();
    let walk = WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .parents(use_parents(root))
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(move |entry| {
            if entry.depth() == 0 {
                return true;
            }
            // In a worktree .git is a file. Neither form is the person's own work.
            if entry.file_name() == ".git" {
                return false;
            }
            let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
            // A name that is not text passes here, so that the loop below can report it.
            relative(&base, entry.path()).is_none_or(|path| enter(&path, is_dir) && !excludes.has(&path, is_dir))
        })
        .build();
    for entry in walk {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                problems.push(e.to_string());
                continue;
            }
        };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        match relative(root, entry.path()) {
            Some(path) => {
                if !on_file(path, entry) {
                    return;
                }
            }
            None => problems.push(format!("left out {}: its name is not valid text", entry.path().display())),
        }
    }
}

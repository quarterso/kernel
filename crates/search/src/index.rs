//! The list of files in a project, kept up to date one change at a time.

use std::path::{Component, Path, PathBuf};

use crate::fuzzy;
use crate::walk::{Patterns, relative, walk};

/// Enough for a very large project. A home folder opened by mistake stops here.
pub const MAX_FILES: usize = 200_000;

pub struct FileIndex {
    root: PathBuf,
    excludes: Vec<String>,
    /// Sorted.
    files: Vec<String>,
    cap: usize,
    capped: bool,
    problems: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHit {
    pub path: String,
    /// Where the matched characters begin in `path`, in bytes, in order.
    pub positions: Vec<usize>,
    /// Higher is better. Only good for comparing hits of one query.
    pub score: i32,
    /// From a query such as `main.rs:12:4`.
    pub line: Option<u32>,
    pub col: Option<u32>,
}

impl FileIndex {
    /// Reads the folder. Files that git ignores are left out, hidden files are kept, and `.git` is
    /// not. `extra_excludes` are more patterns in the same form as .gitignore.
    pub fn scan(root: impl AsRef<Path>, extra_excludes: &[String]) -> FileIndex {
        FileIndex::scan_up_to(root, extra_excludes, MAX_FILES)
    }

    /// The same with a cap of your own.
    pub fn scan_up_to(root: impl AsRef<Path>, extra_excludes: &[String], cap: usize) -> FileIndex {
        let mut index = FileIndex {
            root: root.as_ref().to_path_buf(),
            excludes: extra_excludes.to_vec(),
            files: vec![],
            cap,
            capped: false,
            problems: vec![],
        };
        index.files = index.find(|_, _| true, cap);
        index.files.sort_unstable();
        index
    }

    fn find(&mut self, enter: impl Fn(&str, bool) -> bool + Send + Sync + 'static, room: usize) -> Vec<String> {
        let mut files = Vec::new();
        self.problems.clear();
        let excludes = Patterns::new(&self.excludes, &mut self.problems);
        let capped = &mut self.capped;
        walk(&self.root, excludes, enter, &mut self.problems, |path, _| {
            *capped |= files.len() >= room;
            if files.len() < room {
                files.push(path);
            }
            !*capped
        });
        files
    }

    /// Paths from the root, sorted, always with forward slashes.
    pub fn files(&self) -> &[String] {
        &self.files
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// True when there were more files than the cap, so the list is not complete.
    pub fn is_capped(&self) -> bool {
        self.capped
    }

    /// What the last scan or update could not read, in words.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// Call this when something at `path` was made, changed its name, or went away. The path is
    /// absolute or from the root, and may be a folder. Returns true when the list changed. After a
    /// change to a .gitignore, scan again: that can touch any file below it.
    pub fn update(&mut self, path: impl AsRef<Path>) -> bool {
        let Some(changed) = self.inside(path.as_ref()) else { return false };
        let below = format!("{changed}/");
        let old_len = self.files.len();
        let mut old: Vec<String> = Vec::new();
        self.files.retain(|f| {
            let gone = *f == changed || f.starts_with(&below);
            if gone {
                old.push(f.clone());
            }
            !gone
        });
        // Walk down to the changed place only. This way the rules of every .gitignore on the way
        // count, just as in a full scan.
        let target = changed.clone();
        let enter = move |p: &str, is_dir: bool| {
            p == target || p.starts_with(&below) || is_dir && target.strip_prefix(p).is_some_and(|r| r.starts_with('/'))
        };
        let room = self.cap.saturating_sub(self.files.len());
        let mut new = self.find(enter, room);
        new.sort_unstable();
        let same = old == new && old_len == self.files.len() + new.len();
        let at = self.files.partition_point(|f| *f < changed);
        self.files.splice(at..at, new);
        // `a/b` and `a/b.c` sort around `a/b/d`, so a folder may not fit in one place.
        if !self.files.is_sorted() {
            self.files.sort_unstable();
        }
        !same
    }

    /// The path from the root, without going through the disk: the file may be gone already.
    fn inside(&self, path: &Path) -> Option<String> {
        let inner = if path.is_absolute() {
            // File watchers report the real path, also when the project was opened through a link.
            let real = || relative(&self.root.canonicalize().ok()?, path);
            relative(&self.root, path).or_else(real)?
        } else {
            relative(Path::new(""), path)?
        };
        let inner = inner.trim_start_matches("./").trim_end_matches('/');
        let plain = Path::new(inner).components().all(|c| matches!(c, Component::Normal(_)));
        (plain && !inner.is_empty()).then(|| inner.to_string())
    }

    /// The best files for what the person typed, best first. Letters may have gaps between them.
    /// Words may come in any order. `main.rs:12:4` looks for `main.rs` and gives the place back.
    /// With nothing typed it gives the first files.
    pub fn rank(&self, query: &str, limit: usize) -> Vec<FileHit> {
        let (name, line, col) = fuzzy::split_place(query);
        let words = fuzzy::words(name);
        let mut scorer = fuzzy::Scorer::default();
        let mut hits: Vec<(i32, &String)> =
            self.files.iter().filter_map(|path| Some((scorer.score(path, &words)?, path))).collect();
        // Best score, then the shorter path, then the alphabet, so that the order never jumps.
        let order = |a: &(i32, &String), b: &(i32, &String)| {
            b.0.cmp(&a.0).then(a.1.len().cmp(&b.1.len())).then(a.1.cmp(b.1))
        };
        if words.is_empty() {
            hits.truncate(limit);
        } else if limit < hits.len() {
            hits.select_nth_unstable_by(limit, order);
            hits.truncate(limit);
        }
        if !words.is_empty() {
            hits.sort_unstable_by(order);
        }
        let hit = |(score, path): (i32, &String)| {
            let positions = scorer.positions(path, &words);
            FileHit { path: path.clone(), positions, score, line, col }
        };
        hits.into_iter().map(hit).collect()
    }
}

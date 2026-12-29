//! Walking a tree for the field commands that read many files (`complexity`, `secrets`, `lib-versions`).
//!
//! A folder is read down to 64 levels. Links are not followed (a link that is named on the command line is followed once) and are
//! counted, so a command can say what it did not read. A folder that cannot be read is a problem, never skipped quietly.

use std::path::{Path, PathBuf};

pub struct Walk {
    pub files: Vec<PathBuf>,
    pub problems: Vec<String>,
    pub links: Vec<String>,
    pub skipped: Vec<String>,
}

/// Every file under `roots` (a file stands for itself). A folder whose name is in `skip` is left out and listed.
/// With `ext`, only files with one of those extensions (lower case, no dot) are taken from folders; a file named by the person is always taken.
pub fn walk(roots: &[String], skip: &[&str], ext: Option<&[&str]>) -> Result<Walk, String> {
    let mut w = Walk { files: vec![], problems: vec![], links: vec![], skipped: vec![] };
    for r in roots {
        let p = Path::new(r);
        let meta = std::fs::metadata(p).map_err(|e| format!("{r} cannot be read: {e}"))?;
        if meta.is_dir() {
            visit(p, skip, ext, &mut w, 0);
        } else if meta.is_file() {
            w.files.push(p.to_path_buf());
        } else {
            return Err(format!("{r} is not a file or a folder"));
        }
    }
    w.files.sort();
    w.files.dedup();
    Ok(w)
}

fn visit(dir: &Path, skip: &[&str], ext: Option<&[&str]>, w: &mut Walk, depth: usize) {
    if depth > 64 {
        w.problems.push(format!("{}: folders nested deeper than 64 levels are not read", dir.display()));
        return;
    }
    let rd = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) => {
            w.problems.push(format!("{} cannot be read: {e}", dir.display()));
            return;
        }
    };
    let mut entries: Vec<PathBuf> = vec![];
    for e in rd {
        match e {
            Ok(e) => entries.push(e.path()),
            Err(e) => w.problems.push(format!("{}: {e}", dir.display())),
        }
    }
    entries.sort();
    for p in entries {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let meta = match std::fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(e) => {
                w.problems.push(format!("{} cannot be read: {e}", p.display()));
                continue;
            }
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            w.links.push(p.display().to_string());
        } else if ft.is_dir() {
            if skip.contains(&name.as_str()) {
                w.skipped.push(p.display().to_string());
            } else {
                visit(&p, skip, ext, w, depth + 1);
            }
        } else if ft.is_file() {
            if let Some(exts) = ext {
                let e = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
                if !exts.contains(&e.as_str()) {
                    continue;
                }
            }
            w.files.push(p);
        }
    }
}

/// A path as the person typed the root, with the leading `./` taken off, for comparing with a path in a report or an allow file.
pub fn norm(p: &str) -> String {
    let mut s = p.replace('\\', "/");
    while let Some(r) = s.strip_prefix("./") {
        s = r.to_string();
    }
    s
}

/// The two paths are the same file as the person would say it: equal, or one ends with the other at a `/`.
pub fn same_path(a: &str, b: &str) -> bool {
    let (a, b) = (norm(a), norm(b));
    if a == b {
        return true;
    }
    let (long, short) = if a.len() >= b.len() { (&a, &b) } else { (&b, &a) };
    !short.is_empty() && long.ends_with(short.as_str()) && long.as_bytes()[long.len() - short.len() - 1] == b'/'
}

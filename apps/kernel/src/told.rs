//! Changed files that another Quarter app knows better than a list of lines does. Both versions are read here, and
//! that app's own engine, which is built in, says what changed.

use std::path::{Path, PathBuf};

use quarter_explain::{LARGEST, Told, explain};
use quarter_link::{Kind, kind_of};

/// Where the older version is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Since {
    Commit,
    /// The git ref of a checkpoint.
    Checkpoint(String),
    /// A commit by its whole name, as Git gave it for a release or a day.
    Version(String),
    /// An older copy of the project, in a folder of its own. No Git is needed for it.
    Folder(PathBuf),
}

/// What stands in a commit in place of a file that Git LFS keeps elsewhere.
const LFS: &[u8] = b"version https://git-lfs.github.com/spec/";

pub(crate) fn is_elsewhere(bytes: &[u8]) -> bool {
    bytes.starts_with(LFS)
}

impl Since {
    /// From a checkpoint's name, as the command line writes it: SESSION/N.
    pub fn named(name: &str) -> Option<Since> {
        let ok = name.split('/').count() == 2 && name.split('/').all(|p| !p.is_empty() && !p.starts_with('.') && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)));
        ok.then(|| Since::Checkpoint(format!("refs/quarter/undo/{name}")))
    }

    pub fn rev(&self) -> &str {
        match self {
            Since::Commit => "HEAD",
            Since::Checkpoint(r) | Since::Version(r) => r,
            Since::Folder(_) => "",
        }
    }
}

/// A file of the project as it was. `None` when it was not there.
fn as_it_was(root: &Path, at: &Since, path: &str) -> Option<Vec<u8>> {
    if let Since::Folder(f) = at {
        let full = inside(f, path)?;
        return (full.metadata().ok()?.len() <= LARGEST as u64).then(|| std::fs::read(full).ok()).flatten();
    }
    let spec = format!("{}:{path}", at.rev());
    let git = |what: &str| quarter_engine::git::reads(root).bytes(&["cat-file", what, &spec]).ok();
    let size: usize = String::from_utf8(git("-s")?).ok()?.trim().parse().ok()?;
    if size > LARGEST { None } else { git("blob") }
}

/// The file inside the project, never one that a link or `..` leads out of it.
pub(crate) fn inside(root: &Path, path: &str) -> Option<PathBuf> {
    let full = crate::place::real(root.join(path)).ok()?;
    full.starts_with(crate::place::real(root).ok()?).then_some(full)
}

/// Both versions of a text file, for a table whose rows the engine does not show. `None` for one that is not plain
/// text, is over 2 MB, or was not there before.
pub fn both(root: &Path, path: &str, from: &Since, to: Option<&Since>) -> Option<(String, String)> {
    let after = match to {
        Some(t) => as_it_was(root, t, path)?,
        None => std::fs::read(inside(root, path)?).ok()?,
    };
    let before = as_it_was(root, from, path)?;
    if before.len().max(after.len()) > 2 * 1024 * 1024 {
        return None;
    }
    Some((String::from_utf8(before).ok()?, String::from_utf8(after).ok()?))
}

/// Both versions of a file, whatever is in it. The older one is `None` when it was not there.
pub fn versions(root: &Path, path: &str, from: &Since, to: Option<&Since>) -> Option<(Option<Vec<u8>>, Vec<u8>)> {
    let after = match to {
        Some(t) => as_it_was(root, t, path)?,
        None => std::fs::read(inside(root, path)?).ok()?,
    };
    Some((as_it_was(root, from, path), after))
}

/// A file as it was at a moment, or as it is now. `None` when it was not there, or is too large.
pub(crate) fn one(root: &Path, path: &str, at: Option<&Since>) -> Option<Vec<u8>> {
    match at {
        Some(at) => as_it_was(root, at, path),
        None => as_it_was(root, &Since::Folder(root.into()), path),
    }
}

/// What another Quarter app calls this file, if one knows it.
pub fn known(path: &Path) -> Option<Kind> {
    use std::io::Read;
    let mut head = vec![];
    let _ = std::fs::File::open(path).map(|f| f.take(8192).read_to_end(&mut head));
    kind_of(path, &head)
}

/// What changed in a file since then, in the words of the app that knows it. `to` is a later checkpoint; without
/// one it is the file as it is now.
pub fn told(root: &Path, path: &str, from: &Since, to: Option<&Since>) -> Option<Told> {
    // The name alone rules out most files, so nothing is read for them.
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    if !["csv", "tsv", "json", "step", "stp", "p21", "stl", "3mf", "obj", "part", "plane", "ork", "ulg", "kicad_sch", "kicad_pcb"].contains(&ext.as_str()) {
        return None;
    }
    let after = match to {
        Some(t) => as_it_was(root, t, path)?,
        None => {
            let full = inside(root, path)?;
            if full.metadata().ok()?.len() > LARGEST as u64 {
                return None;
            }
            std::fs::read(full).ok()?
        }
    };
    let before = as_it_was(root, from, path)?;
    if before != after && (is_elsewhere(&before) || is_elsewhere(&after)) {
        let kind = kind_of(Path::new(path), b"")?;
        return Some(Told { by: kind.app().name().into(), file: kind.name().into(), headline: String::new(), lines: vec![], more: 0, not_checked: vec![], refused: Some("the content is in Git LFS, and the history here has only a pointer".into()) });
    }
    explain(Path::new(path), &before, &after)
}

#[cfg(test)]
mod tests {

    /// Test plan C4: `inside` guards every disk read of explain and the review.
    #[test]
    #[cfg(unix)]
    fn inside_never_leads_out() {
        let d = std::env::temp_dir().join(format!("kernel-told-inside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("root/a")).unwrap();
        std::fs::write(d.join("root/b"), "in").unwrap();
        std::fs::write(d.join("x"), "out").unwrap();
        std::os::unix::fs::symlink(d.join("x"), d.join("root/link")).unwrap();
        let root = d.join("root");
        assert_eq!(super::inside(&root, "../x"), None);
        assert_eq!(super::inside(&root, "link"), None);
        assert_eq!(super::inside(&root, "a/../b"), Some(crate::place::real(root.join("b")).unwrap()));
        std::fs::remove_dir_all(d).unwrap();
    }
    use super::*;

    fn git(root: &Path, args: &[&str]) {
        let out = std::process::Command::new("git").current_dir(root).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false"]).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }


}

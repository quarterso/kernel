//! The files of one version of a project: the folder as it is now, another folder, or a commit. A commit is read out of
//! Git's own storage into memory. Nothing is checked out, and no copy of the project is written anywhere.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use quarter_engine::git::reads;
use quarter_search::FileIndex;

use crate::told::{Since, inside};

/// A text as a person sees it, whatever wrote it: UTF-8, UTF-16 with its mark, or an older spelling, of which the plain
/// letters and digits are right. Names of parts have no others.
pub(crate) fn words(b: &[u8]) -> String {
    let wide = |of: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b[2..].chunks_exact(2).map(|c| of([c[0], c[1]])).collect::<Vec<_>>());
    match b {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => String::from_utf8_lossy(b).into_owned(),
    }
}

/// How many files are looked at.
pub const MOST: usize = 20_000;
/// How much is asked of Git at once.
const LOT: u64 = 32 << 20;

/// How much of two files is held side by side.
const PIECE: usize = 1 << 20;

/// Reads until the piece is full or the file ends. One read may give less than there is.
fn fill(f: &mut std::fs::File, b: &mut [u8]) -> Option<usize> {
    use std::io::Read;
    let mut n = 0;
    while n < b.len() {
        match f.read(&mut b[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    Some(n)
}

enum At {
    Folder(PathBuf),
    /// The name and the size of what each path holds.
    Git(PathBuf, HashMap<String, (String, u64)>),
}

pub struct Files {
    at: At,
    names: Vec<String>,
    capped: bool,
}

impl Files {
    /// The files of a folder, as a list that was made before has them.
    pub fn listed(root: &Path, index: &FileIndex) -> Files {
        Files { at: At::Folder(root.into()), names: index.files().to_vec(), capped: index.is_capped() }
    }

    /// These files of a folder, whatever the project says of them.
    pub(crate) fn plain(root: &Path, mut names: Vec<String>) -> Files {
        names.sort_unstable();
        Files { at: At::Folder(root.into()), names, capped: false }
    }

    /// Whether a file has the same content here and there. `None` when one of the two cannot be read, or when the time is
    /// over: then nobody knows. It is read in pieces, since the image of a disk is larger than the memory.
    pub(crate) fn same(&self, other: &Files, path: &str, until: Instant) -> Option<bool> {
        if self.size(path)? != other.size(path)? {
            return Some(false);
        }
        let (At::Folder(a), At::Folder(b)) = (&self.at, &other.at) else {
            let most = quarter_explain::LARGEST as u64;
            return Some(self.read(path, most)? == other.read(path, most)?);
        };
        let open = |root: &Path| std::fs::File::open(inside(root, path)?).ok();
        let (mut a, mut b) = (open(a)?, open(b)?);
        let (mut p, mut q) = (vec![0; PIECE], vec![0; PIECE]);
        loop {
            if Instant::now() > until {
                return None;
            }
            let (n, m) = (fill(&mut a, &mut p)?, fill(&mut b, &mut q)?);
            if p[..n] != q[..m] {
                return Some(false);
            }
            if n < PIECE {
                return Some(true);
            }
        }
    }

    /// `None` is the folder as it is now.
    pub fn of(root: &Path, at: Option<&Since>) -> Result<Files, String> {
        let at = match at {
            None => return Ok(Files::listed(root, &FileIndex::scan_up_to(root, &[], MOST))),
            Some(Since::Folder(f)) => return Ok(Files::listed(f, &FileIndex::scan_up_to(f, &[], MOST))),
            Some(at) => at,
        };
        let text = reads(root).text(&["ls-tree", "-r", "-l", "-z", "--full-tree", at.rev()])?;
        let (mut names, mut blobs) = (vec![], HashMap::new());
        for one in text.split('\0') {
            let Some((head, path)) = one.split_once('\t') else { continue };
            match head.split_whitespace().collect::<Vec<_>>()[..] {
                // A link holds only the name of another file.
                ["120000", ..] => {}
                [_, "blob", id, size] => {
                    names.push(path.to_string());
                    blobs.insert(path.to_string(), (id.to_string(), size.parse().unwrap_or(u64::MAX)));
                }
                _ => {}
            }
        }
        names.sort_unstable();
        let capped = names.len() > MOST;
        names.truncate(MOST);
        Ok(Files { at: At::Git(root.into(), blobs), names, capped })
    }

    pub fn none() -> Files {
        Files { at: At::Git(PathBuf::new(), HashMap::new()), names: vec![], capped: false }
    }

    /// Sorted, with forward slashes.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn is_capped(&self) -> bool {
        self.capped
    }

    pub fn has(&self, path: &str) -> bool {
        self.names.binary_search_by(|n| n.as_str().cmp(path)).is_ok()
    }

    pub fn size(&self, path: &str) -> Option<u64> {
        match &self.at {
            At::Folder(root) => Some(inside(root, path)?.metadata().ok()?.len()),
            At::Git(_, blobs) => Some(blobs.get(path)?.1),
        }
    }

    /// When a file was last written. A commit does not say.
    pub fn written(&self, path: &str) -> Option<std::time::SystemTime> {
        match &self.at {
            At::Folder(root) => root.join(path).metadata().ok()?.modified().ok(),
            At::Git(..) => None,
        }
    }

    /// A file of up to `most` bytes.
    pub fn read(&self, path: &str, most: u64) -> Option<Vec<u8>> {
        if self.size(path)? > most {
            return None;
        }
        match &self.at {
            At::Folder(root) => std::fs::read(inside(root, path)?).ok(),
            At::Git(root, blobs) => reads(root).bytes(&["cat-file", "blob", &blobs.get(path)?.0]).ok(),
        }
    }

    /// How a file begins.
    pub fn head(&self, path: &str) -> Vec<u8> {
        use std::io::Read;
        let mut b = vec![];
        match &self.at {
            At::Folder(root) => _ = inside(root, path).and_then(|p| std::fs::File::open(p).ok()).map(|f| f.take(8192).read_to_end(&mut b)),
            At::Git(..) => b = self.read(path, quarter_explain::LARGEST as u64).unwrap_or_default(),
        }
        b.truncate(8192);
        b
    }

    pub fn text(&self, path: &str, most: u64) -> Option<String> {
        String::from_utf8(self.read(path, most)?).ok()
    }

    /// Every file that is wanted and not over `most` bytes, in the order of their names. Gives those that were wanted and
    /// are too large or could not be read.
    pub fn each(&self, want: impl Fn(&str) -> bool, most: u64, mut f: impl FnMut(&str, Vec<u8>)) -> Vec<String> {
        let mut left = vec![];
        let wanted = self.names.iter().filter(|n| want(n));
        let (root, blobs) = match &self.at {
            At::Folder(_) => {
                wanted.for_each(|n| match self.read(n, most) { Some(b) => f(n, b), None => left.push(n.clone()) });
                return left;
            }
            At::Git(root, blobs) => (root, blobs),
        };
        let (mut lot, mut size) = (vec![], 0);
        let mut ask = |lot: &mut Vec<(&String, &String)>, left: &mut Vec<String>| {
            let ids: String = lot.iter().map(|(_, id)| format!("{id}\n")).collect();
            let said = if lot.is_empty() { vec![] } else { reads(root).give(&["cat-file", "--batch"], ids.into_bytes()).map(|s| s.out).unwrap_or_default() };
            let mut rest = &said[..];
            // Each answer is "NAME blob SIZE", a line end, the content, a line end.
            for (name, _) in lot.drain(..) {
                let Some(end) = rest.iter().position(|b| *b == b'\n') else { left.push(name.clone()); continue };
                let head = String::from_utf8_lossy(&rest[..end]).into_owned();
                rest = &rest[end + 1..];
                let Some(n) = head.split(' ').nth(2).and_then(|n| n.parse::<usize>().ok()).filter(|n| *n < rest.len()) else { left.push(name.clone()); continue };
                f(name, rest[..n].to_vec());
                rest = &rest[n + 1..];
            }
        };
        for n in wanted {
            let Some((id, bytes)) = blobs.get(n).filter(|b| b.1 <= most) else { left.push(n.clone()); continue };
            if size + bytes > LOT {
                ask(&mut lot, &mut left);
                size = 0;
            }
            size += bytes;
            lot.push((n, id));
        }
        ask(&mut lot, &mut left);
        left
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn files_of_two_folders_are_held_side_by_side_in_pieces() {
        let d = std::env::temp_dir().join(format!("kernel-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (a, b) = (d.join("a"), d.join("b"));
        let mut long = vec![3u8; 2 * PIECE + 7];
        for f in [&a, &b] {
            std::fs::create_dir_all(f).unwrap();
            std::fs::write(f.join("same"), &long).unwrap();
            std::fs::write(f.join("whole"), &long[..PIECE]).unwrap();
            std::fs::write(f.join("empty"), "").unwrap();
            std::fs::write(f.join("last"), &long).unwrap();
            *long.last_mut().unwrap() = 4;
        }
        std::fs::write(b.join("same"), std::fs::read(a.join("same")).unwrap()).unwrap();
        let names = || ["same", "whole", "empty", "last"].map(String::from).to_vec();
        let (x, y) = (Files::plain(&a, names()), Files::plain(&b, names()));
        let soon = Instant::now() + Duration::from_secs(60);
        assert_eq!(["same", "whole", "empty", "last", "not there"].map(|n| x.same(&y, n, soon)), [Some(true), Some(true), Some(true), Some(false), None]);
        // When the time is over nobody knows, and it is not said to be the same.
        assert_eq!(x.same(&y, "same", Instant::now() - Duration::from_secs(1)), None);
        assert_eq!((words(b"a\xb0"), words(&[0xfe, 0xff, 0, b'a']), words("\u{e9}".as_bytes())), ("a\u{fffd}".into(), "a".into(), "\u{e9}".into()));
        std::fs::remove_dir_all(d).unwrap();
    }
}

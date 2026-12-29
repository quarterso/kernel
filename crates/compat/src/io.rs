//! Reading files that may be missing, huge, broken or not files at all.

use std::path::{Path, PathBuf};

/// Settings and build files are small. Anything bigger is not one.
pub const MAX_TEXT: u64 = 16 * 1024 * 1024;

/// The text of a file. `Ok(None)` when there is no such file.
pub fn read_text(path: &Path) -> Result<Option<String>, String> {
    Ok(read_bytes(path, MAX_TEXT)?.map(decode))
}

pub fn read_bytes(path: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(e) => return Err(format!("{} could not be read: {e}", path.display())),
    };
    // A named pipe would block for ever, so only plain files are opened.
    if !meta.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    if meta.len() > max {
        return Err(format!("{} is too large to be a settings file ({} bytes)", path.display(), meta.len()));
    }
    std::fs::read(path).map(Some).map_err(|e| format!("{} could not be read: {e}", path.display()))
}

/// UTF-8, or UTF-16 with a byte order mark as some Windows tools write it.
fn decode(b: Vec<u8>) -> String {
    let wide = |b: &[u8], f: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = b.as_chunks().0.iter().map(|c| f(*c)).collect();
        String::from_utf16_lossy(&units)
    };
    match b.as_slice() {
        [0xFF, 0xFE, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => wide(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(&b).into_owned(),
    }
}

/// The entries of a folder in name order. A missing folder is an empty one.
pub fn list(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> =
        std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.sort();
    v
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn file_stem(p: &Path) -> String {
    p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn has_ext(p: &Path, ext: &str) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

/// Resolves `.` and `..` by name only, without touching the disk.
pub fn normalize(p: &Path) -> PathBuf {
    use std::path::Component::*;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            CurDir => {}
            ParentDir if matches!(out.components().next_back(), Some(Normal(_))) => {
                out.pop();
            }
            ParentDir if out.has_root() => {}
            c => out.push(c),
        }
    }
    if out.as_os_str().is_empty() { PathBuf::from(".") } else { out }
}

/// `path` seen from `base`, normalized. An absolute `path` stands on its own,
/// and so does one that starts with `${file...}`: that becomes absolute later.
pub fn join(base: &Path, path: &str) -> PathBuf {
    match path {
        "" => base.to_path_buf(),
        p if p.starts_with("${file") => PathBuf::from(p),
        p => normalize(&base.join(p)),
    }
}

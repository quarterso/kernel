//! File paths to `file://` addresses and back, on both sides of the Windows and WSL border.

use std::path::{Path, PathBuf};

/// How the server sees files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathMap {
    /// The server runs on this system.
    Native,
    /// The server runs on this system, and the person's folder `root` stands behind a link, as all in `/var` and
    /// `/tmp` does on a Mac. A server such as clangd uses the `real` name for a part of what it does, and then one
    /// file has two names and the parts do not meet. So the server hears only the real name, and we only the person's.
    Linked { root: PathBuf, real: PathBuf },
    /// The server runs in a WSL distribution and the app runs on Windows. `share` is how the
    /// person's folder is written, `\\wsl$\Ubuntu` or `\\wsl.localhost\Ubuntu`, so paths come back
    /// the way they went in.
    Wsl { share: String },
}

impl PathMap {
    /// For a server on this system.
    pub fn here(root: &Path) -> PathMap {
        match root.canonicalize() {
            // On Windows the real name is another way of writing, `\\?\C:\...`, and not another place.
            Ok(real) if cfg!(unix) && real != root => PathMap::Linked { root: root.to_path_buf(), real },
            _ => PathMap::Native,
        }
    }

    /// The path as the server writes it.
    pub fn to_server(&self, path: &Path) -> String {
        let text = path.to_string_lossy();
        match self {
            PathMap::Native => text.into_owned(),
            PathMap::Linked { root, real } => swap(path, root, real).to_string_lossy().into_owned(),
            PathMap::Wsl { .. } => windows_to_wsl(&text),
        }
    }

    pub fn to_local(&self, path: &str) -> PathBuf {
        match self {
            PathMap::Native => PathBuf::from(path),
            PathMap::Linked { root, real } => {
                let path = PathBuf::from(path);
                // The real folder can hold the link, so a path that has the person's name already stays as it is.
                if path.starts_with(root) { path } else { swap(&path, real, root) }
            }
            PathMap::Wsl { share } => PathBuf::from(wsl_to_windows(path, share)),
        }
    }

    pub fn uri_of(&self, path: &Path) -> String {
        let path = match self {
            // An address needs a full path. This does not touch the disk.
            PathMap::Native | PathMap::Linked { .. } => std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()),
            PathMap::Wsl { .. } => path.to_path_buf(),
        };
        uri_from(&self.to_server(&path), cfg!(windows) && *self == PathMap::Native)
    }

    pub fn path_of(&self, uri: &str) -> Option<PathBuf> {
        let path = path_from(uri, cfg!(windows) && *self == PathMap::Native)?;
        Some(self.to_local(&path))
    }
}

/// The path with `to` in place of `from` at its start, when it starts so.
fn swap(path: &Path, from: &Path, to: &Path) -> PathBuf {
    match path.strip_prefix(from) {
        Ok(rest) => to.components().chain(rest.components()).collect(),
        Err(_) => path.to_path_buf(),
    }
}

/// The distribution and the share of a `\\wsl$\Name\...` or `\\wsl.localhost\Name\...` path, with
/// the rest as a Linux path.
pub fn split_wsl(path: &str) -> Option<(String, String, String)> {
    // `canonicalize` on Windows writes `\\?\UNC\wsl.localhost\...`.
    let plain = path.replace('/', "\\");
    let plain = match plain.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => plain,
    };
    let mut parts = plain.strip_prefix(r"\\")?.splitn(3, '\\');
    let host = parts.next()?;
    if !host.eq_ignore_ascii_case("wsl$") && !host.eq_ignore_ascii_case("wsl.localhost") {
        return None;
    }
    let distro = parts.next().filter(|name| !name.is_empty())?;
    let rest = parts.next().unwrap_or("").replace('\\', "/");
    Some((distro.to_string(), format!(r"\\{host}\{distro}"), format!("/{rest}")))
}

fn windows_to_wsl(path: &str) -> String {
    if let Some((_, _, linux)) = split_wsl(path) {
        return linux;
    }
    let plain = path.strip_prefix(r"\\?\").unwrap_or(path);
    match drive(plain) {
        Some(letter) => {
            let rest = plain[2..].replace('\\', "/");
            format!("/mnt/{}/{}", letter.to_ascii_lowercase(), rest.trim_start_matches('/'))
        }
        None => plain.replace('\\', "/"),
    }
}

fn wsl_to_windows(path: &str, share: &str) -> String {
    if let Some(rest) = path.strip_prefix("/mnt/") {
        let (letter, rest) = rest.split_once('/').unwrap_or((rest, ""));
        if letter.len() == 1 && letter.as_bytes()[0].is_ascii_alphabetic() {
            return format!("{}:\\{}", letter.to_ascii_uppercase(), rest.replace('/', "\\"));
        }
    }
    format!("{share}{}", path.replace('/', "\\"))
}

/// The letter of a path that starts like `C:`.
fn drive(path: &str) -> Option<char> {
    let bytes = path.as_bytes();
    (bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic()).then(|| bytes[0] as char)
}

fn uri_from(path: &str, windows: bool) -> String {
    let mut path = path.to_string();
    let mut uri = String::from("file://");
    if windows {
        if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
            path = format!(r"\\{rest}");
        } else if let Some(rest) = path.strip_prefix(r"\\?\") {
            path = rest.to_string();
        }
        path = path.replace('\\', "/");
        if let Some(share) = path.strip_prefix("//") {
            path = share.to_string(); // file://server/share/...
        } else {
            uri.push('/');
        }
    }
    for byte in path.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => uri.push(byte as char),
            // Servers write the colon of `C:` both ways and read both.
            b':' if windows => uri.push(':'),
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

fn path_from(uri: &str, windows: bool) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.split(['?', '#']).next()?;
    let rest = rest.strip_prefix("localhost").filter(|r| r.starts_with('/')).unwrap_or(rest);
    let path = percent_decode(rest)?;
    if !windows {
        return path.starts_with('/').then_some(path);
    }
    let local = match path.strip_prefix('/') {
        Some(rest) if drive(rest).is_some() => {
            // The same file must always give the same path, and Windows tools write `C:`.
            format!("{}{}", rest[..1].to_ascii_uppercase(), &rest[1..])
        }
        Some(_) => path,
        None => format!("//{path}"),
    };
    Some(local.replace('/', "\\"))
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |i: usize| bytes.get(i).and_then(|b| (*b as char).to_digit(16));
        match (bytes[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, _, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Whether two paths name one file, as far as the text can tell. Windows does not care about case
/// or which way the slashes lean.
pub fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if !cfg!(windows) {
        return false;
    }
    let plain = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
    plain(a) == plain(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARE: &str = r"\\wsl.localhost\Ubuntu";

    fn wsl() -> PathMap {
        PathMap::Wsl { share: SHARE.into() }
    }

    #[test]
    fn wsl_paths_go_both_ways() {
        for (windows, linux) in [
            (r"\\wsl.localhost\Ubuntu\home\sam\asgn 1\main.c", "/home/sam/asgn 1/main.c"),
            (r"C:\Users\Sam\course\main.c", "/mnt/c/Users/Sam/course/main.c"),
            (r"\\wsl.localhost\Ubuntu\mnt\data\x.c", "/mnt/data/x.c"),
        ] {
            assert_eq!(wsl().to_server(Path::new(windows)), linux);
            assert_eq!(wsl().to_local(linux), PathBuf::from(windows));
        }
        assert_eq!(wsl().to_server(Path::new(r"\\wsl$\Ubuntu\home")), "/home");
        assert_eq!(wsl().to_server(Path::new(r"\\?\C:\a")), "/mnt/c/a");
        assert_eq!(wsl().to_server(Path::new(r"\\?\UNC\wsl$\Ubuntu\a")), "/a");
        assert_eq!(wsl().to_server(Path::new("C:")), "/mnt/c/");
        assert_eq!(wsl().path_of("file:///usr/include/stdio.h"), Some(format!(r"{SHARE}\usr\include\stdio.h").into()));
        assert_eq!(wsl().uri_of(Path::new(r"C:\a b\c.c")), "file:///mnt/c/a%20b/c.c");
    }

    /// Windows never has such a map: see `here`.
    #[cfg(unix)]
    #[test]
    fn a_folder_behind_a_link_has_one_name() {
        let map = PathMap::Linked { root: "/var/a b".into(), real: "/private/var/a b".into() };
        let back = |p: &str| map.path_of(p).unwrap();
        assert_eq!(back("file:///private/var/a%20b/src/x.c"), PathBuf::from("/var/a b/src/x.c"));
        assert_eq!(back("file:///private/var/a%20b"), PathBuf::from("/var/a b"));
        assert_eq!(back("file:///var/a%20b/x.c"), PathBuf::from("/var/a b/x.c"));
        // Not in the folder, only beside it.
        assert_eq!(back("file:///private/var/a%20bc/x.c"), PathBuf::from("/private/var/a bc/x.c"));
        assert_eq!(map.uri_of(Path::new("/var/a b/x.c")), "file:///private/var/a%20b/x.c");
        assert_eq!(map.to_server(Path::new("/var/a b")), "/private/var/a b");
        assert_eq!(map.to_server(Path::new("/usr/include/stdio.h")), "/usr/include/stdio.h");
        let inside = PathMap::Linked { root: "/a/link".into(), real: "/a".into() };
        assert_eq!(inside.path_of("file:///a/link/x.c").unwrap(), PathBuf::from("/a/link/x.c"));
        assert_eq!(inside.path_of("file:///a/x.c").unwrap(), PathBuf::from("/a/link/x.c"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_seen() {
        let real = std::env::temp_dir().canonicalize().unwrap();
        assert_eq!(PathMap::here(&real), PathMap::Native);
        let link = real.join(format!("quarter-lsp-link-{}", std::process::id()));
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let map = PathMap::here(&link);
        std::fs::remove_file(&link).unwrap();
        assert_eq!(map, PathMap::Linked { root: link, real });
    }

    #[test]
    fn wsl_shares_are_recognised() {
        let (distro, share, rest) = split_wsl(r"\\wsl$\Ubuntu-24.04\home\sam").unwrap();
        assert_eq!((distro.as_str(), share.as_str(), rest.as_str()), ("Ubuntu-24.04", r"\\wsl$\Ubuntu-24.04", "/home/sam"));
        assert_eq!(split_wsl("//wsl.localhost/Debian").unwrap().2, "/");
        for other in [r"\\server\share\x", r"C:\wsl$\x", r"\\wsl$", r"\\wsl$\", "/home", ""] {
            assert_eq!(split_wsl(other), None, "{other}");
        }
    }

    #[test]
    fn addresses_on_windows() {
        assert_eq!(uri_from(r"C:\My Docs\a#b.c", true), "file:///C:/My%20Docs/a%23b.c");
        assert_eq!(uri_from(r"\\server\share\a.c", true), "file://server/share/a.c");
        assert_eq!(path_from("file:///c%3A/My%20Docs/a.c", true).unwrap(), r"C:\My Docs\a.c");
        assert_eq!(path_from("file://server/share/a.c", true).unwrap(), r"\\server\share\a.c");
    }

    #[test]
    fn addresses_elsewhere() {
        let uri = uri_from("/home/sam/caf\u{e9}/50%:a.c", false);
        assert_eq!(uri, "file:///home/sam/caf%C3%A9/50%25%3Aa.c");
        assert_eq!(path_from(&uri, false).unwrap(), "/home/sam/caf\u{e9}/50%:a.c");
        for bad in ["", "untitled:1", "http://x/y", "file://", "file:///%FF%FE", "file://host/x"] {
            assert_eq!(path_from(bad, false), None, "{bad}");
        }
        assert_eq!(path_from("file:///a%2", false).unwrap(), "/a%2");
    }
}

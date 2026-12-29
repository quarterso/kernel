//! Which files belong to the person, and which to the system.

use std::path::{Component, Path, PathBuf};

const SYSTEM: [&str; 9] = [
    "/usr/",
    "/lib",
    "/build",
    "/opt/",
    "/Library/",
    "/System/",
    "/Applications/",
    "/nix/",
    "/snap/",
];

/// Is this source file the person's own? Yes when it is in their folder, or it is on this disk outside the system.
pub fn yours(path: &Path, folder: &Path) -> bool {
    if path.as_os_str().is_empty() {
        return false;
    }
    if !folder.as_os_str().is_empty() && path.starts_with(folder) {
        return true;
    }
    // `/usr/include/x.h` seen from Windows is `\\wsl.localhost\Ubuntu\usr\include\x.h`. Look at the Linux side.
    let name = if cfg!(windows) {
        crate::wsl::to_linux(path).unwrap_or_default()
    } else {
        path.to_string_lossy().into_owned()
    };
    path.is_absolute() && !SYSTEM.iter().any(|s| name.starts_with(s)) && path.is_file()
}

/// `a/./b/../c` is `a/c`, without asking the disk.
pub fn tidy(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir
                if matches!(out.components().next_back(), Some(Component::Normal(_))) =>
            {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The program file. On Windows a Makefile says `hello` and the compiler writes `hello.exe`.
pub fn program(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    let mut name = path.as_os_str().to_os_string();
    name.push(".exe");
    let exe = PathBuf::from(name);
    (cfg!(windows) && exe.is_file()).then_some(exe)
}

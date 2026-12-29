#![allow(dead_code)]
//! Helpers the tests share. A test that needs a tool asks `needs` first, which prints why it is skipped.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub static GO_ON: AtomicBool = AtomicBool::new(false);

pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Folder {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "cdev test {}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        // The space in the name is on purpose. Student folders have them.
        // On a Mac /tmp is a link. On Windows canonicalize writes \\?\ paths that cmd does not take.
        let temp = std::env::temp_dir();
        let root = if cfg!(windows) {
            temp
        } else {
            temp.canonicalize().unwrap()
        }
        .join(name);
        std::fs::create_dir_all(&root).unwrap();
        Folder(root)
    }

    pub fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The crate's folder. Windows tests are built in Linux, where it has another name, so they are told by CDEV_ROOT.
pub fn root() -> PathBuf {
    std::env::var_os("CDEV_ROOT").map_or(PathBuf::from(env!("CARGO_MANIFEST_DIR")), PathBuf::from)
}

pub fn has(tool: &str) -> bool {
    let name = if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    };
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(&name).is_file()))
}

pub fn needs(tools: &[&str]) -> bool {
    let missing: Vec<&&str> = tools.iter().filter(|t| !has(t)).collect();
    if !missing.is_empty() {
        println!("skipped: {missing:?} not installed here");
    }
    missing.is_empty()
}

/// The compiler for tests that need just one. CDEV_CC picks another.
pub fn cc() -> &'static str {
    match std::env::var("CDEV_CC").as_deref() {
        Ok("gcc") => "gcc",
        _ if has("clang") => "clang",
        _ => "gcc",
    }
}

/// Builds one of the C programs under tests/c in a folder of its own.
pub fn compile(folder: &Folder, source: &str, compiler: &str, flags: &[&str]) -> PathBuf {
    let from = root().join("tests/c").join(source);
    let name = from.file_name().unwrap().to_str().unwrap();
    std::fs::copy(&from, folder.0.join(name)).unwrap();
    let program = folder.0.join(name.trim_end_matches(".c"));
    let done = Command::new(compiler)
        .args(["-w", "-O0"])
        .args(flags)
        .arg(name)
        .arg("-o")
        .arg(&program)
        .current_dir(&folder.0)
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    program
}

/// The line of the program that holds `text`, from 1.
pub fn line_of(source: &str, text: &str) -> u32 {
    let path = root().join("tests/c").join(source);
    let all = std::fs::read_to_string(path).unwrap();
    all.lines()
        .position(|l| l.contains(text))
        .unwrap_or_else(|| panic!("{text} is not in {source}")) as u32
        + 1
}

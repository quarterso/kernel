//! Shared by the `jobs_c_*` tests (included with `#[path]`).
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Project {
    pub base: PathBuf,
    pub root: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl Project {
    pub fn new(name: &str, files: &[(&str, &str)]) -> Project {
        let base = std::env::temp_dir().join(format!("kjc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("p")).unwrap();
        let p = Project { root: kernel::place::real(base.join("p")).unwrap(), base: kernel::place::real(&base).unwrap() };
        for (f, text) in files {
            p.put(f, text);
        }
        p
    }

    pub fn put(&self, file: &str, text: &str) {
        let at = self.root.join(file);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }

    pub fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.root.join(file)).unwrap()
    }

    /// Writes the trust the window would keep, where the command line reads it.
    pub fn trust(&self) {
        let mut s = kernel::trust::Store::default();
        s.trust(kernel::trust::entry(&self.root, false).unwrap());
        let settings = if cfg!(target_os = "macos") { "Library/Application Support" } else { "config" };
        s.write(&self.base.join(settings).join("Quarter/Kernel")).unwrap();
    }

    pub fn cli(&self, args: &[&str]) -> (i32, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(args).current_dir(&self.root).env("XDG_CONFIG_HOME", self.base.join("config")).env("APPDATA", self.base.join("config")).env("HOME", &self.base).output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        println!("$ kernel-cli {}\n{text}", args.join(" "));
        (out.status.code().unwrap_or(-1), text)
    }
}

/// Whether these programs are here. When one is not, the test says so and what needs it is not proven on this computer.
pub fn tools(names: &[&str]) -> bool {
    let missing: Vec<&str> = names.iter().copied().filter(|p| !Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success())).collect();
    if !missing.is_empty() {
        println!("skipped: {} not installed", missing.join(" and "));
    }
    missing.is_empty()
}

/// Whether the C compiler of this computer makes an ELF, and its library is glibc. On Windows and on a Mac neither is so.
pub fn host_elf() -> bool {
    if !cfg!(target_os = "linux") {
        println!("skipped: this needs the C compiler and the C library of Linux, for an ELF");
    }
    cfg!(target_os = "linux")
}

/// Runs a program that has to end well, and gives what it said. A C program ends its lines with "\r\n" on Windows.
pub fn run(program: &str, args: &[&str], dir: &Path) -> String {
    let out = Command::new(program).args(args).current_dir(dir).output().unwrap_or_else(|e| panic!("{program}: {e}"));
    assert!(out.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    if cfg!(windows) { said.replace("\r\n", "\n") } else { said }
}

/// True on a computer without the Arm compiler. The test then says that it did not run: that is no pass.
#[allow(dead_code)]
pub fn no_arm_gcc() -> bool {
    let missing = std::process::Command::new("arm-none-eabi-gcc").arg("--version").output().is_err();
    if missing {
        use std::io::Write;
        let _ = writeln!(std::io::stdout().lock(), "\nSKIPPED: no arm-none-eabi-gcc on this computer, so this is NOT proven here");
    }
    missing
}

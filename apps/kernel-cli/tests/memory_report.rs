//! `kernel-cli memory`: the Size page as text, held against what `ld --print-memory-usage` said of the two builds.

use std::path::{Path, PathBuf};
use std::process::Command;

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data").join(name)
}

fn memory(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("memory").args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn it_prints_each_memory_and_what_grew() {
    let a = |n: &str| data(n).display().to_string();
    let (code, out, err) = memory(&[&a("gnu-i386-v2.elf"), "--map", &a("gnu-i386-v2.map"), "--before", &a("gnu-i386-v1.elf"), "--before-map", &a("gnu-i386-v1.map")]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("FLASH: 475 B of 64.0 KB (0.7%)") && out.contains("RAM: 1.5 KB of 8.0 KB (18.8%)"), "{out}");
    assert!(out.contains("FLASH: -32 B") && out.contains("RAM: +192 B"), "{out}");
}

#[test]
fn without_a_map_it_says_so_and_a_bad_file_ends_with_2() {
    let v1 = data("gnu-i386-v1.elf").display().to_string();
    let (code, out, _) = memory(&[&v1]);
    assert_eq!(code, Some(0));
    assert!(out.contains("the chip's size is not known") && out.contains("no map file"), "{out}");
    let (code, out, err) = memory(&["/no/such/file.elf"]);
    assert_eq!((code, out.is_empty()), (Some(2), true));
    assert!(err.contains("/no/such/file.elf"), "{err}");
    assert_eq!(memory(&[]).0, Some(2));
}

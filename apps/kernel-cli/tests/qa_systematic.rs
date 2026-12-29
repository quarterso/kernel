//! Systematic faults, found by reading all six apps for the mistakes that Voltage had. Each test is red while the fault is open.

use std::path::{Path, PathBuf};
use std::process::Command;

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data").join(name)
}

fn size(budget: &str) -> (Option<i32>, String) {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("kernel-cli-qasys-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("size-budget.txt");
    std::fs::write(&file, budget).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("size").arg(data("gnu-i386-v1.elf")).arg("--map").arg(data("gnu-i386-v1.map")).arg("--budget").arg(&file).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

// (a) A limit above 100 % is held at 100 %, and the result says that the limit is above the size of the memory. This build fits.
// (Changed in the second round: the first round refused it, but a memory can be over 100 %, see review_systematic.rs.)
#[test]
fn a_used_limit_above_a_hundred_percent_is_judged_with_a_note() {
    let (code, out) = size("FLASH used <= 150 %");
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("above the memory's size"), "{out}");
    let (code, out) = size("FLASH used <= 900 MiB");
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("above the memory's size"), "a limit in bytes too: {out}");
}


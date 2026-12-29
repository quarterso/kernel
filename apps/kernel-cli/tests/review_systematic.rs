//! Review: a memory CAN be used above 100 %. The map names how much does not fit ("too much", `RegionUse::over`), so a limit of
//! 100 % can fail, and `RAM free >= 0 %` is the plain question "does it fit". The fix refuses both as "could never fail".

use std::path::{Path, PathBuf};
use std::process::Command;

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data").join(name)
}

/// The map of gnu-i386-v1 with its RAM cut to 512 B: the ELF puts 1344 B there, so 832 B do not fit.
fn size(budget: &str) -> (Option<i32>, String) {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("kernel-cli-rvsys-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    let map = std::fs::read_to_string(data("gnu-i386-v1.map")).unwrap();
    let small = map.replace("RAM              0x20000000         0x00002000", "RAM              0x20000000         0x00000200");
    assert_ne!(map, small, "the memory line was not found");
    std::fs::write(dir.join("a.map"), small).unwrap();
    std::fs::write(dir.join("size-budget.txt"), budget).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("size").arg(data("gnu-i386-v1.elf")).arg("--map").arg(dir.join("a.map")).arg("--budget").arg(dir.join("size-budget.txt")).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn used_at_most_a_hundred_percent_fails_on_a_memory_that_is_over() {
    // The memory is over: 1344 B in 512 B fail a limit in bytes.
    let (code, out) = size("RAM used <= 512 B");
    assert_eq!(code, Some(3), "precondition: {out}");
    let (code, out) = size("RAM used <= 100 %");
    assert_eq!(code, Some(3), "{out}");
}

#[test]
fn free_at_least_zero_percent_fails_on_a_memory_that_is_over() {
    let (code, out) = size("RAM free >= 0 %");
    assert_eq!(code, Some(3), "{out}");
}

#[test]
fn used_at_most_a_hundred_and_fifty_percent_fails_on_a_memory_far_over() {
    // 1344 B of 512 B is 262 %.
    let (code, out) = size("RAM used <= 150 %");
    assert_eq!(code, Some(3), "{out}");
}

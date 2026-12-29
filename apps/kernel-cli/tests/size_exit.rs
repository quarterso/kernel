//! `kernel-cli size`: the numbers that the program ends with, which a CI step depends on.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A number of its own for every call: tests run at once, and two budgets of one length once shared a file.
fn next() -> usize {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data").join(name)
}

fn size(budget: &str, extra: &[&str]) -> (Option<i32>, String, String) {
    let dir = std::env::temp_dir().join(format!("kernel-cli-size-{}-{}", std::process::id(), next()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("size-budget.txt");
    std::fs::write(&file, budget).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("size").arg(data("gnu-i386-v1.elf")).arg("--budget").arg(&file).args(extra).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_program_ends_with_0_3_5_or_2() {
    let map = data("gnu-i386-v1.map").display().to_string();
    let with_map = ["--map", map.as_str()];
    assert_eq!(size("FLASH used <= 480 KiB", &with_map).0, Some(0));
    let (code, out, _) = size("FLASH used <= 500 B", &with_map);
    assert_eq!(code, Some(3));
    assert!(out.contains("Over by 7 B"), "{out}");
    assert_eq!(size("RAM free >= 1 KiB", &[]).0, Some(5));
    let (code, out, err) = size("FLASH used <= 480", &with_map);
    assert_eq!(code, Some(2));
    assert!(out.is_empty() && err.contains("has no unit"), "{out} {err}");
}

/// v1 against v2: .text has 397 B where v2 has 376 B, so the flash grew by 21 B. .bss has 256 B where v2 has 448 B, so the RAM
/// grew by -192 B. Against its own file it grew by 0 B, which is no answer.
#[test]
fn a_build_is_not_held_against_itself() {
    let (own, other) = (data("gnu-i386-v1.elf").display().to_string(), data("gnu-i386-v2.elf").display().to_string());
    let budget = "grow FLASH <= 21 B\ngrow RAM <= 0 B\n";
    let (code, out, err) = size(budget, &["--before", own.as_str()]);
    assert_eq!((code, out.as_str()), (Some(2), ""), "{err}");
    assert!(err.contains("is the build itself, so it can show no growth"), "{err}");
    let (code, out, err) = size(budget, &["--before", other.as_str()]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert_eq!(size("grow FLASH <= 20 B", &["--before", other.as_str()]).0, Some(3));
}

/// A file without the program's bytes has 0 B in flash, and passed every limit.
#[test]
fn a_file_without_the_program_does_not_pass() {
    let elf = std::fs::read(data("gnu-i386-v1.elf")).unwrap();
    let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    let half = |b: &[u8], at: usize| usize::from(u16::from_le_bytes(b[at..at + 2].try_into().unwrap()));
    // As `objcopy --only-keep-debug` leaves it: what goes into the chip is named and has no bytes (SHT_NOBITS, 8).
    let mut debug = elf.clone();
    // A note, such as the build ID, keeps its bytes there. `.boot` stands in for one: `.note` is as long.
    let names = word(&elf, word(&elf, 32) + half(&elf, 50) * half(&elf, 46) + 16);
    let mut noted = 0;
    for i in 1..half(&elf, 48) {
        let at = word(&elf, 32) + i * half(&elf, 46);
        let name = names + word(&elf, at);
        if elf[name..].starts_with(b".boot\0") {
            debug[name..name + 5].copy_from_slice(b".note");
            debug[at + 4..at + 8].copy_from_slice(&7u32.to_le_bytes());
            noted += 1;
        }
    }
    assert_eq!(noted, 1);
    for i in 1..half(&elf, 48) {
        let at = word(&elf, 32) + i * half(&elf, 46);
        if word(&elf, at + 8) & 2 != 0 && word(&debug, at + 4) != 7 {
            debug[at + 4..at + 8].copy_from_slice(&8u32.to_le_bytes());
        }
    }
    // A compiled part (.o) is not the program: its type is 1.
    let mut part = elf.clone();
    part[16] = 1;
    let dir = std::env::temp_dir().join(format!("kernel-cli-size-empty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let budget = dir.join("size-budget.txt");
    std::fs::write(&budget, "FLASH used <= 480 KiB\n").unwrap();
    for (name, bytes) in [("fw.debug", debug), ("main.o", part)] {
        let file = dir.join(name);
        std::fs::write(&file, bytes).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("size").arg(&file).arg("--budget").arg(&budget).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{name}: {said}");
        assert!(said.contains("linked program"), "{name}: {said}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

//! Round-two review: a percent limit above 100 is judged, and the note must be seen and the result not hidden.

use std::path::{Path, PathBuf};
use std::process::Command;

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data").join(name)
}

/// RAM of 1120 B: the ELF puts 1344 B there, which is 120 %.
fn size(budget: &str, json: bool) -> (Option<i32>, String) {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("kernel-cli-rvsys2-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    let map = std::fs::read_to_string(data("gnu-i386-v1.map")).unwrap();
    let small = map.replace("RAM              0x20000000         0x00002000", "RAM              0x20000000         0x00000460");
    assert_ne!(map, small);
    std::fs::write(dir.join("a.map"), small).unwrap();
    std::fs::write(dir.join("size-budget.txt"), budget).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_kernel-cli"));
    c.arg("size").arg(data("gnu-i386-v1.elf")).arg("--map").arg(dir.join("a.map")).arg("--budget").arg(dir.join("size-budget.txt"));
    if json {
        c.arg("--json");
    }
    let out = c.output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

// Changed on 21 December: this was a PASS with a note. Firmware that does not fit its memory never passes a limit on how much
// of that memory is used: a limit above the memory's size is held at the memory's size, and the result says so.
#[test]
fn memory_at_120_fails_a_limit_of_150_and_the_note_is_in_text_and_json() {
    for json in [false, true] {
        let (code, out) = size("RAM used <= 150 %", json);
        assert_eq!(code, Some(3), "{out}");
        assert!(out.contains("above the memory's size"), "{out}");
    }
}

#[test]
fn memory_that_does_not_fit_fails_every_form_of_a_limit_beyond_its_size() {
    // 1344 B in 1120 B: 224 B do not fit.
    for line in ["RAM used <= 120 %", "RAM used <= 1000000 %", "RAM used <= 1344 B", "RAM used <= 2000 B", "RAM used <= 1 MiB"] {
        let (code, out) = size(line, false);
        assert_eq!(code, Some(3), "{line}: {out}");
        assert!(out.contains("above the memory's size"), "{line}: {out}");
    }
}

#[test]
fn a_limit_at_the_size_of_the_memory_gets_no_note() {
    // It is no slip: judged as written.
    let (code, out) = size("RAM used <= 1120 B", false);
    assert_eq!(code, Some(3), "{out}");
    assert!(!out.contains("above the memory's size"), "{out}");
}

// A limit a build can never cross is judged and passes silently now: say it.
#[test]
fn a_limit_that_every_build_holds_says_so() {
    let (code, out) = size("RAM used >= 0 %", false);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("every build") || out.contains("always") || out.contains("never fail"), "{out}");
}

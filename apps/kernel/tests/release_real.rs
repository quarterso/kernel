//! Row 121: the release gate's four checks (debug build, test keys, watchdog, readout protection), each on a file that
//! fails it and a file that holds, in the command line.
//!
//! The two files are made by the real GNU Arm compiler (arm-none-eabi-gcc 14.2.1, `crash-sample/release-make.sh`) from
//! `release-good.c` and `release-debug.c`. By hand, what is in them (checked with `grep -a` on the bytes of each file):
//! - release-good.elf: no .debug_info, no "DEBUG BUILD", no aes_test_key, the function MX_IWDG_Init.
//! - release-debug.elf: .debug_info (it was built with -g), the text "DEBUG BUILD", the symbol aes_test_key (twice in the
//!   file: its name and its data), no watchdog function.
//! Readout protection is set in the option bytes of the chip, which are not in an ELF. The gate says Not checked for both
//! files, and that is the answer that is tested: it must never pass or fail from an ELF alone.

use std::path::{Path, PathBuf};

use kernel::gate;

fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("crash-sample").join(name)
}

fn on(elf: &str, rules: &str, tag: &str) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("kernel-real-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let g = dir.join("release-gate.txt");
    std::fs::write(&g, rules).unwrap();
    let args: Vec<String> = [sample(elf).to_str().unwrap(), "--gate", g.to_str().unwrap()].map(String::from).into();
    let (out, err, code) = gate::cli(&args);
    let _ = std::fs::remove_dir_all(&dir);
    (code, out, err)
}

const CHECKS: [(&str, &str, bool); 4] = [
    ("a debug build", "section .debug_info absent", true),
    ("a debug text", "string \"DEBUG BUILD\" absent", true),
    ("a test key", "symbol *test_key* absent", true),
    ("no watchdog", "symbol *IWDG* present", true),
];

#[test]
fn each_check_fails_the_debug_build_and_holds_the_release_build() {
    for (what, rule, _) in CHECKS {
        let (code, out, err) = on("release-good.elf", rule, "good");
        assert_eq!((code, err.as_str()), (0, ""), "{what} on the release build: {out}");
        assert!(out.lines().any(|l| l.starts_with("PASS") && l.contains(rule)), "{what}: {out}");
        let (code, out, err) = on("release-debug.elf", rule, "debug");
        assert_eq!((code, err.as_str()), (3, ""), "{what} on the debug build: {out}");
        assert!(out.lines().any(|l| l.starts_with("FAIL") && l.contains(rule)), "{what}: {out}");
    }
}

#[test]
fn what_the_debug_build_fails_is_named() {
    let all: String = CHECKS.iter().map(|c| format!("{}\n", c.1)).collect();
    let (code, out, _) = on("release-debug.elf", &all, "named");
    assert_eq!(code, 3, "{out}");
    assert_eq!(out.lines().filter(|l| l.starts_with("FAIL")).count(), 4, "{out}");
    assert!(out.contains("aes_test_key") && out.contains(".debug_info"), "the test key and the section are named: {out}");
    let (code, out, _) = on("release-good.elf", &all, "named-good");
    assert_eq!(code, 0, "{out}");
    assert_eq!(out.lines().filter(|l| l.starts_with("PASS")).count(), 4, "{out}");
}

#[test]
fn readout_protection_is_never_judged_from_an_elf() {
    for elf in ["release-good.elf", "release-debug.elf"] {
        let (code, out, err) = on(elf, "readout-protection enabled\n", "rdp");
        assert_eq!((code, err.as_str()), (5, ""), "{elf}: {out}");
        assert!(out.contains("Not checked") && out.contains("option bytes") && !out.contains("PASS") && !out.lines().any(|l| l.starts_with("FAIL")), "{elf}: {out}");
        // Together with the others it keeps a clean release from ending as a plain pass.
        let (code, _, _) = on(elf, "readout-protection on\nsection .text present\n", "rdp2");
        assert_eq!(code, 5, "{elf}: one line not checked is never a pass");
    }
}

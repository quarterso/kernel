//! Round-three review of the note on a size limit that every build holds.

use std::path::{Path, PathBuf};

use kernel::budget::{self, Row};
use kernel::size::{self, Size};

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data").join(name)
}

fn v1() -> Size {
    size::read_files(&data("gnu-i386-v1.elf"), Some(&data("gnu-i386-v1.map")), None, "").unwrap()
}

fn row(line: &str, now: &Size) -> Row {
    budget::check(&budget::parse(line).unwrap(), now, None).remove(0)
}

#[test]
fn the_limits_every_build_holds_say_so() {
    let now = v1();
    for line in ["RAM used >= 0 %", "FLASH used >= 0 B", ".bss >= 0 B", "FLASH free <= 100 %"] {
        let r = row(line, &now);
        assert_eq!(r.word(), "PASS", "{line}");
        assert!(r.note.contains("every build holds this limit"), "{line}: {}", r.note);
    }
}

#[test]
fn a_limit_that_can_fail_gets_no_such_note() {
    let now = v1();
    for line in ["RAM used >= 1 %", "FLASH used >= 1 B", "RAM free >= 0 %", "RAM free <= 99 %", "RAM used <= 100 %", "FLASH free <= 100 B"] {
        let r = row(line, &now);
        assert!(!r.note.contains("every build holds"), "{line}: {}", r.note);
    }
}

#[test]
fn a_limit_that_cannot_be_judged_is_never_a_pass_with_the_note() {
    let now = v1();
    for line in ["EXTRA used >= 0 %", ".nope >= 0 B", "EXTRA free <= 100 %"] {
        let r = row(line, &now);
        assert_eq!(r.word(), "Not checked", "{line}");
        assert!(!r.note.contains("every build holds"), "{line}: {}", r.note);
    }
}

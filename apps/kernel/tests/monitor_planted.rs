//! Row 32: the serial monitor holds the build ID the board prints against the ELF, with mistakes planted in the log.
//!
//! The ELF is crash-sample/gcc-thermometer.elf, built by arm-none-eabi-gcc 14.2. Its build ID and SHA-256 are the values
//! the unit tests in monitor.rs name (b23555ba...30af, aa3925a2...6ca1). The second program for them is `readelf -n` and
//! `sha256sum` on that file, run on the test computer (see the report). The line format "ELF file SHA256:" is ESP-IDF's boot log,
//! from memory, not opened.
//!
//! The rule written down here: at least 8 hex digits of the ID must be printed to pass; fewer is Not checked. A pass needs
//! every printed digit to equal the ELF's. A single digit off is a FAIL. The last ID in the log counts.

use std::path::Path;
use std::time::{Duration, SystemTime};

use kernel::crash::program::Program;
use kernel::monitor::{proven, which_build, which_build_in, Verdict};

const ID: &str = "b23555ba5616de04312fa3bf7247b21894a430af";

fn gcc() -> Program {
    Program::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("crash-sample/gcc-thermometer.elf")).unwrap()
}

fn verdict(lines: &[&str]) -> Verdict {
    which_build(&lines.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &gcc()).verdict
}

#[test]
fn the_real_elf_has_the_id_readelf_prints() {
    assert_eq!(gcc().build_id, ID);
}

#[test]
fn the_whole_id_passes_in_every_way_a_board_prints_it() {
    for line in [
        format!("Build ID: {ID}"),
        format!("build id (sha1): {ID}"),
        format!("BUILD ID: {}", ID.to_uppercase()),
        format!("build_id=0x{ID}"),
        "build id: b23555ba".to_string(),
    ] {
        assert_eq!(verdict(&[&line]), Verdict::Pass, "{line}");
    }
}

#[test]
fn one_digit_off_is_a_fail_at_any_place() {
    for at in [0, 7, 8, 20, 39] {
        let mut id = ID.to_string().into_bytes();
        id[at] = if id[at] == b'0' { b'1' } else { b'0' };
        let line = format!("Build ID: {}", String::from_utf8(id).unwrap());
        // A digit after the eighth is caught too, so the whole printed ID is held, not only its start.
        assert_eq!(verdict(&[&line]), Verdict::Fail, "{line}");
    }
}

#[test]
fn an_id_of_fewer_than_eight_digits_is_not_checked_never_a_pass() {
    for line in ["build id: b23555b", "build id: b235", "build id: 0xb23555"] {
        let k = which_build(&[line.to_string()], &gcc());
        assert_eq!(k.verdict, Verdict::NotChecked, "{line}");
        assert!(k.text.contains("digits"), "{}", k.text);
    }
    // Wrong and short is still not a fail: too little was printed to say it is another build.
    assert_eq!(verdict(&["build id: ffffffe"]), Verdict::NotChecked);
}

#[test]
fn an_id_longer_than_the_elfs_is_not_checked() {
    assert_eq!(verdict(&[&format!("Build ID: {ID}00")]), Verdict::NotChecked);
}

#[test]
fn the_last_of_two_ids_in_one_log_counts() {
    let other = "Build ID: 0123456789abcdef";
    let this = format!("Build ID: {ID}");
    assert_eq!(verdict(&[other, "reset", &this]), Verdict::Pass);
    assert_eq!(verdict(&[&this, "reset", other]), Verdict::Fail);
}

#[test]
fn a_log_with_no_id_is_not_checked_and_the_window_is_told_nothing() {
    assert_eq!(verdict(&["boot", "temp=23.5"]), Verdict::NotChecked);
    let log = vec!["boot".to_string()];
    assert!(which_build_in(&log, &gcc()).is_none());
    // The name of an ID without digits, and a word that is not hex.
    assert!(which_build_in(&["build id: unknown".to_string(), "build id:".to_string()], &gcc()).is_none());
}

#[test]
fn an_elf_with_no_id_is_not_checked() {
    let mut bare = gcc();
    bare.build_id.clear();
    let k = which_build(&[format!("Build ID: {ID}")], &bare);
    assert_eq!(k.verdict, Verdict::NotChecked);
}

#[test]
fn the_sha256_of_an_esp_boot_is_held_against_the_sum_not_the_id() {
    let p = gcc();
    let sum = p.sha256.clone();
    assert_eq!(which_build(&[format!("ELF file SHA256: {}", &sum[..16])], &p).verdict, Verdict::Pass);
    let mut off = sum[..16].to_string().into_bytes();
    off[15] = if off[15] == b'0' { b'1' } else { b'0' };
    assert_eq!(which_build(&[format!("ELF file SHA256: {}", String::from_utf8(off).unwrap())], &p).verdict, Verdict::Fail);
    // The build ID printed where the sum is expected is not the sum.
    assert_eq!(which_build(&[format!("ELF file SHA256: {ID}")], &p).verdict, Verdict::Fail);
}

#[test]
fn an_elf_older_than_the_upload_is_not_proven() {
    let mut p = gcc();
    let t = SystemTime::UNIX_EPOCH + Duration::from_secs(5_000);
    p.modified = Some(t);
    assert!(proven(&p, Some(t)));
    assert!(!proven(&p, Some(t + Duration::from_secs(1))));
    assert!(!proven(&p, None));
}

//! Children that could be left running, and sessions that could hang.
#![cfg(target_os = "linux")]

mod common;
use common::{config, sh, start};

use std::time::{Duration, Instant};

/// Whether a program with this argument is running.
fn runs(mark: &str) -> bool {
    std::fs::read_dir("/proc").unwrap().flatten().any(|d| {
        std::fs::read(d.path().join("cmdline")).is_ok_and(|c| c.split(|b| *b == 0).any(|a| a == mark.as_bytes()))
    })
}

#[track_caller]
fn ends(mark: &str) {
    let begun = Instant::now();
    while runs(mark) {
        assert!(begun.elapsed() < Duration::from_secs(3), "{mark} still runs");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn children_of_the_shell_end_with_the_session() {
    let s = sh("sleep 98761 & sleep 98761 | cat & echo up; wait");
    s.until_text("up");
    assert!(runs("98761"));
    drop(s);
    ends("98761");

    // An interactive shell gives every job a group of its own.
    let mut c = config("bash", &["--norc", "--noprofile", "-i"]);
    c.env = vec![("PS1".into(), "> ".into())];
    let s = start(c);
    s.until_text(">");
    s.term.write(b"sleep 98762 &\r");
    s.term.write(b"sleep 98763\r");
    let begun = Instant::now();
    while !(runs("98762") && runs("98763")) {
        assert!(begun.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(s);
    ends("98762");
    ends("98763");
}

#[test]
fn a_job_left_behind_does_not_hold_up_the_exit() {
    let begun = Instant::now();
    let s = sh("sleep 98764 & echo hi; exit 3");
    let (code, screen) = s.finish();
    assert_eq!((code, screen.row_text(0).as_str()), (Some(3), "hi"));
    assert!(begun.elapsed() < Duration::from_secs(2), "{:?}", begun.elapsed());
    drop(s);
    ends("98764");
}

#[test]
fn a_child_that_never_reads() {
    let s = sh("stty raw -echo; echo up; sleep 98765");
    s.until_text("up");
    for _ in 0..50 {
        s.term.paste(&"x".repeat(200_000));
    }
    let begun = Instant::now();
    s.term.snapshot();
    assert!(begun.elapsed() < Duration::from_millis(500));
    drop(s);
    assert!(begun.elapsed() < Duration::from_secs(1), "{:?}", begun.elapsed());
    ends("98765");
}

#[test]
fn a_large_paste_arrives_whole() {
    let s = sh("stty raw -echo; echo up; head -c 3000000 | cksum");
    s.until_text("up");
    s.term.write(&b"0123456789".repeat(300_000));
    let got = s.finish().1.row_text(1);
    assert!(got.trim().ends_with("3000000"), "{got}");
}

#[test]
fn many_short_sessions() {
    for n in 0..150 {
        let s = sh(&format!("echo n{n}"));
        if n % 3 == 0 {
            continue;
        }
        assert_eq!(s.finish().1.row_text(0), format!("n{n}"));
    }
}

#[test]
fn a_lot_of_output_at_the_end() {
    let s = sh("seq 1 300000");
    assert_eq!(s.finish().1.text().lines().last(), Some("300000"));
}

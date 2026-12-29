//! What a session costs: memory, threads, processes and idle time. All in one test, because these
//! are counted for the whole process.
#![cfg(target_os = "linux")]

mod common;
use common::sh;

use std::fs;
use std::time::{Duration, Instant};

fn resident_kb() -> usize {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn threads() -> usize {
    fs::read_dir("/proc/self/task").unwrap().count()
}

fn open_files() -> usize {
    fs::read_dir("/proc/self/fd").unwrap().count()
}

/// Time this process spent on the processor, in ticks of 10 ms.
fn busy_ticks() -> u64 {
    let stat = fs::read_to_string("/proc/self/stat").unwrap();
    let fields: Vec<&str> = stat.rsplit_once(") ").unwrap().1.split(' ').collect();
    fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap()
}

fn lives(pid: u32) -> bool {
    fs::exists(format!("/proc/{pid}")).unwrap()
}

#[test]
fn a_session_is_cheap_and_leaves_nothing() {
    let (threads_before, files_before) = (threads(), open_files());

    // 200,000 lines fill the 1,000 lines of history and then some. Twenty times as many must
    // cost no more memory.
    let s = sh("yes | head -200000; echo done; read x; yes | head -4000000; echo again");
    s.until_text("done");
    let (history, full) = (s.term.snapshot().history, resident_kb());
    assert_eq!(history, 1000);
    s.term.write(b"\r");
    let screen = s.finish().1;
    assert_eq!((screen.row_text(22).as_str(), screen.history), ("again", 1000));
    let grown = resident_kb().saturating_sub(full);
    assert!(grown < 8 * 1024, "grew by {grown} kB");
    drop(s);

    // A child that refuses to hang up, and one that is stopped.
    for script in ["trap '' HUP; echo up; while :; do sleep 0.05; done", "echo up; kill -STOP $$; sleep 100"] {
        let s = sh(script);
        s.until_text("up");
        let pid = s.term.process_id().unwrap();
        assert!(lives(pid));
        let begun = Instant::now();
        drop(s);
        assert!(begun.elapsed() < Duration::from_secs(1), "{script}: {:?}", begun.elapsed());
        assert!(!lives(pid), "{script}");
    }

    // A child that closes its terminal and lives on must not keep the reader busy.
    let s = sh("echo up; exec <&- >&- 2>&-; sleep 100");
    s.until_text("up");
    std::thread::sleep(Duration::from_millis(100));
    let busy = busy_ticks();
    std::thread::sleep(Duration::from_secs(1));
    assert!(busy_ticks() - busy <= 10, "{} ticks while idle", busy_ticks() - busy);
    assert!(s.term.is_running());
    drop(s);

    // Threads are counted out a moment after they end.
    let begun = Instant::now();
    while (threads(), open_files()) > (threads_before, files_before + 2) && begun.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(threads(), threads_before);
    // The poll library and the signal handler may keep a file each for later sessions.
    assert!(open_files() <= files_before + 2, "{} files, {files_before} before", open_files());
}

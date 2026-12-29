//! Review of qa/close-kernel-3: the project change-list lock (token, heartbeat, commit by rename).

use kernel::project::{add_kept, change_kept, change_list_within, Busy};
use std::{fs, panic, path::PathBuf, time::{Duration, SystemTime}};
const KEPT_MAX: usize = 400;

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("review-ck3-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn set_time(p: &std::path::Path, t: SystemTime) {
    fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
}

/// The system clock was set back (a wrong time fixed, a VM resumed, a network time step): the lock a killed window left
/// has a time in the future, `elapsed()` is an error and the lock never counts as old, so every window on the project
/// is Busy until the clock catches up (here an hour; after a bad clock, days). Staleness is read from the file's
/// mtime against the wall clock, not from a clock that only goes forward.
#[test]
fn a_lock_left_by_a_killed_window_while_the_clock_was_set_back_is_still_taken_over() {
    let d = temp("future");
    let file = d.join("kept.json");
    let lock = d.join(".kept.json.lock");
    fs::write(&lock, "dead-window-token").unwrap();
    set_time(&lock, SystemTime::now() + Duration::from_secs(3600));
    let got = change_list_within(&file, KEPT_MAX, Duration::from_secs(15), |l| add_kept(l, &d.join("a")));
    assert!(got.is_ok(), "a lock with a time an hour ahead blocks the list: {got:?}");
    fs::remove_dir_all(d).unwrap();
}

/// The same for the takeover's own `.steal` file: a window killed while it held it, with the clock set back after,
/// leaves a file that is never old, so no stale lock can ever be taken over again.
#[test]
fn a_steal_file_from_a_killed_window_while_the_clock_was_set_back_does_not_block_takeover() {
    let d = temp("steal");
    let file = d.join("kept.json");
    let lock = d.join(".kept.json.lock");
    let steal = d.join(".kept.json.lock.steal");
    fs::write(&lock, "dead").unwrap();
    set_time(&lock, SystemTime::now() - Duration::from_secs(60));
    fs::write(&steal, "").unwrap();
    set_time(&steal, SystemTime::now() + Duration::from_secs(3600));
    let got = change_list_within(&file, KEPT_MAX, Duration::from_secs(15), |l| add_kept(l, &d.join("a")));
    assert!(got.is_ok(), "{got:?}");
    fs::remove_dir_all(d).unwrap();
}

/// A change that panics must not leave the project locked for ten seconds: the lock has no guard that removes it
/// while the stack unwinds (the heartbeat does stop, so it is not renewed forever; that part holds).
#[test]
fn a_change_that_panics_does_not_leave_the_lock_behind() {
    let d = temp("panic");
    let file = d.join("kept.json");
    let r = panic::catch_unwind(panic::AssertUnwindSafe(|| {
        let _ = change_list_within(&file, KEPT_MAX, Duration::from_secs(1), |_| panic!("boom"));
    }));
    assert!(r.is_err());
    let got = change_list_within(&file, KEPT_MAX, Duration::from_millis(500), |l| add_kept(l, &d.join("a")));
    assert_eq!(got.as_ref().err(), None, "the next window is Busy after a panic: {got:?}");
    fs::remove_dir_all(d).unwrap();
}

/// Holds, kept as a regression guard: a live holder whose lock looks old (a clock a minute ahead on the other machine
/// of a share) is taken over, and the first holder is then refused instead of overwriting.
#[test]
fn a_live_holder_taken_over_by_a_fast_clock_is_refused_not_overwritten() {
    let d = temp("skew");
    let file = d.join("kept.json");
    let lock = d.join(".kept.json.lock");
    let (a, b) = (d.join("a"), d.join("b"));
    let got = change_list_within(&file, KEPT_MAX, Duration::from_secs(5), |l| {
        set_time(&lock, SystemTime::now() - Duration::from_secs(60));
        assert_eq!(change_kept(&file, |l| add_kept(l, &b)).unwrap(), [b.clone()]);
        add_kept(l, &a)
    });
    assert_eq!(got, Err(Busy));
    let kept: Vec<std::path::PathBuf> = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(kept, [b]);
    fs::remove_dir_all(d).unwrap();
}

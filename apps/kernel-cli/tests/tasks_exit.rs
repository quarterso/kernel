//! `kernel-cli tasks` as a program. Hand sums (response time R = C + B + sum of ceil(R/T) x C over the tasks of higher priority,
//! times in ms, a made-up set; worked a second way in python):
//! A: T 10, C 3, priority 3. B: T 15, C 4, priority 2. C: T 35, C 8, priority 1.
//! R_A = 3. R_B: 4 -> 4+3 = 7 -> 7 (ceil(7/10) = 1). R_C: 8 -> 8+3+4 = 15 -> 8+6+4 = 18 -> 8+6+8 = 22 -> 8+9+8 = 25 -> 25.
//! Load 3/10 + 4/15 + 8/35 = 0.79524. With a switch cost of 1 ms each run is C + 2: A 5, B 6, C 10: R_B = 16 > 15, R_C > 35.
//! With a lock with inheritance held 1 ms by A and 3 ms by C: A and B are blocked 3 ms: R_A = 6, R_B = 4+3+3 = 10.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const BASE: &str = "# made up\npriority higher-number-wins\ntask A period 10 ms run 3 ms deadline 10 ms priority 3\ntask B period 15 ms run 4 ms deadline 15 ms priority 2\ntask C period 35 ms run 8 ms deadline 35 ms priority 1\nend\n";

fn tasks(tag: &str, text: &str, args: &[&str]) -> (Option<i32>, String, String) {
    let p = std::env::temp_dir().join(format!("kernel-cli-tasks-{}-{}-{tag}.txt", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, text).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("tasks").arg(&p).args(args).output().unwrap();
    let _ = std::fs::remove_file(&p);
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn with(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "{from}");
    text.replace(from, to)
}

#[test]
fn the_hand_sums_hold_and_the_deadline_edge_passes_and_just_past_it_fails() {
    let (code, out, err) = tasks("a", BASE, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("PASS        Task A: 3 ms. 7 ms to spare of the deadline 10 ms"), "{out}");
    assert!(out.contains("PASS        Task B: 7 ms. 8 ms to spare of the deadline 15 ms"), "{out}");
    assert!(out.contains("PASS        Task C: 25 ms. 10 ms to spare of the deadline 35 ms"), "{out}");
    assert!(out.contains("Load of the processor: 79.5238 %") && out.contains("All 4 checks PASS."), "{out}");
    let (code, out, _) = tasks("edge", &with(BASE, "deadline 35 ms", "deadline 25 ms"), &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Task C: 25 ms. 0 ps to spare"), "{out}");
    let (code, out, _) = tasks("past", &with(BASE, "deadline 35 ms", "deadline 24 ms"), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Task C: at least 25 ms. Over the deadline 24 ms by at least 1 ms"), "{out}");
}

#[test]
fn a_context_switch_cost_and_blocking_are_added() {
    let (code, out, _) = tasks("sw", &with(BASE, "priority higher-number-wins", "priority higher-number-wins\nswitch cost 1 ms"), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("PASS        Task A: 5 ms") && out.contains("(each run 5 ms with 2 context switches)"), "{out}");
    assert!(out.contains("FAIL        Task B: at least 16 ms") && out.contains("FAIL        Task C: at least 37 ms"), "{out}");
    let (code, out, _) = tasks("bl", &with(BASE, "deadline 10 ms priority 3", "deadline 10 ms priority 3 blocking 3 ms"), &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Task A: 6 ms. 4 ms to spare of the deadline 10 ms (blocking 3 ms)") && out.contains("Task B: 7 ms"), "{out}");
}

#[test]
fn a_lock_with_inheritance_blocks_for_the_longest_lower_hold() {
    let t = with(BASE, "end\n", "lock m inheritance yes: A 1 ms, C 3 ms\nend\n");
    let (code, out, err) = tasks("pip", &t, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("Task A: 6 ms") && out.contains("Task B: 10 ms") && out.contains("Task C: 25 ms"), "{out}");
    assert!(out.contains("Task B: 10 ms. 5 ms to spare of the deadline 15 ms (blocking 3 ms)"), "{out}");
}

#[test]
fn priority_inversion_without_inheritance_is_not_checked_when_it_has_no_bound() {
    // B sits between A and C, so while C holds the lock B can run for as long as it likes.
    let t = with(BASE, "end\n", "lock m inheritance no: A 1 ms, C 3 ms\nend\n");
    let (code, out, _) = tasks("inv", &t, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked") && out.contains("Task A") && out.contains("riority inversion without a bound") && out.contains("B (priority between them)"), "{out}");
    // A can wait 3 ms for C, but C does not run while B is ready: S = 3 + 4 + 3 = 10, so R_B = 10 - 3 = 7.
    assert!(out.contains("PASS        Task B: 7 ms") && out.contains("PASS        Task C: 25 ms") && !out.contains("PASS        Task A"), "{out}");
    // With nobody between, the wait is the hold: R_A = 3 + 3 = 6, R_C = 14.
    let two = "priority higher-number-wins\ntask A period 10 ms run 3 ms priority 3\ntask C period 35 ms run 8 ms priority 1\nlock m inheritance no: A 1 ms, C 3 ms\nend\n";
    let (code, out, _) = tasks("two", two, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Task A: 6 ms") && out.contains("Task C: 14 ms") && out.contains("A deadline: 10 ms, its period (none was given)"), "{out}");
    // Turning on inheritance gives the same bound with B in the set.
    let (code, out, _) = tasks("fix", &with(BASE, "end\n", "lock m inheritance yes: A 1 ms, C 3 ms\nend\n"), &[]);
    assert_eq!(code, Some(0), "{out}");
}

/// M does not use the lock. The 4 ms that H can wait for L are over before M is released, so they are not part of M's time.
/// H: 0.5 + 4 + 1 = 5.5. M: S = 4 + 1 + 0.5 = 5.5, within its period 6, so R = 1.5. L: 5 + 0.5 + 2 x 1 = 7.5.
#[test]
fn the_hold_of_a_lock_is_not_part_of_the_time_of_a_task_that_does_not_use_it() {
    let t = "priority higher-number-wins\ntask H period 10 ms run 0.5 ms priority 2\ntask M period 6 ms run 1 ms deadline 3 ms priority 2\ntask L period 100 ms run 5 ms priority 1\nlock m inheritance no: H 0.5 ms, L 4 ms\nend\n";
    let (code, out, _) = tasks("hold", t, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        Task H: 5.5 ms") && out.contains("PASS        Task M: 1.5 ms. 1.5 ms to spare of the deadline 3 ms") && out.contains("PASS        Task L: 7.5 ms"), "{out}");
}

#[test]
fn equal_priorities_a_late_deadline_and_a_load_over_one_are_handled() {
    // Equal priorities: each is taken as able to go first. R_A = 3 + 4 = 7, R_B = 4 + 3 = 7.
    let (code, out, _) = tasks("eq", &with(BASE, "deadline 15 ms priority 2", "deadline 15 ms priority 3"), &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Task A: 7 ms") && out.contains("Task B: 7 ms") && out.contains("Task C: 25 ms"), "{out}");
    // Lower number wins: the same set with the numbers turned around gives the same answers.
    let low = BASE.replace("higher-number-wins", "lower-number-wins").replace("priority 3", "priority 7").replace("priority 1", "priority 3").replace("priority 7", "priority 1");
    let (code, out, _) = tasks("low", &low, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Task A: 3 ms") && out.contains("Task B: 7 ms") && out.contains("Task C: 25 ms"), "{out}");
    // A deadline after the period is not analysed.
    let (code, out, _) = tasks("late", &with(BASE, "deadline 35 ms", "deadline 40 ms"), &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked") && out.contains("Its deadline 40 ms is after its period 35 ms"), "{out}");
    // 6/10 + 6/10 = 120 %.
    let over = "priority higher-number-wins\ntask A period 10 ms run 6 ms priority 3\ntask B period 10 ms run 6 ms priority 2\nend\n";
    let (code, out, _) = tasks("over", over, &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Load of the processor: 120 %. 20 % over") && out.contains("PASS        Task A: 6 ms") && out.contains("FAIL        Task B: at least 12 ms"), "{out}");
    // Exactly 100 % passes.
    let full = "priority higher-number-wins\ntask A period 10 ms run 5 ms priority 3\ntask B period 10 ms run 5 ms priority 2\nend\n";
    let (code, out, _) = tasks("full", full, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        Load of the processor: 100 %. 0 % to spare"), "{out}");
}

#[test]
fn bad_input_is_refused_with_its_line() {
    let cases: Vec<(String, &str)> = vec![
        (String::new(), "is empty"),
        (BASE.replace("end\n", ""), "not `end`"),
        (format!("{BASE}task D period 1 ms run 1 ms priority 4\n"), "follows the line end"),
        (BASE.replace("priority higher-number-wins\n", ""), "is needed"),
        (BASE.replace("higher-number-wins", "bigger"), "is not higher-number-wins"),
        (BASE.replace("task B", "task A"), "the task A is there twice"),
        (BASE.replace("period 10 ms", "period 10"), "is not known"),
        (BASE.replace("period 10 ms", "period 10 weeks"), "not known"),
        (BASE.replace("period 10 ms", "period 0 ms"), "above zero"),
        (BASE.replace("run 3 ms", "run -3 ms"), "above zero"),
        (BASE.replace("run 3 ms", "run NaN ms"), "line 3"),
        (BASE.replace("run 3 ms", "run 3,5 ms"), "line 3"),
        (BASE.replace("run 3 ms ", ""), "has no run"),
        (BASE.replace("priority 3", ""), "has no priority"),
        (BASE.replace("priority 3", "priority x"), "not a whole number"),
        (BASE.replace("priority 3", "priority 2.5"), "not a whole number"),
        (BASE.replace("priority 3", "colour 3"), "is not period, run, deadline, priority or blocking"),
        (BASE.replace("period 10 ms", "period 10 ms period 10 ms"), "is there twice in the task A"),
        (BASE.replace("priority higher-number-wins", "speed fast"), "does not start with"),
        (BASE.replace("end\n", "lock m inheritance yes: Z 1 ms\nend\n"), "names the task Z, which is not in the file"),
        (BASE.replace("end\n", "lock m inheritance maybe: A 1 ms\nend\n"), "is not yes or no"),
        (BASE.replace("end\n", "lock m: A 1 ms\nend\n"), "a lock reads"),
        (BASE.replace("end\n", "lock m inheritance yes A 1 ms\nend\n"), "a lock reads"),
        (BASE.replace("end\n", "lock m inheritance yes: A 1\nend\n"), "has no unit"),
        (BASE.replace("end\n", "lock m inheritance yes: A 0 ms\nend\n"), "not above zero"),
        (BASE.replace("end\n", "lock m inheritance yes: A 1 ms, A 2 ms\nend\n"), "twice in the lock m"),
        (BASE.replace("end\n", "lock m inheritance yes: A 1 ms\nlock m inheritance no: C 1 ms\nend\n"), "lock m is there twice"),
        (BASE.replace("priority higher-number-wins\n", "priority higher-number-wins\nswitch cost 5\n"), "switch cost"),
        (BASE.replace("priority higher-number-wins\n", "priority higher-number-wins\nswitch cost 1 us\nswitch cost 2 us\n"), "is there twice"),
        ("priority higher-number-wins\nend\n".to_string(), "there is no task"),
    ];
    for (text, want) in &cases {
        let (code, out, err) = tasks("bad", text, &[]);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{text:?}: {err}");
        assert!(err.contains(want), "{text:?}: wanted {want:?}, got {err}");
    }
    assert_eq!(tasks("opt", BASE, &["--nope"]).0, Some(2));
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["tasks", "/no/such/file"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn json_has_the_answers() {
    let (code, out, _) = tasks("json", BASE, &["--json"]);
    assert_eq!(code, Some(0), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(v["rows"].as_array().unwrap().iter().any(|r| r["what"] == "Task C" && r["answer"] == "PASS" && r["value"] == 25_000_000_000.0));
}

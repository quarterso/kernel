//! `kernel-cli stack` as a program, on REAL arm-none-eabi-gcc 14.2.1 call graphs (apps/kernel/tests/stack/gcc-arm), with
//! the hand sums written beside each number: uart_task 8 > fmt.constprop 8 > conv 0 = 16; sensor_task 104 > d2 88 > d3 72 >
//! d4 56 > d5 40 > d6 16 = 376; cross_task 16 > lib_work 48 > conv(lib.c) 56 = 120. Hand sums are in
//! apps/kernel/tests/stack_gcc_arm.rs, taken from the compiler's own .su files.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A number of its own for every call: tests run at once, and two budgets of one length once shared a file.
fn next() -> usize {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn real() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/tests/stack/gcc-arm")
}

/// A copy of the real folder that a test may cut up.
fn copy(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-cli-stack-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    for f in ["tasks.ci", "lib.ci", "tasks.su", "lib.su"] {
        std::fs::copy(real().join(f), d.join(f)).unwrap();
    }
    d
}

fn stack(ci: &Path, budget: &str, extra: &[&str]) -> (Option<i32>, String, String) {
    let file = std::env::temp_dir().join(format!("kernel-cli-stack-budget-{}-{}.txt", std::process::id(), next()));
    std::fs::write(&file, budget).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("stack").arg("--ci").arg(ci).arg("--budget").arg(&file).args(extra).output().unwrap();
    let _ = std::fs::remove_file(&file);
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_program_ends_with_0_3_5_or_2_on_the_real_call_graph() {
    let ci = real();
    let (code, out, err) = stack(&ci, "task uart entry uart_task limit 16 B\ntask sensor entry sensor_task limit 376 B\ntask c entry cross_task limit 120 B", &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "limits exactly at the sums hold: {out}");
    assert!(out.contains("0 B to spare") && out.contains("All 3 checks PASS."), "{out}");
    // One byte under the sum fails by one byte, and says so first.
    let (code, out, _) = stack(&ci, "task uart entry uart_task limit 16 B\ntask sensor entry sensor_task limit 375 B", &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.lines().nth(1).unwrap().starts_with("FAIL") && out.contains("1 B over"), "{out}");
    // Recursion and a function that no file has are not checked, never a pass.
    let (code, out, _) = stack(&ci, "task parser entry parser_task limit 1 KiB", &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked") && !out.contains("PASS"), "{out}");
    // Bad input.
    assert_eq!(stack(&ci, "task uart entry uart_task limit 16", &[]).0, Some(2));
    assert_eq!(stack(&ci, "task uart entry uart_task limit 16 B", &["--nope"]).0, Some(2));
}

#[test]
fn harsh_budgets_are_refused_or_failed_never_passed_quietly() {
    let ci = real();
    // Blank, comment only, NaN, a number too big for 64 bits, negative, a limit of zero, the same task twice.
    for (budget, want) in [
        ("", "no task"),
        ("   \n\n", "no task"),
        ("# nothing\n", "no task"),
        ("task a entry uart_task limit NaN B", "line 1"),
        ("task a entry uart_task limit 99999999999999999999999 B", "line 1"),
        ("task a entry uart_task limit -5 B", "line 1"),
        ("task a entry uart_task limit 16 B\ntask a entry sensor_task limit 1 KiB", "is there twice"),
    ] {
        let (code, out, err) = stack(&ci, budget, &[]);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{budget:?}: {err}");
        assert!(err.contains(want), "{budget:?}: {err}");
    }
    let (code, out, _) = stack(&ci, "task a entry uart_task limit 0 B", &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("16 B over"), "{out}");
    // A huge limit that fits is a pass with a huge margin; one that is exactly the most is read.
    let (code, out, err) = stack(&ci, "task a entry uart_task limit 4294967295 B", &[]);
    assert_eq!(code, Some(0), "{out} {err}");
    // A missing budget file and a missing folder of call graphs.
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["stack", "--ci"]).arg(&ci).args(["--budget", "/no/such/stack-budget.txt"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn a_missing_empty_or_cut_call_graph_never_passes() {
    let one = "task c entry cross_task limit 120 B";
    // No folder, an empty folder: Not checked.
    let (code, out, _) = stack(Path::new("/no/such/folder"), one, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(!out.contains("PASS"), "{out}");
    let d = copy("empty");
    for f in ["tasks.ci", "lib.ci"] {
        std::fs::remove_file(d.join(f)).unwrap();
    }
    let (code, out, _) = stack(&d, one, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(!out.contains("PASS"), "{out}");
    // A call graph file of no bytes, and one cut in half: the task whose chain ends in it must not pass.
    let d = copy("zero");
    std::fs::write(d.join("lib.ci"), "").unwrap();
    let (code, out, _) = stack(&d, one, &[]);
    assert_ne!(code, Some(0), "an empty lib.ci: {out}");
    assert!(!out.contains("PASS"), "{out}");
    let d = copy("cut");
    let lib = std::fs::read_to_string(d.join("lib.ci")).unwrap();
    std::fs::write(d.join("lib.ci"), &lib[..lib.len() / 2]).unwrap();
    let (code, out, _) = stack(&d, one, &[]);
    assert_ne!(code, Some(0), "a lib.ci cut in half: {out}");
    assert!(!out.contains("PASS"), "{out}");
    // The same folder, whole, passes: the answers above came from the damage and from nothing else.
    assert_eq!(stack(&real(), one, &[]).0, Some(0));
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("kernel-cli-stack-{}-empty", std::process::id())));
}

/// The compiler says cross_task 16 > lib_work 48 > conv 56 = 120 B. An `assume lib_work 8 B` made that 16 + 8 + 56 = 80 B, and
/// a limit of 100 B passed. The larger number counts, and the answer names the line that it did not use.
#[test]
fn an_assume_line_never_makes_a_stack_smaller_than_the_compiler_says() {
    let ci = real();
    let small = "task c entry cross_task limit 100 B\nassume lib_work 8 B";
    let not_used = "assume lib_work 8 B was not used: the compiler says 48 B";
    let (code, out, _) = stack(&ci, small, &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("120 B of 100 B: 20 B over") && out.contains(&not_used[1..]), "{out}");
    let (code, out, _) = stack(&ci, small, &["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((code, v["rows"][0]["value"].as_f64()), (Some(3), Some(120.)), "{out}");
    assert_eq!(v["rows"][0]["assumed"], serde_json::json!([not_used]), "{out}");
    // A larger one counts, 16 + 100 + 56 = 172 B, and the answer says what the compiler has.
    let (code, out, _) = stack(&ci, "task c entry cross_task limit 1 KiB\nassume lib_work 100 B", &["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((code, v["rows"][0]["value"].as_f64()), (Some(0), Some(172.)), "{out}");
    assert_eq!(v["rows"][0]["assumed"], serde_json::json!(["assume lib_work 100 B was used: the compiler says 48 B"]), "{out}");
    // The good file: vendor_blob has no figure, 40 + 100 = 140 B, and the pass names the number that a person gave.
    let good = "task l entry logger_task limit 1 KiB\nassume vendor_blob 100 B";
    let (code, out, _) = stack(&ci, good, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("140 B of 1.0 KB") && out.contains("ssume vendor_blob 100 B was used") && out.ends_with("All 1 check PASS.\n"), "{out}");
    // Without an assume line there is nothing to name.
    let (_, out, _) = stack(&ci, "task c entry cross_task limit 1 KiB", &[]);
    assert!(!out.contains("ssume"), "{out}");
}

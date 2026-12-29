//! `kernel-cli gate`: the numbers that the program ends with, which a CI step depends on, on a real image
//! (apps/kernel/crash-sample/thermometer.elf: build ID 5e1f0c0d..., function Fault_Handler, ten .debug sections).

use std::path::{Path, PathBuf};
use std::process::Command;

/// A number of its own for every call: tests run at once, and two budgets of one length once shared a file.
fn next() -> usize {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn elf() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/crash-sample/thermometer.elf")
}

fn gate(rules: &str, extra: &[&str]) -> (Option<i32>, String, String) {
    let dir = std::env::temp_dir().join(format!("kernel-cli-gate-{}-{}", std::process::id(), next()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("release-gate.txt");
    std::fs::write(&file, rules).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("gate").arg(elf()).arg("--gate").arg(&file).args(extra).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_program_ends_with_0_3_5_or_2() {
    assert_eq!(gate("build-id present\nsymbol Fault_Handler present\nsymbol *test_key* absent\n", &[]).0, Some(0));
    let (code, out, _) = gate("build-id present\nsection .debug_* absent\n", &[]);
    assert_eq!(code, Some(3));
    assert!(out.contains("FAIL") && out.contains("10 found, none allowed"), "{out}");
    // A line that cannot be checked is 5, never 0.
    let dir = std::env::temp_dir().join(format!("kernel-cli-gate-stripped-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("g.txt");
    std::fs::write(&file, "symbol *test_key* absent\n").unwrap();
    let stripped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/tests/crash/stripped.elf");
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("gate").arg(&stripped).arg("--gate").arg(&file).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(o.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&o.stdout).contains("Not checked"), "{}", String::from_utf8_lossy(&o.stdout));
    // Wrong input is 2, and prints nothing on the output line.
    let (code, out, err) = gate("symbol main perhaps\n", &[]);
    assert_eq!(code, Some(2));
    assert!(out.is_empty() && err.contains("present or absent"), "{out} {err}");
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("gate").arg("/no/such/file.elf").output().unwrap();
    assert_eq!(o.status.code(), Some(2));
}

/// Git in a folder, with no settings of the person who runs the test. What it prints, without the line end.
fn git(dir: &Path, args: &[&str]) -> String {
    let nothing = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = Command::new("git").current_dir(dir).args(["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"]).args(args)
        .env("GIT_CONFIG_GLOBAL", nothing).env("GIT_CONFIG_NOSYSTEM", "1").output().expect("git starts");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A gate that several projects share, beside them. `../gates` was taken for a folder of the project, Git was asked there, and
/// a build of the commit before passed.
#[test]
fn a_gate_beside_the_project_compares_the_commit_of_the_project() {
    let base = std::env::temp_dir().join(format!("kernel-cli-gate-beside-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(project.join("build")).unwrap();
    std::fs::create_dir_all(base.join("gates")).unwrap();
    std::fs::write(base.join("gates/rules.txt"), "symbol Fault_Handler present\n").unwrap();
    git(&project, &["init", "-q", "-b", "main"]);
    let ids = ["int speed = 1;\n", "int speed = 2;\n"].map(|text| {
        std::fs::write(project.join("main.c"), text).unwrap();
        git(&project, &["add", "main.c"]);
        git(&project, &["commit", "-q", "-m", "speed"]);
        git(&project, &["rev-parse", "HEAD"])
    });
    // The text "temp mC" among the constants of the example becomes the short hash of the first commit, which is as long.
    let mut image = std::fs::read(elf()).unwrap();
    let at = image.windows(8).position(|w| w == b"temp mC\0").expect("the text of the example");
    image[at..at + 7].copy_from_slice(&ids[0].as_bytes()[..7]);
    std::fs::write(project.join("build/fw.elf"), image).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).current_dir(&project).args(["gate", "build/fw.elf", "--gate", "../gates/rules.txt"]).output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(5), "{out}");
    assert!(out.contains("Not checked") && ids.iter().all(|id| out.contains(&id[..12])), "both commits are named: {out}");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn record_prints_the_lines_that_pin_the_image() {
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("gate").arg(elf()).arg("--record").output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("build-id == 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c\n"), "{out}");
    assert!(out.contains("sha256 == f584a01165f007051595bf7f1f4645d040ebb9eb9eb7ec56f460cd1960cb9e7e\n"), "{out}");
    // Pasted into a gate, it passes.
    let rules: String = out.lines().filter(|l| !l.starts_with('#')).map(|l| format!("{l}\n")).collect();
    assert_eq!(gate(&rules, &[]).0, Some(0));
}

#[test]
fn json_carries_the_words_and_the_exit() {
    let (code, out, _) = gate("symbol Fault_Handler absent\n", &["--json"]);
    assert_eq!(code, Some(3));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["exit"], 3);
    assert_eq!(v["rows"][0]["answer"], "FAIL");
    assert_eq!(v["rows"][0]["found"], "Fault_Handler");
}

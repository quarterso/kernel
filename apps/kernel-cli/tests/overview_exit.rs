//! Row 9 through the program, on a small firmware project written here with two commits: every line of the page follows
//! from the files below, counted by hand.

use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git").current_dir(dir).args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn row_9_one_page_on_a_new_code_base() {
    let d = std::env::temp_dir().join(format!("kernel-tour-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("README.md"), "# Blinker\n\nBlinks one LED.\n").unwrap();
    std::fs::write(d.join("Makefile"), "all:\n\techo\n").unwrap();
    std::fs::write(d.join("src/main.c"), "void TIM2_IRQHandler(void);\nint main(void) {\n  return 0; // TODO: blink\n}\n").unwrap();
    std::fs::write(d.join("src/it.c"), "void TIM2_IRQHandler(void) {\n}\n").unwrap();
    git(&d, &["init", "-q"]);
    git(&d, &["add", "."]);
    git(&d, &["commit", "-qm", "one"]);
    std::fs::write(d.join("src/it.c"), "void TIM2_IRQHandler(void) {\n  tick++;\n}\n").unwrap();
    git(&d, &["commit", "-qam", "two"]);
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["overview", "--repo"]).arg(&d).output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert_eq!(o.status.code(), Some(0), "{out}{}", String::from_utf8_lossy(&o.stderr));
    for want in [
        ": 4 files\n",
        "  Blinker\n  Blinks one LED.\n",
        "  C: 2 files, 7 lines\n",
        "  src/main.c:2  int main(void)\n",
        "\nInterrupt handlers\n  src/it.c:1  TIM2_IRQHandler\n\n",
        "  src/it.c: 2\n",
        "  src/main.c:3  blink\n",
    ] {
        assert!(out.contains(want), "{want:?} is not in:\n{out}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

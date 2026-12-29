//! Not checked is never a pass. Where Kernel sums up many items, one that could not be read is named, and the sum never
//! says that all is well: the line over the table of repositories, and the pin numbers of the code against the board.

use std::path::Path;
use std::process::Command;

use kernel::fleet::{Repo, table_words};
use kernel::machine::{Changed, review};
use kernel::told::Since;

fn clean(name: &str) -> Repo {
    Repo { name: name.into(), branch: Some("main".into()), upstream: Some("origin/main".into()), remote: true, ..Repo::default() }
}

/// Two clean repositories and one whose Git gave no answer: the line does not say "none with work on no remote".
#[test]
fn a_repository_that_could_not_be_read_is_named_over_the_table() {
    let broken = Repo { error: Some(".git is broken or not a repository".into()), ..clean("web") };
    let w = table_words(&[clean("app"), broken, clean("docs")]);
    assert!(!w.contains("none with"), "{w}");
    assert!(w.contains("web") && w.contains("not read"), "{w}");
    // Read in part: the stash could not be read, so nobody knows that nothing is on it.
    let part = Repo { unread: Some("the stash".into()), ..clean("api") };
    let w = table_words(&[clean("app"), part]);
    assert!(!w.contains("none with") && w.contains("api"), "{w}");
    // A worktree of a repository is a row of its own.
    let wt = Repo { worktrees: vec![Repo { error: Some("gone".into()), ..clean("app-wt") }], ..clean("app") };
    let w = table_words(&[wt]);
    assert!(!w.contains("none with") && w.contains("app-wt"), "{w}");
    // All read and clean: as before.
    assert_eq!(table_words(&[clean("app")]), "1 repository, none with work on no remote or changes");
}

const BOARD: &str = r#"(kicad_pcb (version 20240108) (net 1 "/IMU_CS") (net 2 "/IMU_SCK") (net 3 "GND")
  (footprint "ESP32" (layer "F.Cu") (property "Reference" "U1" (at 0 0)) (property "Value" "ESP32-S3-WROOM-1" (at 0 0))
    (pad "8" smd rect (net 1 "/IMU_CS") (pinfunction "GPIO5")) (pad "9" smd rect (net 2 "/IMU_SCK") (pinfunction "IO6")) (pad "1" smd rect (net 3 "GND") (pinfunction "GND")))
  (footprint "LGA-14" (layer "F.Cu") (property "Reference" "U3" (at 0 0)) (property "Value" "ICM-42688-P" (at 0 0))
    (pad "12" smd rect (net 1 "/IMU_CS") (pinfunction "CS")) (pad "13" smd rect (net 2 "/IMU_SCK") (pinfunction "SCLK"))))"#;

fn project(name: &str, boards: &[(&str, &str)]) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("kernel-blank-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let write = |p: &str, t: &str| {
        let f = root.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, t).unwrap();
    };
    let git = |r: &Path, args: &[&str]| assert!(Command::new("git").current_dir(r).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false", "-c", "commit.gpgsign=false"]).args(args).output().unwrap().status.success());
    boards.iter().for_each(|(p, t)| write(p, t));
    write("fw/pins.h", "#define PIN_IMU_CS 5\n#define PIN_IMU_SCK 6\n");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "x"]);
    write("fw/pins.h", "#define PIN_IMU_CS 5\n#define PIN_IMU_SCK 6\n#define LED 2\n");
    root
}

/// The code changed, and the board that its pins are on cannot be read: the pins were not checked, and that is said.
#[test]
fn pins_against_a_board_that_could_not_be_read_are_not_checked() {
    let cut = &BOARD[..BOARD.len() / 2];
    for (name, boards) in [("only", vec![("hw/fc.kicad_pcb", cut)]), ("two", vec![("hw/fc.kicad_pcb", BOARD), ("hw/io.kicad_pcb", cut)])] {
        let root = project(name, &boards);
        let m = review(&root, &[Changed { path: "fw/pins.h".into(), state: "changed" }], &Since::Commit, None);
        std::fs::remove_dir_all(&root).ok();
        let open = m.not_checked.join("\n");
        assert!(m.findings.iter().all(|f| !f.title.contains("pin")), "{name}: {:?}", m.findings);
        let cut_name = boards.iter().find(|b| b.1.len() < BOARD.len()).unwrap().0;
        assert!(m.not_checked.iter().any(|n| n.contains(cut_name) && n.to_lowercase().contains("pin")), "{name}: the board that was not read is named: {open:?} {:?}", m.checked);
    }
}

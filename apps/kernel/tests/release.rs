//! Two versions of a project, from Git or from two folders, as a person chooses them and hands the review in.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use kernel::machine::{self, Changed, Finding, Machine};
use kernel::record::{self, Decided, Record};
use kernel::release::{self, Version};
use quarter_explain::Sort;
use quarter_report::{Report, book, page};

struct Made(PathBuf);

impl Drop for Made {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Made {
    fn new(name: &str) -> Made {
        let d = std::env::temp_dir().join(format!("kernel-release-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Made(kernel::place::real(&d).unwrap())
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        let f = self.0.join(name);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    }

    fn git(&self, args: &[&str]) {
        self.git_on("2026-01-01", args);
    }

    fn git_on(&self, day: &str, args: &[&str]) {
        let when = format!("{day}T12:00:00");
        let out = Command::new("git").current_dir(&self.0).env("GIT_AUTHOR_DATE", &when).env("GIT_COMMITTER_DATE", &when).args(["-c", "user.name=A. Person", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false", "-c", "init.defaultBranch=main"]).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn commit(&self, day: &str, what: &str) {
        self.git_on(day, &["add", "-A"]);
        self.git_on(day, &["commit", "-qm", what]);
    }
}

/// A sheet with parts (name, value, footprint), labels and other sheets.
fn sheet(parts: &[(&str, &str, &str)], nets: &[&str], sheets: &[&str]) -> String {
    let mut s = "(kicad_sch (version 20231120)\n".to_string();
    for (r, v, f) in parts {
        s += &format!("  (symbol (lib_id \"x\") (property \"Reference\" \"{r}\" (at 0 0 0)) (property \"Value\" \"{v}\" (at 0 0 0)) (property \"Footprint\" \"{f}\" (at 0 0 0)))\n");
    }
    nets.iter().for_each(|n| s += &format!("  (label \"{n}\" (at 0 0 0))\n"));
    sheets.iter().for_each(|n| s += &format!("  (sheet (at 0 0) (property \"Sheetfile\" \"{n}\" (at 0 0 0)))\n"));
    s + ")\n"
}

/// Two releases and work after them. Between the two, U3 is another chip, R9 moves to another sheet, U5 goes while its
/// twin U4 stays, and a net gets a new name.
fn project(name: &str) -> Made {
    let m = Made::new(name);
    m.git(&["init", "-q"]);
    m.write("hw/main.kicad_sch", sheet(&[("U3", "ICM-20602", "LGA-16"), ("U4", "SN74LVC245", "SOIC"), ("U5", "SN74LVC245", "SOIC"), ("R9", "10k", "0402"), ("C1", "0.1uF", "0402"), ("C2", "10uF", "0402")], &["IMU_CS", "OLD_SYNC"], &["power.kicad_sch"]));
    m.write("hw/power.kicad_sch", sheet(&[("U1", "LM5164", "SOIC"), ("R1", "1k", "0402")], &["VBAT"], &[]));
    m.write("fw/imu.c", "// ICM_20602\n#define SYNC_PIN OLD_SYNC\nint main() { return 0; }\n");
    m.write("fw/bus.c", "// SN74LVC245 level shifter\n");
    m.write("logo.png", [0u8, 1, 2, 255]);
    m.commit("2026-01-10", "First boards");
    m.git_on("2026-01-10", &["tag", "v1.9"]);
    m.write("hw/main.kicad_sch", sheet(&[("U3", "ICM-42688-P", "LGA-14"), ("U4", "SN74LVC245", "SOIC"), ("C1", "100nF", "0402"), ("C2", "10nF", "0402"), ("J1", "USB", "C")], &["IMU_CS", "BUS_SYNC"], &["power.kicad_sch"]));
    m.write("hw/power.kicad_sch", sheet(&[("U1", "LM5164", "SOIC"), ("R1", "2k2", "0402"), ("R9", "10k", "0402")], &["VBAT"], &[]));
    m.write("logo.png", [0u8, 1, 2, 254]);
    m.commit("2026-02-20", "New sensor");
    m.git_on("2026-02-20", &["tag", "-a", "v1.10", "-m", "The second release"]);
    m.write("fw/imu.c", "// ICM_42688\nint main() { return 1; }\n");
    m.commit("2026-03-05", "Firmware for the new sensor");
    m
}

struct Review {
    machine: Machine,
    changed: Vec<Changed>,
    report: Report,
}

fn review(root: &Path, a: &Version, b: &Version, decide: impl FnOnce(&mut Decided, &Machine)) -> Review {
    let (from, to) = (a.at.clone().unwrap(), b.at.as_ref());
    let changed = release::changed(root, &from, to).unwrap();
    let machine = machine::review(root, &changed, &from, to);
    let paths: Vec<String> = changed.iter().map(|c| c.path.clone()).collect();
    let versions = record::versions(root, &paths, to);
    let facts = release::facts(root, &machine, &from, to);
    let mut decided = Decided { me: "A. Person".into(), ..Decided::default() };
    decide(&mut decided, &machine);
    let report = Record { project: &root.file_name().unwrap().to_string_lossy(), span: &release::span(&a.name, &b.name), by: "A. Person", when: "today", machine: &machine, decided: &decided, reasons: &BTreeMap::new(), versions: &versions, facts: &facts }.report("");
    Review { machine, changed, report }
}

fn between(root: &Path, a: &str, b: &str) -> Review {
    let c = release::choices(root).unwrap();
    review(root, &release::find(root, &c, a).unwrap(), &release::find(root, &c, b).unwrap(), |_, _| ())
}

/// "~ R1 value 1k 2k2" for each line that an app tells of a file.
fn lines(m: &Machine, path: &str) -> Vec<String> {
    let t = m.parts.iter().flat_map(|p| &p.pieces).find(|p| p.path == path).unwrap().told.as_ref().unwrap();
    assert_eq!(t.refused, None);
    t.lines.iter().map(|l| format!("{} {} {} {} {}", match l.sort { Sort::Added => "+", Sort::Removed => "-", Sort::Changed => "~", Sort::Look => "=" }, l.what, l.field, l.before, l.after).split_whitespace().collect::<Vec<_>>().join(" ")).collect()
}

/// An editor or a checkout writes a file again with the text that it had. Only its time is new, so nothing changed. One with another
/// text of the same length is changed, and so is one that became a program.
#[test]
fn a_file_that_was_written_again_with_the_same_text_is_not_changed() {
    let m = Made::new("same-text");
    m.git(&["init", "-q"]);
    for f in ["a.c", "b.c", "c.sh"] {
        m.write(f, "int x;\n");
    }
    m.commit("2026-01-10", "First");
    m.git(&["tag", "v1"]);
    let c = release::choices(&m.0).unwrap();
    let from = release::find(&m.0, &c, "v1").unwrap().at.unwrap();
    let changed = || release::changed(&m.0, &from, None).unwrap().into_iter().map(|c| (c.path, c.state)).collect::<Vec<_>>();
    assert!(changed().is_empty(), "{:?}", changed());
    // Another time than the one that Git wrote down, whatever the clock of the disk can tell apart.
    let at = |f: &str, s: u64| fs::File::options().write(true).open(m.0.join(f)).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + s)).unwrap();
    m.write("a.c", "int x;\n");
    at("a.c", 10);
    assert!(changed().is_empty(), "{:?}", changed());
    m.write("b.c", "int y;\n");
    at("b.c", 20);
    assert_eq!(changed(), [("b.c".to_string(), "changed")]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(m.0.join("c.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(changed(), [("b.c".to_string(), "changed"), ("c.sh".to_string(), "changed")]);
    }
}









/// The real project of tools/check/release.py: `KERNEL_REAL=FOLDER KERNEL_SPAN=A..B KERNEL_OUT=FOLDER`.
#[test]
#[ignore = "needs a project from outside"]
fn a_real_project() {
    let (root, span, out) = (PathBuf::from(std::env::var("KERNEL_REAL").unwrap()), std::env::var("KERNEL_SPAN").unwrap(), PathBuf::from(std::env::var("KERNEL_OUT").unwrap()));
    let (a, b) = span.split_once("..").unwrap();
    let start = std::time::Instant::now();
    let r = between(&root, a, b);
    println!("{} files, {} findings, {:.2} s", r.changed.len(), r.machine.findings.len(), start.elapsed().as_secs_f64());
    fs::write(out.join("review.html"), page::page(&r.report)).unwrap();
    fs::write(out.join("review.xlsx"), book::book(&r.report).unwrap()).unwrap();
    fs::write(out.join("review.json"), serde_json::to_vec_pretty(&r.machine).unwrap()).unwrap();
}

// ---------- what a second reader found, each with the case that he gave

fn not_read(r: &Review, words: &[&str]) -> bool {
    r.report.not_read.iter().any(|n| words.iter().all(|w| n.contains(w)))
}

fn findings(r: &Review) -> Vec<(String, Vec<String>)> {
    r.machine.findings.iter().map(|f| (f.title.clone(), f.places.iter().map(|p| p.path.clone()).collect())).collect()
}















/// Both tagged on one day, as when the candidate is made final.
#[test]
fn the_last_release_is_not_its_own_candidate() {
    let m = Made::new("candidate");
    m.git(&["init", "-q"]);
    m.write("a.c", "1\n");
    m.commit("2026-01-10", "Candidate");
    m.git_on("2026-01-10", &["tag", "v1.5.0-rc1"]);
    m.write("a.c", "2\n");
    m.commit("2026-01-10", "Final");
    m.git_on("2026-01-10", &["tag", "v1.5.0"]);
    let c = release::choices(&m.0).unwrap();
    assert_eq!(release::find(&m.0, &c, "last release").unwrap().name, "v1.5.0");
    // The candidate of the next one, a day later.
    m.write("a.c", "3\n");
    m.commit("2026-01-11", "Next");
    m.git_on("2026-01-11", &["tag", "v1.6.0-rc1"]);
    let c = release::choices(&m.0).unwrap();
    assert_eq!(c.releases[0].name, "v1.6.0-rc1");
    for w in ["last release", "latest"] {
        assert_eq!(release::find(&m.0, &c, w).unwrap().name, "v1.5.0");
    }
    assert_eq!(release::find(&m.0, &c, "1.6.0-rc1").unwrap().name, "v1.6.0-rc1");
}

/// Committed at 01:00 on 2 March in Japan, which is still 1 March further west. The list says 2 March, and so does a typed date.
#[test]
fn a_typed_date_and_the_list_of_days_agree_on_the_day() {
    let m = Made::new("zone");
    m.git(&["init", "-q"]);
    m.write("a.c", "1\n");
    m.commit("2026-02-20", "Before");
    m.write("a.c", "2\n");
    m.git(&["add", "-A"]);
    let when = "2026-03-02T01:00:00+09:00";
    let out = Command::new("git").current_dir(&m.0).env("GIT_AUTHOR_DATE", when).env("GIT_COMMITTER_DATE", when).args(["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "commit", "-qm", "In the night"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let c = release::choices(&m.0).unwrap();
    assert_eq!(c.days.iter().map(|d| d.day.as_str()).collect::<Vec<_>>(), ["2026-03-02", "2026-02-20"]);
    let at = |w: &str| release::find(&m.0, &c, w).unwrap().at;
    assert_eq!((at("2026-03-01"), at("2026-03-02")), (c.days[1].at.clone(), c.days[0].at.clone()));
}

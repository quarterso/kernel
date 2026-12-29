//! Every kind of file Kernel reads, cut short. Each sample is cut at every byte (at 400 places when it is over 20 KB) and
//! opened through the door a person uses (`kernel-cli`'s own functions, the crash page's reader). A cut must never panic
//! and never hang. And no answer that says PASS, "same", "No test broke" or an exit 0 may rest on the part that is
//! missing: such an answer is allowed only when the cut left the file whole (only white space gone), or when the answer
//! is the very answer of the whole file.
//!
//! One thing no reader can know: a list of rules or tasks, one on each line (release-gate.txt, size-budget.txt,
//! stack-budget.txt), cut exactly between two lines is a shorter list, and it passes what it still holds. Those cuts are
//! counted and named in the test; every other cut of such a file is held to the rule above.
//!
//! The samples are the smallest of their kind that the repository holds: ELF (crash-sample/thermometer.elf and the gcc
//! one that the release gate is written for), a linker map and its ELF (crates/elf-size/tests/data), .ci call graphs
//! (tests/stack/gcc-arm), the crash text (crash-sample/crash.txt), release-gate.txt, package-lock.json
//! (services/account). The repository has no JUnit report and no uv.lock: those two are small ones written by hand here, and
//! are not real files.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kernel::{budget, deps, gate, size, stack_budget};

fn here(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// A folder of the test's own, with one fixed place for the file that is cut, so that names in answers do not differ.
struct Room(PathBuf);

impl Room {
    fn new(tag: &str) -> Room {
        let d = std::env::temp_dir().join(format!("kernel-cut-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Room(d)
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn put(&self, name: &str, bytes: &[u8]) -> String {
        let p = self.at(name);
        std::fs::write(&p, bytes).unwrap();
        p.to_string_lossy().into_owned()
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Where to cut: every byte below the whole, or 400 places when the file is over 20 KB (the ends included).
fn places(len: usize) -> Vec<usize> {
    if len <= 20_000 {
        (0..len).collect()
    } else {
        let mut v: Vec<usize> = (0..400).map(|i| i * len / 400).collect();
        v.extend([1, 2, 3, len - 3, len - 2, len - 1]);
        v.sort_unstable();
        v.dedup();
        v
    }
}

/// The cut leaves the file whole: only white space is gone.
fn whole(full: &[u8], cut: &[u8]) -> bool {
    full.trim_ascii_end() == cut.trim_ascii_end()
}

/// Each place a file is cut at, through `door`, which gives what a person reads and the exit code. `door` is given the bytes
/// and writes them where it needs them. No cut may take longer than 10 s, and the whole run is not endless.
/// `rules_one_per_line` says that a cut between two lines of the list is only a shorter list: the one kind of cut allowed to pass.
fn cuts(name: &str, full: &[u8], rules_one_per_line: bool, door: &dyn Fn(&[u8]) -> (String, i32)) -> usize {
    cuts_with(name, full, rules_one_per_line, &|_, code| code == 0, door)
}

/// The same, where `claims(out, code)` says whether an answer claims that all is well (a PASS, an exit 0, "the same").
fn cuts_with(name: &str, full: &[u8], rules_one_per_line: bool, claims: &dyn Fn(&str, i32) -> bool, door: &dyn Fn(&[u8]) -> (String, i32)) -> usize {
    let (whole_out, whole_code) = door(full);
    eprintln!("{name}: the whole file gives exit {whole_code}");
    let began = Instant::now();
    let mut between = 0;
    for k in places(full.len()) {
        let cut = &full[..k];
        let t = Instant::now();
        let (out, code) = door(cut);
        assert!(t.elapsed() < Duration::from_secs(10), "{name}: the cut at {k} took {:?}", t.elapsed());
        assert!([0, 2, 3, 5].contains(&code), "{name}: the cut at {k} gave exit {code}");
        if !claims(&out, code) || out == whole_out || whole(full, cut) {
            continue;
        }
        // The only answer that may stay is a list cut between two lines.
        // Between two lines, or at the end of a line whose line end is the part that was cut.
        let between_lines = rules_one_per_line && k > 0 && (cut[k - 1] == b'\n' || full[k] == b'\n');
        assert!(between_lines, "{name}: the cut at {k} of {} bytes passed with another answer than the whole file's, resting on what is missing:\n{out}", full.len());
        between += 1;
    }
    assert!(began.elapsed() < Duration::from_secs(600), "{name}: it took {:?}", began.elapsed());
    between
}

#[test]
fn a_cut_elf_never_passes_the_release_gate() {
    let room = Room::new("gate");
    let elf = std::fs::read(here("crash-sample/gcc-thermometer.elf")).unwrap();
    let gate_file = room.put("release-gate.txt", &std::fs::read(here("crash-sample/release-gate.txt")).unwrap());
    let path = room.at("firmware.elf").to_string_lossy().into_owned();
    let n = cuts("gcc-thermometer.elf, through the release gate", &elf, false, &|b| {
        std::fs::write(&path, b).unwrap();
        let (out, _, code) = gate::cli(&args(&[&path, "--gate", &gate_file]));
        (out, code)
    });
    assert_eq!(n, 0);
}

#[test]
fn a_cut_release_gate_never_passes_on_the_part_that_is_missing() {
    let room = Room::new("gate-text");
    let elf = here("crash-sample/gcc-thermometer.elf").to_string_lossy().into_owned();
    let full = std::fs::read(here("crash-sample/release-gate.txt")).unwrap();
    let path = room.at("release-gate.txt").to_string_lossy().into_owned();
    let n = cuts("release-gate.txt", &full, true, &|b| {
        std::fs::write(&path, b).unwrap();
        let (out, _, code) = gate::cli(&args(&[&elf, "--gate", &path]));
        (out, code)
    });
    // Nothing is checked by an empty file.
    std::fs::write(&path, b"").unwrap();
    assert_ne!(gate::cli(&args(&[&elf, "--gate", &path])).2, 0, "an empty gate passed");
    eprintln!("release-gate.txt: {n} cuts between two lines passed what they still held");
}

#[test]
fn a_cut_map_or_elf_or_budget_never_passes_the_size_budget() {
    let room = Room::new("budget");
    let data = |n: &str| here(&format!("../../crates/elf-size/tests/data/{n}"));
    let (elf_bytes, map_bytes) = (std::fs::read(data("gnu-i386-v1.elf")).unwrap(), std::fs::read(data("gnu-i386-v1.map")).unwrap());
    let rules = "FLASH used <= 64 KiB\nRAM used <= 20 %\n";
    let (elf, map, budget_file) = (room.put("firmware.elf", &elf_bytes), room.put("firmware.map", &map_bytes), room.put("size-budget.txt", rules.as_bytes()));
    cuts("gnu-i386-v1.map, through the size budget", &map_bytes, false, &|b| {
        std::fs::write(&map, b).unwrap();
        let (out, _, code) = budget::cli(&args(&[&elf, "--map", &map, "--budget", &budget_file]));
        (out, code)
    });
    std::fs::write(&map, &map_bytes).unwrap();
    cuts("gnu-i386-v1.elf, through the size budget", &elf_bytes, false, &|b| {
        std::fs::write(&elf, b).unwrap();
        let (out, _, code) = budget::cli(&args(&[&elf, "--map", &map, "--budget", &budget_file]));
        (out, code)
    });
    std::fs::write(&elf, &elf_bytes).unwrap();
    let between = cuts("size-budget.txt", rules.as_bytes(), true, &|b| {
        std::fs::write(&budget_file, b).unwrap();
        let (out, _, code) = budget::cli(&args(&[&elf, "--map", &map, "--budget", &budget_file]));
        (out, code)
    });
    eprintln!("size-budget.txt: {between} cuts between two lines passed what they still held");
}

#[test]
fn a_cut_elf_gives_no_memory_report_that_is_not_the_whole_ones() {
    let room = Room::new("memory");
    let full = std::fs::read(here("crash-sample/thermometer.elf")).unwrap();
    let path = room.at("firmware.elf").to_string_lossy().into_owned();
    cuts("thermometer.elf, through the memory report", &full, false, &|b| {
        std::fs::write(&path, b).unwrap();
        let (out, _, code) = size::cli(&args(&[&path]));
        (out, code)
    });
}

#[test]
fn a_cut_call_graph_or_stack_budget_never_passes_the_stack_budget() {
    let room = Room::new("stack");
    let from = here("tests/stack/gcc-arm");
    let (tasks, lib) = (std::fs::read(from.join("tasks.ci")).unwrap(), std::fs::read(from.join("lib.ci")).unwrap());
    let budget_text = std::fs::read(from.join("stack-budget.txt")).unwrap();
    let folder = room.at("ci");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("lib.ci"), &lib).unwrap();
    std::fs::write(folder.join("tasks.ci"), &tasks).unwrap();
    let budget_file = room.put("stack-budget.txt", &budget_text);
    let ci = folder.to_string_lossy().into_owned();
    cuts("tasks.ci, through the stack budget", &tasks, false, &|b| {
        std::fs::write(folder.join("tasks.ci"), b).unwrap();
        let (out, _, code) = stack_budget::cli(&args(&["--ci", &ci, "--budget", &budget_file]));
        (out, code)
    });
    std::fs::write(folder.join("tasks.ci"), &tasks).unwrap();
    cuts("lib.ci, through the stack budget", &lib, false, &|b| {
        std::fs::write(folder.join("lib.ci"), b).unwrap();
        let (out, _, code) = stack_budget::cli(&args(&["--ci", &ci, "--budget", &budget_file]));
        (out, code)
    });
    std::fs::write(folder.join("lib.ci"), &lib).unwrap();
    let between = cuts("stack-budget.txt", &budget_text, true, &|b| {
        std::fs::write(&budget_file, b).unwrap();
        let (out, _, code) = stack_budget::cli(&args(&["--ci", &ci, "--budget", &budget_file]));
        (out, code)
    });
    eprintln!("stack-budget.txt: {between} cuts between two lines passed what they still held");
}

/// A comparison claims that nothing changed when it says so in words and names no package or test as gone or new. A lockfile
/// comparison always exits 0, and a line that says "Removed: x" is no claim.
fn says_same(out: &str, _code: i32) -> bool {
    (out.contains("The same packages and versions.") || out.contains("No test broke.")) && !out.contains("Removed:") && !out.contains("Added:") && !out.contains("New:") && !out.contains("Changed:")
}

/// The comparisons: the whole file against a cut of itself, the cut as the run before and as the run after.
fn compared(name: &str, full: &[u8], file: &str) {
    let room = Room::new(name);
    let a = room.put(&format!("before.{file}"), full);
    let cut = room.at(&format!("after.{file}")).to_string_lossy().into_owned();
    cuts_with(&format!("{name}, as the run after"), full, false, &says_same, &|b| {
        std::fs::write(&cut, b).unwrap();
        let (out, _, code) = deps::cli(&args(&[&a, &cut]));
        (out, code)
    });
    cuts_with(&format!("{name}, as the run before"), full, false, &says_same, &|b| {
        std::fs::write(&cut, b).unwrap();
        let (out, _, code) = deps::cli(&args(&[&cut, &a]));
        (out, code)
    });
}


/// Written by hand: the repository holds no uv.lock.
const UV: &str = "version = 1\nrequires-python = \">=3.12\"\n\n[[package]]\nname = \"httpx\"\nversion = \"0.27.0\"\nsource = { registry = \"https://pypi.org/simple\" }\n\n[[package]]\nname = \"idna\"\nversion = \"3.7\"\nsource = { registry = \"https://pypi.org/simple\" }\n\n[[package]]\nname = \"sniffio\"\nversion = \"1.3.1\"\nsource = { registry = \"https://pypi.org/simple\" }\n";

#[test]
fn a_cut_uv_lock_is_never_taken_for_the_same_packages() {
    compared("uv.lock", UV.as_bytes(), "lock");
}

/// Written by hand: the repository holds no JUnit report. One flaky test, one skipped.
const JUNIT: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuite name=\"m\" tests=\"3\">\n  <testcase classname=\"m\" name=\"a\" time=\"0.1\"/>\n  <testcase classname=\"m\" name=\"b\"><flakyFailure message=\"x\"/></testcase>\n  <testcase classname=\"m\" name=\"c\"><skipped/></testcase>\n</testsuite>\n";

#[test]
fn a_cut_junit_report_is_never_taken_for_a_run_where_no_test_broke() {
    // The whole file is not a pass of its own run (a skipped test is Not checked, 5), so it is held in two other ways:
    // against a clean copy of it, and by what the cut says of the tests that are left.
    let room = Room::new("junit");
    let clean = JUNIT.replace("<skipped/>", "");
    let before = room.put("before.xml", clean.as_bytes());
    let cut = room.at("after.xml").to_string_lossy().into_owned();
    cuts_with("a JUnit report, as the run after", clean.as_bytes(), false, &says_same, &|b| {
        std::fs::write(&cut, b).unwrap();
        let (out, _, code) = deps::cli(&args(&[&before, &cut]));
        (out, code)
    });
    cuts_with("a JUnit report, as the run before", clean.as_bytes(), false, &says_same, &|b| {
        std::fs::write(&cut, b).unwrap();
        let (out, _, code) = deps::cli(&args(&[&cut, &before]));
        (out, code)
    });
}

#[test]
fn a_cut_crash_text_or_elf_never_stops_the_page_about_crashes() {
    use kernel::crash::program::Program;
    use kernel::crash::read::read;
    use kernel::crash::look;
    let text = std::fs::read_to_string(here("crash-sample/crash.txt")).unwrap();
    let elf = std::fs::read(here("crash-sample/thermometer.elf")).unwrap();
    let program = Program::read("thermometer.elf", elf.clone()).unwrap();
    let whole_answer = look(&read(&text), Some(&program), None, &[]);
    assert!(!whole_answer.line.is_empty());
    let began = Instant::now();
    for k in places(text.len()).into_iter().filter(|k| text.is_char_boundary(*k)) {
        let a = look(&read(&text[..k]), Some(&program), None, &[]);
        let b = look(&read(&text[..k]), None, None, &[]);
        assert!(!a.line.is_empty() && !b.line.is_empty(), "the cut at {k} gave no words");
    }
    // The ELF cut at every byte opens or is refused, and never stops the page.
    for k in places(elf.len()) {
        if let Ok(p) = Program::read("cut.elf", elf[..k].to_vec()) {
            let a = look(&read(&text), Some(&p), None, &[]);
            assert!(!a.line.is_empty());
        }
    }
    assert!(began.elapsed() < Duration::from_secs(300), "it took {:?}", began.elapsed());
}

//! A size budget (size-budget.txt) held against a build, on the builds in crates/elf-size/tests/data: GCC with GNU ld
//! (gnu-i386-v1 and v2, with their maps) and clang with lld (lld-arm-v1).
//!
//! What the fixtures say, from `size`, `ld --print-memory-usage` and `readelf`, and what the tests work out from it:
//! - gnu-i386-v1: FLASH 507 B of 64 KiB (65536 B), RAM 1344 B of 8 KiB (8192 B) (gnu-i386-v1.usage). RAM used is 16.40625 %
//!   of its size and 6848 B are free. Section .bss is 256 B (gnu-i386-v1.sections).
//! - gnu-i386-v2: .text is 376 B where v1 has 397 B, and .bss is 448 B where v1 has 256 B (the other sections have the same
//!   size). So v2 grew by -21 B of flash and +192 B of RAM from v1.
//! - lld-arm-v1: .bss is 204 B. Its map names no memories, and the ELF alone has no memory sizes.

use std::path::{Path, PathBuf};

use kernel::budget::{self, Row};
use kernel::size::{self, Size};

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data").join(name)
}

fn read(elf: &str, map: Option<&str>) -> Size {
    size::read_files(&data(elf), map.map(data).as_deref(), None, "").unwrap()
}

fn v1() -> Size {
    read("gnu-i386-v1.elf", Some("gnu-i386-v1.map"))
}

fn v2() -> Size {
    read("gnu-i386-v2.elf", Some("gnu-i386-v2.map"))
}

/// The one line of a budget, held against a build.
fn row(line: &str, now: &Size, before: Option<&Size>) -> Row {
    let mut rows = budget::check(&budget::parse(line).unwrap(), now, before);
    assert_eq!(rows.len(), 1);
    rows.remove(0)
}

struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Place {
        let d = std::env::temp_dir().join(format!("kernel-budget-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Place(d)
    }

    fn write(&self, name: &str, text: &str) -> String {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p.display().to_string()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_build_within_its_budget_passes_with_the_margin() {
    let now = v1();
    let r = row("FLASH used <= 480 KiB", &now, None);
    assert_eq!(r.word(), "PASS");
    let r = row("FLASH used <= 600 B", &now, None);
    assert_eq!((r.word(), r.verdict.found.as_str(), r.note.as_str()), ("PASS", "507 B", "93 B to spare"));
}

#[test]
fn at_most_holds_up_to_the_limit_and_fails_past_it() {
    let now = v1();
    // FLASH is 507 B in this build, so a limit of 500 B is crossed by 7 B.
    let r = row("FLASH used <= 500 B", &now, None);
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "over by 7 B"));
    // The limit itself is allowed.
    let r = row("FLASH used <= 507 B", &now, None);
    assert_eq!((r.word(), r.note.as_str()), ("PASS", "exactly at the limit"));
    // At least: 507 B reach 500 B, and are 7 B short of 600 B.
    assert_eq!(row("FLASH used >= 500 B", &now, None).word(), "PASS");
    let r = row("FLASH used >= 600 B", &now, None);
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "short by 93 B"));
    // The sign as typed in a document works too.
    assert_eq!(row("FLASH used \u{2264} 600 B", &now, None).word(), "PASS");
}

#[test]
fn a_part_of_a_region_is_a_part_of_its_size_in_the_map() {
    let now = v1();
    // RAM: 1344 B of 8192 B is 16.40625 %.
    let r = row("RAM used <= 16 %", &now, None);
    assert_eq!((r.word(), r.verdict.found.as_str(), r.note.as_str()), ("FAIL", "16.41 % of 8 KiB (8192 B)", "over by 0.41 points of the memory"));
    let r = row("RAM used <= 17 %", &now, None);
    assert_eq!((r.word(), r.note.as_str()), ("PASS", "0.59 points of the memory to spare"));
}

#[test]
fn free_is_the_size_of_the_region_less_what_is_used() {
    let now = v1();
    // 8192 B less 1344 B leave 6848 B. 8 KiB free is 1344 B short, and 6 KiB (6144 B) leaves 704 B to spare.
    let r = row("RAM free >= 8 KiB", &now, None);
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "short by 1.31 KiB (1344 B)"));
    let r = row("RAM free >= 6 KiB", &now, None);
    assert_eq!((r.word(), r.note.as_str()), ("PASS", "704 B to spare"));
    assert_eq!(row("RAM free >= 50 %", &now, None).word(), "PASS");
}

#[test]
fn a_section_is_held_by_its_size() {
    let now = v1();
    // .bss is 256 B: 200 B is crossed by 56 B.
    let r = row(".bss <= 200 B", &now, None);
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "over by 56 B"));
    assert_eq!(row(".bss <= 20 KiB", &now, None).word(), "PASS");
}

#[test]
fn a_line_that_cannot_be_checked_is_never_a_pass() {
    let (with_map, alone) = (v1(), read("lld-arm-v1.elf", None));
    // A section that is not in the ELF.
    let r = row(".nope <= 1 KiB", &with_map, None);
    assert_eq!(r.word(), "Not checked");
    assert!(r.note.contains("no section .nope in gnu-i386-v1.elf"), "{}", r.note);
    assert!(r.verdict.value.is_none());
    // A memory that the map does not name.
    let r = row("EXTRA used <= 1 KiB", &with_map, None);
    assert_eq!(r.word(), "Not checked");
    assert!(r.note.contains("The map names FLASH, RAM") || r.note.contains("is not a memory in the map"), "{}", r.note);
    // No map: the size of a memory is not stated, and nothing is guessed.
    for line in ["RAM free >= 1 KiB", "RAM used <= 50 %", "EXTRA used <= 1 KiB"] {
        let r = row(line, &alone, None);
        assert_eq!(r.word(), "Not checked", "{line}");
        assert!(r.note.contains("no map file was given"), "{line}: {}", r.note);
    }
    // A map of lld names no memories.
    let r = row("RAM free >= 1 KiB", &read("lld-arm-v1.elf", Some("lld-arm-v1.map")), None);
    assert_eq!(r.word(), "Not checked");
    assert!(r.note.contains("does not name its memories"), "{}", r.note);
    // What the ELF alone can say is checked: flash, RAM and a section (.bss is 204 B in this build).
    assert_eq!(row("FLASH used <= 1 MiB", &alone, None).word(), "PASS");
    let r = row(".bss <= 300 B", &alone, None);
    assert_eq!((r.word(), r.note.as_str()), ("PASS", "96 B to spare"));
}

#[test]
fn growth_is_held_against_the_build_before() {
    let (before, now) = (v1(), v2());
    // v2 is 21 B smaller in flash and 192 B larger in RAM than v1.
    let r = row("grow RAM <= 100 B", &now, Some(&before));
    assert_eq!((r.word(), r.verdict.found.as_str(), r.note.as_str()), ("FAIL", "+192 B since the build before", "over by 92 B"));
    assert_eq!(row("grow RAM <= 192 B", &now, Some(&before)).note, "exactly at the limit");
    let r = row("grow FLASH <= 0 B", &now, Some(&before));
    assert_eq!((r.word(), r.verdict.found.as_str(), r.note.as_str()), ("PASS", "-21 B since the build before", "21 B to spare"));
    // A build that must get smaller.
    assert_eq!(row("grow FLASH <= -10 B", &now, Some(&before)).word(), "PASS");
    let r = row("grow FLASH <= -30 B", &now, Some(&before));
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "over by 9 B"));
}

#[test]
fn growth_without_a_build_before_is_not_checked() {
    let now = v2();
    let r = row("grow RAM <= 1 MiB", &now, None);
    assert_eq!(r.word(), "Not checked");
    assert!(r.note.contains("no earlier build"), "{}", r.note);
    // Growth is counted for flash and RAM.
    let r = row("grow CCM <= 1 KiB", &now, Some(&v1()));
    assert_eq!(r.word(), "Not checked");
    assert!(r.note.contains("FLASH and RAM only"), "{}", r.note);
}

#[test]
fn a_number_without_a_unit_is_refused() {
    let e = budget::parse("FLASH used <= 480").unwrap_err();
    assert!(e.contains("line 1") && e.contains("has no unit"), "{e}");
    // The second line is the one at fault.
    let e = budget::parse("# budget\nFLASH used <= 480 KiB\nRAM used <= 90\n").unwrap_err();
    assert!(e.starts_with("line 3,") && e.contains("has no unit"), "{e}");
    // KB, Kb and kib are no units here: a guess between 1000 and 1024 is never made.
    for unit in ["KB", "Kb", "kib", "K", "GiB"] {
        let e = budget::parse(&format!("FLASH used <= 5 {unit}")).unwrap_err();
        assert!(e.contains("is not one of B, KiB, MiB, kB, MB or %"), "{unit}: {e}");
    }
    assert!(budget::parse("FLASH used <= 1,5 KiB").unwrap_err().contains("comma"));
    assert!(budget::parse(".bss <= 5 %").unwrap_err().contains("% is a part of the size of a memory"));
    assert!(budget::parse("grow RAM <= 5 %").is_err());
    assert!(budget::parse("FLASH used < 5 KiB").unwrap_err().contains("use <= or >="));
    assert!(budget::parse("FLASH <= 5 KiB").unwrap_err().contains("write what is measured"));
    assert!(budget::parse("# only a title\n\n").unwrap_err().contains("has no limits"));
    // Every bad line is named, none is lost.
    let e = budget::parse("FLASH used <= 1\nRAM used <= 2\n").unwrap_err();
    assert!(e.contains("line 1") && e.contains("line 2"), "{e}");
    assert_eq!(budget::parse("# Firmware\nFLASH used <= 480 KiB\n\nRAM used <= 90 %\n.bss <= 20 KiB\ngrow FLASH <= 2 KiB\nRAM free >= 8 KiB\n").unwrap().len(), 5);
}

#[test]
fn a_kib_is_1024_and_a_kb_is_1000() {
    let now = v1();
    // FLASH is 507 B: 0.5 KiB is 512 B and holds, 0.5 kB is 500 B and does not.
    let r = row("FLASH used <= 0.5 KiB", &now, None);
    assert_eq!((r.word(), r.note.as_str()), ("PASS", "5 B to spare"));
    let r = row("FLASH used <= 0.5 kB", &now, None);
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "over by 7 B"));
    // RAM is 1344 B: 1 KiB (1024 B) is crossed by 320 B, and 1 kB (1000 B) by 344 B.
    assert_eq!(row("RAM used <= 1 KiB", &now, None).note, "over by 320 B");
    assert_eq!(row("RAM used <= 1 kB", &now, None).note, "over by 344 B");
    // And a bigger one: 1 MiB is 1048576 B, 1 MB is 1000000 B.
    assert_eq!(row("grow RAM <= 1 MiB", &v2(), Some(&now)).note, "1023.81 KiB (1048384 B) to spare");
    assert_eq!(row("grow RAM <= 1 MB", &v2(), Some(&now)).note, "976.38 KiB (999808 B) to spare");
}

#[test]
fn the_worst_margin_comes_first() {
    let now = v1();
    let text = "FLASH used <= 600 B\nRAM used <= 17 %\n.nope <= 1 KiB\n.bss <= 200 B\nFLASH used <= 500 B\n";
    let rows = budget::check(&budget::parse(text).unwrap(), &now, None);
    // Failed first, the furthest over first: .bss is 28 % over its limit, FLASH 1.4 %. Then what was not checked, then what
    // passed, the closest to its limit first: RAM has 3.5 % to spare, FLASH 15.5 %.
    let order: Vec<(&str, &str)> = rows.iter().map(|r| (r.word(), r.rule.text.as_str())).collect();
    assert_eq!(order, [("FAIL", ".bss <= 200 B"), ("FAIL", "FLASH used <= 500 B"), ("Not checked", ".nope <= 1 KiB"), ("PASS", "RAM used <= 17 %"), ("PASS", "FLASH used <= 600 B")]);
    let rep = budget::report(&rows);
    let said = rep.result();
    assert!(said.starts_with("2 FAILED: .bss; FLASH used.") && said.contains("1 Not checked: .nope.") && said.ends_with("2 PASS."), "{said}");
    assert_eq!(rep.exit_code(), 3);
}

#[test]
fn the_report_ends_with_the_numbers_of_every_command() {
    let now = v1();
    let code = |t: &str| budget::report(&budget::check(&budget::parse(t).unwrap(), &now, None)).exit_code();
    assert_eq!(code("FLASH used <= 600 B\n.bss <= 300 B"), 0);
    assert_eq!(code("FLASH used <= 600 B\n.nope <= 300 B"), 5);
    assert_eq!(code(".nope <= 300 B\nFLASH used <= 500 B"), 3);
    let rep = budget::report(&budget::check(&budget::parse("FLASH used <= 600 B\n.bss <= 300 B").unwrap(), &now, None));
    assert_eq!(rep.result(), "All 2 checks PASS.");
}

#[test]
fn a_project_has_its_budget_in_its_top_folder() {
    let p = Place::new("project");
    let now = v1();
    assert!(budget::of_project(&p.0, &now, None).is_none(), "no file, no budget");
    p.write(budget::FILE, "FLASH used <= 500 B\nRAM used <= 90 %\n");
    let rows = budget::of_project(&p.0, &now, None).unwrap().unwrap();
    assert_eq!(rows.iter().map(|r| r.word()).collect::<Vec<_>>(), ["FAIL", "PASS"]);
    p.write(budget::FILE, "FLASH used <= 500\n");
    assert!(budget::of_project(&p.0, &now, None).unwrap().unwrap_err().contains("has no unit"));
    // One that is there and is no text is not "no budget".
    std::fs::write(p.0.join(budget::FILE), b"FLASH used <= 500 B \xff\n").unwrap();
    assert!(budget::of_project(&p.0, &now, None).unwrap().unwrap_err().contains("cannot be read"));
}

fn run(p: &Place, budget_text: &str, rest: &[&str]) -> (String, String, i32) {
    let file = p.write("size-budget.txt", budget_text);
    let mut args: Vec<String> = vec![data("gnu-i386-v1.elf").display().to_string()];
    args.extend(["--budget".to_string(), file]);
    args.extend(rest.iter().map(|s| s.to_string()));
    budget::cli(&args)
}

/// The map of v1 beside the ELF of v2: its .text and .bss have other sizes. What only the ELF says is still judged.
#[test]
fn a_map_of_another_build_judges_no_memory() {
    let p = Place::new("old-map");
    let budget = p.write("b.txt", "FLASH used <= 90 %\nRAM used <= 8 KiB\nRAM free >= 1 KiB\n.bss <= 1 KiB\n");
    let go = |map: &str| budget::cli(&[data("gnu-i386-v2.elf").display().to_string(), "--map".into(), data(map).display().to_string(), "--budget".into(), budget.clone()]);
    let (out, _, code) = go("gnu-i386-v1.map");
    assert_eq!(code, 5, "{out}");
    let of = |word: &str| out.lines().filter(|l| l.starts_with(word)).count();
    assert_eq!((of("Not checked "), of("PASS ")), (3, 1), "{out}");
    assert!(out.contains("The map does not fit this ELF"), "{out}");
    assert_eq!(go("gnu-i386-v2.map").2, 0);
}

#[test]
fn the_command_ends_with_0_3_5_or_2() {
    let p = Place::new("cli");
    let map = data("gnu-i386-v1.map").display().to_string();
    let with_map = ["--map", map.as_str()];
    // 0: every line passes.
    let (out, err, code) = run(&p, "FLASH used <= 480 KiB\n.bss <= 20 KiB\n", &with_map);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.contains("All 2 checks PASS.") && out.contains("KiB and MiB are 1024 bytes, kB and MB are 1000 bytes"), "{out}");
    // 3: one fails, and the output says by how much.
    let (out, _, code) = run(&p, "FLASH used <= 500 B\n.bss <= 20 KiB\n", &with_map);
    assert_eq!(code, 3);
    assert!(out.contains("FAIL") && out.contains("FLASH used <= 500 B: 507 B. Over by 7 B") && out.contains("1 FAILED: FLASH used."), "{out}");
    // 5: one was not checked (no map was given).
    let (out, _, code) = run(&p, "FLASH used <= 480 KiB\nRAM free >= 1 KiB\n", &[]);
    assert_eq!(code, 5);
    assert!(out.contains("Not checked") && out.contains("no map file was given"), "{out}");
    // A failure comes before a line not checked.
    assert_eq!(run(&p, "RAM free >= 1 KiB\nFLASH used <= 1 B\n", &[]).2, 3);
    // 2: bad input, and nothing is printed as a result.
    let (out, err, code) = run(&p, "FLASH used <= 480\n", &with_map);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(err.contains("has no unit") && err.contains("line 1"), "{err}");
    assert_eq!(run(&p, "FLASH used <= 1 KiB\n", &["--nope"]).2, 2);
    assert_eq!(run(&p, "FLASH used <= 1 KiB\n", &["--map"]).2, 2);
    assert_eq!(run(&p, "FLASH used <= 1 KiB\n", &["--map", "/no/such/file.map"]).2, 2);
    // No ELF, an ELF that is none, and a budget that is not there.
    assert_eq!(budget::cli(&[]).2, 2);
    let not_elf = p.write("not.elf", "this is no ELF");
    assert_eq!(budget::cli(&[not_elf.clone(), "--budget".into(), p.write("b.txt", "FLASH used <= 1 KiB")]).2, 2);
    let (_, err, code) = budget::cli(&[data("gnu-i386-v1.elf").display().to_string(), "--budget".into(), p.0.join("missing.txt").display().to_string()]);
    assert_eq!(code, 2);
    assert!(err.contains("cannot be read"), "{err}");
}

#[test]
fn the_command_compares_with_a_build_before_and_speaks_json() {
    let p = Place::new("cli-before");
    let before = data("gnu-i386-v1.elf").display().to_string();
    let after = data("gnu-i386-v2.elf").display().to_string();
    let file = p.write("b.txt", "grow RAM <= 100 B\ngrow FLASH <= 0 B\n");
    let (out, _, code) = budget::cli(&[after.clone(), "--budget".into(), file.clone(), "--before".into(), before]);
    assert_eq!(code, 3);
    assert!(out.contains("Over by 92 B"), "{out}");
    // Without it, the same lines are not checked.
    let (out, _, code) = budget::cli(&[after.clone(), "--budget".into(), file.clone(), "--json".into()]);
    assert_eq!(code, 5);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["exit"], 5);
    assert_eq!(v["rows"].as_array().unwrap().len(), 2);
    assert!(v["rows"].as_array().unwrap().iter().all(|r| r["answer"] == "Not checked" && r["note"].as_str().unwrap().contains("no earlier build")));
}

/// The map of the same code linked at 0x09000000: every size agrees and nothing of this ELF lies in its FLASH, which would then
/// be used by 0 B. With its own map 507 B are used.
#[test]
fn a_map_of_the_same_sizes_at_other_addresses_is_not_checked() {
    let p = Place::new("moved");
    let map = std::fs::read_to_string(data("gnu-i386-v1.map")).unwrap();
    let there = map.replace("0x0800", "0x0900");
    assert!(there.contains("FLASH            0x09000000"), "the line of the FLASH was not moved");
    let file = p.write("there.map", &there);
    let now = size::read_files(&data("gnu-i386-v1.elf"), Some(Path::new(&file)), None, "").unwrap();
    for line in ["FLASH used <= 10 KiB", "FLASH free >= 1 KiB"] {
        let r = row(line, &now, None);
        assert_eq!(r.word(), "Not checked", "{r:?}");
        assert!(r.note.contains("the map does not fit this ELF"), "{}", r.note);
    }
    let r = row("FLASH used <= 10 KiB", &v1(), None);
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(507.)));
}

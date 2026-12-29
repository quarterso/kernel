//! A release gate (release-gate.txt) held against the final image.
//!
//! Real files, with what `nm`, `objdump -h` and `shasum -a 256` said of them on 20 December 2026:
//! - crash-sample/thermometer.elf (3712 B, Arm, clang): SHA-256 f584a011...e7e, build ID 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c,
//!   symbols Fault_Handler, Reset_Handler, VECTORS, show_all, shown, temperature and BOARD, ten sections whose names start with
//!   .debug (loclists, abbrev, info, rnglists, str_offsets, str, addr, frame, line, line_str).
//! - tests/crash/stripped.elf (656 B): no .symtab, no debug sections, no build ID, SHA-256 1e2410ff...f1c.
//! - tests/crash/names.elf (628 B): symbols ADC_Handler, Default_Handler, Reset_Handler, SysTick_Handler, WDT_Handler and main;
//!   no debug sections.
//! The small ELF files below are made here, with the contents that their tests say.

use std::path::{Path, PathBuf};

use kernel::gate::{self, Image, Row};

const THERMOMETER_SHA: &str = "f584a01165f007051595bf7f1f4645d040ebb9eb9eb7ec56f460cd1960cb9e7e";
const THERMOMETER_ID: &str = "5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c";
const STRIPPED_SHA: &str = "1e2410ff98a03739841ab8d57e73e7ef966bd61820f1c9f4de9a84fd4befcf1c";

fn file(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn real(rel: &str) -> Image {
    Image::open(&file(rel)).unwrap()
}

/// The one line of a gate, held against an image.
fn row(line: &str, img: &Image) -> Row {
    let mut rows = gate::check(&gate::parse(line).unwrap(), img);
    assert_eq!(rows.len(), 1);
    rows.remove(0)
}

fn words(line: &str, img: &Image) -> (&'static str, String) {
    let r = row(line, img);
    (r.word(), r.note)
}

// ---- small ELF files with known contents -------------------------------------------------------------------------------

struct Made {
    all: Vec<u8>,
    names: Vec<u8>,
    rows: Vec<[u32; 10]>,
}

const ALLOC: u32 = 2;
const EXEC: u32 = 4;

impl Made {
    fn new() -> Made {
        Made { all: vec![0; 52], names: vec![0], rows: vec![[0; 10]] }
    }

    /// A section. `says` is the size in the header when it is not the size of the data.
    fn add(&mut self, name: &str, kind: u32, flags: u32, data: &[u8], says: Option<usize>, link: u32, info: u32, entry: u32) {
        let at = self.names.len() as u32;
        self.names.extend(name.bytes());
        self.names.push(0);
        let offset = self.all.len() as u32;
        self.all.extend(data);
        self.rows.push([at, kind, flags, 0, offset, says.unwrap_or(data.len()) as u32, link, info, 1, entry]);
    }

    fn section(&mut self, name: &str, kind: u32, flags: u32, data: &[u8]) {
        self.add(name, kind, flags, data, None, 0, 0, 0);
    }

    fn symbols(&mut self, names: &[&str]) {
        let (mut strings, mut table) = (vec![0u8], vec![0u8; 16]);
        for (i, n) in names.iter().enumerate() {
            let at = strings.len() as u32;
            strings.extend(n.bytes());
            strings.push(0);
            for v in [at, 0x100 + 4 * i as u32, 4] {
                table.extend(v.to_le_bytes());
            }
            // A global function, in section 1.
            table.extend([0x12, 0]);
            table.extend(1u16.to_le_bytes());
        }
        let strtab = self.rows.len() as u32 + 1;
        self.add(".symtab", 2, 0, &table, None, strtab, 1, 16);
        self.section(".strtab", 3, 0, &strings);
    }

    fn build_id(&mut self, id: &[u8]) {
        let mut note = vec![];
        for v in [4u32, id.len() as u32, 3] {
            note.extend(v.to_le_bytes());
        }
        note.extend(b"GNU\0");
        note.extend(id);
        self.section(".note.gnu.build-id", 7, ALLOC, &note);
    }

    fn finish(mut self) -> Vec<u8> {
        let at = self.names.len() as u32;
        self.names.extend(b".shstrtab\0");
        let (offset, names) = (self.all.len() as u32, self.names.clone());
        self.all.extend(&names);
        self.rows.push([at, 3, 0, 0, offset, names.len() as u32, 0, 0, 1, 0]);
        let (table, count) = (self.all.len() as u32, self.rows.len() as u16);
        for row in &self.rows {
            for v in row {
                self.all.extend(v.to_le_bytes());
            }
        }
        let mut head = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
        head.extend([2u16.to_le_bytes(), 0x28u16.to_le_bytes()].concat());
        for v in [1u32, 0, 0, table, 0] {
            head.extend(v.to_le_bytes());
        }
        for v in [52u16, 32, 0, 40, count, count - 1] {
            head.extend(v.to_le_bytes());
        }
        assert_eq!(head.len(), 52);
        self.all[..52].copy_from_slice(&head);
        self.all
    }
}

fn made(f: impl FnOnce(&mut Made)) -> Image {
    let mut m = Made::new();
    // Section 1, the one that the symbols are in.
    m.section(".text", 1, ALLOC | EXEC, b"fw 1.4.2\0DEBUG BUILD\0code");
    f(&mut m);
    Image::read("made.elf", m.finish()).unwrap()
}

// ---- strings --------------------------------------------------------------------------------------------------------

#[test]
fn a_text_is_looked_for_in_what_the_chip_is_loaded_with() {
    let img = made(|m| {
        m.section(".rodata", 1, ALLOC, b"serial 0042\0DEBUG BUILD");
        // Not loaded: a comment and the symbol names do not ship, so they are not searched.
        m.section(".comment", 1, 0, b"only in the comment");
        m.symbols(&["only_in_a_name"]);
    });
    assert_eq!(words("string \"fw 1.4.2\" present", &img), ("PASS", "found".into()));
    assert_eq!(row("string \"fw 1.4.2\" present", &img).verdict.found, "in .text");
    // "DEBUG BUILD" is in two loaded sections: both are named, and the margin is two too many.
    let r = row("string \"DEBUG BUILD\" absent", &img);
    assert_eq!((r.word(), r.note.as_str(), r.verdict.found.as_str(), r.verdict.value), ("FAIL", "2 found, none allowed", "in .text, in .rodata", Some(2.)));
    assert_eq!(r.verdict.margin().unwrap().amount, -2.);
    assert_eq!(words("string \"never there\" absent", &img).0, "PASS");
    assert_eq!(words("string \"only in the comment\" absent", &img).0, "PASS");
    assert_eq!(words("string only_in_a_name absent", &img).0, "PASS");
    let r = row("string \"serial 9999\" present", &img);
    assert_eq!((r.word(), r.verdict.found.as_str()), ("FAIL", "none"));
    assert!(r.note.starts_with("missing: not among the"), "{}", r.note);
    assert_eq!(r.verdict.margin().unwrap().amount, -1.);
}

#[test]
fn a_text_in_a_section_that_is_cut_off_is_never_shown_to_be_gone() {
    // .rodata says it has 10000 bytes, and the file ends long before that.
    let img = made(|m| m.add(".rodata", 1, ALLOC, b"short", Some(10_000), 0, 0, 0));
    let r = row("string \"secret key\" absent", &img);
    assert_eq!(r.word(), "Not checked");
    assert!(r.note.contains(".rodata") && r.note.contains("cut off"), "{}", r.note);
    assert!(r.verdict.value.is_none() && r.verdict.margin().is_none());
    // What is found in the part that is there stays found.
    assert_eq!(words("string \"fw 1.4.2\" present", &img).0, "PASS");
    assert_eq!(words("string \"DEBUG BUILD\" absent", &img).0, "FAIL");
    // Wanted and not found: the part that is cut off might hold it, so that is not a FAIL either.
    assert_eq!(words("string \"secret key\" present", &img).0, "Not checked");
}

// ---- symbols and sections -------------------------------------------------------------------------------------------

#[test]
fn a_name_is_found_with_stars_and_question_marks() {
    let img = made(|m| m.symbols(&["main", "test_key_a", "test_key_b", "Fault_Handler", "$t", "$d.1"]));
    let r = row("symbol *test_key* absent", &img);
    assert_eq!((r.word(), r.note.as_str(), r.verdict.found.as_str()), ("FAIL", "2 found, none allowed", "test_key_a, test_key_b"));
    assert_eq!(words("symbol test_key_c absent", &img).0, "PASS");
    assert_eq!(words("symbol Fault_Handler present", &img).0, "PASS");
    assert_eq!(words("symbol ?ain present", &img).0, "PASS");
    assert_eq!(words("symbol ??ain present", &img).0, "FAIL");
    assert_eq!(words("symbol Fault_* present", &img).0, "PASS");
    assert_eq!(words("symbol fault_handler present", &img).0, "FAIL");
    let r = row("symbol Watchdog_Init present", &img);
    assert_eq!((r.word(), r.verdict.found.as_str()), ("FAIL", "none"));
    assert!(r.note.contains("not among the 4 symbols"), "{}", r.note);
    // The marks of the Arm tools are no names.
    assert_eq!(words("symbol $* absent", &img).0, "PASS");
}

#[test]
fn a_stripped_file_cannot_show_a_name_to_be_gone() {
    // No symbol table at all.
    let img = made(|_| {});
    for line in ["symbol *test_key* absent", "symbol main present", "symbol main absent"] {
        let r = row(line, &img);
        assert_eq!(r.word(), "Not checked", "{line}");
        assert!(r.note.contains("stripped"), "{}", r.note);
        assert!(r.verdict.value.is_none() && r.verdict.margin().is_none(), "{line}");
    }
    // The real one, stripped by a tool.
    let real = real("tests/crash/stripped.elf");
    assert_eq!(words("symbol test_key absent", &real).0, "Not checked");
    // A symbol table that holds nothing is the same.
    let empty = made(|m| m.symbols(&[]));
    assert_eq!(words("symbol test_key absent", &empty).0, "Not checked");
    // What the file does say, it says.
    assert_eq!(words("section .debug_info absent", &real).0, "PASS");
}

#[test]
fn sections_are_asked_by_name_and_by_pattern() {
    let img = made(|m| {
        m.section(".debug_info", 1, 0, b"x");
        m.section(".debug_line", 1, 0, b"y");
    });
    let r = row("section .debug* absent", &img);
    assert_eq!((r.word(), r.verdict.found.as_str(), r.verdict.value), ("FAIL", ".debug_info, .debug_line", Some(2.)));
    assert_eq!(words("section .debug_info present", &img).0, "PASS");
    assert_eq!(words("section .rodata absent", &img).0, "PASS");
    assert_eq!(words("section .rodata present", &img).0, "FAIL");
    // The real thermometer carries ten sections of debug information.
    let t = real("crash-sample/thermometer.elf");
    let r = row("section .debug_* absent", &t);
    assert_eq!((r.word(), r.verdict.value), ("FAIL", Some(10.)));
    assert_eq!(r.verdict.margin().unwrap().amount, -10.);
    assert_eq!(words("section .debug_info present", &t).0, "PASS");
    assert_eq!(words("section .debug_* absent", &real("tests/crash/names.elf")).0, "PASS");
}

#[test]
fn a_file_with_no_section_table_cannot_be_asked_for_a_section() {
    // Only the 52 bytes of header: no sections at all.
    let mut all = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
    all.extend([2u16.to_le_bytes(), 0x28u16.to_le_bytes()].concat());
    for v in [1u32, 0, 0, 0, 0] {
        all.extend(v.to_le_bytes());
    }
    for v in [52u16, 32, 0, 40, 0, 0] {
        all.extend(v.to_le_bytes());
    }
    let img = Image::read("bare.elf", all).unwrap();
    let r = row("section .debug_info absent", &img);
    assert_eq!(r.word(), "Not checked");
    assert!(r.note.contains("no section table"), "{}", r.note);
    assert_eq!(words("string \"x\" absent", &img).0, "Not checked");
}

// ---- build ID and hash ----------------------------------------------------------------------------------------------

#[test]
fn a_build_id_is_there_or_is_not_and_is_the_one_in_the_gate() {
    let id: Vec<u8> = (1..=20).collect();
    let with = made(|m| m.build_id(&id));
    let without = made(|_| {});
    let hex = "0102030405060708090a0b0c0d0e0f1011121314";
    assert_eq!(with.build_id.as_deref(), Some(hex));
    assert_eq!(row("build-id present", &with).verdict.found, hex);
    assert_eq!(words("build-id present", &with).0, "PASS");
    assert_eq!(words("build-id absent", &with).0, "FAIL");
    let r = row("build-id present", &without);
    assert_eq!(r.word(), "FAIL");
    assert!(r.note.contains("--build-id"), "{}", r.note);
    assert_eq!(words("build-id absent", &without).0, "PASS");
    // Equal: capitals and colons as a tool prints them are the same ID.
    assert_eq!(words(&format!("build-id == {hex}"), &with).0, "PASS");
    assert_eq!(words("build-id == 01:02:03:04:05:06:07:08:09:0A:0B:0C:0D:0E:0F:10:11:12:13:14", &with).0, "PASS");
    let r = row("build-id == 0102030405060708090a0b0c0d0e0f10111213ff", &with);
    assert_eq!(r.word(), "FAIL");
    assert_eq!(r.note, format!("the build ID is {hex}, not 0102030405060708090a0b0c0d0e0f10111213ff"));
    // No ID cannot be the one that the gate names.
    let r = row(&format!("build-id == {hex}"), &without);
    assert_eq!((r.word(), r.verdict.found.as_str()), ("FAIL", "none"));
}

#[test]
fn the_real_thermometer_has_its_id_and_its_hash() {
    let t = real("crash-sample/thermometer.elf");
    assert_eq!((t.size, t.sha256.as_str(), t.build_id.as_deref()), (3712, THERMOMETER_SHA, Some(THERMOMETER_ID)));
    assert_eq!(words(&format!("sha256 == {THERMOMETER_SHA}"), &t).0, "PASS");
    assert_eq!(words(&format!("sha256 == {}", THERMOMETER_SHA.to_uppercase()), &t).0, "PASS");
    // One digit different is another file.
    let off = format!("{}0", &THERMOMETER_SHA[..63]);
    let r = row(&format!("sha256 == {off}"), &t);
    assert_eq!(r.word(), "FAIL");
    assert_eq!(r.note, format!("the SHA-256 is {THERMOMETER_SHA}, not {off}"));
    assert_eq!(words(&format!("build-id == {THERMOMETER_ID}"), &t).0, "PASS");
    for name in ["Fault_Handler", "Reset_Handler", "VECTORS", "show_all", "temperature"] {
        assert_eq!(words(&format!("symbol {name} present"), &t).0, "PASS", "{name}");
    }
    let s = real("tests/crash/stripped.elf");
    assert_eq!(s.sha256, STRIPPED_SHA);
    assert_eq!(words("build-id present", &s).0, "FAIL");
    // A file that changed by a single byte has another hash.
    let mut all = std::fs::read(file("crash-sample/thermometer.elf")).unwrap();
    all[100] ^= 1;
    let changed = Image::read("t.elf", all).unwrap();
    assert_eq!(words(&format!("sha256 == {THERMOMETER_SHA}"), &changed).0, "FAIL");
}

#[test]
fn the_record_lines_pin_the_image() {
    let t = real("crash-sample/thermometer.elf");
    assert_eq!(t.record(), vec![format!("build-id == {THERMOMETER_ID}"), format!("sha256 == {THERMOMETER_SHA}")]);
    // What it prints is a gate that its own image passes.
    let rules = gate::parse(&t.record().join("\n")).unwrap();
    assert!(gate::check(&rules, &t).iter().all(|r| r.word() == "PASS"));
    let s = real("tests/crash/stripped.elf");
    assert!(s.record()[0].starts_with("# this ELF has no build ID"), "{:?}", s.record());
    assert_eq!(s.record()[1], format!("sha256 == {STRIPPED_SHA}"));
}

// ---- the file, the words, the report -------------------------------------------------------------------------------

#[test]
fn a_line_that_cannot_be_read_refuses_the_whole_gate() {
    let bad = |t: &str| gate::parse(t).unwrap_err();
    assert!(bad("symbol main maybe").contains("line 1") && bad("symbol main maybe").contains("present or absent"));
    assert!(bad("# gate\nbuild-id present\nstring \"open absent").contains("line 3") && bad("string \"open absent").contains("quote"));
    assert!(bad("sha256 == abc").contains("has 3 hex digits"));
    assert!(bad(&format!("sha256 == {}zz", &STRIPPED_SHA[..62])).contains("not hexadecimal"));
    assert!(bad("build-id == abc").contains("whole bytes"));
    assert!(bad("build-id == ").contains("present or absent"));
    assert!(bad("symbol main").contains("write one of"));
    assert!(bad("flash <= 3 KiB").contains("write one of"));
    assert!(bad("string \"\" absent").contains("empty"));
    assert!(bad("# only a title\n\n").contains("has no rules"));
    // Every bad line is named, none is lost.
    let e = bad("symbol a maybe\nsection b maybe\n");
    assert!(e.contains("line 1") && e.contains("line 2"), "{e}");
    let ok = gate::parse("\u{feff}# Release gate\nBuild-ID present\n\nSYMBOL main PRESENT\nstring \"two words\" absent\nsection .debug* absent\n").unwrap();
    assert_eq!(ok.len(), 4);
}

#[test]
fn stars_and_question_marks() {
    for (p, s, yes) in [
        ("*", "", true),
        ("*", "anything", true),
        ("abc", "abc", true),
        ("abc", "abcd", false),
        ("a*c", "abbbc", true),
        ("a*c", "ac", true),
        ("a*c", "acb", false),
        ("*key*", "test_key_1", true),
        ("*key*", "tst_ke", false),
        ("a?c", "abc", true),
        ("a?c", "ac", false),
        ("**x", "yyx", true),
        ("a*b*c", "a1b2b3c", true),
        ("a*b*c", "a1b2b3", false),
    ] {
        assert_eq!(gate::glob(p, s), yes, "{p} on {s}");
    }
}

#[test]
fn what_failed_comes_first_and_the_words_are_the_reports() {
    let t = real("crash-sample/thermometer.elf");
    let gate_text = format!("symbol main present\nbuild-id present\nsection .debug_info absent\nsha256 == {THERMOMETER_SHA}\n");
    let rows = gate::check(&gate::parse(&gate_text).unwrap(), &t);
    let order: Vec<(&str, usize)> = rows.iter().map(|r| (r.word(), r.rule.line)).collect();
    // Failed (lines 1 and 3), then passed (lines 2 and 4), each in the order of the file.
    assert_eq!(order, vec![("FAIL", 1), ("FAIL", 3), ("PASS", 2), ("PASS", 4)]);
    let rep = gate::report(&rows);
    assert_eq!((rep.exit_code(), rep.title.as_str()), (3, "Release gate"));
    // Only passes: 0. A pass and an unchecked line: 5. A fail and an unchecked line: 3.
    let pass = gate::report(&gate::check(&gate::parse(&t.record().join("\n")).unwrap(), &t));
    assert_eq!(pass.exit_code(), 0);
    let stripped = real("tests/crash/stripped.elf");
    let open = gate::report(&gate::check(&gate::parse("section .debug_info absent\nsymbol main absent\n").unwrap(), &stripped));
    assert_eq!(open.exit_code(), 5);
    let mixed = gate::report(&gate::check(&gate::parse("symbol main absent\nbuild-id present\n").unwrap(), &stripped));
    assert_eq!(mixed.exit_code(), 3);
    // Not checked is never in the passed list.
    let rows = gate::check(&gate::parse("symbol main absent").unwrap(), &stripped);
    assert!(rows.iter().all(|r| r.word() != "PASS"));
}

#[test]
fn a_file_that_is_not_an_elf_is_refused_not_passed() {
    for bytes in [&b"hello"[..], b":020000040800F2\n:00000001FF\n", b""] {
        let e = Image::read("x.hex", bytes.to_vec()).unwrap_err();
        assert!(e.contains("not an ELF"), "{e}");
    }
    // A header that is cut off.
    let mut cut = std::fs::read(file("crash-sample/thermometer.elf")).unwrap();
    cut.truncate(30);
    assert!(Image::read("cut.elf", cut).unwrap_err().contains("could not be read"));
    assert!(Image::open(&file("tests/crash/no-such-file.elf")).unwrap_err().contains("does not open"));
    assert!(Image::open(&file("tests/crash")).unwrap_err().contains("not a file"));
}

#[test]
fn the_gate_of_a_project_is_read_with_its_build() {
    let dir = std::env::temp_dir().join(format!("kernel-gate-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let elf = file("crash-sample/thermometer.elf");
    // No file, no gate.
    assert!(gate::of_project(&dir, &elf).is_none());
    std::fs::write(dir.join(gate::FILE), "build-id present\nsymbol *test_key* absent\n").unwrap();
    let rows = gate::of_project(&dir, &elf).unwrap().unwrap();
    assert_eq!(rows.iter().map(Row::word).collect::<Vec<_>>(), vec!["PASS", "PASS"]);
    // A gate that cannot be read says so, and checks nothing.
    std::fs::write(dir.join(gate::FILE), "build-id perhaps\n").unwrap();
    assert!(gate::of_project(&dir, &elf).unwrap().unwrap_err().contains("line 1"));
    // A build that is not there is not a pass.
    std::fs::write(dir.join(gate::FILE), "build-id present\n").unwrap();
    assert!(gate::of_project(&dir, &dir.join("missing.elf")).unwrap().is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_damaged_build_id_note_is_not_taken_for_no_build_id() {
    // The note says that its description is 4 GB long.
    let mut note = vec![];
    for v in [4u32, 0xffff_fff0, 3] {
        note.extend(v.to_le_bytes());
    }
    note.extend(b"GNU\0");
    let img = made(|m| m.section(".note.gnu.build-id", 7, ALLOC, &note));
    for line in ["build-id present", "build-id absent", "build-id == 0102030405060708"] {
        let r = row(line, &img);
        assert_eq!(r.word(), "Not checked", "{line}");
        assert!(r.note.contains("damaged"), "{}", r.note);
    }
    // The rest of the gate still works.
    assert_eq!(words("section .text present", &img).0, "PASS");
}

// ---- the real ELF of arm-none-eabi-gcc 14.2 ----------------------------------------------------------------------------
//
// crash-sample/gcc-thermometer.elf (68160 B). Second programs, run on the Mac on 21 December 2026: `shasum -a 256` says
// aa3925a2...6ca1, `nm` lists Reset_Handler (08000000 T), read_sensor (08000014 T) and reading (08010024 B), `objdump -h`
// lists .text, .note.gnu.build-id and ten sections that are not loaded, .debug_info among them. The build ID is the one
// the serial monitor test names (b23555ba...30af); `readelf -n` is run in a test run the report.

const GCC_SHA: &str = "aa3925a2247452cb64916a599d8b727077951338e19bad74262a46938ca06ca1";
const GCC_ID: &str = "b23555ba5616de04312fa3bf7247b21894a430af";
const GCC: &str = "crash-sample/gcc-thermometer.elf";

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn the_real_arm_gcc_elf_has_the_hash_and_names_the_tools_say() {
    let g = real(GCC);
    assert_eq!((g.sha256.as_str(), g.build_id.as_deref()), (GCC_SHA, Some(GCC_ID)));
    for line in ["symbol Reset_Handler present", "symbol read_sensor present", "symbol *test_key* absent", "section .text present", "section .debug_info present", "string \"DEBUG BUILD\" absent"] {
        assert_eq!(words(line, &g).0, "PASS", "{line}");
    }
    // The planted mistakes: a name that is there, a name that is not, a hash one digit off.
    assert_eq!(words("symbol read_sensor absent", &g).0, "FAIL");
    assert_eq!(words("symbol main present", &g).0, "FAIL");
    assert_eq!(words(&format!("sha256 == {}0", &GCC_SHA[..63]), &g).0, "FAIL");
    assert_eq!(words(&format!("build-id == {}0", &GCC_ID[..39]), &g).0, "FAIL");
}

#[test]
fn the_sample_gate_passes_and_the_planted_gate_fails_in_the_command_line() {
    let (elf, ok, bad) = (file(GCC), file("crash-sample/release-gate.txt"), file("crash-sample/release-gate-planted.txt"));
    let run = |gate: &PathBuf| gate::cli(&args(&[elf.to_str().unwrap(), "--gate", gate.to_str().unwrap()]));
    let (out, err, code) = run(&ok);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert!(out.contains("PASS") && !out.contains("FAIL") && !out.contains("Not checked"), "{out}");
    let (out, _, code) = run(&bad);
    assert_eq!(code, 3, "{out}");
    assert!(out.lines().nth(1).unwrap().starts_with("FAIL"), "what failed comes first: {out}");
}

#[test]
fn a_stripped_file_is_not_checked_in_the_command_line_and_a_missing_one_is_refused() {
    let dir = std::env::temp_dir().join(format!("kernel-gate-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rules = dir.join("rules.txt");
    std::fs::write(&rules, "symbol *test_key* absent\n").unwrap();
    let stripped = file("tests/crash/stripped.elf");
    let (out, _, code) = gate::cli(&args(&[stripped.to_str().unwrap(), "--gate", rules.to_str().unwrap()]));
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("Not checked") && !out.contains("PASS"), "{out}");
    // A failure wins over a line not checked.
    std::fs::write(&rules, "symbol *test_key* absent\nbuild-id present\n").unwrap();
    let (out, _, code) = gate::cli(&args(&[stripped.to_str().unwrap(), "--gate", rules.to_str().unwrap()]));
    assert_eq!(code, 3, "{out}");
    // An ELF that is not there, a gate that is not there, a gate that cannot be read: refused, nothing printed as passed.
    for a in [args(&[dir.join("missing.elf").to_str().unwrap(), "--gate", rules.to_str().unwrap()]), args(&[stripped.to_str().unwrap(), "--gate", dir.join("none.txt").to_str().unwrap()])] {
        let (out, err, code) = gate::cli(&a);
        assert_eq!(code, 2);
        assert!(out.is_empty() && !err.is_empty() && !err.contains("PASS"), "{err}");
    }
    std::fs::write(&rules, "build-id perhaps\n").unwrap();
    let (out, _, code) = gate::cli(&args(&[file(GCC).to_str().unwrap(), "--gate", rules.to_str().unwrap()]));
    assert_eq!((code, out.as_str()), (2, ""));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_gate_file_that_is_there_and_cannot_be_read_is_an_error_not_no_gate() {
    let dir = std::env::temp_dir().join(format!("kernel-gate-dir-{}", std::process::id()));
    std::fs::create_dir_all(dir.join(gate::FILE)).unwrap();
    let r = gate::of_project(&dir, &file(GCC));
    assert!(matches!(r, Some(Err(ref e)) if e.contains(gate::FILE)), "{r:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- rows 121, 122 and 123: the header of the image, the checks before a release, and keeping what was released -------------

/// How many rows of the answer begin with this word (the line below them says "All 4 checks PASS." and does not count).
fn rows(out: &str, word: &str) -> usize {
    out.lines().filter(|l| l.starts_with(word)).count()
}

fn made_elf(f: impl FnOnce(&mut Made)) -> Vec<u8> {
    let mut m = Made::new();
    m.section(".text", 1, ALLOC | EXEC, b"fw 1.4.2\0code");
    f(&mut m);
    m.finish()
}

/// The command line `kernel-cli gate`, on the bytes of an ELF made here and the text of a gate.
fn gate_on(elf: &[u8], rules: &str, tag: &str) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!("kernel-gate-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (e, g) = (dir.join("fw.elf"), dir.join("release-gate.txt"));
    std::fs::write(&e, elf).unwrap();
    std::fs::write(&g, rules).unwrap();
    let (out, err, code) = gate::cli(&args(&[e.to_str().unwrap(), "--gate", g.to_str().unwrap()]));
    let _ = std::fs::remove_dir_all(&dir);
    (code, out, err)
}

// ---- which commit the build was made from ----------------------------------------------------------------------------------

/// Git in a folder, with no settings of the person who runs the test. What it prints, without the line end.
fn git(dir: &Path, args: &[&str]) -> String {
    let nothing = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = std::process::Command::new("git").current_dir(dir).args(["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"]).args(args)
        .env("GIT_CONFIG_GLOBAL", nothing).env("GIT_CONFIG_NOSYSTEM", "1").output().expect("git starts");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A project with two commits and a gate that the image holds. The commits' names are what Git itself prints: the first one,
/// and the second, which is checked out.
fn project_of_two(tag: &str) -> (PathBuf, String, String) {
    let dir = std::env::temp_dir().join(format!("kernel-gate-commit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    let mut ids = vec![];
    for text in ["int speed = 1;\n", "int speed = 2;\n"] {
        std::fs::write(dir.join("main.c"), text).unwrap();
        std::fs::write(dir.join(gate::FILE), "string \"fw 1.4.2\" present\n").unwrap();
        git(&dir, &["add", "main.c", gate::FILE]);
        git(&dir, &["commit", "-q", "-m", "speed"]);
        ids.push(git(&dir, &["rev-parse", "HEAD"]));
    }
    let newer = ids.pop().unwrap();
    (dir, ids.pop().unwrap(), newer)
}

/// The gate of the project on a firmware with this text among its constants.
fn gate_with(dir: &Path, text: &str) -> (i32, String) {
    let elf = dir.join("fw.elf");
    std::fs::write(&elf, made_elf(|m| m.section(".rodata", 1, ALLOC, format!("start\0{text}\0end").as_bytes()))).unwrap();
    let (out, err, code) = gate::cli(&args(&[elf.to_str().unwrap(), "--gate", dir.join(gate::FILE).to_str().unwrap()]));
    assert!(err.is_empty(), "{err}");
    (code, out)
}

/// Every rule of the gate holds in each of these. A build of the commit before got exit 0 as well.
#[test]
fn a_build_of_a_different_commit_than_the_one_checked_out_is_not_checked() {
    let (dir, older, newer) = project_of_two("older");
    // As git describe --long writes it, as git rev-parse writes it, and as git rev-parse --short does.
    for text in [format!("v1.0-1-g{}", &older[..7]), older.clone(), format!("build {} of main", &older[..10])] {
        let (code, out) = gate_with(&dir, &text);
        assert_eq!((code, rows(&out, "Not checked"), rows(&out, "PASS")), (5, 1, 1), "{text}: {out}");
        assert!(out.contains(&format!("The build names commit {}, and commit {} is checked out", &older[..12], &newer[..12])), "both are named: {out}");
    }
    // The same build is right when its commit is checked out.
    git(&dir, &["checkout", "-q", &older]);
    let (code, out) = gate_with(&dir, &format!("v1.0-1-g{}", &older[..7]));
    assert_eq!((code, rows(&out, "Not checked")), (0, 0), "{out}");
    assert!(out.contains(&format!("Commit: the build names {}, which is checked out.", &older[..12])), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_build_with_changes_that_were_not_committed_is_not_checked() {
    let (dir, _, newer) = project_of_two("dirty");
    for text in [format!("v1.0-1-g{}-dirty", &newer[..7]), format!("{}+dirty", &newer[..10])] {
        let (code, out) = gate_with(&dir, &text);
        assert_eq!((code, rows(&out, "Not checked")), (5, 1), "{text}: {out}");
        assert!(out.contains("with uncommitted changes (dirty)") && out.contains(&newer[..12]), "{out}");
    }
    let clean = format!("v1.0-1-g{}", &newer[..7]);
    assert_eq!(gate_with(&dir, &clean).0, 0);
    // The build names the right commit, and the files are not those of that commit any more.
    std::fs::write(dir.join("main.c"), "int speed = 3;\n").unwrap();
    let (code, out) = gate_with(&dir, &clean);
    assert_eq!((code, rows(&out, "Not checked")), (5, 1), "{out}");
    assert!(out.contains("checked out with uncommitted changes"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_build_that_names_no_commit_says_that_it_is_not_known() {
    let (dir, older, newer) = project_of_two("none");
    // No name, a name that no commit here has (its last digit is changed, so a library's name for all that can be known), and
    // the right digits inside a longer word, which are no name.
    let last = if newer.ends_with('0') { "1" } else { "0" };
    for text in ["fw".to_string(), format!("{}{last}", &newer[..39]), format!("x{newer}"), format!("{older}zz")] {
        let (code, out) = gate_with(&dir, &text);
        assert_eq!((code, rows(&out, "Not checked")), (0, 0), "{text}: {out}");
        assert!(out.contains("Commit: not known which one the build was made from. It names no commit of this repository."), "{text}: {out}");
    }
    // With a rule for it the same is Not checked, and with the right name it passes.
    std::fs::write(dir.join(gate::FILE), "commit checked-out\n").unwrap();
    git(&dir, &["commit", "-q", "-a", "-m", "gate"]);
    let (code, out) = gate_with(&dir, "fw");
    assert_eq!((code, rows(&out, "Not checked")), (5, 1), "{out}");
    let now = git(&dir, &["rev-parse", "HEAD"]);
    let (code, out) = gate_with(&dir, &now);
    assert_eq!((code, rows(&out, "PASS")), (0, 1), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The descriptor of an ESP-IDF application, laid out as in its documentation (esp_app_desc_t): the magic word 0xABCD5432, the
/// secure version, two spare words, and then the version in 32 bytes. That version is the project's own, so it counts too when
/// its commit is not in this repository, and when it is only a tag.
#[test]
fn the_version_of_an_esp_idf_application_names_its_commit() {
    let (dir, older, newer) = project_of_two("esp");
    git(&dir, &["tag", "v1.0", &older]);
    git(&dir, &["tag", "v1.1", &newer]);
    let elf = dir.join("fw.elf");
    let run = |version: &str| {
        let mut desc = 0xABCD_5432u32.to_le_bytes().to_vec();
        desc.extend([0; 12]);
        desc.extend(version.as_bytes());
        desc.resize(256, 0);
        std::fs::write(&elf, made_elf(|m| m.section(".flash.appdesc", 1, ALLOC, &desc))).unwrap();
        let (out, _, code) = gate::cli(&args(&[elf.to_str().unwrap(), "--gate", dir.join(gate::FILE).to_str().unwrap()]));
        (code, out)
    };
    let (code, out) = run("v1.0");
    assert!(code == 5 && out.contains(&older[..12]) && out.contains(&newer[..12]), "{out}");
    assert_eq!(run("v1.1").0, 0);
    assert_eq!(run("v1.1-dirty").0, 5);
    let (code, out) = run("v1.0-3-g0123456");
    assert!(code == 5 && out.contains("commit 0123456, and"), "{out}");
    let (code, out) = run("1.4.2");
    assert!(code == 0 && out.contains("Commit: not known"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same project with this rule, committed: a build of it has to name its commit. Gives that commit.
fn with_the_rule(dir: &Path) -> String {
    std::fs::write(dir.join(gate::FILE), "commit checked-out\n").unwrap();
    git(dir, &["commit", "-q", "-a", "-m", "gate"]);
    git(dir, &["rev-parse", "HEAD"])
}

/// "-modified" is what the git-version crate writes for changes that were not committed, and a "+" is another common sign.
/// Both were read as a build of the commit itself.
#[test]
fn other_words_for_changes_that_were_not_committed_count_too() {
    let (dir, ..) = project_of_two("modified");
    let now = with_the_rule(&dir);
    for text in [format!("fw {}-modified", &now[..7]), format!("v1.0-1-g{}-modified", &now[..7]), format!("{}+", &now[..7])] {
        let (code, out) = gate_with(&dir, &text);
        assert_eq!((code, rows(&out, "Not checked")), (5, 1), "{text}: {out}");
        assert!(out.contains("with uncommitted changes"), "{text}: {out}");
    }
    // Behind this "+" stands the number of a build, which says nothing of changes.
    let (code, out) = gate_with(&dir, &format!("{}+build5", &now[..7]));
    assert_eq!((code, rows(&out, "PASS")), (0, 1), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The status of the project does not go into a submodule, so an edit there was not seen.
#[test]
fn a_change_inside_a_submodule_is_a_change_that_was_not_committed() {
    let (dir, ..) = project_of_two("submodule");
    let (lib, ..) = project_of_two("submodule-lib");
    let from = lib.to_str().unwrap().replace('\\', "/");
    git(&dir, &["-c", "protocol.file.allow=always", "submodule", "--quiet", "add", &from, "vendor/hal"]);
    let now = with_the_rule(&dir);
    let (code, out) = gate_with(&dir, &now[..7]);
    assert_eq!((code, rows(&out, "PASS")), (0, 1), "nothing was changed: {out}");
    std::fs::write(dir.join("vendor/hal/main.c"), "int speed = 2000;\n").unwrap();
    let (code, out) = gate_with(&dir, &now[..7]);
    assert_eq!((code, rows(&out, "Not checked")), (5, 1), "{out}");
    assert!(out.contains("with uncommitted changes in the submodule vendor/hal"), "{out}");
    // Not checked out, as after a clone without --recurse-submodules: nothing there can be changed.
    git(&dir, &["submodule", "--quiet", "deinit", "-f", "vendor/hal"]);
    let (code, out) = gate_with(&dir, &now[..7]);
    assert_eq!((code, rows(&out, "PASS")), (0, 1), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&lib);
}

/// A CI job often has only the last commit. A build of the one before it was said to name no commit of this repository.
#[test]
fn a_shallow_clone_is_named_as_the_reason_that_a_commit_is_not_known() {
    let (dir, older, newer) = project_of_two("deep");
    let clone = std::env::temp_dir().join(format!("kernel-gate-commit-shallow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&clone);
    let path = dir.to_str().unwrap().replace('\\', "/");
    let url = format!("file://{}{path}", if path.starts_with('/') { "" } else { "/" });
    git(&dir, &["clone", "-q", "--depth", "1", &url, clone.to_str().unwrap()]);
    assert_eq!(git(&clone, &["rev-list", "--all", "--count"]), "1", "the test needs a shallow clone");
    let (_, out) = gate_with(&clone, &older);
    assert!(out.contains("Commit: not known") && out.contains("the clone is shallow") && !out.contains("no commit of this repository"), "{out}");
    // The commit that is checked out is there, and an image that names nothing at all is not a matter of the clone.
    let (code, out) = gate_with(&clone, &newer);
    assert!(code == 0 && out.contains(&format!("Commit: the build names {}", &newer[..12])), "{out}");
    assert!(gate_with(&clone, "fw").1.contains("It names no commit of this repository."));
    with_the_rule(&clone);
    let (code, out) = gate_with(&clone, &older);
    assert_eq!((code, rows(&out, "Not checked")), (5, 1), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&clone);
}

/// The descriptor of an ESP-IDF application, laid out as in its documentation (esp_app_desc_t): the magic word 0xABCD5432, the
/// secure version, two spare words, and then the version in 32 bytes.
fn gate_with_version(dir: &Path, version: &str) -> (i32, String) {
    assert!(version.len() < 32, "ESP-IDF cuts it");
    let mut desc = 0xABCD_5432u32.to_le_bytes().to_vec();
    desc.extend([0; 12]);
    desc.extend(version.as_bytes());
    desc.resize(256, 0);
    let elf = dir.join("fw.elf");
    std::fs::write(&elf, made_elf(|m| m.section(".flash.appdesc", 1, ALLOC, &desc))).unwrap();
    let (out, _, code) = gate::cli(&args(&[elf.to_str().unwrap(), "--gate", dir.join(gate::FILE).to_str().unwrap()]));
    (code, out)
}

/// ESP-IDF keeps 31 characters of a version. "bms-release-2.4.1-3-g1a2b3c4-dirty" has 34, so it ends in "-di" and was read as a
/// build without changes.
#[test]
fn a_version_of_esp_idf_that_was_cut_off_is_not_a_clean_build() {
    let (dir, ..) = project_of_two("esp-cut");
    let now = with_the_rule(&dir);
    let hash = &now[..7];
    let cut = &format!("bms-release-2.4.1-3-g{hash}-dirty")[..31];
    assert!(cut.ends_with("-di"));
    let (code, out) = gate_with_version(&dir, cut);
    assert_eq!((code, rows(&out, "Not checked")), (5, 1), "{out}");
    assert!(out.contains("with uncommitted changes (dirty)"), "{out}");
    // The cut is right behind the hash, so whether something stood there is not known.
    let cut = &format!("bms-release-2.4.1-b1-3-g{hash}-dirty")[..31];
    assert!(cut.ends_with(hash));
    let (code, out) = gate_with_version(&dir, cut);
    assert_eq!((code, rows(&out, "Not checked")), (5, 1), "{out}");
    assert!(out.contains("31 characters"), "{out}");
    // One character less, and nothing was cut off.
    let whole = format!("bms-release-2.4.1-b-3-g{hash}");
    assert_eq!(whole.len(), 30);
    let (code, out) = gate_with_version(&dir, &whole);
    assert_eq!((code, rows(&out, "PASS")), (0, 1), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// PROJECT_VER can be a date. Its eight digits are all hexadecimal too, and every gate then said that the build is of a
/// different commit.
#[test]
fn a_version_of_esp_idf_that_is_a_date_is_not_a_commit() {
    let (dir, older, _) = project_of_two("esp-date");
    let (code, out) = gate_with_version(&dir, "20261225");
    assert_eq!((code, rows(&out, "Not checked")), (0, 0), "{out}");
    assert!(out.contains("Commit: not known"), "{out}");
    // With a letter in it, or behind a "-g", it is the name of a commit that is not here.
    for version in ["0a1b2c3", "v1.0-3-g20261225", "0a1b2c3-dirty", "0a1b2c3-modified"] {
        assert_eq!(gate_with_version(&dir, version).0, 5, "{version}");
    }
    // A tag with that date is a name.
    git(&dir, &["tag", "20261225", &older]);
    let (code, out) = gate_with_version(&dir, "20261225");
    assert!(code == 5 && out.contains(&older[..12]), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A header the way many boot loaders write one: magic, a version of two bytes, two spare, then the CRC-32 of the payload.
/// The payload is the ASCII text 123456789, whose CRC-32 (the one of zlib, PNG and Ethernet) is 0xCBF43926: that is the check
/// value in the catalogue of CRCs by Greg Cook (reveng.sourceforge.io/crc-catalogue), so no code of ours worked it out.
fn with_header(version: u16, crc: u32, payload: &[u8]) -> Vec<u8> {
    let mut head = b"FWIM".to_vec();
    head.extend(version.to_le_bytes());
    head.extend([0, 0]);
    head.extend(crc.to_le_bytes());
    made_elf(|m| {
        m.section(".fw_header", 1, ALLOC, &head);
        m.section(".payload", 1, ALLOC, payload);
        m.build_id(&[0xde, 0xad, 0xbe, 0xef]);
    })
}

const HEADER_GATE: &str = "build-id == deadbeef\nfield .fw_header@4 u16le == 0x0102\ncrc32 .payload == 0xCBF43926\ncrc32 .payload == stored .fw_header@8 u32le\n";

#[test]
fn row_122_the_header_version_the_crc_and_the_build_id_of_the_final_image() {
    let good = with_header(0x0102, 0xCBF43926, b"123456789");
    let (code, out, err) = gate_on(&good, HEADER_GATE, "h1");
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert_eq!(rows(&out, "PASS"), 4, "{out}");
    assert!(out.contains("The CRC-32 of .payload (9 bytes) is 0xcbf43926, as the gate says"), "{out}");
    assert!(out.contains(".fw_header at 4 is 0x102, as the gate says"), "{out}");
    // Each of the three planted mistakes fails alone and says what it found.
    let (code, out, _) = gate_on(&with_header(0x0103, 0xCBF43926, b"123456789"), HEADER_GATE, "h2");
    assert_eq!(code, 3, "{out}");
    assert!(out.lines().nth(1).unwrap().starts_with("FAIL") && out.contains(".fw_header at 4 is 0x103, not 0x102"), "{out}");
    assert_eq!(rows(&out, "PASS"), 3, "{out}");
    let (code, out, _) = gate_on(&with_header(0x0102, 0xCBF43927, b"123456789"), HEADER_GATE, "h3");
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("is 0xcbf43926, not 0xcbf43927"), "the stored CRC is one off: {out}");
    // The payload changed after the header was written: both CRC lines say so.
    let (code, out, _) = gate_on(&with_header(0x0102, 0xCBF43926, b"123456780"), HEADER_GATE, "h4");
    assert_eq!((code, rows(&out, "FAIL")), (3, 2), "{out}");
    // The build ID of another build.
    let (code, out, _) = gate_on(&good, "build-id == deadbeee\n", "h5");
    assert_eq!(code, 3, "{out}");
}

#[test]
fn row_122_header_lines_that_cannot_be_judged_are_never_a_pass() {
    // A section that is not there, a field that runs past the end, and a section with no bytes in the file.
    let elf = made_elf(|m| {
        m.section(".fw_header", 1, ALLOC, &[1, 2, 3, 4, 5, 6, 7, 8]);
        m.add(".bss", 8, ALLOC, &[], Some(16), 0, 0, 0);
        m.section(".twice", 1, ALLOC, b"a");
        m.section(".twice", 1, ALLOC, b"b");
        m.section(".empty", 1, ALLOC, b"");
    });
    let one = |line: &str, tag: &str| {
        let (code, out, _) = gate_on(&elf, line, tag);
        (code, out)
    };
    let (code, out) = one("field .nope@0 u8 == 1", "m1");
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("This ELF has no section .nope"), "{out}");
    let (code, out) = one("crc32 .nope == 0", "m2");
    assert_eq!(code, 3, "{out}");
    // 8 bytes: a u32 at 4 is the last four and holds 05 06 07 08; at 5 it runs past the end.
    let (code, out) = one("field .fw_header@4 u32le == 0x08070605", "m3");
    assert_eq!(code, 0, "a field that ends exactly at the end of the section: {out}");
    let (code, out) = one("field .fw_header@4 u32be == 0x05060708", "m3b");
    assert_eq!(code, 0, "big end: {out}");
    let (code, out) = one("field .fw_header@5 u32le == 0", "m4");
    assert_eq!(code, 3, "{out}");
    assert!(out.contains(".fw_header is 8 bytes, and the 4 bytes at 5 are not in it"), "{out}");
    let (code, out) = one("field .fw_header@4294967295 u8 == 0", "m5");
    assert_eq!(code, 3, "an offset at the limit of u32: {out}");
    let (code, out) = one("field .bss@0 u8 == 0", "m6");
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("Not checked") && out.contains(".bss has no bytes in the file") && !out.contains("PASS"), "{out}");
    let (code, out) = one("crc32 .twice == 0", "m7");
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("2 sections are named .twice"), "{out}");
    // The CRC-32 of nothing is 0, and the CRC of a text is not.
    // Changed on review: a section with no bytes is Not checked, not a match with 0 (it was a PASS before).
    for (line, tag) in [("crc32 .empty == 0", "m8"), ("crc32 .empty == 1", "m9")] {
        let (code, out) = one(line, tag);
        assert_eq!(code, 5, "{out}");
        assert!(out.contains("no bytes") && !out.contains("PASS"), "{out}");
    }
    // A value exactly at the limit of its type is read, one over is refused with the line.
    let big = made_elf(|m| m.section(".h", 1, ALLOC, &[0xff; 4]));
    assert_eq!(gate_on(&big, "field .h@0 u32le == 0xFFFFFFFF\nfield .h@0 u16be == 65535\nfield .h@3 u8 == 255", "m10").0, 0);
    for bad in ["field .h@0 u32le == 0x100000000", "field .h@0 u8 == 256", "field .h@0 u8 == -1", "field .h@0 u8 == NaN", "field .h@0 u8 == ", "field .h@0 u64 == 1", "field .h u8 == 1", "field .h@x u8 == 1", "crc32 .h == 0x100000000", "crc32 .h == stored .h@0 u16le"] {
        let (code, out, err) = gate_on(&big, bad, "m11");
        assert_eq!((code, out.as_str()), (2, ""), "{bad}: {err}");
        assert!(err.contains("line 1"), "{bad}: {err}");
    }
    // An image with no section table cannot be asked for a header.
    let (out, _, code) = gate::cli(&args(&[file("tests/crash/stripped.elf").to_str().unwrap(), "--gate", {
        let d = std::env::temp_dir().join(format!("kernel-gate-nosec-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("g.txt"), "field .fw_header@0 u8 == 1\n").unwrap();
        Box::leak(d.join("g.txt").to_str().unwrap().to_string().into_boxed_str())
    }]));
    assert!(code == 3 || code == 5, "{out}");
    assert!(!out.contains("PASS"), "{out}");
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("kernel-gate-nosec-{}", std::process::id())));
}

#[test]
fn row_121_debug_build_test_keys_watchdog_and_readout_protection() {
    const RULES: &str = "section .debug_info absent\nstring \"DEBUG BUILD\" absent\nsymbol *test_key* absent\nsymbol *IWDG* present\nreadout-protection enabled\n";
    // A clean release: no debug sections, no test key, the watchdog is started. Readout protection is on the chip, not in the ELF.
    let clean = made_elf(|m| m.symbols(&["Reset_Handler", "MX_IWDG_Init"]));
    let (code, out, err) = gate_on(&clean, RULES, "r1");
    assert_eq!((code, err.as_str()), (5, ""), "four pass and one is not checked: {out}");
    assert_eq!(rows(&out, "PASS"), 4, "{out}");
    assert!(out.contains("Not checked") && out.contains("option bytes of the chip"), "{out}");
    assert!(out.contains("Not checked"), "{out}");
    // Without the readout line the same image passes.
    let (code, out, _) = gate_on(&clean, &RULES.replace("readout-protection enabled\n", ""), "r2");
    assert_eq!(code, 0, "{out}");
    // A debug build, with a test key and no watchdog: three lines fail, and the worst come first.
    let bad = made_elf(|m| {
        m.section(".debug_info", 1, 0, b"dwarf");
        m.section(".rodata", 1, ALLOC, b"DEBUG BUILD");
        m.symbols(&["Reset_Handler", "aes_test_key"]);
    });
    let (code, out, _) = gate_on(&bad, RULES, "r3");
    assert_eq!(code, 3, "{out}");
    assert_eq!(rows(&out, "FAIL"), 4, "debug section, debug text, test key and no watchdog: {out}");
    assert!(out.contains("aes_test_key") && out.contains(".debug_info"), "{out}");
    // A stripped image cannot show the test key gone or the watchdog there.
    let (out, _, code) = gate::cli(&args(&[file("tests/crash/stripped.elf").to_str().unwrap(), "--gate", {
        let d = std::env::temp_dir().join(format!("kernel-gate-r4-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("g.txt"), "symbol *test_key* absent\nsymbol *IWDG* present\n").unwrap();
        Box::leak(d.join("g.txt").to_str().unwrap().to_string().into_boxed_str())
    }]));
    assert_eq!(code, 5, "{out}");
    assert!(!out.contains("PASS"), "{out}");
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("kernel-gate-r4-{}", std::process::id())));
    // Words other than "enabled" or "on" are refused with the line, not taken for a rule.
    let (code, _, err) = gate_on(&clean, "readout-protection maybe\n", "r5");
    assert_eq!(code, 2, "{err}");
}

#[test]
fn row_123_the_hash_is_recorded_and_the_elf_of_each_release_is_kept() {
    let dir = std::env::temp_dir().join(format!("kernel-keep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let keep = dir.join("releases");
    let (elf, other) = (file(GCC), file("crash-sample/thermometer.elf"));
    let run = |e: &PathBuf, extra: &[&str]| {
        let mut a = vec![e.to_str().unwrap(), "--record", "--keep", keep.to_str().unwrap()];
        a.extend(extra);
        gate::cli(&args(&a))
    };
    let (out, err, code) = run(&elf, &[]);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    let name = "gcc-thermometer-aa3925a22474.elf";
    assert!(out.contains(&format!("sha256 == {GCC_SHA}")) && out.contains(&format!("build-id == {GCC_ID}")), "{out}");
    assert_eq!(std::fs::read(keep.join(name)).unwrap(), std::fs::read(&elf).unwrap(), "the kept file is the image");
    let size = std::fs::metadata(&elf).unwrap().len();
    let list = std::fs::read_to_string(keep.join("releases.txt")).unwrap();
    assert_eq!(list, format!("{GCC_SHA}  {GCC_ID}  {size}  {name}\n"));
    // The same image again: nothing is added and it says so.
    let (out, _, code) = run(&elf, &[]);
    assert_eq!(code, 0);
    assert!(out.contains("Kept already") && out.contains("has it already"), "{out}");
    assert_eq!(std::fs::read_to_string(keep.join("releases.txt")).unwrap(), list);
    // Another release is a second line, and the first copy is as it was.
    let (_, _, code) = run(&other, &[]);
    assert_eq!(code, 0);
    let lines: Vec<String> = std::fs::read_to_string(keep.join("releases.txt")).unwrap().lines().map(String::from).collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].starts_with(THERMOMETER_SHA) && lines[1].contains(THERMOMETER_ID) && lines[1].ends_with("thermometer-f584a01165f0.elf"), "{lines:?}");
    assert!(keep.join("thermometer-f584a01165f0.elf").is_file() && keep.join(name).is_file());
    // A kept file whose bytes were changed since is never written over, and nothing is added.
    std::fs::write(keep.join(name), b"changed").unwrap();
    let (out, err, code) = run(&elf, &[]);
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    assert!(err.contains("other bytes") && err.contains("not written over"), "{err}");
    assert_eq!(std::fs::read(keep.join(name)).unwrap(), b"changed");
    // An image with no build ID is kept, and the list says so. A list that does not end in a line break is not run together.
    std::fs::write(keep.join("releases.txt"), "# my releases").unwrap();
    let stripped = file("tests/crash/stripped.elf");
    let (_, _, code) = run(&stripped, &[]);
    assert_eq!(code, 0);
    let t = std::fs::read_to_string(keep.join("releases.txt")).unwrap();
    assert!(t.starts_with("# my releases\n1e2410ff98a03739841ab8d57e73e7ef966bd61820f1c9f4de9a84fd4befcf1c  no-build-id  656  stripped-1e2410ff98a0.elf"), "{t}");
    // What is refused keeps nothing: not an ELF, --keep alone, --keep with no folder, a folder that is a file.
    let before: Vec<_> = std::fs::read_dir(&keep).unwrap().map(|e| e.unwrap().file_name()).collect();
    let text = dir.join("notes.txt");
    std::fs::write(&text, "not an elf").unwrap();
    for bad in [args(&[text.to_str().unwrap(), "--record", "--keep", keep.to_str().unwrap()]), args(&[elf.to_str().unwrap(), "--keep", keep.to_str().unwrap()]), args(&[elf.to_str().unwrap(), "--record", "--keep"]), args(&[elf.to_str().unwrap(), "--record", "--keep", text.to_str().unwrap()])] {
        let (out, err, code) = gate::cli(&bad);
        assert_eq!(code, 2, "{bad:?}");
        assert!(!err.is_empty() && !out.contains("Kept"), "{bad:?}: {out} {err}");
    }
    let after: Vec<_> = std::fs::read_dir(&keep).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(before.len(), after.len());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_crc_stored_inside_the_section_it_covers_is_said_so_not_a_bare_fail() {
    // 9 bytes of text and a 4-byte field after them, all in one section: the CRC over all 13 bytes includes the field.
    let mut data = b"123456789".to_vec();
    data.extend(0xCBF43926u32.to_le_bytes());
    let elf = made_elf(|m| m.section(".img", 1, ALLOC, &data));
    let (code, out, _) = gate_on(&elf, "crc32 .img == stored .img@9 u32le", "s1");
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("inside the section it covers") && out.contains("left out or zeroed") && out.contains("another section"), "{out}");
    // Stored in another section it is a plain check, and the same CRC value passes.
    let elf = made_elf(|m| {
        m.section(".img", 1, ALLOC, b"123456789");
        m.section(".crc", 1, ALLOC, &0xCBF43926u32.to_le_bytes());
    });
    assert_eq!(gate_on(&elf, "crc32 .img == stored .crc@0 u32le", "s2").0, 0);
}

#[test]
fn row_121_readout_protection_is_judged_from_the_option_bytes_or_the_image() {
    let dir = std::env::temp_dir().join(format!("kernel-gate-rdp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = |n: &str| dir.join(n).to_str().unwrap().to_string();
    // .text is the only loaded section, at address 0, and holds "fw 1.4.2", a zero byte and "code": byte 1 is 'w', 0x77.
    std::fs::write(path("fw.elf"), made_elf(|_| {})).unwrap();
    std::fs::write(path("off.txt"), "readout-protection byte 0x1FFFC001 != 0xAA\n").unwrap();
    std::fs::write(path("past.txt"), "readout-protection byte 0x1FFFC004 != 0xAA\n").unwrap();
    std::fs::write(path("image.txt"), "readout-protection byte 0x1 == 0x77\n").unwrap();
    std::fs::write(path("on.bin"), [0xff, 0x55, 0x00, 0xff]).unwrap();
    std::fs::write(path("open.bin"), [0xff, 0xaa, 0x00, 0xff]).unwrap();
    std::fs::write(path("text.bin"), "0x55\n").unwrap();
    let run = |gate_file: &str, dump: Option<&str>| {
        let mut a = vec![path("fw.elf"), "--gate".to_string(), path(gate_file)];
        if let Some(d) = dump {
            a.extend(["--option-bytes".to_string(), path(d), "--option-base".to_string(), "0x1FFFC000".to_string()]);
        }
        gate::cli(&a)
    };
    let (out, err, code) = run("off.txt", Some("on.bin"));
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert!(out.contains("The byte at 0x1fffc001 in the option bytes given is 0x55"), "{out}");
    let (out, _, code) = run("off.txt", Some("open.bin"));
    assert_eq!((code, rows(&out, "FAIL")), (3, 1), "{out}");
    let (out, _, code) = run("past.txt", Some("on.bin"));
    assert_eq!((code, rows(&out, "PASS")), (5, 0), "{out}");
    let (out, _, code) = run("off.txt", None);
    assert_eq!((code, rows(&out, "PASS")), (5, 0), "{out}");
    let (out, _, code) = run("image.txt", None);
    assert_eq!((code, rows(&out, "PASS")), (0, 1), "{out}");
    assert!(out.contains("the chip was not read"), "{out}");
    let (out, err, code) = run("off.txt", Some("text.bin"));
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    let (_, err, code) = gate::cli(&args(&[&path("fw.elf"), "--gate", &path("off.txt"), "--option-bytes", &path("on.bin")]));
    assert!(code == 2 && err.contains("go together"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The name of a symbol or a section points outside its table of names: the name that must be absent may be that one.
#[test]
fn a_damaged_name_is_never_shown_to_be_gone() {
    let mut all = made_elf(|m| m.symbols(&["good", "test_key"]));
    let entry: Vec<u8> = [6u32, 0x104, 4].iter().flat_map(|v| v.to_le_bytes()).collect();
    let at = all.windows(12).position(|w| w == entry.as_slice()).unwrap();
    all[at..at + 4].copy_from_slice(&0x00ff_ffffu32.to_le_bytes());
    let img = Image::read("names.elf", all).unwrap();
    let (word, note) = words("symbol *test_key* absent", &img);
    assert!(word == "Not checked" && note.contains("damaged"), "{word}: {note}");
    assert_eq!(words("symbol good present", &img).0, "PASS");
    let mut all = made_elf(|m| m.section(".debug_info", 1, 0, b"x"));
    // Row 2 of the table of sections, and its first number is the name.
    let table = u32::from_le_bytes(all[32..36].try_into().unwrap()) as usize;
    all[table + 80..table + 84].copy_from_slice(&0x00ff_ffffu32.to_le_bytes());
    let img = Image::read("sections.elf", all).unwrap();
    assert_eq!(words("section .debug_info absent", &img).0, "Not checked");
    assert_eq!(words("section .text present", &img).0, "PASS");
}

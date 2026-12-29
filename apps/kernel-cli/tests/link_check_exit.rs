//! `kernel-cli link-check` as a program, on a made-up script and map (GNU ld style) and on the real lld map of
//! `crates/elf-size/tests/data/lld-arm-v1.map`. Hand sums for the made-up pair (worked out with python3, apart from the code):
//! FLASH is 0x08000000 + 64K (65536 B), RAM 0x20000000 + 20K (20480 B). .isr_vector is 0x1c4 (452 B), .text 0x2000 (8192 B)
//! from 0x080001c4 to 0x080021c4 (8644 B from the start of FLASH, 56892 B left), .data runs at 0x20000000 (0x40, 64 B) and is stored
//! at 0x080021c4 to 0x08002204 (8708 B from the start of FLASH: FLASH is 56828 B free), .bss is 0x20000040 + 0x100 so RAM reaches
//! 320 B (20160 B free). With .text of 0xff00 it ends at 0x080100c4, 196 B past 0x08010000. A second memory 0x0800F000 + 8K shares
//! 0x0800f000 to 0x08010000 with FLASH: 4096 B. lld map: FLASH reaches 0x1f0 (496 B: .data stored at 0x80001e8 + 8) and RAM
//! 0x200004f8 (1272 B: .stack 0x200000f4 + 0x404); .text 0x8000008 + 0x18a leaves 65536 - 0x192 = 65134 B.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const SCRIPT: &str = "/* made-up script */\nMEMORY\n{\n  FLASH (rx)  : ORIGIN = 0x08000000, LENGTH = 64K\n  RAM   (rwx) : ORIGIN = 0x20000000, LENGTH = 20K\n}\nSECTIONS\n{\n  .isr_vector : { KEEP(*(.isr_vector)) } > FLASH\n  .text : { *(.text*) } > FLASH\n  .data : { *(.data*) } > RAM AT> FLASH\n  .bss : { *(.bss*) } > RAM\n}\n";

const MAP: &str = "Memory Configuration\n\nName             Origin             Length             Attributes\nFLASH            0x08000000         0x00010000         xr\nRAM              0x20000000         0x00005000         xrw\n*default*        0x00000000         0xffffffff\n\nLinker script and memory map\n\n.isr_vector     0x08000000      0x1c4\n *(.isr_vector)\n .isr_vector    0x08000000      0x1c4 startup.o\n\n.text           0x080001c4     0x2000\n *(.text*)\n .text.main     0x080001c4     0x2000 main.o\n\n.data           0x20000000       0x40 load address 0x080021c4\n *(.data*)\n .data.x        0x20000000       0x40 main.o\n\n.bss            0x20000040      0x100\n *(.bss*)\n .bss.y         0x20000040      0x100 main.o\nOUTPUT(fw.elf elf32-littlearm)\n\n.comment        0x00000000       0x26\n .comment       0x00000000       0x26 main.o\n";

fn tmp(tag: &str, text: &[u8]) -> PathBuf {
    let p = std::env::temp_dir().join(format!("kernel-cli-lc-{}-{}-{tag}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, text).unwrap();
    p
}

/// `text` with `from` put to `to`; a `from` that is not there is a mistake of the test.
fn sub(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "{from:?} is not in the text");
    text.replace(from, to)
}

fn lc_raw(script: &[u8], map: &[u8], extra: &[&str]) -> (Option<i32>, String, String) {
    let (s, m) = (tmp("script.ld", script), tmp("map", map));
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("link-check").arg(&s).arg("--map").arg(&m).args(extra).output().unwrap();
    let _ = std::fs::remove_file(s);
    let _ = std::fs::remove_file(m);
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn lc(script: &str, map: &str, extra: &[&str]) -> (Option<i32>, String, String) {
    lc_raw(script.as_bytes(), map.as_bytes(), extra)
}

#[test]
fn the_good_pair_passes_with_the_hand_numbers() {
    let (code, out, err) = lc(SCRIPT, MAP, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("Memories do not overlap: 2 memories compared"), "{out}");
    assert!(out.contains("Memory FLASH in the map: 0x08000000 + 65536 B, as in the script"), "{out}");
    assert!(out.contains("Section .isr_vector in FLASH: 0x08000000 + 452 B. 65084 B left below the end of FLASH"), "{out}");
    assert!(out.contains("Section .text in FLASH: 0x080001c4 + 8192 B. 56892 B left below the end of FLASH"), "{out}");
    assert!(out.contains("Section .data in RAM: 0x20000000 + 64 B. 20416 B left below the end of RAM"), "{out}");
    assert!(out.contains("Section .data load address in FLASH: 0x080021c4 + 64 B. 56828 B left below the end of FLASH"), "{out}");
    assert!(out.contains("Section .bss in RAM: 0x20000040 + 256 B. 20160 B left below the end of RAM"), "{out}");
    assert!(out.contains("Every section of the map is in a memory: 4 sections with a size"), "{out}");
    assert!(out.contains("56828 B free") && out.contains("20160 B free"), "free space of FLASH and RAM: {out}");
    assert!(out.contains("All 9 checks PASS."), "{out}");
}

#[test]
fn the_least_free_space_passes_at_its_edge_and_fails_one_byte_past() {
    let (code, out, _) = lc(SCRIPT, MAP, &["--min-free", "FLASH=56828B", "--min-free", "RAM=20160B"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("All 11 checks PASS."), "{out}");
    let (code, out, _) = lc(SCRIPT, MAP, &["--min-free", "FLASH=56829B"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Free space in FLASH >= 56829 B") && out.contains("1 B short"), "{out}");
    let (code, out, _) = lc(SCRIPT, MAP, &["--min-free", "RAM=19.5KiB"]);
    assert_eq!(code, Some(0), "19.5 KiB is 19968 B, free is 20160 B: {out}");
}

#[test]
fn a_section_over_its_memory_or_outside_it_fails() {
    let big = sub(MAP, ".text           0x080001c4     0x2000", ".text           0x080001c4     0xff00");
    let (code, out, _) = lc(SCRIPT, &big, &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Section .text in FLASH: 0x080001c4 + 65280 B. It ends 196 B past the end of FLASH"), "{out}");
    assert!(out.contains("over by 196 B"), "the free space says so too: {out}");
    // A section that starts exactly at the end of RAM is outside it. One that ends exactly there is inside.
    let out_of = sub(MAP, ".bss            0x20000040      0x100", ".bss            0x20005000       0x10");
    let (code, out, _) = lc(SCRIPT, &out_of, &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("It starts at 0x20005000 outside RAM (0x20000000 to 0x20005000)"), "{out}");
    assert!(out.contains("FAIL        Section .bss is in a memory: 0x20005000 + 16 B"), "{out}");
    let at_end = sub(MAP, ".bss            0x20000040      0x100", ".bss            0x20004ff0       0x10");
    let (code, out, _) = lc(SCRIPT, &at_end, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("It ends exactly at the end of RAM"), "{out}");
    // A load address that is not in the memory after AT>.
    let wrong = sub(MAP, "load address 0x080021c4", "load address 0x20000100");
    let (code, out, _) = lc(SCRIPT, &wrong, &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Section .data load address in FLASH") && out.contains("It starts at 0x20000100 outside FLASH"), "{out}");
}

#[test]
fn memories_that_overlap_and_a_map_of_another_script_fail() {
    let two = sub(SCRIPT, "  RAM   (rwx)", "  CCM   (rw)  : ORIGIN = 0x0800F000, LENGTH = 8K\n  RAM   (rwx)");
    let (code, out, _) = lc(&two, MAP, &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Memories FLASH and CCM: overlap by 4096 B, from 0x0800f000 to 0x08010000"), "{out}");
    assert!(out.contains("FAIL        Memory CCM in the map: the map has no memory CCM"), "{out}");
    // The map says RAM is 20K and the script now says 16K.
    let short = sub(SCRIPT, "LENGTH = 20K", "LENGTH = 16K");
    let (code, out, _) = lc(&short, MAP, &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Memory RAM in the map: the script says 0x20000000 + 16384 B, the map says 0x20000000 + 20480 B"), "{out}");
    assert!(out.contains("The map was made by another script, or before an edit of this one"), "{out}");
    // A memory that is in the map and no longer in the script, and a section sent to it.
    let renamed = sub(SCRIPT, "  RAM   (rwx)", "  SRAM  (rwx)");
    let (code, out, _) = lc(&renamed, MAP, &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Memory RAM in the map: the script has no such memory"), "{out}");
    assert!(out.contains("FAIL        Section .data in RAM: the script has no memory RAM"), "{out}");
}

#[test]
fn an_expression_that_cannot_be_evaluated_is_not_checked_with_its_line() {
    let sym = sub(SCRIPT, "LENGTH = 64K", "LENGTH = 64K - __stack_size");
    let (code, out, _) = lc(&sym, MAP, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked") && out.contains("Memory FLASH. Line 4: LENGTH: __stack_size is a symbol or a function of the script: it is not evaluated here"), "{out}");
    assert!(out.contains("Section .text in FLASH. The memory FLASH was not evaluated"), "{out}");
    assert!(out.contains("Every section of the map is in a memory. A memory was not evaluated"), "{out}");
    assert!(out.contains("Overlap of memories. A memory was not evaluated"), "{out}");
    // The memory that can be evaluated is still checked.
    assert!(out.contains("PASS        Section .bss in RAM"), "{out}");
    let div = sub(SCRIPT, "LENGTH = 64K", "LENGTH = 0x40000 / 4");
    let (code, out, _) = lc(&div, MAP, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("/ follows the expression, and is not evaluated here"), "{out}");
    // A failure beats Not checked.
    let both = sub(&sym, "LENGTH = 20K", "LENGTH = 16K");
    assert_eq!(lc(&both, MAP, &[]).0, Some(3));
    // What can be evaluated: ORIGIN() and LENGTH() of an earlier memory, sums, products and brackets.
    let more = sub(SCRIPT, "}\nSECTIONS", "  RAM2  (rw)  : ORIGIN = ORIGIN(RAM) + LENGTH(RAM), LENGTH = (2 + 2) * 1K\n}\nSECTIONS");
    let (code, out, _) = lc(&more, MAP, &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("RAM2: 0x20005000 to 0x20006000"), "{out}");
    assert!(out.contains("FAIL        Memory RAM2 in the map: the map has no memory RAM2"), "{out}");
}

#[test]
fn a_section_with_no_memory_a_missing_section_and_unread_statements_are_not_checked() {
    let no_region = sub(SCRIPT, "  .bss : { *(.bss*) } > RAM\n", "  .bss : { *(.bss*) }\n");
    let (code, out, _) = lc(&no_region, MAP, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Section .bss. Line 12: the script gives it no memory (> NAME)"), "{out}");
    let missing = sub(SCRIPT, "  .bss :", "  .rodata : { *(.rodata*) } > FLASH\n  .bss :");
    let (code, out, _) = lc(&missing, MAP, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Section .rodata. Line 12: the map has no section of this name"), "{out}");
    let inc = sub(SCRIPT, "SECTIONS\n{\n", "SECTIONS\n{\n  INCLUDE \"more.ld\"\n");
    let (code, out, _) = lc(&inc, MAP, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("INCLUDE at line 9. This statement is not read"), "{out}");
    let overlay = sub(SCRIPT, "  .bss :", "  OVERLAY 0x20000100 : AT (0x08004000) { .o1 { *(.o1) } .o2 { *(.o2) } } >RAM\n  .bss :");
    let (code, out, _) = lc(&overlay, MAP, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("OVERLAY at line 12. This statement is not read"), "{out}");
    // AT(address) is not evaluated.
    let at = sub(&sub(SCRIPT, ".data : {", ".data : AT(0x080021c4) {"), " > RAM AT> FLASH", " > RAM");
    let (code, out, _) = lc(&at, MAP, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Section .data load address. Line 11: the script gives it an AT(...) address"), "{out}");
}

#[test]
fn an_lld_map_has_no_memories_so_that_comparison_is_not_checked() {
    let script = "MEMORY\n{\n  FLASH (rx) : ORIGIN = 0x08000000, LENGTH = 64K\n  RAM (rwx) : ORIGIN = 0x20000000, LENGTH = 8K\n}\nSECTIONS\n{\n  .boot : { *(.boot) } > FLASH\n  .text : { *(.text*) } > FLASH\n  .rodata : { *(.rodata*) } > FLASH\n  .fast : { *(.fast) } > RAM AT> FLASH\n  .data : { *(.data*) } > RAM AT> FLASH\n  .bss : { *(.bss*) } > RAM\n  .stack : { . = . + 1K; } > RAM\n}\n";
    let map = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data/lld-arm-v1.map")).unwrap();
    let (code, out, err) = lc_raw(script.as_bytes(), &map, &[]);
    assert_eq!((code, err.as_str()), (Some(5), ""), "{out}");
    assert!(out.contains("Memories of the map against the script. The map lists no memories"), "{out}");
    assert!(out.contains("Section .text in FLASH: 0x08000008 + 394 B. 65134 B left below the end of FLASH"), "{out}");
    assert!(out.contains("Every section of the map is in a memory: 7 sections with a size"), "{out}");
    assert!(out.contains("496 B used") || out.contains("(496 B) used"), "{out}");
    assert!(out.contains("(1272 B) used"), "{out}");
}

#[test]
fn the_json_has_the_rows_and_the_exit() {
    let (code, out, _) = lc(SCRIPT, MAP, &["--json"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("\"exit\": 0") && out.contains("\"what\": \"Section .text in FLASH\"") && out.contains("\"answer\": \"PASS\""), "{out}");
}

#[test]
fn bad_scripts_maps_and_options_are_refused() {
    for (script, want) in [
        ("SECTIONS\n{\n  .text : { *(.text*) } > FLASH\n}\n", "has no MEMORY command"),
        ("MEMORY\n{\n  FLASH : ORIGIN = 0, LENGTH = 64K\n", "may be cut off"),
        ("MEMORY\n{\n  FLASH : ORIGIN = 0, LENGTH = 64K\n}\n}\n", "a } with no { before it"),
        ("MEMORY\n{\n  FLASH : ORIGIN = 0, LENGTH = 64K\n}\n/* the end", "a comment is not closed"),
        ("MEMORY\n{\n  FLASH : ORIGIN = 0, LENGTH = 64K\n}\nMEMORY\n{\n  RAM : ORIGIN = 0x20000000, LENGTH = 1K\n}\n", "MEMORY is there twice"),
        ("MEMORY\n{\n  FLASH : ORIGIN = 0, LENGTH = 64K\n  FLASH : ORIGIN = 0x20000000, LENGTH = 1K\n}\n", "the memory FLASH is there twice"),
        ("MEMORY\n{\n  FLASH : ORIGIN = 0, LENGTH = 0\n}\n", "has length 0"),
        ("MEMORY\n{\n  FLASH : ORIGIN = 0 LENGTH = 64K\n}\n", "with one comma between them"),
        ("MEMORY\n{\n  FLASH ORIGIN = 0, LENGTH = 64K\n}\n", "there is no : after the name"),
        ("MEMORY\n{\n  FLASH : ORIGIN = 0, ORIGIN = 4, LENGTH = 64K\n}\n", "with one comma between them"),
        ("MEMORY\n{\n  FLASH : ORIGIN = 0, SIZE = 64K\n}\n", "expected one ORIGIN = value and one LENGTH = value"),
        ("MEMORY\n{\n  FLASH : ORIGIN = , LENGTH = 64K\n}\n", "expected ORIGIN = value or LENGTH = value"),
        ("MEMORY\n{\n  FLASH : ORIGIN = 0xffffffffffffff00, LENGTH = 1K\n}\n", "runs past the 64-bit addresses"),
        ("MEMORY\n{\n  FLASH : ORIGIN = 0,\n   LENGTH = 64K\n}\n", "expected ORIGIN = value or LENGTH = value"),
        ("MEMORY\n{\n}\n", "the MEMORY command is empty"),
        ("MEMORY\n{\n  9FLASH : ORIGIN = 0, LENGTH = 64K\n}\n", "is not a memory name"),
    ] {
        let (code, out, err) = lc(script, MAP, &[]);
        assert_eq!(code, Some(2), "{script:?}: {out} {err}");
        assert!(out.is_empty() && err.contains(want), "{script:?} wants {want}: {err}");
    }
    // An expression with a number that is not a number is Not checked, not refused: it is the script's own business.
    let (code, out, _) = lc("MEMORY\n{\n  FLASH : ORIGIN = 0x, LENGTH = 64K\n  RAM : ORIGIN = 0x20000000, LENGTH = 20K\n}\n", MAP, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("\"0x\" is not a number that is read here"), "{out}");
    // Files that are not what they are said to be.
    let (code, _, err) = lc("", MAP, &[]);
    assert_eq!((code, err.contains("is empty")), (Some(2), true), "{err}");
    let (code, _, err) = lc_raw(&[0xff, 0xfe, 0x00, 0x01], MAP.as_bytes(), &[]);
    assert_eq!((code, err.contains("not text")), (Some(2), true), "{err}");
    let (code, _, err) = lc(SCRIPT, "not a map\n", &[]);
    assert_eq!((code, err.contains("This is not a map of GNU ld or LLVM lld")), (Some(2), true), "{err}");
    let (code, _, err) = lc(SCRIPT, "", &[]);
    assert_eq!(code, Some(2), "{err}");
    // Options.
    for (extra, want) in [
        (vec!["--min-free", "FLASH"], "write NAME=SIZE"),
        (vec!["--min-free", "FLASH=4"], "has no unit"),
        (vec!["--min-free", "FLASH=4 parsecs"], "the unit parsecs is not one of"),
        (vec!["--min-free", "FLASH=1.5B"], "not a whole number of bytes"),
        (vec!["--min-free", "FLASH=-1B"], "not a whole number of bytes"),
        (vec!["--min-free", "FLASH=4B", "--min-free", "FLASH=5B"], "is given twice"),
        (vec!["--min-free", "CCM=4B"], "the script has no memory CCM"),
        (vec!["--min-free", "FLASH=1,5KiB"], "the unit"),
        (vec!["--no-such"], "is not an option"),
    ] {
        let (code, out, err) = lc(SCRIPT, MAP, &extra);
        assert_eq!(code, Some(2), "{extra:?}: {out} {err}");
        assert!(out.is_empty() && err.contains(want), "{extra:?} wants {want}: {err}");
    }
    // No --map at all, and no script at all.
    let s = tmp("script.ld", SCRIPT.as_bytes());
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("link-check").arg(&s).output().unwrap();
    let _ = std::fs::remove_file(s);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--map is needed"));
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("link-check").arg("/no/such/script.ld").arg("--map").arg("/no/such/map").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot be read"));
}

#[test]
fn a_ram_section_without_at_that_the_map_loads_from_flash_leaves_the_free_space_open() {
    // GNU ld lets a section with no AT> follow the one before it, so .fastdata is stored in FLASH too: 0x08002204 + 0x1000 = 0x08003204,
    // 12804 B from the start, 52732 B free. The script does not say so, only the map does.
    let script = sub(SCRIPT, "  .bss : {", "  .fastdata : { *(.fastdata*) } > RAM\n  .bss : {");
    let map = sub(MAP, ".bss            0x20000040      0x100\n", ".fastdata       0x20000040     0x1000 load address 0x08002204\n *(.fastdata*)\n .fastdata.z    0x20000040     0x1000 main.o\n\n.bss            0x20001040      0x100 load address 0x08003204\n");
    let (code, out, _) = lc(&script, &map, &["--min-free", "FLASH=55000B"]);
    assert_eq!(code, Some(5), "56828 B are free without it and 52732 B with it: {out}");
    assert!(out.contains("Not checked Free space in FLASH >= 55000 B") && out.contains(".fastdata") && out.contains("52732 B"), "{out}");
    let (code, out, _) = lc(&script, &map, &["--min-free", "FLASH=52732B"]);
    assert_eq!(code, Some(0), "enough either way: {out}");
    let (code, out, _) = lc(&script, &map, &["--min-free", "FLASH=56829B"]);
    assert_eq!(code, Some(3), "too little either way: {out}");
}

/// Security review L3: each "(" went one call deeper with no limit, so a long run of them ended the program.
#[test]
fn brackets_nested_past_the_limit_are_not_checked_and_do_not_end_the_program() {
    let nested = |n: usize| sub(SCRIPT, "LENGTH = 64K", &format!("LENGTH = {}64K{}", "(".repeat(n), ")".repeat(n)));
    let (code, out, err) = lc(&nested(200), MAP, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "at the limit: {out}");
    for n in [201, 200_000] {
        let (code, out, err) = lc(&nested(n), MAP, &[]);
        assert_eq!(code, Some(5), "{n}: {err}");
        assert!(out.contains("Memory FLASH. Line 4: LENGTH: more than 200 brackets stand inside each other"), "{n}: {out}");
    }
}

/// A script of memories only (as `memory.x` in Rust) names no section, so a map that is cut behind its header has nothing that
/// disagrees. With the whole map FLASH has 56828 B free and RAM 20160 B, and 4 sections have a size.
#[test]
fn a_map_with_no_section_is_not_checked() {
    let script = "MEMORY\n{\n  FLASH (rx)  : ORIGIN = 0x08000000, LENGTH = 64K\n  RAM   (rwx) : ORIGIN = 0x20000000, LENGTH = 20K\n}\n";
    let head = "Linker script and memory map\n\n";
    let cut = &MAP[..MAP.find(head).unwrap() + head.len()];
    let (code, out, err) = lc(script, cut, &["--min-free", "FLASH=1KiB"]);
    assert_eq!(code, Some(5), "{out}{err}");
    assert!(out.contains("Not checked Every section of the map is in a memory") && out.contains("Not checked Free space in FLASH >= 1024 B"), "{out}");
    // More than the whole memory can never be free, whatever the map lacks.
    let (code, out, _) = lc(script, cut, &["--min-free", "RAM=21KiB"]);
    assert_eq!(code, Some(3), "{out}");
    let (code, out, err) = lc(script, MAP, &["--min-free", "FLASH=1KiB"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("Every section of the map is in a memory: 4 sections with a size"), "{out}");
}

/// The same script, and the map cut behind .text: RAM would have all of its 20480 B free. A section that is seen outside still fails.
#[test]
fn a_map_that_is_cut_between_its_sections_is_not_checked() {
    let script = "MEMORY\n{\n  FLASH (rx)  : ORIGIN = 0x08000000, LENGTH = 64K\n  RAM   (rwx) : ORIGIN = 0x20000000, LENGTH = 20K\n}\n";
    let cut = &MAP[..MAP.find(".data           0x20000000").unwrap()];
    let (code, out, err) = lc(script, cut, &["--min-free", "RAM=20KiB"]);
    assert_eq!(code, Some(5), "{out}{err}");
    assert!(out.contains("Not checked Every section of the map is in a memory") && out.contains("Not checked Free space in RAM >= 20480 B"), "{out}");
    let big = sub(cut, ".text           0x080001c4     0x2000", ".text           0x080001c4     0xff00");
    assert_eq!(lc(script, &big, &[]).0, Some(3));
}

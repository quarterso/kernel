//! `kernel-cli same-build` as a program, on small ELF files that the test writes byte by byte (32-bit little endian, sections
//! .text, .rodata, optional .comment and .note.gnu.build-id, .symtab with two functions of 16 bytes each, .strtab, .shstrtab) and
//! on plain .bin files. Hand counts: `.rodata` "build at Dec 22 2026 10:11:12" against "build at Dec 23 2026 11:12:13" differs in
//! the day (1 byte) and one digit of each of the three clock fields (3 bytes): 4 bytes; the first is the second digit of the day,
//! offset 9 ("build at ") + 4 ("Dec ") + 1 = 14 = 0xe, address 0x08001000 + 0xe = 0x800100e. A change of byte 20 of .text is in
//! func_b (bytes 16 to 31): offset 0x14, address 0x08000014.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

struct S {
    name: &'static str,
    ty: u32,
    flags: u32,
    addr: u32,
    data: Vec<u8>,
    link: u32,
    info: u32,
    ent: u32,
}

fn elf(text: &[u8], rodata: &[u8], comment: &[u8], note: &[u8]) -> Vec<u8> {
    let s = |name, ty, flags, addr, data: &[u8]| S { name, ty, flags, addr, data: data.to_vec(), link: 0, info: 0, ent: 0 };
    let mut secs = vec![s(".text", 1, 6, 0x0800_0000, text), s(".rodata", 1, 2, 0x0800_1000, rodata)];
    if !comment.is_empty() {
        secs.push(s(".comment", 1, 0x30, 0, comment));
    }
    if !note.is_empty() {
        secs.push(s(".note.gnu.build-id", 7, 2, 0x0800_2000, note));
    }
    let mut sym = vec![0u8; 16];
    for (name, value) in [(1u32, 0x0800_0000u32), (8, 0x0800_0010)] {
        sym.extend(name.to_le_bytes());
        sym.extend(value.to_le_bytes());
        sym.extend(16u32.to_le_bytes());
        sym.extend([0x12, 0]);
        sym.extend(1u16.to_le_bytes());
    }
    let symtab_idx = secs.len() as u32 + 1;
    secs.push(S { link: symtab_idx + 1, info: 1, ent: 16, ..s(".symtab", 2, 0, 0, &sym) });
    secs.push(s(".strtab", 3, 0, 0, b"\0func_a\0func_b\0"));
    let mut names = vec![0u8];
    let mut at = vec![];
    for sec in &secs {
        at.push(names.len() as u32);
        names.extend(sec.name.as_bytes());
        names.push(0);
    }
    at.push(names.len() as u32);
    names.extend(b".shstrtab\0");
    secs.push(s(".shstrtab", 3, 0, 0, &names));
    let mut out = vec![0u8; 52];
    let mut offs = vec![];
    for sec in &secs {
        while out.len() % 4 != 0 {
            out.push(0);
        }
        offs.push(out.len() as u32);
        out.extend(&sec.data);
    }
    while out.len() % 4 != 0 {
        out.push(0);
    }
    let shoff = out.len() as u32;
    out.extend([0u8; 40]);
    for (i, sec) in secs.iter().enumerate() {
        for v in [at[i], sec.ty, sec.flags, sec.addr, offs[i], sec.data.len() as u32, sec.link, sec.info, 4, sec.ent] {
            out.extend(v.to_le_bytes());
        }
    }
    let mut h = vec![0x7f, b'E', b'L', b'F', 1, 1, 1, 0];
    h.resize(16, 0);
    h.extend(2u16.to_le_bytes());
    h.extend(40u16.to_le_bytes());
    h.extend(1u32.to_le_bytes());
    h.extend(0x0800_0000u32.to_le_bytes());
    h.extend(0u32.to_le_bytes());
    h.extend(shoff.to_le_bytes());
    h.extend(0u32.to_le_bytes());
    h.extend(52u16.to_le_bytes());
    h.extend(0u16.to_le_bytes());
    h.extend(0u16.to_le_bytes());
    h.extend(40u16.to_le_bytes());
    h.extend((secs.len() as u16 + 1).to_le_bytes());
    h.extend((secs.len() as u16).to_le_bytes());
    out[..52].copy_from_slice(&h);
    out
}

fn text() -> Vec<u8> {
    (0..32u8).map(|i| 0x80 + i).collect()
}

const RO: &[u8] = b"build at Dec 22 2026 10:11:12\0path /home/a/proj/x.c\0";
const CC: &[u8] = b"\0GCC: (made up) 14.2.1 20241119\0";

fn file(tag: &str, bytes: &[u8]) -> PathBuf {
    let p = std::env::temp_dir().join(format!("kernel-cli-same-{}-{}-{tag}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, bytes).unwrap();
    p
}

fn sb(a: &[u8], b: &[u8], extra: &[&str]) -> (Option<i32>, String, String) {
    let (pa, pb) = (file("a", a), file("b", b));
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("same-build").arg(&pa).arg(&pb).args(extra).output().unwrap();
    let _ = (std::fs::remove_file(pa), std::fs::remove_file(pb));
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_same_bytes_and_the_same_compiler_pass() {
    let a = elf(&text(), RO, CC, b"");
    let (code, out, err) = sb(&a, &a, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("Same binary: the") && out.contains("PASS        Compiler recorded in .comment: GCC: (made up) 14.2.1 20241119. The same in both"), "{out}");
    // Same bytes but no compiler record: the build is the same, its tools are not recorded: Not checked.
    let a = elf(&text(), RO, b"", b"");
    let (code, out, _) = sb(&a, &a, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Same binary") && out.contains("here is no .comment section in") && !out.contains("PASS"), "{out}");
}

#[test]
fn a_date_or_a_path_is_named_only_when_the_bytes_show_it() {
    let a = elf(&text(), RO, CC, b"");
    let t = elf(&text(), b"build at Dec 23 2026 11:12:13\0path /home/a/proj/x.c\0", CC, b"");
    let (code, out, _) = sb(&a, &t, &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("section .rodata: same size 52 bytes, 4 bytes differ, the first at offset 0xe (address 0x800100e)"), "{out}");
    assert!(out.contains("likely cause, a date or time text: \"build at Dec 22 2026 10:11:12\" in A and \"build at Dec 23 2026 11:12:13\" in B"), "{out}");
    assert!(out.contains("No function or object of the symbol table has other bytes.") && !out.contains("section .text"), "{out}");
    let p = elf(&text(), b"build at Dec 22 2026 10:11:12\0path /home/b/proj/x.c\0", CC, b"");
    let (code, out, _) = sb(&a, &p, &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("1 byte differs, the first at offset 0x29"), "{out}");
    assert!(out.contains("likely cause, a path: \"path /home/a/proj/x.c\" in A and \"path /home/b/proj/x.c\" in B") && !out.contains("date or time text"), "{out}");
    // A difference in the code names the function and no cause.
    let mut code_b = text();
    code_b[20] = 0xff;
    let c = elf(&code_b, RO, CC, b"");
    let (code, out, _) = sb(&a, &c, &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("section .text: same size 32 bytes, 1 byte differs, the first at offset 0x14 (address 0x8000014)"), "{out}");
    assert!(out.contains("symbol func_b: other bytes (in .text, 16 and 16 bytes)") && !out.contains("symbol func_a"), "{out}");
    assert!(out.contains("No likely cause is named"), "{out}");
    // A longer .text: sizes differ, and the bytes are not compared one for one.
    let mut longer = text();
    longer.extend([0x90; 4]);
    let (code, out, _) = sb(&a, &elf(&longer, RO, CC, b""), &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("section .text: 32 bytes in A and 36 bytes in B (the size differs"), "{out}");
}

#[test]
fn another_compiler_a_missing_record_and_a_build_id_are_said() {
    let a = elf(&text(), RO, CC, b"");
    let (code, out, _) = sb(&a, &elf(&text(), RO, b"\0GCC: (made up) 13.2.1\0", b""), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Compiler recorded in .comment: A: GCC: (made up) 14.2.1 20241119; B: GCC: (made up) 13.2.1. The two builds record other compilers"), "{out}");
    let (code, out, _) = sb(&a, &elf(&text(), RO, b"", b""), &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("section .comment: only in A") && out.contains("Not checked") && out.contains("here is no .comment section in"), "{out}");
    let id_a = elf(&text(), RO, CC, b"ABCDEFGH");
    let id_b = elf(&text(), RO, CC, b"ABCDEFGX");
    let (code, out, _) = sb(&id_a, &id_b, &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("the build ID (.note.gnu.build-id) is the only section that differs: it was not made from the contents of the build"), "{out}");
}

#[test]
fn files_that_are_not_elf_are_compared_by_bytes() {
    let (a, b) = (b"fw built Dec 22 2026 10:11:12 end\0\0".to_vec(), b"fw built Dec 23 2026 10:11:12 end\0\0".to_vec());
    let (code, out, _) = sb(&a, &b, &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("same size, 1 byte differs, the first at offset 0xe. This is not an ELF pair") && out.contains("likely cause, a date or time text"), "{out}");
    let (code, out, _) = sb(&a, &a, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Same binary") && out.contains("is not an ELF file"), "{out}");
    let (code, out, _) = sb(&a, &elf(&text(), RO, CC, b""), &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("not an ELF pair"), "{out}");
}

#[test]
fn bad_input_is_refused() {
    let a = elf(&text(), RO, CC, b"");
    let (code, out, err) = sb(&a, &a[..40], &[]);
    assert_eq!((code, out.as_str()), (Some(2), ""), "{err}");
    assert!(err.contains("could not be read as an ELF"), "{err}");
    let (code, _, err) = sb(&a, b"", &[]);
    assert_eq!(code, Some(2));
    assert!(err.contains("is empty"), "{err}");
    assert_eq!(sb(&a, &a, &["--nope"]).0, Some(2));
    let p = file("a", &a);
    let bin = env!("CARGO_BIN_EXE_kernel-cli");
    for args in [vec!["same-build"], vec!["same-build", p.to_str().unwrap()], vec!["same-build", "/no/such/a", "/no/such/b"], vec!["same-build", p.to_str().unwrap(), p.to_str().unwrap(), p.to_str().unwrap()], vec!["same-build", "/tmp", "/tmp"]] {
        let out = Command::new(bin).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
    let _ = std::fs::remove_file(p);
}

#[test]
fn json_has_the_answers() {
    let a = elf(&text(), RO, CC, b"");
    let t = elf(&text(), b"build at Dec 23 2026 11:12:13\0path /home/a/proj/x.c\0", CC, b"");
    let (code, out, _) = sb(&a, &t, &["--json"]);
    assert_eq!(code, Some(1), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["exit"], 1);
    assert!(v["head"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().starts_with("likely cause, a date or time text")));
}

/// One file given twice is the same as itself, whatever the second build gave. Two copies of the bytes are two builds.
#[test]
fn one_file_twice_is_not_two_builds() {
    let p = file("once", &elf(&text(), RO, CC, b""));
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("same-build").arg(&p).arg(&p).output().unwrap();
    let _ = std::fs::remove_file(&p);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("are one file, so no second build was compared"));
}

/// A `.comment` section that holds only zeros names no compiler, in either file.
#[test]
fn a_comment_section_with_no_text_records_no_compiler() {
    let a = elf(&text(), RO, b"\0\0", b"");
    let (code, out, _) = sb(&a, &a, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked Compiler recorded in .comment") && !out.contains("PASS"), "{out}");
    let a = elf(&text(), RO, CC, b"");
    assert_eq!(sb(&a, &a, &[]).0, Some(0));
}

/// The last line is what a person reads. Two files that differ, with one compiler: one row fails (the same binary) and one
/// passes (the compiler), so 1 failed and 1 passed, and never "All". The exit code stays 1, as the help says.
#[test]
fn two_builds_that_differ_never_end_with_all_pass() {
    let a = elf(&text(), RO, CC, b"");
    let mut code_b = text();
    code_b[20] = 0xff;
    let b = elf(&code_b, RO, CC, b"");
    let (code, out, _) = sb(&a, &b, &[]);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(out.trim_end().lines().last(), Some("1 FAILED: same binary. 1 PASS."), "{out}");
    assert!(out.lines().any(|l| l.starts_with("FAIL        Same binary")), "{out}");
    let (code, out, _) = sb(&a, &b, &["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(v["exit"], 1, "{out}");
    assert_eq!(v["result"], "1 FAILED: same binary. 1 PASS.", "{out}");
    // Two compilers as well: both rows fail, and the exit code is 3. A file that is no ELF: 1 failed, 1 not checked, and 1.
    let (code, out, _) = sb(&a, &elf(&code_b, RO, b"\0GCC: (made up) 13.2.1\0", b""), &["--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(code, Some(3), "{out}");
    assert_eq!(v["exit"], 3, "{out}");
    assert!(v["result"].as_str().unwrap().starts_with("2 FAILED: same binary"), "{out}");
    let (code, out, _) = sb(b"one build", b"two build", &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.trim_end().lines().last().unwrap().starts_with("1 FAILED: same binary. 1 Not checked"), "{out}");
    // The same build twice still passes, with the same last line as before.
    let (code, out, _) = sb(&a, &a, &[]);
    assert_eq!((code, out.trim_end().lines().last()), (Some(0), Some("All 1 check PASS.")), "{out}");
}

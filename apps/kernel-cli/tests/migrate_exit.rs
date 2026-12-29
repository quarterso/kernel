//! `kernel-cli migrate` as a program, on made-up layouts of a settings struct and a made-up image. Hand sums (struct.pack in python3,
//! apart from the code): the old image of 16 bytes, little endian: version 1 (01 00), flags 5, mode 2, baud 9600 (80 25 00 00), gain 1.5
//! as f32 (00 00 c0 3f), timeout 30 (1e 00), legacy 0xbeef (ef be) = 01000502802500000000c03f1e00efbe.
//! The new struct has 32 bytes: version 2, flags 5, mode 2 as u16 at 3, gain 1.5 as f64 at 8, baud 9600 at 16, timeout_s 30 at 24,
//! retries 3 at 26, serial 01 02 03 04 at 28 = 0200050200000000000000000000f83f80250000000000001e00030001020304.
//! The eight rules cover: 1 move, 3 conversions of type (mode, gain), 1 rename (with its move), 1 drop, 2 defaults, 1 set = 8 lines of
//! coverage and 8 values, so 16 checks. Two fields (version, flags) did not change.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const OLD_L: &str = "# made-up layout, version 1
endian little
size 16
version u16 @0 = 1
flags   u8  @2 = 0
mode    u8  @3 = 1
baud    u32 @4 = 9600
gain    f32 @8 = 1.5
timeout u16 @12 = 30
legacy  u16 @14
";

const NEW_L: &str = "# made-up layout, version 2
endian little
size 32
version   u16 @0 = 2
flags     u8  @2 = 0
mode      u16 @3 = 1
gain      f64 @8 = 1.5
baud      u32 @16 = 115200
timeout_s u16 @24 = 30
retries   u8  @26 = 3
serial    bytes4 @28 = 0x01020304
";

const RULES: &str = "move baud
convert mode exact
convert gain exact
rename timeout timeout_s
drop legacy
default retries 3
default serial
set version 2
";

const EXPECT: &str = "version = 2
flags = 5
mode = 2
baud = 9600
gain = 1.5
timeout_s = 30
retries = 3
serial = 0x01020304
";

const OLD_IMG: &str = "01000502802500000000c03f1e00efbe";
const NEW_IMG: &str = "0200050200000000000000000000f83f80250000000000001e00030001020304";

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-cli-mg-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(d: &Path, name: &str, text: &str) -> String {
    std::fs::write(d.join(name), text).unwrap();
    d.join(name).display().to_string()
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
}

fn mg(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("migrate").args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// Two layouts, rules, an image (hex) and expected values: the command, and its answer.
fn case(old: &str, new: &str, rules: &str, image: &str, expect: &str) -> (Option<i32>, String, String) {
    let d = dir();
    let (o, n, r) = (put(&d, "old.txt", old), put(&d, "new.txt", new), put(&d, "rules.txt", rules));
    let img = d.join("old.bin");
    std::fs::write(&img, hex(image)).unwrap();
    let e = put(&d, "expect.txt", &format!("{expect}\n"));
    let img = img.display().to_string();
    let r = mg(&["--old", &o, "--new", &n, "--rules", &r, "--image", &img, "--expect", &e]);
    let _ = std::fs::remove_dir_all(&d);
    r
}

fn lay(endian: &str, size: usize, fields: &str) -> String {
    format!("endian {endian}\nsize {size}\n{fields}")
}

#[test]
fn every_change_is_covered_and_every_value_is_what_it_must_be() {
    let d = dir();
    let (o, n, r, e) = (put(&d, "old.txt", OLD_L), put(&d, "new.txt", NEW_L), put(&d, "rules.txt", RULES), put(&d, "expect.txt", EXPECT));
    let img = d.join("old.bin");
    std::fs::write(&img, hex(OLD_IMG)).unwrap();
    let img = img.display().to_string();
    let out_path = d.join("new.bin").display().to_string();
    let (code, out, err) = mg(&["--old", &o, "--new", &n, "--rules", &r, "--image", &img, "--expect", &e, "--out", &out_path]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    for l in [
        "PASS        Field mode: changes size and type, u8 to u16, by the rule \"convert mode exact\" in line 2",
        "PASS        Field baud: moves from offset 4 to 16 by the rule in line 1",
        "PASS        Field gain: changes size and type, f32 to f64, by the rule \"convert gain exact\" in line 3",
        "PASS        Field timeout: renamed to timeout_s by the rule in line 4; moves from offset 12 to 24, with the rename",
        "PASS        Field legacy: u16 at offset 14 is lost. Dropped by the rule in line 5",
        "PASS        Field retries: new, u8 at offset 26, takes 3 by the rule in line 6",
        "PASS        Field serial: new, bytes4 at offset 28, takes 0x01020304 by the rule in line 7",
        "PASS        Field version: set to 2 by the rule in line 8",
        "PASS        Value version: 2 by the rule in line 8. Equals the value typed, 2",
        "PASS        Value flags: 5 from flags at offset 2. Equals the value typed, 5",
        "PASS        Value mode: 2 from mode at offset 3, u8 to u16. Equals the value typed, 2",
        "PASS        Value baud: 9600 from baud at offset 4. Equals the value typed, 9600",
        "PASS        Value gain: 1.5 from gain at offset 8, f32 to f64. Equals the value typed, 1.5",
        "PASS        Value timeout_s: 30 from timeout at offset 12. Equals the value typed, 30",
        "PASS        Value retries: 3 by the default of the rule in line 6. Equals the value typed, 3",
        "PASS        Value serial: 0x01020304 by the default of the rule in line 7. Equals the value typed, 0x01020304",
    ] {
        assert!(out.contains(l), "{l}\n{out}");
    }
    assert!(out.contains("All 16 checks PASS.") && out.contains("fields that did not change: 2") && out.contains("old: old.txt, 16 bytes, little endian, 7 fields"), "{out}");
    assert!(out.contains("--out: the migrated image of 32 bytes was written to"), "{out}");
    assert_eq!(std::fs::read(&out_path).unwrap(), hex(NEW_IMG));
    // The json lists the changes and the values.
    let (_, json, _) = mg(&["--old", &o, "--new", &n, "--rules", &r, "--image", &img, "--expect", &e, "--json"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["values"].as_array().unwrap().len(), 8);
    assert_eq!(v["values"][4]["field"], "baud");
    assert_eq!(v["values"][4]["offset"], 16);
    assert!(v["changes"].as_array().unwrap().iter().any(|c| c["field"] == "legacy" && c["change"] == "lost"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_change_with_no_rule_fails_and_says_which_line_to_write() {
    let d = dir();
    let (o, n, e) = (put(&d, "old.txt", OLD_L), put(&d, "new.txt", NEW_L), put(&d, "expect.txt", EXPECT));
    let img = d.join("old.bin");
    std::fs::write(&img, hex(OLD_IMG)).unwrap();
    let img = img.display().to_string();
    let wants: [(&str, &str); 8] = [
        ("move baud", "FAIL        Field baud: moves from offset 4 to 16 and no rule covers it: write \"move baud\""),
        ("convert mode exact", "FAIL        Field mode: changes size and type, u8 to u16, and no rule covers it: write \"convert mode exact\" (or saturate, pad, truncate)"),
        ("convert gain exact", "FAIL        Field gain: changes size and type, f32 to f64, and no rule covers it: write \"convert gain exact\""),
        ("rename timeout timeout_s", "FAIL        Field timeout: u16 at offset 12 is not in the new layout. No rule covers it: write \"drop timeout\""),
        ("drop legacy", "FAIL        Field legacy: u16 at offset 14 is not in the new layout. No rule covers it: write \"drop legacy\" if its value is no longer needed"),
        ("default retries 3", "FAIL        Field retries: new, u8 at offset 26, and nothing says what it holds after a migration. Needs a default: write \"default retries VALUE\""),
        ("default serial", "FAIL        Field serial: new, bytes4 at offset 28, and nothing says what it holds after a migration"),
        ("set version 2", "FAIL        Value version: 1 from version at offset 0. Must be 2"),
    ];
    for (drop, line) in wants {
        let rules: String = RULES.lines().filter(|l| *l != drop).map(|l| format!("{l}\n")).collect();
        let r = put(&d, "rules.txt", &rules);
        let (code, out, _) = mg(&["--old", &o, "--new", &n, "--rules", &r, "--image", &img, "--expect", &e]);
        assert_eq!(code, Some(3), "without {drop}: {out}");
        assert!(out.contains(line), "without {drop}: {out}");
    }
    // A field whose change is not covered is not given a value: Not checked, and the run says so.
    let r = put(&d, "rules2.txt", &RULES.replace("move baud\n", ""));
    let (_, out, _) = mg(&["--old", &o, "--new", &n, "--rules", &r, "--image", &img, "--expect", &e]);
    assert!(out.contains("Not checked Value baud. A change of the field is not covered by a rule, so no value was migrated"), "{out}");
    // No image: the coverage alone, and the run is Not checked.
    let r = put(&d, "rules3.txt", RULES);
    let (code, out, _) = mg(&["--old", &o, "--new", &n, "--rules", &r]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked Run on an image. No --image and --expect were given"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_rename_to_the_name_of_another_field_does_not_lose_that_field_without_a_word() {
    // a = 7 and b = 9. The new struct has only b, and the rule gives it the value of a: the 9 is lost.
    let (old, new) = (lay("little", 2, "a u8 @0\nb u8 @1\n"), lay("little", 1, "b u8 @0\n"));
    let (code, out, err) = case(&old, &new, "rename a b\n", "0709", "b = 7\n");
    assert_eq!(code, Some(3), "{out}{err}");
    assert!(out.contains("FAIL        Field b: u8 at offset 1 is lost: a rename gives its name to another field"), "{out}");
    let (code, out, err) = case(&old, &new, "rename a b\ndrop b\n", "0709", "b = 7\n");
    assert_eq!(code, Some(0), "{out}{err}");
    let (code, _, err) = case(&old, &new, "rename a b\nrename b b\n", "0709", "b = 7\n");
    assert!(code == Some(2) && err.contains("line 1 renames another field to b already"), "{err}");
}

#[test]
fn a_wrong_value_a_missing_value_and_an_old_rule_are_told() {
    let d = dir();
    let (o, n, r) = (put(&d, "old.txt", OLD_L), put(&d, "new.txt", NEW_L), put(&d, "rules.txt", RULES));
    let img = d.join("old.bin");
    std::fs::write(&img, hex(OLD_IMG)).unwrap();
    let img = img.display().to_string();
    let out_path = d.join("new.bin").display().to_string();
    let wrong = put(&d, "wrong.txt", &EXPECT.replace("baud = 9600", "baud = 19200"));
    let (code, out, _) = mg(&["--old", &o, "--new", &n, "--rules", &r, "--image", &img, "--expect", &wrong, "--out", &out_path]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Value baud: 9600 from baud at offset 4. Must be 19200"), "{out}");
    assert!(out.contains("--out: ") && out.contains("was not written, since not every value passed") && !Path::new(&out_path).exists(), "{out}");
    // A field with no value typed is Not checked.
    let missing = put(&d, "missing.txt", &EXPECT.replace("serial = 0x01020304\n", ""));
    let (code, out, _) = mg(&["--old", &o, "--new", &n, "--rules", &r, "--image", &img, "--expect", &missing]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked Value serial. 0x01020304 by the default of the rule in line 7; no value was typed for it in the expect file, so it is not held"), "{out}");
    // A rule that covers no change is told: exit 1 when all else passes.
    let more = put(&d, "more.txt", &format!("{RULES}move flags\n"));
    let good = put(&d, "good.txt", EXPECT);
    let (code, out, _) = mg(&["--old", &o, "--new", &n, "--rules", &more, "--image", &img, "--expect", &good]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("Old rule, line 9: \"move flags\" covers no change between the two layouts.") && out.contains("All 16 checks PASS."), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn conversions_of_type_pass_or_fail_by_their_mode() {
    let l = |ty: &str, size: usize| lay("little", size, &format!("v {ty} @0\n"));
    let rules = |mode: &str| format!("convert v {mode}\n");
    // (old type, size, new type, size, mode, image, expected, exit, text)
    let cases: Vec<(&str, usize, &str, usize, &str, &str, &str, i32, &str)> = vec![
        ("u16", 2, "u8", 1, "exact", "2c01", "v = 255", 3, "FAIL        Value v: the migration fails: 300 does not fit u8 (0 to 255)"),
        ("u16", 2, "u8", 1, "saturate", "2c01", "v = 255", 0, "PASS        Value v: 255 from v at offset 0, u16 to u8. Equals the value typed, 255"),
        ("u16", 2, "u8", 1, "exact", "2a00", "v = 42", 0, "PASS        Value v: 42 from v at offset 0, u16 to u8. Equals the value typed, 42"),
        ("i16", 2, "u16", 2, "exact", "ffff", "v = 0", 3, "does not fit u16 (0 to 65535)"),
        ("i16", 2, "u16", 2, "saturate", "ffff", "v = 0", 0, "PASS        Field v: changes type, i16 to u16, by the rule \"convert v saturate\" in line 1"),
        ("u16", 2, "i16", 2, "exact", "409c", "v = 0", 3, "the migration fails: 40000 does not fit i16 (-32768 to 32767)"),
        ("f32", 4, "u16", 2, "exact", "00004040", "v = 3", 0, "PASS        Value v: 3 from v at offset 0, f32 to u16. Equals the value typed, 3"),
        ("f32", 4, "u16", 2, "exact", "00002040", "v = 2", 3, "the migration fails: 2.5 is not a whole number"),
        ("f32", 4, "u16", 2, "saturate", "00004040", "v = 3", 3, "FAIL        Field v: changes size and type, f32 to u16, and the rule in line 1 does not fit: saturate is for one integer type into another"),
        ("u32", 4, "f32", 4, "exact", "00000001", "v = 16777216", 0, "PASS        Value v: 16777216 from v at offset 0, u32 to f32"),
        ("u32", 4, "f32", 4, "exact", "01000001", "v = 16777216", 3, "the migration fails: 16777217 is not exact in f32"),
        ("f64", 8, "f32", 4, "exact", "000000000000f83f", "v = 1.5", 0, "PASS        Value v: 1.5 from v at offset 0, f64 to f32"),
        ("f64", 8, "f32", 4, "exact", "9a9999999999b93f", "v = 0.1", 3, "the migration fails: 0.1 loses digits in f32"),
        ("bytes4", 4, "bytes6", 6, "pad", "aabbccdd", "v = 0xAABBCCDD0000", 0, "PASS        Value v: 0xaabbccdd0000 from v at offset 0, bytes4 to bytes6"),
        ("bytes4", 4, "bytes2", 2, "truncate", "aabb0000", "v = 0xaabb", 0, "PASS        Value v: 0xaabb from v at offset 0, bytes4 to bytes2"),
        ("bytes4", 4, "bytes2", 2, "truncate", "aabb0001", "v = 0xaabb", 3, "the migration fails: the part that is cut off is not all zero"),
        ("bytes4", 4, "bytes2", 2, "pad", "aabb0000", "v = 0xaabb", 3, "pad does not fit bytes4 to bytes2: use pad to grow, truncate to shrink"),
        ("u16", 2, "u32", 4, "pad", "0100", "v = 1", 3, "pad is for bytesN, not u16 to u32"),
        ("bytes4", 4, "u32", 4, "exact", "01000000", "v = 1", 3, "bytes and numbers are not converted into each other"),
    ];
    for (ot, os, nt, ns, mode, img, exp, code, text) in cases {
        let (c, out, err) = case(&l(ot, os), &l(nt, ns), &rules(mode), img, exp);
        assert_eq!(c, Some(code), "{ot} to {nt} {mode}: {out} {err}");
        assert!(out.contains(text), "{ot} to {nt} {mode}: {out}");
    }
}

#[test]
fn byte_order_changes_and_floats_are_held_as_their_type_stores_them() {
    let old = lay("big", 2, "v u16 @0\n");
    let new = lay("little", 2, "v u16 @0\n");
    let (code, out, _) = case(&old, &new, "# nothing to carry over: the layout is the same, the byte order is not\n", "0102", "v = 258");
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        Value v: 258 from v at offset 0. Equals the value typed, 258") && out.contains("All 1 check PASS."), "{out}");
    // The same struct in the other byte order: the stored bytes are the other way round.
    let d = dir();
    let (o, n, r, e) = (put(&d, "o.txt", &old), put(&d, "n.txt", &new), put(&d, "r.txt", "# none\n"), put(&d, "e.txt", "v = 258\n"));
    let img = d.join("i.bin");
    std::fs::write(&img, hex("0102")).unwrap();
    let outp = d.join("o.bin").display().to_string();
    let (code, _, _) = mg(&["--old", &o, "--new", &n, "--rules", &r, "--image", img.to_str().unwrap(), "--expect", &e, "--out", &outp]);
    assert_eq!(code, Some(0));
    assert_eq!(std::fs::read(&outp).unwrap(), hex("0201"));
    let _ = std::fs::remove_dir_all(&d);
    // 0.1 as an f32 is cdcccc3d. Typed as 0.1 it is the same f32; typed as 0.10000001 it is the next one.
    let f = lay("little", 4, "g f32 @0\n");
    let (code, out, _) = case(&f, &f, "# none\n", "cdcccc3d", "g = 0.1");
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        Value g: 0.1 from g at offset 0"), "{out}");
    let (code, out, _) = case(&f, &f, "# none\n", "cdcccc3d", "g = 0.10000001");
    assert_eq!(code, Some(3), "{out}");
    // Bytes of the old image that no field owns, and are not zero, are Not checked.
    let gap = lay("little", 4, "a u8 @0\nb u8 @2\n");
    let (code, out, _) = case(&gap, &gap, "# none\n", "01ff0200", "a = 1\nb = 2");
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("1 non-zero byte at offset 1 belong to no field of the old layout"), "{out}");
    let (code, _, _) = case(&gap, &gap, "# none\n", "01000200", "a = 1\nb = 2");
    assert_eq!(code, Some(0));
    // A value that is not a number cannot be held.
    let (code, out, _) = case(&f, &f, "# none\n", "0000c07f", "g = 1");
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("is not a number (NaN or infinity)"), "{out}");
}

#[test]
fn bad_input_is_refused_with_its_line() {
    let d = dir();
    let (n, r) = (put(&d, "new.txt", NEW_L), put(&d, "rules.txt", RULES));
    let layouts: Vec<(&str, &str)> = vec![
        ("size 4\na u8 @0\n", "endian is needed (little or big): it is not guessed"),
        ("endian little\na u8 @0\n", "size is needed"),
        ("endian little\nsize 4\na u7 @0\n", "line 3: the type of a is missing or not known"),
        ("endian little\nsize 4\na u8 @0\na u8 @1\n", "line 4: the field a is there twice"),
        ("endian little\nsize 2\na u32 @0\n", "the field a ends at byte 4, past the size 2"),
        ("endian little\nsize 4\na u16 @0\nb u16 @1\n", "the fields a and b overlap"),
        ("endian little\nsize 4\na u8 @0 = 300\n", "line 3: the default of a: 300 does not fit u8 (0 to 255)"),
        ("endian little\nsize 4\na u8 @x\n", "the offset @x is not a whole number"),
        ("endian little\nsize 4\na u8 @0", "the last line has no line end"),
        ("endian little\nendian big\nsize 4\na u8\n", "line 2: endian is given twice"),
        ("endian middle\nsize 4\na u8\n", "line 1: write endian little or endian big"),
        ("endian little\nsize 4\n1x u8\n", "is not a field name or a known word"),
        ("endian little\nsize 4\na bytes2 @0 = 0x01\n", "is not 4 hex digits after 0x"),
        ("endian little\nsize 4\na u8 @0 foo\n", "\"foo\" is not read: write NAME TYPE"),
        ("endian little\nsize 0\na u8\n", "write size and a whole number of bytes"),
        ("endian little\nsize 4\n", "no field is described"),
        ("endian little\nsize 4\na u8 @0 =\n", "a = needs a value after it"),
        ("endian little\nsize 4\na u8 @0 @1\n", "the offset is there twice"),
        ("endian little\nsize 4\na f32 @0 = nan\n", "is not a number"),
        ("endian little\nsize 4\na u8 @0 = -1\n", "-1 does not fit u8"),
        ("", "is empty"),
    ];
    for (i, (text, why)) in layouts.into_iter().enumerate() {
        let o = put(&d, &format!("old{i}.txt"), text);
        let (code, out, err) = mg(&["--old", &o, "--new", &n, "--rules", &r]);
        assert_eq!(code, Some(2), "{text:?}: {err}");
        assert!(err.contains(why) && out.is_empty(), "{text:?}: {err}");
    }
    let o = put(&d, "old.txt", OLD_L);
    let rules: Vec<(&str, &str)> = vec![
        ("jump baud\n", "line 1: the word jump is not a rule"),
        ("move\n", "line 1: move has the wrong number of words (0 after the verb)"),
        ("move a b\n", "move has the wrong number of words (2 after the verb)"),
        ("convert mode fast\n", "line 1: the mode fast is not known: write exact, saturate, pad or truncate"),
        ("move baud\nmove baud\n", "line 2: the same rule (\"move baud\") is in line 1 already"),
        ("rename a b c\n", "the wrong number of words"),
        ("move baud", "the last line has no line end"),
        ("default retries lots\nmove baud\n", "the default of retries"),
        ("set version abc\n", "rules line 1: set version: \"abc\" is not a whole number"),
        ("default serial 0x01\n", "is not 8 hex digits after 0x"),
        ("", "is empty"),
    ];
    for (i, (text, why)) in rules.into_iter().enumerate() {
        let f = put(&d, &format!("rules{i}.txt"), text);
        let (code, out, err) = mg(&["--old", &o, "--new", &n, "--rules", &f]);
        assert_eq!(code, Some(2), "{text:?}: {err}");
        assert!(err.contains(why) && out.is_empty(), "{text:?}: {err}");
    }
    let img = d.join("old.bin");
    std::fs::write(&img, hex(OLD_IMG)).unwrap();
    let short = d.join("short.bin");
    std::fs::write(&short, hex("0100")).unwrap();
    let (img, short) = (img.display().to_string(), short.display().to_string());
    let e = put(&d, "expect.txt", EXPECT);
    let bad_expect: Vec<(&str, &str)> = vec![
        ("nothing = 1\n", "line 1: nothing is not a field of the new layout"),
        ("baud 9600\n", "line 1: write NAME = VALUE"),
        ("baud = 9600\nbaud = 9600\n", "line 2: baud is there twice"),
        ("baud = abc\n", "line 1: baud: \"abc\" is not a whole number"),
        ("flags = 300\n", "flags: 300 does not fit u8"),
        ("serial = 0x0102\n", "serial: \"0x0102\" is not 8 hex digits after 0x"),
        ("# only a comment\n", "no value is written"),
    ];
    for (i, (text, why)) in bad_expect.into_iter().enumerate() {
        let f = put(&d, &format!("exp{i}.txt"), text);
        let (code, out, err) = mg(&["--old", &o, "--new", &n, "--rules", &r, "--image", &img, "--expect", &f]);
        assert_eq!(code, Some(2), "{text:?}: {err}");
        assert!(err.contains(why) && out.is_empty(), "{text:?}: {err}");
    }
    let options: Vec<(Vec<&str>, &str)> = vec![
        (vec!["--new", &n, "--rules", &r], "--old is needed"),
        (vec!["--old", &o, "--rules", &r], "--new is needed"),
        (vec!["--old", &o, "--new", &n], "--rules is needed"),
        (vec!["--old", &o, "--new", &n, "--rules", &r, "--image", &img], "--image and --expect go together"),
        (vec!["--old", &o, "--new", &n, "--rules", &r, "--expect", &e], "--image and --expect go together"),
        (vec!["--old", &o, "--new", &n, "--rules", &r, "--out", "x.bin"], "--out needs --image and --expect"),
        (vec!["--old", &o, "--new", &n, "--rules", &r, "--image", &short, "--expect", &e], "the image has 2 bytes and the old layout old.txt says 16"),
        (vec!["--old", &o, "--new", &n, "--rules", &r, "--image", "/no/such.bin", "--expect", &e], "cannot be read"),
        (vec!["--old", &o, "--new", &n, "--rules", &r, "--wat"], "not an option of this command"),
        (vec!["--old", &o, "--old", &o, "--new", &n, "--rules", &r], "--old is given twice"),
    ];
    for (args, why) in options {
        let (code, out, err) = mg(&args);
        assert_eq!(code, Some(2), "{args:?}: {err}");
        assert!(err.contains(why) && out.is_empty(), "{args:?}: {err}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

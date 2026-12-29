//! `kernel-cli hexview` as a program, on made-up files. The records were made by a separate python3 script (checksums worked out
//! there, not by the Rust code): Intel HEX sets the linear base 0x0800 (so 0x08000000), then 16 bytes 00..0F at 0x08000000, 16 bytes
//! DE AD BE EF 11 22 33 44 55 66 77 88 99 AA BB CC at 0x08000010, the text "Hello!!" and a zero at 0x08000100, a start address
//! 0x080001C5 and the end record. By hand: 16 + 16 + 8 = 40 bytes in two blocks, from 0x08000000 to 0x08000107 (0x108 = 264 bytes from
//! the first to the last), one gap 0x08000020 to 0x080000ff of 0x100 - 0x20 = 224 bytes. The S-record file holds the same bytes as
//! S3 records, with a header S0 "HDR", a count record S5 of 3, and the start record S7.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const H1: &str = ":020000040800F2";
const H2: &str = ":10000000000102030405060708090A0B0C0D0E0F78";
const H3: &str = ":10001000DEADBEEF112233445566778899AABBCC7A";
const H3_BAD: &str = ":10001000DEADBEEF112233445566778899AABBCC7B";
const H4: &str = ":0801000048656C6C6F212100C1";
const H5: &str = ":04000005080001C529";
const H6: &str = ":00000001FF";

const S0: &str = "S00600004844521B";
const S1: &str = "S31508000000000102030405060708090A0B0C0D0E0F6A";
const S2: &str = "S31508000010DEADBEEF112233445566778899AABBCC6C";
const S2_BAD: &str = "S31508000010DEADBEEF112233445566778899AABBCC6D";
const S3: &str = "S30D0800010048656C6C6F212100B3";
const S5: &str = "S5030003F9";
const S7: &str = "S705080001C52C";

fn hex_file(lines: &[&str]) -> String {
    lines.iter().map(|l| format!("{l}\n")).collect()
}

fn good_hex() -> String {
    hex_file(&[H1, H2, H3, H4, H5, H6])
}

fn good_srec() -> String {
    hex_file(&[S0, S1, S2, S3, S5, S7])
}

fn tmp(tag: &str, bytes: &[u8]) -> PathBuf {
    let p = std::env::temp_dir().join(format!("kernel-cli-hx-{}-{}-{tag}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, bytes).unwrap();
    p
}

fn hv_bytes(content: &[u8], args: &[&str]) -> (Option<i32>, String, String) {
    let p = tmp("file", content);
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("hexview").arg(&p).args(args).output().unwrap();
    let _ = std::fs::remove_file(&p);
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn hv(content: &str, args: &[&str]) -> (Option<i32>, String, String) {
    hv_bytes(content.as_bytes(), args)
}

#[test]
fn an_intel_hex_file_is_summed_up_with_the_hand_numbers() {
    let (code, out, err) = hv(&good_hex(), &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("format: Intel HEX") && out.contains("records: 6"), "{out}");
    assert!(out.contains("address range: 0x08000000 to 0x08000107 (264 bytes from the first to the last, 40 of them in the file)"), "{out}");
    assert!(out.contains("blocks: 2") && out.contains("gaps: 1: 0x08000020 to 0x080000ff (224 bytes)"), "{out}");
    assert!(out.contains("start address: 0x080001c5"), "{out}");
    assert!(out.contains("PASS        Checksums: 6 records, all good") && out.contains("PASS        End of file record: there, and last"), "{out}");
    assert!(out.contains("PASS        Data in the file: 40 bytes") && out.contains("All 5 checks PASS."), "{out}");
    // Windows line ends and blank lines change nothing.
    let crlf = good_hex().replace('\n', "\r\n\r\n");
    let (code, out, _) = hv(&crlf, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("address range: 0x08000000 to 0x08000107"), "{out}");
}

#[test]
fn an_s_record_file_has_the_same_numbers() {
    let (code, out, err) = hv(&good_srec(), &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("format: S-record") && out.contains("header: HDR") && out.contains("start address: 0x080001c5"), "{out}");
    assert!(out.contains("address range: 0x08000000 to 0x08000107 (264 bytes from the first to the last, 40 of them in the file)"), "{out}");
    assert!(out.contains("gaps: 1: 0x08000020 to 0x080000ff (224 bytes)") && out.contains("PASS        End record (S7, S8 or S9): there, and last"), "{out}");
    assert!(out.contains("All 5 checks PASS."), "{out}");
}

#[test]
fn a_bad_checksum_is_told_with_its_line_and_the_byte_it_should_be() {
    let (code, out, _) = hv(&hex_file(&[H1, H2, H3_BAD, H4, H5, H6]), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Checksums: 1 of 6 records are wrong, the first at line 3: the check byte should be 7A and is 7B"), "{out}");
    assert!(out.contains("The data of such a record is shown, and is not to be trusted") && out.contains("address range: 0x08000000 to 0x08000107"), "{out}");
    let (code, out, _) = hv(&hex_file(&[S0, S1, S2_BAD, S3, S5, S7]), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Checksums: 1 of 6 records are wrong, the first at line 3: the check byte should be 6C and is 6D"), "{out}");
    // A change of one data byte that leaves the check byte alone is a bad checksum too.
    let flipped = good_hex().replace("DEADBEEF", "DEADBEEE");
    let (code, out, _) = hv(&flipped, &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("the check byte should be 7B and is 7A"), "{out}");
}

#[test]
fn a_cut_file_a_stray_line_and_records_after_the_end_are_told() {
    let (code, out, _) = hv(&hex_file(&[H1, H2, H3, H4, H5]), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        End of file record: missing. The file may be cut off"), "{out}");
    let (code, out, _) = hv(&hex_file(&[S0, S1, S2, S3, S5]), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        End record (S7, S8 or S9): missing. The file may be cut off"), "{out}");
    let (code, out, _) = hv(&hex_file(&[H1, H2, "hello", H3, H4, H5, H6]), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Records are well formed: 1 records, the first at line 3: the line does not start with :"), "{out}");
    let (code, out, _) = hv(&hex_file(&[H1, H2, H3, H4, H5, H6, ":020200000102F9"]), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        End of file record: records come after it, from line 7"), "{out}");
    let (code, out, _) = hv(&hex_file(&[S0, S1, S2, S3, S5, S7, "S307080002000102EB"]), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("records come after it, from line 7"), "{out}");
    // A count record that is not the number of data records.
    let (code, out, _) = hv(&hex_file(&[S0, S1, S2, S3, "S5030002FA", S7]), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Count record: line 5: the count record says 2 and 3 data records came before it"), "{out}");
}

#[test]
fn malformed_records_are_told_and_never_dropped() {
    for (bad, want) in [
        (":0G", "the record is not hex digits in pairs"),
        (":0100000", "the record is not hex digits in pairs"),
        (":0000", "the record is too short"),
        (":03000000AABB", "the length field says 3 data bytes and the record has 1"),
        (":00000006FA", "the record type 06 is not known"),
        (":0200000401", "the length field says 2 data bytes and the record has 0"),
        (":00000004FC", "a record of type 04 has the wrong size (0 bytes)"),
        (":0100000100FE", "the end record has data"),
    ] {
        let (code, out, _) = hv(&hex_file(&[H1, H2, bad, H6]), &[]);
        assert_eq!(code, Some(3), "{bad}: {out}");
        assert!(out.contains("FAIL        Records are well formed") && out.contains(want), "{bad} wants {want}: {out}");
    }
    for (bad, want) in [("S", "the line does not start with S and a digit"), ("SX1234", "the line does not start with S and a digit"), ("S3", "the record is too short"), ("S3GG", "the record is not hex digits in pairs"), ("S30D08", "the record is too short"), ("S4030000FC", "the record type S4 is not known"), ("S1050000AAFF", "the count says 5 bytes after it and the record has 4")] {
        let (code, out, _) = hv(&hex_file(&[S0, S1, bad, S7]), &[]);
        assert_eq!(code, Some(3), "{bad}: {out}");
        assert!(out.contains("FAIL        Records are well formed") && out.contains(want), "{bad} wants {want}: {out}");
    }
}

#[test]
fn two_records_on_the_same_address_overlap_and_the_lower_address_stands() {
    let (code, out, _) = hv(&hex_file(&[H1, H2, ":08000800AAAAAAAAAAAAAAAAA0", H3, H4, H5, H6]), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Data does not overlap: 1 overlaps, the first of 8 bytes at 0x08000008 (line 3)"), "{out}");
    let (code, out, _) = hv(&hex_file(&[H1, H2, ":08000800AAAAAAAAAAAAAAAAA0", H3, H4, H5, H6]), &["--dump", "0x08000008", "--length", "8"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("0x08000008: 08 09 0a 0b 0c 0d 0e 0f"), "the bytes of the first record stand: {out}");
    // The blocks are joined in the order of the addresses, not of the file, and the words have to say that.
    assert!(out.contains("the record that starts at the lower address stands") && !out.contains("first record in the file stands"), "{out}");
}

#[test]
fn a_search_finds_bytes_over_two_records_and_never_over_a_gap() {
    let (code, out, _) = hv(&good_hex(), &["--find", "DE AD BE EF"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("found DE AD BE EF: 1 at 0x08000010"), "{out}");
    let (code, out, _) = hv(&good_hex(), &["--find", "0x0E,0x0F,0xDE"]);
    assert_eq!(code, Some(1), "records 2 and 3 touch: {out}");
    assert!(out.contains("found 0E 0F DE: 1 at 0x0800000e"), "{out}");
    let (code, out, _) = hv(&good_hex(), &["--find", "CC48"]);
    assert_eq!(code, Some(0), "CC ends one block and 48 starts the next, with a gap between: {out}");
    assert!(out.contains("found CC 48: none"), "{out}");
    let (code, out, _) = hv(&good_hex(), &["--find-text", "Hello"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("found text \"Hello\": 1 at 0x08000100"), "{out}");
    // Every place is told, also where matches overlap: 00 00 in 00 00 00 is found twice.
    let (code, out, _) = hv_bytes(&[0, 0, 0, 7], &["--find", "00 00", "--base", "0x1000"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("found 00 00: 2 at 0x00001000, 0x00001001"), "{out}");
    // A failed check beats a find in the exit code.
    let (code, out, _) = hv(&hex_file(&[H1, H2, H3_BAD, H4, H5, H6]), &["--find", "DE AD"]);
    assert_eq!(code, Some(3), "{out}");
}

#[test]
fn a_dump_shows_the_bytes_and_a_gap_as_dots() {
    let (code, out, _) = hv(&good_hex(), &["--dump", "0x08000008", "--length", "16"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Bytes from 0x08000008 (16 of them):"), "{out}");
    assert!(out.contains("0x08000008: 08 09 0a 0b 0c 0d 0e 0f de ad be ef 11 22 33 44 |.............\"3D|"), "{out}");
    let (code, out, _) = hv(&good_hex(), &["--dump", "0x0800001c", "--length", "8"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("0x0800001c: 99 aa bb cc .. .. .. ..") && out.contains("|....    |"), "{out}");
    // 20 bytes make two rows.
    let (_, out, _) = hv(&good_hex(), &["--dump", "0", "--length", "20"]);
    assert!(out.contains("0x00000000: .. .. .. ..") && out.contains("0x00000010: .. .. .. .."), "{out}");
}

#[test]
fn a_binary_has_no_checksums_so_that_is_not_checked() {
    let bin = [0x41u8, 0x42, 0x43, 0, 1, 2, 3, 0x4a, 0x4b, 0x4c];
    let (code, out, err) = hv_bytes(&bin, &["--base", "0x08000000"]);
    assert_eq!((code, err.as_str()), (Some(5), ""), "{out}");
    assert!(out.contains("format: binary, placed at 0x08000000") && out.contains("address range: 0x08000000 to 0x08000009 (10 bytes from the first to the last, 10 of them in the file)"), "{out}");
    assert!(out.contains("Not checked Checksums. A raw binary has none") && out.contains("1 Not checked"), "{out}");
    let (code, out, _) = hv_bytes(&bin, &["--base", "0x08000000", "--find", "4A 4B"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("found 4A 4B: 1 at 0x08000007"), "{out}");
    let (code, out, _) = hv_bytes(&bin, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("format: binary (the addresses are offsets from the start of the file)") && out.contains("address range: 0x00000000 to 0x00000009"), "{out}");
    // A text file that starts with a colon is a binary when it is told so.
    let (code, out, _) = hv(":not hex at all\n", &["--format", "bin"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("format: binary"), "{out}");
    let (code, out, _) = hv(":not hex at all\n", &[]);
    assert_eq!(code, Some(3), "{out}");
    // The format can be named too: the HEX file read as S-records has no S line in it.
    let (code, out, _) = hv(&good_hex(), &["--format", "srec"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("the line does not start with S and a digit"), "{out}");
}

#[test]
fn the_json_has_the_rows_and_the_exit() {
    let (code, out, _) = hv(&good_hex(), &["--json", "--find", "DE AD"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("\"exit\": 1") && out.contains("\"what\": \"Checksums\"") && out.contains("\"address range\""), "{out}");
}

#[test]
fn bad_input_is_refused_with_the_reason() {
    let good = good_hex();
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["--base", "0x1000"], "--base is for a binary file"),
        (vec!["--format", "xml"], "write bin, ihex or srec"),
        (vec!["--find", "D"], "is not bytes in hex"),
        (vec!["--find", "ZZ"], "is not bytes in hex"),
        (vec!["--find", ""], "no bytes"),
        (vec!["--find-text", ""], "--find-text is empty"),
        (vec!["--dump", "0x1000"], "go together"),
        (vec!["--length", "8"], "go together"),
        (vec!["--dump", "0x1000", "--length", "0"], "is not between 1 and 4096"),
        (vec!["--dump", "0x1000", "--length", "4097"], "is not between 1 and 4096"),
        (vec!["--dump", "0x1000", "--length", "abc"], "is not a number"),
        (vec!["--dump", "0xZZ", "--length", "8"], "is not an address"),
        (vec!["--dump", "-1", "--length", "8"], "is not an address"),
        (vec!["--no-such"], "is not an option of this command"),
    ];
    for (args, want) in cases {
        let (code, out, err) = hv(&good, &args);
        assert_eq!(code, Some(2), "{args:?}: {out} {err}");
        assert!(out.is_empty() && err.contains(want), "{args:?} wants {want}: {err}");
    }
    for (base, want) in [("0x", "is not an address"), ("abc", "is not a number"), ("-5", "is not an address"), ("0xffffffffffffffff", "pass the largest 64-bit address")] {
        let (code, _, err) = hv_bytes(&[1, 2, 3], &["--base", base]);
        assert_eq!((code, err.contains(want)), (Some(2), true), "{base}: {err}");
    }
    let (code, _, err) = hv("", &[]);
    assert_eq!((code, err.contains("is empty")), (Some(2), true), "{err}");
    let (code, _, err) = hv_bytes(&[0xff, 0xfe, 0x3a], &["--format", "ihex"]);
    assert_eq!((code, err.contains("is not text (not UTF-8)")), (Some(2), true), "{err}");
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("hexview").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("1 file needed, 0 given"));
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("hexview").arg("/no/such/file.hex").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot be read"));
    let dir = std::env::temp_dir();
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("hexview").arg(&dir).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("is not a file"));
}

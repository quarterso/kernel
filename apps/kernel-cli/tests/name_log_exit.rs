//! Row 32: `kernel-cli name-log LOG --elf ELF`, on a saved log, through the real program.
//!
//! Real files: crash-sample/thermometer.elf (clang, build ID 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c, Fault_Handler and
//! read_sensor) and crash-sample/gcc-thermometer.elf (arm-none-eabi-gcc 14.2, build ID b23555ba5616de04312fa3bf7247b21894a430af).
//! Worked by hand from the tests of the crash page (apps/kernel/tests/crash.rs, line 198): address 0x08000050 of thermometer.elf
//! is in read_sensor, main.c line 26; 0x08000077 is the return address that the sample crash.txt calls lr.
//! The logs are written here, in the way a board prints a fault. They are not captured from a board.

use std::path::{Path, PathBuf};
use std::process::Command;

const CLANG_ID: &str = "5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c";
const GCC_ID: &str = "b23555ba5616de04312fa3bf7247b21894a430af";

fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/crash-sample").join(name)
}

struct Run {
    code: Option<i32>,
    out: String,
    err: String,
}

fn name_log(tag: &str, log: &[u8], elf: &Path, extra: &[&str]) -> Run {
    let dir = std::env::temp_dir().join(format!("kernel-namelog-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("board.log");
    std::fs::write(&f, log).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("name-log").arg(&f).arg("--elf").arg(elf).args(extra).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Run { code: o.status.code(), out: String::from_utf8_lossy(&o.stdout).into_owned(), err: String::from_utf8_lossy(&o.stderr).into_owned() }
}

fn log(id: Option<&str>) -> String {
    let mut t = "boot: thermometer 1.4\n".to_string();
    if let Some(id) = id {
        t += &format!("build id {id}\n");
    }
    t + "temp=23.5\nHardFault at pc 0x08000050, lr 0x08000077, r2=0x706d6574\n"
}

#[test]
fn a_log_of_this_build_is_named_to_function_and_line() {
    let r = name_log("same", log(Some(CLANG_ID)).as_bytes(), &sample("thermometer.elf"), &[]);
    assert_eq!((r.code, r.err.as_str()), (Some(0), ""), "{}", r.out);
    assert!(r.out.starts_with("PASS: The board runs this ELF"), "{}", r.out);
    assert!(r.out.contains("line 4: HardFault at pc 0x08000050"), "{}", r.out);
    assert!(r.out.contains("0x08000050  read_sensor, main.c:26"), "{}", r.out);
    assert!(!r.out.contains("not proven"), "{}", r.out);
    let j = name_log("same-json", log(Some(CLANG_ID)).as_bytes(), &sample("thermometer.elf"), &["--json"]);
    let v: serde_json::Value = serde_json::from_str(&j.out).unwrap();
    assert_eq!((v["result"].as_str(), v["exit"].as_i64(), v["names"][0]["line"].as_i64(), v["names"][0]["proven"].as_bool()), (Some("PASS"), Some(0), Some(4), Some(true)), "{}", j.out);
    assert!(v["names"][0]["name"].as_str().unwrap().starts_with("read_sensor, main.c:26"));
}

#[test]
fn an_elf_of_another_build_names_nothing() {
    // The log is the clang build's, the ELF is the gcc build's: the digits differ at the first one (5 and b).
    let r = name_log("other", log(Some(CLANG_ID)).as_bytes(), &sample("gcc-thermometer.elf"), &[]);
    assert_eq!(r.code, Some(3), "{}", r.out);
    assert!(r.out.starts_with("FAIL: No address was named."), "{}", r.out);
    assert!(r.out.contains("differ at digit 1") && r.out.contains("another build"), "{}", r.out);
    assert!(!r.out.contains("read_sensor") && !r.out.contains("0x08000050  "), "no name is given: {}", r.out);
    // One digit off at the end is the same.
    let near = format!("{}{}", &CLANG_ID[..39], "d");
    let r = name_log("near", log(Some(&near)).as_bytes(), &sample("thermometer.elf"), &[]);
    assert_eq!(r.code, Some(3), "{}", r.out);
    assert!(!r.out.contains("read_sensor"), "{}", r.out);
    // The last build ID in the log is the one that runs now: a board that restarted into another build.
    let two = format!("build id {GCC_ID}\nreset\n{}", log(Some(CLANG_ID)));
    assert_eq!(name_log("two-a", two.as_bytes(), &sample("thermometer.elf"), &[]).code, Some(0));
    let two = format!("build id {CLANG_ID}\nreset\n{}", log(Some(GCC_ID)));
    assert_eq!(name_log("two-b", two.as_bytes(), &sample("thermometer.elf"), &[]).code, Some(3));
}

#[test]
fn a_log_without_a_build_id_is_named_but_never_proven() {
    for (tag, text) in [("none", log(None)), ("short", log(Some("5e1f0c0")))] {
        let r = name_log(tag, text.as_bytes(), &sample("thermometer.elf"), &[]);
        assert_eq!(r.code, Some(5), "{tag}: {}", r.out);
        assert!(r.out.starts_with("Not checked: The names are not proven."), "{tag}: {}", r.out);
        assert!(r.out.contains("read_sensor, main.c:26") && r.out.contains("(not proven)"), "{tag}: {}", r.out);
    }
    let j = name_log("none-json", log(None).as_bytes(), &sample("thermometer.elf"), &["--json"]);
    let v: serde_json::Value = serde_json::from_str(&j.out).unwrap();
    assert_eq!((v["exit"].as_i64(), v["names"][0]["proven"].as_bool()), (Some(5), Some(false)), "{}", j.out);
}

#[test]
fn nothing_to_name_is_not_a_pass() {
    // A matching build ID but no address in the code: not checked, said so.
    let r = name_log("noaddr", format!("build id {CLANG_ID}\ntemp=23.5 count 12345\n").as_bytes(), &sample("thermometer.elf"), &[]);
    assert_eq!(r.code, Some(5), "{}", r.out);
    assert!(r.out.contains("nothing was named"), "{}", r.out);
    // An empty log and a log of blank lines.
    for (tag, text) in [("empty", ""), ("blank", "\n\n \n")] {
        let r = name_log(tag, text.as_bytes(), &sample("thermometer.elf"), &[]);
        assert_eq!(r.code, Some(5), "{tag}: {}", r.out);
        assert!(r.out.contains("nothing was named"), "{tag}: {}", r.out);
    }
    // Addresses that are not code (RAM, a count) are not named.
    let r = name_log("ram", format!("build id {CLANG_ID}\nsp 0x20004fd0 r1 0x000000ff\n").as_bytes(), &sample("thermometer.elf"), &[]);
    assert_eq!(r.code, Some(5), "{}", r.out);
}

#[test]
fn bad_input_is_2_and_names_what_was_wrong() {
    let elf = sample("thermometer.elf");
    // A log that is not text.
    let r = name_log("binary", &[0xff, 0xfe, 0x00, 0x80], &elf, &[]);
    assert_eq!(r.code, Some(2));
    assert!(r.out.is_empty() && r.err.contains("is not text"), "{} {}", r.out, r.err);
    // An ELF that is a text file, and one that is not there.
    let r = name_log("badelf", log(None).as_bytes(), &sample("release-make.sh"), &[]);
    assert_eq!(r.code, Some(2), "{}", r.out);
    let r = name_log("noelf", log(None).as_bytes(), &sample("nothing.elf"), &[]);
    assert_eq!(r.code, Some(2), "{}", r.out);
    // No log, no --elf, an option that is not one.
    for args in [vec!["name-log"], vec!["name-log", "--elf", sample("thermometer.elf").to_str().unwrap()], vec!["name-log", "x.log", "--elf", sample("thermometer.elf").to_str().unwrap(), "--bogus"]] {
        let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(&args).output().unwrap();
        assert_eq!(o.status.code(), Some(2), "{args:?}");
    }
    let r = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["name-log", "/nonexistent/board.log", "--elf"]).arg(sample("thermometer.elf")).output().unwrap();
    assert_eq!(r.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&r.stderr).contains("cannot be read"));
}

/// Cut at every byte, the log never gives a name that the missing part would have taken away, and never panics.
#[test]
fn a_log_cut_anywhere_is_never_named_from_another_build() {
    let full = log(Some(CLANG_ID));
    let bytes = full.as_bytes();
    for n in 0..=bytes.len() {
        let cut = &bytes[..n];
        let on_clang = name_log("cut", cut, &sample("thermometer.elf"), &[]);
        let code = on_clang.code.unwrap_or(-1);
        assert!([0, 5].contains(&code), "cut at {n}: {code} {}", on_clang.out);
        // A pass needs at least 8 digits of the real ID to have been printed: before that it is never 0.
        let id_at = full.find(CLANG_ID).unwrap();
        if code == 0 {
            assert!(n >= id_at + 8, "cut at {n} passed with fewer than 8 digits of the ID");
            assert!(on_clang.out.contains("read_sensor, main.c:26") || on_clang.out.contains("nothing was named"), "cut at {n}: {}", on_clang.out);
        }
        // On the other build's ELF no cut of the log is ever a pass, and every name that is given says it is not proven.
        let on_gcc = name_log("cut-g", cut, &sample("gcc-thermometer.elf"), &[]);
        assert!([3, 5].contains(&on_gcc.code.unwrap_or(-1)), "cut at {n}: {:?} {}", on_gcc.code, on_gcc.out);
        for l in on_gcc.out.lines().filter(|l| l.starts_with("    0x")) {
            assert!(l.contains("not proven"), "cut at {n}: {l}");
        }
    }
}

/// A saved log can hold two builds: a crash of the old one, a new flash, the boot of the new one. The crash printed before is
/// not named from the new ELF as proven, and what another build printed is not named at all.
#[test]
fn a_line_belongs_to_the_build_printed_above_it_and_not_to_the_last_one() {
    let elf = sample("thermometer.elf");
    let crash = "HardFault at pc 0x08000050\n";
    // Before the first ID: named, not proven.
    let r = name_log("before", format!("{crash}reset\nbuild id {CLANG_ID}\nready\n").as_bytes(), &elf, &[]);
    assert_eq!(r.code, Some(5), "{}", r.out);
    assert!(r.out.contains("read_sensor, main.c:26  (not proven)"), "{}", r.out);
    // The old build crashed, the new one booted and is this ELF: the old crash gets no name.
    let r = name_log("old", format!("build id {GCC_ID}\n{crash}reset\nbuild id {CLANG_ID}\nready\n").as_bytes(), &elf, &[]);
    assert_eq!(r.code, Some(3), "{}", r.out);
    assert!(!r.out.contains("read_sensor"), "{}", r.out);
    // Both crashed: line 5 is named, line 2 is not, and that is said.
    let r = name_log("both", format!("build id {GCC_ID}\n{crash}reset\nbuild id {CLANG_ID}\n{crash}").as_bytes(), &elf, &[]);
    assert_eq!(r.code, Some(5), "{}", r.out);
    assert!(r.out.contains("another build printed them: line 2.") && r.out.contains("line 5: ") && !r.out.contains("line 2: "), "{}", r.out);
    assert_eq!(r.out.matches("read_sensor").count(), 1, "{}", r.out);
    // The crash of this ELF, and then another build was flashed: the crash stays named.
    let r = name_log("later", format!("build id {CLANG_ID}\n{crash}reset\nbuild id {GCC_ID}\nready\n").as_bytes(), &elf, &[]);
    assert_eq!(r.code, Some(0), "{}", r.out);
}

/// ESP-IDF prints the ELF's SHA-256 at the end of a crash: it is about the crash above it, and not about what came before that.
#[test]
fn a_crash_that_ends_with_the_sha256_of_its_elf_is_named_from_it() {
    let elf = sample("thermometer.elf");
    let sum = kernel::crash::program::Program::open(&elf).unwrap().sha256;
    let crash = |id: &str| format!("pc 0x08000050\nGuru Meditation Error: Core 0 panic'ed\nBacktrace: 0x08000050:0x20004fd0\n\nELF file SHA256: {id}\n\nRebooting...\n");
    let r = name_log("sha", crash(&sum[..16]).as_bytes(), &elf, &[]);
    assert_eq!(r.code, Some(5), "line 1 stands before the crash: {}", r.out);
    let proven: Vec<bool> = r.out.lines().filter(|l| l.starts_with("    0x")).map(|l| !l.contains("not proven")).collect();
    assert_eq!(proven, [false, true], "{}", r.out);
    let r = name_log("sha-other", crash("00112233445566778899").lines().skip(1).map(|l| format!("{l}\n")).collect::<String>().as_bytes(), &elf, &[]);
    assert_eq!(r.code, Some(3), "{}", r.out);
}

/// A few damaged bytes at a reset do not make the log unreadable, and an address on such a line is not proven.
#[test]
fn damaged_bytes_are_read_and_not_trusted() {
    let elf = sample("thermometer.elf");
    let mut t = b"\xff\xfe\x00".to_vec();
    t.extend(log(Some(CLANG_ID)).as_bytes());
    assert_eq!(name_log("noise", &t, &elf, &[]).code, Some(0));
    t.extend(b"pc \xff0x08000050\n");
    let r = name_log("hurt", &t, &elf, &[]);
    assert!(r.code == Some(5) && r.out.contains("damaged bytes"), "{:?} {}", r.code, r.out);
    // No line end after the last address.
    let r = name_log("open-end", format!("build id {CLANG_ID}\npc 0x08000050").as_bytes(), &elf, &[]);
    assert!(r.code == Some(5) && r.out.contains("has no line end"), "{:?} {}", r.code, r.out);
}

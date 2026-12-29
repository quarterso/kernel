//! Row 129 through the program: the components of a linker map compared with a list of known vulnerabilities. The map
//! is written by hand, and each answer follows from the order of the version numbers: 1.2.9 and 1.2.11 are before 1.2.13.

use std::process::Command;

const MAP: &str = "Linker script and memory map\n\n.text           0x08000000      0x400\n .text.a        0x08000000      0x100 main.o\n .text.b        0x08000100      0x100 third_party/tiny/libtiny.a(tiny.o)\n .text.c        0x08000200      0x100 third_party/zed/libzed.a(zed.o)\n .text.d        0x08000300      0x100 third_party/bare/bare.o\n";
const FAULTS: &str = "component,versions,id,note\ntiny,<1.4.0,CVE-0000-0001,old overflow\ntiny,>=1.4.0,none,read at the maker\nzed,<1.2.13,CVE-0000-0002,heap overflow\nzed,all,none,read at the maker\nbare,all,none,read at the maker\n";

#[test]
fn row_129_a_listed_vulnerability_fails_and_an_unknown_version_never_passes() {
    let d = std::env::temp_dir().join(format!("kernel-sbom-faults-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for n in ["tiny", "zed", "bare"] {
        std::fs::create_dir_all(d.join("third_party").join(n)).unwrap();
    }
    std::fs::write(d.join("third_party/tiny/library.json"), "{\"version\":\"1.4.0\"}").unwrap();
    std::fs::write(d.join("fw.map"), MAP).unwrap();
    std::fs::write(d.join("faults.csv"), FAULTS).unwrap();
    let zed = |v: &str| std::fs::write(d.join("third_party/zed/library.json"), format!("{{\"version\":\"{v}\"}}")).unwrap();
    let run = |faults: &str| {
        let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).current_dir(&d).args(["sbom", "--map", "fw.map", "--repo", ".", "--faults", faults]).output().unwrap();
        (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
    };
    let count = |t: &str, word: &str| t.lines().filter(|l| l.starts_with(word)).count();
    for old in ["1.2.9", "1.2.11"] {
        zed(old);
        let (code, out) = run("faults.csv");
        assert_eq!((code, count(&out, "FAIL"), count(&out, "PASS")), (3, 1, 1), "{out}");
        assert!(out.contains("zed CVE-0000-0002") && out.contains(&format!("version {old}")), "{out}");
    }
    zed("1.2.13");
    let (code, out) = run("faults.csv");
    // tiny and zed pass; bare has no version, and without --elf no version is held against the program.
    assert_eq!((code, count(&out, "PASS"), count(&out, "Not checked")), (5, 2, 2), "{out}");
    std::fs::write(d.join("third_party/bare/library.json"), "{\"version\":\"2.0\"}").unwrap();
    let (code, out) = run("faults.csv");
    assert_eq!((code, count(&out, "PASS")), (5, 3), "{out}");
    assert!(out.contains("give --elf and --marks"), "{out}");
    // A name that is spelt wrong, and versions that cannot be read.
    std::fs::write(d.join("typo.csv"), FAULTS.to_string() + "zde,all,CVE-0000-0003,x\n").unwrap();
    let (code, out) = run("typo.csv");
    assert!(code == 5 && out.contains("Rows for zde"), "{out}");
    std::fs::write(d.join("bad.csv"), "component,versions,id\nzed,< 1.2,CVE-0000-0004\n").unwrap();
    let (code, out) = run("bad.csv");
    assert!(code == 2 && out.contains("line 2"), "{out}");
    // A second copy of zed, of another version: linked beside the first, it gets no answer for both.
    std::fs::create_dir_all(d.join("vendor/zed")).unwrap();
    std::fs::write(d.join("vendor/zed/library.json"), "{\"version\":\"1.2.9\"}").unwrap();
    std::fs::write(d.join("fw.map"), MAP.to_string() + " .text.e        0x08000400      0x100 vendor/zed/libzed.a(zed.o)\n").unwrap();
    let (code, out) = run("faults.csv");
    assert_eq!((code, count(&out, "PASS")), (5, 2), "{out}");
    assert!(out.contains("Linked from 2 places"), "{out}");
    // One copy built elsewhere in the project, two folders that disagree; and one from outside the project.
    for place in ["build/libzed.a", "/opt/elsewhere/libzed.a"] {
        std::fs::write(d.join("fw.map"), MAP.replace("third_party/zed/libzed.a", place)).unwrap();
        let (code, out) = run("faults.csv");
        assert_eq!((code, count(&out, "PASS")), (5, 2), "{place}: {out}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

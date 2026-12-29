//! Row 129 whole: a bill of materials of a real program, linked here by GCC from two libraries, with each version read out of
//! the program itself and compared with a list of known vulnerabilities. By hand: 1.2.11 is before 1.2.13.
//! The NVD is played by a stand-in for curl, with answers in the form of its API 2.0 that were written by hand. Nothing is
//! downloaded, and the real NVD was not asked.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, host_elf, run};

const FAULTS: &str = "component,versions,id,note\nzed,<1.2.13,CVE-0000-0002,heap overflow\nzed,all,none,read at the maker\ntiny,all,none,read at the maker\n";
const MARKS: &str = "component,text\nzed,zed {version} Copyright\ntiny,\"Tiny library, version {version}\"\n";

fn zed(v: &str) -> String {
    format!("const char zed_note[] = \" zed {v} Copyright Somebody \";\nint zed(int x) {{ return x + zed_note[1]; }}\n")
}

fn build(p: &Project) {
    for f in ["zed", "tiny"] {
        run("gcc", &["-O1", "-c", &format!("third_party/{f}/{f}.c"), "-o", &format!("third_party/{f}/{f}.o")], &p.root);
        let _ = std::fs::remove_file(p.root.join(format!("third_party/{f}/lib{f}.a")));
        run("ar", &["rcs", &format!("third_party/{f}/lib{f}.a"), &format!("third_party/{f}/{f}.o")], &p.root);
    }
    // Without the C library, so that the two are all that is linked.
    run("gcc", &["-O1", "-nostdlib", "-static", "-Wl,-e,main", "main.c", "third_party/zed/libzed.a", "third_party/tiny/libtiny.a", "-Wl,-Map=fw.map", "-o", "fw.elf"], &p.root);
}

#[test]
fn row_129_each_version_is_read_out_of_the_program_and_looked_up() {
    if !host_elf() {
        return;
    }
    let p = Project::new("sbom129", &[
        ("main.c", "int zed(int); int tiny(int);\nint main(void) { return zed(1) + tiny(2); }\n"),
        ("third_party/zed/zed.c", &zed("1.2.13")),
        ("third_party/zed/library.json", "{\"version\":\"1.2.13\"}"),
        ("third_party/tiny/tiny.c", "const char tiny_says[] = \"Tiny library, version 2.0.\";\nint tiny(int x) { return x + tiny_says[0]; }\n"),
        ("third_party/tiny/library.json", "{\"version\":\"2.0\"}"),
        ("faults.csv", FAULTS),
        ("marks.csv", MARKS),
    ]);
    build(&p);
    let ask = || p.cli(&["sbom", "--map", "fw.map", "--repo", ".", "--faults", "faults.csv", "--elf", "fw.elf", "--marks", "marks.csv"]);
    let (code, out) = ask();
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("zed: linked, version 1.2.13") && out.contains("tiny: linked, version 2.0"), "{out}");
    // The folder was brought up to 1.2.13, and the library that is linked is still the old one.
    p.put("third_party/zed/zed.c", &zed("1.2.11"));
    build(&p);
    let (code, out) = ask();
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("the program carries 1.2.11, the folder says 1.2.13") && out.contains("zed CVE-0000-0002"), "{out}");
    // A library that does not say its version is not passed, and neither is a map of another build.
    p.put("third_party/zed/zed.c", "int zed(int x) { return x; }\n");
    let (code, out) = ask();
    assert_eq!(code, 3, "the ELF is still the old one: {out}");
    build(&p);
    let (code, out) = ask();
    assert!(code == 5 && out.contains("does not carry its text"), "{out}");
    let map = p.read("fw.map");
    p.put("main.c", "int zed(int); int tiny(int);\nint main(void) { return zed(1) * tiny(2) + zed(3) * tiny(4) + zed(5); }\n");
    build(&p);
    p.put("fw.map", &map);
    let (code, out) = ask();
    assert!(code == 2 && out.contains("not the program of this map"), "{out}");
    p.put("marks.csv", "component,text\nzed,no place for it\n");
    assert_eq!(ask().0, 2);
}

/// Two pages for zed, no CVE for tiny, and a dictionary that knows tiny.
fn answers(p: &Project) {
    let page = |start: usize, id: &str, entry: &str| format!("{{\"resultsPerPage\":1,\"startIndex\":{start},\"totalResults\":2,\"format\":\"NVD_CVE\",\"version\":\"2.0\",\"timestamp\":\"2026-12-24T10:00:00.000\",\"vulnerabilities\":[{{\"cve\":{{\"id\":\"{id}\",\"vulnStatus\":\"Analyzed\",\"descriptions\":[{{\"lang\":\"en\",\"value\":\"heap overflow in zed\"}}],\"configurations\":[{{\"nodes\":[{{\"operator\":\"OR\",\"negate\":false,\"cpeMatch\":[{entry}]}}]}}]}}}}]}}");
    p.put("answers/zed0", &page(0, "CVE-2020-0001", "{\"vulnerable\":true,\"criteria\":\"cpe:2.3:a:zed_project:zed:*:*:*:*:*:*:*:*\",\"versionEndExcluding\":\"1.2.13\"}"));
    p.put("answers/zed1", &page(1, "CVE-2021-0002", "{\"vulnerable\":true,\"criteria\":\"cpe:2.3:a:zed_project:zed:1.3.0:*:*:*:*:*:*:*\"}"));
    p.put("answers/tiny", "{\"resultsPerPage\":0,\"startIndex\":0,\"totalResults\":0,\"timestamp\":\"2026-12-24T10:00:00.000\",\"vulnerabilities\":[]}");
    p.put("answers/name", "{\"resultsPerPage\":1,\"startIndex\":0,\"totalResults\":3,\"timestamp\":\"2026-12-24T10:00:00.000\",\"products\":[{}]}");
    let at = p.root.display();
    // Word 9 is the file to write, and word 11 the address.
    p.put("bin/curl", &format!("#!/bin/sh\necho \"${{11}}\" >> {at}/asked.txt\ncase \"${{11}}\" in\n*cves/2.0*startIndex=0*a:zed_project:zed) cp {at}/answers/zed0 \"$9\";;\n*cves/2.0*startIndex=1*a:zed_project:zed) cp {at}/answers/zed1 \"$9\";;\n*cves/2.0*startIndex=0*a:tiny:tiny) cp {at}/answers/tiny \"$9\";;\n*cpes/2.0*a:tiny:tiny) cp {at}/answers/name \"$9\";;\n*) echo no such page >&2; exit 22;;\nesac\n"));
    run("chmod", &["755", "bin/curl"], &p.root);
}

#[test]
fn row_129_the_cves_of_each_library_are_looked_up_in_the_nvd() {
    if !host_elf() {
        return;
    }
    let p = Project::new("nvd129", &[
        ("main.c", "int zed(int); int tiny(int);\nint main(void) { return zed(1) + tiny(2); }\n"),
        ("third_party/zed/zed.c", &zed("1.2.13")),
        ("third_party/zed/library.json", "{\"version\":\"1.2.13\"}"),
        ("third_party/tiny/tiny.c", "const char tiny_says[] = \"Tiny library, version 2.0.\";\nint tiny(int x) { return x + tiny_says[0]; }\n"),
        ("third_party/tiny/library.json", "{\"version\":\"2.0\"}"),
        ("cpes.csv", "component,cpe\nzed,a:zed_project:zed\ntiny,a:tiny:tiny\n"),
        ("marks.csv", MARKS),
    ]);
    build(&p);
    answers(&p);
    let path = format!("{}:{}", p.root.join("bin").display(), std::env::var("PATH").unwrap());
    let ask = |more: &[&str]| {
        let args = [&["sbom", "--map", "fw.map", "--repo", ".", "--nvd", "nvd", "--cpes", "cpes.csv", "--elf", "fw.elf", "--marks", "marks.csv"][..], more].concat();
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(args).current_dir(&p.root).env("PATH", &path).env("HOME", &p.base).output().unwrap();
        (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
    };
    // Nothing was asked yet, so nothing is known.
    let (code, out) = ask(&[]);
    assert!(code == 5 && out.contains("Not looked up") && !p.root.join("asked.txt").exists(), "{out}");
    // Both pages of zed are asked for; tiny has no CVE, and the dictionary says that there is such a product.
    let (code, out) = ask(&["--online"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("none of the 2 CVEs that the NVD had for a:zed_project:zed on 2026-12-24") && out.contains("none of the 0 CVEs that the NVD had for a:tiny:tiny"), "{out}");
    let asked = p.read("asked.txt");
    assert!(asked.lines().count() == 4 && asked.lines().all(|l| l.starts_with("https://services.nvd.nist.gov/rest/json/")), "{asked}");
    // The program carries an older zed: the kept answers say so, and nothing is asked again.
    p.put("third_party/zed/zed.c", &zed("1.2.11"));
    p.put("third_party/zed/library.json", "{\"version\":\"1.2.11\"}");
    build(&p);
    let (code, out) = ask(&[]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("zed CVE-2020-0001: version 1.2.11 is vulnerable (before 1.2.13). Heap overflow in zed") && !out.contains("CVE-2021-0002") && p.read("asked.txt") == asked, "{out}");
    // A page that is missing, a product that the NVD does not know, and a library without a product are never passed.
    std::fs::remove_file(p.root.join("nvd/a_zed_project_zed-1.json")).unwrap();
    p.put("nvd/a_tiny_tiny-name.json", "{\"totalResults\":0,\"products\":[]}");
    let (code, out) = ask(&[]);
    assert!(code == 5 && out.contains("a_zed_project_zed-1.json is not there") && out.contains("knows no product a:tiny:tiny"), "{out}");
    p.put("cpes.csv", "component,cpe\ntiny,a:tiny:tiny\n");
    let (code, out) = ask(&[]);
    assert!(code == 5 && out.contains("no product of the NVD in the file of --cpes"), "{out}");
    p.put("cpes.csv", "component,cpe\ntiny,tiny\n");
    assert_eq!(ask(&[]).0, 2);
}

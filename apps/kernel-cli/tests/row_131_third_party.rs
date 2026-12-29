//! Row 131, third-party software with its known faults, through the program: a library in its folder, a file that somebody
//! copied into the project's own folder, and the register that has to have both.

#[path = "jobs_c/common.rs"]
mod common;
use common::Project;

const HEAD: &str = "name,version,path,supplier,purpose,faults-source,reviewed\n";
const TINY: &str = "tiny,1.2.0,third_party/tiny,Tiny Project,parsing,https://example.invalid/tiny/issues,2026-03-01\n";
const CRC: &str = "crc,2019,src/crc.c,J. Someone,checksum,https://example.invalid/crc,2026-03-01\n";
const FAULTS: &str = "name,version,id,description,effect,decision,reason\ntiny,1.2.0,T-1,overflow of long names,none,not-affected,names are at most 8 long and checked before\ncrc,2019,none,,,,\n";

// Stand-ins and links as Linux and macOS make them.
#[cfg(unix)]
#[test]
fn row_131_every_third_party_part_is_listed_with_its_known_faults() {
    let p = Project::new("soup131", &[
        ("third_party/tiny/library.json", "{\"version\":\"1.2.0\"}"),
        ("third_party/tiny/tiny.c", "// Copyright 2020 Tiny Project\nint t;\n"),
        ("src/main.c", "/*\n * Copyright (c) 2026 Acme Motors Inc.\n * The above copyright notice shall be included in all copies.\n */\nint main(void) { return 0; }\n"),
        ("src/crc.c", "/* SPDX-FileCopyrightText: 2019 J. Someone\n   SPDX-License-Identifier: MIT */\nint crc;\n"),
        ("list.csv", &format!("{HEAD}{TINY}{CRC}")),
        ("faults.csv", FAULTS),
    ]);
    let ask = || p.cli(&["soup", "--repo", ".", "--list", "list.csv", "--faults", "faults.csv", "--own", "Acme Motors", "--max-age", "90", "--today", "2026-05-01"]);
    let (code, out) = p.cli(&["soup", "--repo", ".", "--list", "list.csv", "--faults", "faults.csv", "--own", "Acme Motors", "--out", "register.md"]);
    assert_eq!(code, 0, "{out}");
    let doc = p.read("register.md");
    assert!(doc.contains("| tiny | 1.2.0 | third_party/tiny | Tiny Project |") && doc.contains("| crc | 2019 | src/crc.c |") && doc.contains("| tiny | 1.2.0 | T-1 | overflow of long names |"), "{doc}");
    assert_eq!(ask().0, 0);
    // A link may lead to copied code; one to a text does not matter.
    std::os::unix::fs::symlink("list.csv", p.root.join("notes.txt")).unwrap();
    assert_eq!(ask().0, 0);
    std::os::unix::fs::symlink("main.c", p.root.join("src/other.c")).unwrap();
    let (code, out) = ask();
    assert!(code == 5 && out.contains("other.c (a link)"), "{out}");
    std::fs::remove_file(p.root.join("src/other.c")).unwrap();
    // The copied file is not in the list.
    p.put("list.csv", &format!("{HEAD}{TINY}"));
    let (code, out) = ask();
    assert!(code == 3 && out.contains("File src/crc.c") && out.contains("J. Someone") && !out.contains("File src/main.c"), "{out}");
    // Nobody said whether faults are known, one is not decided, and one was read 120 days ago (1 January to 1 May).
    p.put("list.csv", &format!("{HEAD}{TINY}{CRC}"));
    p.put("faults.csv", &FAULTS.replace("crc,2019,none,,,,\n", ""));
    let (code, out) = ask();
    assert!(code == 5 && out.contains("No row in the faults file"), "{out}");
    p.put("faults.csv", &FAULTS.replace("not-affected", "open"));
    assert_eq!(ask().0, 3);
    p.put("faults.csv", FAULTS);
    p.put("list.csv", &format!("{HEAD}{TINY}{CRC}").replace("2026-03-01", "2026-01-01"));
    let (code, out) = ask();
    assert!(code == 3 && out.contains("more than 90 days"), "{out}");
    // A file with no notice cannot be told from a copied one, and a notice of yours does not cover the one below it.
    p.put("list.csv", &format!("{HEAD}{TINY}{CRC}"));
    p.put("src/copyright.c", "/* The copyright: */\nint note;\n");
    let (code, out) = ask();
    assert!(code == 5 && out.contains("1 source file(s) in your own folders have no notice") && !out.contains("File src/copyright.c"), "{out}");
    p.put("src/copyright.c", "// Copyright 2026 Acme Motors Inc.\n// Portions Copyright 2011 R. Other\nint note;\n");
    let (code, out) = ask();
    assert!(code == 3 && out.contains("File src/copyright.c") && out.contains("R. Other"), "{out}");
}

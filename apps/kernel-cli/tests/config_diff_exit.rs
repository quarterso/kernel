//! `kernel-cli config-diff` as a program, on made-up files. Kconfig: OLD has A, B, C, D, E, F (6 symbols), NEW has A, B, C, D, E,
//! G, H (7). B went 115200 -> 9600 and C went from "is not set" (n) to y: 2 changed. G and H are new: 2 added. F is gone: 1 removed.
//! E is 0x10 in one and 16 in the other: the same number. Devicetree: 5 nodes in each; the uart changed 2 properties, i2c0 is added,
//! gpio0 is removed, `/chosen` lost 1 property; the phandle numbers differ and are not reported.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const OLD: &str = "# Zephyr made up\nCONFIG_A=y\nCONFIG_B=115200\n# CONFIG_C is not set\nCONFIG_D=\"hello\"\nCONFIG_E=0x10\nCONFIG_F=y\n";
const NEW: &str = "CONFIG_A=y\nCONFIG_B=9600\nCONFIG_C=y\nCONFIG_D=\"hello\"\nCONFIG_E=16\n# CONFIG_G is not set\nCONFIG_H=y\n";
const RULES: &str = "# rules\nCONFIG_C must be y\nCONFIG_B must be 115200\nCONFIG_H must be set\nCONFIG_G must be unset\nCONFIG_A must not be y\nCONFIG_D must be \"hello\"\nCONFIG_F must be y\n";

const DTS_OLD: &str = "/dts-v1/;\n\n/ {\n\tmodel = \"board\"; /* made up */\n\tsoc {\n\t\tuart0: serial@4000 {\n\t\t\tcompatible = \"vendor,uart\";\n\t\t\tstatus = \"okay\";\n\t\t\tcurrent-speed = <115200>;\n\t\t\tphandle = <0x1>;\n\t\t};\n\t\tgpio0: gpio@5000 {\n\t\t\tstatus = \"okay\";\n\t\t};\n\t};\n\tchosen {\n\t\tzephyr,console = &uart0;\n\t};\n};\n";
const DTS_NEW: &str = "/dts-v1/;\n\n/ {\n\tmodel = \"board\";\n\tsoc {\n\t\tuart0: serial@4000 {\n\t\t\tcompatible = \"vendor,uart\";\n\t\t\tstatus = \"disabled\";\n\t\t\tcurrent-speed = <9600>;\n\t\t\tphandle = <0x2>;\n\t\t};\n\t\ti2c0: i2c@6000 {\n\t\t\tstatus = \"okay\";\n\t\t};\n\t};\n\tchosen {\n\t};\n};\n";

fn file(tag: &str, text: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("kernel-cli-cfg-{}-{}-{tag}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, text).unwrap();
    p
}

fn cd(old: &str, new: &str, rules: Option<&str>, extra: &[&str]) -> (Option<i32>, String, String) {
    let (a, b) = (file("old", old), file("new", new));
    let r = rules.map(|r| file("rules", r));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kernel-cli"));
    cmd.arg("config-diff").arg(&a).arg(&b);
    if let Some(r) = &r {
        cmd.arg("--rules").arg(r);
    }
    let out = cmd.args(extra).output().unwrap();
    for p in [Some(a), Some(b), r].into_iter().flatten() {
        let _ = std::fs::remove_file(p);
    }
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn kconfig_added_removed_and_changed_are_found_and_not_set_is_n() {
    let (code, out, err) = cd(OLD, NEW, None, &[]);
    assert_eq!((code, err.as_str()), (Some(1), ""), "{out}");
    assert!(out.contains("symbols: 6 in ") && out.contains(", 7 in ") && out.contains("added, removed, changed: 2, 1, 2"), "{out}");
    for line in ["changed CONFIG_B: 115200 -> 9600", "changed CONFIG_C: n -> y", "added CONFIG_G=n", "added CONFIG_H=y", "removed CONFIG_F (was y)"] {
        assert!(out.contains(line), "{line}: {out}");
    }
    assert!(!out.contains("CONFIG_E") && !out.contains("CONFIG_A") && !out.contains("CONFIG_D"), "the same number is not a change: {out}");
    // Not set and =n are one thing; the same file twice differs in nothing.
    let (code, out, _) = cd("CONFIG_X=y\n# CONFIG_Y is not set\n", "CONFIG_X=y\nCONFIG_Y=n\n", None, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("No symbol differs"), "{out}");
    // sdkconfig has long comment blocks: they are not read as settings.
    let sdk = "#\n# Automatically generated file. DO NOT EDIT.\n# Espressif IoT Development Framework (ESP-IDF) Project Configuration\n#\nCONFIG_IDF_TARGET=\"esp32\"\n#\n# Serial flasher config\n#\nCONFIG_ESPTOOLPY_FLASHSIZE_4MB=y\n# end of Serial flasher config\n";
    let (code, out, _) = cd(sdk, &sdk.replace("4MB=y", "4MB=n"), None, &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("changed CONFIG_ESPTOOLPY_FLASHSIZE_4MB: y -> n"), "{out}");
}

#[test]
fn rules_pass_fail_or_are_not_checked_and_they_decide_the_exit() {
    let (code, out, _) = cd(OLD, NEW, Some(RULES), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        CONFIG_B must be 115200 (") && out.contains("rules line 3): it is 9600"), "{out}");
    assert!(out.contains("FAIL        CONFIG_A must not be y (") && out.contains("rules line 6): it is y"), "{out}");
    assert!(out.contains("PASS        CONFIG_C must be y (") && out.contains("PASS        CONFIG_G must be n") && out.contains("PASS        CONFIG_H must be set") && out.contains("PASS        CONFIG_D must be \"hello\""), "{out}");
    assert!(out.contains("Not checked CONFIG_F must be y") && out.contains("CONFIG_F is not in "), "{out}");
    // Without the two that fail, the one that is missing makes it 5, and a pass of all of them is 0 although the files differ.
    let some: String = RULES.lines().filter(|l| !l.contains("CONFIG_B") && !l.contains("CONFIG_A")).map(|l| format!("{l}\n")).collect();
    let (code, out, _) = cd(OLD, NEW, Some(&some), &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    let pass: String = some.lines().filter(|l| !l.contains("CONFIG_F")).map(|l| format!("{l}\n")).collect();
    let (code, out, _) = cd(OLD, NEW, Some(&pass), &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("All 4 checks PASS."), "{out}");
}

#[test]
fn devicetree_nodes_and_properties_are_compared() {
    let (code, out, err) = cd(DTS_OLD, DTS_NEW, None, &[]);
    assert_eq!((code, err.as_str()), (Some(1), ""), "{out}");
    assert!(out.contains("nodes: 5 in ") && out.contains(", 5 in ") && out.contains("nodes added, removed: 1, 1") && out.contains("properties added, removed, changed: 0, 1, 2"), "{out}");
    for line in [
        "/soc/serial@4000 (uart0) changed status: \"okay\" -> \"disabled\"",
        "/soc/serial@4000 (uart0) changed current-speed: <115200> -> <9600>",
        "added node /soc/i2c@6000 (i2c0) with 1 properties",
        "removed node /soc/gpio@5000 (gpio0)",
        "/chosen removed property zephyr,console (was &uart0)",
    ] {
        assert!(out.contains(line), "{line}: {out}");
    }
    assert!(!out.contains("phandle") && !out.contains("model"), "{out}");
    let (code, out, _) = cd(DTS_OLD, DTS_OLD, None, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("No node or property differs"), "{out}");
    // A property that is only in the new file, and one with no value.
    let (code, out, _) = cd(DTS_OLD, &DTS_OLD.replace("model = \"board\";", "model = \"board\";\n\twakeup-source;"), None, &[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("/ added property wakeup-source"), "{out}");
}

#[test]
fn bad_input_is_refused_with_its_line() {
    let open_comment = DTS_OLD.replace("/* made up */", "/* made up");
    let extra_close = DTS_NEW.replace("\t};\n};\n", "\t};\n};\n};\n");
    let deleted = DTS_NEW.replace("\tchosen {", "\t/delete-node/ chosen;\n\tchosen {");
    let cases: Vec<(&str, &str, Option<&str>, &str)> = vec![
        ("", NEW, None, "is empty"),
        (OLD, "", None, "is empty"),
        ("# only a comment\n", NEW, None, "no CONFIG_ symbol"),
        ("FOO\n", NEW, None, "line 1"),
        ("CONFIG_X=\n", NEW, None, "line 1: CONFIG_X has no value"),
        ("CONFIG_X=y\nCONFIG_X=n\n", NEW, None, "line 2: CONFIG_X is there twice (line 1)"),
        ("# CONFIG_X is not set\nCONFIG_X=y\n", NEW, None, "line 2: CONFIG_X is there twice"),
        ("CONFIG_X-Y=y\n", NEW, None, "is not a symbol"),
        ("X=y\n", NEW, None, "is not a symbol"),
        (OLD, DTS_NEW, None, "not the same kind"),
        (DTS_OLD, DTS_NEW, Some("CONFIG_A must be y\n"), "--rules is for Kconfig"),
        (OLD, NEW, Some(""), "is empty"),
        (OLD, NEW, Some("# nothing\n"), "no rule in it"),
        (OLD, NEW, Some("CONFIG_A\n"), "line 1: write a rule as"),
        (OLD, NEW, Some("CONFIG_A should be y\n"), "line 1: write a rule as"),
        (OLD, NEW, Some("CONFIG_A must be\n"), "write a rule as"),
        (OLD, NEW, Some("A must be y\n"), "is not a symbol"),
        (OLD, NEW, Some("CONFIG_A must be y\nCONFIG_A must be y\n"), "line 2: this rule is there twice"),
        (DTS_OLD, &DTS_NEW[..DTS_NEW.len() - 4], None, "cut off"),
        (DTS_OLD, "/dts-v1/;\n/ {\n\tmodel = \"x\"\n};\n", None, "without its ;"),
        (DTS_NEW, &open_comment, None, "cut off"),
        (DTS_OLD, "/dts-v1/;\n/ {\n\tmodel = \"board;\n};\n", None, "cut off"),
        (DTS_OLD, &extra_close, None, "a } with no {"),
        (DTS_OLD, &deleted, None, "must be a final zephyr.dts"),
    ];
    for (old, new, rules, want) in cases {
        let (code, out, err) = cd(old, new, rules, &[]);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{old:?} {new:?} {rules:?}: {err}");
        assert!(err.contains(want), "{old:?} {new:?} {rules:?}: wanted {want:?}, got {err}");
    }
    assert_eq!(cd(OLD, NEW, None, &["--nope"]).0, Some(2));
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["config-diff", "/no/such/a", "/no/such/b"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["config-diff", "/no/such/a"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn json_has_the_answers() {
    let (code, out, _) = cd(OLD, NEW, Some(RULES), &["--json"]);
    assert_eq!(code, Some(3), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["exit"], 3);
    assert!(v["rows"].as_array().unwrap().iter().any(|r| r["answer"] == "FAIL"));
    assert!(v["head"].as_array().unwrap().iter().any(|l| l == "removed CONFIG_F (was y)"));
}

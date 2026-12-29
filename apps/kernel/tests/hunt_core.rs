//! Faults found by a read-only hunt in Kernel's command line checks, each held with the input that showed it.

use std::path::PathBuf;

use kernel::gate::{self, Image};
use kernel::{config_diff, deps, lib_versions, reset_cause, trace};
use serde_json::Value;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// A folder for one test, taken away when it ends.
struct Room(PathBuf);

impl Room {
    fn new(tag: &str) -> Room {
        let p = std::env::temp_dir().join(format!("kernel-hunt-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Room(p)
    }
    fn put(&self, name: &str, text: &str) -> String {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    }
    fn path(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The answer of each row whose "what" starts with `what`.
fn answer_of(json: &str, what: &str) -> String {
    let v: Value = serde_json::from_str(json).unwrap_or_else(|e| panic!("not JSON ({e}): {json}"));
    let rows = v["rows"].as_array().unwrap();
    let hit = rows.iter().find(|r| r["what"].as_str().unwrap().starts_with(what)).unwrap_or_else(|| panic!("no row {what}: {json}"));
    hit["answer"].as_str().unwrap().to_string()
}

// ---- the release gate and the names of the linker --------------------------------------------------------------------

/// A 32-bit little-endian Arm ELF with one code section and these functions in its symbol table.
fn elf_with(symbols: &[&str]) -> Image {
    let (mut strings, mut table) = (vec![0u8], vec![0u8; 16]);
    for (i, n) in symbols.iter().enumerate() {
        let at = strings.len() as u32;
        strings.extend(n.bytes());
        strings.push(0);
        for v in [at, 0x100 + 4 * i as u32, 4] {
            table.extend(v.to_le_bytes());
        }
        table.extend([0x12, 0]);
        table.extend(1u16.to_le_bytes());
    }
    let names = b"\0.text\0.symtab\0.strtab\0.shstrtab\0".to_vec();
    let mut all = vec![0u8; 52];
    let mut rows = vec![[0u32; 10]];
    // name, kind, flags, data, link, info, entry
    for (name, kind, flags, data, link, info, entry) in [(1u32, 1u32, 6u32, vec![0u8; 64], 0u32, 0u32, 0u32), (7, 2, 0, table, 3, 1, 16), (15, 3, 0, strings, 0, 0, 0), (23, 3, 0, names, 0, 0, 0)] {
        rows.push([name, kind, flags, 0, all.len() as u32, data.len() as u32, link, info, 1, entry]);
        all.extend(data);
    }
    let table_at = all.len() as u32;
    for row in &rows {
        for v in row {
            all.extend(v.to_le_bytes());
        }
    }
    let mut head = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
    head.extend([2u16.to_le_bytes(), 0x28u16.to_le_bytes()].concat());
    for v in [1u32, 0, 0, table_at, 0] {
        head.extend(v.to_le_bytes());
    }
    for v in [52u16, 32, 0, 40, rows.len() as u16, rows.len() as u16 - 1] {
        head.extend(v.to_le_bytes());
    }
    all[..52].copy_from_slice(&head);
    Image::read("fw.elf", all).unwrap()
}

#[test]
fn the_gate_finds_a_function_under_its_mangled_name_and_under_the_name_of_a_compiler_copy() {
    let img = elf_with(&["_Z12testBackdoorv", "test_unlock.constprop.0", "_ZN4Uart4sendEPKhj", "dump_keys.isra.0.lto_priv.0", "main"]);
    let word = |line: &str| {
        let rows = gate::check(&gate::parse(line).unwrap(), &img);
        (rows[0].word(), rows[0].verdict.found.clone())
    };
    for name in ["testBackdoor", "test_unlock", "Uart::send", "dump_keys"] {
        let (w, found) = word(&format!("symbol {name} absent"));
        assert_eq!(w, "FAIL", "{name} is in the image: {found}");
        assert_eq!(word(&format!("symbol {name} present")).0, "PASS", "{name}");
    }
    // The linker's own name still works, and a name that is not there is still not there.
    assert_eq!(word("symbol test_unlock.constprop.0 present").0, "PASS");
    assert_eq!(word("symbol _Z12testBackdoorv absent").0, "FAIL");
    assert_eq!(word("symbol test_lock absent").0, "PASS");
    assert_eq!(word("symbol test absent").0, "PASS", "a part of a name is not the name");
}

#[test]
fn the_gate_does_not_pass_a_static_in_a_namespace_or_a_template_as_absent() {
    let img = elf_with(&["_ZN4diagL12testBackdoorEv", "_Z9dump_keysIiEvv", "_ZN4diag6unlockIiEEvv", "main"]);
    let word = |line: &str| gate::check(&gate::parse(line).unwrap(), &img)[0].word();
    assert_eq!(word("symbol diag::testBackdoor absent"), "FAIL");
    assert_eq!(word("symbol diag::testBackdoor present"), "PASS");
    for name in ["dump_keys", "diag::unlock"] {
        for how in ["absent", "present"] {
            assert_eq!(word(&format!("symbol {name} {how}")), "Not checked", "{name} {how}");
        }
    }
    // With `*`, a fit of the linker's name is enough to fail `absent`, and not enough to pass `present`.
    assert_eq!(word("symbol *unlock* absent"), "FAIL");
    assert_eq!(word("symbol *unlock* present"), "Not checked");
    // A part of a name is not the name, and another namespace is not this one.
    assert_eq!(word("symbol dump absent"), "PASS");
    assert_eq!(word("symbol other::unlock absent"), "PASS");
}

#[test]
fn the_gate_does_not_pass_a_short_form_of_std_or_a_copy_of_a_template_as_absent() {
    // In order: std::thread::join, std::string::append (the old ABI), std::ostream::flush, std::string::clear (the new
    // ABI), a compiler copy of a template, and a function whose argument is of a type named unlock_state.
    let img = elf_with(&["_ZNSt6thread4joinEv", "_ZNSs6appendEPKc", "_ZNSo5flushEv", "_ZNSt7__cxx1112basic_stringIcSt11char_traitsIcESaIcEE5clearEv", "_Z9dump_keysIiEvv.constprop.0", "_Z3fooP12unlock_state"]);
    let word = |line: &str| gate::check(&gate::parse(line).unwrap(), &img)[0].word();
    for name in ["std::thread::join", "std::string::append", "std::ostream::flush", "std::string::clear", "std::thread::*", "dump_keys"] {
        for how in ["absent", "present"] {
            assert_eq!(word(&format!("symbol {name} {how}")), "Not checked", "{name} {how}");
        }
    }
    assert_eq!(word("symbol std::thread::detach absent"), "PASS");
    assert_eq!(word("symbol std::istream::flush absent"), "PASS");
    // The function is foo: the type of its argument does not make an unlock function present.
    assert_eq!(word("symbol *unlock* present"), "FAIL");
}

#[test]
fn the_gate_does_not_pass_a_destructor_an_operator_or_a_signature_as_absent() {
    // Uart::~Uart, Uart::operator+, Uart::send, operator new and the destructor of a template Vec<int>.
    let img = elf_with(&["_ZN4UartD1Ev", "_ZN4UartplERKS_", "_ZN4Uart4sendEv", "_Znwj", "_ZN3VecIiED2Ev"]);
    let word = |line: &str| gate::check(&gate::parse(line).unwrap(), &img)[0].word();
    for name in ["Uart::~Uart", "Vec::~Vec", "Vec<int>::~Vec", "Uart::operator+", "\"operator new\"", "Uart::send()"] {
        for how in ["absent", "present"] {
            assert_eq!(word(&format!("symbol {name} {how}")), "Not checked", "{name} {how}");
        }
    }
    // Another class has neither.
    assert_eq!(word("symbol Motor::~Motor absent"), "PASS");
    assert_eq!(word("symbol Motor::operator+ absent"), "PASS");
}

// ---- config-diff rules ----------------------------------------------------------------------------------------------

#[test]
fn a_rule_that_says_must_not_is_not_passed_by_words_or_quotes() {
    let room = Room::new("config");
    let old = room.put("old.config", "CONFIG_WATCHDOG=y\nCONFIG_BT_DEVICE_NAME=\"Zephyr\"\nCONFIG_LEVEL=\"1\"\n");
    let new = room.put("new.config", "# CONFIG_WATCHDOG is not set\nCONFIG_BT_DEVICE_NAME=\"Zephyr\"\nCONFIG_LEVEL=1\n");
    let bad = room.put("bad.rules", "CONFIG_WATCHDOG must not be unset\nCONFIG_BT_DEVICE_NAME must not be Zephyr\n");
    let (out, err, code) = config_diff::cli(&args(&[&old, &new, "--rules", &bad, "--json"]));
    assert_eq!(code, 3, "{out}{err}");
    let v: Value = serde_json::from_str(&out).unwrap();
    let answers: Vec<&str> = v["rows"].as_array().unwrap().iter().map(|r| r["answer"].as_str().unwrap()).collect();
    assert_eq!(answers, ["FAIL", "FAIL"], "{out}");
    let good = room.put("good.rules", "CONFIG_WATCHDOG must not be set\nCONFIG_BT_DEVICE_NAME must be Zephyr\nCONFIG_BT_DEVICE_NAME must not be Other\n");
    let (out, err, code) = config_diff::cli(&args(&[&old, &new, "--rules", &good]));
    assert_eq!(code, 0, "{out}{err}");
    // The list of changes is as written: a text "1" that became the number 1 is a change.
    assert!(out.contains("changed CONFIG_LEVEL: \"1\" -> 1"), "{out}");
}

// ---- lockfiles ------------------------------------------------------------------------------------------------------

#[test]
fn a_workspace_copy_does_not_hide_a_change_of_the_root_package() {
    let room = Room::new("npm");
    let lock = |root: &str| format!("{{\"lockfileVersion\":3,\"packages\":{{\"\":{{\"name\":\"app\"}},\"node_modules/foo\":{{\"version\":\"{root}\"}},\"packages/a\":{{\"name\":\"a\",\"version\":\"0.1.0\"}},\"packages/a/node_modules/foo\":{{\"version\":\"2.0.0\"}}}}}}\n");
    let a = room.put("before.json", &lock("1.0.0"));
    let b = room.put("after.json", &lock("3.0.0"));
    let (out, err, code) = deps::cli(&args(&[&a, &b]));
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("Changed: foo 1.0.0 to 3.0.0 (MAJOR jump)."), "{out}");
    assert!(out.contains("1 package change(s), 1 major jump(s)."), "{out}");
}

#[test]
fn each_version_of_a_forked_uv_package_is_compared() {
    let room = Room::new("uv");
    let lock = |first: &str, second: &str| format!("version = 1\n\n[[package]]\nname = \"numpy\"\nversion = \"{first}\"\n\n[[package]]\nname = \"numpy\"\nversion = \"{second}\"\n");
    let a = room.put("before.lock", &lock("1.26.4", "2.1.0"));
    let b = room.put("after.lock", &lock("1.24.0", "2.1.0"));
    let (out, err, code) = deps::cli(&args(&[&a, &b]));
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("Changed: numpy 1.26.4, 2.1.0 to 1.24.0, 2.1.0."), "{out}");
    assert!(out.contains("1 package change(s), 0 major jump(s)."), "no major line was left or gained: {out}");
    // The order of the two tables says nothing.
    let c = room.put("swapped.lock", &lock("2.1.0", "1.26.4"));
    let (out, _, _) = deps::cli(&args(&[&a, &c]));
    assert!(out.contains("The same packages and versions."), "{out}");
    // A major line that goes is a major jump.
    let d = room.put("one.lock", "version = 1\n\n[[package]]\nname = \"numpy\"\nversion = \"2.1.0\"\n");
    let (out, _, _) = deps::cli(&args(&[&a, &d]));
    assert!(out.contains("Changed: numpy 1.26.4, 2.1.0 to 2.1.0 (MAJOR jump)."), "{out}");
}

// ---- trace ----------------------------------------------------------------------------------------------------------

#[test]
fn a_results_file_that_is_cut_short_passes_no_requirement() {
    let room = Room::new("trace");
    room.put("brake.c", "void brake_off(void) {}\n");
    room.put("test_brake.c", "void test_off_in_10ms(void) {}\n");
    let reqs = room.put("requirements.csv", "id,text\nREQ-1,The brake output is off within 10 ms of a fault\n");
    let links = room.put("links.csv", "requirement,kind,target\nREQ-1,code,brake.c::brake_off\nREQ-1,test,test_brake.c::test_off_in_10ms\n");
    let run = |results: &str| {
        let r = room.put("results.xml", results);
        trace::cli(&args(&[&reqs, "--links", &links, "--results", &r]))
    };
    let case = "<testcase classname=\"brake\" name=\"test_off_in_10ms\">";
    // Cut inside the failure, and cut after a whole tag in a report with no testsuite around it.
    for cut in [format!("<testsuite tests=\"1\">\n{case}\n<fail"), format!("{case}\n<system-out>")] {
        let (out, err, code) = run(&cut);
        assert_eq!(code, 2, "{cut}: {out}{err}");
        assert!(err.contains("results.xml is cut short"), "{err}");
    }
    // Whole files are read as before, also with a testcase written in a CDATA text and a > in a name.
    let whole = format!("<testsuite tests=\"1\">\n{case}<system-out><![CDATA[<testcase name=\"x\">]]></system-out></testcase>\n</testsuite>\n");
    let (out, err, code) = run(&whole);
    assert!(out.contains("test test_brake.c::test_off_in_10ms passed"), "{code}: {out}{err}");
    let odd = room.put("odd.xml", "<testsuite tests=\"1\">\n<testcase classname=\"m\" name=\"a > b\"/>\n</testsuite>\n");
    let (out, err, code) = deps::cli(&args(&[&odd, &odd]));
    assert_eq!(code, 0, "{out}{err}");
}

/// The test passed in line 2 and failed in line 4. The < in line 3 opens a quote that hid line 4, and the test counted as passed. Such
/// a file is refused (2). The same < in what a test printed hides nothing, so the failure counts (3).
#[test]
fn a_results_file_with_a_tag_that_runs_on_passes_no_requirement() {
    let room = Room::new("trace-odd");
    room.put("brake.c", "void brake_off(void) {}\n");
    room.put("test_brake.c", "void test_off_in_10ms(void) {}\n");
    let reqs = room.put("requirements.csv", "id,text\nREQ-1,The brake output is off within 10 ms of a fault\n");
    let links = room.put("links.csv", "requirement,kind,target\nREQ-1,code,brake.c::brake_off\nREQ-1,test,test_brake.c::test_off_in_10ms\n");
    let case = "<testcase classname=\"brake\" name=\"test_off_in_10ms\">";
    for (odd, want) in [("<properties>i<n isn't set</properties>", 2), ("<system-out>i<n isn't set</system-out>", 3)] {
        let results = room.put("results.xml", &format!("<testsuite>\n{case}</testcase>\n{odd}\n{case}<failure/></testcase>\n</testsuite>\n"));
        let (out, err, code) = trace::cli(&args(&[&reqs, "--links", &links, "--results", &results]));
        assert_eq!(code, want, "{odd}: {out}{err}");
        assert!(want != 2 || (err.contains("results.xml") && err.contains("line 3")), "{odd}: {out}{err}");
    }
}

// ---- reset cause ----------------------------------------------------------------------------------------------------

/// RM0090, RCC_CSR: bit 25 BORRSTF is set by a POR/PDR or a BOR reset, bit 26 is the pin, bit 27 the power-on.
/// 0x0E000000 = bits 27, 26 and 25, an ordinary power-on. 0x06000000 = bits 26 and 25, a brown-out.
#[test]
fn a_power_on_of_an_stm32f4_is_not_a_brown_out() {
    let run = |v: &str, fail: &str| reset_cause::cli(&args(&["--chip", "stm32f4", "--value", v, "--fail-on", fail]));
    let (out, _, code) = run("0x0E000000", "brown-out");
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("FAIL") && out.contains("BORRSTF: set by every power-on too, so with PORRSTF it is not counted as a brown-out"), "{out}");
    assert_eq!(run("0x0E000000", "power-on").2, 3);
    let (out, _, code) = run("0x06000000", "brown-out");
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("BORRSTF: brown-out reset") && out.contains("FAIL: brown-out must not happen"), "{out}");
    let room = Room::new("boot");
    let log = room.put("boot.log", "RCC_CSR=0x0E000000\nRCC_CSR=0x06000000\n");
    let (out, _, code) = reset_cause::cli(&args(&["--chip", "stm32f4", "--log", &log, "--fail-on", "brown-out"]));
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("FAIL: brown-out happened in 1 of 2 boots"), "{out}");
}

// ---- library versions -----------------------------------------------------------------------------------------------

#[test]
fn a_comment_after_a_library_in_platformio_ini_is_not_part_of_its_version() {
    let room = Room::new("pio");
    room.put("platformio.ini", "[env:uno]\nlib_deps =\n    bblanchon/ArduinoJson@6.21.3 ; json\n");
    let (out, err, code) = lib_versions::cli(&args(&[&room.path(), "--declared-only", "--json"]));
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(answer_of(&out, "Library bblanchon/ArduinoJson"), "PASS", "{out}");
    assert!(!out.contains("; json"), "{out}");
    // A # or ; with no space before it belongs to the value, and a header may have a comment too.
    room.put("platformio.ini", "[env:uno] ; the first board\nlib_deps = https://github.com/example/made.git#v2.1.0 # pinned\n[env:due] # the second\nlib_deps = madeuplib/Thing@^1.0.0\n");
    let (out, err, code) = lib_versions::cli(&args(&[&room.path(), "--declared-only", "--json"]));
    assert_eq!(code, 3, "{out}{err}");
    assert_eq!((answer_of(&out, "Library made (").as_str(), answer_of(&out, "Library madeuplib/Thing").as_str()), ("PASS", "FAIL"), "{out}");
}

//! The faults a fresh reader found in 6d0f38de, and jobs 79, 89, 94, 101, 104, 117, 125, 129, through the program, on real
//! compilers, linkers and Git. Expected answers are worked out here by hand.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let p = std::env::temp_dir().join(format!("kje-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(kernel::place::real(p).unwrap())
    }
    fn file(&self, name: &str, text: &str) -> String {
        let p = self.0.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    }
    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn expect_in(home: Option<&Path>, args: &[&str], code: i32, holds: &[&str]) -> String {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kernel-cli"));
    if let Some(h) = home {
        c.env("XDG_CONFIG_HOME", h).env("APPDATA", h);
    }
    let o = c.args(args).output().unwrap();
    let text = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code().unwrap(), code, "{args:?}\n{text}");
    for h in holds {
        assert!(text.contains(h), "{h} is not in:\n{text}");
    }
    text
}

fn expect(args: &[&str], code: i32, holds: &[&str]) -> String {
    expect_in(None, args, code, holds)
}

/// Whether a test may go on to what needs a tool: `gcc`, `g++` or clippy. On Linux and macOS they have to be there. A Windows computer may have
/// none: then the program has to say Not checked, never PASS, and the log says aloud what is not proven here.
fn compiler(program: &str, args: &[&str]) -> bool {
    if Command::new(program).arg("--version").output().is_ok_and(|o| o.status.success()) {
        return true;
    }
    assert!(cfg!(windows), "{program} is not on this computer");
    if !args.is_empty() {
        expect(args, 5, &["Not checked", "is not installed"]);
    }
    use std::io::Write;
    let _ = writeln!(std::io::stdout().lock(), "\nSKIPPED: no {program} on this computer, so what needs it is NOT proven here");
    false
}

fn sh(dir: &Path, program: &str, args: &[&str]) {
    let o = Command::new(program).current_dir(dir).args(args).output().unwrap();
    assert!(o.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

fn git(dir: &Path, args: &[&str]) {
    let mut a = vec!["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"];
    a.extend(args);
    sh(dir, "git", &a);
}

/// The window's trust of a folder, written where the program looks for it.
fn trust(home: &Path, folder: &Path) {
    let mut store = kernel::trust::Store::default();
    store.trust(kernel::trust::entry(folder, true).unwrap());
    store.write(&home.join("Quarter/Kernel")).unwrap();
}

#[test]
fn a_date_is_a_date_not_a_text() {
    let d = Dir::new();
    let rel = d.file("rel.csv", "version,date,sha256,boards,bootloaders,notes,tag\n2.0,2026-10-02,,revA,1.0,x,v2\n");
    // 1 October is after 30 September, though "2026-9-30" sorts after "2026-10-01".
    let t = d.file("t.csv", "version,board,bootloader,result,date\n2.0,revA,1.0,pass,2026-9-30\n2.0,revA,1.0,fail,2026-10-01\n");
    expect(&["release-notes", "--releases", &rel, "--version", "2.0", "--tested", &t], 3, &["fail on 2026-10-01"]);
}

#[test]
fn errata_are_not_dropped() {
    let d = Dir::new();
    let head = "id,chip,revisions,peripheral,summary,status,where\n";
    let comma = d.file("a.csv", &format!("{head}E1,X,\"A,Z\",I2C,a,open,\nE2,X,Z,ADC,b,not-needed,no adc\n"));
    expect(&["errata", &comma, "--chip", "X", "--revision", "Z"], 5, &["are not read"]);
    let two = d.file("b.csv", &format!("{head}E1,X,Z,I2C/SPI,a,open,\n"));
    expect(&["errata", &two, "--chip", "X", "--revision", "Z", "--uses", "SPI"], 3, &["is open"]);
    let core = d.file("c.csv", &format!("{head}E1,X,Z,Core,a,open,\n"));
    expect(&["errata", &core, "--chip", "X", "--revision", "Z", "--uses", "SPI"], 3, &["is open"]);
    expect(&["errata", &core, "--chip", "X", "--revision", "Z", "--uses", ""], 2, &["--uses"]);
}

#[test]
fn a_cut_junit_file_is_no_report() {
    let d = Dir::new();
    let r = d.0.join("r");
    std::fs::create_dir_all(&r).unwrap();
    git(&r, &["init", "-q"]);
    d.file("r/a", "1");
    git(&r, &["add", "a"]);
    git(&r, &["commit", "-qm", "a"]);
    let cut = d.file("cut.xml", "<testsuites>\n<testsuite><testcase name=\"a\"/></testsuite>\n");
    let said = d.file("said.xml", "<testsuite tests=\"3\"><testcase name=\"a\"/></testsuite>\n");
    for (f, why) in [(&cut, "is not closed"), (&said, "says 3 tests")] {
        expect(&["status-report", "--repo", &d.path("r"), "--since", "2026-01-01", "--tests", f, "--out", &d.path(&format!("{}.md", why.len()))], 5, &[why]);
    }
}

#[test]
fn only_harmless_options_go_to_gcc() {
    let d = Dir::new();
    let bad = d.file("bad.c", "int f(void) { int *p = 0; return *p; }\n");
    for a in ["--no-warnings", "-fdiagnostics-format=json", "-flto", "-B/tmp", "--output=x", "-save-temps", "-Wp,-MD,x", "-Wa,-o,x", "-fplugin=x", "@x", "-wrapper"] {
        expect(&["analyse", "--run", "gcc-analyzer", &bad, "--", a], 2, &["is not passed to GCC"]);
    }
    if !compiler("gcc", &["analyse", "--run", "gcc-analyzer", &bad, "--", "-O1"]) {
        return;
    }
    expect(&["analyse", "--run", "gcc-analyzer", &bad, "--", "-D", "A=1", "-I", &d.path(""), "-O1", "-Wextra"], 3, &["analyzer-null-dereference"]);
}

#[test]
fn a_parent_circle_and_a_default_handler() {
    let d = Dir::new();
    let head = "item,parent,class,purpose,interfaces,requirements,design,source,segregation\n";
    let own = d.file("s.csv", &format!("{head}top,,C,p,i,,,,\nx,x,C,p,i,,d,f,\n"));
    let pair = d.file("p.csv", &format!("{head}top,,C,p,i,,,,\nx,y,C,p,i,,d,f,\ny,x,C,p,i,,d,f,\n"));
    expect(&["design-doc", &own], 2, &["go round in a circle"]);
    expect(&["design-doc", &pair], 2, &["go round in a circle"]);
    if !cfg!(target_os = "linux") {
        println!("skipped: the C compiler of this computer makes no ELF");
        return;
    }
    let c = d.file("h.c", "void Default_Handler(void) { for (;;) {} }\nvoid USART2_IRQHandler(void) __attribute__((weak, alias(\"Default_Handler\")));\nvoid TIM2_IRQHandler(void) __attribute__((weak));\nvoid TIM2_IRQHandler(void) {}\nvoid EXTI_IRQHandler(void) {}\nint main(void) { return 0; }\n");
    sh(&d.0, "gcc", &["-o", "h.elf", &c]);
    let sig = d.file("sig.csv", "signal,pin,direction,level,reset-state,active,peripheral,description\nA,PA0,in,3V3,in,low,GPIO,x\n");
    let go = |h: &str, code: i32, holds: &str| {
        let irq = d.file("irq.csv", &format!("interrupt,source,priority,latency,handler\nI,s,1,1us,{h}\n"));
        let mem = d.file("mem.csv", "region,start,size,use\nR,0x0,0x10,x\n");
        expect(&["hsi", "--signals", &sig, "--interrupts", &irq, "--memory", &mem, "--elf", &d.path("h.elf")], code, &[holds]);
    };
    go("USART2_IRQHandler", 3, "another name of Default_Handler");
    go("TIM2_IRQHandler", 5, "is weak");
    go("EXTI_IRQHandler", 0, "complete, no conflict");
}

#[test]
fn pins_of_the_board() {
    let d = Dir::new();
    d.file("p/hw/b.kicad_pcb", r#"(kicad_pcb (version 20240108) (net 1 "/IMU_CS") (net 2 "/LED")
      (footprint "ESP32" (layer "F.Cu") (property "Reference" "U1" (at 0 0)) (property "Value" "ESP32-S3-WROOM-1" (at 0 0))
        (pad "8" smd rect (net 1 "/IMU_CS") (pinfunction "GPIO5")) (pad "9" smd rect (net 2 "/LED") (pinfunction "GPIO9"))))"#);
    d.file("p/fw/pins.h", "#define PIN_IMU_CS 5\n#define LED_PIN 9\n");
    let repo = d.path("p");
    expect(&["pins", "--repo", &repo], 0, &["2 agree with the board"]);
    d.file("p/fw/pins.h", "#define PIN_IMU_CS 4\n#define LED_PIN 9\n");
    expect(&["pins", "--repo", &repo], 3, &["PIN_IMU_CS is 4 here"]);
    d.file("p/fw/pins.h", "#define PIN_IMU_CS 5\n");
    expect(&["pins", "--repo", &repo], 5, &["Net LED", "no name in the code stands"]);
}

/// The room where these tests run has no CMake, so `cmake` and `ctest` here are stand-ins: the build fails when the
/// source holds BROKEN, and ctest writes the report that the source holds. No real CTest report has been read.
#[cfg(unix)]
#[test]
fn host_tests_with_stand_ins_for_cmake() {
    use std::os::unix::fs::PermissionsExt;
    let d = Dir::new();
    let (home, p) = (d.0.join("home"), d.0.join("p"));
    d.file("p/CMakeLists.txt", "project(t C)\n");
    for (name, script) in [
        ("cmake", "#!/bin/sh\nif [ \"$1\" = --build ]; then grep -q BROKEN \"$SRC\" && { echo 'error: broken' >&2; exit 1; }; fi\nexit 0\n"),
        ("ctest", "#!/bin/sh\nwhile [ $# -gt 0 ]; do [ \"$1\" = --output-junit ] && out=$2; shift; done\nmkdir -p \"$(dirname \"$out\")\"; cp \"$SRC\" \"$out\"\n"),
    ] {
        let f = d.file(&format!("bin/{name}"), script);
        std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let report = |body: &str| d.file("src.xml", &format!("<testsuite>\n{body}</testsuite>\n"));
    let repo = d.path("p");
    let go = |code: i32, holds: &[&str]| {
        let path = format!("{}:{}", d.path("bin"), std::env::var("PATH").unwrap());
        let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["host-tests", "--repo", &repo]).env("XDG_CONFIG_HOME", &home).env("PATH", path).env("SRC", d.path("src.xml")).output().unwrap();
        let text = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(code), "{text}");
        for h in holds {
            assert!(text.contains(h), "{h} is not in:\n{text}");
        }
    };
    report("<testcase name=\"adds\" status=\"run\"></testcase>\n");
    go(2, &["trust"]);
    trust(&home, &p);
    go(0, &["all 1 passed"]);
    report("<testcase name=\"adds\" status=\"fail\"><system-out>t.c:1:adds:FAIL: Expected 4 Was 5</system-out></testcase>\n");
    go(3, &["Test adds", "Expected 4 Was 5"]);
    report("<testcase name=\"adds\" status=\"run\"><system-out>3 Tests 0 Failures 1 Ignored</system-out></testcase>\n");
    go(5, &["Unity says that 1 of its cases did not run"]);
    report("<testcase name=\"adds\" status=\"run\"><system-out>3 Tests 1 Failures 0 Ignored</system-out></testcase>\n");
    go(3, &["Unity counted 1 failed"]);
    report("<testcase name=\"adds\" status=\"disabled\"></testcase>\n");
    go(5, &["Not run (disabled)"]);
    report("BROKEN\n");
    go(3, &["no test was run"]);
}

#[test]
fn a_diff_against_the_rules() {
    let d = Dir::new();
    let r = d.0.join("r");
    d.file("r/a.c", "int f(int x)\n{\n    return x;\n}\n");
    git(&r, &["init", "-q"]);
    git(&r, &["add", "a.c"]);
    git(&r, &["commit", "-qm", "a"]);
    let classes = d.file("classes.txt", "analyzer-null-dereference mandatory\nunused-variable advisory\n");
    let repo = d.path("r");
    let go = |code: i32, holds: &str| {
        expect(&["diff-review", "--repo", &repo, "--since", "HEAD", "--classes", &classes], code, &[holds]);
    };
    d.file("r/a.c", "int f(int x)\n{\n    int *p = 0;\n    if (x > 3)\n        return *p;\n    return x;\n}\n");
    if !compiler("gcc", &["diff-review", "--repo", &repo, "--since", "HEAD", "--classes", &classes]) {
        return;
    }
    go(3, "a.c:5");
    d.file("r/a.c", "int f(int x)\n{\n    int unused;\n    return x;\n}\n");
    go(0, "Advisory, in a changed line");
    // A fault that was there before, outside the changed lines, is not passed over in silence.
    d.file("r/a.c", "int f(int x)\n{\n    int *p = 0;\n    if (x > 3)\n        return *p;\n    return x;\n}\n");
    git(&r, &["commit", "-qam", "b"]);
    d.file("r/a.c", "int f(int x)\n{\n    int *p = 0;\n    if (x > 3)\n        return *p;\n    return x + 1;\n}\n");
    go(5, "outside the changed lines");
    d.file("r/b.cpp", "int g() { return 0; }\n");
    go(5, "only C is analysed");
}

#[test]
fn a_coding_standard_on_cpp_and_rust() {
    let d = Dir::new();
    let home = d.0.join("home");
    d.file("c/a.cpp", "#include <vector>\nint f() { std::vector<int> v{1}; int* p = (int*)0; return v[0] + (p ? 1 : 0); }\n");
    let strict = d.file("cpp.txt", "old-style-cast required\n");
    let repo = d.path("c");
    if compiler("g++", &["standard", "--lang", "cpp", "--repo", &repo, "--classes", &strict]) {
        expect(&["standard", "--lang", "cpp", "--repo", &repo, "--classes", &strict], 3, &["old-style-cast at a.cpp:2"]);
        d.file("c/a.cpp", "#include <vector>\nint f() { std::vector<int> v{1}; return v[0]; }\n");
        expect(&["standard", "--lang", "cpp", "--repo", &repo, "--classes", &strict], 0, &["no finding"]);
    }
    d.file("s/Cargo.toml", "[package]\nname = \"s\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n");
    d.file("s/src/lib.rs", "pub fn f(x: Option<u8>) -> u8 {\n    x.unwrap()\n}\n");
    let rules = d.file("rust.txt", "clippy::unwrap_used mandatory\n");
    let s = d.path("s");
    expect_in(Some(&home), &["standard", "--lang", "rust", "--repo", &s, "--classes", &rules], 2, &["trust"]);
    trust(&home, &d.0.join("s"));
    if !compiler("cargo-clippy", &[]) {
        expect_in(Some(&home), &["standard", "--lang", "rust", "--repo", &s, "--classes", &rules], 5, &["Not checked"]);
        return;
    }
    expect_in(Some(&home), &["standard", "--lang", "rust", "--repo", &s, "--classes", &rules], 3, &["clippy::unwrap_used at src/lib.rs:2"]);
    d.file("s/src/lib.rs", "pub fn f(x: Option<u8>) -> u8 {\n    x.unwrap_or(0)\n}\n");
    expect_in(Some(&home), &["standard", "--lang", "rust", "--repo", &s, "--classes", &rules], 0, &["no finding"]);
}

#[test]
fn what_the_agent_changed_and_showed() {
    let d = Dir::new();
    let r = d.0.join("r");
    d.file("r/a.rs", "1");
    d.file("r/b.rs", "1");
    git(&r, &["init", "-q"]);
    git(&r, &["add", "."]);
    git(&r, &["commit", "-qm", "a"]);
    d.file("r/a.rs", "2");
    let repo = d.path("r");
    // As JSON writes it, and as a shell reads it: on Windows neither takes a single backslash.
    let (written, typed) = (repo.replace('\\', "\\\\"), repo.replace('\\', "/"));
    let edit = |id: &str, f: &str| format!("{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"tool_use\",\"id\":\"{id}\",\"name\":\"Edit\",\"input\":{{\"file_path\":\"{written}/{f}\"}}}}]}}}}\n");
    let bash = |id: &str, c: &str, failed: bool| format!("{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"tool_use\",\"id\":\"{id}\",\"name\":\"Bash\",\"input\":{{\"command\":\"{c}\"}}}}]}}}}\n{{\"type\":\"user\",\"message\":{{\"content\":[{{\"type\":\"tool_result\",\"tool_use_id\":\"{id}\",\"is_error\":{failed}}}]}}}}\n");
    let go = |cmd: &str, log: String, code: i32, holds: &str| {
        let l = d.file("log.jsonl", &log);
        expect(&[cmd, "--repo", &repo, "--session", &l], code, &[holds]);
    };
    go("agent-proof", edit("1", "a.rs") + &bash("2", "cargo test", false), 0, "ran after the last edit");
    go("agent-proof", bash("2", "cargo test", false) + &edit("1", "a.rs"), 3, "no test or build");
    go("agent-proof", edit("1", "a.rs") + &bash("2", "cargo test", true), 3, "and failed");
    // The exit code of a pipe is not the test's, and pytest says nothing about Rust. This log holds no output to read
    // instead: no evidence is no pass, and no failure was seen either.
    go("agent-proof", edit("1", "a.rs") + &bash("2", "cargo test | tail -5", false) + &bash("3", "pytest", false), 5, "holds no summary");
    go("agent-proof", edit("1", "a.rs") + &bash("2", "cargo build", false), 5, "not tested");
    go("agent-proof", edit("1", "a.rs") + &bash("2", "cargo test one_name", false), 5, "narrowed");
    go("agent-changes", edit("1", "a.rs") + &bash("2", "cargo test", false), 0, "Edited: a.rs (1 times)");
    // A shell command after the passing run may have changed the file; one that only reads has not.
    go("agent-proof", edit("1", "a.rs") + &bash("2", "cargo test", false) + &bash("3", "sed -i s/2/3/ a.rs", false), 5, "may have changed");
    go("agent-proof", edit("1", "a.rs") + &bash("2", "cargo test", false) + &bash("3", "git status && cat a.rs", false), 0, "ran after the last edit");
    go("agent-changes", edit("1", "a.rs") + &bash("2", "sed -i s/2/3/ a.rs", false), 5, "may have written it");
    // A commit takes changes out of the tree, so without `--since` they are not looked at.
    go("agent-changes", edit("1", "a.rs") + &bash("2", "git commit -am x", false), 5, "give --since");
    go("agent-proof", edit("1", "a.rs") + &bash("2", "cargo test", false) + &bash("3", "git commit -am x", false), 5, "give --since");
    // Where the test ran: below the top it is a narrowed run, outside the project it says nothing.
    let bash_in = |id: &str, c: &str, cwd: &str| bash(id, c, false).replacen("\"type\":\"assistant\",", &format!("\"type\":\"assistant\",\"cwd\":\"{cwd}\","), 1);
    go("agent-proof", edit("1", "a.rs") + &bash_in("2", "cargo test", &written), 0, "ran after the last edit");
    go("agent-proof", edit("1", "a.rs") + &bash_in("2", "cargo test", &format!("{written}/crates/a")), 5, "narrowed");
    go("agent-proof", edit("1", "a.rs") + &bash("2", &format!("cd {typed}/crates/a && cargo test"), false), 5, "narrowed");
    go("agent-proof", edit("1", "a.rs") + &bash_in("2", "cargo test", "/no/such/other"), 5, "outside the project");
    d.file("r/b.rs", "2");
    go("agent-changes", edit("1", "a.rs") + &bash("2", "sed -i s/1/2/ b.rs", false), 5, "no edit tool of this session wrote it");
}

/// The start of an ESP-IDF application image: 0xE9, 32 bytes on the descriptor's magic, then secure_version and, 16
/// bytes after the magic, the version.
#[test]
fn the_counter_of_the_image() {
    let d = Dir::new();
    let image = |name: &str, version: &str, counter: u32| {
        let mut b = vec![0u8; 288];
        b[0] = 0xE9;
        b[32..36].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
        b[36..40].copy_from_slice(&counter.to_le_bytes());
        b[48..48 + version.len()].copy_from_slice(version.as_bytes());
        std::fs::write(d.0.join(name), b).unwrap();
        d.path(name)
    };
    let record = d.file("r.csv", "release,counter,security_fix\n1.0.0,2,no\n");
    expect(&["rollback", &record, "--image", &image("a.bin", "1.1.0", 1), "--security-fix", "no"], 3, &["counter 1 is lower than 2"]);
    expect(&["rollback", &record, "--image", &image("b.bin", "1.1.0", 3), "--security-fix", "yes", "--add"], 0, &["1.1.0,3,yes"]);
    assert!(std::fs::read_to_string(&record).unwrap().ends_with("1.1.0,3,yes\n"));
    let junk = d.file("junk.bin", "not an image");
    expect(&["rollback", &record, "--image", &junk, "--security-fix", "no"], 2, &["not an ESP-IDF"]);
}

#[test]
fn a_bill_of_materials_from_a_real_map() {
    let d = Dir::new();
    d.file("p/third_party/tiny/tiny.c", "int tiny(int x) { return x + 1; }\n");
    d.file("p/third_party/tiny/library.json", "{\"version\":\"1.4.0\"}");
    d.file("p/third_party/bare/bare.c", "int bare(int x) { return x + 2; }\n");
    d.file("p/main.c", "int tiny(int); int bare(int);\nint main(void) { return tiny(1) + bare(2); }\n");
    let p = d.0.join("p");
    if !compiler("gcc", &[]) {
        return;
    }
    sh(&p, "gcc", &["-c", "third_party/tiny/tiny.c", "-o", "tiny.o"]);
    sh(&p, "gcc", &["-c", "third_party/bare/bare.c", "-o", "third_party/bare/bare.o"]);
    sh(&p, "ar", &["rcs", "libtiny.a", "tiny.o"]);
    sh(&p, "gcc", &["main.c", "third_party/bare/bare.o", "libtiny.a", "-Wl,-Map=fw.map", "-o", "fw.elf"]);
    let out = d.path("sbom.json");
    expect(&["sbom", "--map", &d.path("p/fw.map"), "--repo", &d.path("p"), "--out", &out], 5, &["linked, version 1.4.0", "Not looked up", "bare"]);
    let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    let comps = doc["components"].as_array().unwrap();
    assert!(comps.iter().any(|c| c["name"] == "tiny" && c["version"] == "1.4.0"), "{doc}");
    assert!(comps.iter().any(|c| c["name"] == "bare" && c["version"].is_null()), "{doc}");
    assert_eq!(doc["bomFormat"], "CycloneDX");
}

#[test]
fn a_warning_cannot_be_turned_down() {
    let d = Dir::new();
    let ok = d.file("a.c", "int f(void) { return 0; }\n");
    for a in ["-Wformat=0", "-Wimplicit-fallthrough=0", "-Wformat=1"] {
        expect(&["analyse", "--run", "gcc-analyzer", &ok, "--", a], 2, &["is not passed to GCC"]);
    }
    // A project header given with -isystem would have its warnings hidden.
    d.file("inc/h.h", "static inline int g(void) { int *p = 0; return *p; }\n");
    let c = d.file("b.c", "#include <h.h>\n#include <stdio.h>\nint k(void) { return g(); }\n");
    if !compiler("gcc", &["analyse", "--run", "gcc-analyzer", &c, "--", "-isystem", &d.path("inc")]) {
        return;
    }
    expect(&["analyse", "--run", "gcc-analyzer", &c, "--", "-isystem", &d.path("inc")], 5, &["turns warnings off"]);
    // Only the optimiser sees that x has no value when c is 0.
    let m = d.file("m.c", "int get(void);\nint f(int c)\n{\n    int x;\n    if (c)\n        x = get();\n    get();\n    return x;\n}\n");
    expect(&["analyse", "--run", "gcc-analyzer", &m, "--", "-Wall"], 3, &["uninitialized"]);
}

#[test]
fn a_rule_that_was_not_turned_on_is_not_checked() {
    let d = Dir::new();
    d.file("c/a.cpp", "int f() { return 0; }\n");
    let classes = d.file("k.txt", "MISRA-15.5 mandatory\nunused-* required\nclippy::* mandatory\n");
    expect(&["standard", "--lang", "cpp", "--repo", &d.path("c"), "--classes", &classes], 5, &["Rule MISRA-15.5", "Rule unused-*", "Rule clippy::*"]);
    // A header that no file includes is not checked; one that is included is.
    let strict = d.file("s.txt", "old-style-cast required\n");
    d.file("c/lone.hpp", "inline int* g() { return (int*)0; }\n");
    expect(&["standard", "--lang", "cpp", "--repo", &d.path("c"), "--classes", &strict], 5, &["lone.hpp", "No checked file includes"]);
    d.file("c/a.cpp", "#include \"lone.hpp\"\nint f() { return g() ? 1 : 0; }\n");
    if compiler("g++", &["standard", "--lang", "cpp", "--repo", &d.path("c"), "--classes", &strict]) {
        expect(&["standard", "--lang", "cpp", "--repo", &d.path("c"), "--classes", &strict], 3, &["old-style-cast"]);
    }
    let r = d.0.join("r");
    d.file("r/a.c", "int f(void) { return 0; }\n");
    git(&r, &["init", "-q"]);
    git(&r, &["add", "a.c"]);
    git(&r, &["commit", "-qm", "a"]);
    d.file("r/a.c", "int f(void) { return 1; }\n");
    expect(&["diff-review", "--repo", &d.path("r"), "--since", "HEAD", "--classes", &classes], 5, &["Rule MISRA-15.5", "Rule unused-*"]);
    let cpp_only = d.file("o.txt", "old-style-cast mandatory\n");
    if compiler("gcc", &["diff-review", "--repo", &d.path("r"), "--since", "HEAD", "--classes", &cpp_only]) {
        expect(&["diff-review", "--repo", &d.path("r"), "--since", "HEAD", "--classes", &cpp_only], 5, &["does not apply"]);
    }
}

#[test]
fn a_family_of_peripherals_is_one() {
    let d = Dir::new();
    let e = d.file("e.csv", "id,chip,revisions,peripheral,summary,status,where\nE1,X,Z,FDCAN,a,open,\nE2,X,Z,USART,b,open,\n");
    expect(&["errata", &e, "--chip", "X", "--revision", "Z", "--uses", "CAN,UART"], 3, &["Erratum E1", "Erratum E2", "2 FAILED"]);
    expect(&["errata", &e, "--chip", "X", "--revision", "Z", "--uses", "SPI"], 0, &["is not in --uses"]);
    expect(&["rollback", "--nonsense"], 2, &["--image APP.bin"]);
}

#[test]
fn a_rule_the_tool_does_not_apply_never_passes() {
    let d = Dir::new();
    let r = d.0.join("r");
    d.file("r/a.c", "int f(void) { return 0; }\n");
    git(&r, &["init", "-q"]);
    git(&r, &["add", "a.c"]);
    git(&r, &["commit", "-qm", "a"]);
    d.file("r/a.c", "#include <stdio.h>\nvoid f(const char *s) { printf(s); }\n");
    let classes = d.file("f.txt", "format-security mandatory\n");
    if compiler("gcc", &["diff-review", "--repo", &d.path("r"), "--since", "HEAD", "--classes", &classes]) {
        expect(&["diff-review", "--repo", &d.path("r"), "--since", "HEAD", "--classes", &classes], 3, &["format-security at a.c:2"]);
    }
    let home = d.0.join("home");
    d.file("s/Cargo.toml", "[package]\nname = \"s\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n");
    d.file("s/src/lib.rs", "pub fn f(x: Option<u8>) -> u8 {\n    x.unwrap()\n}\n");
    trust(&home, &d.0.join("s"));
    let typo = d.file("t.txt", "clippy::unwrap_usd mandatory\n");
    if !compiler("cargo-clippy", &[]) {
        expect_in(Some(&home), &["standard", "--lang", "rust", "--repo", &d.path("s"), "--classes", &typo], 5, &["Not checked"]);
        return;
    }
    expect_in(Some(&home), &["standard", "--lang", "rust", "--repo", &d.path("s"), "--classes", &typo], 5, &["unknown lint", "unwrap_usd"]);
}

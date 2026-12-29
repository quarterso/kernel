//! `config-why`, `variants`, `run` and `build-twice` as programs, on made-up files. The answers were worked out by hand.

use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(tag: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-cli-build-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    for (n, t) in files {
        std::fs::write(d.join(n), t).unwrap();
    }
    d.canonicalize().unwrap()
}

fn run(d: &Path, args: &[&str], config_home: &Path) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).current_dir(d).args(args).env("XDG_CONFIG_HOME", config_home).env("HOME", config_home).env("APPDATA", config_home).output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn has(out: &str, word: &str, what: &str) {
    assert!(out.lines().any(|l| l.starts_with(word) && l.contains(what)), "{word} {what}: {out}");
}

// prj asks WATCHDOG=y, LOG=y, BAUD=9600; board overrides BAUD to 115200 and asks SHELL=y, ASSERT=n, HEAP=0x400.
// The build has WATCHDOG=y, LOG=n, BAUD=115200, HEAP=1024, and neither SHELL nor ASSERT:
// WATCHDOG PASS, LOG FAIL (changed), BAUD PASS (overrides), SHELL FAIL (dropped), ASSERT PASS (off), HEAP PASS (0x400 is 1024).
#[test]
fn settings_asked_for_are_held_against_the_build() {
    let d = dir("why", &[
        ("prj.conf", "CONFIG_WATCHDOG=y\nCONFIG_LOG=y\nCONFIG_BAUD=9600\n"),
        ("board.conf", "CONFIG_BAUD=115200\nCONFIG_SHELL=y\nCONFIG_ASSERT=n\nCONFIG_HEAP=0x400\n"),
        (".config", "CONFIG_WATCHDOG=y\n# CONFIG_LOG is not set\nCONFIG_BAUD=115200\nCONFIG_HEAP=1024\n"),
        ("zephyr.dts", "/dts-v1/;\n/ {\n\tsoc {\n\t\tuart0: serial@4000 {\n\t\t\tcurrent-speed = <0x1c200>;\n\t\t\tstatus = \"disabled\";\n\t\t};\n\t};\n};\n"),
        ("app.overlay", "#include <x.h>\n&uart0 {\n\tcurrent-speed = <115200>;\n\tstatus = \"okay\";\n\tpin = <FLAGS 1>;\n};\n&spi9 {\n\tstatus = \"okay\";\n};\n"),
    ]);
    let (code, out) = run(&d, &["config-why", ".config", "prj.conf", "board.conf"], &d);
    assert_eq!(code, Some(3), "{out}");
    has(&out, "PASS", "CONFIG_WATCHDOG=y (prj.conf line 1)");
    has(&out, "FAIL", "CONFIG_LOG=y (prj.conf line 2): the build has n");
    has(&out, "PASS", "CONFIG_BAUD=115200 (board.conf line 1): the build has 115200. Overrides 9600 by prj.conf line 3");
    has(&out, "FAIL", "CONFIG_SHELL=y (board.conf line 2): not in the final file");
    has(&out, "PASS", "CONFIG_ASSERT=n");
    has(&out, "PASS", "CONFIG_HEAP=0x400");
    let (code, out) = run(&d, &["config-why", "zephyr.dts", "app.overlay"], &d);
    assert_eq!(code, Some(3), "{out}");
    has(&out, "PASS", "&uart0 current-speed = <115200>");
    has(&out, "FAIL", "&uart0 status = \"okay\" (app.overlay): the build has \"disabled\"");
    has(&out, "FAIL", "&uart0 pin");
    has(&out, "FAIL", "&spi9 status");
}

// base: board = nucleo, flags -DWDT=1. acme extends base and sets flags from ${env:base.build_flags} plus -DCUSTOMER=ACME.
// bolt has its own board and no WDT.
#[test]
fn variants_are_listed_compared_and_held_to_rules() {
    let ini = "[env]\nframework = zephyr\n\n[env:base]\nboard = nucleo ; the eval board\nbuild_flags = -DWDT=1\n\n[env:acme]\nextends = env:base\nbuild_flags = ${env:base.build_flags}\n    -DCUSTOMER=ACME\n\n[env:bolt]\nboard = bolt_v2\nbuild_flags = -DCUSTOMER=BOLT\n";
    let rules = "board must be set\nbuild_flags must contain -DWDT=1\nframework must be zephyr\n";
    let d = dir("var", &[("platformio.ini", ini), ("rules.txt", rules)]);
    let (code, out) = run(&d, &["variants", "."], &d);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Variants: acme, base, bolt") && out.contains("The same in all: framework = zephyr"), "{out}");
    assert!(out.contains("Differs: board: acme: nucleo | base: nucleo | bolt: bolt_v2"), "{out}");
    assert!(out.contains("Differs: build_flags: acme: -DWDT=1 -DCUSTOMER=ACME |"), "{out}");
    let (code, out) = run(&d, &["variants", ".", "--rules", "rules.txt"], &d);
    assert_eq!(code, Some(3), "{out}");
    has(&out, "FAIL", "bolt: build_flags must contain -DWDT=1");
    has(&out, "PASS", "acme: build_flags must contain -DWDT=1");
    assert_eq!(out.lines().filter(|l| l.starts_with("FAIL")).count(), 1, "{out}");
    // CMake presets: child of a hidden base; the environment is Not checked.
    let p = r#"{"version":3,"configurePresets":[{"name":"base","hidden":true,"cacheVariables":{"BOARD":"a","WDT":"ON"}},{"name":"x","inherits":"base"},{"name":"y","inherits":["base"],"cacheVariables":{"BOARD":{"value":"b"},"SDK":"$env{SDK}"}}]}"#;
    let d = dir("cmake", &[("CMakePresets.json", p), ("rules.txt", "WDT must be ON\nSDK must be set\n")]);
    let (code, out) = run(&d, &["variants", ".", "--rules", "rules.txt"], &d);
    assert_eq!(code, Some(3), "{out}");
    has(&out, "FAIL", "x: SDK must be set");
    has(&out, "Not checked", "y: SDK must be set");
    has(&out, "PASS", "y: WDT must be ON");
}

fn trust(home: &Path, project: &Path) {
    let k = if cfg!(target_os = "macos") { home.join("Library/Application Support/Quarter/Kernel") } else { home.join("Quarter/Kernel") };
    std::fs::create_dir_all(&k).unwrap();
    let mut s = kernel::trust::Store::default();
    s.trust(kernel::trust::entry(project, false).unwrap());
    s.write(&k).unwrap();
}

#[test]
fn an_included_overlay_and_loose_variant_rules_are_not_passed() {
    let d = dir("why2", &[
        ("zephyr.dts", "/dts-v1/;\n/ {\n\tuart0: serial@4000 {\n\t\tstatus = \"okay\";\n\t};\n};\n"),
        ("app.overlay", "#include \"more.overlay\"\n&uart0 {\n\tstatus = \"okay\";\n};\n"),
    ]);
    let (code, out) = run(&d, &["config-why", "zephyr.dts", "app.overlay"], &d);
    assert_eq!(code, Some(5), "{out}");
    has(&out, "Not checked", "more.overlay");
    let ini = "[env:a]\nbuild_flags = -DDEBUG=1\n[env:b]\nbuild_flags = -D DEBUG\n[env:c]\nbuild_flags = !python flags.py\n";
    let d = dir("var2", &[("platformio.ini", ini), ("rules.txt", "build_flags must not contain -DDEBUG\nbuild_flgs must not contain -DX\nbuild_flags must not contain -D DEBUG\n")]);
    let (code, out) = run(&d, &["variants", ".", "--rules", "rules.txt"], &d);
    assert_eq!(code, Some(3), "{out}");
    has(&out, "FAIL", "a: build_flags must not contain -DDEBUG");
    has(&out, "FAIL", "b: build_flags must not contain -DDEBUG");
    has(&out, "Not checked", "c: build_flags must not contain -DDEBUG");
    has(&out, "Not checked", "a: build_flgs");
    has(&out, "FAIL", "a: build_flags must not contain -D DEBUG");
    has(&out, "FAIL", "b: build_flags must not contain -D DEBUG");
    assert!(!out.lines().any(|l| l.starts_with("PASS")), "{out}");
    std::fs::write(d.join("be.txt"), "build_flags must be -D DEBUG\n").unwrap();
    let (_, out) = run(&d, &["variants", ".", "--rules", "be.txt"], &d);
    has(&out, "PASS", "b: build_flags must be -D DEBUG");
    has(&out, "FAIL", "a: build_flags must be -D DEBUG");
    // A quoted flag is the same flag, and so is one with more than one space after -D.
    let ini = "[env:q]\nbuild_flags = '-DDEBUG=1'\n[env:s]\nbuild_flags = -D   DEBUG\n";
    let d = dir("var4", &[("platformio.ini", ini), ("rules.txt", "build_flags must not contain -DDEBUG\n")]);
    let (code, out) = run(&d, &["variants", ".", "--rules", "rules.txt"], &d);
    assert_eq!(code, Some(3), "{out}");
    has(&out, "FAIL", "q: build_flags must not contain -DDEBUG");
    has(&out, "FAIL", "s: build_flags must not contain -DDEBUG");
    let d = dir("var3", &[("platformio.ini", "[platformio]\nextra_configs = x.ini\n[env:a]\nboard = b\n"), ("rules.txt", "board must be b\n")]);
    let (code, out) = run(&d, &["variants", ".", "--rules", "rules.txt"], &d);
    assert_eq!(code, Some(5), "{out}");
}

/// PlatformIO takes the flags of build_unflags out of build_flags: -DWDT=1 of a does not reach the compiler.
#[test]
fn a_flag_that_is_taken_out_again_is_not_passed() {
    let ini = "[env:a]\nbuild_flags = -DWDT=1 -Os\nbuild_unflags = -DWDT=1\n[env:b]\nbuild_flags = -DWDT=1 -O2\nbuild_unflags = -Os\n";
    let d = dir("unflag", &[("platformio.ini", ini), ("rules.txt", "build_flags must contain -DWDT=1\n")]);
    let (code, out) = run(&d, &["variants", ".", "--rules", "rules.txt"], &d);
    assert_eq!(code, Some(5), "{out}");
    has(&out, "Not checked", "a: build_flags must contain -DWDT=1");
    has(&out, "PASS", "b: build_flags must contain -DWDT=1");
}

#[cfg(unix)]
#[test]
fn a_task_with_a_variable_that_has_no_value_is_not_run() {
    let home = dir("home-var", &[]);
    let d = dir("var-task", &[]);
    std::fs::create_dir_all(d.join(".vscode")).unwrap();
    let tasks = r#"{"version":"2.0.0","tasks":[{"label":"file","type":"shell","command":"echo \"${fileDirname}/build\" > made.txt"},{"label":"env","type":"shell","command":"echo \"${env:KERNEL_NOT_SET_HERE}/build\" > made.txt"}]}"#;
    std::fs::write(d.join(".vscode/tasks.json"), tasks).unwrap();
    trust(&home, &d);
    for name in ["file", "env"] {
        let (code, out) = run(&d, &["run", name], &home);
        assert_eq!(code, Some(2), "{name}: {out}");
        assert!(out.contains("is not run") && !d.join("made.txt").exists(), "{out}");
    }
}

#[cfg(unix)]
#[test]
fn a_task_of_the_project_runs_only_when_the_folder_is_trusted() {
    let home = dir("home-run", &[]);
    let d = dir("run", &[("Makefile", "all:\n\techo built > made.txt\nfail:\n\texit 7\n")]);
    let (code, out) = run(&d, &["run"], &home);
    assert_eq!(code, Some(0), "{out}");
    let name = |end: &str| out.lines().find(|l| l.ends_with(end)).unwrap_or_else(|| panic!("{end}: {out}")).split('\t').next().unwrap().to_string();
    let (all, fail) = (name("\tmake all"), name("\tmake fail"));
    let (code, out) = run(&d, &["run", &all], &home);
    assert_eq!(code, Some(2), "{out}");
    assert!(out.contains("trust") && !d.join("made.txt").exists(), "nothing runs in an untrusted folder: {out}");
    trust(&home, &d);
    let (code, out) = run(&d, &["run", &all], &home);
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(std::fs::read_to_string(d.join("made.txt")).unwrap(), "built\n");
    let (code, out) = run(&d, &["run", &fail], &home);
    assert!(code.is_some_and(|c| c != 0), "{out}");
    assert_eq!(run(&d, &["run", "no such"], &home).0, Some(2));
}

// Real gcc. A constant program builds the same twice (the two folders have other names, and no debug data holds them);
// one with __TIME__ does not, and the cause is named by same-build.
#[cfg(target_os = "linux")]
#[test]
fn the_same_source_is_built_twice_and_compared() {
    let home = dir("home-twice", &[]);
    let d = dir("twice", &[("a.c", "int main(void) { return 0; }\n"), ("t.c", "const char *w = __TIME__;\nint main(void) { return w[0]; }\n")]);
    let (code, out) = run(&d, &["build-twice", "--build", "gcc -o a.out a.c", "--artifact", "a.out"], &home);
    assert_eq!(code, Some(2), "untrusted: {out}");
    let git = |args: &[&str]| assert!(Command::new("git").args(args).current_dir(&d).output().unwrap().status.success(), "git {args:?}");
    git(&["init", "-q"]);
    git(&["add", "a.c", "t.c"]);
    // Each run here is another program, and a trust without a first commit ends with the first file that a build writes.
    git(&["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "a"]);
    trust(&home, &d);
    let (code, out) = run(&d, &["build-twice", "--build", "gcc -o a.out a.c", "--artifact", "a.out", "--compiler", "gcc", "--record", "rec.txt"], &home);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Tool gcc: gcc"), "{out}");
    let rec = std::fs::read_to_string(d.join("rec.txt")).unwrap();
    assert!(rec.contains("same bytes: yes") && rec.contains("tool gcc: gcc"), "{rec}");
    // A source that is not added to Git is in neither copy: the same bytes are not a pass for this folder.
    std::fs::write(d.join("new.c"), "int x;\n").unwrap();
    let (code, out) = run(&d, &["build-twice", "--build", "gcc -o a.out a.c", "--artifact", "a.out"], &home);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("not added to Git") && out.contains("new.c"), "{out}");
    std::fs::remove_file(d.join("new.c")).unwrap();
    let (code, out) = run(&d, &["build-twice", "--build", "gcc -o t.out t.c", "--artifact", "t.out"], &home);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("date or time"), "{out}");
    // An object left by an earlier build is not copied, so a build that would only link it again fails.
    assert!(Command::new("gcc").args(["-c", "-o", "a.o", "a.c"]).current_dir(&d).status().unwrap().success());
    let (code, out) = run(&d, &["build-twice", "--build", "gcc -o a.out a.o", "--artifact", "a.out"], &home);
    assert_eq!(code, Some(2), "{out}");
    // A compiler that is not there is Not checked, and with no --compiler a version is still written.
    let (code, out) = run(&d, &["build-twice", "--build", "gcc -o a.out a.c", "--artifact", "a.out", "--compiler", "nosuch"], &home);
    assert_eq!(code, Some(5), "{out}");
    let (_, out) = run(&d, &["build-twice", "--build", "gcc -o a.out a.c", "--artifact", "a.out"], &home);
    assert!(out.contains("Tool cc: "), "{out}");
    // Without Git, old outputs cannot be told from sources.
    let plain = dir("twice-plain", &[("a.c", "int main(void) { return 0; }\n")]);
    trust(&home, &plain);
    let (code, out) = run(&plain, &["build-twice", "--build", "gcc -o a.out a.c", "--artifact", "a.out"], &home);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked: not a pass.") && !out.contains("checks PASS"), "{out}");
    // A build that makes nothing is not a pass, even when an old artifact lies in the project.
    std::fs::write(d.join("old.out"), "x").unwrap();
    let (code, out) = run(&d, &["build-twice", "--build", "true", "--artifact", "old.out"], &home);
    assert_eq!(code, Some(2), "{out}");
}

// `$Prompt$` is asked for by the IDE; to the shell it is the variable Prompt, which is empty, and a `$`.
#[cfg(unix)]
#[test]
fn a_task_with_a_jetbrains_macro_left_in_it_is_not_run() {
    let home = dir("home-jb", &[]);
    let d = dir("jb-task", &[]);
    std::fs::create_dir_all(d.join(".run")).unwrap();
    for (name, script) in [("macro", "echo $HOME/x /tmp/work/$Prompt$* &gt; made.txt"), ("asked", "echo /tmp/work/$Prompt:which$ &gt; made.txt"), ("own", "a=1; b=2; echo $a$b $HOME:$PATH &gt; own.txt")] {
        let xml = format!("<component name=\"ProjectRunConfigurationManager\"><configuration name=\"{name}\" type=\"ShConfigurationType\"><option name=\"SCRIPT_TEXT\" value=\"{script}\" /><option name=\"EXECUTE_SCRIPT_FILE\" value=\"false\" /><method v=\"2\" /></configuration></component>");
        std::fs::write(d.join(format!(".run/{name}.run.xml")), xml).unwrap();
    }
    trust(&home, &d);
    for name in ["macro", "asked"] {
        let (code, out) = run(&d, &["run", name], &home);
        assert_eq!(code, Some(2), "{name}: {out}");
        assert!(out.contains("is not run") && !d.join("made.txt").exists(), "{out}");
    }
    let (code, out) = run(&d, &["run", "own"], &home);
    assert_eq!(code, Some(0), "{out}");
    assert!(std::fs::read_to_string(d.join("own.txt")).unwrap().starts_with("12 "), "{out}");
}

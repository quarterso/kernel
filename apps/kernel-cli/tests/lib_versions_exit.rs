//! `kernel-cli lib-versions` as a program, on made-up projects (PlatformIO, ESP-IDF, git submodules, CMake FetchContent). Hand sums:
//! - the PlatformIO project has two environments: `esp` with 1 library (not installed here) and `uno` with 5 libraries after
//!   `${common.lib_deps}` is followed (2 of common, 3 of its own), and one library that is installed and declared nowhere: 7 lines.
//!   uno: ArduinoJson 6.21.3 pinned and installed; Adafruit GFX `^1.11.5` a range (floating, FAIL); a URL with `#v2.1.0` pinned; a URL with `#main` a
//!   branch (FAIL); a name with no version (FAIL).
//! - ESP-IDF: 6 names: mdns (asked `^1.2.0`, locked 1.2.3), exact/lib (4.5.6, no lock), floaty/lib (`~3.0`, no lock: FAIL), gitonly/lib (a git source,
//!   no version: Not checked), idf (asked `>=5.0`, locked 5.1.2), made/up (locked to a commit, in the lock only).
//! - CMake: 7 declarations, found by line: unity 4, fmt 9, pinned_sha 10, nobody 14, tarball 15, loose 16, varlib 17. A declaration in a comment is not one.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

const INI: &str = "[platformio]
default_envs = uno

[common]
lib_deps =
    bblanchon/ArduinoJson@6.21.3
    adafruit/Adafruit GFX Library@^1.11.5

[env]
build_flags = -Wall

[env:uno]
platform = atmelavr
board = uno
lib_deps =
    ${common.lib_deps}
    https://github.com/example/made-up-lib.git#v2.1.0
    https://github.com/example/branchy.git#main
    madeuplib/Thing

[env:esp]
platform = espressif32
board = esp32dev
lib_deps = bblanchon/ArduinoJson@6.21.3
";

const LOCK: &str = "dependencies:
  espressif/mdns:
    component_hash: abc123
    source:
      registry_url: https://components.espressif.com
      type: service
    version: 1.2.3
  idf:
    source:
      type: idf
    version: 5.1.2
  made/up:
    source:
      git: https://example.org/made/up.git
      type: git
    version: 0123456789abcdef0123456789abcdef01234567
manifest_hash: aaaa
target: esp32
version: 2.0.0
";

const MANIFEST: &str = "dependencies:
  espressif/mdns: \"^1.2.0\"
  idf: \">=5.0\"
  floaty/lib: \"~3.0\"
  exact/lib: \"4.5.6\"
  gitonly/lib:
    git: https://example.org/gitonly.git
";

const CMAKE: &str = "cmake_minimum_required(VERSION 3.20)
include(FetchContent)
# FetchContent_Declare(commented_out GIT_REPOSITORY https://x GIT_TAG main)
FetchContent_Declare(
  unity
  GIT_REPOSITORY https://github.com/example/unity.git
  GIT_TAG        v2.5.2
)
FetchContent_Declare(fmt GIT_REPOSITORY https://github.com/example/fmt.git GIT_TAG master)
FetchContent_Declare(pinned_sha
  GIT_REPOSITORY https://github.com/example/p.git
  GIT_TAG 0123456789abcdef0123456789abcdef01234567 # a comment
)
FetchContent_Declare(nobody GIT_REPOSITORY https://github.com/example/n.git)
FetchContent_Declare(tarball URL https://example.org/dl/tarball-1.2.3.tar.gz URL_HASH SHA256=abcdef)
FetchContent_Declare(loose URL https://example.org/dl/loose.tar.gz)
FetchContent_Declare(varlib GIT_REPOSITORY https://x/y.git GIT_TAG ${VAR_TAG})
";

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-cli-lv-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(d: &Path, rel: &str, text: &str) -> String {
    let p = d.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, text).unwrap();
    p.display().to_string()
}

fn lv(d: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("lib-versions").arg(d).args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn pio_project() -> PathBuf {
    let d = dir();
    put(&d, "platformio.ini", INI);
    put(&d, ".pio/libdeps/uno/ArduinoJson/library.json", "{\"name\": \"ArduinoJson\", \"version\": \"6.21.3\"}");
    put(&d, ".pio/libdeps/uno/Adafruit GFX Library/library.properties", "name=Adafruit GFX Library\nversion=1.11.9\nauthor=made up\n");
    put(&d, ".pio/libdeps/uno/made-up-lib/library.json", "{\"name\": \"made-up-lib\", \"version\": \"2.1.0\"}");
    put(&d, ".pio/libdeps/uno/Extra/library.json", "{\"name\": \"Extra\", \"version\": \"0.4.0\"}");
    d
}

#[test]
fn platformio_declared_and_installed_versions_are_read_and_a_floating_one_fails() {
    let d = pio_project();
    let (code, out, err) = lv(&d, &[]);
    assert_eq!((code, err.as_str()), (Some(3), ""), "{out}");
    for l in [
        "PASS        Library bblanchon/ArduinoJson (platformio.ini, env uno): 6.21.3. Pinned (no --list: not held against allowed versions); declared and installed agree",
        "FAIL        Library adafruit/Adafruit GFX Library (platformio.ini, env uno): ^1.11.5. Floating: ^1.11.5 is a range or a name, not an exact version; 1.11.9 is installed now, and the next install may pick another",
        "PASS        Library made-up-lib (platformio.ini, env uno): 2.1.0. Pinned (no --list: not held against allowed versions); declared and installed agree",
        "FAIL        Library branchy (platformio.ini, env uno): https://github.com/example/branchy.git#main. Floating: the ref main is a branch or a name, not a version tag or a commit",
        "FAIL        Library madeuplib/Thing (platformio.ini, env uno): no version. Floating: no version is written: it is the newest",
        "Not checked Library Extra (.pio/libdeps, env uno). Installed but not in the lib_deps of its environment, so nothing fixes its version",
        "Not checked Library bblanchon/ArduinoJson (platformio.ini, env esp): 6.21.3. Not installed in .pio/libdeps/esp, so the version the build used was not read",
    ] {
        assert!(out.contains(l), "{l}\n{out}");
    }
    assert!(out.contains("platformio.ini: 2 environments") && out.contains(".pio/libdeps: 4 installed libraries"), "{out}");
    assert!(out.contains("3 FAILED:") && out.contains("2 Not checked:") && out.contains("2 PASS."), "{out}");
    // A pinned library that is not installed is held by what is declared with --declared-only.
    let (_, out, _) = lv(&d, &["--declared-only"]);
    assert!(out.contains("PASS        Library bblanchon/ArduinoJson (platformio.ini, env esp): 6.21.3. Pinned (no --list: not held against allowed versions); declared only (--declared-only): not installed here"), "{out}");
    // json
    let (_, json, _) = lv(&d, &["--json"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let libs = v["libraries"].as_array().unwrap();
    assert_eq!(libs.len(), 7, "{json}");
    assert!(libs.iter().any(|l| l["library"] == "branchy" && l["state"] == "FAIL" && l["used"].is_null()));
    assert!(libs.iter().any(|l| l["library"] == "made-up-lib" && l["used"] == "2.1.0"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn platformio_sections_extends_ranges_links_and_references() {
    let d = dir();
    put(&d, "platformio.ini", "[env]\nlib_deps = foo/Bar@1.0.0\n\n[env:a]\nboard = x\n\n[base]\nlib_deps = foo/Baz@2.0.0, qux/Q@>=1.0.0,<2.0.0\n    symlink://../lib/local\n    ${env.nothing_here}\n\n[env:b]\nextends = base\n");
    let (code, out, _) = lv(&d, &["--declared-only"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("PASS        Library foo/Bar (platformio.ini, env a): 1.0.0."), "[env] reaches an environment with none: {out}");
    assert!(out.contains("PASS        Library foo/Baz (platformio.ini, env b): 2.0.0."), "extends: {out}");
    assert!(out.contains("FAIL        Library qux/Q (platformio.ini, env b): >=1.0.0,<2.0.0. Floating: >=1.0.0,<2.0.0 is a range"), "a range with a comma stays one library: {out}");
    assert!(out.contains("Not checked Library local (platformio.ini, env b): symlink://../lib/local. A link to a local folder: its version is not known"), "{out}");
    assert!(out.contains("Not checked Library ${env.nothing_here} (platformio.ini, env b): ${env.nothing_here}. A reference that was not followed"), "{out}");
    // Declared 1.0.0 and installed 1.0.1: not what the build used.
    put(&d, ".pio/libdeps/a/Bar/library.json", "{\"name\": \"Bar\", \"version\": \"1.0.1\"}");
    let (_, out, _) = lv(&d, &[]);
    assert!(out.contains("FAIL        Library foo/Bar (platformio.ini, env a): 1.0.0. Floating: declared 1.0.0 but 1.0.1 is installed"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_installed_library_that_does_not_tell_its_version_is_not_checked() {
    let d = dir();
    put(&d, "platformio.ini", &format!("[env:a]\nboard = x\nlib_deps =\n    foo/Bar@1.0.0\n    https://example.org/made/up.git#{SHA}\n"));
    put(&d, ".pio/libdeps/a/Bar/library.json", "{\"name\": \"Bar\"}");
    put(&d, ".pio/libdeps/a/up/library.json", "{\"name\": \"up\", \"version\": \"2.1.0\"}");
    let (code, out, _) = lv(&d, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("its library file has no version") && out.contains("its library file says 2.1.0, which names no commit") && !out.contains("PASS        Library"), "{out}");
    let (code, out, _) = lv(&d, &["--declared-only"]);
    assert_eq!(code, Some(0), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn esp_idf_lock_and_manifests_are_read_and_the_lock_holds_a_range() {
    let d = dir();
    put(&d, "dependencies.lock", LOCK);
    put(&d, "main/idf_component.yml", MANIFEST);
    put(&d, "managed_components/espressif__mdns/idf_component.yml", "dependencies:\n  ignored/lib: \"*\"\n");
    let (code, out, err) = lv(&d, &[]);
    assert_eq!((code, err.as_str()), (Some(3), ""), "{out}");
    for l in [
        "PASS        Library espressif/mdns (ESP-IDF): 1.2.3. Pinned (no --list: not held against allowed versions); asked for ^1.2.0, locked to 1.2.3 by dependencies.lock",
        "PASS        Library exact/lib (ESP-IDF): 4.5.6. Pinned (no --list: not held against allowed versions); exact in the manifest; there is no lock entry",
        "FAIL        Library floaty/lib (ESP-IDF): ~3.0. Floating: ~3.0 is a range and dependencies.lock has no entry for it",
        "Not checked Library gitonly/lib (ESP-IDF). A git https://example.org/gitonly.git with no version",
        "PASS        Library idf (ESP-IDF): 5.1.2. Pinned (no --list: not held against allowed versions); asked for >=5.0, locked to 5.1.2 by dependencies.lock",
        "PASS        Library made/up (ESP-IDF): 0123456789abcdef0123456789abcdef01234567. Pinned (no --list: not held against allowed versions); in the lock only (a dependency of a dependency)",
    ] {
        assert!(out.contains(l), "{l}\n{out}");
    }
    assert!(!out.contains("ignored/lib"), "managed components are left out: {out}");
    assert!(out.contains("ESP-IDF: 3 lock entries, 1 manifest"), "{out}");
    assert!(out.contains("1 FAILED:") && out.contains("1 Not checked:") && out.contains("4 PASS."), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn git_submodules_are_held_at_their_commit() {
    let d = dir();
    let git = |args: &[&str]| {
        let o = Command::new("git").arg("-C").arg(&d).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    };
    git(&["init", "-q"]);
    put(&d, ".gitmodules", "[submodule \"vendor/libfoo\"]\n\tpath = vendor/libfoo\n\turl = https://example.org/libfoo.git\n\tbranch = main\n[submodule \"vendor/missing\"]\n\tpath = vendor/missing\n\turl = https://example.org/missing.git\n");
    git(&["update-index", "--add", "--cacheinfo", &format!("160000,{SHA},vendor/libfoo")]);
    let (code, out, _) = lv(&d, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains(&format!("PASS        Library vendor/libfoo (.gitmodules): {SHA}. Pinned (no --list: not held against allowed versions); tracks the branch main on an update with --remote; what is built is the commit")), "{out}");
    assert!(out.contains("Not checked Library vendor/missing (.gitmodules). The commit of the submodule was not read") || out.contains("Not checked Library vendor/missing (.gitmodules). The path vendor/missing is not a submodule in the index of this repository"), "{out}");
    // The list: a commit by its first 7 characters.
    let list = put(&d, "list.txt", "libfoo allowed 0123456\nmissing allowed 1.0.0\n");
    let (_, out, _) = lv(&d, &["--list", &list]);
    assert!(out.contains(&format!("PASS        Library vendor/libfoo (.gitmodules): {SHA}. Matches the list (allowed 0123456)")), "{out}");
    let list = put(&d, "list2.txt", "libfoo allowed abcdef1234\n");
    let (code, out, _) = lv(&d, &["--list", &list]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("Not on the list: allowed abcdef1234"), "{out}");
    // Not a repository: the commit cannot be read, and that is told.
    let d2 = dir();
    put(&d2, ".gitmodules", "[submodule \"x\"]\n\tpath = x\n\turl = https://example.org/x.git\n");
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("lib-versions").arg(&d2).env("GIT_CEILING_DIRECTORIES", std::env::temp_dir()).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(5), "{text}");
    assert!(text.contains("Not checked Library x (.gitmodules). The commit of the submodule was not read"), "{text}");
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&d2);
}

fn git_at(at: &Path, args: &[&str]) {
    let o = Command::new("git").arg("-C").arg(at).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

const ONE_MODULE: &str = "[submodule \"x\"]\n\tpath = x\n\turl = https://example.org/x.git\n";

/// Git reads .gitmodules only at the top of a repository. While Git was started straight from lib_versions.rs, a folder
/// below the top was told "not a submodule in the index", which is not why.
#[test]
fn a_folder_below_the_top_of_its_repository_is_not_read() {
    let d = dir();
    git_at(&d, &["init", "-q"]);
    put(&d, "fw/.gitmodules", ONE_MODULE);
    let (code, out, _) = lv(&d.join("fw"), &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked Library x (.gitmodules). The commit of the submodule was not read: this folder is fw inside its git repository, and git reads .gitmodules only at the top"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

/// The commits are read only through `quarter_engine::git::reads`, which does not ask Git in a project whose own settings
/// it does not know. While Git was started straight from lib_versions.rs, this commit was passed.
#[test]
fn a_project_git_setting_that_the_door_does_not_know_passes_no_commit() {
    let d = dir();
    git_at(&d, &["init", "-q"]);
    put(&d, ".gitmodules", ONE_MODULE);
    git_at(&d, &["update-index", "--add", "--cacheinfo", &format!("160000,{SHA},x")]);
    git_at(&d, &["config", "wizard.command", "x"]);
    let (code, out, _) = lv(&d, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked Library x (.gitmodules). The commit of the submodule was not read") && out.contains("\"wizard.command\""), "{out}");
    assert!(!out.contains(SHA), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn cmake_fetchcontent_tags_commits_and_hashes_are_pinned_and_branches_are_not() {
    let d = dir();
    let f = put(&d, "CMakeLists.txt", CMAKE);
    put(&d, "build/CMakeLists.txt", "FetchContent_Declare(left_out GIT_REPOSITORY https://x GIT_TAG main)\n");
    let (code, out, _) = lv(&d, &[]);
    assert_eq!(code, Some(3), "{out}");
    let at = |n: usize| format!("CMake FetchContent, {f}:{n}");
    for l in [
        format!("PASS        Library unity ({}): v2.5.2. Pinned", at(4)),
        format!("FAIL        Library fmt ({}): master. Floating: GIT_TAG master is a branch or a name, not a version tag or a commit", at(9)),
        format!("PASS        Library pinned_sha ({}): {SHA}. Pinned", at(10)),
        format!("FAIL        Library nobody ({}): no version. Floating: GIT_REPOSITORY with no GIT_TAG: it is the default branch", at(14)),
        format!("PASS        Library tarball ({}): tarball-1.2.3.tar.gz. Pinned", at(15)),
        format!("FAIL        Library loose ({}): https://example.org/dl/loose.tar.gz. Floating: URL with no URL_HASH: the file may change", at(16)),
        format!("Not checked Library varlib ({}): ${{VAR_TAG}}. GIT_TAG ${{VAR_TAG}} is a variable", at(17)),
    ] {
        assert!(out.contains(&l), "{l}\n{out}");
    }
    assert!(!out.contains("commented_out") && !out.contains("left_out"), "{out}");
    assert!(out.contains("CMake FetchContent: 7 declarations in 1 file"), "{out}");
    // With a list: allowed, required, not allowed, not on the list, and a required library that is not there.
    let list = put(&d, "list.txt", "unity allowed v2.5.2 v2.5.1\npinned_sha required 0123456789abcdef0123456789abcdef01234567\ntarball allowed 9.9.9\nbogus required 1.0.0\n");
    let (code, out, _) = lv(&d, &["--list", &list]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains(&format!("PASS        Library unity ({}): v2.5.2. Matches the list (allowed v2.5.2, v2.5.1)", at(4))), "{out}");
    assert!(out.contains(&format!("PASS        Library pinned_sha ({}): {SHA}. Matches the list (required {SHA})", at(10))), "{out}");
    assert!(out.contains(&format!("FAIL        Library tarball ({}): tarball-1.2.3.tar.gz. Not on the list: allowed 9.9.9", at(15))), "{out}");
    assert!(out.contains("FAIL        Library bogus: not found. Required 1.0.0 on the list, and no source names it"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_pinned_library_that_is_not_on_the_list_is_not_checked_and_nothing_found_is_told() {
    let d = dir();
    put(&d, "CMakeLists.txt", "FetchContent_Declare(unity GIT_REPOSITORY https://x/u.git GIT_TAG v2.5.2)\n");
    let list = put(&d, "list.txt", "other allowed 1.0.0\n");
    let (code, out, _) = lv(&d, &["--list", &list]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked Library unity") && out.contains("It is not on the list, so it is neither allowed nor required"), "{out}");
    // v2.5.2 and 2.5.2 are the same version.
    let list = put(&d, "list2.txt", "unity required 2.5.2\n");
    let (code, out, _) = lv(&d, &["--list", &list]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Matches the list (required 2.5.2)") && out.contains("All 1 check PASS."), "{out}");
    // An empty project has no source: that is Not checked, never a PASS.
    let empty = dir();
    let (code, out, _) = lv(&empty, &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked Sources. None of platformio.ini or .pio/libdeps"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&empty);
}

#[test]
fn bad_input_is_refused_with_a_reason() {
    let d = dir();
    put(&d, "CMakeLists.txt", "FetchContent_Declare(a GIT_REPOSITORY https://x/a.git GIT_TAG v1.0.0)\n");
    let l = |name: &str, text: &str| put(&d, name, text);
    let cases: Vec<(Vec<String>, &str)> = vec![
        (vec!["/no/such/folder".into()], "is not a folder"),
        (vec![d.display().to_string(), d.display().to_string()], "one project folder at most, 2 given"),
        (vec![d.display().to_string(), "--list".into(), "/no/such/list".into()], "cannot be read"),
        (vec![d.display().to_string(), "--list".into(), l("l1.txt", "a allowed\n")], "line 1: write NAME required VERSION, or NAME allowed VERSION VERSION"),
        (vec![d.display().to_string(), "--list".into(), l("l2.txt", "a maybe 1.0.0\n")], "line 1: the word maybe is not known: write required or allowed"),
        (vec![d.display().to_string(), "--list".into(), l("l3.txt", "a required 1.0.0 2.0.0\n")], "line 1: required takes one version, not 2"),
        (vec![d.display().to_string(), "--list".into(), l("l5.txt", "a allowed 1.0.0\nx/a required 1.0.0\n")], "line 2: the library x/a is on the list already"),
        (vec![d.display().to_string(), "--list".into(), l("l6.txt", "a allowed ^1.0.0\n")], "an exact version, not a range"),
        (vec![d.display().to_string(), "--list".into(), l("l7.txt", "a allowed *\n")], "an exact version, not a range"),
        (vec![d.display().to_string(), "--list".into(), l("l8.txt", "a allowed 1.0.0")], "the last line has no line end"),
        (vec![d.display().to_string(), "--list".into(), l("l9.txt", "# only a comment\n")], "no library is written"),
        (vec![d.display().to_string(), "--list".into(), l("l10.txt", "")], "is empty"),
        (vec![d.display().to_string(), "--wat".into()], "not an option of this command"),
        (vec![d.display().to_string(), "--list".into()], "--list needs a value"),
    ];
    for (args, why) in cases {
        let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("lib-versions").args(&args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {err}");
        assert!(err.contains(why) && out.stdout.is_empty(), "{args:?}: {err}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// `2.8` and `2.8.0` are one version: many makers leave the last zero out of one of the two files. `2.8` and `2.8.1` are not.
#[test]
fn a_version_without_its_last_zero_is_the_same_version() {
    for (installed, code) in [("2.8.0", 0), ("2.8.1", 3)] {
        let d = dir();
        put(&d, "platformio.ini", "[env:esp]\nplatform = espressif32\nlib_deps = knolleary/PubSubClient@2.8\n");
        put(&d, ".pio/libdeps/esp/PubSubClient/library.properties", &format!("name=PubSubClient\nversion={installed}\n"));
        let l = put(&d, "list.txt", "PubSubClient required 2.8\n");
        let (c, out, _) = lv(&d, &["--list", &l]);
        assert_eq!(c, Some(code), "{installed}: {out}");
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// The lock says which version was built. One that is cut off, one that has `*` for a local folder, and one that is older than the
/// manifest do not say it.
#[test]
fn a_lock_that_does_not_say_the_version_is_not_checked() {
    let lib = |lock: &str, asked: &str| {
        let d = dir();
        put(&d, "dependencies.lock", &format!("dependencies:\n  made/lib:\n    component_hash: abc\n{lock}"));
        put(&d, "main/idf_component.yml", &format!("dependencies:\n  made/lib: \"{asked}\"\n"));
        let (code, out, err) = lv(&d, &[]);
        let _ = std::fs::remove_dir_all(&d);
        (code, out + &err)
    };
    for (lock, asked, why) in [
        ("", "1.2.3", "has no version for it"),
        ("    version: '*'\n", "^1.2.0", "dependencies.lock has * for it"),
        ("    version: 1.3.0\n", "1.2.3", "he manifest asks for 1.2.3 and dependencies.lock has 1.3.0"),
    ] {
        let (code, out) = lib(lock, asked);
        assert_eq!(code, Some(5), "{asked}: {out}");
        assert!(out.contains("Not checked Library made/lib") && out.contains(why), "{why}: {out}");
    }
    for (lock, asked) in [("    version: 1.2.3\n", "1.2.3"), ("    version: 1.2.3\n", "==1.2.3"), ("    version: 1.2.3~1\n", "1.2.3"), ("    version: 1.3.0\n", "^1.2.0"), ("    version: 1.2.9\n", "1.2")] {
        let (code, out) = lib(lock, asked);
        assert_eq!(code, Some(0), "{asked}: {out}");
    }
}

/// The lock has the commit that the tag of a git source was at. That is pinned, and no other manifest.
#[test]
fn a_git_source_with_a_tag_and_a_commit_in_the_lock_is_pinned() {
    let d = dir();
    put(&d, "dependencies.lock", &format!("dependencies:\n  made/lib:\n    source:\n      git: https://example.com/lib.git\n      type: git\n    version: {SHA}\n"));
    put(&d, "main/idf_component.yml", "dependencies:\n  made/lib:\n    git: https://example.com/lib.git\n    version: v1.2.3\n");
    let (code, out, err) = lv(&d, &[]);
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(code, Some(0), "{out}{err}");
}

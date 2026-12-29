//! Which program of a project a debugger can start: how it is built, and what the build left.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::Value;

use crate::proc;
use crate::wsl::{Place, place_of, quote};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Way {
    /// The line that builds it. None when there is nothing to build by.
    pub build: Option<String>,
    /// Where its programs are, and how deep below it.
    within: PathBuf,
    deep: usize,
    /// The names of the programs that this build makes, where Cargo has said them. None takes every program found.
    only: Option<Vec<String>>,
}

/// How this project is built for a debugger: by its Makefile, by Cargo, or in a folder that CMake made.
pub fn way(root: &Path) -> Way {
    let has = |n: &str| root.join(n).is_file();
    if has("Cargo.toml") {
        let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), |t| root.join(t));
        return Way { build: Some("cargo build".into()), within: target.join("debug"), deep: 0, only: None };
    }
    if crate::make::makefile(root).is_some() {
        return Way { build: Some("make".into()), within: root.into(), deep: 1, only: None };
    }
    let newest = |all: Vec<PathBuf>| all.into_iter().filter(|d| d.join("CMakeCache.txt").is_file()).max_by_key(|d| changed(&d.join("CMakeCache.txt")));
    let below = |d: &Path| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    // CMake presets often give each preset its own folder in the build folder, as build/Debug. That is looked at only when
    // there is no build folder nearer. A cache that was committed with a library, as third_party/x, is not one of them.
    let built = newest(std::iter::once(root.to_path_buf()).chain(below(root)).collect()).or_else(|| newest(below(root).iter().filter(|d| place_for_builds(d)).flat_map(|d| below(d)).filter(|d| d.join("CMakeCache.txt").is_file() && made_for(d, root)).collect()));
    if let Some(d) = built {
        let name = d.strip_prefix(root).ok().map(|n| n.to_string_lossy().replace('\\', "/")).filter(|n| !n.is_empty()).unwrap_or(".".into());
        // A folder for several kinds of build has to be told which.
        let kinds = std::fs::read_to_string(d.join("CMakeCache.txt")).is_ok_and(|t| t.lines().any(|l| l.starts_with("CMAKE_CONFIGURATION_TYPES:") && !l.ends_with('=')));
        return Way { build: Some(format!("cmake --build {}{}", quote(&name), if kinds { " --config Debug" } else { "" })), within: d, deep: 3, only: None };
    }
    Way { build: None, within: root.into(), deep: 1, only: None }
}

/// The same way, after its build ran: where that build really put its programs. Cargo is asked, since in a workspace, or
/// with a target folder of its own in `.cargo/config.toml`, that is not `target` in this folder. When Cargo gives no
/// answer, the way stays as it was.
pub fn built(root: &Path, way: Way) -> Way {
    if way.build.as_deref() != Some("cargo build") {
        return way;
    }
    let place = place_of(root);
    let ask = place.shell("cargo metadata --no-deps --format-version 1", root, &[]);
    let Ok((0, out, _)) = proc::capture(ask, "", Duration::from_secs(30)) else { return way };
    let Ok(said) = serde_json::from_slice::<Value>(&out) else { return way };
    let Some(target) = said["target_directory"].as_str() else { return way };
    Way { within: place.back(target).join("debug"), only: cargo_programs(&said), ..way }
}

/// The names of the programs that `cargo build` makes where `cargo metadata` ran: those of the default members there.
/// A member of a workspace shares its target folder with the others, and theirs are not its programs. None when Cargo
/// is too old to say which members these are.
fn cargo_programs(said: &Value) -> Option<Vec<String>> {
    let here = said["workspace_default_members"].as_array()?;
    let packages = said["packages"].as_array()?.iter().filter(|p| here.contains(&p["id"]));
    let targets = packages.flat_map(|p| p["targets"].as_array().into_iter().flatten());
    let bins = targets.filter(|t| t["kind"].as_array().is_some_and(|k| k.iter().any(|k| k == "bin")));
    Some(bins.filter_map(|t| t["name"].as_str().map(String::from)).collect())
}

/// Whether a folder can hold the build folders of this project: not a hidden one, a link or one of packages.
fn place_for_builds(d: &Path) -> bool {
    let name = d.file_name().unwrap_or_default().to_string_lossy();
    !name.starts_with('.') && !matches!(&*name, "node_modules" | "_deps" | "target") && d.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// Whether the build folder `d` was made for the project in `root`. CMake writes the folder of the sources into its cache. A
/// cache that does not say it counts only when the folder has no CMakeLists.txt, and so is no project of its own.
fn made_for(d: &Path, root: &Path) -> bool {
    let cache = std::fs::read(d.join("CMakeCache.txt")).unwrap_or_default();
    let cache = String::from_utf8_lossy(&cache);
    let Some(home) = cache.lines().find_map(|l| l.strip_prefix("CMAKE_HOME_DIRECTORY:INTERNAL=")) else {
        return !d.join("CMakeLists.txt").is_file();
    };
    let plain = |p: &str| {
        let p = p.trim().replace('\\', "/");
        let p = p.strip_prefix("//?/").unwrap_or(&p).trim_end_matches('/').to_string();
        if cfg!(windows) { p.to_lowercase() } else { p }
    };
    let real = root.canonicalize().ok();
    if plain(home) == plain(&place_of(root).path(root)) || real.as_ref().is_some_and(|r| plain(home) == plain(&r.to_string_lossy())) {
        return true;
    }
    // The same folder can be written with a link in it. On Windows the disk is not asked: the cache is a stranger's file, and
    // a name in it can lead to a different computer.
    cfg!(unix) && real.is_some() && std::fs::canonicalize(home.trim()).ok() == real
}

fn changed(p: &Path) -> SystemTime {
    std::fs::metadata(p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// A program of the tests by its name, such as `test_table`, `table-tests` or `tests/run`.
fn tests_by_name(p: &Path) -> bool {
    let name = p.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    name.split(['_', '-', '.']).any(|w| w == "test" || w == "tests") || p.parent().and_then(|d| d.file_name()).is_some_and(|d| d == "test" || d == "tests")
}

/// The programs that are there, the newest first. Those of the tests come last: "make test" leaves the newest
/// program, and it is not the one that a person means.
pub fn programs(root: &Path, way: &Way) -> Vec<PathBuf> {
    let windows = cfg!(windows) && matches!(place_of(root), Place::Here);
    found(root, way, vec![(way.within.clone(), 0)], |p| can_run(p, windows))
}

/// The program that the build of this folder made, for a memory check: the first of [`programs`]. A Makefile can put it deeper, as
/// build/debug/app. That is looked for when there is none nearer but those of the tests, and only in the folders that are for it:
/// this program is started, and a tool that came with the project is not to be. Beside firmware it is a tool of the build too.
pub fn made(root: &Path) -> Option<PathBuf> {
    let way = way(root);
    let near = programs(root, &way).into_iter().next();
    let of_tests = |p: &PathBuf| tests_by_name(p.strip_prefix(root).unwrap_or(p));
    if way.build.as_deref() != Some("make") || near.as_ref().is_some_and(|p| !of_tests(p)) || !chips(root, &way).is_empty() {
        return near;
    }
    let way = Way { deep: 3, ..way };
    let places = || ["build", "bin", "out"].map(|n| (root.join(n), 1)).to_vec();
    let windows = cfg!(windows) && matches!(place_of(root), Place::Here);
    let deeper = if found(root, &way, places(), is_firmware).is_empty() { found(root, &way, places(), |p| can_run(p, windows)) } else { vec![] };
    deeper.into_iter().find(|p| !of_tests(p) || near.is_none()).or(near)
}

/// The programs for a chip that the build left, in the same order. This computer cannot start them: a debugger reaches them
/// through the GDB server of a probe.
pub fn chips(root: &Path, way: &Way) -> Vec<PathBuf> {
    let below = |d: PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir());
    let mut places = vec![(way.within.clone(), 0)];
    if way.build.as_deref() == Some("cargo build") {
        // Cargo gives each kind of processor a folder of its own: target/thumbv7em-none-eabihf/debug.
        places.extend(way.within.parent().into_iter().flat_map(|t| below(t.to_path_buf())).map(|d| (d.join("debug"), way.deep)));
    } else {
        // PlatformIO builds into a hidden folder, one below it for each board.
        places.extend(below(root.join(".pio/build")).map(|d| (d, way.deep)));
    }
    let mut out = found(root, way, places, is_firmware);
    out.dedup();
    out
}

/// The files that are taken, from some folders and as deep below them as the way says.
fn found(root: &Path, way: &Way, mut todo: Vec<(PathBuf, usize)>, takes: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut out = vec![];
    while let Some((d, deep)) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let (p, n) = (e.path(), e.file_name().to_string_lossy().into_owned());
            if n.starts_with('.') || ["CMakeFiles", "node_modules", "target", "_deps"].contains(&n.as_str()) {
                continue;
            }
            if p.is_dir() {
                if deep < way.deep && todo.len() < 400 { todo.push((p, deep + 1)) }
            } else if takes(&p) && way.only.as_ref().is_none_or(|all| all.iter().any(|a| a == n.strip_suffix(".exe").unwrap_or(&n))) {
                out.push((changed(&p), p));
            }
        }
    }
    out.sort_by(|a, b| b.cmp(a));
    out.sort_by_key(|x| tests_by_name(x.1.strip_prefix(root).unwrap_or(&x.1)));
    out.into_iter().map(|x| x.1).collect()
}

/// The line for a terminal that starts a program of this folder, named from there, with what a person typed behind it.
/// On Windows it goes into the Linux that this folder uses.
pub fn line(folder: &Path, name: &str, typed: &str) -> String {
    let name = if name.starts_with('/') { name.to_string() } else { format!("./{}", name.replace('\\', "/")) };
    let line = match place_of(folder) {
        Place::Here if cfg!(windows) => format!("\"{}\" {typed}", folder.join(name.trim_start_matches("./")).display()),
        Place::Here => format!("{} {typed}", quote(&name)),
        Place::Wsl(distro) => format!("wsl.exe -d {distro} --cd \"{}\" -- {} {typed}", folder.display(), quote(&name)),
    };
    line.trim_end().to_string()
}

/// What a person types behind the name of a program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Given {
    pub args: Vec<String>,
    /// The text of the file behind `<`.
    pub input: Option<String>,
}

/// Reads `-n 3 "two words" < input.txt` as a shell does. A file is looked for from `folder`.
pub fn given(line: &str, folder: &Path) -> Result<Given, String> {
    // Each word, and whether it is a sign of the shell.
    let mut words: Vec<(String, bool)> = vec![];
    let (mut now, mut quote): (Option<String>, Option<char>) = (None, None);
    for ch in line.chars() {
        match (ch, quote) {
            (q, Some(x)) if q == x => quote = None,
            ('"' | '\'', None) => {
                quote = Some(ch);
                now.get_or_insert_default();
            }
            (ch, None) if ch.is_whitespace() => words.extend(now.take().map(|w| (w, false))),
            ('<' | '>' | '|', None) => {
                words.extend(now.take().map(|w| (w, false)));
                words.push((ch.into(), true));
            }
            _ => now.get_or_insert_default().push(ch),
        }
    }
    words.extend(now.map(|w| (w, false)));
    let mut out = Given::default();
    let mut words = words.into_iter();
    while let Some((word, sign)) = words.next() {
        if !sign {
            out.args.push(word);
            continue;
        }
        if word != "<" {
            return Err(format!("\"{word}\" works in the terminal only. Here, \"< file\" may stand behind the arguments, and what the program writes is shown."));
        }
        let Some((name, false)) = words.next() else {
            return Err("There is no file behind \"<\".".into());
        };
        let bytes = std::fs::read(folder.join(&name)).map_err(|e| format!("{name} cannot be read: {e}"))?;
        out.input = Some(String::from_utf8_lossy(&bytes).into_owned());
    }
    Ok(out)
}

/// A file that is a program, and no script, library or half-made part of one.
fn can_run(p: &Path, windows: bool) -> bool {
    use std::io::Read;
    let ext = p.extension().and_then(|x| x.to_str()).unwrap_or_default().to_lowercase();
    if windows {
        return ext == "exe";
    }
    if matches!(ext.as_str(), "o" | "so" | "a" | "dylib" | "ko" | "d" | "rlib" | "rmeta" | "exe" | "dll") || p.to_string_lossy().contains(".so.") {
        return false;
    }
    let mut head = [0; 4];
    let Ok(mut f) = std::fs::File::open(p) else { return false };
    if f.read_exact(&mut head).is_err() {
        return false;
    }
    // Linux programs begin with ELF, the Mac's with one of its own signs.
    if &head != b"\x7fELF" {
        return matches!(head, [0xcf, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe]);
    }
    // Bytes 4 to 19: byte 5 is the byte order, 18 and 19 are the machine.
    let mut more = [0; 16];
    f.read_exact(&mut more).is_err() || !for_a_chip(&more)
}

/// A linked program for a chip, and no object file or library of one.
fn is_firmware(p: &Path) -> bool {
    use std::io::Read;
    let ext = p.extension().and_then(|x| x.to_str()).unwrap_or_default().to_lowercase();
    if matches!(ext.as_str(), "o" | "obj" | "so" | "a" | "d" | "rlib" | "rmeta") {
        return false;
    }
    let mut head = [0; 20];
    if std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut head)).is_err() || !head.starts_with(b"\x7fELF") {
        return false;
    }
    let mut more = [0; 16];
    more.copy_from_slice(&head[4..]);
    // Bytes 16 and 17 are the kind of file: 2 is a program at fixed addresses, 3 one that can lie anywhere.
    let kind = [head[16], head[17]];
    let kind = if head[5] == 2 { u16::from_be_bytes(kind) } else { u16::from_le_bytes(kind) };
    matches!(kind, 2 | 3) && for_a_chip(&more)
}

/// Whether an ELF is firmware for a chip, which no debugger can start on this computer: ARM of 32 bits, RISC-V, AVR or
/// Xtensa, unless this computer is one of these itself. `head` is what follows the first four bytes.
fn for_a_chip(head: &[u8; 16]) -> bool {
    let machine = [head[14], head[15]];
    let machine = if head[1] == 2 { u16::from_be_bytes(machine) } else { u16::from_le_bytes(machine) };
    match machine {
        40 => !cfg!(target_arch = "arm"),
        243 => !cfg!(any(target_arch = "riscv32", target_arch = "riscv64")),
        83 | 94 => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_says_how_it_is_built_and_what_came_of_it() {
        let d = std::env::temp_dir().join(format!("kernel-program-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let put = |n: &str, b: &[u8]| { let p = d.join(n); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, b).unwrap() };
        put("a/Makefile", b"all:\n");
        put("a/list", b"\x7fELF...");
        put("a/list.o", b"\x7fELF...");
        put("a/run.sh", b"#!/bin/sh");
        put("b/build/CMakeCache.txt", b"CMAKE_CONFIGURATION_TYPES:STRING=Debug;Release\n");
        put("b/build/app/tool", b"\x7fELF...");
        put("b/build/CMakeFiles/3/a.out", b"\x7fELF...");
        put("c/notes.txt", b"");
        let w = way(&d.join("a"));
        assert_eq!(w.build.as_deref(), Some("make"));
        if !cfg!(windows) {
            assert_eq!(programs(&d.join("a"), &w), [d.join("a/list")]);
            assert_eq!(programs(&d.join("b"), &way(&d.join("b"))), [d.join("b/build/app/tool")]);
        }
        assert_eq!(way(&d.join("b")).build.as_deref(), Some("cmake --build build --config Debug"));
        assert_eq!(way(&d.join("c")).build, None);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A Makefile that builds into build/debug left its program two down, and Check memory said that there was none.
    #[cfg(unix)]
    #[test]
    fn a_program_that_make_put_deeper_is_found_when_none_is_nearer() {
        let d = std::env::temp_dir().join(format!("kernel-program-deeper-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let put = |n: &str| { let p = d.join(n); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, b"\x7fELF...").unwrap() };
        put("build/debug/app");
        std::fs::write(d.join("Makefile"), "all:\n").unwrap();
        put("tests/run");
        put("tools/linux/flasher");
        assert_eq!(made(&d), Some(d.join("build/debug/app")));
        put("bin/tool");
        assert_eq!(made(&d), Some(d.join("bin/tool")));
        std::fs::remove_file(d.join("bin/tool")).unwrap();
        // Firmware beside it: `app` is a tool of the build, and nothing is started for it.
        let mut chip = b"\x7fELF\x01\x01\x01".to_vec();
        chip.resize(52, 0);
        (chip[16], chip[18]) = (2, 40);
        std::fs::write(d.join("build/debug/fw.elf"), chip).unwrap();
        assert_eq!(made(&d), Some(d.join("tests/run")));
        std::fs::remove_file(d.join("tests/run")).unwrap();
        assert_eq!(made(&d), None);
        // The same when the firmware is in the project's own folder.
        std::fs::rename(d.join("build/debug/fw.elf"), d.join("fw.elf")).unwrap();
        assert_eq!(made(&d), None);
        std::fs::remove_file(d.join("fw.elf")).unwrap();
        assert_eq!(made(&d), Some(d.join("build/debug/app")));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// CMake presets put each build in its own folder two down. The newest one is taken, and one nearer wins over both.
    #[test]
    fn the_build_folder_of_a_preset_is_found_two_down() {
        let d = std::env::temp_dir().join(format!("kernel-program-presets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let put = |n: &str, b: &[u8]| { let p = d.join(n); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, b).unwrap() };
        put("CMakeLists.txt", b"");
        assert_eq!(way(&d).build, None);
        for (age, n) in ["build/Debug", "build/Release", ".cache/newer"].iter().enumerate() {
            put(&format!("{n}/CMakeCache.txt"), b"");
            let at = SystemTime::now() - std::time::Duration::from_secs(100 - age as u64);
            std::fs::File::options().append(true).open(d.join(n).join("CMakeCache.txt")).unwrap().set_modified(at).unwrap();
        }
        assert_eq!(way(&d).build.as_deref(), Some("cmake --build build/Release"));
        // Firmware for a chip is no program that this computer can start. One for a PC is (machine 62, x86-64).
        let elf = |machine: u8| { let mut b = b"\x7fELF\x01\x01\x01".to_vec(); b.resize(52, 0); b[18] = machine; b };
        put("build/Release/amp.elf", &elf(94));
        put("build/Release/tool", &elf(62));
        if !cfg!(windows) {
            assert_eq!(programs(&d, &way(&d)), [d.join("build/Release/tool")]);
        }
        put("out/CMakeCache.txt", b"");
        assert_eq!(way(&d).build.as_deref(), Some("cmake --build out"));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Firmware is offered for a chip and never as a program of this computer, wherever the build put it. An object file is no
    /// program of either.
    #[test]
    fn a_program_for_a_chip_is_found_and_is_none_that_this_computer_starts() {
        let d = std::env::temp_dir().join(format!("kernel-program-chips-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let put = |n: &str, b: &[u8]| { let p = d.join(n); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, b).unwrap() };
        let elf = |machine: u8, kind: u8| { let mut b = b"\x7fELF\x01\x01\x01".to_vec(); b.resize(52, 0); (b[16], b[18]) = (kind, machine); b };
        // A Makefile that leaves an ELF for Arm, an object file for it and a program for a PC.
        put("make/Makefile", b"all:\n");
        put("make/build/fw.elf", &elf(40, 2));
        put("make/build/half.elf", &elf(40, 1));
        put("make/build/main.o", &elf(40, 2));
        put("make/build/tool", &elf(62, 2));
        let root = d.join("make");
        assert_eq!(chips(&root, &way(&root)), [root.join("build/fw.elf")]);
        assert!(!programs(&root, &way(&root)).contains(&root.join("build/fw.elf")));
        // PlatformIO has a folder for each board, in one that is hidden.
        let root = d.join("pio");
        put("pio/platformio.ini", b"");
        put("pio/.pio/build/nucleo/firmware.elf", &elf(40, 2));
        assert_eq!(chips(&root, &way(&root)), [root.join(".pio/build/nucleo/firmware.elf")]);
        // Cargo has one for each processor. The programs of a member that was not built here are not offered.
        let root = d.join("cargo");
        put("cargo/target/thumbv6m-none-eabi/debug/fw", &elf(40, 2));
        put("cargo/target/thumbv6m-none-eabi/debug/other", &elf(40, 2));
        let w = Way { build: Some("cargo build".into()), within: root.join("target/debug"), deep: 0, only: Some(vec!["fw".into()]) };
        assert_eq!(chips(&root, &w), [root.join("target/thumbv6m-none-eabi/debug/fw")]);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A library that somebody configured once and committed with its cache is no build of this project.
    #[test]
    fn a_cache_that_came_with_a_library_is_no_build_of_this_project() {
        let d = std::env::temp_dir().join(format!("kernel-program-library-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let put = |n: &str, b: &[u8]| { let p = d.join(n); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, b).unwrap() };
        put("CMakeLists.txt", b"");
        put("third_party/x/CMakeCache.txt", b"CMAKE_HOME_DIRECTORY:INTERNAL=/home/somebody/x\n");
        assert_eq!(way(&d).build, None);
        put("third_party/x/CMakeCache.txt", format!("CMAKE_HOME_DIRECTORY:INTERNAL={}\n", d.join("third_party/x").display()).as_bytes());
        assert_eq!(way(&d).build, None);
        // A cache that names no sources, in a folder that is a project of its own.
        put("third_party/x/CMakeCache.txt", b"");
        put("third_party/x/CMakeLists.txt", b"");
        assert_eq!(way(&d).build, None);
        // The build of this project is found beside it, also when the library's cache is newer.
        put("build/Debug/CMakeCache.txt", format!("CMAKE_HOME_DIRECTORY:INTERNAL={}\n", d.display()).as_bytes());
        put("third_party/x/CMakeCache.txt", b"");
        assert_eq!(way(&d).build.as_deref(), Some("cmake --build build/Debug"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_program_of_the_tests_is_not_taken_for_the_program() {
        let d = std::env::temp_dir().join(format!("kernel-program-tests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("tests")).unwrap();
        std::fs::write(d.join("Makefile"), "all:\n").unwrap();
        // From the oldest to the newest. "latest" has the word in it and is no test.
        for (age, n) in ["latest", "words", "test_table", "table-test", "tests/run"].iter().enumerate() {
            std::fs::write(d.join(n), b"\x7fELF...").unwrap();
            let at = SystemTime::now() - std::time::Duration::from_secs(100 - age as u64);
            std::fs::File::options().append(true).open(d.join(n)).unwrap().set_modified(at).unwrap();
        }
        if !cfg!(windows) {
            let names: Vec<String> = programs(&d, &way(&d)).iter().map(|p| p.strip_prefix(&d).unwrap().to_string_lossy().into_owned()).collect();
            assert_eq!(names, ["words", "latest", "tests/run", "table-test", "test_table"]);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn arguments_are_read_as_a_shell_reads_them() {
        let d = std::env::temp_dir().join(format!("kernel-given-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("in put.txt"), "one\ntwo\n").unwrap();
        let args = |s: &str| given(s, &d).unwrap().args;
        assert_eq!(args("a \"two words\" 'it is' b\"c d\"e  "), ["a", "two words", "it is", "bc de"]);
        assert_eq!((args(""), args("\"\"")), (vec![], vec![String::new()]));
        assert_eq!(args("'<' \"a|b\""), ["<", "a|b"]);
        if !cfg!(windows) {
            assert_eq!((line(&d, "words", " ").as_str(), line(&d, "bin/my words", "-d 'a b' < x").as_str()), ("./words", "'./bin/my words' -d 'a b' < x"));
        }
        assert_eq!(given("-d tree<'in put.txt' -s", &d).unwrap(), Given { args: vec!["-d".into(), "tree".into(), "-s".into()], input: Some("one\ntwo\n".into()) });
        assert!(given("< gone.txt", &d).unwrap_err().starts_with("gone.txt cannot be read"));
        assert!(given("a <", &d).unwrap_err().contains("no file behind"));
        assert!(given("a | sort", &d).unwrap_err().contains("terminal only"));
        std::fs::remove_dir_all(d).unwrap();
    }
}

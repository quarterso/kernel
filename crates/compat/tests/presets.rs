//! The tasks of a CMake project with presets. The files are written here in the shape that STM32CubeMX uses: a hidden preset
//! with the folder and the toolchain file, and Debug and Release that inherit it.

mod common;

use common::Dir;
use quarter_compat::presets::{self, FILES};
use quarter_compat::{Os, ProjectSetup, TaskGroup};

const LISTS: &str = "cmake_minimum_required(VERSION 3.22)\nproject(amp C ASM)\nenable_testing()\nadd_executable(amp Core/Src/main.c)\n";
const DEFAULT: &str = r#"{"name":"default","hidden":true,"generator":"Ninja","binaryDir":"${sourceDir}/build/${presetName}","toolchainFile":"${sourceDir}/cmake/gcc-arm-none-eabi.cmake"}"#;

fn file(more: &str, end: &str) -> String {
    format!(r#"{{"version":3,"configurePresets":[{DEFAULT},{{"name":"Debug","inherits":"default"}},{{"name":"Release","inherits":"default"}}{more}]{end}}}"#)
}

fn commands(d: &Dir, p: &ProjectSetup) -> Vec<(String, String, TaskGroup)> {
    p.tasks.iter().map(|t| (t.name.clone(), d.short(&t.command), t.group)).collect()
}

fn build(name: &str, command: &str) -> (String, String, TaskGroup) {
    (name.into(), command.into(), TaskGroup::Build)
}

#[test]
fn presets_become_tasks() {
    let d = Dir::new(&[("CMakeLists.txt", LISTS), (FILES[0], &file("", ""))]);
    // The toolchain file is for a chip: no Run task and no Test task, and the plain task that builds for this computer is gone.
    let want = [build("cmake: build Debug", "cmake --preset Debug && cmake --build ./build/Debug"), build("cmake: build Release", "cmake --preset Release && cmake --build ./build/Release")];
    for os in [Os::Linux, Os::Mac, Os::Windows] {
        let p = d.load(os);
        assert_eq!(commands(&d, &p), want, "{os:?}");
        assert!(p.notes.is_empty(), "{:?}", p.notes);
        assert!(p.tasks.iter().all(|t| t.missing().is_empty() && t.cwd == d.0));
    }
    let read = presets::of(&d.0).expect("the project has presets").unwrap();
    assert_eq!(read.list.iter().map(|p| p.path(&d.0).unwrap()).collect::<Vec<_>>(), [d.0.join("build/Debug"), d.0.join("build/Release")]);

    // With build presets, as STM32CubeMX writes them, those are used.
    let with = file("", r#","buildPresets":[{"name":"Debug","configurePreset":"Debug"},{"name":"Release","configurePreset":"Release"}]"#);
    d.write(FILES[0], with.as_bytes());
    let got = commands(&d, &d.load(Os::Linux));
    assert_eq!(got[0].1, "cmake --preset Debug && cmake --build --preset Debug");
    assert_eq!(got.len(), 2, "{got:?}");
}

#[test]
fn a_project_without_presets_keeps_its_tasks() {
    let d = Dir::new(&[("CMakeLists.txt", LISTS)]);
    let line = "cmake -S . -B build && cmake --build build";
    let want = vec![
        build("cmake: build", line),
        ("cmake: test".into(), format!("{line} && ctest --test-dir build --output-on-failure"), TaskGroup::Test),
        ("cmake: run amp".into(), format!("{line} --target amp && ./build/amp"), TaskGroup::Run),
    ];
    let p = d.load(Os::Linux);
    assert_eq!(commands(&d, &p), want);
    assert!(p.notes.is_empty(), "{:?}", p.notes);
    assert!(presets::of(&d.0).is_none());
    // A preset file without a configure preset changes nothing.
    d.write(FILES[0], b"{\"version\":3}");
    assert_eq!(commands(&d, &d.load(Os::Linux)), want);
    assert!(presets::of(&d.0).is_none());
}

#[test]
fn an_included_preset_is_named_and_not_guessed() {
    let more = r#",{"name":"Board","inherits":"board-base"}"#;
    let d = Dir::new(&[
        ("CMakeLists.txt", LISTS),
        (FILES[0], &file(more, r#","include":["cmake/boards.json"]"#)),
        ("cmake/boards.json", r#"{"version":4,"configurePresets":[{"name":"board-base","hidden":true,"binaryDir":"b"},{"name":"Nucleo","binaryDir":"${sourceDir}/nucleo"}]}"#),
    ]);
    let p = d.load(Os::Linux);
    let names: Vec<&str> = p.tasks.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["cmake: build Debug", "cmake: build Release"], "neither Board nor Nucleo has a task");
    let note = |name: &str, why: &str| p.notes.iter().any(|n| n.contains(&format!("{name:?}")) && n.contains(why));
    assert!(note("Board", "inherits board-base"), "{:?}", p.notes);
    assert!(note("Nucleo", "it is in cmake/boards.json, which CMakePresets.json includes"), "{:?}", p.notes);
    // A file outside the project is not opened.
    d.write(FILES[0], file("", r#","include":["../boards.json","$penv{HOME}/x.json"]"#).as_bytes());
    let read = presets::read(&d.0).unwrap();
    assert_eq!((read.list.len(), read.left.len()), (2, 1), "{:?}", read.left);
}

#[test]
fn a_preset_that_is_not_read_never_brings_the_plain_task_back() {
    let d = Dir::new(&[("CMakeLists.txt", LISTS), (FILES[0], r#"{"configurePresets":[{"name":"x","binaryDir":"${sourceDir}/${hostSystemName}"}]}"#)]);
    let p = d.load(Os::Linux);
    assert!(p.tasks.is_empty(), "{:?}", p.tasks);
    assert!(p.notes.iter().any(|n| n.contains("${hostSystemName}")), "{:?}", p.notes);
    // A file that cannot be read says so, and offers nothing.
    d.write(FILES[0], b"{ not json");
    let p = d.load(Os::Linux);
    assert!(p.tasks.is_empty() && p.notes.iter().any(|n| n.contains("CMakePresets.json cannot be read")), "{:?}", p.notes);
}

#[test]
fn names_with_signs_of_the_shell_are_quoted_and_a_line_break_is_refused() {
    let text = r#"{"configurePresets":[{"name":"a; rm -rf b","binaryDir":"${sourceDir}/build/${presetName}"},{"name":"two\nlines","binaryDir":"b"},{"name":"--trace","binaryDir":"b"},{"name":"${file}","binaryDir":"b"}]}"#;
    let d = Dir::new(&[("CMakeLists.txt", "set(CMAKE_SYSTEM_NAME Generic)\nproject(amp C)\n"), (FILES[0], text)]);
    let p = d.load(Os::Linux);
    assert_eq!(commands(&d, &p), [build("cmake: build a; rm -rf b", "cmake --preset 'a; rm -rf b' && cmake --build './build/a; rm -rf b'")]);
    assert_eq!(p.notes.len(), 3, "{:?}", p.notes);
}

/// A project for this computer keeps its tests and its programs, each in the folder of its preset. A program in that folder that
/// is for an ARM chip takes them away.
#[test]
fn a_program_for_this_computer_can_be_run_and_one_for_a_chip_cannot() {
    let d = Dir::new(&[("CMakeLists.txt", LISTS), (FILES[0], r#"{"configurePresets":[{"name":"dev","binaryDir":"${sourceDir}/out"}]}"#)]);
    let line = "cmake --preset dev && cmake --build ./out";
    assert_eq!(
        commands(&d, &d.load(Os::Linux)),
        [
            build("cmake: build dev", line),
            ("cmake: test dev".into(), format!("{line} && ctest --test-dir ./out --output-on-failure"), TaskGroup::Test),
            ("cmake: run amp (dev)".into(), format!("{line} --target amp && ./out/amp"), TaskGroup::Run),
        ]
    );
    let mut head = b"\x7fELF\x01\x01\x01".to_vec();
    head.resize(52, 0);
    head[18] = 40;
    d.write("out/amp.elf", &head);
    assert_eq!(commands(&d, &d.load(Os::Linux)), [build("cmake: build dev", line)]);
}

/// PlatformIO, ESP-IDF, Zephyr and the Pico SDK say themselves where their build is.
#[test]
fn a_tool_that_builds_the_firmware_itself_keeps_its_own_way() {
    let presets_file = file("", "");
    for (name, text) in [("platformio.ini", "[env:uno]\nboard = uno\n"), ("west.yml", ""), ("CMakeLists.txt", "pico_sdk_init()\nadd_executable(blink b.c)\n"), ("CMakeLists.txt", "include($ENV{IDF_PATH}/tools/cmake/project.cmake)\nproject(a)\n")] {
        let d = Dir::new(&[("CMakeLists.txt", LISTS), (FILES[0], &presets_file)]);
        d.write(name, text.as_bytes());
        assert!(presets::of(&d.0).is_none(), "{name}: {text}");
    }
    let d = Dir::new(&[("CMakeLists.txt", LISTS), (FILES[0], &presets_file), ("memory.x", "MEMORY {}\n")]);
    assert!(presets::of(&d.0).is_some(), "a linker script of that name is no Cargo project");
    let d = Dir::new(&[("CMakeLists.txt", "pico_sdk_init()\nadd_executable(blink b.c)\n"), (FILES[0], &presets_file)]);
    assert!(d.load(Os::Linux).tasks.iter().any(|t| t.command == "cmake -S . -B build && cmake --build build"));
}

//! The build of a CMake project with presets: which ELF counts, how large it is, and when it may not be the build that is
//! wanted. Everything is made here by hand (cubemx_by_hand); no real STM32CubeMX project was read.

mod cubemx_by_hand;

use std::path::{Path, PathBuf};

use cubemx_by_hand::{ARM, Project, X86_64, elf, elf_of};
use kernel::cmake_build::{Fit, Look, choose_elf_in, choose_in, doubt_in, fit_in, fit_of_calls_in, fit_of_in, look_in};

fn look(p: &Project) -> Look {
    look_in(Some(&p.store()), &p.root).expect("the project has presets")
}

fn doubt(p: &Project, elf: &Path) -> Option<String> {
    doubt_in(Some(&p.store()), &p.root, elf)
}

#[test]
fn a_choice_is_asked_for_once_and_kept() {
    let p = Project::new("choice");
    let l = look(&p);
    assert_eq!((l.presets.len(), l.chosen.clone(), l.last.clone(), l.elf.clone()), (2, None, None, None));
    assert!(l.why.unwrap().contains("Choose the one to build"));
    // The one built last is a suggestion and no choice.
    let release = p.write("build/Release/fw.elf", &elf(ARM, 2));
    let l = look(&p);
    assert_eq!((l.chosen, l.last.as_deref(), l.elf), (None, Some("Release"), None));
    choose_in(&p.store(), &p.root, "Release").unwrap();
    let l = look(&p);
    assert_eq!((l.chosen.as_deref(), l.elf, l.why), (Some("Release"), Some(release), None));
    assert_eq!(l.database, Some(p.root.join("build/Release")));
    choose_in(&p.store(), &p.root, "Debug").unwrap();
    let l = look(&p);
    assert_eq!((l.chosen.as_deref(), l.elf), (Some("Debug"), None));
    assert!(l.why.unwrap().starts_with("The preset Debug is not built"));
    // A preset that is not there any more is no choice.
    choose_in(&p.store(), &p.root, "Old").unwrap();
    assert_eq!(look(&p).chosen, None);
    // The only preset needs no question. One more that is not read brings the question back.
    p.write("CMakePresets.json", br#"{"configurePresets":[{"name":"one","binaryDir":"${sourceDir}/out"}]}"#);
    assert_eq!(look(&p).chosen.as_deref(), Some("one"));
    // It has no toolchain file, so it may be for this computer: nothing says that it was not built.
    assert!(look(&p).why.unwrap().starts_with("The preset one has no size to show"));
    p.write("CMakePresets.json", br#"{"configurePresets":[{"name":"one","binaryDir":"${sourceDir}/out"},{"name":"two","binaryDir":"$env{X}/out"}]}"#);
    assert_eq!(look(&p).chosen, None);
    // Without presets there is nothing to show, and no doubt.
    std::fs::remove_file(p.root.join("CMakePresets.json")).unwrap();
    assert_eq!(look_in(Some(&p.store()), &p.root), None);
    assert_eq!(doubt(&p, &p.root.join("build/Release/fw.elf")), None);
}

#[test]
fn two_firmware_files_are_asked_for() {
    let p = Project::new("two");
    choose_in(&p.store(), &p.root, "Debug").unwrap();
    // What is never a build of this project: tests of a fetched library, the programs with which CMake tries the compiler, an
    // object file, a file that only has the name, and the build of the other preset.
    p.write("build/Debug/_deps/lib/test.elf", &elf(ARM, 2));
    p.write("build/Debug/CMakeFiles/3.28/a.out", &elf(ARM, 2));
    p.write("build/Debug/part", &elf(ARM, 1));
    p.write("build/Debug/note.elf", b"no program");
    p.write("build/Release/fw.elf", &elf(ARM, 2));
    assert_eq!(look(&p).elf, None);
    // One for the chip and one for a PC: the one for the chip.
    let fw = p.write("build/Debug/fw.elf", &elf(ARM, 2));
    p.write("build/Debug/tool", &elf(X86_64, 2));
    let l = look(&p);
    assert_eq!((l.elf.as_ref(), l.elves.len()), (Some(&fw), 0));
    // Two for the chip: a question, and no size.
    let boot = p.write("build/Debug/boot/boot.elf", &elf(243, 2));
    let l = look(&p);
    assert_eq!((l.elf, l.elves), (None, vec!["boot/boot.elf".to_string(), "fw.elf".to_string()]));
    assert!(l.why.unwrap().contains("has built 2 programs"));
    choose_elf_in(&p.store(), &p.root, "Debug", "boot/boot.elf").unwrap();
    assert_eq!(look(&p).elf, Some(boot));
    // The choice of a program does not touch the choice of the preset, and the other way round.
    choose_in(&p.store(), &p.root, "Debug").unwrap();
    assert!(look(&p).elf.is_some());
}

#[test]
fn the_size_by_hand() {
    let p = Project::new("size");
    let fw = p.write("build/Debug/fw.elf", &elf(ARM, 2));
    let s = kernel::size::of_elf(&fw).unwrap();
    // const int table[1000] is 1000 x 4 bytes, int x is 4, char buf[2048] is 2048. RAM is 4 + 2048.
    assert!(s.section(".rodata").unwrap() >= 4000);
    assert_eq!((s.berkeley.text, s.berkeley.data, s.berkeley.bss), (4000, 4, 2048));
    assert_eq!((s.total.flash, s.total.ram), (4004, 2052));
}

#[test]
fn the_elf_of_another_preset_is_not_checked() {
    let p = Project::new("other");
    let release = p.write("build/Release/fw.elf", &elf(ARM, 2));
    p.newer(&release, 60);
    // Nothing is chosen, as on a build server: the ELF that is named is the one that is meant.
    assert_eq!(doubt(&p, &release), None);
    choose_in(&p.store(), &p.root, "Release").unwrap();
    assert_eq!(doubt(&p, &release), None);
    choose_in(&p.store(), &p.root, "Debug").unwrap();
    let why = doubt(&p, &release).unwrap();
    assert!(why.starts_with("This is a build of the preset Release, and Debug is the chosen one."), "{why}");
    // A build folder that no preset names, as of a plain `cmake -B out`, is not the chosen build.
    p.write("out/CMakeCache.txt", b"");
    let plain = p.write("out/fw.elf", &elf(ARM, 2));
    p.newer(&plain, 60);
    let other = doubt(&p, &plain).unwrap();
    assert!(other.starts_with("out is a build folder, and not the folder of Debug"), "{other}");
    // One that is kept outside every build folder and is no copy of a build there is compared by the times alone.
    let mut kept = elf(ARM, 2);
    kept.push(0);
    let copy = p.write("releases/fw.elf", &kept);
    p.newer(&copy, 60);
    assert_eq!(doubt(&p, &copy), None);
    // Choices that cannot be read: it is not known which preset is wanted.
    std::fs::write(p.store(), "{ cut").unwrap();
    let unknown = doubt(&p, &copy).unwrap();
    assert!(unknown.contains("the chosen preset cannot be determined"), "{unknown}");
    // Each line of the gate then says so, and none passes.
    let img = kernel::gate::Image::open(&release).unwrap();
    let rows = kernel::gate::check(&kernel::gate::parse("section .rodata present\nsection .debug_info present").unwrap(), &img);
    assert_eq!(rows.iter().map(|r| r.word()).collect::<Vec<_>>(), ["FAIL", "PASS"]);
    let rows = kernel::gate::in_doubt(rows, &why);
    assert_eq!(rows.iter().map(|r| r.word()).collect::<Vec<_>>(), ["Not checked"; 2]);
    assert!(rows.iter().all(|r| r.note == why && r.verdict.value.is_none() && r.verdict.found.is_empty()));
    assert_eq!(kernel::gate::report(&rows).exit_code(), 5);
}

#[test]
fn two_presets_in_one_folder_cannot_be_told_apart() {
    let p = Project::new("shared");
    p.write("CMakePresets.json", br#"{"configurePresets":[{"name":"a","binaryDir":"${sourceDir}/out"},{"name":"b","binaryDir":"${sourceDir}/out"}]}"#);
    let fw = p.write("out/fw.elf", &elf(ARM, 2));
    p.newer(&fw, 60);
    choose_in(&p.store(), &p.root, "a").unwrap();
    assert!(doubt(&p, &fw).unwrap().contains("The presets a and b build in the same folder"));
    assert_eq!(look(&p).last, None);
}

/// One file is newer each time. What a build writes, and what no build reads, never counts.
#[test]
fn what_is_newer_than_the_build_is_named() {
    let p = Project::new("newer");
    let fw = p.write("build/Debug/fw.elf", &elf(ARM, 2));
    p.newer(&fw, 60);
    choose_in(&p.store(), &p.root, "Debug").unwrap();
    assert_eq!(doubt(&p, &fw), None);
    for name in ["Core/Src/main.c", "Core/Inc/main.h", "startup.S", "STM32F401.ld", "cmake/gcc-arm-none-eabi.cmake", "Core/CMakeLists.txt", "CMakePresets.json", "CMakeLists.txt", "Core/Inc/regs.def", "Core/Inc/version.h.in", "Drivers/lib/libdsp.a", "memory.x"] {
        let at = p.root.join(name);
        if !at.exists() {
            p.write(name, b"\n");
        }
        p.newer(&at, 120);
        let why = doubt(&p, &fw).unwrap_or_else(|| panic!("{name} is newer and was not seen"));
        assert!(why.starts_with(&format!("{name} is newer than build/Debug/fw.elf, by the time of the files.")), "{why}");
        p.newer(&at, 0);
    }
    // The same second is not newer.
    p.newer(&p.root.join("Core/Src/main.c"), 60);
    assert_eq!(doubt(&p, &fw), None);
    for name in ["README.md", "build/Debug/made.c", "build/Release/made.c", "build/Debug/_deps/x/x.c", ".git/x.c", "old/x.c", "node_modules/x/x.c"] {
        let at = p.write(name, b"\n");
        p.newer(&at, 120);
    }
    p.write("old/CMakeCache.txt", b"");
    assert_eq!(doubt(&p, &fw), None);
    // `cmake .` run once among the sources leaves its cache there. The sources there still count.
    p.write("Core/CMakeCache.txt", b"");
    p.newer(&p.root.join("Core/Src/main.c"), 120);
    let why = doubt(&p, &fw).unwrap();
    assert!(why.starts_with("Core/Src/main.c is newer than"), "{why}");
}

/// A source outside the project, as a shared driver folder: the database of the build names it.
#[test]
fn a_source_outside_the_project_counts_when_the_build_lists_it() {
    let p = Project::new("outside");
    let fw = p.write("build/Debug/fw.elf", &elf(ARM, 2));
    p.newer(&fw, 60);
    let out = p.write("../drivers/hal.c", b"\n");
    p.newer(&out, 120);
    assert_eq!(doubt(&p, &fw), None, "nothing says that this build uses it");
    p.write("build/Debug/compile_commands.json", br#"[{"directory":"build/Debug","file":"../../../drivers/hal.c","command":"gcc"},{"directory":"/nowhere","file":"x.c"},{"file":"//host/share/x.c"}]"#);
    let why = doubt(&p, &fw).unwrap();
    assert!(why.contains("hal.c is newer than"), "{why}");
    // A database that cannot be read says nothing about the sources, so the build is not taken as checked.
    p.write("build/Debug/compile_commands.json", b"{ cut");
    assert!(doubt(&p, &fw).unwrap().contains("cannot be compared with every source"));
    // A build folder that the project itself is in does not hide the sources outside the project.
    p.write("CMakePresets.json", br#"{"configurePresets":[{"name":"up","binaryDir":"${sourceParentDir}"}]}"#);
    let up = p.write("../fw.elf", &elf(ARM, 2));
    p.newer(&up, 60);
    p.write("../compile_commands.json", br#"[{"directory":".","file":"../drivers/hal.c","command":"gcc"}]"#);
    let why = doubt(&p, &up).unwrap();
    assert!(why.contains("hal.c is newer than"), "{why}");
}

/// The build folder may be outside the project. It is read, and nothing is written there.
#[test]
fn a_build_folder_beside_the_project_is_read() {
    let p = Project::new("beside");
    p.write("CMakePresets.json", br#"{"configurePresets":[{"name":"dev","binaryDir":"${sourceParentDir}/fw-build/${presetName}"}]}"#);
    let fw = p.write("../fw-build/dev/fw.elf", &elf(ARM, 2));
    let real: PathBuf = kernel::place::real(&fw).unwrap();
    p.newer(&fw, 60);
    let l = look(&p);
    assert_eq!((l.chosen.as_deref(), l.elf.clone()), (Some("dev"), Some(real.clone())));
    assert_eq!(doubt(&p, &real), None);
    assert_eq!(std::fs::read_dir(real.parent().unwrap()).unwrap().count(), 1);
    assert!(!p.store().exists(), "looking writes nothing");
}

/// Three programs of one size that differ in the last byte: one for each preset, and one that is of neither.
fn kind(last: u8) -> Vec<u8> {
    let mut b = elf(ARM, 2);
    b.push(last);
    b
}

#[test]
fn a_copy_of_a_build_counts_as_that_build() {
    let p = Project::new("copy");
    let debug = p.write("build/Debug/fw.elf", &kind(1));
    let release = p.write("build/Release/fw.elf", &kind(2));
    p.newer(&debug, 60);
    p.newer(&release, 60);
    choose_in(&p.store(), &p.root, "Debug").unwrap();
    let ask = |at: &Path| fit_in(Some(&p.store()), &p.root, at);

    // The copy of the Release build is newer than every source, and it still is not Debug.
    let copy = p.write("releases/fw.elf", &kind(2));
    p.newer(&copy, 600);
    let why = ask(&copy).doubt.unwrap();
    assert!(why.starts_with("releases/fw.elf has the same bytes as build/Release/fw.elf. This is a build of the preset Release, and Debug is the chosen one."), "{why}");
    // The copy of the Debug build is Debug, and nothing about it is open.
    let good = p.write("releases/debug.elf", &kind(1));
    p.newer(&good, 600);
    assert_eq!(ask(&good), Fit::default());
    // A source changes after the build (120 s against 60 s). The copy has a new time (600 s) and is as old as the build.
    let main = p.root.join("Core/Src/main.c");
    p.newer(&main, 120);
    let why = ask(&good).doubt.unwrap();
    assert!(why.starts_with("releases/debug.elf has the same bytes as build/Debug/fw.elf. Core/Src/main.c is newer than build/Debug/fw.elf"), "{why}");
    p.newer(&main, 0);

    // One that equals nothing is judged by the times, and the answer says that its preset is not known.
    let kept = p.write("releases/v1.elf", &kind(3));
    p.newer(&kept, 600);
    let fit = ask(&kept);
    assert_eq!(fit.doubt, None);
    assert!(fit.open.unwrap().starts_with("The preset of releases/v1.elf is not known"));
    p.newer(&main, 700);
    let fit = ask(&kept);
    assert!(fit.doubt.unwrap().starts_with("Core/Src/main.c is newer than releases/v1.elf") && fit.open.is_none());
    p.newer(&main, 0);

    // Both presets give the same program: the copy is Debug as much as Release.
    p.write("build/Release/fw.elf", &kind(1));
    assert_eq!(ask(&good), Fit::default());
    // Without a choice the copy of a good build is good.
    std::fs::remove_file(p.store()).unwrap();
    assert_eq!(ask(&good), Fit::default());
}

/// The project in the current folder counts for an ELF outside it only when the ELF is a build of that project.
#[test]
fn an_elf_of_a_different_project_does_not_get_the_doubt_of_this_one() {
    let p = Project::new("apart");
    let fw = p.write("build/Debug/fw.elf", &kind(1));
    p.newer(&fw, 60);
    p.newer(&p.root.join("Core/Src/main.c"), 120);
    choose_in(&p.store(), &p.root, "Debug").unwrap();
    let here = [p.root.clone()];
    let ask = |at: &Path| fit_of_in(Some(&p.store()), at, &here);
    let other = p.write("../other/out/fw.elf", &kind(9));
    let fit = ask(&other);
    assert_eq!(fit.doubt, None);
    assert!(fit.open.unwrap().contains("is outside the project in"));
    // Inside the project no folder has to be named.
    assert!(fit_of_in(Some(&p.store()), &fw, &[]).doubt.is_some());
    // A copy of the old build outside is still the old build.
    let copy = p.write("../other/copy.elf", &kind(1));
    p.newer(&copy, 600);
    assert!(ask(&copy).doubt.unwrap().contains("Core/Src/main.c is newer than build/Debug/fw.elf"));
    // A build folder outside is one of this project when its cache names this project, and else it is not.
    let beside = p.write("../beside/fw.elf", &kind(4));
    p.newer(&beside, 600);
    p.write("../beside/CMakeCache.txt", b"CMAKE_HOME_DIRECTORY:INTERNAL=/nowhere/else\n");
    assert_eq!(ask(&beside).doubt, None);
    p.write("../beside/CMakeCache.txt", format!("CMAKE_HOME_DIRECTORY:INTERNAL={}\n", p.root.display()).as_bytes());
    assert!(ask(&beside).doubt.unwrap().contains("is a build folder, and not the folder of Debug"));
    // Without a project with presets there is nothing to say.
    std::fs::remove_file(p.root.join("CMakePresets.json")).unwrap();
    assert_eq!(ask(&other), Fit::default());
}

#[test]
fn a_listed_source_that_is_gone_is_named() {
    let p = Project::new("gone");
    let fw = p.write("build/Debug/fw.elf", &elf(ARM, 2));
    p.newer(&fw, 60);
    choose_in(&p.store(), &p.root, "Debug").unwrap();
    let build = p.root.join("build/Debug");
    let list = |dir: &Path, files: &[PathBuf]| {
        let all: Vec<serde_json::Value> = files.iter().map(|f| serde_json::json!({"directory": dir, "file": f, "command": "gcc"})).collect();
        p.write("build/Debug/compile_commands.json", serde_json::Value::from(all).to_string().as_bytes());
    };
    let extra = p.write("Core/Src/extra.c", b"\n");
    let main = p.root.join("Core/Src/main.c");
    // A source that the build itself writes, for a part that was not built, is no source that somebody took away.
    list(&build, &[main.clone(), extra.clone(), build.join("made.c")]);
    assert_eq!(doubt(&p, &fw), None);
    std::fs::remove_file(&extra).unwrap();
    let why = doubt(&p, &fw).unwrap();
    assert!(why.starts_with("Core/Src/extra.c no longer exists, and the compile_commands.json of this build lists it."), "{why}");
    // The same when its whole folder is gone, and when it is written from the build folder.
    list(&build, &[main.clone(), PathBuf::from("../../Lib/deep/x.c")]);
    assert!(doubt(&p, &fw).unwrap().starts_with("Lib/deep/x.c no longer exists"));
    // The database of a different computer says nothing about the files here.
    list(Path::new("/nowhere/build"), &[PathBuf::from("/nowhere/Core/Src/extra.c")]);
    assert_eq!(doubt(&p, &fw), None);
    // After the next build it is not listed.
    list(&build, &[main]);
    assert_eq!(doubt(&p, &fw), None);
    // The database of a build folder that no preset names counts too, when nothing is chosen.
    std::fs::remove_file(p.store()).unwrap();
    p.write("out/CMakeCache.txt", b"");
    let plain = p.write("out/fw.elf", &elf(ARM, 2));
    p.newer(&plain, 60);
    let all = serde_json::json!([{"directory": p.root.join("out"), "file": &extra, "command": "gcc"}]);
    p.write("out/compile_commands.json", all.to_string().as_bytes());
    let why = doubt(&p, &plain).unwrap();
    assert!(why.starts_with("Core/Src/extra.c no longer exists"), "{why}");
}

/// The compiler writes a `.ci` file only when it compiles that source, so the program beside them is what is compared.
#[test]
fn a_call_graph_is_as_old_as_the_program_beside_it() {
    let p = Project::new("calls");
    let (debug, release) = (p.write("build/Debug/CMakeFiles/fw.dir/main.c.ci", b"graph: {\n}\n"), p.write("build/Release/CMakeFiles/fw.dir/main.c.ci", b"graph: {\n}\n"));
    choose_in(&p.store(), &p.root, "Debug").unwrap();
    let ask = |ci: &str, files: &[&PathBuf]| fit_of_calls_in(Some(&p.store()), &p.root.join(ci), &files.iter().map(|f| f.to_path_buf()).collect::<Vec<_>>(), &[]);
    // No program: the build did not end.
    assert!(ask("build/Debug", &[&debug]).doubt.unwrap().starts_with("There is no ELF of a finished build in build/Debug"));
    let fw = p.write("build/Debug/fw.elf", &elf(ARM, 2));
    p.newer(&fw, 60);
    // The source is newer than the .ci file (30 s against 0 s) and older than the program (60 s).
    p.newer(&p.root.join("Core/Src/main.c"), 30);
    assert_eq!(ask("build/Debug", &[&debug]), Fit::default());
    assert_eq!(ask(".", &[&debug]), Fit::default());
    // An AVR (machine 83) has a finished build as well.
    p.write("build/Debug/fw.elf", &elf(83, 2));
    p.newer(&fw, 60);
    assert_eq!(ask("build/Debug", &[&debug]), Fit::default());
    p.newer(&p.root.join("Core/Src/main.c"), 120);
    assert!(ask("build/Debug", &[&debug]).doubt.unwrap().starts_with("Core/Src/main.c is newer than build/Debug/fw.elf"));
    p.newer(&p.root.join("Core/Src/main.c"), 0);
    // The other preset, and both at once.
    assert!(ask("build/Release", &[&release]).doubt.unwrap().starts_with("This is a build of the preset Release, and Debug is the chosen one."));
    assert!(ask(".", &[&debug, &release]).doubt.unwrap().contains("more than one preset, from build/Debug and from build/Release"));
    // Kept outside every build folder: by the times, and the answer says that the preset is not known.
    let kept = p.write("kept/main.ci", b"graph: {\n}\n");
    p.newer(&kept, 60);
    let fit = ask("kept", &[&kept]);
    assert!(fit.doubt.is_none() && fit.open.unwrap().starts_with("The preset of this call graph is not known"));
    // A build folder that no preset names, when nothing is chosen: its program counts, and not the newest .ci file.
    std::fs::remove_file(p.store()).unwrap();
    p.write("out/CMakeCache.txt", b"");
    let plain = p.write("out/CMakeFiles/fw.dir/main.c.ci", b"graph: {\n}\n");
    p.newer(&plain, 200);
    assert!(ask("out", &[&plain]).doubt.unwrap().starts_with("There is no ELF of a finished build in out"));
    let built = p.write("out/fw.elf", &elf(ARM, 2));
    p.newer(&built, 60);
    // main.c at 120 s is older than the .ci file (200 s) and newer than the program (60 s).
    p.newer(&p.root.join("Core/Src/main.c"), 120);
    assert!(ask("out", &[&plain]).doubt.unwrap().starts_with("Core/Src/main.c is newer than out/fw.elf"));
    p.newer(&p.root.join("Core/Src/main.c"), 0);
    let fit = ask("out", &[&plain]);
    assert!(fit.doubt.is_none() && fit.open.unwrap().starts_with("The preset of this call graph is not known"));
}

/// A call graph as the compiler begins it: with the source that it was made of.
fn graph(source: &Path) -> Vec<u8> {
    format!("graph: {{ title: \"{}\"\n}}\n", source.display()).into_bytes()
}

/// Seconds after the start: main.c 30, its call graph 40, its object file 41, the program 60.
#[test]
fn a_call_graph_of_an_earlier_build_is_named() {
    let p = Project::new("left");
    let main = p.root.join("Core/Src/main.c");
    let other = p.write("Core/Src/other.c", b"\n");
    let at = "build/Debug/CMakeFiles/fw.dir/Core/Src";
    let (ci, object) = (p.write(&format!("{at}/main.c.ci"), &graph(&main)), p.write(&format!("{at}/main.c.obj"), b"o"));
    let (ci_2, object_2) = (p.write(&format!("{at}/other.c.ci"), &graph(&other)), p.write(&format!("{at}/other.c.obj"), b"o"));
    let fw = p.write("build/Debug/fw.elf", &elf(ARM, 2));
    let set = |all: &[(&PathBuf, u64)]| all.iter().for_each(|(f, s)| p.newer(f, *s));
    set(&[(&main, 30), (&other, 30), (&ci, 40), (&ci_2, 40), (&object, 41), (&object_2, 41), (&fw, 60)]);
    choose_in(&p.store(), &p.root, "Debug").unwrap();
    let ask = |files: &[&PathBuf]| fit_of_calls_in(Some(&p.store()), &p.root.join("build/Debug"), &files.iter().map(|f| f.to_path_buf()).collect::<Vec<_>>(), &[]);
    let both = || ask(&[&ci, &ci_2]);
    assert_eq!(both(), Fit::default());

    // An ordinary build compiles only what changed: other.c at 70 s. The files of main.c stay as they are, and are good.
    set(&[(&other, 70), (&ci_2, 80), (&object_2, 81), (&fw, 90)]);
    assert_eq!(both(), Fit::default());
    // Linked again much later, as after a change of the linker script.
    set(&[(&fw, 600)]);
    assert_eq!(both(), Fit::default());

    // The flag was taken out and main.c changed at 100 s: its object file is new (101 s), and its call graph is still of 40 s.
    set(&[(&main, 100), (&object, 101)]);
    let why = both().doubt.unwrap();
    assert!(why.starts_with("The file build/Debug/CMakeFiles/fw.dir/Core/Src/main.c.ci is older than its source Core/Src/main.c"), "{why}");
    // The same within the time that is allowed for the assembler: main.c at 41 s, the object file at 42 s.
    set(&[(&main, 41), (&object, 42)]);
    assert!(both().doubt.is_some());
    // Only a header changed, so main.c is old. By hand: 40 s + 10 s = 50 s is allowed, and 51 s is a later run.
    set(&[(&main, 30), (&object, 50)]);
    assert_eq!(both(), Fit::default());
    set(&[(&object, 51)]);
    let why = both().doubt.unwrap();
    assert!(why.starts_with("The file build/Debug/CMakeFiles/fw.dir/Core/Src/main.c.ci is older than the object file beside it"), "{why}");

    // Two programs, and only the chosen one was built (650 s) after main.c of the first one changed (610 s).
    let boot = p.write("build/Debug/boot.elf", &elf(ARM, 2));
    choose_elf_in(&p.store(), &p.root, "Debug", "boot.elf").unwrap();
    set(&[(&object, 41), (&boot, 650)]);
    assert_eq!(both(), Fit::default());
    set(&[(&main, 610)]);
    assert!(both().doubt.unwrap().contains("main.c.ci is older than its source Core/Src/main.c"));

    // CMake leaves the files of a target that was removed or has a new name. The one that is there has compiled main.c too.
    let now = p.write("build/Debug/CMakeFiles/app.dir/Core/Src/main.c.ci", &graph(&main));
    set(&[(&now, 620)]);
    let all = || ask(&[&ci, &ci_2, &now]);
    let targets = |names: &[&str]| p.write("build/Debug/CMakeFiles/TargetDirectories.txt", names.iter().map(|n| format!("{}\n", p.root.join("build/Debug/CMakeFiles").join(n).display())).collect::<String>().as_bytes());
    targets(&["app.dir", "fw.dir"]);
    assert!(all().doubt.is_some(), "fw is still a target, and was not built");
    targets(&["app.dir"]);
    assert_eq!(all(), Fit::default());
    // When the new target writes no call graph, the old one is all there is, and it is old.
    assert!(both().doubt.is_some());
}

/// The same in a project without presets, as with make. Only the object file counts there: sources that were checked out after
/// a build was unpacked are newer than all of it.
#[test]
fn a_call_graph_that_is_older_than_its_object_file_is_named_in_every_project() {
    let p = Project::new("left-make");
    std::fs::remove_file(p.root.join("CMakePresets.json")).unwrap();
    let main = p.root.join("Core/Src/main.c");
    let (ci, object) = (p.write("obj/main.ci", &graph(&main)), p.write("obj/main.o", b"o"));
    let ask = || fit_of_calls_in(Some(&p.store()), &p.root.join("obj"), std::slice::from_ref(&ci), &[p.root.clone()]);
    p.newer(&ci, 40);
    p.newer(&object, 41);
    assert_eq!(ask(), Fit::default());
    p.newer(&main, 100);
    assert_eq!(ask(), Fit::default(), "nothing was compiled since");
    p.newer(&object, 101);
    assert!(ask().doubt.unwrap().starts_with("The file main.ci is older than its source"));
    // By hand: 40 s + 10 s = 50 s is allowed.
    p.newer(&main, 0);
    p.newer(&object, 51);
    assert!(ask().doubt.unwrap().starts_with("The file main.ci is older than the object file beside it"));
    std::fs::remove_file(&object).unwrap();
    assert_eq!(ask(), Fit::default(), "without an object file there is nothing to compare with");
}

/// Without presets there is no program to hold the sources against. main.c and other.c at 0 s, their call graphs at 40 s and
/// their object files at 41 s.
#[test]
fn a_source_changed_since_its_call_graph_is_named_without_presets() {
    let p = Project::new("left-edit");
    std::fs::remove_file(p.root.join("CMakePresets.json")).unwrap();
    let main = p.root.join("Core/Src/main.c");
    let other = p.write("Core/Src/other.c", b"\n");
    let (ci, object) = (p.write("obj/main.ci", &graph(&main)), p.write("obj/main.o", b"o"));
    let (ci_2, object_2) = (p.write("obj/other.ci", &graph(&other)), p.write("obj/other.o", b"o"));
    for (f, s) in [(&ci, 40), (&object, 41), (&ci_2, 40), (&object_2, 41)] {
        p.newer(f, s);
    }
    let ask = || fit_of_calls_in(Some(&p.store()), &p.root.join("obj"), &[ci.clone(), ci_2.clone()], &[p.root.clone()]);
    assert_eq!(ask(), Fit::default());
    // main.c was changed and nothing was built. other.c is as it was.
    p.newer(&main, 100);
    assert!(ask().doubt.unwrap().starts_with("The file main.ci is older than its source"));
    // Every source is newer, as after a build was unpacked and the sources were checked out.
    p.newer(&other, 100);
    assert_eq!(ask(), Fit::default());
}

/// The Makefile of STM32CubeMX compiles `Core/Src/main.c` in the folder of the project, and STM32CubeIDE compiles
/// `../Core/Src/main.c` in `Debug`. The compiler writes only that name. Seconds: the sources 0, the call graphs 40, the object
/// files 41, the program 60.
#[test]
fn a_source_with_a_relative_name_is_found_without_presets() {
    for (name, made, folder, up) in [("left-cubemx", "build", "build", ""), ("left-cubeide", "Debug/Core/Src", "Debug", "../")] {
        let p = Project::new(name);
        std::fs::remove_file(p.root.join("CMakePresets.json")).unwrap();
        let (main, other) = (p.root.join("Core/Src/main.c"), p.write("Core/Src/other.c", b"\n"));
        let call = |unit: &str| p.write(&format!("{made}/{unit}.ci"), &graph(Path::new(&format!("{up}Core/Src/{unit}.c"))));
        let files = [call("main"), call("other")];
        let object = |unit: &str| p.write(&format!("{made}/{unit}.o"), b"o");
        let objects = [object("main"), object("other")];
        let fw = p.write(&format!("{folder}/fw.elf"), &elf(ARM, 2));
        let set = |all: &[(&PathBuf, u64)]| all.iter().for_each(|(f, s)| p.newer(f, *s));
        set(&[(&files[0], 40), (&files[1], 40), (&objects[0], 41), (&objects[1], 41), (&fw, 60)]);
        // From the build folder, from the folder of the project, and with a budget in a different folder.
        let ask = |ci: &str, places: &[PathBuf]| fit_of_calls_in(Some(&p.store()), &p.root.join(ci), &files, places);
        let all = || [ask(folder, std::slice::from_ref(&p.root)), ask("", std::slice::from_ref(&p.root)), ask(folder, &[])];
        assert_eq!(all(), [Fit::default(), Fit::default(), Fit::default()], "{name}: a build that is newer than the sources");

        // main.c was changed at 100 s, and nothing was built.
        set(&[(&main, 100)]);
        for fit in all() {
            let why = fit.doubt.unwrap().replace('\\', "/");
            assert!(why.contains("main.ci is older than its source ") && why.contains("Core/Src/main.c, so this part of the call graph is of an earlier build."), "{name}: {why}");
        }
        // make compiles only main.c and links. The files of other.c stay as they are, and are good.
        set(&[(&files[0], 110), (&objects[0], 111), (&fw, 120)]);
        assert_eq!(all(), [Fit::default(), Fit::default(), Fit::default()], "{name}: built again");

        // Every source is newer: changed, or checked out after the build was unpacked. The times do not say which.
        set(&[(&main, 200), (&other, 200)]);
        for fit in all() {
            let why = fit.doubt.unwrap();
            assert!(why.contains("main.ci is older than its source ") && why.contains("it cannot be determined whether the call graph is of the sources that are there now. Build every program again"), "{name}: {why}");
        }
        // Checked out, and then built.
        set(&[(&files[0], 210), (&files[1], 210), (&objects[0], 211), (&objects[1], 211), (&fw, 220)]);
        assert_eq!(all(), [Fit::default(), Fit::default(), Fit::default()], "{name}: built after the checkout");
    }
}

/// One source, and no presets. main.c at 0 s, its call graph at 40 s, the program at 60 s.
#[test]
fn the_only_source_that_changed_is_named_when_there_is_a_program() {
    // The program is beside the object files, in a folder of its own, and in a folder that begins with a dot. The last one
    // names the folder of the .ci file itself, which is below that folder and does not have the program.
    let pio = (".pio/build/demo/src/main.c.ci", ".pio/build/demo/firmware.elf");
    for (name, made, program, folder) in [("one-cmake", "build/CMakeFiles/fw.dir/Core/Src/main.c.ci", "build/fw.elf", ""), ("one-make", "obj/main.ci", "bin/fw.elf", "obj"), ("one-pio", pio.0, pio.1, ""), ("one-pio-src", pio.0, pio.1, ".pio/build/demo/src")] {
        let p = Project::new(name);
        std::fs::remove_file(p.root.join("CMakePresets.json")).unwrap();
        let main = p.root.join("Core/Src/main.c");
        let ci = p.write(made, &graph(&main));
        let fw = p.write(program, &elf(ARM, 2));
        p.newer(&ci, 40);
        p.newer(&fw, 60);
        let ask = || fit_of_calls_in(Some(&p.store()), &p.root.join(folder), std::slice::from_ref(&ci), std::slice::from_ref(&p.root));
        assert_eq!(ask(), Fit::default(), "{name}");
        p.newer(&main, 100);
        let why = ask().doubt.unwrap();
        assert!(why.contains("is older than its source") && why.contains("Build every program again"), "{name}: {why}");
        // Without a program these are call graphs that somebody kept.
        std::fs::remove_file(&fw).unwrap();
        assert_eq!(ask(), Fit::default(), "{name}");
    }
}

/// With `-ffile-prefix-map=${CMAKE_SOURCE_DIR}=.` the debug information has `./build/Debug` for the build folder and
/// `./Core/Src/extra.c` for a source. With `${CMAKE_SOURCE_DIR}/=` the `./` is not there.
#[test]
fn a_shortened_compile_folder_is_found() {
    let p = Project::new("prefix-map");
    choose_in(&p.store(), &p.root, "Debug").unwrap();
    let fw = p.root.join("build/Debug/fw.elf");
    let made = |folder: &str, source: &str| {
        p.write("build/Debug/fw.elf", &elf_of(Path::new(folder), Path::new(source)));
        p.newer(&fw, 60);
    };
    // CMake was run after the build. main.c is there, and extra.c is not.
    let ninja = p.write("build/Debug/build.ninja", b"\n");
    p.newer(&ninja, 120);
    p.write("build/Debug/gen/version.c", b"\n");
    for (folder, there, gone) in [("./build/Debug", "./Core/Src/main.c", "./Core/Src/extra.c"), ("build/Debug", "Core/Src/main.c", "Core/Src/extra.c"), ("./build/Debug", "../../Core/Src/main.c", "../../Core/Src/extra.c")] {
        made(folder, there);
        assert_eq!(doubt(&p, &fw), None, "{folder} {there}");
        made(folder, gone);
        let why = doubt(&p, &fw).unwrap();
        assert!(why.starts_with("Core/Src/extra.c no longer exists, and the debug information of build/Debug/fw.elf names it."), "{folder} {gone}: {why}");
        // Built after the configure step.
        p.newer(&fw, 180);
        assert_eq!(doubt(&p, &fw), None, "{folder} {gone}");
    }
    // A source that the build wrote into its own folder.
    made("build/Debug", "gen/version.c");
    assert_eq!(doubt(&p, &fw), None);
    // The folder of a different build: a library that came as it is.
    made("./build/Other", "./Core/Src/extra.c");
    assert_eq!(doubt(&p, &fw), None);
}

/// With `file(GLOB)` a configure step leaves a deleted source out of the build files. The program was linked before.
#[test]
fn a_source_that_only_the_program_still_names_is_seen_after_a_configure_step() {
    let p = Project::new("glob");
    let build = p.root.join("build/Debug");
    let (main, extra) = (p.root.join("Core/Src/main.c"), p.write("Core/Src/extra.c", b"\n"));
    let fw = p.write("build/Debug/fw.elf", &elf_of(&build, &extra));
    p.newer(&fw, 60);
    choose_in(&p.store(), &p.root, "Debug").unwrap();
    // The build files, written by a configure step at `seconds`.
    let configure = |files: &[&PathBuf], seconds: u64| {
        let all: Vec<serde_json::Value> = files.iter().map(|f| serde_json::json!({"directory": &build, "file": f, "command": "gcc"})).collect();
        let list = p.write("build/Debug/compile_commands.json", serde_json::Value::from(all).to_string().as_bytes());
        let ninja = p.write("build/Debug/build.ninja", b"\n");
        p.newer(&list, seconds);
        p.newer(&ninja, seconds);
    };
    configure(&[&main, &extra], 0);
    assert_eq!(doubt(&p, &fw), None);
    // A configure step without any change.
    configure(&[&main, &extra], 120);
    assert_eq!(doubt(&p, &fw), None);
    // extra.c is deleted, and CMake lists only main.c.
    std::fs::remove_file(&extra).unwrap();
    configure(&[&main], 120);
    let why = doubt(&p, &fw).unwrap();
    assert!(why.starts_with("Core/Src/extra.c no longer exists, and the debug information of build/Debug/fw.elf names it."), "{why}");
    // A library that was compiled in a different folder came as it is. Its sources need not be here.
    p.write("build/Debug/fw.elf", &elf_of(Path::new("/nowhere/build"), &extra));
    p.newer(&fw, 60);
    assert_eq!(doubt(&p, &fw), None);
    // After the next build, and after one more configure step.
    p.write("build/Debug/fw.elf", &elf_of(&build, &main));
    p.newer(&fw, 180);
    assert_eq!(doubt(&p, &fw), None);
    configure(&[&main], 240);
    assert_eq!(doubt(&p, &fw), None);
}

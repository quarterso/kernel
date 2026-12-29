//! The release gate on the build of a CMake project with presets, through the program: the exit code is 5 when the ELF may not
//! be the build that is wanted. The project and the ELF are made by hand (apps/kernel/tests/cubemx_by_hand).

#[path = "../../kernel/tests/cubemx_by_hand/mod.rs"]
mod cubemx_by_hand;

use std::process::Command;

use cubemx_by_hand::{ARM, Project, elf};

fn gate(p: &Project, args: &[&str]) -> (i32, String) {
    cli(p, "gate", args)
}

/// A command, run in the folder of the project. Its settings are those of the test.
fn cli(p: &Project, command: &str, args: &[&str]) -> (i32, String) {
    let home = p.top.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).current_dir(&p.root).env("XDG_CONFIG_HOME", &home).env("HOME", &home).env("APPDATA", &home).arg(command).args(args).output().unwrap();
    (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
}

#[test]
fn an_old_elf_is_not_checked() {
    let p = Project::new("cli-old");
    let fw = p.write("build/Debug/fw.elf", &elf(ARM, 2));
    p.newer(&fw, 60);
    let (code, out) = gate(&p, &["build/Debug/fw.elf"]);
    assert_eq!(code, 0, "{out}");
    // The source is one minute newer than the ELF.
    p.newer(&p.root.join("Core/Src/main.c"), 120);
    let (code, out) = gate(&p, &["build/Debug/fw.elf"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("Not checked") && out.contains("Core/Src/main.c is newer than build/Debug/fw.elf") && !out.contains("PASS"), "{out}");
    // A rule that fails says nothing about the sources of now either.
    std::fs::write(p.root.join("release-gate.txt"), "section .rodata absent\n").unwrap();
    assert_eq!(gate(&p, &["build/Debug/fw.elf"]).0, 5);
    // The same without presets: the gate is as it always was.
    std::fs::remove_file(p.root.join("CMakePresets.json")).unwrap();
    assert_eq!(gate(&p, &["build/Debug/fw.elf"]).0, 3);
}

#[test]
fn the_elf_of_another_preset_is_not_checked() {
    let p = Project::new("cli-other");
    let fw = p.write("build/Release/fw.elf", &elf(ARM, 2));
    p.newer(&fw, 60);
    assert_eq!(gate(&p, &["build/Release/fw.elf"]).0, 0, "nothing is chosen, so the ELF that is named counts");
    kernel::cmake_build::choose_in(&p.store(), &p.root, "Debug").unwrap();
    let (code, out) = gate(&p, &["build/Release/fw.elf", "--json"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("This is a build of the preset Release, and Debug is the chosen one."), "{out}");
    kernel::cmake_build::choose_in(&p.store(), &p.root, "Release").unwrap();
    assert_eq!(gate(&p, &["build/Release/fw.elf"]).0, 0);
}

/// By hand: .rodata has 1000 x 4 = 4,000 B and .data 4 B, so the flash holds 4,004 B.
#[test]
fn the_size_of_an_old_elf_or_another_preset_is_not_checked() {
    let p = Project::new("cli-size");
    p.write("size-budget.txt", b"FLASH used <= 4004 B\n");
    let fw = p.write("build/Debug/fw.elf", &elf(ARM, 2));
    p.newer(&fw, 60);
    let ask = |args: &[&str]| cli(&p, "size", args);
    let (code, out) = ask(&["build/Debug/fw.elf"]);
    assert!(code == 0 && out.contains("PASS"), "{out}");
    p.newer(&p.root.join("Core/Src/main.c"), 120);
    let (code, out) = ask(&["build/Debug/fw.elf"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("Core/Src/main.c is newer than build/Debug/fw.elf") && !out.contains("PASS"), "{out}");
    // A limit that the old build breaks says nothing about the sources of now either.
    p.write("size-budget.txt", b"FLASH used <= 4003 B\n");
    assert_eq!(ask(&["build/Debug/fw.elf"]).0, 5);
    p.newer(&p.root.join("Core/Src/main.c"), 0);
    assert_eq!(ask(&["build/Debug/fw.elf"]).0, 3);
    kernel::cmake_build::choose_in(&p.store(), &p.root, "Release").unwrap();
    let (code, out) = ask(&["build/Debug/fw.elf", "--json"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("This is a build of the preset Debug, and Release is the chosen one."), "{out}");
}

/// The size lines of a file of limits are held as `size` holds its budget. By hand: the flash holds 4,000 + 4 = 4,004 B.
#[test]
fn the_size_limits_of_an_old_elf_are_not_checked() {
    let p = Project::new("cli-limits");
    p.write("limits.txt", b"FLASH used <= 4004 B\n");
    let fw = p.write("build/Debug/fw.elf", &elf(ARM, 2));
    p.newer(&fw, 60);
    let ask = || cli(&p, "limits", &["limits.txt", "--elf", "build/Debug/fw.elf"]);
    let (code, out) = ask();
    assert!(code == 0 && out.contains("PASS"), "{out}");
    p.newer(&p.root.join("Core/Src/main.c"), 120);
    let (code, out) = ask();
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("Core/Src/main.c is newer than build/Debug/fw.elf") && !out.contains("PASS"), "{out}");
}

/// By hand: `task` has 40 B and calls `leaf` with 16 B, so the chain has 56 B.
#[test]
fn the_stack_of_an_old_build_or_another_preset_is_not_checked() {
    let p = Project::new("cli-stack");
    p.write("stack-budget.txt", b"task uart entry task limit 56 B\n");
    let graph = b"graph: { title: \"main.c\"\nnode: { title: \"task\" label: \"task\\nmain.c:1:1\\n40 bytes (static)\" }\nnode: { title: \"leaf\" label: \"leaf\\nmain.c:2:1\\n16 bytes (static)\" }\nedge: { sourcename: \"task\" targetname: \"leaf\" label: \"main.c:1:9\" }\n}\n";
    p.write("build/Debug/CMakeFiles/fw.dir/main.c.ci", graph);
    let fw = p.write("build/Debug/fw.elf", &elf(ARM, 2));
    p.newer(&fw, 60);
    let ask = |args: &[&str]| cli(&p, "stack", args);
    let (code, out) = ask(&["--ci", "build/Debug"]);
    assert!(code == 0 && out.contains("PASS") && out.contains("56 B of 56 B"), "{out}");
    assert_eq!(ask(&[]).0, 0, "the folder of the project has one build in it");
    p.newer(&p.root.join("Core/Src/main.c"), 120);
    let (code, out) = ask(&["--ci", "build/Debug"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("Core/Src/main.c is newer than build/Debug/fw.elf") && !out.contains("PASS"), "{out}");
    p.newer(&p.root.join("Core/Src/main.c"), 0);
    kernel::cmake_build::choose_in(&p.store(), &p.root, "Release").unwrap();
    let (code, out) = ask(&["--ci", "build/Debug", "--json"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("This is a build of the preset Debug, and Release is the chosen one."), "{out}");
}

#[test]
fn a_kept_release_that_equals_no_build_says_that_its_preset_is_not_known() {
    let p = Project::new("cli-kept");
    let fw = p.write("build/Release/fw.elf", &elf(ARM, 2));
    p.newer(&fw, 60);
    kernel::cmake_build::choose_in(&p.store(), &p.root, "Debug").unwrap();
    let copy = p.write("releases/fw.elf", &elf(ARM, 2));
    p.newer(&copy, 600);
    let (code, out) = gate(&p, &["releases/fw.elf"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("has the same bytes as build/Release/fw.elf"), "{out}");
    // One byte more: it is of no build that is here.
    let mut bytes = elf(ARM, 2);
    bytes.push(0);
    p.write("releases/fw.elf", &bytes);
    p.newer(&copy, 600);
    let (code, out) = gate(&p, &["releases/fw.elf"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("The preset of releases/fw.elf is not known"), "{out}");
}

/// By hand as above: 40 + 16 = 56 B. The flag for the call graph was taken out, and main.c was compiled again without it.
#[test]
fn a_call_graph_of_an_earlier_build_is_not_checked() {
    let p = Project::new("cli-left");
    p.write("stack-budget.txt", b"task uart entry task limit 56 B\n");
    let graph = format!("graph: {{ title: \"{}\"\nnode: {{ title: \"task\" label: \"task\\nmain.c:1:1\\n40 bytes (static)\" }}\nnode: {{ title: \"leaf\" label: \"leaf\\nmain.c:2:1\\n16 bytes (static)\" }}\nedge: {{ sourcename: \"task\" targetname: \"leaf\" label: \"main.c:1:9\" }}\n}}\n", p.root.join("Core/Src/main.c").display());
    p.write("build/Debug/CMakeFiles/fw.dir/Core/Src/main.c.ci", graph.as_bytes());
    let object = p.write("build/Debug/CMakeFiles/fw.dir/Core/Src/main.c.obj", b"o");
    let fw = p.write("build/Debug/fw.elf", &elf(ARM, 2));
    p.newer(&fw, 60);
    let ask = || cli(&p, "stack", &["--ci", "build/Debug"]);
    let (code, out) = ask();
    assert!(code == 0 && out.contains("56 B of 56 B"), "{out}");
    p.newer(&p.root.join("Core/Src/main.c"), 30);
    p.newer(&object, 31);
    let (code, out) = ask();
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("main.c.ci is older than its source Core/Src/main.c") && !out.contains("PASS"), "{out}");
}

/// By hand as above: 40 + 16 = 56 B. The Makefile of STM32CubeMX gives the compiler the name Core/Src/main.c, in a project
/// without presets that has this one source. Then main.c is changed, and nothing is built.
#[test]
fn a_changed_source_with_a_relative_name_is_not_checked() {
    let p = Project::new("cli-relative");
    std::fs::remove_file(p.root.join("CMakePresets.json")).unwrap();
    p.write("stack-budget.txt", b"task uart entry task limit 56 B\n");
    p.write("build/main.ci", b"graph: { title: \"Core/Src/main.c\"\nnode: { title: \"task\" label: \"task\\nCore/Src/main.c:1:1\\n40 bytes (static)\" }\nnode: { title: \"leaf\" label: \"leaf\\nCore/Src/main.c:2:1\\n16 bytes (static)\" }\nedge: { sourcename: \"task\" targetname: \"leaf\" label: \"Core/Src/main.c:1:9\" }\n}\n");
    p.write("build/main.o", b"o");
    p.write("build/fw.elf", &elf(ARM, 2));
    for args in [&["--ci", "build"][..], &[]] {
        p.newer(&p.root.join("Core/Src/main.c"), 0);
        let (code, out) = cli(&p, "stack", args);
        assert!(code == 0 && out.contains("56 B of 56 B"), "{args:?}: {out}");
        p.newer(&p.root.join("Core/Src/main.c"), 120);
        let (code, out) = cli(&p, "stack", args);
        assert_eq!(code, 5, "{args:?}: {out}");
        assert!(out.contains("main.ci is older than its source") && !out.contains("PASS"), "{args:?}: {out}");
    }
}

#[test]
fn an_elf_outside_the_project_that_equals_no_build_says_that_it_was_not_compared() {
    let p = Project::new("cli-outside");
    p.write("../out.elf", &elf(ARM, 2));
    for args in [&["../out.elf"][..], &["../out.elf", "--json"]] {
        let (code, out) = gate(&p, args);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("is not one of the builds there. It was not compared with the presets and the sources of that project, so it can be an older build."), "{out}");
    }
}

/// The commands that ask about code need the flags of the chosen build. This is said before clangd or a compiler is started.
#[test]
fn the_database_of_a_different_build_is_not_used_in_silence() {
    let p = Project::new("cli-database");
    p.write("build/compile_commands.json", br#"[{"directory":".","file":"Core/Src/main.c","command":"gcc -c Core/Src/main.c"}]"#);
    kernel::cmake_build::choose_in(&p.store(), &p.root, "Debug").unwrap();
    let (code, out) = cli(&p, "include-check", &["Core/Src/main.c"]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("the preset Debug has no compile_commands.json yet") && out.contains("build/compile_commands.json may be of a different build, so it is not used"), "{out}");
    // With its own database the question goes on, to the file that this one does not list.
    p.write("build/Debug/compile_commands.json", b"[]");
    let (code, out) = cli(&p, "include-check", &["Core/Src/main.c"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("Core/Src/main.c is not in compile_commands.json"), "{out}");
}

//! Row 16: a CMake, a Zephyr and an ESP-IDF project are opened and built. `west`, `idf.py` and `cmake` are stand-ins, since the
//! test room has none of them: each checks its words, keeps the files that the real one keeps, and really builds the source
//! with arm-none-eabi-gcc. The stand-in of `idf.py` makes an ELF for Arm too: no Xtensa compiler is here.
#![cfg(target_os = "linux")]

#[path = "jobs_c/common.rs"]
mod common;
use common::Project;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

const GCC: &str = "arm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -nostdlib -Wl,-e,main main.c";
const MAIN: &str = "int main(void) { for (;;) {} }\n";

fn tool(p: &Project, name: &str, body: &str) {
    let at = p.base.join("bin").join(name);
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(&at, format!("#!/bin/sh\nset -e\necho \"$@\" >> \"$0.said\"\n{body}\n")).unwrap();
    std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn said(p: &Project, name: &str) -> String {
    std::fs::read_to_string(p.base.join("bin").join(format!("{name}.said"))).unwrap_or_default()
}

fn build(p: &Project, args: &[&str]) -> (i32, String) {
    let path = format!("{}:{}", p.base.join("bin").display(), std::env::var("PATH").unwrap());
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("build").args(args).current_dir(&p.root).env("XDG_CONFIG_HOME", p.base.join("config")).env("PATH", path).output().unwrap();
    let out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    println!("$ build {args:?}\n{out}");
    (o.status.code().unwrap(), out)
}

#[test]
fn row_16_a_cmake_a_west_and_an_esp_idf_project_are_opened_and_built() {
    if common::no_arm_gcc() {
        return;
    }
    // Zephyr. West is given the board, and keeps it in the build folder.
    let z = Project::new("build-west", &[("CMakeLists.txt", "find_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})\nproject(app)\n"), ("prj.conf", "CONFIG_GPIO=y\n"), ("main.c", MAIN), ("boards/nrf52840dk_nrf52840.overlay", "")]);
    tool(&z, "west", &format!("test \"$1 $2 $3 $4 $5 $6\" = \"build --pristine auto --build-dir build --board\"\nmkdir -p build/zephyr\necho \"BOARD:STRING=$7\" > build/CMakeCache.txt\n{GCC} -o build/zephyr/zephyr.elf"));
    let (code, out) = build(&z, &["--yes"]);
    assert!(code == 5 && out.contains("o board is chosen yet") && out.contains("nrf52840dk_nrf52840"), "{out}");
    let (code, out) = build(&z, &["--board", "nrf52840dk/nrf52840"]);
    assert!(code == 5 && out.contains("Line: west build --pristine auto --build-dir build --board nrf52840dk/nrf52840 .") && out.contains("othing was run"), "{out}");
    let (code, out) = build(&z, &["--board", "nrf52840dk/nrf52840", "--yes"]);
    assert!(code == 2 && out.contains("trust"), "{out}");
    assert_eq!(said(&z, "west"), "", "nothing runs in a folder that is not trusted");
    z.trust();
    let (code, out) = build(&z, &["--board", "nrf52840dk/nrf52840", "--yes"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Project: Zephyr, built with west") && out.contains("build/zephyr/zephyr.elf, for Arm") && out.contains("ade by this build"), "{out}");
    // The next time the board is known.
    let (code, out) = build(&z, &["--yes"]);
    assert!(code == 0 && out.contains("Built for: board nrf52840dk/nrf52840"), "{out}");
    // An error in the source is shown, and the ELF from before is not taken for a new one.
    z.put("main.c", "int main(void) { return x; }\n");
    let (code, out) = build(&z, &["--yes"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("FAIL        The build") && out.contains("main.c:1:25: error:") && !out.contains("PASS"), "{out}");
    assert_eq!(build(&z, &["--board", "x;id", "--yes"]).0, 2);

    // ESP-IDF. Another chip is set first; the name of the ELF comes from what idf.py writes down.
    let e = Project::new("build-idf", &[("CMakeLists.txt", "cmake_minimum_required(VERSION 3.16)\ninclude($ENV{IDF_PATH}/tools/cmake/project.cmake)\nproject(blink)\n"), ("sdkconfig", "CONFIG_IDF_TARGET=\"esp32\"\n"), ("main.c", MAIN)]);
    e.trust();
    tool(&e, "idf.py", &format!("mkdir -p build/bootloader\nif test \"$1\" = set-target; then echo \"CONFIG_IDF_TARGET=\\\"$2\\\"\" > sdkconfig; exit 0; fi\ntest \"$*\" = build\necho '{{\"app_elf\": \"blink.elf\"}}' > build/project_description.json\n{GCC} -o build/blink.elf\ncp build/blink.elf build/bootloader/bootloader.elf"));
    let (code, out) = build(&e, &["--board", "esp32s3", "--yes"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(said(&e, "idf.py"), "set-target esp32s3\nbuild\n");
    assert!(out.contains("Built for: chip esp32s3") && out.contains("build/blink.elf") && !out.contains("bootloader.elf"), "{out}");
    let (code, out) = build(&e, &["--yes"]);
    assert!(code == 0 && out.contains("Built for: chip esp32s3"), "{out}");
    assert_eq!(said(&e, "idf.py"), "set-target esp32s3\nbuild\nbuild\n", "the chip is not set again, which would throw the build away");

    // Plain CMake, for the chip that its toolchain file sets up.
    let c = Project::new("build-cmake", &[("CMakeLists.txt", "# not find_package(Zephyr)\nproject(fw C)\nadd_executable(fw.elf main.c)\n"), ("cmake/arm.cmake", "set(CMAKE_SYSTEM_NAME Generic)\n"), ("cmake/warnings.cmake", "# CMAKE_SYSTEM_NAME is set elsewhere\n"), ("main.c", MAIN)]);
    c.trust();
    let made = c.root.join("cmake/arm.cmake").display().to_string();
    tool(&c, "cmake", &format!("mkdir -p build/CMakeFiles\nif test \"$1\" = -S; then test \"$*\" = \"-S . -B build -DCMAKE_TOOLCHAIN_FILE={made}\"; exit 0; fi\ntest \"$*\" = \"--build build\"\ntest build/fw.elf -nt main.c && exit 0\n{GCC} -o build/fw.elf\ncp build/fw.elf build/CMakeFiles/trial"));
    let (code, out) = build(&c, &["--yes"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("the chip that cmake/arm.cmake sets up") && out.contains("build/fw.elf, for Arm") && out.contains("ade by this build") && !out.contains("trial"), "{out}");
    std::thread::sleep(std::time::Duration::from_millis(20));
    let (code, out) = build(&c, &["--yes"]);
    assert!(code == 0 && out.contains("t was up to date"), "{out}");
    // A program under an old name still lies there, and only the other one is built.
    std::fs::copy(c.root.join("build/fw.elf"), c.root.join("build/old.elf")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    c.put("main.c", "int main(void) { for (;;) {} }\n\n");
    let (code, out) = build(&c, &["--yes"]);
    assert!(code == 5 && out.contains("uild/old.elf, for Arm, is from before") && out.contains("build/fw.elf, for Arm"), "{out}");
    std::fs::remove_file(c.root.join("build/old.elf")).unwrap();
    // The real CMake keeps the compiler that the build folder was set up with, so another toolchain is not built there.
    c.put("build/CMakeCache.txt", "CMAKE_TOOLCHAIN_FILE:FILEPATH=/opt/other.cmake\n");
    let (code, out) = build(&c, &["--yes"]);
    assert!(code == 5 && out.contains("set up with /opt/other.cmake"), "{out}");
    c.put("build/CMakeCache.txt", &format!("CMAKE_TOOLCHAIN_FILE:UNINITIALIZED={made}\n"));
    assert_eq!(build(&c, &["--yes"]).0, 0);
    c.put("cmake/riscv.cmake", "set(CMAKE_SYSTEM_NAME Generic)\n");
    let (code, out) = build(&c, &["--yes"]);
    assert!(code == 5 && out.contains("more than one toolchain file (cmake/arm.cmake, cmake/riscv.cmake)"), "{out}");
    // It ends well and makes nothing.
    std::fs::remove_dir_all(c.root.join("build")).unwrap();
    tool(&c, "cmake", "exit 0");
    let (code, out) = build(&c, &["--toolchain", "cmake/arm.cmake", "--yes"]);
    assert!(code == 5 && out.contains("no ELF was found"), "{out}");
    let bare = Project::new("build-none", &[("main.c", MAIN)]);
    assert_eq!(build(&bare, &["--yes"]).0, 2);
}

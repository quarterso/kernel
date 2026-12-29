//! Row 92, firmware in an emulator, through the program. The first test runs firmware built for this computer, as Zephyr's
//! native_sim is: an endless loop that prints. The second runs a Cortex-M image on QEMU's mps2-an386, where QEMU and the
//! Arm compiler are there; without them it says so and ends.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run};
use std::process::Command;

const NATIVE: &str = "#include <stdio.h>\n#include <unistd.h>\nint main(void)\n{\n    int t = 20;\n    puts(\"*** Booting ***\");\n    for (;;) { printf(\"temp %d\\n\", t++); fflush(stdout); usleep(20000); }\n}\n";

#[cfg(unix)]
#[test]
fn row_92_a_native_build_of_the_firmware_runs_until_it_said_what_it_must() {
    let p = Project::new("emu92", &[("fw.c", NATIVE), ("ends.c", "#include <stdio.h>\nint main(void) { puts(\"ASSERT FAIL at fw.c:3\"); return 1; }\n")]);
    run("gcc", &["fw.c", "-o", "zephyr.exe"], &p.root);
    run("gcc", &["ends.c", "-o", "ends.exe"], &p.root);
    let ask = |more: &[&str]| p.cli(&[&["emulate", "zephyr.exe", "--on", "native", "--seconds", "3"][..], more].concat());
    let (code, out) = ask(&["--expect", "Booting"]);
    assert!(code == 2 && out.contains("trust"), "nothing runs before the person's yes: {out}");
    p.trust();
    let (code, out) = ask(&["--expect", "Booting", "--expect", "temp 22", "--reject", "ASSERT", "--out", "run.log"]);
    assert_eq!(code, 0, "{out}");
    assert!(p.read("run.log").starts_with("*** Booting ***\ntemp 20\ntemp 21\ntemp 22\n"), "{out}");
    // The right texts in the wrong order, one that never comes, and nothing asked.
    let (code, out) = ask(&["--expect", "temp 22", "--expect", "Booting"]);
    assert!(code == 3 && out.contains("not after the text before it"), "{out}");
    assert_eq!(ask(&["--expect", "temp -1"]).0, 3);
    assert_eq!(ask(&[]).0, 5);
    let (code, out) = p.cli(&["emulate", "ends.exe", "--on", "native", "--expect", "Booting", "--reject", "ASSERT"]);
    assert!(code == 3 && out.contains("ASSERT FAIL at fw.c:3"), "{out}");
    // The yes was for this folder: a program beside it is not run, by its path or through a link.
    std::fs::rename(p.root.join("ends.exe"), p.base.join("other.exe")).unwrap();
    std::os::unix::fs::symlink(p.base.join("other.exe"), p.root.join("link.exe")).unwrap();
    for image in ["../other.exe", "link.exe"] {
        let (code, out) = p.cli(&["emulate", image, "--on", "native", "--expect", "ASSERT"]);
        assert!(code == 2 && out.contains("is outside of"), "{image}: {out}");
    }
}

const LINK: &str = "ENTRY(Reset_Handler)\nMEMORY { FLASH (rx) : ORIGIN = 0, LENGTH = 256K\n RAM (xrw) : ORIGIN = 0x20000000, LENGTH = 64K }\nSECTIONS {\n .text : { KEEP(*(.isr_vector)) *(.text*) *(.rodata*) } > FLASH\n .data : { *(.data*) } > RAM AT > FLASH\n .bss : { *(.bss*) *(COMMON) } > RAM\n}\n";
const ARM: &str = "static int semi(int op, const void *arg)\n{\n    register int r0 __asm(\"r0\") = op;\n    register const void *r1 __asm(\"r1\") = arg;\n    __asm volatile(\"bkpt 0xab\" : \"+r\"(r0) : \"r\"(r1) : \"memory\");\n    return r0;\n}\nvoid Reset_Handler(void)\n{\n    semi(0x04, \"boot\\n\");\n    semi(0x04, \"sensor ready\\n\");\n    for (;;) {}\n}\n__attribute__((section(\".isr_vector\"), used)) void (*const vectors[16])(void) = { (void (*)(void))0x20010000, Reset_Handler };\n";

#[test]
fn row_92_a_cortex_m_image_runs_in_qemu() {
    let missing: Vec<&str> = ["qemu-system-arm", "arm-none-eabi-gcc"].into_iter().filter(|p| !Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success())).collect();
    if !missing.is_empty() {
        println!("skipped: {} not installed", missing.join(" and "));
        return;
    }
    let p = Project::new("emu92q", &[("m.ld", LINK), ("fw.c", ARM)]);
    run("arm-none-eabi-gcc", &["-mcpu=cortex-m4", "-mthumb", "-O1", "-ffreestanding", "-nostdlib", "-T", "m.ld", "fw.c", "-o", "fw.elf"], &p.root);
    p.trust();
    let ask = |x: &str| p.cli(&["emulate", "fw.elf", "--on", "mps2-an386", "--expect", "boot", "--expect", x, "--seconds", "5"]);
    let (code, out) = ask("sensor ready");
    assert!(code == 0 && out.contains("machine mps2-an386"), "{out}");
    assert_eq!(ask("motor ready").0, 3);
}

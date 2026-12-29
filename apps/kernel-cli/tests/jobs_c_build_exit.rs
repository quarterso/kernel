//! Rows 20 (CubeMX to CMake), 58 and 56 (fault handler). A real cmake and arm-none-eabi-gcc build. The checksum of the
//! fault record is worked out again with python3's zlib.crc32.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run, tools};

const IOC: &str = "#MicroXplorer Configuration settings - do not modify\nMcu.CPN=STM32F401RET6\nMcu.Family=STM32F4\nMcu.UserName=STM32F401RETx\nProjectManager.ProjectName=blinky\nProjectManager.TargetToolchain=STM32CubeIDE\n";
const START: &str = ".syntax unified\n.thumb\n.section .isr_vector,\"a\",%progbits\n.word _estack\n.word Reset_Handler\n.section .text.Reset_Handler\n.global Reset_Handler\n.thumb_func\nReset_Handler:\n  bl main\n1: b 1b\n";
const LD: &str = "ENTRY(Reset_Handler)\n_estack = 0x20018000;\nMEMORY { RAM (xrw) : ORIGIN = 0x20000000, LENGTH = 96K\n FLASH (rx) : ORIGIN = 0x08000000, LENGTH = 512K }\nSECTIONS {\n .isr_vector : { KEEP(*(.isr_vector)) } > FLASH\n .text : { *(.text*) *(.rodata*) } > FLASH\n .data : { *(.data*) } > RAM AT > FLASH\n .bss : { *(.bss*) *(COMMON) } > RAM\n .noinit (NOLOAD) : { . = ALIGN(32); KEEP(*(.noinit.kfault)) } > RAM\n}\n";

#[test]
fn a_cubemx_project_becomes_a_cmake_project_that_builds() {
    let p = Project::new(
        "cube",
        &[
            ("blinky.ioc", IOC),
            ("Core/Startup/startup_stm32f401xe.s", START),
            ("STM32F401RETX_FLASH.ld", LD),
            ("Core/Inc/main.h", "#define LED 5\n"),
            ("Core/Src/main.c", "#include \"main.h\"\n#include \"stm32f4xx_hal.h\"\n#if !defined(STM32F401xE) || !defined(USE_HAL_DRIVER) || !defined(__ARM_FP)\n#error flags\n#endif\nint main(void) { return HAL_Init() + LED; }\n"),
            ("Drivers/STM32F4xx_HAL_Driver/Inc/stm32f4xx_hal.h", "int HAL_Init(void);\n"),
            ("Drivers/STM32F4xx_HAL_Driver/Src/stm32f4xx_hal.c", "#include \"stm32f4xx_hal.h\"\nint HAL_Init(void) { return 0; }\n"),
        ],
    );
    let (code, out) = p.cli(&["cubemx"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("cortex-m4, -mfpu=fpv4-sp-d16 -mfloat-abi=hard, STM32F401xE"), "{out}");
    let (cmake_lists, toolchain) = (p.read("CMakeLists.txt"), p.read("arm-none-eabi.cmake"));
    println!("=== CMakeLists.txt\n{cmake_lists}=== arm-none-eabi.cmake\n{toolchain}=== end");
    assert!(cmake_lists.contains("Core/Startup/startup_stm32f401xe.s") && cmake_lists.contains("Drivers/STM32F4xx_HAL_Driver/Src/stm32f4xx_hal.c") && cmake_lists.contains("STM32F401xE\n    USE_HAL_DRIVER") && cmake_lists.contains("-T${CMAKE_SOURCE_DIR}/STM32F401RETX_FLASH.ld"), "{cmake_lists}");
    // The build itself, where cmake is (the closed test room on the test computer has none).
    if tools(&["cmake", "arm-none-eabi-gcc", "arm-none-eabi-readelf"]) {
        run("cmake", &["-S", ".", "-B", "build", "-DCMAKE_TOOLCHAIN_FILE=arm-none-eabi.cmake"], &p.root);
        run("cmake", &["--build", "build"], &p.root);
        let attrs = run("arm-none-eabi-readelf", &["-A", "build/blinky.elf"], &p.root);
        assert!(attrs.contains("v7E-M") && attrs.contains("Tag_ABI_VFP_args: VFP registers"), "{attrs}");
    } else {
        println!("the build was not run by this test");
    }
    // As CubeMX's Makefile export lays it out: the startup file at the top; a template source is not built.
    p.put("startup_stm32f401xe.s", START);
    std::fs::remove_file(p.root.join("Core/Startup/startup_stm32f401xe.s")).unwrap();
    p.put("Drivers/STM32F4xx_HAL_Driver/Src/stm32f4xx_hal_msp_template.c", "#error not to be built\n");
    let (code, out) = p.cli(&["cubemx", "--print"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("    startup_stm32f401xe.s\n") && !out.contains("_template.c"), "{out}");
    p.put("Core/Startup/startup_stm32f401xe.s", START);
    std::fs::remove_file(p.root.join("startup_stm32f401xe.s")).unwrap();
    // A second run is the same; a changed CMakeLists.txt is never written over.
    assert_eq!(p.cli(&["cubemx"]).0, 0);
    p.put("CMakeLists.txt", "mine\n");
    assert_eq!(p.cli(&["cubemx"]).0, 2);
    assert_eq!(p.read("CMakeLists.txt"), "mine\n");
    // A cut .ioc, a family not in the table, and a name CMake would read.
    for ioc in ["Mcu.CPN=STM32F401RET6\n", "Mcu.CPN=STM32H745\nMcu.Family=STM32H7\n", &IOC.replace("blinky", "a${b}")] {
        p.put("blinky.ioc", ioc);
        assert_eq!(p.cli(&["cubemx", "--print"]).0, 2, "{ioc}");
    }
}

#[test]
fn the_fault_handler_builds_and_its_record_is_read_back() {
    let p = Project::new("fault", &[("fw.c", "#include \"h/fault_record.h\"\nstatic void put(char c) { (void)c; }\n__attribute__((noinline)) void crash_here(void) { __asm volatile(\"nop\\nnop\\nnop\"); }\nint main(void) { kf_take(put); crash_here(); return 0; }\nvoid Reset_Handler(void) { main(); for (;;) {} }\n"), ("m.ld", LD)]);
    assert_eq!(p.cli(&["fault-handler", "--core", "cortex-m4", "--ram", "0x20000000:96KiB", "--out", "h"]).0, 0);
    assert_eq!(p.cli(&["fault-handler", "--core", "cortex-m4", "--ram", "0x20000000:96KiB", "--out", "h"]).0, 2, "not overwritten");
    if !tools(&["arm-none-eabi-gcc", "arm-none-eabi-objdump", "arm-none-eabi-nm", "gcc", "python3"]) {
        return;
    }
    let flags = ["-mthumb", "-O2", "-Wall", "-Wextra", "-Werror", "-ffreestanding", "-nostdlib", "-Ih"];
    let mut link = vec!["-mcpu=cortex-m4"];
    link.extend(flags);
    link.extend(["-Tm.ld", "-Wl,-e,Reset_Handler", "fw.c", "h/fault_record.c", "h/fault_handler.c", "-lgcc", "-o", "fw.elf"]);
    run("arm-none-eabi-gcc", &link, &p.root);
    let sections = run("arm-none-eabi-objdump", &["-h", "fw.elf"], &p.root);
    assert!(sections.contains(".noinit"), "{sections}");
    for core in ["cortex-m0", "cortex-m7", "cortex-m33"] {
        assert_eq!(p.cli(&["fault-handler", "--core", core, "--ram", "0x20000000:16KiB", "--out", core]).0, 0);
        let cpu = format!("-mcpu={core}");
        run("arm-none-eabi-gcc", &[&cpu, "-mthumb", "-Wall", "-Wextra", "-Werror", "-ffreestanding", "-c", &format!("{core}/fault_handler.c"), "-o", &format!("{core}.o")], &p.root);
    }
    let symbols = run("arm-none-eabi-nm", &["fw.elf"], &p.root);
    let at = symbols.lines().find(|l| l.ends_with(" crash_here")).and_then(|l| u32::from_str_radix(l.split(' ').next()?, 16).ok()).unwrap();
    // The record code itself, run on this computer with a made-up stacked frame: PC two bytes into crash_here, a precise
    // bus fault (CFSR bits 9 and 15) at 0x40000000, forced to a hard fault (HFSR bit 30).
    p.put("host.c", &format!("#include <stdio.h>\n#include <stdint.h>\n#include \"h/fault_record.h\"\nstatic void put(char c) {{ putchar(c); }}\nint main(void) {{ uint32_t f[8] = {{1,2,3,4,12,0x08000101u,0x{:08x}u,0x21000000u}};\n puts(\"boot\"); kf_save(f, 0xfffffff9u, 0x20017fe0u, 0x00008200u, 0x40000000u, 0u, 0x40000000u); return !(kf_take(put) == 1 && kf_take(put) == 0); }}\n", at + 2));
    run("gcc", &["-Wall", "-Werror", "host.c", "h/fault_record.c", "-o", "host"], &p.root);
    let log = run(p.root.join("host").to_str().unwrap(), &[], &p.root);
    p.put("board.log", &log);
    let py = run("python3", &["-c", "import struct,zlib\nw=open('board.log').read().split('KFAULT1 ')[1].split()\nprint(zlib.crc32(struct.pack('<16I',*[int(x,16) for x in w[:16]]))==int(w[16],16))"], &p.root);
    assert_eq!(py.trim(), "True");
    let (code, out) = p.cli(&["fault-record", "board.log", "--elf", "fw.elf"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("in crash_here + 0x2") && out.contains("R12 0x0000000c") && out.contains("PRECISERR") && out.contains("FORCED") && out.contains("(BFAR): 0x40000000") && !out.contains("MMFAR"), "{out}");
    for bad in [log.replace("00000003", "00000007"), log.trim_end().to_string(), "nothing\n".to_string()] {
        p.put("bad.log", &bad);
        assert_eq!(p.cli(&["fault-record", "bad.log"]).0, 5, "{bad}");
    }
}

#[test]
fn an_stm32f4_power_on_is_no_brown_out_and_an_esp32_brown_out_is_seen() {
    let p = Project::new("reset", &[("boot.log", "Brownout detector was triggered\nrst:0xc (SW_CPU_RESET),boot:0x13\n"), ("wdt.log", "Guru Meditation Error: Core 1 panic'ed (Interrupt wdt timeout on CPU1)\nrst:0xc (SW_CPU_RESET),boot:0x13\n")]);
    // RM0090: POR sets PORRSTF (27), BORRSTF (25) and PINRSTF (26).
    assert_eq!(p.cli(&["reset-cause", "--chip", "stm32f4", "--value", "0x0E000000", "--fail-on", "brown-out"]).0, 0);
    assert_eq!(p.cli(&["reset-cause", "--chip", "stm32f4", "--value", "0x06000000", "--fail-on", "brown-out"]).0, 3);
    assert_eq!(p.cli(&["reset-cause", "--chip", "esp32", "--log", "boot.log", "--fail-on", "brown-out"]).0, 3);
    assert_eq!(p.cli(&["reset-cause", "--chip", "esp32", "--log", "wdt.log", "--fail-on", "watchdog"]).0, 3);
    assert_eq!(p.cli(&["reset-cause", "--chip", "esp32", "--log", "wdt.log", "--fail-on", "brown-out"]).0, 0);
}

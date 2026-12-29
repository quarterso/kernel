//! Row 55: an ESP32 panic pasted as text is named to function and line, for the Xtensa form (ESP32, S2, S3) and the RISC-V
//! form (ESP32-C3, C6, H2).
//!
//! The text is from Espressif's public documentation, "Fatal Errors" in the ESP-IDF Programming Guide, read on 21 December 2026
//! through a page reader (not the raw HTML):
//! - https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-guides/fatal-errors.html: the Xtensa register dump, the
//!   line "Backtrace: 0x400e14ed:0x3ffb5030 0x400d0802:0x3ffb5050", and the answer that IDF Monitor gives for it:
//!   "0x400e14ed: app_main at /Users/user/esp/example/main/main.cpp:36" and
//!   "0x400d0802: main_task at /Users/user/esp/esp-idf/components/esp32/cpu_start.c:470".
//! - .../esp32c3/api-guides/fatal-errors.html: the RISC-V register dump (MEPC 0x420048b4, RA 0x420048b4) and
//!   "0x420048b4: app_main at /Users/user/esp/example/main/hello_world_main.c:20".
//! The Xtensa text puts the docs' pieces together (the page prints the reason, the dump and the backtrace in separate
//! examples): it is not one paste of one crash.
//!
//! NOT TRIED ON A REAL BOARD. No Xtensa or RISC-V compiler is on this machine or on the test computer, so the two ELF files are
//! MADE HERE: an ELF header for each chip, a symbol table with app_main and main_task at the docs' addresses, and a DWARF
//! line table (version 4) that says what the docs' annotation says. They are not builds of ESP-IDF. What is proven is the
//! reading of the text, the lookup by address in an ELF of the right chip, the notes for an ELF of another chip, and that
//! a cut text never names an address that was not printed whole. The "ELF file SHA256" line is not in the docs pages that
//! were read, so none is used: the answer then says that nothing proves the ELF is the build that crashed.

use kernel::crash::espidf::{self, Isa};

// ---- the ELF files made here ---------------------------------------------------------------------------------------

fn uleb(mut v: u32) -> Vec<u8> {
    let mut out = vec![];
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return out;
        }
        out.push(b | 0x80);
    }
}

fn sleb(v: i32) -> Vec<u8> {
    // Only non-negative numbers are needed here.
    let (mut v, mut out) = (v, vec![]);
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if (v == 0 && b & 0x40 == 0) || (v == -1 && b & 0x40 != 0) {
            out.push(b);
            return out;
        }
        out.push(b | 0x80);
    }
}

/// One function: its name, where it starts and how long it is, the file with its folder, and the line of its start.
struct Func {
    name: &'static str,
    at: u32,
    size: u32,
    dir: &'static str,
    file: &'static str,
    line: u32,
}

/// A 32-bit little-endian ELF of the machine `machine` (94 Xtensa, 243 RISC-V, 40 Arm), with one CU of DWARF 4 for each function.
fn elf(machine: u16, funcs: &[Func]) -> Vec<u8> {
    let abbrev = vec![1u8, 0x11, 0, 0x03, 0x08, 0x10, 0x17, 0x11, 0x01, 0x12, 0x06, 0, 0, 0];
    let (mut info, mut line_all) = (vec![], vec![]);
    for f in funcs {
        // The line program: version 4, one directory, one file, one row at the start of the function.
        let mut header = vec![1u8, 1, 1, 0xfb, 14, 13, 0, 1, 1, 1, 1, 0, 0, 0, 1, 0, 0, 1];
        header.extend(f.dir.bytes());
        header.extend([0, 0]);
        header.extend(f.file.bytes());
        header.extend([0, 1, 0, 0, 0]);
        let mut program = vec![0u8, 5, 2];
        program.extend(f.at.to_le_bytes());
        program.push(3);
        program.extend(sleb(f.line as i32 - 1));
        program.push(1);
        program.push(2);
        program.extend(uleb(f.size));
        program.extend([0, 1, 1]);
        let mut unit = 4u16.to_le_bytes().to_vec();
        unit.extend((header.len() as u32).to_le_bytes());
        unit.extend(&header);
        unit.extend(&program);
        let stmt_list = line_all.len() as u32;
        line_all.extend((unit.len() as u32).to_le_bytes());
        line_all.extend(unit);
        // The unit of .debug_info: name, the line program, the address range.
        let mut body = 4u16.to_le_bytes().to_vec();
        body.extend(0u32.to_le_bytes());
        body.push(4);
        body.push(1);
        body.extend(f.file.bytes());
        body.push(0);
        for v in [stmt_list, f.at, f.size] {
            body.extend(v.to_le_bytes());
        }
        info.extend((body.len() as u32).to_le_bytes());
        info.extend(body);
    }
    // .symtab: null, then each function (global, FUNC, in section 1).
    let (mut strings, mut symbols) = (vec![0u8], vec![0u8; 16]);
    for f in funcs {
        let at = strings.len() as u32;
        strings.extend(f.name.bytes());
        strings.push(0);
        for v in [at, f.at, f.size] {
            symbols.extend(v.to_le_bytes());
        }
        symbols.extend([0x12, 0]);
        symbols.extend(1u16.to_le_bytes());
    }
    let mut all = vec![0u8; 52];
    let (mut names, mut rows): (Vec<u8>, Vec<[u32; 10]>) = (vec![0], vec![[0; 10]]);
    let mut add = |name: &str, kind: u32, flags: u32, addr: u32, data: &[u8], link: u32, entry: u32, all: &mut Vec<u8>| {
        let at = names.len() as u32;
        names.extend(name.bytes());
        names.push(0);
        rows.push([at, kind, flags, addr, all.len() as u32, data.len() as u32, link, 0, 1, entry]);
        all.extend(data);
    };
    let low = funcs.iter().map(|f| f.at).min().unwrap();
    add(".text", 1, 6, low, &vec![0u8; 0x100], 0, 0, &mut all);
    add(".symtab", 2, 0, 0, &symbols, 3, 16, &mut all);
    add(".strtab", 3, 0, 0, &strings, 0, 0, &mut all);
    add(".debug_abbrev", 1, 0, 0, &abbrev, 0, 0, &mut all);
    add(".debug_info", 1, 0, 0, &info, 0, 0, &mut all);
    add(".debug_line", 1, 0, 0, &line_all, 0, 0, &mut all);
    let at = names.len() as u32;
    names.extend(b".shstrtab\0");
    rows.push([at, 3, 0, 0, all.len() as u32, names.len() as u32, 0, 0, 1, 0]);
    all.extend(&names);
    let (table, count) = (all.len() as u32, rows.len() as u16);
    for row in &rows {
        for v in row {
            all.extend(v.to_le_bytes());
        }
    }
    let mut head = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
    head.extend([2u16.to_le_bytes(), machine.to_le_bytes()].concat());
    for v in [1u32, low, 0, table, 0] {
        head.extend(v.to_le_bytes());
    }
    for v in [52u16, 32, 0, 40, count, count - 1] {
        head.extend(v.to_le_bytes());
    }
    all[..52].copy_from_slice(&head);
    all
}

const ESP32_FUNCS: [Func; 2] = [
    Func { name: "app_main", at: 0x400e_14e0, size: 0x40, dir: "/Users/user/esp/example/main", file: "main.cpp", line: 36 },
    Func { name: "main_task", at: 0x400d_07f0, size: 0x40, dir: "/Users/user/esp/esp-idf/components/esp32", file: "cpu_start.c", line: 470 },
];
const C3_FUNCS: [Func; 1] = [Func { name: "app_main", at: 0x4200_4890, size: 0x40, dir: "/Users/user/esp/example/main", file: "hello_world_main.c", line: 20 }];

fn xtensa_elf() -> Vec<u8> {
    elf(94, &ESP32_FUNCS)
}

fn riscv_elf() -> Vec<u8> {
    elf(243, &C3_FUNCS)
}

// ---- the text of the documentation ---------------------------------------------------------------------------------

const XTENSA: &str = "Guru Meditation Error: Core 0 panic'ed (IllegalInstruction). Exception was unhandled.\n\nCore  0 register dump:\nPC      : 0x400e14ed  PS      : 0x00060030  A0      : 0x800d0805  A1      : 0x3ffb5030\nA2      : 0x00000000  A3      : 0x00000001  A4      : 0x00000001  A5      : 0x3ffb50dc\nA6      : 0x00000000  A7      : 0x00000001  A8      : 0x00000000  A9      : 0x3ffb5000\nA10     : 0x00000000  A11     : 0x3ffb2bac  A12     : 0x40082d1c  A13     : 0x06ff1ff8\nA14     : 0x3ffb7078  A15     : 0x00000000  SAR     : 0x00000014  EXCCAUSE: 0x0000001d\nEXCVADDR: 0x00000000  LBEG    : 0x4000c46c  LEND    : 0x4000c477  LCOUNT  : 0xffffffff\n\nBacktrace: 0x400e14ed:0x3ffb5030 0x400d0802:0x3ffb5050\n";

const RISCV: &str = "Guru Meditation Error: Core 0 panic'ed (Illegal instruction). Exception was unhandled.\n\nCore  0 register dump:\nMEPC    : 0x420048b4  RA      : 0x420048b4  SP      : 0x3fc8f2f0  GP      : 0x3fc8a600\nTP      : 0x3fc8a2ac  T0      : 0x40057fa6  T1      : 0x0000000f  T2      : 0x00000000\nS0/FP   : 0x00000000  S1      : 0x00000000  A0      : 0x00000001  A1      : 0x00000001\nA2      : 0x00000064  A3      : 0x00000004  A4      : 0x00000001  A5      : 0x00000000\nA6      : 0x42001fd6  A7      : 0x00000000  S2      : 0x00000000  S3      : 0x00000000\nS4      : 0x00000000  S5      : 0x00000000  S6      : 0x00000000  S7      : 0x00000000\nS8      : 0x00000000  S9      : 0x00000000  S10     : 0x00000000  S11     : 0x00000000\nT3      : 0x00000000  T4      : 0x00000000  T5      : 0x00000000  T6      : 0x00000000\nMSTATUS : 0x00001881  MTVEC   : 0x40380001  MCAUSE  : 0x00000007  MTVAL   : 0x00000000\nMHARTID : 0x00000000\n";

fn report(text: &str, elf: Option<&[u8]>) -> espidf::Report {
    espidf::report(&espidf::read(text).expect("a panic is read"), elf)
}

#[test]
fn the_elf_made_here_says_what_the_docs_annotation_says() {
    // The made ELF is read by the same code as any other: an address in app_main is app_main at main.cpp:36.
    let r = report(XTENSA, Some(&xtensa_elf()));
    let f = &r.frames[0];
    assert_eq!((f.at, f.function.as_deref(), f.lines[0].2), (0x400e_14ed, Some("app_main"), 36));
    assert!(f.lines[0].1.ends_with("/Users/user/esp/example/main/main.cpp"), "{:?}", f.lines);
}

#[test]
fn an_xtensa_panic_from_the_docs_is_named_to_function_and_line() {
    let r = report(XTENSA, Some(&xtensa_elf()));
    assert_eq!((r.panic.reason.as_str(), r.panic.core, r.panic.isa), ("IllegalInstruction", Some(0), Some(Isa::Xtensa)));
    assert_eq!(r.panic.backtrace, [0x400e_14ed, 0x400d_0802]);
    // The two lines of IDF Monitor's answer in the docs.
    let (a, b) = (&r.frames[0], &r.frames[1]);
    assert_eq!((a.function.as_deref(), a.lines[0].2, a.words().as_str()), (Some("app_main"), 36, "app_main, main.cpp:36"));
    assert_eq!((b.function.as_deref(), b.lines[0].2, b.words().as_str()), (Some("main_task"), 470, "main_task, cpu_start.c:470"));
    assert!(b.lines[0].1.ends_with("esp-idf/components/esp32/cpu_start.c"), "{:?}", b.lines);
    assert_eq!(r.headline(), "IllegalInstruction on core 0, in app_main, main.cpp:36.");
    // Registers are read by name, as the docs print them.
    assert_eq!((r.panic.regs["PC"], r.panic.regs["A0"], r.panic.regs["EXCCAUSE"], r.panic.regs["LCOUNT"]), (0x400e_14ed, 0x800d_0805, 0x1d, 0xffff_ffff));
    // Nothing is claimed that the text cannot show.
    assert_eq!(r.same_build, None);
    assert!(r.notes.iter().any(|n| n.contains("nothing proves that this ELF is the build that crashed")), "{:?}", r.notes);
    assert!(!r.notes.iter().any(|n| n.contains("not for an ESP32") || n.contains("another program")), "an Xtensa ELF for an Xtensa crash: {:?}", r.notes);
    let w = espidf::words(&r);
    assert!(w.contains("0x400e14ed  app_main, main.cpp:36") && w.contains("0x400d0802  main_task, cpu_start.c:470") && w.contains("Build not proven"), "{w}");
}

#[test]
fn a_risc_v_panic_from_the_docs_is_named_to_function_and_line() {
    let r = report(RISCV, Some(&riscv_elf()));
    assert_eq!((r.panic.reason.as_str(), r.panic.core, r.panic.isa), ("Illegal instruction", Some(0), Some(Isa::RiscV)));
    // MEPC and RA are the same address in the docs' dump, so one frame: no backtrace is printed by a RISC-V chip.
    assert_eq!(r.panic.backtrace, [0x4200_48b4]);
    let f = &r.frames[0];
    assert_eq!((f.function.as_deref(), f.lines[0].2, f.words().as_str()), (Some("app_main"), 20, "app_main, hello_world_main.c:20"));
    assert_eq!(r.headline(), "Illegal instruction on core 0, in app_main, hello_world_main.c:20.");
    assert_eq!((r.panic.regs["MEPC"], r.panic.regs["RA"], r.panic.regs["MCAUSE"], r.panic.regs["MTVEC"]), (0x4200_48b4, 0x4200_48b4, 7, 0x4038_0001));
    assert!(r.notes.iter().any(|n| n.contains("no backtrace")), "said, not left out: {:?}", r.notes);
    assert!(!r.notes.iter().any(|n| n.contains("another program")), "{:?}", r.notes);
    // A return address that differs from the pc is named too.
    let other = RISCV.replace("RA      : 0x420048b4", "RA      : 0x420048c0");
    let r = report(&other, Some(&riscv_elf()));
    assert_eq!(r.panic.backtrace, [0x4200_48b4, 0x4200_48c0]);
    assert_eq!(r.frames[1].words(), "app_main, hello_world_main.c:20");
}

#[test]
fn an_elf_of_another_chip_is_said_to_be_so_and_one_for_nothing_names_nothing() {
    // The Xtensa crash on a RISC-V ELF, and the RISC-V crash on an Xtensa ELF: the ELF has no function at those addresses.
    let r = report(XTENSA, Some(&riscv_elf()));
    assert!(r.notes.iter().any(|n| n.contains("The ELF is for RISC-V") && n.contains("crash is of Xtensa")), "{:?}", r.notes);
    assert!(r.frames.iter().all(|f| f.function.is_none()), "{:?}", r.frames);
    let r = report(RISCV, Some(&xtensa_elf()));
    assert!(r.notes.iter().any(|n| n.contains("The ELF is for Xtensa") && n.contains("crash is of RISC-V")), "{:?}", r.notes);
    assert!(r.frames.iter().all(|f| f.function.is_none()), "{:?}", r.frames);
    // An Arm ELF, and no ELF at all.
    let arm = elf(40, &ESP32_FUNCS);
    let r = report(XTENSA, Some(&arm));
    assert!(r.notes.iter().any(|n| n.contains("not for an ESP32")), "{:?}", r.notes);
    let r = report(XTENSA, None);
    assert_eq!(r.frames[0].words(), "0x400e14ed");
    assert!(r.notes[0].contains("No ELF"), "{:?}", r.notes);
    // Not an ELF.
    let r = report(XTENSA, Some(b"this is not an ELF"));
    assert!(r.notes.iter().any(|n| n.contains("could not be read")), "{:?}", r.notes);
    assert_eq!(r.frames[0].words(), "0x400e14ed");
}

#[test]
fn the_page_says_it_was_not_tried_on_a_real_board() {
    let elf = xtensa_elf();
    let r = report(XTENSA, Some(&elf));
    let page = espidf::page(&r, XTENSA, Some(("firmware.elf", &elf)), "Quarter");
    assert!(page.summary.starts_with("IllegalInstruction on core 0, in app_main, main.cpp:36"), "{}", page.summary);
    let flat = page.unproven.iter().map(|u| format!("{}: {}", u.0, u.1)).collect::<Vec<_>>().join("\n");
    assert!(flat.contains("ESP-IDF crashes") && flat.contains("no crash of a real ESP32"), "{flat}");
    assert!(flat.contains("Xtensa") && flat.contains("RISC-V"), "the page says which chips were not tried: {flat}");
}

/// Cut at every byte, the text is read without a panic, never as a crash that is not there, and a function is named only for
/// an address that stands whole in what is left.
#[test]
fn a_text_cut_anywhere_never_names_an_address_that_was_not_printed_whole() {
    for (text, elf, real) in [(XTENSA, xtensa_elf(), [0x400e_14edu32, 0x400d_0802]), (RISCV, riscv_elf(), [0x4200_48b4, 0x4200_48b4])] {
        for n in 0..=text.len() {
            if !text.is_char_boundary(n) {
                continue;
            }
            let cut = &text[..n];
            let Some(p) = espidf::read(cut) else { continue };
            let r = espidf::report(&p, Some(&elf));
            for f in r.frames.iter().filter(|f| f.function.is_some()) {
                assert!(real.contains(&f.at), "cut at {n}: named {:#x}, which was not printed whole: {cut:?}", f.at);
                // And the address really stands in the cut text, with all its digits.
                assert!(cut.contains(&format!("{:08x}", f.at)), "cut at {n}: {:08x} is not in {cut:?}", f.at);
            }
        }
    }
}

/// A failed assert and a stack overflow of FreeRTOS print their reason and a Backtrace line, with no "Guru Meditation"
/// and no register dump.
#[test]
fn an_assert_and_a_stack_overflow_are_crashes_with_their_backtrace() {
    let made = elf(94, &[
        Func { name: "vApplicationStackOverflowHook", at: 0x4008_1640, size: 0x40, dir: "/p/main", file: "main.c", line: 12 },
        Func { name: "main_task", at: 0x4008_5a00, size: 0x40, dir: "/p/main", file: "startup.c", line: 208 },
    ]);
    for (first, reason) in [
        ("***ERROR*** A stack overflow in task main has been detected.", "A stack overflow in task main has been detected"),
        ("assert failed: app_main main.c:12 (0)", "assert failed: app_main main.c:12 (0)"),
    ] {
        let text = format!("{first}\n\nBacktrace: 0x40081662:0x3ffb4c20 0x40085a11:0x3ffb4c40\n\nELF file SHA256: 0123456789abcdef\n");
        let p = espidf::read(&text).unwrap_or_else(|| panic!("not read as a crash: {text}"));
        assert_eq!((p.reason.as_str(), p.isa, p.backtrace.clone()), (reason, Some(Isa::Xtensa), vec![0x4008_1662, 0x4008_5a11]));
        assert_eq!(p.elf_sha.as_deref(), Some("0123456789abcdef"));
        let r = report(&text, Some(&made));
        let names: Vec<String> = r.frames.iter().map(|f| f.words()).collect();
        assert_eq!(names, ["vApplicationStackOverflowHook, main.c:12", "main_task, startup.c:208"]);
        // The serial monitor offers it once the backtrace came, from its first line.
        let mut log = vec!["I (312) main_task: Calling app_main()".to_string()];
        log.extend(text.lines().map(String::from));
        let found = kernel::monitor::fault(&log).expect("the monitor offers the fault");
        assert!(found.starts_with(first), "{found}");
        assert!(espidf::in_log(&[first]).is_none(), "not before its backtrace came");
    }
    // Neither line alone, and no Backtrace of another shape, makes a crash.
    assert!(espidf::read("Backtrace: 0x40081662:0x3ffb4c20\n").is_none());
    assert!(espidf::read("assert failed: x\nBacktrace: none\n").is_none());
}

/// The whole way of a person: a log that was saved from the serial port, the ELF of the build, and one command.
#[test]
fn row_55_a_panic_in_a_saved_log_is_named_from_the_build_that_crashed() {
    let d = std::env::temp_dir().join(format!("kernel-esp-panic-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let put = |name: &str, b: &[u8]| {
        std::fs::write(d.join(name), b).unwrap();
        d.join(name).to_str().unwrap().to_string()
    };
    let go = |words: &[&str]| kernel::esp_panic::cli(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>());
    let sha = |b: &[u8]| quarter_report::sha256(b)[..9].to_string();
    // As kernel-cli serial saves it, with the time in front of each line, and the board that starts again behind the panic.
    let log = |panic: &str, sha: &str| {
        let text = format!("I (312) main_task: Calling app_main()\n{panic}\nELF file SHA256: {sha}\n\nRebooting...\nrst:0xc (SW_CPU_RESET),boot:0x13\n");
        text.lines().enumerate().fold("# /dev/ttyUSB0 at 115200 baud (from sdkconfig), from 2026-12-24T09:00:00Z\n".to_string(), |a, (n, l)| format!("{a}{}.{:03}  {l}\n", n / 10, n * 7 % 1000))
    };
    let (x, c3) = (xtensa_elf(), riscv_elf());
    let (elf, elf_c3) = (put("esp32.elf", &x), put("c3.elf", &c3));
    let good = put("esp32.log", log(XTENSA, &sha(&x)).as_bytes());
    let (out, err, code) = go(&[&good, "--elf", &elf]);
    assert_eq!(code, 0, "{out}{err}");
    // The two lines that IDF Monitor gives in the documentation.
    assert!(out.starts_with("IllegalInstruction on core 0, in app_main, main.cpp:36.\n") && out.contains("0x400e14ed: app_main, main.cpp:36") && out.contains("0x400d0802: main_task, cpu_start.c:470") && out.contains("Processor: Xtensa"), "{out}");
    let (out, err, code) = go(&[&put("c3.log", log(RISCV, &sha(&c3)).as_bytes()), "--elf", &elf_c3]);
    // Its pc is named. It prints no backtrace, so the calls are not known, and that is no pass.
    assert_eq!(code, 5, "{out}{err}");
    assert!(out.contains("PASS        The ELF is the build") && out.contains("The calls that led there. The log has no backtrace"), "{out}");
    assert!(out.contains("0x420048b4: app_main, hello_world_main.c:20") && out.contains("MCAUSE 0x00000007"), "{out}");
    // Another build: it fails, and no name of it is given as the answer.
    let (out, _, code) = go(&[&put("other.log", log(XTENSA, "0123456789abcdef").as_bytes()), "--elf", &elf]);
    assert!(code == 3 && out.contains("FAIL        The ELF is the build that crashed") && !out.contains("PASS"), "{out}");
    // No ELF, no sum in the log, an address that the ELF has not: not all is known.
    assert_eq!(go(&[&good]).2, 5);
    assert_eq!(go(&[&put("bare.log", XTENSA.as_bytes()), "--elf", &elf]).2, 5);
    let (out, _, code) = go(&[&put("far.log", log(&XTENSA.replace("0x400d0802:", "0x400f0802:"), &sha(&x)).as_bytes()), "--elf", &elf]);
    assert!(code == 5 && out.contains("0x400f0802. No function of the ELF is there"), "{out}");
    // A backtrace that goes on, or lost a character on the wire, is not whole.
    for (from, to) in [("0x400d0802:0x3ffb5050", "0x400d0802:0x3ffb5050 |<-CONTINUES"), ("0x400d0802:0x3ffb5050", "0x400d0802:0x3ffb5050 0x4z0d0802:0x3ffb5070")] {
        assert!(XTENSA.contains(from));
        let (out, _, code) = go(&[&put("part.log", log(&XTENSA.replace(from, to), &sha(&x)).as_bytes()), "--elf", &elf]);
        assert!(code == 5 && out.contains("The rest of the backtrace"), "{out}");
    }
    // A watchdog prints both cores: the first one is the one that hangs.
    let both = format!("{XTENSA}\n\nCore  1 register dump:\nPC      : 0x400d0802  PS      : 0x00060030\n\nBacktrace: 0x400d0802:0x3ffb6000\n");
    let (out, _, code) = go(&[&put("both.log", log(&both, &sha(&x)).as_bytes()), "--elf", &elf]);
    assert!(code == 5 && out.starts_with("IllegalInstruction on core 0, in app_main") && out.contains("PC 0x400e14ed") && out.contains("The other core"), "{out}");
    // Two panics: the last whole one is read, and the one that is cut off behind it is said.
    let two = format!("{}{}", log(XTENSA, &sha(&x)), "9.000  Guru Meditation Error: Core  1 panic'ed (LoadProhibited). Exception was unhandled.\n");
    let (out, _, code) = go(&[&put("two.log", two.as_bytes()), "--elf", &elf]);
    assert!(code == 5 && out.starts_with("IllegalInstruction") && out.contains("cut off"), "{out}");
    assert_eq!(go(&[&put("none.log", b"boot ok\n")]).2, 2);
    let _ = std::fs::remove_dir_all(&d);
}

/// A call that is the last thing of `app_main` comes back to the first byte behind it, where `next_fn` begins: RA names the
/// call, not the function after it.
#[test]
fn a_risc_v_return_address_names_the_call_and_not_what_follows_it() {
    let made = elf(243, &[
        Func { name: "app_main", at: 0x4200_4890, size: 0x40, dir: "/p/main", file: "main.c", line: 20 },
        Func { name: "next_fn", at: 0x4200_48d0, size: 0x40, dir: "/p/main", file: "next.c", line: 7 },
    ]);
    let r = report(&RISCV.replace("RA      : 0x420048b4", "RA      : 0x420048d0"), Some(&made));
    assert_eq!(r.frames[1].at, 0x4200_48d0, "the address is shown as it was printed");
    assert_eq!(r.frames[1].words(), "app_main, main.c:20");
    // The pc itself is no return address.
    let r = report(&RISCV.replace("MEPC    : 0x420048b4", "MEPC    : 0x420048d0"), Some(&made));
    assert_eq!(r.frames[0].words(), "next_fn, next.c:7");
}

/// A call through a null pointer: the pc is 0, and the caller is not where it stopped.
#[test]
fn a_pc_of_zero_is_not_replaced_by_the_caller() {
    let r = report(&RISCV.replace("MEPC    : 0x420048b4", "MEPC    : 0x00000000"), Some(&riscv_elf()));
    assert_eq!(r.panic.backtrace, [0, 0x4200_48b4]);
    assert_eq!(r.headline(), "Illegal instruction on core 0, in 0x00000000.");
    let r = report(&XTENSA.replace("Backtrace: 0x400e14ed:0x3ffb5030", "Backtrace: 0x00000000:0x3ffb5030"), Some(&xtensa_elf()));
    assert_eq!(r.headline(), "IllegalInstruction on core 0, in 0x00000000.");
}

/// A watchdog on a chip with two cores prints the core that crashed, and then the other one.
#[test]
fn the_other_core_does_not_take_the_place_of_the_one_that_crashed() {
    let other = "\nCore  1 register dump:\nPC      : 0x400d0802  PS      : 0x00060030\nEXCVADDR: 0x00000001\n\nBacktrace: 0x400d0802:0x3ffb6000 |<-CORRUPTED\n\nELF file SHA256: 0123456789abcdef\n";
    let r = report(&format!("{XTENSA}{other}"), Some(&xtensa_elf()));
    assert_eq!(r.headline(), "IllegalInstruction on core 0, in app_main, main.cpp:36.");
    assert_eq!((r.panic.backtrace.len(), r.panic.regs["PC"], r.panic.regs["EXCVADDR"], r.panic.corrupted), (2, 0x400e_14ed, 0, false));
    assert_eq!(r.panic.elf_sha.as_deref(), Some("0123456789abcdef"), "it stands behind both");
    assert!(r.notes.iter().any(|n| n.contains("registers of the other core")), "{:?}", r.notes);
}

/// Two crashes in one log: the last is read, and nothing of the first is mixed into it.
#[test]
fn of_two_crashes_the_last_is_read_whole() {
    let abort = "\nabort() was called at PC 0x400d0802 on core 1\n\nBacktrace: 0x400d0802:0x3ffb6000\n";
    let r = report(&format!("{XTENSA}{abort}"), Some(&xtensa_elf()));
    assert_eq!(r.headline(), "abort() was called on core 1, in main_task, cpu_start.c:470.");
    assert_eq!((r.panic.regs["PC"], r.panic.regs.get("EXCVADDR")), (0x400d_0802, None));
    assert!(r.notes.iter().any(|n| n.contains("has 2 crashes")), "{:?}", r.notes);
    // One crash in two lines: FreeRTOS says why, and calls abort().
    let one = "***ERROR*** A stack overflow in task main has been detected.\nabort() was called at PC 0x400d0802 on core 0\n\nBacktrace: 0x400d0802:0x3ffb6000\n";
    let p = espidf::read(one).unwrap();
    assert_eq!((p.reason.as_str(), p.core, p.before), ("A stack overflow in task main has been detected", Some(0), 0));
    let lines: Vec<&str> = one.lines().collect();
    assert_eq!(espidf::in_log(&lines).as_deref(), Some(one.trim_end()), "a log keeps the line that says why");
}

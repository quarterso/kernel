//! The page about crashes, held against crashes that others have published with their answer, and against files that are
//! broken on purpose. `tools/check/crash_lines.py` and `crash_real.py` hold it against whole public ELF files.

use std::path::Path;

use kernel::crash::bits::Arch;
use kernel::crash::program::{At, Place, Program};
use kernel::crash::read::{read, Reg};
use kernel::crash::{look, sample, say, Answer, Build};

const ARTICLE_1: &[u8] = include_bytes!("crash/article-1.elf");
const ARTICLE_2: &[u8] = include_bytes!("crash/article-2.elf");
const SAMPLE: &[u8] = include_bytes!("../crash-sample/thermometer.elf");

fn elf(b: &[u8]) -> Program {
    Program::read("a.elf", b.to_vec()).unwrap()
}

fn bits(a: &Answer) -> Vec<&'static str> {
    a.bits.iter().map(|b| b.name).collect()
}

fn ask(text: &str, b: Option<&[u8]>) -> Answer {
    let p = b.map(elf);
    look(&read(text), p.as_ref(), None, &[])
}

fn place(p: &Option<kernel::crash::Spot>) -> String {
    p.as_ref().and_then(|p| p.place.as_ref()).map(Place::text).unwrap_or_default()
}

fn all(a: &Answer) -> String {
    let p = a.pc.iter().chain(&a.lr).flat_map(|s| std::iter::once(&s.means).chain(&s.remarks));
    a.warns.iter().chain(&a.signs).chain(&a.remarks).chain(&a.missing).chain(&a.not).chain(a.addresses.iter().map(|f| &f.text)).chain(p).cloned().collect::<Vec<_>>().join("\n")
}

/// https://interrupt.memfault.com/blog/cortex-m-fault-debug, each of its examples with the place that the article found.
#[test]
fn the_examples_of_the_article() {
    let frame = |r: [&str; 8]| format!("(gdb) p/a *frame\n$1 = {{\n  r0 = {},\n  r1 = {},\n  r2 = {},\n  r3 = {},\n  r12 = {},\n  lr = {},\n  return_address = {},\n  xpsr = {}\n}}\n", r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7]);
    let cfsr = |v: &str| format!("(gdb) p/x *(uint32_t*)0xE000ED28\n$3 = {v}\n");

    // "eXecute Never Fault": the processor was sent to 0xe0000000 from prvQueuePingTask.
    let t = cfsr("0x1") + &frame(["0x0 <g_pfnVectors>", "0x200003c4 <ucHeap+604>", "0x10000000", "0xe0000000", "0x200001b8 <ucHeap+80>", "0x195 <prvQueuePingTask+52>", "0xe0000000", "0x80000000"]);
    let a = ask(&t, Some(ARTICLE_1));
    assert_eq!(bits(&a), ["IACCVIOL"]);
    assert_eq!((place(&a.pc).as_str(), place(&a.lr).as_str()), ("", "prvQueuePingTask, main.c:162"));
    assert!(all(&a).contains("It is outside every section of this ELF. By the Cortex-M address map it is in the system region."), "{}", all(&a));
    assert!(all(&a).contains("The jump that led here is somewhere else"));

    // "Bad Address Read": "0x13a is in trigger_crash (main.c:123)".
    let t = cfsr("0x8200") + "(gdb) svd/x SCB BFAR\nFields in SCB BFAR:\n\tBFAR:  0x0BADCAFE  Bus fault address\n" + &frame(["0x1 <g_pfnVectors+1>", "0x200003c4 <ucHeap+604>", "0x10000000", "0xbadcafe", "0x200001b8 <ucHeap+80>", "0x195 <prvQueuePingTask+52>", "0x13a <trigger_crash+22>", "0x81000000"]);
    let a = ask(&t, Some(ARTICLE_1));
    assert_eq!(bits(&a), ["PRECISERR", "BFARVALID"]);
    assert_eq!(place(&a.pc), "trigger_crash, main.c:123");
    assert_eq!(a.pc.as_ref().unwrap().place.as_ref().unwrap().function, Some(("trigger_crash".into(), 22)));
    assert_eq!(place(&a.lr), "prvQueuePingTask, main.c:162");
    assert_eq!(a.line, "Precise bus fault on a load or store, address 0x0badcafe, in trigger_crash, main.c:123. Build not proven.");
    assert!(all(&a).contains("That call goes to trigger_crash, and pc is in that function."));
    assert!(all(&a).contains("r3 has the same value"));

    // "Coprocessor Fault": the article prints 0x8200 here, left over from the example before, and names the bit NOCP.
    let t = "(gdb) p/x *(uint32_t*)0xE000ED28\n$13 = 0x8200\n(gdb) svd SCB CFSR_UFSR_BFSR_MMFSR\nFields in SCB CFSR_UFSR_BFSR_MMFSR:\n[...]\n\tNOCP:         1  No coprocessor usage fault.\n".to_string();
    let c = read(&t);
    assert!(c.notes.iter().any(|n| n.contains("names NOCP, but that bit is not set in CFSR = 0x00008200")), "{:?}", c.notes);
    let regs = frame(["0xe000ed88", "0x0 <g_pfnVectors>", "0x10000000", "0x0 <g_pfnVectors>", "0x200001b8 <ucHeap+80>", "0x199 <prvQueuePingTask+52>", "0x114 <access_disabled_coprocessor+12>", "0x81000000"]);
    let a = ask(&(cfsr("0x80000") + &regs), Some(ARTICLE_2));
    assert_eq!(bits(&a), ["NOCP"]);
    assert_eq!(a.pc.as_ref().unwrap().place.as_ref().unwrap().function, Some(("access_disabled_coprocessor".into(), 12)));

    // "Imprecise Fault": "0x198 is in prvQueuePingTask (main.c:162)", and it is not the place.
    let regs = |pc: &str| frame(["0x55667788", "0x11223344", "0x10000000", "0x30000000", "0x200001b8 <ucHeap+80>", "0x199 <prvQueuePingTask+52>", pc, "0x81000000"]);
    let a = ask(&(cfsr("0x400") + &regs("0x198 <prvQueuePingTask+52>")), Some(ARTICLE_2));
    assert_eq!(bits(&a), ["IMPRECISERR"]);
    assert_eq!(place(&a.pc), "prvQueuePingTask, main.c:162");
    assert!(a.line == "Imprecise bus fault on a load or store. pc is in prvQueuePingTask, main.c:162. Build not proven.", "{}", a.line);
    assert!(all(&a).contains("Not the faulting instruction."));
    // Made precise: "0xfa is in bad_addr_double_word_write (main.c:92)".
    let a = ask(&(cfsr("0x8200") + &regs("0xfa <bad_addr_double_word_write+10>")), Some(ARTICLE_2));
    assert_eq!(place(&a.pc), "bad_addr_double_word_write, main.c:92");

    // "Fault Entry Exception": the registers could not be saved. The writer was at 0xc0, main.c:68.
    let a = ask("CFSR 0x1000\npc 0xc0", Some(ARTICLE_2));
    assert_eq!(bits(&a), ["STKERR"]);
    assert!(all(&a).contains("This pc may be wrong."));
    assert_eq!(place(&a.pc), "stkerr_from_psp, main.c:68");
    assert_eq!(elf(ARTICLE_2).places(&[0x1a8])[0].text(), "recover_from_task_fault, main.c:181");
}

/// Crashes out of closed issues. Their ELF files are not public, so only the bits and the reading are held against them.
#[test]
fn published_crashes_are_read_as_they_were_explained() {
    // Zephyr issue 39242: a semaphore that was gone. Its address was text.
    let a = ask("[00:00:14.225,128] <err> os: ***** HARD FAULT *****\n[00:00:14.231,018] <err> os:   Fault escalation (see below)\n[00:00:14.237,609] <err> os: ***** BUS FAULT *****\n[00:00:14.243,408] <err> os:   Precise data bus error\n[00:00:14.249,481] <err> os:   BFAR Address: 0x6174626f\n[00:00:14.255,798] <err> os: r0/a1:  0x64656e69  r1/a2:  0x0006a504  r2/a3:  0x6174626f\n[00:00:14.265,045] <err> os: r3/a4:  0x20746f4e r12/ip:  0x000000fe r14/lr:  0x000659d3 \n[00:00:14.274,261] <err> os:  xpsr:  0x21000000\n[00:00:14.279,846] <err> os: Faulting instruction address (r15/pc): 0x000657a6\n", None);
    assert_eq!(bits(&a), ["PRECISERR", "BFARVALID", "FORCED"]);
    assert_eq!((a.pc.as_ref().unwrap().value, a.lr.as_ref().unwrap().value), (0x657a6, 0x659d3));
    assert!(all(&a).contains("are the ASCII text \"obta\""));

    // Zephyr issue 48541: `fsm` was NULL, and a field behind it was read. EXC_RETURN of a Cortex-M33.
    let t = "[00:00:51.155,000] <err> os: ***** BUS FAULT *****\n[00:00:51.155,000] <err> os:   Precise data bus error\n[00:00:51.155,000] <err> os:   BFAR Address: 0xa4\n[00:00:51.155,000] <err> os: r0/a1:  0x00000000  r1/a2:  0x00000008  r2/a3:  0x00000001\n[00:00:51.155,000] <err> os: r3/a4:  0x00000000 r12/ip:  0x00000000 r14/lr:  0x08026bfb\n[00:00:51.155,000] <err> os:  xpsr:  0x61000000\n[00:00:51.155,000] <err> os: r7/v4:  0x2001ad30  r8/v5:  0x00000000  r9/v6:  0x00000000\n[00:00:51.156,000] <err> os: r10/v7: 0x00000000  r11/v8: 0x00000000    psp:  0x2001ad10\n[00:00:51.156,000] <err> os: EXC_RETURN: 0xffffffbc\n[00:00:51.156,000] <err> os: Faulting instruction address (r15/pc): 0x08025d3c\n";
    let a = look(&read(t), None, Some(Arch::V8Main), &[]);
    assert_eq!(bits(&a), ["PRECISERR", "BFARVALID"]);
    assert!(all(&a).contains("a null pointer"));
    assert!(all(&a).contains("the exception frame is on the process stack (PSP). This is the non-secure stack"), "{}", all(&a));
    assert_eq!(read(t).get(Reg::R(11)), Some(0));

    // Zephyr issue 70935, STM32WBA: the stack was too small.
    let a = ask("00> [00:00:13.040,000] <err> os: ***** USAGE FAULT *****\n00> [00:00:13.040,000] <err> os:   Stack overflow (context area not valid)\n00> [00:00:13.040,000] <err> os: Faulting instruction address (r15/pc): 0x080386ba", None);
    assert_eq!(bits(&a), ["STKOF"]);
    assert!(all(&a).contains("This pc may be wrong."));

    // hardwario/sticker-firmware issue 394: memset past the end of the RAM, imprecise.
    let a = ask("***** BUS FAULT *****\n  Imprecise data bus error\nr0/a1:  0x20010000  r1/a2:  0x00000000  r2/a3:  0x20010004\nr3/a4:  0x20010001 r12/ip:  0x00000000 r14/lr:  0x08029459\n xpsr:  0x81000000\nFaulting instruction address (r15/pc): 0x0802cc80\n", None);
    assert_eq!(bits(&a), ["IMPRECISERR"]);

    // Duet3D/RepRapFirmware issue 935: "HardFault invState", a return address was overwritten with 0. BFAR is not valid.
    let t = "Last software reset at 2023-10-29 11:07, reason: HardFault invState, Gcodes spinning, available RAM 4516, slot 2\nSoftware reset code 0x4063 HFSR 0x40000000 CFSR 0x00020000 ICSR 0x00487803 BFAR 0xe000ed38 SP 0x20011fa8 Task NETW Freestk 482 ok\nStack: 000001ae 20032c0a 0000000a 00000000 20032c0a 0009dff9 00000000 600f0000 00000000 00000000\n";
    let a = ask(t, None);
    assert_eq!(bits(&a), ["INVSTATE", "FORCED"]);
    assert_eq!(a.addresses[0].sure, Some(false));
    assert!(!a.line.contains("e000ed38"), "{}", a.line);
    assert_eq!(read(t).stack.len(), 10);

    // PX4 issue 27735: "cfsr 0x00000100 (IBUSERR), pc 0x2fb20542 not a valid code address". The log has two values of sp.
    let t = " r0:0x2001e090 r1:0x2001c6e8  r2:0x2a300110  r3:0x3012fb3d  r4:0x2001e090  r5:0x2001d638 r6:0x2001c6e8 r7:0xc0aaf882\n r8:0x2001d200 r9:0x00000000 r10:0x00000000 r11:0x2001d670 r12:0x2001c640  sp:0x2001c6a0 lr:0x3012fb43 pc:0x2fb20542\n xpsr:0x61000000 basepri:0x000000f0 control:0x00000004\n exe return:0xffffffe9\n cfsr:0x00000100 hfsr:0x00000000  dfsr:0x00000000  mmfsr:0x00000000  bfsr:0x00000000 afsr:0x00000000 abfsr:0x00000000 \n IRQ stack: \n  top:    0x2024ab68\n  sp:     0x2024ab20 Valid\n0x2001c6a4 0x3012fb43\n0x2001c6a0 0x00000001\n0x2001c69c 0x00000002\n";
    let c = read(t);
    assert_eq!((c.get(Reg::Sp), c.get(Reg::ExcReturn)), (Some(0x2001c6a0), Some(0xffffffe9)));
    assert_eq!(c.stack.iter().map(|w| w.value).collect::<Vec<_>>(), [1, 0x3012fb43], "from sp upwards");
    let a = look(&c, None, None, &[]);
    assert_eq!(bits(&a), ["IBUSERR"]);
    assert!(all(&a).contains("This is RAM."));

    // NuttX, the guide "Analyzing Cortex-M Hardfaults": two stacks, and registers in rows of eight.
    let c = read("sp:     10001eb4\nIRQ stack:\n  base: 10001f00\n10001ea0: 1b02d961 1b03f07e 10001eb4 10005ed8 1a0312ab 1b03f600 000000b8 1b02d961\nsp:     10005e50\nUser stack:\n10005e40: 00000000 00000000 00000000 1b02d587 10004900 00000000 005b8d7f 00000000\n10005e60: 1a030f2e 00000000 00000000 00001388 00000000 00000005 10001994 00000000\nR0: ffffffff 00000000 00000016 00000000 00000000 00000000 00000000 00000000\nR8: 100036d8 00000000 00000000 004c4b40 10001370 10005e50 1b02b20b 1b02d596\nxPSR: 41000000 BASEPRI: 00000000 CONTROL: 00000000\nEXC_RETURN: ffffffe9\n");
    assert_eq!((c.get(Reg::Pc), c.get(Reg::Lr), c.get(Reg::Sp), c.get(Reg::R(11))), (Some(0x1b02d596), Some(0x1b02b20b), Some(0x10005e50), Some(0x4c4b40)));
    assert_eq!((c.stack[0].at, c.stack.len()), (Some(0x10005e50), 12));

    // Adafruit_nRF52_Arduino issue 543: a table, with numbers in two halves, and lr from inside the handler.
    let a = ask("0xE000ED28 | CFSR  | 0000 8200 | See next three rows\n0xE000ED28 | MMFSR |        00 | No memory fault\n0xE000ED29 | BFSRb |      82   | Bus access fault, BFARVALID=1 and PRECISERR=1\n0xE000ED2C | HFSR  | 4000 0000 | **FORCED == 1**\n0xE000ED34 | MMAR  | A801 BE40 | Not valid (not mem fault)\n0xE000ED38 | BFAR  | A801 BE40 | Address of the precise data access fault\n   R02 == A801BE2C\nLR R14 == FFFFFFF9\npc R15 == 00000ACA\n  xPSR == 8100000B\n", None);
    assert_eq!(bits(&a), ["PRECISERR", "BFARVALID", "FORCED"]);
    assert!(all(&a).contains("it is r2 + 0x14"));
    assert!(all(&a).contains("lr is an EXC_RETURN. Either"));
}

#[test]
fn nothing_is_guessed_when_a_number_is_not_clear() {
    for (text, why) in [
        ("CFSR = 8200", "8200 can be hexadecimal, 0x00008200, or decimal, 0x00002008"), ("CFSR = 0x8OOO", "a letter O"), ("CFSR = 0x1234567890", "more than eight digits"),
        ("CFSR 0x8200\nCFSR 0x400", "more than one value for CFSR"), ("BFSR = 0x1ff", "has only 8 bits"), ("BFSR 0x82", "MMFSR and UFSR was not found in the text"),
        ("CFSR 0x8200 BFSR 0x00", "BFSR is 0x0 in the text"), ("BFSR = 0x82 (STKERR | BFARVALID)\nCFSR = 0x00008200", "names STKERR"),
    ] {
        let c = read(text);
        assert!(c.notes.iter().any(|n| n.contains(why)), "{text}: {:?}", c.notes);
    }
    assert!(read("CFSR = 8200").regs.is_empty() && read("CFSR = 0x8OOO").regs.is_empty());
    // Two faults in one text: none of the two addresses is called the right one.
    let a = ask("***** BUS FAULT *****\n  Precise data bus error\n  BFAR Address: 0x8e8c1ec\n  BFAR Address: 0x8e8c1f0\n", None);
    assert_eq!(a.addresses[0].sure, None);
    assert!(!a.line.contains("address"), "{}", a.line);
    // A value without its flag is never called an address.
    let a = ask("CFSR 0x400 BFAR 0x20001000 MMFAR 0x20001000", None);
    assert!(a.addresses.iter().all(|f| f.sure == Some(false)));
    let a = ask("BFAR 0x20001000", None);
    assert_eq!(a.addresses[0].sure, None);
    // A bit that does not exist is most often a slip of the hand.
    assert!(all(&ask("CFSR 0x00820000", None)).contains("has bit 23 set"));
    // Bare words, an empty text, and text without sense.
    for t in ["", "\n\n", "hello", "r0 r1 r2 r3", "CFSR", "pc:", "0x", "stack:", "frame:", "sp+0x", "<<<<", "µ ☃ 0x☃", "r99 = 0x1", "[[[[:", "$1 = 0x3"] {
        let c = read(t);
        assert!(c.regs.is_empty() && c.stack.is_empty(), "{t}: {c:?}");
        assert!(!look(&c, Some(&elf(SAMPLE)), None, &[]).line.is_empty());
    }
    assert_eq!(read("sp 0x20000100\n[sp+0x04]: 0x08000077\nSP + 8 = 0x3").stack.iter().map(|w| (w.at.unwrap(), w.value)).collect::<Vec<_>>(), [(0x20000104, 0x08000077), (0x20000108, 3)]);
}

#[test]
fn a_processor_without_fault_registers_is_not_given_any() {
    let a = look(&read("CFSR 0x8200 HFSR 0x40000000 BFAR 0x20 pc 0x08000050 lr 0x08000077"), Some(&elf(SAMPLE)), Some(Arch::V6), &[]);
    assert!(a.bits.is_empty() && a.addresses.is_empty());
    assert!(all(&a).contains("has no CFSR and no HFSR"));
    assert!(all(&a).contains("You selected Cortex-M0, M0+ or M1, but the ELF was built for Cortex-M3, M4 or M7"));
    assert!(a.line.starts_with("Hard fault. This processor does not report the type"));
    // STKOF is no bit of a Cortex-M4.
    assert!(bits(&look(&read("CFSR 0x00100000"), None, Some(Arch::V7), &[])).is_empty());
    assert!(all(&ask("CFSR 0x8200", None)).contains("The processor is unknown"));
}

#[test]
fn the_sample_shows_the_whole_job() {
    let d = std::env::temp_dir().join(format!("kernel-crash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let root = sample::create(&d).unwrap();
    let (file, text) = sample::find(&root).unwrap();
    let (p, text) = (Program::open(&file).unwrap(), std::fs::read_to_string(text.unwrap()).unwrap());
    let c = read(&text);
    assert!(c.notes.is_empty() && c.unused.is_empty(), "{c:?}");
    let a = look(&c, Some(&p), None, &[]);
    assert_eq!(a.line, "Precise bus fault on a load or store, address 0x706d6574, in read_sensor, main.c:26.");
    assert_eq!(a.processor, "Cortex-M3, M4 or M7, from the ELF");
    assert_eq!(place(&a.pc), "read_sensor, main.c:26, inlined into temperature, main.c:34");
    assert_eq!(place(&a.lr), "show_all, main.c:42");
    assert_eq!(a.maybe.iter().map(|s| (s.name.as_str(), s.place.as_ref().unwrap().text())).collect::<Vec<_>>(), [("0x20004ffc", "Reset_Handler, main.c:55".to_string())], "the saved registers on the stack are no calls of their own");
    assert_eq!(a.build, Build::Same);
    assert!(all(&a).contains("are the ASCII text \"temp\", which can happen when a string overwrites a pointer"));
    // The source is found beside the ELF, and the line is the one that the article of the crash is about.
    let l = a.pc.as_ref().unwrap().lines.as_ref().unwrap();
    assert_eq!((l.text[(l.hit - l.first) as usize].trim(), l.newer), ("uint32_t raw = *s->data;", false));

    let r = say::report(&c, &a, Some(&p), &text, "Example");
    let page = quarter_report::page::page(&r);
    assert!(page.contains("<h2>Not checked</h2>") && page[page.find("<h2>Not checked</h2>").unwrap()..].contains("Cortex-M"), "the page names what was not checked");
    for s in ["PRECISERR", "read_sensor", "main.c:26", "Build ID matches", "Possible call stack, not confirmed", "What this does not prove", &p.sha256, &quarter_report::sha256(text.as_bytes()), "DDI 0403E.e", "Cortex-M3, M4 or M7, from the ELF", "Nothing proves that this is the source of this build"] {
        assert!(page.contains(s), "{s} is not on the page");
    }
    assert!(!page.to_lowercase().contains("the cause is") && !page.contains('\u{2014}'));
    assert!(quarter_report::book::book(&r).unwrap().starts_with(b"PK"));
    assert!(say::words(&c, &a, Some(&p)).contains("inlined into temperature"));

    // Edited since: the line may have moved, and that is said.
    std::fs::write(root.join("main.c"), std::fs::read(root.join("main.c")).unwrap()).unwrap();
    std::fs::File::options().write(true).open(root.join("main.c")).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60)).unwrap();
    assert!(look(&c, Some(&p), None, &[]).pc.unwrap().lines.unwrap().newer);
    std::fs::remove_dir_all(d).unwrap();
}

/// With the wrong ELF every name is wrong, so the first line says when nothing proves that it is the right one.
#[test]
fn the_first_line_says_when_the_build_is_not_proven() {
    let regs = "CFSR 0x8200\nBFAR 0x706d6574\npc 0x08000050\nlr 0x08000077";
    let a = ask(regs, Some(SAMPLE));
    assert!(a.build == Build::Unproven && a.line.ends_with("main.c:26. Build not proven."), "{}", a.line);
    let a = ask(&regs.replace("08000077", "08000075"), Some(SAMPLE));
    assert!(a.build == Build::Doubtful && a.line.ends_with(". May be a different build."), "{}", a.line);
    let a = ask(&format!("{regs}\nbuild id 0123456789abcdef"), Some(SAMPLE));
    assert!(a.build == Build::Other && a.line.ends_with(". Different build.") && !a.line.contains("main.c"), "{}", a.line);
    for (text, b) in [(sample::TEXT, Some(SAMPLE)), (regs, None)] {
        let l = ask(text, b).line;
        assert!(!l.to_lowercase().contains("build"), "{l}");
    }
    // And right under it, before anything that names a function.
    let (c, p) = (read(regs), elf(SAMPLE));
    let a = look(&c, Some(&p), None, &[]);
    let page = quarter_report::page::page(&say::report(&c, &a, Some(&p), regs, ""));
    let at = |w: &str| page.find(w).unwrap_or_else(|| panic!("no {w}"));
    assert!(at("Is this the build that crashed? Not proven") < at("Fault status bits set") && at("Nothing proves") < at("Program counter"));
    assert!(say::words(&c, &a, Some(&p)).lines().nth(1).unwrap().contains("Nothing proves"));
}

/// lr after a call that has ended: the caller is not named first and taken back below.
#[test]
fn what_is_known_of_lr_is_not_taken_back_in_the_next_line() {
    // pc in Reset_Handler, and lr behind the call of show_all to temperature.
    let a = ask("CFSR 0x8200 pc 0x08000098 lr 0x08000077", Some(SAMPLE));
    let lr = a.lr.as_ref().unwrap();
    assert!(lr.means.starts_with("lr returns to just after a call to temperature, but pc is not in that function. Most likely that call has already returned, and lr does not show the caller."), "{lr:?}");
    assert!(lr.means.contains("(tail call)") && !lr.means.contains("This is the caller") && lr.remarks.is_empty(), "{lr:?}");
    // The call does go to the function of pc: the old sentence stays.
    let a = ask("CFSR 0x8200 pc 0x08000050 lr 0x08000077", Some(SAMPLE));
    let lr = a.lr.as_ref().unwrap();
    assert!(lr.means.contains("This is the caller, unless") && lr.remarks == ["That call goes to temperature, and pc is in that function."], "{lr:?}");
}

/// Only the valid bit says whether the address register holds the address.
#[test]
fn the_bit_of_a_fault_does_not_promise_an_address() {
    for (text, flag) in [("CFSR 0x00000200\nBFAR 0x20000000", "BFARVALID"), ("CFSR 0x00000002\nMMFAR 0x20000000", "MMARVALID")] {
        let a = ask(text, None);
        assert!(a.bits[0].plain.ends_with(&format!("holds the address only if {flag} is set.")), "{}", a.bits[0].plain);
        assert!(a.addresses[0].sure == Some(false) && a.addresses[0].text.contains(flag));
    }
}

/// The regions are those of the architecture, and say nothing of the chip.
#[test]
fn a_region_is_not_called_memory_of_the_chip() {
    let at = |v: &str, b: Option<&[u8]>| ask(&format!("CFSR 0x8200 BFAR {v} pc 0x08000050"), b).addresses[0].text.clone();
    assert_eq!(at("0x3ffffffc", None), "By the Cortex-M address map it is in the SRAM region. Whether this chip has memory there was not checked.");
    assert!(at("0x706d6574", None).contains("region for external RAM. Whether this chip has memory there was not checked; its four bytes"));
    assert_eq!(at("0x40001000", None), "By the Cortex-M address map it is in the peripheral region.");
    // What the ELF knows is said, and what it does not have too.
    assert!(at("0x3ffffffc", Some(SAMPLE)).contains("No section of this ELF is there, and whether this chip has memory there was not checked"));
    let code = at("0x08000051", Some(SAMPLE));
    assert!(code.contains("in this ELF it is in the code") && !code.contains("not checked"), "{code}");
    // Nothing is taken from an ELF of another build.
    let other = ask("CFSR 0x8200 BFAR 0x08000051 build id 0123456789abcdef", Some(SAMPLE));
    assert!(!other.addresses[0].text.contains("in this ELF it is"), "{}", other.addresses[0].text);
}

/// Typed registers exist nowhere else. A loaded text, a saved one and an empty box are no loss.
#[test]
fn typed_registers_are_not_lost_without_a_question() {
    let mut k = kernel::crash::Kept::default();
    assert!(k.would_lose("CFSR 0x8200") && !k.would_lose("") && !k.would_lose(" \n"));
    k.keep("CFSR 0x8200");
    assert!(!k.would_lose("CFSR 0x8200") && k.would_lose("CFSR 0x8200\npc 0x100") && !k.would_lose(""));
}

/// The sample fits the box: 50 letters in a line.
#[test]
fn no_line_of_the_sample_is_cut() {
    assert!(sample::TEXT.lines().all(|l| l.chars().count() <= 49), "{}", sample::TEXT);
}

/// The saved registers on the stack are no calls. With floating-point registers the frame has 26 words and not 8.
#[test]
fn the_saved_frame_is_left_out_of_the_calls() {
    let regs = "r0 = 0x1 r1 = 0x2 r2 = 0x3 r3 = 0x4 r12 = 0x5 lr = 0x08000077 pc = 0x08000050 xpsr = 0x21000000\nstack: 00000001 00000002 00000003 00000004 00000005 08000077 08000050 21000000";
    let float = " 0800009b".repeat(18);
    let count = |exc: &str| ask(&format!("exc_return = {exc}\n{regs}{float} 0800009b"), Some(SAMPLE)).maybe.len();
    assert_eq!((count("0xffffffe9"), count("0xfffffff9")), (1, 19));
}

#[test]
fn another_build_is_not_passed_off_as_the_right_one() {
    let id = "build id: 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c";
    let regs = "CFSR 0x8200 BFAR 0x706d6574 pc 0x08000050 lr 0x08000077";
    let with = |x: &str| ask(&format!("{regs}\n{x}"), Some(SAMPLE));
    assert_eq!(with(id).build, Build::Same);
    assert_eq!(with("Build ID: 5E1F0C0DE0FA").build, Build::Same);
    assert_eq!(with("").build, Build::Unproven);
    assert!(with("").build_text.contains("Nothing proves"));
    // With a wrong ID no name and no line of this ELF stands in the answer.
    let other = with("build id: 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5d");
    assert_eq!(other.build, Build::Other);
    assert_eq!((place(&other.pc), place(&other.lr)), (String::new(), String::new()));
    assert!(!other.line.contains("main.c"));
    // In the middle of an instruction, in the numbers between functions, and a return address with no call before it.
    let p = elf(ARTICLE_2);
    assert_eq!((p.at(0xfc), p.at(0xfa), p.at(0x100), p.at(0x70), p.at(0x0), p.at(0x4000)), (At::Inside, At::Instruction, At::Constants, At::Code, At::Part(".vectors".into()), At::Nowhere));
    for (regs, why) in [("pc 0xfc", "middle of an instruction"), ("pc 0x100", "constant data between the functions"), ("lr 0x13b", "does not follow a call")] {
        let a = ask(regs, Some(ARTICLE_2));
        assert!(all(&a).contains(why), "{regs}: {}", all(&a));
        assert_eq!(a.build, Build::Doubtful);
    }
    // The vector table, erased flash behind the program, RAM, and 0.
    for (pc, why) in [("0x4", "does not hold code"), ("0x00080000", "erased"), ("0x20000400", "This is RAM"), ("0x0", "a null function pointer")] {
        let a = ask(&format!("pc {pc}"), Some(ARTICLE_2));
        assert!(all(&a).contains(why), "{pc}: {}", all(&a));
        assert_eq!(place(&a.pc), "");
    }
    assert!(all(&ask("CFSR 1 pc 0x114 lr 0xffffffff", Some(ARTICLE_2))).contains("The reset value of lr"));
}

/// GNU ld leaves the functions that it threw out in the debug information at address 0. `gone` is 0x60 bytes long, so it
/// claims the places of `Reset_Handler` and `caller`, and llvm-symbolizer 23 gives lines of gone.c for them.
#[test]
fn a_function_that_was_thrown_out_gives_no_lines() {
    for b in [&include_bytes!("crash/dropped-dwarf2.elf")[..], include_bytes!("crash/dropped-dwarf3.elf"), include_bytes!("crash/dropped-dwarf4.elf"), include_bytes!("crash/dropped-dwarf5.elf")] {
        let v = elf(b).places(&[0x40, 0x44, 0x54, 0x64]);
        assert_eq!(v.iter().map(Place::text).collect::<Vec<_>>(), ["Reset_Handler, dropped.c:21", "Reset_Handler, dropped.c:22", "caller, dropped.c:15", "here, dropped.c:10"]);
        // Two calls on two lines. lr is behind the first one, where the second begins.
        assert_eq!(place(&ask("pc 0x4a lr 0x45", Some(b)).lr), "Reset_Handler, dropped.c:21");
    }
}

/// DDI 0403E.e, B1.5.8: the processor saves no new frame when a handler ends in the wrong way, so the saved pc is the one
/// of the code that the handler had interrupted. ST PM0214, 4.4.11, says that it is the wrong return itself.
#[test]
fn a_wrong_return_from_a_handler_is_not_put_on_the_line_that_was_interrupted() {
    let a = ask("CFSR 0x00040000 HFSR 0x40000000 pc 0x13a lr 0x195", Some(ARTICLE_1));
    assert_eq!(bits(&a), ["INVPC", "FORCED"]);
    assert!(a.line.contains(". pc is in trigger_crash"), "{}", a.line);
    let t = all(&a) + a.bits[0].plain;
    assert!(!t.contains("The faulting instruction") && !t.contains("the bug is in this line"), "{t}");
    assert!(t.contains("that the handler interrupted") && t.contains("DDI 0403E.e") && t.contains("PM0214"), "{t}");
}

/// Without names nobody knows where the instructions begin. That is no sign of another build.
#[test]
fn a_stripped_elf_is_not_called_another_build() {
    let b = &include_bytes!("crash/stripped.elf")[..];
    let a = ask("CFSR 0x8200 BFAR 0x706d6574 pc 0x08000050 lr 0x08000077\nstack: 00000000 0800009b 08000099", Some(b));
    assert_eq!((a.build, a.signs.len()), (Build::Unproven, 0), "{:?}", a.signs);
    assert_eq!(a.maybe.iter().map(|m| m.value).collect::<Vec<_>>(), [0x0800_009b]);
    assert!(all(&a).contains("stripped") && all(&a).contains("cannot be determined for certain"), "{}", all(&a));
    let a = ask("pc 0x08000050 lr 0x08000051", Some(b));
    assert_eq!((a.build, a.signs.len()), (Build::Unproven, 0), "{:?}", a.signs);
}

#[test]
fn several_names_at_one_address_are_told() {
    // The one that is no weak name stands for the code. WDT_Handler is the last in the alphabet.
    let a = ask("pc 0x08000014", Some(include_bytes!("crash/names.elf")));
    let p = a.pc.as_ref().unwrap();
    assert_eq!(p.place.as_ref().unwrap().function, Some(("Default_Handler".into(), 0)));
    assert!(p.remarks.iter().any(|r| r.contains("ADC_Handler") && r.contains("2 more")), "{:?}", p.remarks);
    // Two names with the same right: the one that the debug information has.
    let a = ask("pc 0x50", Some(include_bytes!("crash/dropped-dwarf4.elf")));
    let p = a.pc.as_ref().unwrap();
    assert_eq!(p.place.as_ref().unwrap().function.as_ref().unwrap().0, "caller");
    assert!(p.remarks.iter().any(|r| r.contains("zz_caller")), "{:?}", p.remarks);
}

#[test]
fn what_is_not_certain_is_not_said_as_certain() {
    // An unaligned access to Device memory faults on some chips also without the trap.
    assert!(ask("CFSR 0x01000000", None).bits[0].plain.contains("Device memory"));
    // No Thumb bit: a jump, or a handler that came back with a damaged frame. Nothing when the frame was not saved.
    let a = ask("CFSR 0x00020000 xpsr 0x00000000", None);
    assert!(all(&a).contains("a handler that returned"), "{}", all(&a));
    assert!(!all(&ask("CFSR 0x00001000 xpsr 0x00000000", None)).contains("Thumb bit"));
    // Some chips run from flash in the region for external memory.
    assert!(all(&ask("CFSR 0x8200 pc 0x60002344", None)).contains("Code can run there"));
    assert!(all(&ask("CFSR 0x1 pc 0x40002344", None)).contains("No code is expected there"));
}

/// Segger's commander shows the registers as they are now: https://github.com/openthread/openthread/issues/8336
#[test]
fn registers_from_inside_the_handler_are_not_those_of_the_crash() {
    let a = ask("PC = 00000610, CycleCnt = 819F8993\nSP(R13)= 1FFFFFD8, MSP= 1FFFFFD8, PSP= 20001F38, R14(LR) = FFFFFFF1\nXPSR = 81000003: APSR = Nzcvq, EPSR = 01000000, IPSR = 003 (HardFault)\nCFSR = 00008200", None);
    assert!(a.pc.as_ref().unwrap().means.contains("in the fault handler"), "{:?}", a.pc);
    assert!(all(&a).contains("put \"frame:\" before it"));
}

const WORDS: &str = "080000dc 080000bc 706d6574 00000000 00000000 08000077 08000050 21000000 00000000 00000000 00000000 0800009b 00000000 00000000 00000000 00000000";

/// A handler at -O0 pushes r7 before anybody looks, so the saved registers begin one word further on. Eight words from the
/// stack pointer made the caller the place of the fault.
#[test]
fn the_saved_registers_are_found_behind_words_that_the_handler_pushed() {
    let faults = "CFSR 0x8200 HFSR 0x40000000 BFAR 0x706d6574\n";
    let right = |a: &Answer| assert_eq!((place(&a.pc).as_str(), place(&a.lr).as_str(), a.maybe.len()), ("read_sensor, main.c:26, inlined into temperature, main.c:34", "show_all, main.c:42", 1), "{}", all(a));
    for before in ["", "20004fc8 ", "20004fc8 fffffff9 "] {
        right(&ask(&format!("{faults}EXC_RETURN 0xfffffff9\nframe: {before}{WORDS}"), Some(SAMPLE)));
    }
    // As GDB prints it, with the registers of the handler in the same text. The lr of the handler is the EXC_RETURN.
    let live = "(gdb) info registers\nsp 0x20004fcc 0x20004fcc\nlr 0xfffffff9 -7\npc 0x800008e 0x800008e <Fault_Handler>\nxpsr 0x61000003 1627389955\n";
    let dump = "(gdb) x/16xw $msp\n0x20004fcc:\t0x20004fc8\t0x080000dc\t0x080000bc\t0x706d6574\n0x20004fdc:\t0x00000000\t0x00000000\t0x08000077\t0x08000050\n0x20004fec:\t0x21000000\t0x00000000\t0x00000000\t0x00000000\n0x20004ffc:\t0x0800009b\t0x00000000\t0x00000000\t0x00000000\n";
    let a = ask(&format!("{faults}{live}{dump}"), Some(SAMPLE));
    right(&a);
    assert!(all(&a).contains("EXC_RETURN 0xfffffff9") && !all(&a).contains("in the fault handler") && !all(&a).contains("own registers, not"), "{}", all(&a));
    assert!(a.line.contains(", in read_sensor"), "{}", a.line);
    // All that the guide asks for, typed as the manual of STM32CubeIDE writes it (UM2609, "Debugger Console").
    let guide = "x/5xw 0xE000ED28\n0xe000ed28:\t0x00008200\t0x40000000\t0x00000000\t0x706d6574\n0xe000ed38:\t0x706d6574\np/x $lr\n$1 = 0xfffffff9\n";
    let a = ask(&format!("{guide}{}", dump.replace("(gdb) x/16xw", "x /16xw")), Some(SAMPLE));
    right(&a);
    assert_eq!(a.line, "Precise bus fault on a load or store, address 0x706d6574, in read_sensor, main.c:26. Build not proven.");

    // Eight words, one too early: no place at all. The same for words of the wrong stack, and when two places fit.
    let shifted = WORDS.split(' ').take(7).collect::<Vec<_>>().join(" ");
    for text in [format!("frame: 20004fc8 {shifted}"), format!("{live}frame: 20004fc8 {shifted}"), dump.replace("$msp", "$sp") + "EXC_RETURN 0xfffffffd", format!("frame: {w} {w}", w = WORDS.split(' ').take(8).collect::<Vec<_>>().join(" "))] {
        let a = ask(&format!("{faults}{text}"), Some(SAMPLE));
        assert!(a.pc.is_none() && a.lr.is_none() && !a.line.contains("main.c"), "{text}: {}", a.line);
        assert!(a.warns.iter().any(|w| w.contains("exception frame")), "{:?}", a.warns);
    }
    // After a jump to an even address the Thumb bit in the saved xPSR really is 0.
    let a = ask("CFSR 0x00020000\nframe: 1 2 3 4 5 6 7 8", Some(SAMPLE));
    assert!(a.pc.is_none());
    let a = ask("CFSR 0x00020000\nframe: 00000001 00000002 00000003 00000004 00000005 08000077 08000050 60000000", Some(SAMPLE));
    assert_eq!(place(&a.lr), "show_all, main.c:42");
}

#[test]
fn the_page_says_which_stack_has_the_saved_registers() {
    for (exc, stack) in [("0xfffffff9", "x/16xw $msp"), ("0xfffffffd", "x/16xw $psp")] {
        let a = ask(&format!("CFSR 0x8200\nlr {exc}\npc 0x0800008e\nxpsr 0x61000003"), Some(SAMPLE));
        assert!(all(&a).contains(stack), "{}", all(&a));
        assert!(!all(&a).contains("eight words"), "{}", all(&a));
    }
}

/// Whose EXC_RETURN lr is. Arm DDI 0403E.b, tables B1-8 and B1-9: F1 and E1 return to handler mode, F9, E9, FD and ED to thread
/// mode. B1.4.2: the exception number is 0 in thread mode, and in handler mode the one of the exception that runs.
#[test]
fn an_exc_return_in_lr_is_the_one_of_the_fault_only_when_the_text_proves_it() {
    let exc = |t: &str| read(t).get(Reg::ExcReturn);
    let handler = "The fault came from handler mode, and the exception frame is on the main stack (MSP)";
    // By name, from inside HardFault, and asked of the processor in GDB.
    for t in ["EXC_RETURN 0xfffffffd\nlr 0x08000077", "lr 0xfffffffd\npc 0x0800008e\nxpsr 0x61000003", "(gdb) p/x $lr\n$1 = 0xfffffffd\n"] {
        assert_eq!(exc(t), Some(0xffff_fffd), "{t}");
        assert!(all(&ask(t, None)).contains("the fault came from thread mode"), "{t}");
    }
    // A handler was running: SysTick by xPSR, a saved lr without xPSR, and a frame in a dump, also inside BusFault.
    let frame = |x: &str| format!("frame: 00000001 00000002 00000003 00000004 00000005 fffffffd 08000050 {x}");
    for t in ["lr 0xfffffffd\npc 0x08000050\nxpsr 0x6100000f".to_string(), "stacked_lr 0xfffffffd\nstacked_pc 0x08000050".into(), frame("6100000f"), frame("61000005")] {
        let a = ask(&t, None);
        assert_eq!(exc(&t), None, "{t}");
        assert!(all(&a).contains(handler) && all(&a).contains("own EXC_RETURN is not printed") && !all(&a).contains("thread mode"), "{t}: {}", all(&a));
    }
    // GDB stands in the handler of SysTick: its lr is not the one of a fault.
    assert_eq!(exc("(gdb) p/x $lr\n$1 = 0xfffffffd\n(gdb) p/x $xpsr\n$2 = 0x6100000f\n"), None);
    // Nothing proves it: no xPSR, a number of thread mode beside such an lr, and one that can be the fault handler's own.
    for t in ["lr 0xfffffffd\npc 0x08000050", "stacked_lr 0xfffffffd\nstacked_pc 0x08000050\nstacked_xpsr 0x61000000", "lr 0xfffffffd\npc 0x08000050\nxpsr 0x61000005", "lr 0xfffffffd\nlr 0xfffffff1\npc 0x08000050\nxpsr 0x61000003"] {
        let a = ask(t, None);
        assert_eq!(exc(t), None, "{t}");
        assert!(a.missing.iter().any(|m| m.contains("not printed by name, so the mode and the stack that it came from are not guessed")), "{t}: {}", all(&a));
        assert!(!all(&a).contains("thread mode") && !all(&a).contains(handler), "{t}: {}", all(&a));
    }
}

/// A frame on each stack. The saved lr of an interrupt chose the wrong one of them before.
#[test]
fn with_a_frame_on_both_stacks_the_missing_exc_return_is_asked_for() {
    let (main, process) = ("(gdb) x/8xw $msp\n0x20004fe0: 0x00000001 0x00000002 0x00000003 0x00000004 0x00000005 0xfffffffd 0x08000050 0x6100000f\n", "(gdb) x/8xw $psp\n0x20001fe0: 0x00000001 0x00000002 0x00000003 0x00000004 0x00000005 0x0800009b 0x08000076 0x61000000\n");
    for lr in ["", "LR: 0xFFFFFFFD PSR: 0x6100000F\n"] {
        let a = ask(&format!("CFSR 0x8200\n{lr}{main}{process}"), Some(SAMPLE));
        assert!(a.pc.is_none() && a.lr.is_none() && !a.line.contains("main.c"), "{}", a.line);
        assert!(a.warns.iter().any(|w| w.contains("EXC_RETURN shows which of them belongs to the fault, but it is not printed")), "{:?}", a.warns);
    }
    // With it, the frame is taken from the stack that it names.
    for (exc, pc) in [("0xfffffff1", 0x0800_0050), ("0xfffffffd", 0x0800_0076)] {
        assert_eq!(ask(&format!("CFSR 0x8200\nEXC_RETURN {exc}\n{main}{process}"), Some(SAMPLE)).pc.unwrap().value, pc);
    }
}

/// The handler called a function, and the debugger stands there: lr is an ordinary address then.
#[test]
fn registers_read_in_a_function_of_the_handler_are_not_those_of_the_crash() {
    let a = ask("CFSR 0x8200\nlr 0x08000077\npc 0x08000050\nxpsr 0x61000003", Some(SAMPLE));
    assert!(a.pc.as_ref().unwrap().means.contains("in the fault handler"), "{:?}", a.pc);
    assert!(a.line.contains("load or store. pc is in"), "{}", a.line);
    // Saved registers are believed, whatever the handler was.
    let a = ask("CFSR 0x8200\nstacked_pc = 0x08000050\nstacked_lr = 0x08000077\nxpsr 0x61000003", Some(SAMPLE));
    assert!(a.line.contains("load or store, in read_sensor"), "{}", a.line);
}

#[test]
fn a_function_with_defaults_is_no_fault_handler() {
    use kernel::crash::is_handler;
    for n in ["settings_load_defaults", "set_default_params", "core::default::Default::default", "motor_defaults_init"] {
        assert!(!is_handler(n), "{n}");
    }
    for n in ["HardFault_Handler", "Default_Handler", "DefaultHandler_", "HardFaultTrampoline", "BusFault_Handler", "my_fault_handler_c", "z_arm_hard_fault"] {
        assert!(is_handler(n), "{n}");
    }
}

/// Without the name of the flag nobody knows whether the address counts. QEMU writes it so: target/arm/tcg/m_helper.c.
#[test]
fn an_address_is_not_called_meaningless_when_only_words_name_the_fault() {
    let a = ask("...with CFSR.PRECISERR and BFAR 0x40000000", None);
    assert_eq!((bits(&a), a.addresses[0].sure), (vec!["PRECISERR"], None));
    assert!(a.addresses[0].text.contains("does not show whether"), "{}", a.addresses[0].text);
    assert_eq!(ask("PRECISERR: 1 BFARVALID: 0 BFAR 0x40000000", None).addresses[0].sure, Some(false));
    assert!(all(&ask("pc 0x100", None)).contains("CFSR was not found in the text"));
}

/// INVEP and INVTRAN come when the instruction at the target is fetched: QEMU, m_helper.c, EXCP_PREFETCH_ABORT.
#[test]
fn a_wrong_way_into_secure_code_is_not_put_on_the_place_it_went_to() {
    for v in ["0x1", "0x10"] {
        let a = look(&read(&format!("SFSR {v} pc 0x08000050")), Some(&elf(SAMPLE)), Some(Arch::V8Main), &[]);
        assert!(a.pc.as_ref().unwrap().means.contains("The jump that led here is somewhere else") && a.line.contains(". pc is in"), "{}", a.line);
    }
}

#[test]
fn files_that_are_no_firmware_are_refused_with_the_reason() {
    let no = |b: Vec<u8>| Program::read("x.bin", b).unwrap_err();
    assert!(no(b":10000000".to_vec()).contains("not an ELF file"));
    assert!(no(vec![]).contains("not an ELF file"));
    let with = |at: usize, v: u8| { let mut b = SAMPLE.to_vec(); b[at] = v; b };
    assert!(no(with(4, 2)).contains("64-bit"));
    assert!(no(with(5, 2)).contains("big-endian"));
    assert!(no(with(18, 243)).contains("not for Arm"));
    assert!(no(with(16, 1)).contains("object file"));
    assert!(Program::open(Path::new("/nowhere/x.elf")).unwrap_err().contains("Could not open"));
    assert!(Program::open(&std::env::temp_dir()).unwrap_err().contains("is not a file"));
}

/// Cut off at every length, and with every byte turned into four other ones: an answer or a reason, and never a stop.
#[test]
fn a_damaged_file_never_stops_it() {
    let c = read(sample::TEXT);
    let ask = [0x0800_0050, 0x0800_0076, 0x0800_0000, 0x0800_009a, 0, u32::MAX - 1];
    let mut whole = 0;
    for b in [SAMPLE, include_bytes!("crash/dropped-dwarf5.elf"), include_bytes!("crash/dropped-dwarf2.elf")] {
        let mut parts: Vec<Vec<u8>> = (0..b.len()).step_by(7).map(|n| b[..n].to_vec()).collect();
        for at in 0..b.len() {
            for x in [0x01, 0x80, 0xff, b[at]] {
                let mut d = b.to_vec();
                d[at] ^= x;
                parts.push(d);
            }
        }
        for d in parts {
            if let Ok(p) = Program::read("x.elf", d) {
                p.places(&ask);
                look(&c, Some(&p), None, &[]);
                whole += 1;
            }
        }
    }
    assert!(whole > 10_000, "{whole}");
}

#[test]
fn a_long_text_is_read_in_time() {
    let mut t = String::from("CFSR 0x8200\nsp 0x20000000\n");
    (0..200_000).for_each(|i| t += &format!("0x{:08x}: 0x08000077 0x08000077\n", 0x2000_0000 + 8 * i));
    let begun = std::time::Instant::now();
    let a = ask(&t, Some(SAMPLE));
    assert!(a.more > 1000 && a.maybe.len() == 60);
    assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
}

#[test]
fn what_the_crash_page_could_not_tell_is_not_called_a_file_that_was_not_read() {
    let regs = "CFSR 0x8200\nBFAR 0x706d6574\npc 0x08000050\nlr 0x08000077";
    let c = read(regs);
    let a = look(&c, None, None, &[]);
    let open = say::report(&c, &a, None, regs, "").not_checked();
    assert!(open.iter().any(|o| o.what.starts_with("The processor is unknown")) && open.iter().all(|o| o.kind != "File not read"), "{open:#?}");
}

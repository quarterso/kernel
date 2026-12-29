//! `kernel-cli crash`: from the dump of a board that is not on the desk to the page. The sample is made up
//! (`crash-sample/make.sh`), and its expected calls are worked out by hand from its debug information.

#[path = "jobs_c/common.rs"]
mod common;

use common::Project;

const DUMP: &str = include_str!("../../kernel/crash-sample/crash.txt");
const ELF: &[u8] = include_bytes!("../../kernel/crash-sample/thermometer.elf");
/// A program with functions of the same names, and another build ID.
const OTHER: &[u8] = include_bytes!("../../kernel/crash-sample/release-debug.elf");
const ARTICLE: &[u8] = include_bytes!("../../kernel/tests/crash/article-1.elf");

fn project(name: &str) -> Project {
    let p = Project::new(name, &[("crash.txt", DUMP)]);
    std::fs::write(p.root.join("fw.elf"), ELF).unwrap();
    std::fs::write(p.root.join("other.elf"), OTHER).unwrap();
    std::fs::write(p.root.join("article.elf"), ARTICLE).unwrap();
    p
}

fn has(text: &str, all: &[&str]) {
    for s in all {
        assert!(text.contains(s), "{s} is not in:\n{text}");
    }
}

/// The words of a JSON answer: its exit code and the answer of one row.
fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

fn answer(j: &serde_json::Value, what: &str) -> String {
    let rows = j["rows"].as_array().unwrap();
    rows.iter().find(|r| r["what"] == what).unwrap_or_else(|| panic!("no row {what}: {j}"))["answer"].as_str().unwrap().to_string()
}

#[test]
fn a_dump_goes_to_a_page_with_its_fault_and_its_place() {
    let p = project("crash-page");
    let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "fw.elf", "--to", "page.html"]);
    assert_eq!(code, 0, "{text}");
    has(&text, &["Precise bus fault on a load or store, address 0x706d6574, in read_sensor, main.c:26.", "The build IDs match: 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c", "PRECISERR", "read_sensor, main.c:26, inlined into temperature, main.c:34"]);
    has(&p.read("page.html"), &["read_sensor", "main.c:26", "Build ID matches", "crash.txt", "What this does not prove"]);
    // A page that is there is not written over.
    let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "fw.elf", "--to", "page.html"]);
    assert_eq!(code, 2);
    has(&text, &["page.html is there already"]);
}

/// The other build has a function read_sensor too: naming it would look right and be wrong.
#[test]
fn another_build_is_refused_by_name_and_no_function_is_named() {
    let p = project("crash-other");
    let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "other.elf", "--to", "page.html"]);
    assert_eq!(code, 3);
    for t in [&text, &p.read("page.html")] {
        has(t, &["5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c", "5743e17d29a308e10f2535c673d9c3cc03a896d6"]);
        assert!(!t.contains("read_sensor") && !t.contains("Reset_Handler") && !t.contains("main.c"), "{t}");
    }
    let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "other.elf", "--json"]);
    let j = json(&text);
    assert_eq!((code, j["exit"].as_i64(), answer(&j, "The ELF is the build that crashed").as_str()), (3, Some(3), "FAIL"));
    assert_eq!(answer(&j, "Where the program was"), "Not checked");
}

/// https://interrupt.memfault.com/blog/cortex-m-fault-debug, "Bad Address Read": CFSR 0x8200, BFAR 0x0badcafe, and
/// "0x13a is in trigger_crash (main.c:123)". Expected here: the same function and line, and Not checked, since neither the
/// text nor that ELF proves the build.
#[test]
fn a_published_crash_gets_its_published_line_and_no_pass() {
    let p = project("crash-article");
    p.put("article.txt", "CFSR 0x8200\nBFAR 0x0badcafe\nStacked registers\n r0 = 0x1 r1 = 0x200003c4 r2 = 0x10000000 r3 = 0x0badcafe r12 = 0x200001b8\n lr = 0x195 pc = 0x13a xpsr = 0x81000000\n");
    let (code, text) = p.cli(&["crash", "article.txt", "--elf", "article.elf", "--json"]);
    let j = json(&text);
    assert_eq!((code, j["exit"].as_i64()), (5, Some(5)));
    let place = &j["pc"]["functions"][0];
    assert_eq!((j["pc"]["value"].as_str(), place["function"].as_str()), (Some("0x0000013a"), Some("trigger_crash")));
    assert!(place["line"].as_str().unwrap().ends_with("main.c:123"), "{place}");
    assert_eq!(j["addresses"][0]["value"], "0x0badcafe");
    assert_eq!(answer(&j, "The ELF is the build that crashed"), "Not checked");
}

#[test]
fn without_an_elf_or_without_a_crash_it_is_never_a_pass() {
    let p = project("crash-thin");
    let (code, text) = p.cli(&["crash", "crash.txt"]);
    assert_eq!(code, 5);
    has(&text, &["No ELF was given"]);
    p.put("log.txt", "booted, all is well\ntemp=23.5\n");
    assert_eq!(p.cli(&["crash", "log.txt", "--elf", "fw.elf"]).0, 2);
    // A core dump whose log was cut is said to be cut, and nothing of it is used.
    p.put("cut.txt", "#CD:BEGIN#\n#CD:5a4502000300050000000000\n");
    let (code, text) = p.cli(&["crash", "cut.txt", "--elf", "fw.elf"]);
    assert_eq!(code, 2);
    has(&text, &["the log was cut"]);
    assert_eq!(p.cli(&["crash", "gone.txt", "--elf", "fw.elf"]).0, 2);
}

/// A core dump of Zephyr by its published layout (docs.zephyrproject.org, services/debugging/coredump): a header, the
/// registers r0 to r3, r12, lr, pc, xPSR, sp and r4 to r11, and one block of memory.
fn zephyr(regs: &[u32], from: u32, words: &[u32]) -> Vec<u8> {
    let mut b: Vec<u8> = vec![b'Z', b'E', 2, 0, 3, 0, 5, 0, 0, 0, 0, 0, b'A', 2, 0];
    b.extend(((regs.len() * 4) as u16).to_le_bytes());
    regs.iter().for_each(|r| b.extend(r.to_le_bytes()));
    b.extend([b'M', 1, 0]);
    b.extend(from.to_le_bytes());
    b.extend((from + 4 * words.len() as u32).to_le_bytes());
    words.iter().for_each(|w| b.extend(w.to_le_bytes()));
    b
}

const REGS: [u32; 17] = [0x0800_00dc, 0x0800_00bc, 0x706d_6574, 0, 0, 0x0800_0077, 0x0800_0050, 0x2100_0000, 0x2000_4fd0, 4, 5, 6, 7, 8, 9, 10, 11];
const FRAME: [u32; 12] = [0x0800_00dc, 0x0800_00bc, 0x706d_6574, 0, 0, 0x0800_0077, 0x0800_0050, 0x2100_0000, 0, 0, 0, 0x0800_009b];

/// The bytes of a dump and its log give one answer.
#[test]
fn a_core_dump_is_read_as_bytes_and_as_a_log() {
    let p = project("crash-zephyr");
    let b = zephyr(&REGS, 0x2000_4fd0, &FRAME);
    std::fs::write(p.root.join("dump.bin"), &b).unwrap();
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    p.put("dump.log", &format!("#CD:BEGIN#\n#CD:{hex}\n#CD:END#\n"));
    let of = |f: &str| {
        let (code, text) = p.cli(&["crash", f, "--elf", "fw.elf", "--json"]);
        let j = json(&text);
        (code, j["pc"].clone(), j["rows"].clone())
    };
    let one = of("dump.bin");
    assert_eq!(one, of("dump.log"));
    // It has no build ID and no fault status registers.
    assert_eq!((one.0, one.1["functions"][0]["function"].as_str()), (5, Some("read_sensor")));
}

/// Worked out by hand from the sample's frame table: temperature keeps nothing on the stack, show_all pushes four words, and
/// the word at 0x20004ffc returns to 0x0800009a in Reset_Handler, where the program begins.
#[test]
fn the_call_stack_of_the_sample_is_whole() {
    let p = project("crash-stack");
    let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "fw.elf", "--json"]);
    let j = json(&text);
    assert_eq!((code, answer(&j, "The call stack").as_str()), (0, "PASS"));
    assert_eq!(j["call_stack"]["whole"], true);
    let got: Vec<(&str, &str, &str)> = j["call_stack"]["confirmed"].as_array().unwrap().iter().map(|s| (s["function"].as_str().unwrap(), s["pc"].as_str().unwrap(), s["sp"].as_str().unwrap())).collect();
    assert_eq!(got, [("read_sensor, main.c:26, inlined into temperature, main.c:34", "0x08000050", "0x20004ff0"), ("show_all, main.c:42", "0x08000076", "0x20004ff0"), ("Reset_Handler, main.c:55", "0x0800009a", "0x20005000")]);
    assert_eq!(j["possible_callers"].as_array().unwrap().len(), 0);
}

/// Without the last words of the stack the same dump is no pass, and what is missing is named.
#[test]
fn a_dump_that_is_cut_ends_the_confirmed_calls() {
    let p = project("crash-cut");
    p.put("cut.txt", DUMP.split("  20004ff8").next().unwrap());
    let (code, text) = p.cli(&["crash", "cut.txt", "--elf", "fw.elf"]);
    assert_eq!(code, 5);
    has(&text, &["#1 called from show_all, main.c:42", "is at 0x20004ffc, and the dump does not hold that memory"]);
    assert!(!text.contains("Reset_Handler"), "{text}");
}

/// Newer Zephyr writes the stack pointer of the code, 32 bytes above the registers that the fault saved. The calls are the
/// same, and the build and the kind of fault are still not known.
#[test]
fn a_newer_zephyr_dump_has_its_call_stack() {
    let p = project("crash-newer");
    let mut regs = REGS;
    regs[8] = 0x2000_4ff0;
    std::fs::write(p.root.join("dump.bin"), zephyr(&regs, 0x2000_4fd0, &FRAME)).unwrap();
    let (code, text) = p.cli(&["crash", "dump.bin", "--elf", "fw.elf", "--json"]);
    let j = json(&text);
    assert_eq!((code, answer(&j, "The kind of fault").as_str()), (5, "Not checked"));
    // The calls are whole by this ELF, and nothing in the dump proves the ELF: that is no pass either.
    assert_eq!((answer(&j, "The call stack").as_str(), answer(&j, "Where the program was").as_str()), ("Not checked", "Not checked"));
    assert_eq!(j["call_stack"]["whole"], true);
    assert_eq!(j["call_stack"]["confirmed"].as_array().unwrap().len(), 3);
}

/// A good log: the board printed its build ID at the start and the fault lines before the dump. With the values of CFSR and
/// HFSR, as Zephyr prints them with CONFIG_EXTRA_EXCEPTION_INFO, everything is known.
#[test]
fn a_zephyr_log_with_its_fault_lines_has_an_answer() {
    let p = project("crash-log");
    let mut regs = REGS;
    regs[8] = 0x2000_4ff0;
    let hex: String = zephyr(&regs, 0x2000_4fd0, &FRAME).iter().map(|x| format!("{x:02x}")).collect();
    let log = |pc: &str| format!("*** Booting Zephyr OS ***\nbuild id: 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c\n***** HARD FAULT *****\n  Fault escalation (see below)\n***** BUS FAULT *****\n  Precise data bus error\n  BFAR Address: 0x706d6574\nr0/a1:  0x080000dc  r1/a2:  0x080000bc  r2/a3:  0x706d6574\nr3/a4:  0x00000000 r12/ip:  0x00000000 r14/lr:  0x08000077\n xpsr:  0x21000000\nEXC_RETURN: 0xfffffff9\nCFSR: 0x00008200\nHFSR: 0x40000000\nFaulting instruction address (r15/pc): {pc}\n>>> ZEPHYR FATAL ERROR 25: Unknown error on CPU 0\nCurrent thread: 0x20000a30 (main)\n#CD:BEGIN#\n#CD:{hex}\n#CD:END#\n");
    p.put("good.log", &log("0x08000050"));
    let (code, text) = p.cli(&["crash", "good.log", "--elf", "fw.elf"]);
    has(&text, &["Precise bus fault on a load or store, address 0x706d6574, in read_sensor, main.c:26.", "3 functions confirmed"]);
    assert_eq!(code, 0, "{text}");
    // The lines of another crash: the kind of fault stays open.
    p.put("other.log", &log("0x08000060"));
    let (code, text) = p.cli(&["crash", "other.log", "--elf", "fw.elf"]);
    assert_eq!(code, 5);
    has(&text, &["their pc is 0x08000060, and the pc of the dump is 0x08000050"]);
    assert!(!text.contains("Precise bus fault"), "{text}");
}

/// The log of an ordinary Zephyr build, as a terminal saves it: no values of CFSR and HFSR, colours around each line, and a
/// first line that begins with ZE as the bytes of a dump do. The lines name the fault, and the build ID is in the log.
#[test]
fn an_ordinary_zephyr_log_gets_a_pass() {
    let p = project("crash-plain-log");
    let mut regs = REGS;
    regs[8] = 0x2000_4ff0;
    let hex: String = zephyr(&regs, 0x2000_4fd0, &FRAME).iter().map(|x| format!("{x:02x}")).collect();
    let error = |l: &str| format!("[00:00:14.237,609] \u{1b}[1;31m<err> os: {l}\u{1b}[0m\r\n");
    let mut log = "ZEPHYR sample\r\nbuild id: 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c\r\n".to_string();
    for l in ["***** BUS FAULT *****", "  Precise data bus error", "  BFAR Address: 0x706d6574", "r0/a1:  0x080000dc  r1/a2:  0x080000bc  r2/a3:  0x706d6574", "r3/a4:  0x00000000 r12/ip:  0x00000000 r14/lr:  0x08000077", " xpsr:  0x21000000", "Faulting instruction address (r15/pc): 0x08000050", ">>> ZEPHYR FATAL ERROR 25: Unknown error on CPU 0", "#CD:BEGIN#", &format!("#CD:{hex}"), "#CD:END#"] {
        log += &error(l);
    }
    p.put("plain.log", &log);
    let (code, text) = p.cli(&["crash", "plain.log", "--elf", "fw.elf", "--to", "page.html"]);
    has(&text, &["Precise bus fault on a load or store, address 0x706d6574, in read_sensor, main.c:26.", "3 functions confirmed"]);
    assert_eq!(code, 0, "{text}");
    // That HFSR is not in the log is said on the page.
    has(&p.read("page.html"), &["HFSR was not found in the text"]);
}

/// DIVBYZERO (bit 25 of CFSR) beside PRECISERR: the bits stay set until software clears them, so nobody knows which one is of
/// this crash. That is no pass.
#[test]
fn two_fault_bits_do_not_name_one_fault() {
    let p = project("crash-sticky");
    p.put("two.txt", &DUMP.replace("0x00008200", "0x02008200"));
    let (code, text) = p.cli(&["crash", "two.txt", "--elf", "fw.elf", "--json"]);
    let j = json(&text);
    assert_eq!((code, answer(&j, "The kind of fault").as_str(), answer(&j, "The call stack").as_str()), (5, "Not checked", "PASS"));
}

/// The arguments and locals of each function. By `dwarfdump`, `s` of read_sensor is in r0 at 0x08000050, and `which` of
/// temperature has no place from there on. r0 is 0x080000dc, where the ELF has "temp mC": as a sensor that is data 0x706d6574 and
/// scale 0x00436d20 = 4418848. r4 and r5, which hold count and i of show_all, are not in the text.
#[test]
fn each_confirmed_function_has_its_variables() {
    let p = project("crash-vars");
    let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "fw.elf", "--show", "BOARD.unit", "--show", "BOARD.sensors[2].scale", "--json"]);
    let j = json(&text);
    assert_eq!((code, answer(&j, "Variable BOARD.unit").as_str(), answer(&j, "Variable BOARD.sensors[2].scale").as_str()), (0, "PASS", "PASS"), "{text}");
    assert_eq!((j["variables"][0]["value"].as_str(), j["variables"][1]["value"].as_str()), (Some("\"temp mC\""), Some("12")));
    let calls = &j["call_stack"]["confirmed"];
    let of = |n: usize, name: &str| calls[n]["variables"].as_array().unwrap().iter().find(|v| v["name"] == name).unwrap().clone();
    assert_eq!(of(0, "s")["value"], "0x080000dc <BOARD + 32> -> {data = 0x706d6574, scale = 4418848} (from the ELF)");
    assert_eq!(of(0, "which")["state"], "optimized away");
    assert_eq!((of(1, "count")["state"].clone(), of(1, "count")["value"].clone()), ("not known".into(), serde_json::Value::Null));
    let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "fw.elf", "--to", "page.html"]);
    assert_eq!(code, 0, "{text}");
    has(&text, &["read_sensor: s = 0x080000dc", "scale = 4418848", "optimized away: read_sensor: raw, temperature: which"]);
    has(&p.read("page.html"), &["Arguments and locals at the crash", "4418848", "const sensor *"]);
}

/// A variable that was asked for and is not in the dump is no pass, and neither is one that does not exist or one of another build.
#[test]
fn a_variable_that_is_not_in_the_dump_is_not_checked() {
    let p = project("crash-vars-open");
    for (name, why) in [("shown", "the dump does not hold the memory at 0x20000000"), ("shwn", "there is no variable shwn here"), ("s->data[0]", "the dump does not hold the memory at 0x706d6574")] {
        let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "fw.elf", "--show", name]);
        assert_eq!(code, 5, "{text}");
        has(&text, &[why]);
    }
    let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "other.elf", "--show", "reading"]);
    assert_eq!(code, 3);
    has(&text, &["this ELF is another build"]);
    // A register that lies: the pointer goes to memory that nobody has, and nothing is made up for it.
    p.put("wild.txt", &DUMP.replace("0x080000dc", "0x30000000").replace("080000dc", "30000000"));
    let (_, text) = p.cli(&["crash", "wild.txt", "--elf", "fw.elf"]);
    has(&text, &["s = 0x30000000 -> not in the dump"]);
}

/// A core dump has r4 to r11, so the caller has its values too. show_all keeps count in r4 and i in r5.
#[test]
fn a_core_dump_gives_the_values_of_the_caller() {
    let p = project("crash-vars-core");
    let mut regs = REGS;
    regs[8] = 0x2000_4ff0;
    std::fs::write(p.root.join("dump.bin"), zephyr(&regs, 0x2000_4fd0, &FRAME)).unwrap();
    let (code, text) = p.cli(&["crash", "dump.bin", "--elf", "fw.elf", "--json"]);
    let j = json(&text);
    let vars = j["call_stack"]["confirmed"][1]["variables"].as_array().unwrap();
    let got: Vec<(&str, &str, &str)> = vars.iter().map(|v| (v["name"].as_str().unwrap(), v["type"].as_str().unwrap(), v["value"].as_str().unwrap())).collect();
    assert_eq!((code, got), (5, vec![("count", "unsigned int", "4"), ("i", "unsigned int", "5")]));
}

/// Every task of Zephyr from a core dump that holds the RAM (`tests/crash/tasks/make.py`). With --tasks a list that breaks off is no
/// pass, and without RTOS there is nothing to list.
#[test]
fn a_core_dump_with_the_ram_gives_every_task() {
    let p = project("crash-tasks");
    std::fs::write(p.root.join("zephyr.elf"), include_bytes!("../../kernel/tests/crash/tasks/zephyr.elf")).unwrap();
    let ram = |cut: usize| include_bytes!("../../kernel/tests/crash/tasks/zephyr-ram.bin")[cut..].chunks_exact(4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect::<Vec<u32>>();
    let mut regs = REGS;
    regs[8] = 0x2000_4ff0;
    std::fs::write(p.root.join("dump.bin"), zephyr(&regs, 0x2000_4000, &ram(0))).unwrap();
    let (_, text) = p.cli(&["crash", "dump.bin", "--elf", "zephyr.elf", "--tasks", "--json"]);
    let j = json(&text);
    assert_eq!(answer(&j, "Every task is found"), "Not checked", "the core dump has no build ID: {text}");
    let worker = &j["tasks"]["all"][1];
    assert_eq!((worker["name"].as_str(), worker["state"].as_str(), worker["priority"].as_i64(), worker["stack"]["used"].as_u64(), worker["stack"]["size"].as_u64()), (Some("worker"), Some("waiting"), Some(5), Some(48), Some(256)));
    assert_eq!(worker["call_stack"]["whole"], true);
    let (_, text) = p.cli(&["crash", "dump.bin", "--elf", "zephyr.elf", "--to", "page.html"]);
    has(&text, &["Tasks of Zephyr", "Task worker: waiting, priority 5, stack 48 of 256 bytes in use, at most 128 so far", "switched out in read_sensor"]);
    has(&p.read("page.html"), &["Tasks of Zephyr at the crash", "worker", "Call stacks of the other tasks"]);
    // The first bytes of the RAM, where the list begins, are missing.
    std::fs::write(p.root.join("part.bin"), zephyr(&regs, 0x2000_4100, &ram(0x100))).unwrap();
    let (_, text) = p.cli(&["crash", "part.bin", "--elf", "zephyr.elf", "--tasks"]);
    has(&text, &["list of tasks is not whole", "the dump does not hold the memory at 0x20004008"]);
    let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "fw.elf", "--tasks"]);
    assert_eq!(code, 5);
    has(&text, &["has no task lists of Zephyr or FreeRTOS"]);
}

/// A core that stood in its fault handler, by GDB: `info registers`, the RAM from 0x20004f00 to its end, and the fault registers
/// from 0xe000ed28. It is the crash of the sample, so the answer has to be the same. By hand: the processor saved r0 to xPSR at
/// 0x20004fd0, and the handler had pushed nothing.
#[test]
fn the_registers_of_a_debugger_with_the_ram_give_the_crash() {
    let p = project("crash-ram");
    let regs = "r0 0x0 0\nr1 0x1 1\nr2 0x2 2\nr3 0x3 3\nr4 0x5 5\nr5 0x4 4\nr12 0xc 12\nsp 0x20004fd0 0x20004fd0\nlr 0xfffffff9 4294967289\npc 0x800008e 0x800008e <Fault_Handler>\nxpsr 0x21000003 553648131\nmsp 0x20004fd0 0x20004fd0\npsp 0x20003000 0x20003000\nbuild id 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c\n";
    p.put("regs.txt", regs);
    let bytes = |w: &[u32]| w.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
    let mut ram = vec![0u8; 0xd0];
    ram.extend(bytes(&FRAME));
    std::fs::write(p.root.join("ram.bin"), &ram).unwrap();
    std::fs::write(p.root.join("scb.bin"), bytes(&[0x8200, 0x4000_0000, 8, 0x706d_6574, 0x706d_6574])).unwrap();
    let (code, text) = p.cli(&["crash", "regs.txt", "--elf", "fw.elf", "--ram", "ram.bin@0x20004f00", "--ram", "scb.bin@0xE000ED28", "--to", "page.html"]);
    has(&text, &["Precise bus fault on a load or store, address 0x706d6574, in read_sensor, main.c:26.", "3 functions confirmed", "show_all: count = 5"]);
    assert_eq!(code, 0, "{text}");
    has(&p.read("page.html"), &["those of the fault handler Fault_Handler", "ram.bin", "scb.bin"]);
    // Another address: the registers are not there, and nothing of the handler is shown as the crash.
    let (code, text) = p.cli(&["crash", "regs.txt", "--elf", "fw.elf", "--ram", "ram.bin@0x20000f00", "--ram", "scb.bin@0xe000ed28"]);
    assert_eq!(code, 5, "{text}");
    has(&text, &["does not hold the memory at 0x20004fd0"]);
    for wrong in ["ram.bin", "ram.bin@20004f00", "gone.bin@0x20004f00"] {
        assert_eq!(p.cli(&["crash", "regs.txt", "--elf", "fw.elf", "--ram", wrong]).0, 2, "{wrong}");
    }
}

/// `shown[1]` is at 0x20000004. The file has 42 there, and 7 is 0x100 further on. Without msp in the text both addresses would fit.
#[test]
fn a_variable_from_a_ram_file_passes_only_when_its_address_is_shown() {
    let p = project("crash-ram-show");
    let mut ram = vec![0u8; 0x4fd0];
    (ram[4], ram[0x104]) = (42, 7);
    ram.extend(FRAME.iter().flat_map(|w| w.to_le_bytes()));
    std::fs::write(p.root.join("ram.bin"), &ram).unwrap();
    let text = DUMP.split("Stack\n").next().unwrap();
    p.put("bare.txt", text);
    p.put("msp.txt", &format!("{text}msp = 0x20004fd0\n"));
    for (file, at, want) in [("bare.txt", "0x1fffff00", "Not checked"), ("bare.txt", "0x20000000", "Not checked"), ("msp.txt", "0x1fffff00", "Not checked"), ("crash.txt", "0x20000100", "Not checked"), ("msp.txt", "0x20000000", "PASS"), ("crash.txt", "0x20000000", "PASS")] {
        let (code, text) = p.cli(&["crash", file, "--elf", "fw.elf", "--ram", &format!("ram.bin@{at}"), "--show", "shown[1]", "--json"]);
        assert_eq!((answer(&json(&text), "Variable shown[1]").as_str(), code), (want, if want == "PASS" { 0 } else { 5 }), "{file} {at}: {text}");
    }
    // The file with the stack fits. The one beside it was read 0x100 further on, and nothing in the text shows where. With words of
    // its memory in the text the right one passes.
    std::fs::write(p.root.join("stack.bin"), &ram[0x4f00..]).unwrap();
    std::fs::write(p.root.join("wrong.bin"), [0u32, 7, 9].map(u32::to_le_bytes).concat()).unwrap();
    std::fs::write(p.root.join("good.bin"), [0u32, 42, 5].map(u32::to_le_bytes).concat()).unwrap();
    p.put("words.txt", &format!("{text}msp = 0x20004fd0\n0x20000000:\t0x00000000\t0x0000002a\t0x00000005\n"));
    for (file, data, want) in [("msp.txt", "wrong.bin", "Not checked"), ("words.txt", "good.bin", "PASS")] {
        let (code, text) = p.cli(&["crash", file, "--elf", "fw.elf", "--ram", "stack.bin@0x20004f00", "--ram", &format!("{data}@0x20000000"), "--show", "shown[1]", "--json"]);
        assert_eq!((answer(&json(&text), "Variable shown[1]").as_str(), code), (want, if want == "PASS" { 0 } else { 5 }), "{file} {data}: {text}");
    }
}

/// The sample's crash as CrashCatcher writes it. The layout is said in `crash/crashcatcher.rs`.
const CATCHER: &[u32] = &[0x0003_4363, 0, 0x0800_00dc, 0x0800_00bc, 0x706d_6574, 0, 5, 4, 0, 0, 0, 0, 0, 0, 0, 0x2000_4ff0, 0x0800_0077, 0x0800_0050, 0x2100_0000, 0x2000_4fd0, 0, 3, 0x2000_4ff0, 0x2000_5000, 0, 0, 0, 0x0800_009b, 0xe000_ed28, 0xe000_ed3c, 0x8200, 0x4000_0000, 8, 0x706d_6574, 0x706d_6574];

fn catcher_bytes() -> Vec<u8> {
    CATCHER.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// The same as a log has it: a word on each line, and what else stands before the end of the dump.
fn catcher_log(more: &str) -> String {
    let hex: String = catcher_bytes().chunks(4).map(|w| w.iter().map(|x| format!("{x:02X}")).collect::<String>() + "\r\n").collect();
    format!("**CRASH ENCOUNTERED**\r\nbuild id: 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c\r\n{hex}{more}\r\nEnd of dump\r\n")
}

/// As bytes and as text.
#[test]
fn a_dump_of_crashcatcher_is_read_as_bytes_and_as_text() {
    let p = project("crash-catcher");
    let b = catcher_bytes();
    std::fs::write(p.root.join("dump.bin"), &b).unwrap();
    p.put("dump.log", &catcher_log(""));
    let (code, text) = p.cli(&["crash", "dump.log", "--elf", "fw.elf"]);
    has(&text, &["Precise bus fault on a load or store, address 0x706d6574, in read_sensor, main.c:26.", "3 functions confirmed", "show_all: count = 5"]);
    assert_eq!(code, 0, "{text}");
    // The bytes have no build ID, so nothing proves the ELF.
    let (code, text) = p.cli(&["crash", "dump.bin", "--elf", "fw.elf"]);
    has(&text, &["read_sensor, main.c:26", "show_all: count = 5"]);
    assert_eq!(code, 5, "{text}");
    std::fs::write(p.root.join("cut.bin"), &b[..40]).unwrap();
    let (code, text) = p.cli(&["crash", "cut.bin", "--elf", "fw.elf"]);
    assert_eq!(code, 2);
    has(&text, &["CrashCatcher dump is cut"]);
}

/// AC CE 55 ED at the very end says that the stack of the handler was too small and wrote over the memory below it. Every other
/// row of this dump passes, and without that mark it is exit 0.
#[test]
fn a_dump_of_a_crashcatcher_whose_stack_overflowed_is_no_pass() {
    let p = project("crash-catcher-over");
    p.put("over.log", &catcher_log("ACCE55ED\r\n"));
    let (code, text) = p.cli(&["crash", "over.log", "--elf", "fw.elf", "--show", "BOARD.unit", "--json"]);
    let j = json(&text);
    assert_eq!((code, answer(&j, "Not known").as_str(), answer(&j, "The call stack").as_str()), (5, "Not checked", "PASS"));
    has(&text, &["The stack of CrashCatcher itself has overflowed"]);
}

/// Two crashes in one log. The second dump has the pc 0x08000052, and only the first one is read. CrashCatcher prints the same dump
/// again when it is asked to, and that is no other crash.
#[test]
fn a_second_crashcatcher_dump_is_named_when_it_is_a_different_one() {
    let p = project("crash-catcher-two");
    let a = catcher_log("");
    let b = a.replace("50000008", "52000008");
    assert_ne!(a, b);
    p.put("again.log", &format!("{a}{a}"));
    p.put("two.log", &format!("{a}booted\r\n{b}"));
    let (code, text) = p.cli(&["crash", "again.log", "--elf", "fw.elf"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = p.cli(&["crash", "two.log", "--elf", "fw.elf", "--json"]);
    let j = json(&text);
    assert_eq!((code, answer(&j, "The other core dumps").as_str(), answer(&j, "Where the program was").as_str()), (5, "Not checked", "PASS"));
    has(&text, &["the file holds 1 more, and only the first one was read"]);
}

/// One byte of the ELF makes its fields bit fields, as said in `crash/vars.rs`. BOARD is a constant, so its value is read from the
/// ELF: whole in the good one, and in the other one no field of it is read.
#[test]
fn a_struct_whose_bit_fields_are_not_read_is_not_checked() {
    let p = project("crash-bit-fields");
    let mut elf = ELF.to_vec();
    let at = (0..elf.len() - 4).find(|i| elf[*i..*i + 4] == [0x3b, 0x0b, 0x38, 0x0b]).unwrap();
    elf[at] = 0x0d;
    std::fs::write(p.root.join("bits.elf"), &elf).unwrap();
    for (elf, exit, want) in [("fw.elf", 0, "PASS"), ("bits.elf", 5, "Not checked")] {
        let (code, text) = p.cli(&["crash", "crash.txt", "--elf", elf, "--show", "BOARD", "--json"]);
        assert_eq!((code, answer(&json(&text), "Variable BOARD").as_str()), (exit, want), "{elf}: {text}");
    }
}

/// The flash of the sample up to the end of its program, as a debugger reads it out. The offsets are those that `objdump -h` prints:
/// .vectors 64 bytes at 0x08000000 from 0x238 in the file, .text 92 at 0x08000040 from 0x1b4, .rodata 40 at 0x080000bc from 0x210.
fn flash() -> Vec<u8> {
    let mut b = vec![0xff; 0xe4];
    for (at, from, n) in [(0, 0x238, 64), (0x40, 0x1b4, 92), (0xbc, 0x210, 40)] {
        b[at..at + n].copy_from_slice(&ELF[from..from + n]);
    }
    b
}

/// Most projects print no build ID. The same crash without that line ends in "not proven", and the program memory of the chip proves
/// the build. With another program on the chip the ELF is refused, and with a part of it nothing is proven.
#[test]
fn the_program_memory_proves_a_build_without_an_id() {
    let p = project("crash-flash");
    let text: String = DUMP.lines().filter(|l| !l.to_lowercase().contains("build id")).map(|l| format!("{l}\n")).collect();
    assert_ne!(text.lines().count(), DUMP.lines().count(), "the sample has a line with the ID");
    p.put("bare.txt", &text);
    assert_eq!(p.cli(&["crash", "bare.txt", "--elf", "fw.elf"]).0, 5);
    let good = flash();
    let with = |change: &dyn Fn(&mut Vec<u8>), more: &[&str]| {
        let mut b = good.clone();
        change(&mut b);
        std::fs::write(p.root.join("flash.bin"), b).unwrap();
        p.cli(&[&["crash", "bare.txt", "--elf", "fw.elf", "--flash", "flash.bin@0x08000000"][..], more].concat())
    };
    let (code, text) = with(&|_| (), &["--to", "page.html"]);
    assert_eq!(code, 0, "{text}");
    has(&text, &["all 196 bytes that it loads", "in read_sensor, main.c:26.", "3 functions confirmed"]);
    let page = p.read("page.html");
    has(&page, &["Program memory matches", "flash.bin", "unless the chip was programmed again"]);
    assert!(!page.contains("Build ID matches"));
    let (_, text) = with(&|_| (), &["--json"]);
    assert_eq!(json(&text)["build"], "Program memory matches");

    // One bit of the instruction at 0x08000050.
    let (code, text) = with(&|b| b[0x50] ^= 1, &["--json"]);
    let j = json(&text);
    assert_eq!((code, answer(&j, "The ELF is the build that crashed").as_str(), answer(&j, "Where the program was").as_str()), (3, "FAIL", "Not checked"));
    assert!(text.contains("0x08000050") && !text.contains("read_sensor") && !text.contains("main.c"), "{text}");
    // One of the constants, a file that ends before them, and a chip that is protected.
    let open: [(&dyn Fn(&mut Vec<u8>), &str); 3] = [
        (&|b: &mut Vec<u8>| b[0xc0] ^= 1, "the first one at 0x080000c0"),
        (&|b: &mut Vec<u8>| b.truncate(0xbc), "Missing: 0x080000bc up to 0x080000e4"),
        (&|b: &mut Vec<u8>| b.fill(0xff), "protected from being read"),
    ];
    for (change, why) in open {
        let (code, text) = with(change, &[]);
        assert_eq!(code, 5, "{text}");
        has(&text, &[why, "read_sensor"]);
    }
    // What a protected chip gives for a constant is no value of it.
    let (code, text) = with(&|b| b.fill(0xff), &["--show", "BOARD.unit"]);
    assert_eq!(code, 5);
    has(&text, &["by a memory file that nothing ties to this crash"]);
}

/// The build ID of the text matches, and the flash has all of the code. One byte of a constant is different, as after a tool wrote a
/// checksum or settings into the image. By hand: BOARD is at 0x080000bc with sensors of 8 bytes, so sensors[2].scale is at 0x080000d0
/// and has 12, and unit is at 0x080000dc and has "temp mC". 12 ^ 1 = 13.
#[test]
fn a_constant_that_differs_from_the_elf_is_no_pass_and_the_rest_keeps_its_result() {
    let p = project("crash-flash-patched");
    let (unit, scale) = ("BOARD.unit", "BOARD.sensors[2].scale");
    let with = |b: &[u8], at: &str, show: &str| {
        std::fs::write(p.root.join("flash.bin"), b).unwrap();
        let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "fw.elf", "--flash", &format!("flash.bin@{at}"), "--show", show, "--json"]);
        let j = json(&text);
        for row in ["The ELF is the build that crashed", "The kind of fault", "Where the program was", "The call stack"] {
            assert_eq!(answer(&j, row), "PASS", "{row}: {text}");
        }
        (code, answer(&j, &format!("Variable {show}")), text)
    };
    let mut patched = flash();
    patched[0xd0] ^= 1;
    let mut cut = flash();
    cut[0xdc] ^= 1;
    // The file ends inside of the text, so its value would be read from the ELF. The byte that is there is different.
    cut.truncate(0xe2);
    for (b, at, show, want, said) in [
        (&flash()[..], "0x08000000", scale, "PASS", ""),
        (&patched[..], "0x08000000", scale, "Not checked", "13, but at 0x080000d0 the memory that was read out is not the same as the ELF"),
        (&patched[..], "0x08000000", unit, "PASS", "1 byte of the constants is not the same as in this ELF, the first one at 0x080000d0"),
        (&cut[..], "0x08000000", unit, "Not checked", "but at 0x080000dc the memory that was read out is not the same as the ELF"),
        // A file with the constants alone.
        (&patched[0xbc..], "0x080000bc", scale, "Not checked", "the first one at 0x080000d0"),
        (&patched[0xbc..], "0x080000bc", unit, "PASS", "the first one at 0x080000d0"),
    ] {
        let (code, got, text) = with(b, at, show);
        assert_eq!((code, got.as_str()), (if want == "PASS" { 0 } else { 5 }, want), "{at} {show}: {text}");
        has(&text, &[said]);
        assert_eq!(text.contains("of the constants"), !said.is_empty(), "{text}");
    }
    // The page says it too, right below the build.
    std::fs::write(p.root.join("flash.bin"), &patched).unwrap();
    let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "fw.elf", "--flash", "flash.bin@0x08000000", "--to", "page.html"]);
    assert_eq!(code, 0, "{text}");
    has(&p.read("page.html"), &["Build ID matches", "1 byte of the constants is not the same as in this ELF, the first one at 0x080000d0"]);
}

#[test]
fn a_flash_file_that_can_be_compared_with_nothing_is_bad_input() {
    let p = project("crash-flash-bad");
    std::fs::write(p.root.join("flash.bin"), flash()).unwrap();
    let bad: [(&[&str], &str); 3] = [
        (&["--elf", "fw.elf", "--flash", "flash.bin@0x08010000"], "loaded from 0x08000000 up to 0x080000e4"),
        (&["--elf", "fw.elf", "--flash", "flash.bin"], "with its address"),
        (&["--flash", "flash.bin@0x08000000"], "--elf is needed too"),
    ];
    for (args, why) in bad {
        let (code, text) = p.cli(&[&["crash", "crash.txt"][..], args].concat());
        assert_eq!(code, 2, "{args:?}: {text}");
        has(&text, &[why]);
    }
    // The build ID of the text is right, and the chip has another program: no pass, and no build that is surely another one.
    let mut other = flash();
    other[0x50] ^= 1;
    std::fs::write(p.root.join("flash.bin"), other).unwrap();
    let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "fw.elf", "--flash", "flash.bin@0x08000000"]);
    assert_eq!(code, 5, "{text}");
    has(&text, &["0x08000050", "omething in the crash does not fit it"]);
}

/// What a compiler or a programmer makes is no copy of the flash. Compared as it is, it looked like a different build.
#[test]
fn a_flash_file_that_is_no_plain_copy_is_bad_input() {
    let p = project("crash-flash-kind");
    p.put("flash.hex", ":1000000000500020930000088F0000088F000008B7\n:00000001FF\n");
    p.put("flash.srec", "S113000000500020930000088F0000088F000008B3\nS9030000FC\n");
    for (file, why) in [("fw.elf", "dump binary memory flash.bin 0x08000000 0x080000e4"), ("flash.hex", "arm-none-eabi-objcopy -I ihex -O binary flash.hex flash.bin"), ("flash.srec", "arm-none-eabi-objcopy -I srec -O binary flash.srec flash.bin")] {
        let (code, text) = p.cli(&["crash", "crash.txt", "--elf", "fw.elf", "--flash", &format!("{file}@0x08000000")]);
        assert_eq!(code, 2, "{file}: {text}");
        has(&text, &[why]);
        assert!(!text.contains("different build"), "{text}");
    }
    // A program whose first byte is that of ':'. The vector table is at 0x238 in the ELF, and begins with the address of the stack.
    let (mut elf, mut flash) = (ELF.to_vec(), flash());
    (elf[0x238], flash[0]) = (b':', b':');
    std::fs::write(p.root.join("colon.elf"), elf).unwrap();
    std::fs::write(p.root.join("flash.bin"), flash).unwrap();
    let text: String = DUMP.lines().filter(|l| !l.to_lowercase().contains("build id")).map(|l| format!("{l}\n")).collect();
    p.put("bare.txt", &text);
    let (code, text) = p.cli(&["crash", "bare.txt", "--elf", "colon.elf", "--flash", "flash.bin@0x08000000"]);
    assert_eq!(code, 0, "{text}");
}

/// A log with the build ID of the sample, these lines before the dump, and the dump with this number of Zephyr.
fn logged(lines: &str, reason: u8, mut dump: Vec<u8>) -> String {
    dump[8] = reason;
    let hex: String = dump.iter().map(|x| format!("{x:02x}")).collect();
    format!("*** Booting Zephyr OS ***\nbuild id: 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c\n{lines}#CD:BEGIN#\n#CD:{hex}\n#CD:END#\n")
}

/// Zephyr gives one number. In its `fault.c` a data access error is looked at behind an error while the registers were saved, and takes its
/// place. Then the saved registers are old bytes of the stack, so they count only when they fit the program.
#[test]
fn a_number_of_zephyr_proves_a_place_only_with_registers_that_fit() {
    let p = project("crash-frame");
    let with = |reason: u8, change: &[(usize, u32)]| {
        let (mut regs, mut frame) = (REGS, FRAME);
        regs[8] = 0x2000_4ff0;
        for (i, v) in change {
            (regs[*i], frame[*i]) = (*v, *v);
        }
        p.put("dump.log", &logged("", reason, zephyr(&regs, 0x2000_4fd0, &frame)));
        let (code, text) = p.cli(&["crash", "dump.log", "--elf", "fw.elf", "--json"]);
        (code, json(&text))
    };
    for reason in [19, 25] {
        let (code, j) = with(reason, &[]);
        assert_eq!((code, answer(&j, "Where the program was").as_str()), (0, "PASS"), "{j}");
        assert!(j["warnings"].to_string().contains("does not rule out that saving the registers failed"), "{j}");
        // xPSR without its Thumb bit, and an lr that follows an add and no call.
        for (i, v, why) in [(7, 0, "the Thumb bit of the saved xPSR is 0"), (5, 0x0800_0051, "the saved lr 0x08000051 is not a return address")] {
            let (code, j) = with(reason, &[(i, v)]);
            assert_eq!((code, answer(&j, "The kind of fault").as_str(), answer(&j, "Where the program was").as_str(), answer(&j, "The call stack").as_str()), (5, "PASS", "Not checked", "Not checked"), "{j}");
            assert!(j.to_string().contains(why), "{why}: {j}");
            // Neither of the two is said to be a place of the crash, or its caller.
            assert!(["pc", "lr"].iter().all(|r| j[*r]["meaning"].as_str().is_some_and(|m| m.contains("may be wrong"))), "{j}");
        }
    }
    // 35 is the fault that a missing Thumb bit gives.
    let (_, j) = with(35, &[(7, 0x2000_0000)]);
    assert_eq!(answer(&j, "Where the program was"), "PASS", "{j}");
}

/// The number 25 names PRECISERR, bit 9 of CFSR. It is no value of the text, so a file with the fault registers takes its place: CFSR, HFSR,
/// DFSR, MMFAR and BFAR from 0xe000ed28 on. When Zephyr cleared them before the file was read, or they have the bit of a different fault
/// (bit 24, UNALIGNED), the two do not agree, and that is the reason that is given.
#[test]
fn the_fault_registers_of_a_file_count_more_than_the_number_of_zephyr() {
    let p = project("crash-number-scb");
    let mut regs = REGS;
    regs[8] = 0x2000_4ff0;
    p.put("dump.log", &logged("", 25, zephyr(&regs, 0x2000_4fd0, &FRAME)));
    for (scb, exit, want, said) in [
        ([0x8200u32, 0x4000_0000, 8, 0x706d_6574, 0x706d_6574], 0, "PASS", "address 0x706d6574"),
        ([0; 5], 5, "Not checked", "the number 25 of Zephyr, which names PRECISERR, but CFSR in the memory is 0x00000000 and shows no fault bit"),
        ([0x0100_0000, 0x4000_0000, 8, 0, 0], 5, "Not checked", "but CFSR in the memory is 0x01000000 and does not have that bit"),
    ] {
        std::fs::write(p.root.join("scb.bin"), scb.map(u32::to_le_bytes).concat()).unwrap();
        let (code, text) = p.cli(&["crash", "dump.log", "--elf", "fw.elf", "--ram", "scb.bin@0xe000ed28", "--json"]);
        let j = json(&text);
        assert_eq!((code, answer(&j, "The kind of fault").as_str(), answer(&j, "Where the program was").as_str()), (exit, want, "PASS"), "{text}");
        assert_eq!(j["registers"]["CFSR"], format!("{:#010x}", scb[0]), "{text}");
        has(&text, &[said]);
        assert!(!text.contains("more than one value") && !text.contains("in the text and"), "{text}");
        // The page has the same reason as the row.
        assert_eq!(j["warnings"].to_string().contains("the number 25 of Zephyr"), want != "PASS", "{text}");
    }
}

/// The thread `main` ran, and its stack is 0x20004c00 up to 0x20005000 (`tests/crash/tasks/make.py`). The same registers right below the
/// stack of `worker`, which begins at 0x20004400, are not on it.
#[test]
fn registers_outside_of_the_stack_of_the_task_prove_no_place() {
    let p = project("crash-frame-task");
    std::fs::write(p.root.join("zephyr.elf"), include_bytes!("../../kernel/tests/crash/tasks/zephyr.elf")).unwrap();
    let ram: Vec<u32> = include_bytes!("../../kernel/tests/crash/tasks/zephyr-ram.bin").chunks_exact(4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect();
    for (sp, want) in [(0x2000_4ff0u32, "PASS"), (0x2000_4400, "Not checked")] {
        let (mut regs, mut ram) = (REGS, ram.clone());
        regs[8] = sp;
        let from = (sp - 32 - 0x2000_4000) as usize / 4;
        ram[from..from + 8].copy_from_slice(&FRAME[..8]);
        p.put("dump.log", &logged("", 25, zephyr(&regs, 0x2000_4000, &ram)));
        let (_, text) = p.cli(&["crash", "dump.log", "--elf", "zephyr.elf", "--json"]);
        assert_eq!(answer(&json(&text), "Where the program was"), want, "{sp:#x}: {text}");
        assert_eq!(text.contains("outside of the stack of the task main"), want != "PASS", "{text}");
    }
}

/// ARCH_EXCEPT(25) in the code: Zephyr takes the number from the saved r0, and the instruction before pc is an SVC. No bus fault was there.
/// By hand: 0xdf02 is SVC #2, and 0x0800004e lies at 0x1b4 + 0x0e = 0x1c2 in the file.
#[test]
fn a_number_that_the_software_gave_is_no_fault_of_the_processor() {
    let p = project("crash-svc");
    let mut elf = ELF.to_vec();
    elf[0x1c2..0x1c4].copy_from_slice(&0xdf02u16.to_le_bytes());
    std::fs::write(p.root.join("svc.elf"), elf).unwrap();
    let (mut regs, mut frame) = (REGS, FRAME);
    regs[8] = 0x2000_4ff0;
    (regs[0], frame[0]) = (25, 25);
    p.put("dump.log", &logged("", 25, zephyr(&regs, 0x2000_4fd0, &frame)));
    for (elf, code, want) in [("svc.elf", 5, "Not checked"), ("fw.elf", 0, "PASS")] {
        let (got, text) = p.cli(&["crash", "dump.log", "--elf", elf, "--json"]);
        assert_eq!((got, answer(&json(&text), "The kind of fault").as_str()), (code, want), "{text}");
        assert_eq!(text.contains("The software gave the number 25 itself"), want != "PASS", "{text}");
    }
}

/// The stack overflowed into the guard below it: the log names a data access error, and Zephyr gives the number 2. What the fault saved on
/// that stack proves no place, no call and no local. `s` is a local at pc, and BOARD is a constant of the whole program.
#[test]
fn after_a_stack_overflow_nothing_from_that_stack_is_proven() {
    let p = project("crash-overflow");
    let mut regs = REGS;
    regs[8] = 0x2000_4ff0;
    let lines = "***** MPU FAULT *****\n  Data Access Violation\n  MMFAR Address: 0x20004bf8\nr0/a1:  0x080000dc  r1/a2:  0x080000bc  r2/a3:  0x706d6574\nr3/a4:  0x00000000 r12/ip:  0x00000000 r14/lr:  0x08000077\n xpsr:  0x21000000\nFaulting instruction address (r15/pc): 0x08000050\n>>> ZEPHYR FATAL ERROR 2: Stack overflow on CPU 0\n";
    let rows = ["The kind of fault", "Where the program was", "The call stack", "Variable s", "Variable BOARD.unit"];
    for (before, reason, exit, open) in [(lines, 2, 5, "Not checked"), ("", 2, 5, "Not checked"), (lines, 19, 0, "PASS")] {
        p.put("dump.log", &logged(before, reason, zephyr(&regs, 0x2000_4fd0, &FRAME)));
        let (code, text) = p.cli(&["crash", "dump.log", "--elf", "fw.elf", "--show", "s", "--show", "BOARD.unit", "--json"]);
        let j = json(&text);
        assert_eq!((code, rows.map(|r| answer(&j, r))), (exit, ["PASS", open, open, open, "PASS"].map(String::from)), "{reason}: {text}");
        let over = reason == 2;
        assert_eq!(j["summary"].as_str().unwrap().starts_with("Stack overflow, found by Zephyr"), over, "{text}");
        assert_eq!(text.contains("DACCVIOL"), !before.is_empty(), "{text}");
        // The values of the callers are held back with their calls.
        assert_eq!(j["call_stack"]["confirmed"].as_array().unwrap().is_empty(), over, "{text}");
        assert!(!over || text.contains("s is a local variable or an argument there"), "{text}");
    }
}

/// A core dump of Zephyr alone, as it lies in the flash partition: no log, so no fault lines and no build ID. Its header has the number
/// of the fault. By `enum k_fatal_error_reason_arch` in Zephyr's `include/zephyr/arch/arm/arch.h`, which counts from 16 on, 25 is the precise data bus error,
/// as Zephyr's log prints it too: "ZEPHYR FATAL ERROR 25" behind "Precise data bus error". 19 is the data access violation.
#[test]
fn a_core_dump_alone_names_its_fault_by_the_number_of_zephyr() {
    let p = project("crash-reason");
    std::fs::write(p.root.join("flash.bin"), flash()).unwrap();
    let mut regs = REGS;
    regs[8] = 0x2000_4ff0;
    let with = |reason: u8| {
        let mut b = zephyr(&regs, 0x2000_4fd0, &FRAME);
        b[8] = reason;
        std::fs::write(p.root.join("dump.bin"), b).unwrap();
        let (code, text) = p.cli(&["crash", "dump.bin", "--elf", "fw.elf", "--flash", "flash.bin@0x08000000", "--json"]);
        (code, json(&text))
    };
    for (reason, name) in [(25, "PRECISERR"), (19, "DACCVIOL"), (30, "DIVBYZERO"), (36, "UNDEFINSTR")] {
        let (code, j) = with(reason);
        assert_eq!((code, answer(&j, "The kind of fault").as_str(), j["fault"][0]["name"].as_str()), (0, "PASS", Some(name)), "{j}");
        assert!(j["warnings"].to_string().contains(&format!("the number {reason} that Zephyr gave it")), "{j}");
        // It is not a value of the register.
        assert!(j["registers"].get("CFSR").is_none(), "{j}");
    }
    // The software stopped itself: no fault of the processor, and nothing is missing.
    let (code, j) = with(4);
    assert_eq!((code, answer(&j, "The kind of fault").as_str()), (0, "PASS"), "{j}");
    assert!(j["summary"].as_str().unwrap().starts_with("Kernel panic of Zephyr"), "{j}");
    // After an overflow what lies on the stack proves no place.
    let (code, j) = with(2);
    assert_eq!((code, answer(&j, "The kind of fault").as_str(), answer(&j, "Where the program was").as_str(), answer(&j, "The call stack").as_str()), (5, "PASS", "Not checked", "Not checked"), "{j}");
    // A number that names no kind, and one that is not known.
    for reason in [0, 1, 16, 29, 99] {
        let (code, j) = with(reason);
        assert_eq!((code, answer(&j, "The kind of fault").as_str()), (5, "Not checked"), "{reason}: {j}");
    }
}

/// CrashCatcher saves the parts of the memory that a project names. When the program is one of them, the dump alone proves the build.
#[test]
fn a_dump_that_holds_the_program_itself_needs_no_build_id() {
    let p = project("crash-catcher-flash");
    let mut b = catcher_bytes();
    b.extend([0x0800_0000u32, 0x0800_00e4].map(u32::to_le_bytes).concat());
    b.extend(flash());
    std::fs::write(p.root.join("dump.bin"), &b).unwrap();
    let (code, text) = p.cli(&["crash", "dump.bin", "--elf", "fw.elf", "--json"]);
    assert_eq!((code, json(&text)["build"].as_str()), (0, Some("Program memory matches")), "{text}");
}

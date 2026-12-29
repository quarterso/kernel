//! The main stack with its interrupts nested, held against REAL ARM compiler output in tests/stack/gcc-arm (arm-none-eabi-gcc
//! 14.2.1, see stack_gcc_arm.rs). The files have no interrupt handlers, so ordinary functions of them stand in for some.
//!
//! The worst chains, added up by hand from the frames that the compiler wrote in tasks.su and lib.su:
//!   uart_task 8 + fmt 8 + conv 0 = 16        cross_task 16 + lib_work 48 + conv 56 = 120        d5 40 + d6 16 = 56
//!   sensor_task 104 + d2 88 + d3 72 + d4 56 + d5 40 + d6 16 = 376
//! The exception frame: Arm DDI 0403E.b, B1.5.6, PushStack(): "framesize = 0x20", and "framesize = 0x68" with the FP
//! extension in use, so 32 B and 104 B. B1.5.7: "In the worst case, the increase is 4 bytes per exception entry."
//! B1.5.4: only an exception with a higher priority (a lower number) preempts an active one. NMI is -2, HardFault -1.

use std::path::{Path, PathBuf};

use kernel::stack_budget::{self, Graph, Row};

fn dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stack").join(name)
}

fn rows(text: &str) -> Vec<Row> {
    stack_budget::check(&stack_budget::parse(text).unwrap(), Some(&Graph::folder(&dir("gcc-arm")).unwrap()))
}

fn named(rows: &[Row], name: &str) -> Row {
    rows.iter().find(|r| r.rule.task == name).unwrap_or_else(|| panic!("no row {name}")).clone()
}

/// cross_task takes 120 by its frames. An interrupt that comes while it runs adds 32, or 104 with the floating-point registers,
/// and 4 when the stack is not aligned: 120 + 32 = 152 and + 4 = 156; 120 + 104 = 224 and + 4 = 228. Before the frame was
/// counted each of these limits passed.
#[test]
fn a_task_that_an_interrupt_can_stop_is_held_with_its_exception_frame() {
    let task = |limit: u32, fpu: &str| named(&rows(&format!("task c entry cross_task limit {limit} B\nisr tick entry uart_task priority 3\nmsp limit 1 KiB base 0 B {fpu}")), "c");
    let r = task(156, "nofpu");
    assert_eq!((r.word(), r.verdict.value, r.verdict.found.as_str()), ("PASS", Some(152.), "152 B of 156 B"));
    assert_eq!(r.note, "4 B to spare, with an exception frame of 32 B (120 B of 156 B without it)");
    let r = task(151, "nofpu");
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "1 B over, with an exception frame of 32 B (120 B of 151 B without it)"));
    for limit in [152, 155] {
        let r = task(limit, "nofpu");
        assert_eq!(r.word(), "Not checked");
        assert!(r.verdict.answer.why().contains("can add 4 B to the exception frame") && r.note.contains("120 B without an exception frame"), "{}", r.note);
    }
    assert_eq!([223, 224, 227, 228].map(|l| task(l, "fpu").word()), ["FAIL", "Not checked", "Not checked", "PASS"]);
    // Nobody said whether the code uses the floating-point registers: the limit has to hold with them.
    assert_eq!([151, 156, 223, 227, 228].map(|l| task(l, "").word()), ["FAIL", "Not checked", "Not checked", "Not checked", "PASS"]);
    assert!(task(156, "").verdict.answer.why().contains("write fpu or nofpu"));
}

/// plus 40 B may be what the RTOS saves besides the frame, or have it in it: 120 + 40 = 160 in the best case, 120 + 40 + 32 = 192
/// and + 4 = 196 in the worst.
#[test]
fn what_the_rtos_saves_is_not_taken_for_the_exception_frame() {
    let task = |limit: u32| named(&rows(&format!("task c entry cross_task limit {limit} B plus 40 B\nisr tick entry uart_task priority 3\nmsp limit 1 KiB base 0 B nofpu")), "c");
    assert_eq!([159, 160, 191, 192, 196].map(|l| task(l).word()), ["FAIL", "Not checked", "Not checked", "Not checked", "PASS"]);
    assert!(task(191).verdict.answer.why().contains("write plus without that frame"), "{}", task(191).note);
    assert_eq!(task(196).verdict.value, Some(192.));
    // 8 B is less than the smallest frame, so plus cannot have it: 120 + 8 + 32 = 160 in every case, and + 4 = 164.
    let small = |limit: u32| named(&rows(&format!("task c entry cross_task limit {limit} B plus 8 B\nisr tick entry uart_task priority 3\nmsp limit 1 KiB base 0 B nofpu")), "c").word();
    assert_eq!([159, 160, 164].map(small), ["FAIL", "Not checked", "PASS"]);
    // A chain that is not known stays open: dispatch_task has 24 and calls through a pointer, so 24 + 32 = 56 at least.
    let r = named(&rows("task d entry dispatch_task limit 1 KiB\nisr tick entry uart_task priority 3\nmsp limit 1 KiB base 0 B nofpu"), "d");
    assert_eq!((r.word(), r.verdict.found.as_str()), ("Not checked", "at least 56 B"));
}

/// The command names the manual that the numbers are from, and without an isr line it says what it left out.
#[test]
fn the_answer_says_where_the_frame_is_from_or_that_it_is_not_counted() {
    let budget = std::env::temp_dir().join(format!("kernel-stack-frame-{}.txt", std::process::id()));
    let run = |text: &str, json: bool| {
        std::fs::write(&budget, text).unwrap();
        let mut args: Vec<String> = vec!["--ci".into(), dir("gcc-arm").display().to_string(), "--budget".into(), budget.display().to_string()];
        args.extend(json.then(|| "--json".to_string()));
        let (out, err, code) = stack_budget::cli(&args);
        assert!(err.is_empty(), "{err}");
        (out, code)
    };
    let with = "task c entry cross_task limit 156 B\nisr tick entry uart_task priority 3\nmsp limit 1 KiB base 0 B nofpu\n";
    let (out, code) = run(with, false);
    assert!(code == 0 && out.contains("Armv7-M Architecture Reference Manual, Arm DDI 0403E.b, B1.5.6 and B1.5.7"), "{out}");
    let (out, code) = run("task c entry cross_task limit 156 B\n", false);
    assert!(code == 0 && out.contains("120 B of 156 B") && out.contains("there is no isr line, so the exception frame"), "{out}");
    let (out, _) = run(with, true);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(v["exception_frame"].as_str().unwrap().contains("32 B, or 104 B"), "{out}");
    let _ = std::fs::remove_file(&budget);
}

/// Two at priority 3 (16 and 120), one at 1 (56), over sensor_task (376).
const THREE: &str = "isr a entry uart_task priority 3\nisr b entry cross_task priority 3\nisr c entry d5.constprop priority 1\n";

fn three(msp: &str) -> Row {
    let r = rows(&format!("{THREE}msp {msp}"));
    assert_eq!(r.len(), 1);
    named(&r, "main stack")
}

#[test]
fn the_deepest_of_each_priority_and_a_frame_for_each_is_the_hand_sum() {
    // 376 + (120 + 32) + (56 + 32) = 616. The 16 of the second one at priority 3 never lie on top of the 120.
    let r = three("limit 1 KiB base sensor_task nofpu");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(376. + 120. + 32. + 56. + 32.)));
    assert_eq!(r.note, "408 B to spare, with 2 exception frames of 32 B");
    assert_eq!(r.chain, "d5.constprop > d6.constprop (priority 1), on top of cross_task > lib_work > lib.c:conv (priority 3), on top of sensor_task > d2.constprop > d3.constprop > d4.constprop > d5.constprop > d6.constprop");
    assert_eq!((r.rule.entry.as_str(), r.rule.plus), ("d5.constprop on cross_task on sensor_task", 64));
    // With floating-point registers 376 + (120 + 104) + (56 + 104) = 760.
    assert_eq!(three("limit 1 KiB base sensor_task fpu").verdict.value, Some(376. + 120. + 104. + 56. + 104.));
    // A base in bytes: 0 + 240, and 100 + 240.
    assert_eq!(three("limit 1 KiB base 0 B nofpu").verdict.value, Some(240.));
    assert_eq!(three("limit 1 KiB nofpu base 100 B").verdict.value, Some(340.));
}

#[test]
fn a_main_stack_over_its_limit_fails_by_how_much() {
    let r = three("limit 615 B base sensor_task nofpu");
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "1 B over, with 2 exception frames of 32 B"));
    assert_eq!(three("limit 759 B base sensor_task fpu").word(), "FAIL");
}

/// 616, and 2 x 4 for the alignment: 624 is the first limit that holds in the worst case.
#[test]
fn the_word_that_aligns_a_frame_is_not_passed_over() {
    assert_eq!(three("limit 624 B base sensor_task nofpu").word(), "PASS");
    for limit in [616, 623] {
        let r = three(&format!("limit {limit} B base sensor_task nofpu"));
        assert_eq!(r.word(), "Not checked");
        assert!(r.verdict.answer.why().contains("can add 4 B to each exception frame to align the stack, 8 B in all"), "{}", r.note);
    }
    assert_eq!((three("limit 768 B base sensor_task fpu").word(), three("limit 767 B base sensor_task fpu").word()), ("PASS", "Not checked"));
}

/// Without fpu or nofpu the limit has to hold with 104 B as well: 760 + 8 = 768.
#[test]
fn floating_point_that_nobody_ruled_out_is_not_passed_over() {
    assert_eq!(three("limit 768 B base sensor_task").word(), "PASS");
    assert_eq!(three("limit 615 B base sensor_task").word(), "FAIL");
    let r = three("limit 759 B base sensor_task");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("write fpu or nofpu"), "{}", r.note);
}

#[test]
fn what_lies_below_the_interrupts_has_to_be_given() {
    let r = three("limit 64 KiB nofpu");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("write base main on the msp line"), "{}", r.note);
    // 240 without any base is already too much.
    let r = three("limit 239 B nofpu");
    assert_eq!((r.word(), r.verdict.found.as_str()), ("FAIL", "at least 240 B of 239 B"));
}

#[test]
fn what_is_not_known_in_a_handler_is_named_and_never_counted_as_zero() {
    // dispatch_task 24 (a pointer), parser_task > fact 24 (recursion), logger_task 40 > vendor_blob (no figure). Each shares
    // its priority with cross_task, which is deeper in all that is known.
    for (entry, why) in [("dispatch_task", "dispatch_task calls through a function pointer"), ("parser_task", "fact calls itself in a ring"), ("logger_task", "vendor_blob has no stack figure"), ("nobody", "the entry nobody is not in the call graph"), ("conv", "conv is the name of 2 functions")] {
        let text = |limit: &str| format!("isr deep entry cross_task priority 2\nisr x entry {entry} priority 2\nmsp limit {limit} base 0 B nofpu");
        let r = named(&rows(&text("64 KiB")), "main stack");
        assert_eq!(r.word(), "Not checked", "{entry}");
        assert!(r.verdict.answer.why().contains(why), "{entry}: {}", r.note);
        // 120 + 32 = 152 is over 151 whatever the rest is.
        let r = named(&rows(&text("151 B")), "main stack");
        assert_eq!((r.word(), r.verdict.found.as_str()), ("FAIL", "at least 152 B of 151 B"), "{entry}");
    }
    // The same in the base, and with the figure given it is known: 40 + 100 + 120 + 32 = 292.
    let text = "isr deep entry cross_task priority 2\nmsp limit 1 KiB base logger_task nofpu";
    assert_eq!(named(&rows(text), "main stack").word(), "Not checked");
    let r = named(&rows(&format!("{text}\nassume vendor_blob 100 B")), "main stack");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(292.)));
}

/// c has no priority. Certain are 376 + 120 + 32 = 528. The most that can nest is c with the deeper one of the two at
/// priority 3, for those two never nest (B1.5.4): 376 + 120 + 56 + 2 x 32 = 616.
#[test]
fn an_interrupt_without_a_priority_is_not_checked_and_a_second_row_has_all_nested() {
    let two = |limit: &str| {
        let r = rows(&format!("{}msp limit {limit} base sensor_task nofpu", THREE.replace("d5.constprop priority 1", "d5.constprop")));
        assert_eq!(r.len(), 2);
        (named(&r, "main stack"), named(&r, "all nested"))
    };
    let (main, all) = two("1 KiB");
    assert_eq!((main.word(), main.verdict.value, all.word(), all.verdict.value), ("Not checked", Some(528.), "PASS", Some(616.)));
    assert!(main.note.starts_with("priority of c unknown: worst case has it nested with the others"), "{}", main.note);
    // The first limit that holds with any priority is 616 + 2 x 4 of alignment.
    assert_eq!((two("624 B").1.word(), two("623 B").1.word()), ("PASS", "Not checked"));
    // Over the limit only if they nest, which nobody can say: Not checked, and exit 5.
    let (main, all) = two("600 B");
    assert_eq!((main.word(), all.word(), all.verdict.found.as_str()), ("Not checked", "Not checked", "if all nest, 616 B of 600 B"));
    assert_eq!(all.note, "that is 16 B over, but the priority of c is unknown, so it is not certain that they nest: write its priority on the isr line");
    assert_eq!((all.verdict.answer.why(), stack_budget::report(&[main, all.clone()]).exit_code()), (all.note.as_str(), 5));
    // 528 is certain, so the main stack fails at 527. The what-if still does not.
    let (main, all) = two("527 B");
    assert_eq!((main.word(), all.word(), stack_budget::report(&[main.clone(), all.clone()]).exit_code()), ("FAIL", "Not checked", 3));
    // What else is not known is said there too: no base, and 120 + 56 + 2 x 32 = 240.
    let r = rows(&format!("{}msp limit 239 B nofpu", THREE.replace("d5.constprop priority 1", "d5.constprop")));
    let all = named(&r, "all nested");
    assert_eq!((all.word(), all.verdict.found.as_str(), stack_budget::report(&r).exit_code()), ("Not checked", "if all nest, at least 240 B of 239 B", 5));
    assert!(all.note.contains("1 B over, but the priority of c is unknown") && all.note.contains("write base main on the msp line"), "{}", all.note);
    // One that is deeper than all the known ones together counts alone: 376 + 32 against 16 + 32.
    let r = rows("isr a entry uart_task priority 1\nisr b entry sensor_task\nmsp limit 1 KiB base 0 B nofpu");
    assert_eq!(named(&r, "main stack").verdict.value, Some(408.));
}

/// tests/stack/build has a SysTick_Handler (16 + 8 = 24).
#[test]
fn a_handler_that_has_no_line_is_said() {
    let mut g = Graph::default();
    ["app.ci", "lib.ci"].iter().for_each(|f| g.add(&std::fs::read_to_string(dir("build").join(f)).unwrap()));
    let ask = |text: &str| named(&stack_budget::check(&stack_budget::parse(text).unwrap(), Some(&g)), "main stack");
    let r = ask("isr other entry empty_task priority 0\nmsp limit 1 KiB base 0 B nofpu");
    assert_eq!(r.word(), "Not checked");
    assert!(r.note.contains("SysTick_Handler is in the call graph and has no isr line"), "{}", r.note);
    // 24 + 32, then 12 + 32 on top of it, and nothing below.
    let r = ask("isr tick entry SysTick_Handler priority 0\nisr other entry empty_task priority -1\nmsp limit 1 KiB base 0 B nofpu");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(100.)));
    let r = ask("msp limit 1 KiB base empty_task nofpu");
    assert!(r.word() == "Not checked" && r.note.contains("there is no isr line"), "{}", r.note);
    // The whole folder has a file that is no call graph, and a handler could stand in it.
    let b = stack_budget::parse("isr tick entry SysTick_Handler priority 0\nmsp limit 1 KiB base 0 B nofpu").unwrap();
    let r = named(&stack_budget::check(&b, Some(&Graph::folder(&dir("build")).unwrap())), "main stack");
    assert!(r.word() == "Not checked" && r.note.contains("not all of the call graph was read: 2 lines"), "{}", r.note);
    // One that another handler calls is counted there, and what ST calls HAL_..._IRQHandler is no handler.
    let mut g = Graph::default();
    let node = |n: &str| format!("node: {{ title: \"{n}\" label: \"{n}\\n8 bytes (static)\" }}\n");
    g.add(&(node("USART1_IRQHandler") + &node("HAL_UART_IRQHandler") + &node("Inner_Handler") + "edge: { sourcename: \"USART1_IRQHandler\" targetname: \"Inner_Handler\" }\n"));
    let b = stack_budget::parse("isr u entry USART1_IRQHandler priority 5\nmsp limit 1 KiB base 0 B nofpu").unwrap();
    assert_eq!((stack_budget::check(&b, Some(&g))[0].word(), stack_budget::check(&b, Some(&g))[0].verdict.value), ("PASS", Some(48.)));
    // No call graph at all.
    let r = &stack_budget::check(&b, None)[0];
    assert!(r.word() == "Not checked" && r.note.contains("-fcallgraph-info=su") && r.verdict.value.is_none(), "{}", r.note);
}

#[test]
fn the_new_lines_are_read_strictly() {
    let p = |t: &str| stack_budget::parse(t).unwrap_err();
    for (text, why) in [
        ("isr a entry f priority 1", "no limit for the main stack"),
        ("isr a entry f priority high\nmsp limit 1 KiB", "line 1: the priority high is not a number from -2"),
        ("isr a entry f priority 256\nmsp limit 1 KiB", "the priority 256 is not"),
        ("isr a entry f priority\nmsp limit 1 KiB", "line 1: write isr NAME entry FUNCTION priority N"),
        ("isr a entry f priority 1\nisr a entry g priority 2\nmsp limit 1 KiB", "line 2: the interrupt a is there twice"),
        ("msp limit 1 KiB\nmsp limit 2 KiB", "line 2: the limit of the main stack (msp) is there twice"),
        ("msp limit 1024", "1024 has no unit"), ("msp limit 1 KiB base", "\"base\" was not expected"), ("msp limit 1 KiB base 12", "12 has no unit"),
        ("msp limit 1 KiB fpu nofpu", "\"nofpu\" was not expected"), ("msp limit 1 KiB plus 4 B", "\"plus\" was not expected"), ("msp 1 KiB", "write task NAME"),
        ("msp limit 99999999999999999999 KiB", "is not a number of bytes"),
    ] {
        assert!(p(text).contains(why), "{text}: {}", p(text));
    }
    // Numbers at the end of the range do not wrap round into a pass, also when they stand in the call graph.
    assert_eq!(three(&format!("limit {max} B base {max} B nofpu", max = u32::MAX)).word(), "FAIL");
    assert!(p(&format!("msp limit 1 KiB base {} B", u64::MAX)).contains("too large"));
    let mut g = Graph::default();
    g.add(&format!("node: {{ title: \"f\" label: \"f\\n{} bytes (static)\" }}\nedge: {{ sourcename: \"f\" targetname: \"g\" }}\nnode: {{ title: \"g\" label: \"g\\n9 bytes (static)\" }}\n", u64::MAX));
    let b = stack_budget::parse("isr f entry f priority 1\nmsp limit 1 KiB base 0 B nofpu").unwrap();
    assert_eq!(stack_budget::check(&b, Some(&g))[0].word(), "Not checked");
}

#[test]
fn kernel_cli_stack_prints_the_rows_of_the_main_stack() {
    let budget = dir("gcc-arm").join("stack-budget.txt");
    let args = |extra: &[&str]| -> Vec<String> { ["--ci", dir("gcc-arm").to_str().unwrap(), "--budget", budget.to_str().unwrap()].iter().chain(extra).map(|s| s.to_string()).collect() };
    let (out, err, code) = stack_budget::cli(&args(&[]));
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert!(out.contains("PASS        main stack    616 B of 1.0 KB: 408 B to spare, with 2 exception frames of 32 B. Worst chain: d5.constprop > d6.constprop (priority 1), on top of "), "{out}");
    assert!(out.contains("Nothing was measured on a running chip."), "{out}");
    let (json, _, _) = stack_budget::cli(&args(&["--json"]));
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let row = v["rows"].as_array().unwrap().iter().find(|r| r["task"] == "main stack").unwrap();
    assert_eq!((row["answer"].as_str(), row["value"].as_f64(), row["limit"].as_u64()), (Some("PASS"), Some(616.), Some(1024)));
    assert!(v["main_stack"].as_str().unwrap().contains("running chip"));
}

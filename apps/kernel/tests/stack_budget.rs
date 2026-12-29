//! A stack budget (stack-budget.txt) held against the compiler's call graph.
//!
//! The call graphs in tests/stack/build are written by hand in the form GCC documents for `-fcallgraph-info=su` (VCG: one
//! node line with "N bytes (static)" and one edge line for each call), because no compiler runs on the machine that wrote
//! them. They are not compiler output. The answers below are added up from them on paper:
//! - uart_loop (40) calls uart_write (32) > hw_put (16), and format_line (120) > itoa (48, in lib.ci; app.ci has itoa with no
//!   figure). Worst chain: 40 + 120 + 48 = 208 B. The other chain is 40 + 32 + 16 = 88 B.
//! - sensor_main (64) calls read_adc (24) > delay (8), and average (96). Worst: 64 + 96 = 160 B.
//! - SysTick_Handler (16) calls tick (8): 24 B. empty_task: 12 B.
//! - fact (32) calls itself. dispatch (48) calls through a pointer. log_it (56) calls memcpy, which has no figure.
//! - big_dyn (64, "dynamic") has a frame known only when it runs; bounded_dyn (64, "dynamic,bounded") does not.
//!   wrapper (8) calls both.
//! - tests/stack/build/deeper/broken.ci is not a call graph and is left out with a note.

use std::path::{Path, PathBuf};

use kernel::stack_budget::{self, Graph, Row};

fn build() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stack/build")
}

fn graph() -> Graph {
    Graph::folder(&build()).unwrap()
}

fn rows(text: &str) -> Vec<Row> {
    stack_budget::check(&stack_budget::parse(text).unwrap(), Some(&graph()))
}

fn one(text: &str) -> Row {
    let mut r = rows(text);
    assert_eq!(r.len(), 1);
    r.remove(0)
}

#[test]
fn the_worst_chain_is_added_up_across_files_and_a_held_task_says_its_margin() {
    let r = one("task uart entry uart_loop limit 512 B");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(208.)));
    assert_eq!(r.chain, "uart_loop > format_line > itoa");
    assert_eq!(r.note, "304 B to spare");
    assert_eq!(r.verdict.found, "208 B of 512 B");
    let m = r.verdict.margin().unwrap();
    assert_eq!(m.amount, 304.);
}

#[test]
fn a_task_over_its_limit_fails_by_how_much() {
    let r = one("task uart entry uart_loop limit 200 B");
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "8 B over"));
    assert_eq!(r.verdict.margin().unwrap().amount, -8.);
}

#[test]
fn a_limit_that_is_met_exactly_passes_with_nothing_to_spare() {
    let r = one("task uart entry uart_loop limit 208 B");
    assert_eq!((r.word(), r.note.as_str()), ("PASS", "0 B to spare"));
    let r = one("task uart entry uart_loop limit 207 B");
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "1 B over"));
}

#[test]
fn what_the_chip_saves_on_the_stack_is_added_to_the_chain() {
    let r = one("task sensor entry sensor_main limit 256 B plus 104 B");
    assert_eq!((r.word(), r.verdict.value), ("FAIL", Some(264.)));
    assert_eq!(r.note, "8 B over, with 104 B saved by the chip or the RTOS");
    let r = one("task sensor entry sensor_main limit 1 KiB plus 104 B");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(264.)));
    assert!(r.note.starts_with("760 B to spare"), "{}", r.note);
}

#[test]
fn an_interrupt_and_a_task_with_no_calls_are_counted() {
    let rows = rows("task tick entry SysTick_Handler limit 64 B\ntask idle entry empty_task limit 12 B");
    let by = |t: &str| rows.iter().find(|r| r.rule.task == t).unwrap();
    assert_eq!((by("tick").word(), by("tick").verdict.value), ("PASS", Some(24.)));
    assert_eq!((by("idle").word(), by("idle").verdict.value, by("idle").note.as_str()), ("PASS", Some(12.), "0 B to spare"));
}

#[test]
fn the_lightest_chain_is_never_the_one_counted() {
    // Under 88 B the short chain would fit; the long one (208 B) does not.
    assert_eq!(one("task uart entry uart_loop limit 100 B").word(), "FAIL");
}

#[test]
fn recursion_is_not_checked_and_not_called_a_pass() {
    let r = one("task r entry fact limit 1 KiB");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("calls itself in a ring (fact > fact)"), "{}", r.verdict.answer.why());
    assert!(r.verdict.margin().is_none());
}

#[test]
fn a_call_through_a_pointer_is_not_checked() {
    let r = one("task d entry dispatch limit 1 KiB");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("dispatch calls through a function pointer"));
    assert!(r.verdict.answer.why().contains("known takes 48 B of 1.0 KB"), "{}", r.verdict.answer.why());
}

#[test]
fn a_task_over_its_limit_with_only_what_is_known_fails_and_says_at_least() {
    let r = one("task r entry fact limit 16 B");
    assert_eq!((r.word(), r.verdict.found.as_str()), ("FAIL", "at least 32 B of 16 B"));
    assert!(r.note.starts_with("16 B over already"), "{}", r.note);
    let r = one("task d entry dispatch limit 40 B");
    assert_eq!(r.word(), "FAIL");
}

#[test]
fn a_function_with_no_figure_is_not_counted_as_zero_until_one_is_given() {
    let r = one("task l entry log_it limit 1 KiB");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("memcpy has no stack figure") && r.verdict.answer.why().contains("assume memcpy N B"));
    let r = one("task l entry log_it limit 1 KiB\nassume memcpy 80 B");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(136.)));
    let r = one("task l entry log_it limit 130 B\nassume memcpy 80 B");
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "6 B over"));
}

#[test]
fn a_frame_known_only_when_it_runs_is_not_checked_but_a_bounded_one_is_counted() {
    let r = one("task w entry big_dyn limit 1 KiB");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("big_dyn takes a stack whose size is known only when it runs"));
    let r = one("task b entry bounded_dyn limit 1 KiB");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(64.)));
    // wrapper calls both: the unbounded one makes the whole task Not checked.
    assert_eq!(one("task w entry wrapper limit 1 KiB").word(), "Not checked");
}

#[test]
fn an_entry_that_is_not_in_the_graph_is_not_checked_and_a_missing_graph_never_passes() {
    let r = one("task x entry no_such_function limit 1 KiB");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("no_such_function is not in the call graph (3 files read)"), "{}", r.verdict.answer.why());
    let b = stack_budget::parse("task uart entry uart_loop limit 512 B").unwrap();
    let r = &stack_budget::check(&b, None)[0];
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("-fcallgraph-info=su"));
    let empty = std::env::temp_dir().join("kernel-stack-no-ci-folder");
    std::fs::create_dir_all(&empty).unwrap();
    assert!(Graph::folder(&empty).unwrap_err().contains("There are no .ci files"));
}

#[test]
fn a_damaged_file_is_left_out_with_a_note_and_the_good_ones_still_count() {
    let g = graph();
    assert_eq!(g.files, 3, "app.ci, lib.ci and the one in the folder below");
    assert!(g.notes.iter().any(|n| n.contains("2 lines of a call graph were not understood")), "{:?}", g.notes);
}

#[test]
fn the_budget_file_is_read_strictly() {
    let p = |t: &str| stack_budget::parse(t).unwrap_err();
    assert!(p("task a entry f limit 512").contains("line 1: 512 has no unit"));
    assert!(p("task a entry f limit 5 MB").contains("not a unit"));
    assert!(p("# only a comment\n\n").contains("no task"));
    assert!(p("task a entry f limit 1 KiB\nstack a 5 B").contains("line 2: write task NAME"));
    assert!(p("task a entry f limit 1 KiB\ntask a entry g limit 1 KiB").contains("line 2: the task a is there twice"));
    assert!(p("task a entry f limit 1 KiB plus 4").contains("no unit"));
    assert!(p("task a entry f limit 1 KiB with 4 B").contains("only plus N B can follow"));
    // Every bad line is named, not only the first.
    let e = p("task a entry f limit 1\ntask b entry f limit 1");
    assert!(e.contains("line 1") && e.contains("line 2"), "{e}");
    let b = stack_budget::parse("task a entry f limit 1 KiB # one\ntask b entry g limit 2kB plus 1 KiB\nassume memcpy 8 B").unwrap();
    assert_eq!((b.rules[0].limit, b.rules[1].limit, b.rules[1].plus, b.assume["memcpy"]), (1024, 2000, 1024, 8));
}

#[test]
fn the_shared_report_says_fail_then_not_checked_then_pass_and_gives_the_exit_codes() {
    let all = rows("task ok entry SysTick_Handler limit 64 B\ntask over entry uart_loop limit 100 B\ntask open entry fact limit 1 KiB");
    let words: Vec<&str> = all.iter().map(Row::word).collect();
    assert_eq!(words, ["FAIL", "Not checked", "PASS"]);
    assert_eq!(stack_budget::report(&all).exit_code(), 3);
    let none_failed = rows("task ok entry SysTick_Handler limit 64 B\ntask open entry fact limit 1 KiB");
    assert_eq!(stack_budget::report(&none_failed).exit_code(), 5);
    let clean = rows("task ok entry SysTick_Handler limit 64 B");
    assert_eq!(stack_budget::report(&clean).exit_code(), 0);
}

#[test]
fn kernel_cli_stack_prints_the_page_and_the_exit_code() {
    let dir = std::env::temp_dir().join("kernel-stack-cli");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("stack-budget.txt");
    let args = |extra: &[&str]| -> Vec<String> { ["--ci", build().to_str().unwrap(), "--budget", file.to_str().unwrap()].iter().chain(extra).map(|s| s.to_string()).collect() };
    std::fs::write(&file, "task uart entry uart_loop limit 512 B\ntask irq entry SysTick_Handler limit 64 B\n").unwrap();
    let (out, err, code) = stack_budget::cli(&args(&[]));
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.contains("PASS        uart          208 B of 512 B: 304 B to spare. Worst chain: uart_loop > format_line > itoa."), "{out}");
    std::fs::write(&file, "task uart entry uart_loop limit 100 B\ntask d entry dispatch limit 1 KiB\n").unwrap();
    let (out, _, code) = stack_budget::cli(&args(&[]));
    assert_eq!(code, 3);
    assert!(out.find("FAIL").unwrap() < out.find("Not checked").unwrap(), "{out}");
    let (json, _, code) = stack_budget::cli(&args(&["--json"]));
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!((code, v["exit"].as_i64(), v["rows"][0]["answer"].as_str(), v["rows"][0]["value"].as_f64()), (3, Some(3), Some("FAIL"), Some(208.)));
    // Bad input: exit 2, and the line is named.
    std::fs::write(&file, "task uart entry uart_loop limit 100\n").unwrap();
    let (out, err, code) = stack_budget::cli(&args(&[]));
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(err.contains("line 1"), "{err}");
    assert_eq!(stack_budget::cli(&["--nope".to_string()]).2, 2);
    // A project with a build beside the graph: the window reads it the same way.
    std::fs::write(&file, "task uart entry uart_loop limit 512 B\n").unwrap();
    let _ = std::fs::remove_file(dir.join("firmware.elf"));
    let none = stack_budget::of_project(&dir, &dir.join("firmware.elf")).unwrap().unwrap();
    assert_eq!(none[0].word(), "Not checked", "a folder with no call graph never passes");
    assert!(stack_budget::of_project(&std::env::temp_dir().join("kernel-stack-nothing-here"), Path::new("x.elf")).is_none());
    // One that is there and is no text is not "no budget".
    std::fs::write(&file, b"task uart entry uart_loop limit 512 B \xff\n").unwrap();
    assert!(stack_budget::of_project(&dir, &dir.join("firmware.elf")).unwrap().unwrap_err().contains("cannot be read"));
}

/// `uart` calls something, and the line does not say what: its 16 bytes are not all, so 512 is no pass. `idle` has no such call.
#[test]
fn a_call_whose_target_is_not_read_is_not_left_out_in_silence() {
    let mut g = Graph::default();
    g.add("node: { title: \"uart\" label: \"uart\\nu.c:1:1\\n16 bytes (static)\" }\nnode: { title: \"idle\" label: \"idle\\nu.c:9:1\\n8 bytes (static)\" }\nedge: { sourcename: \"uart\" targetnam }\n");
    let r = stack_budget::check(&stack_budget::parse("task u entry uart limit 512 B\ntask i entry idle limit 512 B\n").unwrap(), Some(&g));
    assert_eq!((r[0].rule.task.as_str(), r[0].word()), ("u", "Not checked"));
    assert!(r[0].note.contains("a call of uart could not be read"), "{}", r[0].note);
    assert_eq!((r[1].rule.task.as_str(), r[1].word()), ("i", "PASS"));
}

/// main_task (100 B) calls big (900 B): 1000 B of 512 B. When the line of the call has lost its caller, the 100 B that are left
/// are no answer.
#[test]
fn a_call_with_no_caller_is_not_checked() {
    let nodes = "graph: { title: \"a.c\"\nnode: { title: \"main_task\" label: \"main_task\\na.c:1:6\\n100 bytes (static)\" }\nnode: { title: \"big\" label: \"big\\na.c:9:6\\n900 bytes (static)\" }\n";
    let held = |edge: &str| {
        let mut g = Graph::default();
        g.add(&format!("{nodes}{edge}\n}}\n"));
        stack_budget::check(&stack_budget::parse("task main entry main_task limit 512 B").unwrap(), Some(&g)).remove(0)
    };
    let r = held("edge: { targetname: \"big\" label: \"a.c:3:5\" }");
    assert_eq!(r.word(), "Not checked", "{r:?}");
    assert!(r.note.contains("1 calls of the call graph name no caller"), "{}", r.note);
    let r = held("edge: { sourcename: \"main_task\" targetname: \"big\" label: \"a.c:3:5\" }");
    assert_eq!((r.word(), r.verdict.value), ("FAIL", Some(1000.)));
    // No call at all is a whole graph too.
    let r = held("");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(100.)));
}

/// One function in two files: 16 B that grow in the one, 32 B that do not in the other. 32 B is not the most it takes.
#[test]
fn a_frame_that_grows_in_one_of_two_files_is_not_checked() {
    let node = |text: &str| format!("node: {{ title: \"work\" label: \"work\\nw.h:1:6\\n{text}\" }}\n");
    let held = |a: &str, b: &str| {
        let mut g = Graph::default();
        g.add(&node(a));
        g.add(&node(b));
        stack_budget::check(&stack_budget::parse("task t entry work limit 512 B").unwrap(), Some(&g)).remove(0)
    };
    for (a, b) in [("16 bytes (dynamic)", "32 bytes (static)"), ("32 bytes (static)", "16 bytes (dynamic)")] {
        let r = held(a, b);
        assert_eq!(r.word(), "Not checked", "{r:?}");
    }
    let r = held("16 bytes (static)", "32 bytes (static)");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(32.)));
}

/// uart_loop 40 > format_line 120 > itoa 48 = 208 B by the compiler, whatever is written for one of them. itoa has a figure in
/// one file and none in the other, so the compiler has 48 B for it.
#[test]
fn an_assume_below_the_figure_of_the_compiler_does_not_count() {
    for low in ["assume itoa 8 B", "assume format_line 0 B", "assume uart_loop 1 B\nassume itoa 47 B"] {
        let r = one(&format!("task uart entry uart_loop limit 200 B\n{low}"));
        assert_eq!((r.word(), r.verdict.value, r.note.as_str()), ("FAIL", Some(208.), "8 B over"), "{low}");
    }
    // The same on the main stack: SysTick_Handler 16 > tick 8 = 24, a frame of 32 and no base: 56 B.
    let r = rows("isr tick entry SysTick_Handler priority 3\nmsp limit 50 B base 0 B nofpu\nassume SysTick_Handler 1 B").into_iter().find(|r| r.rule.task == "main stack").unwrap();
    assert_eq!(r.verdict.value, Some(56.));
    // Two lines for one function: the larger one counts, in either order. 56 + 80 = 136 B.
    for two in ["assume memcpy 80 B\nassume memcpy 8 B", "assume memcpy 8 B\nassume memcpy 80 B"] {
        assert_eq!(one(&format!("task l entry log_it limit 1 KiB\n{two}")).verdict.value, Some(136.), "{two}");
    }
}

/// The compiler gives big_dyn 64 B and more when it runs. A larger number is what a person knows of that; a smaller one is
/// below what is there in any case, and leaves the rest open.
#[test]
fn an_assume_for_a_frame_that_grows_has_to_cover_its_known_part() {
    let r = one("task w entry big_dyn limit 1 KiB\nassume big_dyn 200 B");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(200.)));
    let r = one("task w entry big_dyn limit 1 KiB\nassume big_dyn 8 B");
    assert_eq!((r.word(), r.verdict.value), ("Not checked", Some(64.)));
    assert!(r.verdict.answer.why().contains("known only when it runs"), "{}", r.verdict.answer.why());
}

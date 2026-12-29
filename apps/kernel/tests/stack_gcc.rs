//! Kernel's stack budget held against REAL compiler output, in tests/stack/gcc and tests/stack/gcc-protector.
//!
//! Made by gcc (Ubuntu 15.2.0-16ubuntu1) 15.2.0 on the test computer, x86-64, NOT an ARM target, with
//!   gcc -c -O0 -fno-stack-protector -fcallgraph-info=su -fstack-usage tasks.c   (and lib.c)
//! (the command is in tests/stack/gcc/README-gcc.txt). The frames, as the compiler wrote them in tasks.su and lib.su:
//!   conv 16 (tasks.c), fmt 144, uart_task 48                                   uart_task > fmt > conv:  48 + 144 + 16 = 208
//!   d6 16, d5 64, d4 80, d3 96, d2 112, sensor_task 112                        sensor_task > d2 > d3 > d4 > d5 > d6:
//!                                                                              112 + 112 + 96 + 80 + 64 + 16 = 480
//!   cross_task 32, lib_work 80 (lib.c), conv 16 (lib.c)                        32 + 80 + 16 = 128
//!   fact 48 (calls itself), parser_task 16; dispatch_task 32 (call through a pointer); logger_task 48 (calls vendor_blob,
//!   which no file has); dyn_task 48 "dynamic".
//! gcc-protector (the default of Ubuntu, with the stack protector): conv 80, fmt 144, uart_task 48; each function
//! calls __stack_chk_fail, which has no figure. With assume __stack_chk_fail 8 B it is called from conv, the deepest: 48 + 144 + 80 + 8 = 280.

use std::path::{Path, PathBuf};

use kernel::stack_budget::{self, Graph, Row};

fn dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stack").join(name)
}

fn rows_in(name: &str, text: &str) -> Vec<Row> {
    let g = Graph::folder(&dir(name)).unwrap();
    assert_eq!(g.files, 2, "tasks.ci and lib.ci");
    assert!(g.notes.is_empty(), "every line of real output is understood: {:?}", g.notes);
    stack_budget::check(&stack_budget::parse(text).unwrap(), Some(&g))
}

fn one(text: &str) -> Row {
    let mut r = rows_in("gcc", text);
    assert_eq!(r.len(), 1);
    r.remove(0)
}

#[test]
fn the_su_files_hold_the_figures_the_sums_below_are_made_of() {
    let su = std::fs::read_to_string(dir("gcc").join("tasks.su")).unwrap() + &std::fs::read_to_string(dir("gcc").join("lib.su")).unwrap();
    let figure = |name: &str, file: &str| -> String {
        let l = su.lines().find(|l| l.starts_with(file) && l.split('\t').next().is_some_and(|h| h.ends_with(&format!(":{name}")))).unwrap();
        l.split('\t').nth(1).unwrap().to_string() + " " + l.split('\t').nth(2).unwrap()
    };
    for (name, file, n) in [("conv", "tasks.c", 16), ("fmt", "tasks.c", 144), ("uart_task", "tasks.c", 48), ("d6", "tasks.c", 16), ("d5", "tasks.c", 64), ("d4", "tasks.c", 80), ("d3", "tasks.c", 96), ("d2", "tasks.c", 112), ("sensor_task", "tasks.c", 112), ("cross_task", "tasks.c", 32), ("fact", "tasks.c", 48), ("dispatch_task", "tasks.c", 32), ("logger_task", "tasks.c", 48), ("lib_work", "lib.c", 80), ("conv", "lib.c", 16)] {
        assert_eq!(figure(name, file), format!("{n} static"), "{file} {name}");
    }
    assert_eq!(figure("dyn_task", "tasks.c"), "48 dynamic");
}

#[test]
fn a_chain_of_three_through_static_functions_is_the_hand_sum() {
    let r = one("task uart entry uart_task limit 512 B");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(208.)));
    assert_eq!(r.chain, "uart_task > fmt > tasks.c:conv");
    assert_eq!(r.note, "304 B to spare");
}

#[test]
fn a_deep_chain_is_the_hand_sum_and_the_limit_is_exact() {
    let r = one("task sensor entry sensor_task limit 480 B");
    assert_eq!((r.word(), r.verdict.value, r.note.as_str()), ("PASS", Some(480.), "0 B to spare"));
    assert_eq!(r.chain, "sensor_task > d2 > d3 > d4 > d5 > d6");
    let r = one("task sensor entry sensor_task limit 479 B");
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "1 B over"));
}

#[test]
fn a_call_into_another_file_is_followed_and_the_two_static_conv_are_not_mixed() {
    let r = one("task c entry cross_task limit 1 KiB");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(128.)));
    assert_eq!(r.chain, "cross_task > lib_work > lib.c:conv");
}

#[test]
fn a_name_that_two_files_have_is_not_guessed() {
    let r = one("task x entry conv limit 1 KiB");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("conv is the name of 2 functions (lib.c:conv, tasks.c:conv)"), "{}", r.verdict.answer.why());
    // Written with its file, the entry is the one meant.
    let r = one("task x entry tasks.c:conv limit 1 KiB");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(16.)));
}

#[test]
fn recursion_is_not_checked() {
    let r = one("task parser entry parser_task limit 1 KiB");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("fact calls itself in a ring (fact > fact)"), "{}", r.verdict.answer.why());
}

#[test]
fn a_call_through_a_pointer_is_not_checked() {
    let r = one("task d entry dispatch_task limit 1 KiB");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("dispatch_task calls through a function pointer"), "{}", r.verdict.answer.why());
    assert!(r.verdict.answer.why().contains("known takes 32 B"), "{}", r.verdict.answer.why());
}

#[test]
fn a_frame_known_only_when_it_runs_is_not_checked() {
    let r = one("task dyn entry dyn_task limit 1 KiB");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("dyn_task takes a stack whose size is known only when it runs"), "{}", r.verdict.answer.why());
}

#[test]
fn a_vendor_function_in_no_file_is_not_checked_until_a_figure_is_given() {
    let r = one("task log entry logger_task limit 1 KiB");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("vendor_blob has no stack figure"), "{}", r.verdict.answer.why());
    let r = one("task log entry logger_task limit 1 KiB\nassume vendor_blob 100 B");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(148.)));
}

#[test]
fn the_stack_protector_call_is_an_unknown_and_not_a_zero() {
    let g = |t: &str| stack_budget::check(&stack_budget::parse(t).unwrap(), Some(&Graph::folder(&dir("gcc-protector")).unwrap())).remove(0);
    let r = g("task uart entry uart_task limit 512 B");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("__stack_chk_fail has no stack figure"), "{}", r.verdict.answer.why());
    let r = g("task uart entry uart_task limit 512 B\nassume __stack_chk_fail 8 B");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(280.)));
}

#[test]
fn kernel_cli_reads_the_real_folder_and_ends_with_five_while_something_is_not_known() {
    let file = std::env::temp_dir().join("kernel-stack-gcc-budget.txt");
    std::fs::write(&file, "task uart entry uart_task limit 512 B\ntask sensor entry sensor_task limit 1 KiB\n").unwrap();
    let a: Vec<String> = ["--ci", dir("gcc").to_str().unwrap(), "--budget", file.to_str().unwrap()].iter().map(|s| s.to_string()).collect();
    let (out, err, code) = stack_budget::cli(&a);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.contains("Worst chain: sensor_task > d2 > d3 > d4 > d5 > d6."), "{out}");
    std::fs::write(&file, "task uart entry uart_task limit 512 B\ntask parser entry parser_task limit 1 KiB\n").unwrap();
    assert_eq!(stack_budget::cli(&a).2, 5);
}

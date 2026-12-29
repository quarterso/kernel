//! Kernel's stack budget held against REAL ARM compiler output in tests/stack/gcc-arm.
//!
//! Made by arm-none-eabi-gcc (15:14.2.rel1-1) 14.2.1 20241119, `-mcpu=cortex-m4 -mthumb -Os -fno-optimize-sibling-calls`
//! (the exact command: tests/stack/gcc-arm/README-gcc-arm.txt). Compile only: nothing was linked or run on a chip.
//! The frames, as the compiler wrote them in tasks.su and lib.su (GCC cloned d2..d6 and fmt as .constprop):
//!   uart_task 8 > fmt.constprop 8 > conv 0 (tasks.c)                      8 + 8 + 0 = 16
//!   sensor_task 104 > d2 88 > d3 72 > d4 56 > d5 40 > d6 16               104 + 88 + 72 + 56 + 40 + 16 = 376
//!   cross_task 16 > lib_work 48 > conv 56 (lib.c)                         16 + 48 + 56 = 120
//!   fact 24 (calls itself); dispatch_task 24 (a call through a pointer); logger_task 40 (calls vendor_blob, in no file).
//! A Cortex-M4 without an FPU pushes 8 words (32 B) when an interrupt takes the CPU: that is the `plus 32 B`.

use std::path::{Path, PathBuf};

use kernel::stack_budget::{self, Graph, Row};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stack/gcc-arm")
}

fn one(text: &str) -> Row {
    let g = Graph::folder(&dir()).unwrap();
    assert_eq!(g.files, 2);
    assert!(g.notes.is_empty(), "{:?}", g.notes);
    stack_budget::check(&stack_budget::parse(text).unwrap(), Some(&g)).remove(0)
}

#[test]
fn the_su_files_hold_the_figures() {
    let su = std::fs::read_to_string(dir().join("tasks.su")).unwrap() + &std::fs::read_to_string(dir().join("lib.su")).unwrap();
    let f = |name: &str, file: &str| su.lines().find(|l| l.starts_with(file) && l.split('\t').next().unwrap().ends_with(&format!(":{name}"))).unwrap().split('\t').nth(1).unwrap().to_string();
    for (name, file, n) in [("conv", "tasks.c", "0"), ("conv", "lib.c", "56"), ("d6.constprop", "tasks.c", "16"), ("d5.constprop", "tasks.c", "40"), ("d4.constprop", "tasks.c", "56"), ("d3.constprop", "tasks.c", "72"), ("d2.constprop", "tasks.c", "88"), ("fmt.constprop", "tasks.c", "8"), ("uart_task", "tasks.c", "8"), ("sensor_task", "tasks.c", "104"), ("fact", "tasks.c", "24"), ("dispatch_task", "tasks.c", "24"), ("logger_task", "tasks.c", "40"), ("cross_task", "tasks.c", "16"), ("lib_work", "lib.c", "48")] {
        assert_eq!(f(name, file), n, "{file} {name}");
    }
}

#[test]
fn a_chain_through_the_clones_is_the_hand_sum() {
    let r = one("task uart entry uart_task limit 64 B");
    assert_eq!((r.word(), r.verdict.value), ("PASS", Some(16.)));
    assert_eq!(r.chain, "uart_task > fmt.constprop > tasks.c:conv");
}

#[test]
fn a_deep_chain_with_the_saved_context_is_the_hand_sum_and_the_limit_is_exact() {
    let r = one("task sensor entry sensor_task limit 408 B plus 32 B");
    assert_eq!((r.word(), r.verdict.value, r.note.as_str()), ("PASS", Some(408.), "0 B to spare, with 32 B saved by the chip or the RTOS"));
    assert_eq!(r.chain, "sensor_task > d2.constprop > d3.constprop > d4.constprop > d5.constprop > d6.constprop");
    let r = one("task sensor entry sensor_task limit 407 B plus 32 B");
    assert_eq!((r.word(), r.note.as_str()), ("FAIL", "1 B over, with 32 B saved by the chip or the RTOS"));
    assert_eq!(one("task sensor entry sensor_task limit 376 B").word(), "PASS");
}

#[test]
fn a_call_into_another_file_is_followed() {
    let r = one("task c entry cross_task limit 120 B");
    assert_eq!((r.word(), r.verdict.value, r.chain.as_str()), ("PASS", Some(120.), "cross_task > lib_work > lib.c:conv"));
}

#[test]
fn a_function_clone_can_be_named_by_its_plain_name_in_assume_and_entry() {
    assert_eq!(one("task d entry d2.constprop limit 1 KiB").verdict.value, Some(88. + 72. + 56. + 40. + 16.));
}

#[test]
fn recursion_a_pointer_call_and_a_vendor_function_are_not_checked() {
    let r = one("task parser entry parser_task limit 1 KiB");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("fact calls itself in a ring (fact > fact)"), "{}", r.verdict.answer.why());
    let r = one("task d entry dispatch_task limit 1 KiB plus 32 B");
    assert_eq!(r.word(), "Not checked");
    assert!(r.verdict.answer.why().contains("dispatch_task calls through a function pointer") && r.verdict.answer.why().contains("known takes 56 B"), "{}", r.verdict.answer.why());
    let r = one("task l entry logger_task limit 1 KiB");
    assert!(r.verdict.answer.why().contains("vendor_blob has no stack figure"), "{}", r.verdict.answer.why());
    assert_eq!(one("task l entry logger_task limit 1 KiB\nassume vendor_blob 100 B").verdict.value, Some(140.));
}

//! Field rows 4, 5 and 6, with clangd on a tree cross-compiled for a Cortex-M4 (arm-none-eabi-gcc). The line numbers are
//! counted by hand from the texts below; comment lines and strings are not uses.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, tools};

const H: &str = "#pragma once\n#include <stdint.h>\nvoid uart_send(uint8_t byte);\n";
const UART: &str = "#include \"uart.h\"\nstatic volatile uint32_t total;\nvoid uart_send(uint8_t byte)\n{\n    total += byte;\n}\n";
const MAIN: &str = "#include \"uart.h\"\n#if BOARD_REV != 3\n#error wrong board\n#endif\n/* uart_send in a comment is not a use */\nint main(void)\n{\n    uart_send(1);\n    uart_send(2);\n    return 0;\n}\n";

fn database(p: &Project, files: &[&str], flags: &str) {
    let entries: Vec<serde_json::Value> = files.iter().map(|f| serde_json::json!({"directory": p.root.to_str().unwrap(), "file": f, "command": format!("arm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -mfloat-abi=hard -mfpu=fpv4-sp-d16 {flags} -c {f} -o {f}.o")})).collect();
    p.put("compile_commands.json", &serde_json::Value::from(entries).to_string());
}

/// None without clangd and the compiler for the chip.
fn firmware(name: &str) -> Option<Project> {
    if !tools(&["clangd", "arm-none-eabi-gcc"]) {
        return None;
    }
    let p = Project::new(name, &[("inc/uart.h", H), ("src/uart.c", UART), ("src/main.c", MAIN)]);
    database(&p, &["src/main.c", "src/uart.c"], "-Iinc -DBOARD_REV=3");
    Some(p)
}

#[test]
fn definition_references_and_go_to_function() {
    let Some(p) = firmware("nav") else { return };
    let (code, out) = p.cli(&["references", "src/main.c:8:5"]);
    assert_eq!(code, 2, "not trusted yet: {out}");
    p.trust();
    let (code, out) = p.cli(&["definition", "src/main.c:9:7"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("src/uart.c:3  void uart_send(uint8_t byte)"), "{out}");
    let (code, out) = p.cli(&["references", "src/main.c:8:5"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("(4)") && out.contains("inc/uart.h:3") && out.contains("src/uart.c:3") && out.contains("src/main.c:8") && out.contains("src/main.c:9") && !out.contains("main.c:5"), "{out}");
    let (code, out) = p.cli(&["find-function", "uart_send"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("(1)") && out.contains("src/uart.c:3") && !out.contains("uart.h"), "{out}");
    // A use in a branch that is switched off is not one clangd knows: it is said, never left out.
    p.put("src/uart.c", &format!("{UART}#ifdef OLD_BOARD\nvoid old(void) {{ uart_send(0); }}\n#endif\n"));
    let (code, out) = p.cli(&["references", "src/main.c:8:5"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("switched off by #if") && out.contains("src/uart.c:8"), "{out}");
    let (code, out) = p.cli(&["rename-symbol", "src/main.c:8:5", "uart_put", "--apply"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("Nothing was written") && p.read("src/main.c") == MAIN, "{out}");
    // A source file the database does not list.
    p.put("src/uart.c", UART);
    p.put("src/extra.c", "#include \"uart.h\"\nvoid extra(void) { uart_send(9); }\n");
    let (code, out) = p.cli(&["references", "src/main.c:8:5"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("src/extra.c spells uart_send and is not in compile_commands.json"), "{out}");
}

#[test]
fn rename_and_quick_fix_write_the_files() {
    let Some(p) = firmware("fix") else { return };
    p.trust();
    let (code, out) = p.cli(&["rename-symbol", "src/uart.c:3:6", "uart_put"]);
    assert_eq!(code, 0, "{out}");
    assert!(p.read("src/main.c") == MAIN, "no --apply, nothing written");
    let (code, out) = p.cli(&["rename-symbol", "src/uart.c:3:6", "uart_put", "--apply"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(p.read("src/main.c"), MAIN.replace("uart_send(1)", "uart_put(1)").replace("uart_send(2)", "uart_put(2)"));
    assert_eq!(p.read("src/uart.c"), UART.replace("uart_send", "uart_put"));
    assert_eq!(p.read("inc/uart.h"), H.replace("uart_send", "uart_put"));
    assert_eq!(p.cli(&["rename-symbol", "src/uart.c:3:6", "while", "--apply"]).0, 2);

    p.put("src/typo.c", "int twice(int counter)\n{\n    return countr * 2;\n}\n");
    database(&p, &["src/typo.c"], "");
    let (code, out) = p.cli(&["quick-fix", "src/typo.c"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("src/typo.c:3 Error") && out.contains("fix 1:") && out.contains("counter"), "{out}");
    let (code, out) = p.cli(&["quick-fix", "src/typo.c", "--apply", "1"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(p.read("src/typo.c"), "int twice(int counter)\n{\n    return counter * 2;\n}\n");
    assert_eq!(p.cli(&["quick-fix", "src/typo.c"]).0, 0);
}

#[test]
fn include_paths_and_macros_of_the_cross_compiler_and_the_editor_agree() {
    let Some(p) = firmware("inc") else { return };
    p.trust();
    let (code, out) = p.cli(&["include-check", "src/main.c"]);
    assert_eq!(code, 0, "{out}");
    // Cortex-M4 with hard float: __ARM_ARCH 7, __ARM_FP 4 (single precision only), 4-byte pointers (Arm C Language Extensions).
    assert!(out.contains("__ARM_ARCH = 7") && out.contains("__ARM_FP = 4") && out.contains("__SIZEOF_POINTER__ = 4") && out.contains("BOARD_REV = 3") && out.contains("arm-none-eabi") && out.contains("PASS"), "{out}");
    database(&p, &["src/main.c"], "-DBOARD_REV=3");
    let (code, out) = p.cli(&["include-check", "src/main.c"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("FAIL: the editor reports line 1") && out.contains("uart.h"), "{out}");
    assert_eq!(p.cli(&["include-check", "src/uart.c"]).0, 5, "not in the database");
}

#[test]
fn a_name_that_assembly_or_a_linker_script_uses_is_not_renamed() {
    let Some(p) = firmware("asm") else { return };
    p.trust();
    for (file, text) in [("src/startup.s", "  .text\n  bl uart_send\n"), ("m.ld", "EXTERN(uart_send)\n"), ("m.lds", "EXTERN(uart_send)\n"), ("m.ldscript", "EXTERN(uart_send)\n"), ("m.icf", "keep { symbol uart_send };\n"), ("m.sct", "*(.text.uart_send)\n"), ("boot.sx", "  bl uart_send\n"), ("src/al.c", "void other(void) __attribute__((alias(\"uart_send\")));\n"), ("src/wrap.c", "#define CALL(x) __asm volatile(\"bl \" x)\nvoid w(void) { CALL(\"uart_send\"); }\n"), ("src/cmsis.c", "void m(void) { __ASM volatile(\"nop\\n\\tbl\\tuart_send\"); }\n"), ("src/call.c", "void c(void) { __asm volatile(\"bl uart_send\"); }\n")] {
        p.put(file, text);
        if file == "src/call.c" {
            database(&p, &["src/main.c", "src/uart.c", "src/call.c"], "-Iinc -DBOARD_REV=3");
        }
        let (code, out) = p.cli(&["rename-symbol", "src/main.c:8:5", "uart_put", "--apply", "--only-these"]);
        assert_eq!(code, 5, "{out}");
        assert!(out.contains("would no longer link") && out.contains(file) && p.read("src/main.c") == MAIN && p.read("src/uart.c") == UART, "{out}");
        std::fs::remove_file(p.root.join(file)).unwrap();
        database(&p, &["src/main.c", "src/uart.c"], "-Iinc -DBOARD_REV=3");
    }
}

#[test]
fn a_string_outside_the_assembly_does_not_stop_a_rename() {
    let Some(p) = firmware("asm-text") else { return };
    p.trust();
    p.put("src/note.c", "void n(void) { __asm volatile(\"nop\"); }\nconst char *note = \"uart_send\";\n");
    let (code, out) = p.cli(&["rename-symbol", "src/main.c:8:5", "uart_put", "--apply"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(p.read("src/uart.c"), UART.replace("uart_send", "uart_put"));
}

#[test]
fn a_macro_string_that_assembly_elsewhere_uses_stops_a_rename() {
    let Some(p) = firmware("asm-macro") else { return };
    p.trust();
    p.put("inc/names.h", "#define TARGET \"uart_send\"\n");
    p.put("src/jump.c", "#include \"names.h\"\nvoid j(void) { __asm volatile(\"bl \" TARGET); }\n");
    let (code, out) = p.cli(&["rename-symbol", "src/main.c:8:5", "uart_put", "--apply", "--only-these"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("inc/names.h") && out.contains("would no longer link") && p.read("src/uart.c") == UART, "{out}");
}

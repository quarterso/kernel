//! Row 75 through the program, on C written here. A lower number is more urgent, so priority 3 is more urgent than a
//! FreeRTOS limit of 5, and 5 and 6 are allowed. Two levels with the FPU are 2 * (104 + 4) = 216 bytes.

use std::process::Command;

fn run(name: &str, c: &str, more: &[&str]) -> (i32, String) {
    let d = std::env::temp_dir().join(format!("kernel-irq-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("m.c"), c).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).current_dir(&d).args(["irq-review", "m.c"]).args(more).output().unwrap();
    let _ = std::fs::remove_dir_all(&d);
    (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
}

fn count(out: &str, word: &str) -> usize {
    out.lines().filter(|l| l.starts_with(word)).count()
}

const CODE: &str = "#define configLIBRARY_MAX_SYSCALL_INTERRUPT_PRIORITY 5\n#define __NVIC_PRIO_BITS 4U\n#define UART_PRIO (6)\nstatic void give(void) { xSemaphoreGiveFromISR(s, 0); }\nvoid USART1_IRQHandler(void) { give(); }\nvoid TIM2_IRQHandler(void) { xQueueSendFromISR(q, &v, 0); }\nvoid init(void) {\n  HAL_NVIC_SetPriorityGrouping(NVIC_PRIORITYGROUP_4);\n  HAL_NVIC_SetPriority(USART1_IRQn, UART_PRIO, 0);\n  HAL_NVIC_SetPriority(TIM2_IRQn, 5, 0);\n}\n";

#[test]
fn row_75_priorities_against_the_rtos_limit_and_the_bits_of_the_chip() {
    let (code, out) = run("a", CODE, &["--fpu", "yes"]);
    // Grouping, two settings, two handlers.
    assert_eq!((code, count(&out, "PASS"), count(&out, "FAIL")), (0, 5, 0), "{out}");
    assert!(out.contains("216 bytes for 2 nested exceptions"), "{out}");
    assert!(out.contains("all code runs privileged"), "{out}");
    // TIM2 made more urgent than the limit.
    let (code, out) = run("b", &CODE.replace("TIM2_IRQn, 5", "TIM2_IRQn, 3"), &[]);
    assert_eq!((code, count(&out, "FAIL")), (3, 1), "{out}");
    assert!(out.contains("TIM2_IRQHandler calls xQueueSendFromISR") && out.contains("not worked out: give --fpu"), "{out}");
    // 16 does not fit in 4 bits: the setting fails, and so does the handler, since the chip gets 0.
    let (code, out) = run("c", &CODE.replace("TIM2_IRQn, 5", "TIM2_IRQn, 16"), &[]);
    assert_eq!((code, count(&out, "FAIL")), (3, 2), "{out}");
    assert!(out.contains("cut to 0"), "{out}");
    // A handler with no setting, a number that is not read, and a callback: none passes.
    let (code, out) = run("d", &CODE.replace("  HAL_NVIC_SetPriority(TIM2_IRQn, 5, 0);\n", ""), &[]);
    assert!(code == 5 && out.contains("No priority is set for TIM2_IRQn"), "{out}");
    let (code, out) = run("e", &CODE.replace("TIM2_IRQn, 5", "TIM2_IRQn, prio + 1"), &[]);
    assert!(code == 5 && out.contains("not a plain number"), "{out}");
    let (code, out) = run("f", "void HAL_UART_RxCpltCallback(void) { xQueueSendFromISR(q, &v, 0); }\n", &[]);
    assert!(code == 5 && out.contains("HAL_UART_RxCpltCallback calls a FromISR function"), "{out}");
}

/// With a limit of 0 every number is "at or below its urgency", and nothing is masked.
#[test]
fn row_75_a_limit_of_zero_passes_no_handler() {
    let (code, out) = run("z", &CODE.replace("INTERRUPT_PRIORITY 5", "INTERRUPT_PRIORITY 0"), &[]);
    // Grouping and the two settings still pass.
    assert_eq!((code, count(&out, "PASS"), count(&out, "FAIL"), count(&out, "Not checked")), (3, 3, 1, 2), "{out}");
    assert!(out.contains("BASEPRI of 0 masks nothing"), "{out}");
}

//! `shared`, `state-machine` and `rtos` as programs, on made-up C. Every expected answer was worked out by reading the sources below.

use std::path::PathBuf;
use std::process::Command;

fn dir(tag: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-cli-code-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    for (n, t) in files {
        std::fs::write(d.join(n), t).unwrap();
    }
    d
}

fn run(d: &std::path::Path, args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).current_dir(d).args(args).output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

// ticks: volatile, but main does `ticks++` with interrupts on -> FAIL.
// flag: not volatile, written by the handler through helper(), read by main -> FAIL.
// count: volatile uint32_t, main reads and writes it inside __disable_irq/__enable_irq -> PASS.
// stamp: volatile uint64_t written by the handler, read by main outside a critical section -> FAIL (64 bits).
// only_main and only_isr are used on one side; limit is const; `ticks` in quiet() is a local of the same name.
const SHARED: &str = "#include <stdint.h>\nvolatile uint32_t ticks;\nstatic int flag = 0;\nvolatile uint32_t count;\nvolatile uint64_t stamp;\nint only_main, only_isr;\nconst int limit = 3;\nvoid helper(void);\nvoid helper(void) { flag = 1; }\nvoid TIM2_IRQHandler(void)\n{\n    ticks += 1;\n    helper();\n    count++;\n    stamp = stamp + 1;\n    only_isr++;\n}\nstatic void quiet(void) { int only_isr = 0; only_isr++; }\nint main(void)\n{\n    only_main = limit;\n    for (;;) {\n        ticks++;\n        if (flag) { quiet(); }\n        __disable_irq();\n        count = count + 1;\n        __enable_irq();\n        if (stamp > 5) { }\n    }\n}\n";

#[test]
fn shared_data_is_found_and_judged() {
    let d = dir("shared", &[("main.c", SHARED)]);
    let (code, out) = run(&d, &["shared", "main.c"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("Interrupt handlers: TIM2_IRQHandler"), "{out}");
    assert!(out.contains("Used on both sides and written: 4"), "{out}");
    let line = |v: &str| out.lines().find(|l| l.contains(&format!("Variable {v} ("))).unwrap_or_else(|| panic!("{v}: {out}")).to_string();
    assert!(line("ticks").starts_with("FAIL") && line("ticks").contains("Main reads and writes it with interrupts on (main.c:23)"), "{out}");
    assert!(line("flag").starts_with("FAIL") && line("flag").contains("not volatile"), "{out}");
    assert!(line("count").starts_with("PASS"), "{out}");
    assert!(line("stamp").starts_with("FAIL") && line("stamp").contains("64 bits wide"), "{out}");
    assert!(!out.contains("Variable only_main") && !out.contains("Variable only_isr") && !out.contains("Variable limit"), "{out}");
    // No handler by its name: Not checked, never a pass. A cut file is Not checked too.
    let d = dir("shared2", &[("a.c", "int x;\nvoid tick(void) { x++; }\nint main(void) { return x; }\n"), ("cut.c", "void f(void) {\n")]);
    let (code, out) = run(&d, &["shared", "a.c"]);
    assert_eq!(code, Some(5), "{out}");
    let (code, out) = run(&d, &["shared", "a.c", "--isr", "tick"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(run(&d, &["shared", "cut.c"]).0 == Some(5));
    assert_eq!(run(&d, &["shared", "a.c", "--isr", "nothing"]).0, Some(2));
}

// States: IDLE, RUN, DONE, FAULT, LOST. IDLE -> RUN, RUN -> DONE (through finish()) or FAULT, DONE -> IDLE.
// FAULT has no way out. LOST has no case and is never set.
const FSM: &str = "typedef enum { ST_IDLE, ST_RUN, ST_DONE, ST_FAULT, ST_LOST, ST_COUNT } state_t;\nstatic state_t state = ST_IDLE;\nint go, ok;\nstatic void finish(void) { state = ST_DONE; }\nvoid step(void)\n{\n    switch (state) {\n    case ST_IDLE:\n        if (go) { state = ST_RUN; }\n        break;\n    case ST_RUN:\n        if (ok) finish();\n        else state = ST_FAULT;\n        break;\n    case ST_DONE:\n        state = ST_IDLE;\n        break;\n    case ST_FAULT:\n        go = 0;\n        break;\n    }\n}\n";

#[test]
fn a_state_machine_is_listed_and_checked() {
    let d = dir("fsm", &[("m.c", FSM)]);
    let (code, out) = run(&d, &["state-machine", "m.c"]);
    assert_eq!(code, Some(3), "{out}");
    for flow in ["ST_IDLE -> ST_RUN (line 9)", "ST_RUN -> ST_DONE (line 4)", "ST_RUN -> ST_FAULT (line 13)", "ST_DONE -> ST_IDLE (line 16)"] {
        assert!(out.contains(flow), "{flow}: {out}");
    }
    let line = |v: &str| out.lines().find(|l| l.contains(v)).unwrap_or_else(|| panic!("{v}: {out}")).to_string();
    assert!(line("Every state has a case").starts_with("FAIL") && line("Every state has a case").contains("no case for ST_LOST"), "{out}");
    assert!(line("ST_FAULT has a way out").starts_with("FAIL"), "{out}");
    assert!(line("ST_RUN has a way out").starts_with("PASS"), "{out}");
    assert!(line("Every state can be reached").contains("not reached: ST_LOST (never set: ST_LOST)"), "{out}");
    // Said to be final, and with the lost state gone, everything passes.
    let fixed = FSM.replace("ST_LOST, ", "");
    let d = dir("fsm2", &[("m.c", &fixed)]);
    let (code, out) = run(&d, &["state-machine", "m.c", "--final", "ST_FAULT"]);
    assert_eq!(code, Some(0), "{out}");
    // A call that is in no file given may move the state: Not checked, not a failure.
    let unknown = fixed.replace("        go = 0;\n", "        recover();\n");
    let d = dir("fsm3", &[("m.c", &unknown)]);
    let (code, out) = run(&d, &["state-machine", "m.c"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("It calls recover"), "{out}");
}

// sensor_task gives samples to log_task; the interrupt gives ready to sensor_task. The states of log_task are its own.
const FLOW: &str = "typedef enum { LOG_WAIT, LOG_WRITE } log_state_t;
static log_state_t state = LOG_WAIT;
static QueueHandle_t samples;
static SemaphoreHandle_t ready;
static SemaphoreHandle_t bus, disk;
static void read_bus(void) { xSemaphoreTake(bus, portMAX_DELAY); xSemaphoreGive(bus); }
void EXTI0_IRQHandler(void) { xSemaphoreGiveFromISR(ready, 0); }
static void sensor_task(void *p)
{
    int v = 0;
    for (;;) {
        xSemaphoreTake(ready, portMAX_DELAY);
        xSemaphoreTake(disk, portMAX_DELAY);
        read_bus();
        xSemaphoreGive(disk);
        xQueueSend(samples, &v, 0);
    }
}
static void log_task(void *p)
{
    int v;
    while (1) {
        switch (state) {
        case LOG_WAIT:
            if (xQueueReceive(samples, &v, portMAX_DELAY)) state = LOG_WRITE;
            break;
        case LOG_WRITE:
            xSemaphoreTake(disk, portMAX_DELAY);
            xSemaphoreTake(bus, portMAX_DELAY);
            xSemaphoreGive(bus);
            xSemaphoreGive(disk);
            state = LOG_WAIT;
            break;
        }
    }
}
int main(void)
{
    samples = xQueueCreate(8, sizeof(int));
    ready = xSemaphoreCreateBinary();
    bus = xSemaphoreCreateMutex();
    disk = xSemaphoreCreateMutex();
    xTaskCreate(sensor_task, \"sensor\", 256, 0, 2, 0);
    xTaskCreate(log_task, \"log\", 256, 0, 1, 0);
    vTaskStartScheduler();
}
";

#[test]
fn row_74_the_states_of_a_task_and_the_flow_between_tasks() {
    let check = |tag: &str, code: &str| {
        let d = dir(tag, &[("m.c", code)]);
        let (a, states) = run(&d, &["state-machine", "m.c"]);
        let (b, flow) = run(&d, &["task-flow", "m.c"]);
        (a.unwrap(), states, b.unwrap(), flow)
    };
    let (a, states, b, flow) = check("flow", FLOW);
    assert_eq!((a, b), (0, 0), "{states}\n{flow}");
    assert!(states.contains("LOG_WAIT -> LOG_WRITE") && states.contains("LOG_WRITE -> LOG_WAIT"), "{states}");
    for fact in ["Tasks: log_task, sensor_task", "Interrupts: EXTI0_IRQHandler", "Flow of samples: sensor_task -> log_task", "Flow of ready: EXTI0_IRQHandler -> sensor_task", "Mutex bus: held by log_task, sensor_task"] {
        assert!(flow.contains(fact), "{fact}: {flow}");
    }
    // One fault at a time, each found by its own line.
    for (tag, from, to, line) in [
        ("flow-order", "            xSemaphoreTake(disk, portMAX_DELAY);\n            xSemaphoreTake(bus, portMAX_DELAY);\n", "            xSemaphoreTake(bus, portMAX_DELAY);\n            xSemaphoreTake(disk, portMAX_DELAY);\n", "bus and disk are taken in one order: "),
        ("flow-isr", "xSemaphoreGiveFromISR(ready, 0)", "xSemaphoreGive(ready)", "EXTI0_IRQHandler calls nothing that blocks: xSemaphoreGive at"),
        ("flow-wait", "xSemaphoreGiveFromISR(ready, 0);", "", "ready is given and taken: it is waited for and nobody gives it"),
        ("flow-full", "if (xQueueReceive(samples, &v, portMAX_DELAY)) state", "state", "samples is given and taken: it is given and nobody takes it"),
        ("flow-end", "    for (;;) {\n        xSemaphoreTake(ready", "    {\n        xSemaphoreTake(ready", "sensor_task never comes to its end: "),
    ] {
        assert!(FLOW.contains(from), "{tag}");
        let (a, states, b, flow) = check(tag, &FLOW.replace(from, to));
        assert_eq!((a, b), (0, 3), "{tag}: {states}\n{flow}");
        let failed: Vec<&str> = flow.lines().filter(|l| l.starts_with("FAIL ")).collect();
        assert!(failed.len() == 1 && failed[0].contains(line), "{tag}: {flow}");
    }
    // A loop that can be left is no endless one; a break of the switch inside it leaves only the switch, as in log_task.
    let one = "        xQueueSend(samples, &v, 0);\n";
    assert!(FLOW.contains(one));
    for (tag, more, line) in [("flow-break", "        if (v > 9) break;\n", "sensor_task never comes to its end"), ("flow-inner", "        while (v > 20);\n        if (v > 9) { break; }\n", "sensor_task never comes to its end"), ("flow-return", "        if (v > 9) { return; }\n", "sensor_task never comes to its end"), ("flow-notify", "        ulTaskNotifyTake(pdTRUE, portMAX_DELAY);\n", "Every notification that is waited for is given")] {
        let (_, _, b, flow) = check(tag, &FLOW.replace(one, &format!("{one}{more}")));
        assert!(b == 5 && flow.lines().any(|l| l.starts_with("Not checked ") && l.contains(line)), "{tag}: {flow}");
    }
    // An interrupt may not notify in the way of a task.
    let (_, _, b, flow) = check("flow-isr-notify", &FLOW.replace("xSemaphoreGiveFromISR(ready, 0);", "xSemaphoreGiveFromISR(ready, 0); xTaskNotifyGive(0);"));
    assert!(b == 3 && flow.contains("EXTI0_IRQHandler calls nothing that blocks: xTaskNotifyGive at"), "{flow}");
    // The state LOG_WRITE has no way out.
    let (a, states, b, _) = check("flow-stuck", &FLOW.replace("            state = LOG_WAIT;\n", ""));
    assert!(a == 3 && b == 0 && states.lines().any(|l| l.starts_with("FAIL") && l.contains("LOG_WRITE has a way out")), "{states}");
    // Somebody else may give it: a function that is not here has it, or it comes through a parameter. No failure is claimed.
    let silent = FLOW.replace("xSemaphoreGiveFromISR(ready, 0);", "");
    for (tag, code) in [("flow-away", silent.replace("vTaskStartScheduler();", "driver_init(ready); vTaskStartScheduler();")), ("flow-param", format!("{silent}void wake(SemaphoreHandle_t s) {{ xSemaphoreGive(s); }}\n"))] {
        let (_, _, b, flow) = check(tag, &code);
        assert!(b == 5 && !flow.contains("FAIL "), "{tag}: {flow}");
    }
    let d = dir("flow-none", &[("a.c", "int main(void) { return 0; }\n")]);
    assert_eq!(run(&d, &["task-flow", "a.c"]).0, Some(5));
    assert_eq!(run(&d, &["task-flow"]).0, Some(2));
}

// Worked out by hand: MAX_PRIORITIES 5, MINIMAL_STACK 128, so sensor (priority 2+0, stack 256) passes, log (priority 0, stack 64)
// fails both, control (priority 5) fails the priority. Overflow check 0 fails; no configASSERT fails; mutexes used but off fails;
// syscall priority (5 << (8 - 4)) = 80, not 0, passes.
const CONFIG: &str = "#define configCHECK_FOR_STACK_OVERFLOW 0\n#define configMAX_PRIORITIES ( 5 )\n#define configMINIMAL_STACK_SIZE ( ( unsigned short ) 128 )\n#define configPRIO_BITS 4\n#define configMAX_SYSCALL_INTERRUPT_PRIORITY ( 5 << (8 - configPRIO_BITS) )\n#define configUSE_MUTEXES 0\n";
const TASKS: &str = "void start(void) {\n    lock = xSemaphoreCreateMutex();\n    xTaskCreate(sensor_task, \"sensor\", 256, NULL, tskIDLE_PRIORITY + 2, NULL);\n    xTaskCreate(log_task, \"log\", 64, NULL, 0, NULL);\n    xTaskCreate(control_task, \"control\", 2 * configMINIMAL_STACK_SIZE, NULL, configMAX_PRIORITIES, NULL);\n    xTaskCreate(odd_task, \"odd\", STACK_FROM_ELSEWHERE, NULL, 1, NULL);\n}\n";

#[test]
fn freertos_settings_and_priorities_are_judged() {
    let d = dir("rtos", &[("FreeRTOSConfig.h", CONFIG), ("app.c", TASKS)]);
    let (code, out) = run(&d, &["rtos", "FreeRTOSConfig.h", "app.c"]);
    assert_eq!(code, Some(3), "{out}");
    let has = |w: &str, what: &str| assert!(out.lines().any(|l| l.starts_with(w) && l.contains(what)), "{w} {what}: {out}");
    has("FAIL", "Stack overflow is checked");
    has("FAIL", "configASSERT is defined");
    has("PASS", "is not 0: configMAX_SYSCALL_INTERRUPT_PRIORITY = 80");
    has("FAIL", "Mutexes are on");
    has("PASS", "Priority of task sensor_task (app.c:3): 2 of 0 to 4");
    has("FAIL", "Priority of task log_task");
    has("FAIL", "Stack of task log_task (app.c:4): 64 words, minimum 128");
    has("FAIL", "Priority of task control_task (app.c:5): 5 of 0 to 4");
    has("PASS", "Stack of task control_task (app.c:5): 256 words");
    has("Not checked", "Stack of task odd_task");
    assert!(out.contains("control_task 5, sensor_task 2, odd_task 1, log_task 0"), "{out}");
    // A file that is no config is refused.
    assert_eq!(run(&d, &["rtos", "app.c"]).0, Some(2));
}

#[test]
fn a_setting_that_may_not_be_built_and_a_task_that_is_not_read_are_not_passed() {
    let config = "#ifndef CFG_H\n#define CFG_H\n#define configMAX_PRIORITIES 5\n#define configMINIMAL_STACK_SIZE 128\n#define configMAX_SYSCALL_INTERRUPT_PRIORITY 80\n#ifdef DEBUG\n#define configCHECK_FOR_STACK_OVERFLOW 2\n#endif\n#ifdef configASSERT\n#undef configASSERT\n#endif\n#endif\n";
    let app = "void start(void) {\n    xTaskCreate(a, \"a\", 256, 0, 1, 0);\n    xTaskCreatePinnedToCore(b, \"b\", 64, 0, 7, 0, 1);\n    xTaskCreateRestricted(&p, 0);\n}\n";
    let d = dir("rtos2", &[("FreeRTOSConfig.h", config), ("app.c", app)]);
    let (code, out) = run(&d, &["rtos", "FreeRTOSConfig.h", "app.c"]);
    assert_eq!(code, Some(3), "{out}");
    let has = |w: &str, what: &str| assert!(out.lines().any(|l| l.starts_with(w) && l.contains(what)), "{w} {what}: {out}");
    has("Not checked", "Stack overflow is checked");
    has("Not checked", "configASSERT is defined");
    has("FAIL", "Priority of task b ");
    has("FAIL", "Stack of task b ");
    has("Not checked", "XTaskCreateRestricted at app.c:4 is not read");
}

#[test]
fn a_callback_and_a_type_behind_a_name_are_not_passed() {
    let c = "#include <stdint.h>\ntypedef struct { int a; int b; } cfg_t;\nvolatile cfg_t cfg;\nint pressed;\nvolatile other_t odd;\nvoid SysTick_Handler(void) { cfg.a = 1; odd = 1; }\nvoid HAL_GPIO_EXTI_Callback(uint16_t pin) { pressed = 1; }\nint main(void) { for (;;) { if (pressed) { } if (cfg.b) { } if (odd) { } } }\n";
    let d = dir("shared3", &[("m.c", c)]);
    let (code, out) = run(&d, &["shared", "m.c"]);
    assert_eq!(code, Some(3), "{out}");
    let line = |v: &str| out.lines().find(|l| l.contains(&format!("Variable {v} ("))).unwrap_or_else(|| panic!("{v}: {out}")).to_string();
    assert!(line("cfg").starts_with("FAIL") && line("cfg").contains("a structure"), "{out}");
    assert!(line("pressed").starts_with("Not checked") && line("pressed").contains("HAL_GPIO_EXTI_Callback"), "{out}");
    assert!(line("odd").starts_with("Not checked") && line("odd").contains("other_t"), "{out}");
}

// The writer is a HAL callback and the reader a task: neither is called in the file, so which of them interrupts is not known.
#[test]
fn a_variable_between_two_functions_of_unknown_callers_is_listed() {
    let c = "int pressed;\nvoid SysTick_Handler(void) { }\nvoid HAL_GPIO_EXTI_Callback(int pin) { pressed = 1; }\nvoid task(void *p) { for (;;) { if (pressed) { } } }\nint main(void) { xTaskCreate(task, \"t\", 128, 0, 1, 0); return 0; }\n";
    let d = dir("shared4", &[("m.c", c)]);
    let (code, out) = run(&d, &["shared", "m.c"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.lines().any(|l| l.starts_with("Not checked Variable pressed") && l.contains("HAL_GPIO_EXTI_Callback")), "{out}");
}

// `n = n - 1` with interrupts on is a read and a write of n. `w = 5` is one write of one word.
#[test]
fn an_assignment_that_reads_its_own_name_is_a_read_and_a_write() {
    let c = "#include <stdint.h>\nvolatile uint32_t n;\nvolatile uint32_t w;\nvoid SysTick_Handler(void) { n++; w++; }\nint main(void) { for (;;) { n = n - 1; w = 5; } }\n";
    let d = dir("shared5", &[("m.c", c)]);
    let (code, out) = run(&d, &["shared", "m.c"]);
    assert_eq!(code, Some(3), "{out}");
    let line = |v: &str| out.lines().find(|l| l.contains(&format!("Variable {v} ("))).unwrap_or_else(|| panic!("{v}: {out}")).to_string();
    assert!(line("n").starts_with("FAIL") && line("n").contains("reads and writes it with interrupts on"), "{out}");
    assert!(line("w").starts_with("PASS"), "{out}");
}

// m and j are changed inside a section, n and k after the saved mask is put back.
#[test]
fn a_restored_mask_ends_the_critical_section() {
    let c = "#include <stdint.h>\nvolatile uint32_t n, m;\nvolatile uint8_t k, j;\nvoid SysTick_Handler(void) { n++; m++; k++; j++; }\nvoid arm(void) { uint32_t p = __get_PRIMASK(); __disable_irq(); m--; __set_PRIMASK(p); n--; }\nvoid avr(void) { uint8_t s = SREG; cli(); j--; SREG = s; k--; }\nint main(void) { for (;;) { arm(); avr(); } }\n";
    let d = dir("shared6", &[("m.c", c)]);
    let (code, out) = run(&d, &["shared", "m.c"]);
    assert_eq!(code, Some(3), "{out}");
    let line = |v: &str| out.lines().find(|l| l.contains(&format!("Variable {v} ("))).unwrap_or_else(|| panic!("{v}: {out}")).to_string();
    for v in ["n", "k"] {
        assert!(line(v).starts_with("FAIL"), "{v}: {out}");
    }
    for v in ["m", "j"] {
        assert!(line(v).starts_with("PASS"), "{v}: {out}");
    }
}

// `head` is a plain pointer to volatile bytes, `tail` a volatile pointer: only the second is read anew each time.
#[test]
fn a_pointer_to_volatile_is_not_a_volatile_pointer() {
    let c = "#include <stdint.h>\nvolatile uint8_t *head;\nuint8_t * volatile tail;\nvoid SysTick_Handler(void) { head = 0; tail = 0; }\nint main(void) { while (head == 0) { } while (tail == 0) { } return 0; }\n";
    let d = dir("shared7", &[("m.c", c)]);
    let (code, out) = run(&d, &["shared", "m.c"]);
    assert_eq!(code, Some(3), "{out}");
    let line = |v: &str| out.lines().find(|l| l.contains(&format!("Variable {v} ("))).unwrap_or_else(|| panic!("{v}: {out}")).to_string();
    assert!(line("head").starts_with("FAIL") && line("head").contains("not volatile"), "{out}");
    assert!(line("tail").starts_with("PASS"), "{out}");
}

#[test]
fn an_assert_that_checks_nothing_fails() {
    let rest = "#define configCHECK_FOR_STACK_OVERFLOW 2\n#define configMAX_PRIORITIES 5\n#define configMINIMAL_STACK_SIZE 128\n#define configMAX_SYSCALL_INTERRUPT_PRIORITY 80\n";
    for (i, (body, word)) in [("", "FAIL"), (" ((void)0)", "FAIL"), (" (void)(x)", "FAIL"), (" if ((x) == 0) { for (;;) ; }", "PASS")].iter().enumerate() {
        let config = format!("#define configASSERT( x ){body}\n{rest}");
        let d = dir(&format!("assert{i}"), &[("FreeRTOSConfig.h", &config)]);
        let (_, out) = run(&d, &["rtos", "FreeRTOSConfig.h"]);
        assert!(out.lines().any(|l| l.starts_with(word) && l.contains("configASSERT is defined")), "{body}: {out}");
    }
}

/// `__disable_irq` twice and `__enable_irq` once: interrupts are on again, so `n--` is open. `m` is guarded, also behind an
/// `__enable_irq` that closes no section. `k` is guarded by the counting pair of FreeRTOS, whose inner end leaves it closed.
#[test]
fn turning_interrupts_on_ends_every_section() {
    let c = "#include <stdint.h>\nvolatile uint32_t n, m, k;\nvoid SysTick_Handler(void) { n++; m++; k++; }\nint main(void) {\n  __enable_irq();\n  for (;;) {\n    __disable_irq();\n    m--;\n    __disable_irq();\n    __enable_irq();\n    n--;\n    taskENTER_CRITICAL();\n    taskENTER_CRITICAL();\n    taskEXIT_CRITICAL();\n    k--;\n    taskEXIT_CRITICAL();\n  }\n}\n";
    let d = dir("shared8", &[("m.c", c)]);
    let (code, out) = run(&d, &["shared", "m.c"]);
    assert_eq!(code, Some(3), "{out}");
    let line = |v: &str| out.lines().find(|l| l.contains(&format!("Variable {v} ("))).unwrap_or_else(|| panic!("{v}: {out}")).to_string();
    assert!(line("n").starts_with("FAIL") && line("n").contains("m.c:11"), "{out}");
    assert!(line("m").starts_with("PASS") && line("k").starts_with("PASS"), "{out}");
}

/// On an AVR a 16-bit read is two instructions: `ticks` can be torn, `flag` cannot, `safe` is read with interrupts off, and
/// nothing says how wide `mode` is.
#[test]
fn two_bytes_are_not_one_access_on_an_avr() {
    let c = "#include <stdint.h>\ntypedef uint16_t mode_type;\nvolatile uint16_t ticks, safe;\nvolatile uint8_t flag;\nvolatile mode_type mode;\nISR(TIMER1_COMPA_vect) { ticks++; safe++; flag = 1; mode = 2; }\nint main(void) {\n  for (;;) {\n    if (ticks > 1000) { }\n    if (flag) { }\n    if (mode) { }\n    cli();\n    if (safe) { }\n    sei();\n  }\n}\n";
    let d = dir("shared9", &[("m.c", c)]);
    let (code, out) = run(&d, &["shared", "m.c"]);
    assert_eq!(code, Some(3), "{out}");
    let line = |v: &str| out.lines().find(|l| l.contains(&format!("Variable {v} ("))).unwrap_or_else(|| panic!("{v}: {out}")).to_string();
    assert!(line("ticks").starts_with("FAIL") && line("ticks").contains("wider than one byte"), "{out}");
    assert!(line("mode").starts_with("Not checked") && line("mode").contains("one access of an AVR"), "{out}");
    assert!(line("flag").starts_with("PASS") && line("safe").starts_with("PASS"), "{out}");
    // The same words for a 32-bit chip: one access.
    let arm = c.replace("ISR(TIMER1_COMPA_vect)", "void TIM2_IRQHandler(void)");
    let d = dir("shared10", &[("m.c", &arm)]);
    let (code, out) = run(&d, &["shared", "m.c"]);
    assert_eq!(code, Some(0), "{out}");
}

/// Each of these was a PASS or a wrong FAIL of task-flow before.
#[test]
fn row_74_what_task_flow_took_for_granted() {
    let check = |tag: &str, code: &str| {
        let d = dir(tag, &[("m.c", code)]);
        let (code, out) = run(&d, &["task-flow", "m.c"]);
        (code.unwrap(), out)
    };
    let change = |from: &str, to: &str| {
        assert!(FLOW.contains(from), "{from}");
        FLOW.replace(from, to)
    };
    // A return, or a condition, stands before the endless loop or the vTaskDelete: the task may come to its end.
    let start = "    int v = 0;\n    for (;;) {\n";
    for (tag, to) in [("flow-return", "    int v = 0;\n    if (samples == 0) return;\n    for (;;) {\n"), ("flow-if", "    int v = 0;\n    if (samples != 0) for (;;) {\n"), ("flow-delete", "    int v = 0;\n    if (samples == 0) { vTaskDelete(NULL); }\n    {\n")] {
        let (code, out) = check(tag, &change(start, to));
        assert!(code == 5 && out.lines().any(|l| l.starts_with("Not checked ") && l.contains("sensor_task never comes to its end")), "{tag}: {code} {out}");
    }
    // A mutex that a function of its own takes, and still holds when it returns.
    let locked = change("            xSemaphoreTake(disk, portMAX_DELAY);\n            xSemaphoreTake(bus, portMAX_DELAY);\n", "            bus_lock();\n            xSemaphoreTake(disk, portMAX_DELAY);\n").replace("static void log_task", "static void bus_lock(void) { xSemaphoreTake(bus, portMAX_DELAY); }\nstatic void log_task");
    let (code, out) = check("flow-lock", &locked);
    assert!(code == 3 && out.lines().any(|l| l.starts_with("FAIL ") && l.contains("bus and disk are taken in one order")), "{code} {out}");
    // What an interrupt calls and is not in the files is named.
    let (code, out) = check("flow-beyond", &change("xSemaphoreGiveFromISR(ready, 0);", "HAL_Toggle(3); xSemaphoreGiveFromISR(ready, 0);"));
    assert!(code == 0 && out.contains("not in the files, so not looked into: HAL_Toggle"), "{code} {out}");
    // A queue that is put into a set gets nothing by that, and the set is woken by its members.
    let (code, out) = check("flow-set", "static QueueSetHandle_t all;\nstatic QueueHandle_t one;\nstatic void t(void *p) { int v; for (;;) { xQueueSelectFromSet(all, portMAX_DELAY); xQueueReceive(one, &v, 0); } }\nint main(void) { all = xQueueCreateSet(4); one = xQueueCreate(4, 4); xQueueAddToSet(one, all); xTaskCreate(t, \"t\", 256, 0, 1, 0); vTaskStartScheduler(); }\n");
    let failed: Vec<&str> = out.lines().filter(|l| l.starts_with("FAIL ")).collect();
    assert!(code == 3 && failed.len() == 1 && failed[0].contains("one is given and taken: it is waited for and nobody gives it"), "{code} {out}");
    // xEventGroupSync sets bits and waits for them.
    let (code, out) = check("flow-sync", "static EventGroupHandle_t bits;\nstatic void a(void *p) { for (;;) { xEventGroupSync(bits, 1, 3, portMAX_DELAY); } }\nstatic void b(void *p) { for (;;) { xEventGroupSync(bits, 2, 3, portMAX_DELAY); } }\nint main(void) { bits = xEventGroupCreate(); xTaskCreate(a, \"a\", 256, 0, 1, 0); xTaskCreate(b, \"b\", 256, 0, 1, 0); vTaskStartScheduler(); }\n");
    assert_eq!(code, 0, "{out}");
}

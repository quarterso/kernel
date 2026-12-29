//! Row 150, the safe state on a lost command, through the program. The firmware is C that runs here: a loop of 1 ms steps, a
//! motor that is set by commands, and a handler that runs when no command came for 50 ms. It prints what its outputs do, and
//! that print is the trace. By hand: the last command comes at 20 ms, and in step 70 the handler sets both outputs, so 50 ms
//! after the command was lost. The commands come back at 200 ms.
//!
//! And on a watchdog reset: the compiled firmware runs on a board that stands on a pseudo terminal. It drives the motor, hangs,
//! and is reset by a watchdog that it no longer feeds. What `serial` recorded of the motor driver is the trace.

#[path = "jobs_c/common.rs"]
mod common;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use common::{Project, host_elf, run};

const FW: &str = "#include <stdio.h>
int now;
int duty = 0, enable = 0;
int last_command = 0;
void show(void)
{
    static int d = -1, e = -1;
    if (d != duty) { d = duty; printf(\"%dms,,duty,%d\\n\", now, d); }
    if (e != enable) { e = enable; printf(\"%dms,,enable,%d\\n\", now, e); }
}
void on_command_timeout(void)
{
    duty = 0;
    enable = 0;
}
void command(int d)
{
    last_command = now;
    duty = d;
    enable = 1;
}
int main(void)
{
    puts(\"time,event,signal,value\");
    for (now = 0; now <= 300; now++) {
        if (now == 0 || now == 10 || now == 20) command(40);
        if (now == 20) puts(\"20ms,command lost,,\");
        if (now == 200) puts(\"200ms,command back,,\");
        if (now >= 200) command(30);
        if (now - last_command >= 50) on_command_timeout();
        show();
    }
    return 0;
}
";
const RULES: &str = "handler on_command_timeout\n  sets duty = 0\n  sets enable = 0\n";
const TIMES: &str = "event,signal,safe,within\ncommand lost,duty,0,50ms\ncommand lost,enable,0,50ms\n";

#[test]
fn row_150_a_run_shows_that_the_outputs_go_safe_when_the_command_is_lost() {
    if !host_elf() {
        return;
    }
    let p = Project::new("safe150", &[("fw.c", FW), ("rules.txt", RULES), ("times.csv", TIMES)]);
    let build = |code: &str| {
        p.put("fw.c", code);
        run("gcc", &["-O0", "fw.c", "-o", "fw.elf"], &p.root);
        p.put("trace.csv", &run(p.root.join("fw.elf").to_str().unwrap(), &[], &p.root));
    };
    let ask = || p.cli(&["safe-run", "rules.txt", "fw.c", "--elf", "fw.elf", "--trace", "trace.csv", "--times", "times.csv", "--release", "command back"]);
    build(FW);
    let (code, out) = ask();
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Handler on_command_timeout in the build") && out.contains("1 time(s), the slowest after 50 ms"), "{out}");
    // A setting that the text shows only under a condition is told beside the trace.
    build(&FW.replace("    duty = 0;\n    enable = 0;\n", "    if (now < 1000) duty = 0;\n    enable = 0;\n"));
    let (code, out) = ask();
    assert!(code == 0 && out.contains("The text leaves open:") && out.contains("under a condition"), "{out}");
    build(FW);
    // One step too late.
    p.put("times.csv", &TIMES.replace("50ms", "49ms"));
    let (code, out) = ask();
    assert!(code == 3 && out.contains("safe only 50 ms after the event"), "{out}");
    p.put("times.csv", TIMES);
    // The handler is never called: the text alone cannot tell, and the trace does.
    build(&FW.replace("if (now - last_command >= 50) on_command_timeout();", "if (now - last_command >= 5000) on_command_timeout();"));
    let (code, out) = ask();
    assert!(code == 3 && out.contains("it never stays safe"), "{out}");
    // Something else drives the motor again later.
    build(&FW.replace("        show();\n", "        if (now == 150) duty = 10;\n        show();\n"));
    let (code, out) = ask();
    assert!(code == 3 && out.contains("has the value 10 again 130 ms after the event"), "{out}");
    // The handler forgets one output, and there is no handler.
    build(&FW.replace("    duty = 0;\n    enable = 0;\n", "    duty = 0;\n"));
    let (code, out) = ask();
    assert!(code == 3 && out.contains("The code") && out.contains("not in the handler"), "{out}");
    build(&FW.replace("on_command_timeout", "on_nothing"));
    let (code, out) = ask();
    assert!(code == 3 && out.contains("the build has no such function"), "{out}");
    // A trace that shows nothing: the event is not in it, it ends too early, or the motor stood already.
    build(FW);
    let whole = p.read("trace.csv");
    let held: String = whole.lines().filter(|l| !l.contains("command back") && l.split("ms").next().is_none_or(|t| t.parse::<u32>().is_ok_and(|t| t < 200) || t.starts_with("time"))).map(|l| format!("{l}\n")).collect();
    for (trace, why) in [
        (whole.replace("20ms,command lost,,\n", ""), "The event is not in the trace"),
        (held.lines().filter(|l| !l.starts_with("70ms")).map(|l| format!("{l}\n")).collect(), "the trace ends"),
        (whole.replace(",duty,40", ",duty,0").replace(",enable,1", ",enable,0"), "was safe already"),
    ] {
        p.put("trace.csv", &trace);
        let (code, out) = ask();
        assert!(code == 5 && out.contains(why), "{why}: {code} {out}");
    }
}

/// The firmware. The motor driver is a chip of its own, so it keeps its registers when the processor is reset, and each write
/// to one of them is a line on the port. The second argument is the pin that feeds the watchdog.
const MOTOR: &str = r#"#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
static int feed_pin;
static void driver_write(const char *reg, int value)
{
    printf("%s=%d\n", reg, value);
    fflush(stdout);
}
void motor_off(void)
{
    driver_write("duty", 0);
    driver_write("enable", 0);
}
static void watchdog_feed(void)
{
    if (write(feed_pin, "f", 1) != 1) _exit(1);
}
static void watchdog_start(void)
{
    watchdog_feed();
}
int main(int argc, char **argv)
{
    int after_watchdog = strcmp(argv[1], "watchdog") == 0;
    feed_pin = atoi(argv[argc - 1]);
    usleep(100000); /* the clocks start */
    motor_off();
    watchdog_start();
    if (after_watchdog) {
        for (int i = 0; i < 100; i++) { watchdog_feed(); usleep(20000); }
        puts("event end of hold");
        fflush(stdout);
        return 0;
    }
    driver_write("duty", 40);
    driver_write("enable", 1);
    for (int i = 0; i < 10; i++) { watchdog_feed(); usleep(20000); }
    sleep(30); /* it hangs, and feeds no more */
    return 0;
}
"#;

/// The board: the processor is the program that it is given, and the watchdog runs from the first feed on. When none comes for
/// one second it stops the program where it is and starts it again, with the cause of the reset. It waits for a line first.
const BOARD: &str = r"import os,pty,select,subprocess,sys,time,tty
m,s=pty.openpty()
tty.setraw(s)
print(os.ttyname(s),flush=True)
os.read(m,100)
for cause in ('power','watchdog'):
    r,w=os.pipe()
    p=subprocess.Popen([sys.argv[1],cause,str(w)],stdout=m,pass_fds=(w,))
    os.close(w)
    os.read(r,1)
    while select.select([r],[],[],1.0)[0]:
        if not os.read(r,100): break
    ended=p.poll() is not None
    p.kill()
    p.wait()
    os.close(r)
    if cause=='power' and not ended: os.write(m,b'event watchdog reset\n')
time.sleep(20)
";

const RESET_RULES: &str = "handler main\n  sets motor_off() before watchdog_start\n";
const RESET_TIMES: &str = "event,signal,safe,within\nwatchdog reset,duty,0,1s\nwatchdog reset,enable,0,1s\n";

/// By hand: the driver holds duty 40 and enable 1 when the watchdog bites. The new start needs 0.1 s for its clocks and then
/// writes both to 0, long before the 1 s are over, and holds them for 2 s.
#[test]
fn row_150_a_watchdog_reset_of_the_running_firmware_puts_the_outputs_in_the_safe_state() {
    if !host_elf() {
        return;
    }
    let p = Project::new("safe150wd", &[("fw.c", MOTOR), ("rules.txt", RESET_RULES), ("times.csv", RESET_TIMES)]);
    // Builds this firmware, runs it on the board, records the port and makes the trace of the log.
    let record = |name: &str, code: &str| {
        p.put("fw.c", code);
        run("gcc", &["-O0", "fw.c", "-o", "fw.elf"], &p.root);
        let mut board = Command::new("python3").args(["-c", BOARD]).arg(p.root.join("fw.elf")).stdout(Stdio::piped()).spawn().unwrap();
        let mut port = String::new();
        BufReader::new(board.stdout.take().unwrap()).read_line(&mut port).unwrap();
        let log = format!("{name}.log");
        let (code, out) = p.cli(&["serial", "--port", port.trim(), "--baud", "9600", "--seconds", "20", "--send", "go", "--expect", "end of hold", "--out", &log]);
        let _ = board.kill();
        let _ = board.wait();
        assert_eq!(code, 0, "{out}");
        let mut trace = "time,event,signal,value\n".to_string();
        for line in p.read(&log).lines().filter(|l| !l.starts_with('#')) {
            let (at, text) = line.split_once("  ").unwrap_or_else(|| panic!("no time in {line}"));
            if let Some(event) = text.strip_prefix("event ") {
                trace += &format!("{at}s,{event},,\n");
            } else if let Some((signal, value)) = text.split_once('=') {
                trace += &format!("{at}s,,{signal},{value}\n");
            } else {
                assert_eq!(text, "> go", "a line that the firmware does not print");
            }
        }
        assert_eq!(trace.matches(",watchdog reset,").count(), 1, "the watchdog has to bite once: {trace}");
        assert!(trace.split(",watchdog reset,").next().unwrap().contains(",duty,40"), "the motor has to run before it: {trace}");
        p.put("trace.csv", &trace);
    };
    let ask = || p.cli(&["safe-run", "rules.txt", "fw.c", "--elf", "fw.elf", "--trace", "trace.csv", "--times", "times.csv"]);
    record("good", MOTOR);
    let (code, out) = ask();
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Handler main in the build") && out.contains("uty is 0 within 1s of watchdog reset") && out.contains("nable is 0 within 1s of watchdog reset") && out.contains("1 time(s), the slowest after"), "{out}");
    // The same recording without the reset in it shows nothing.
    let whole = p.read("trace.csv");
    p.put("trace.csv", &whole.lines().filter(|l| !l.contains("watchdog reset")).map(|l| format!("{l}\n")).collect::<String>());
    let (code, out) = ask();
    assert!(code == 5 && out.contains("The event is not in the trace"), "{out}");
    // The start after a watchdog reset leaves the motor as it is: the driver goes on with 40.
    record("forgets", &MOTOR.replace("    motor_off();\n    watchdog_start();", "    if (!after_watchdog) motor_off();\n    watchdog_start();"));
    let (code, out) = ask();
    assert!(code == 3 && out.contains("it never stays safe"), "{out}");
    // It does it too late: two seconds go by first, and one is allowed.
    record("late", &MOTOR.replace("usleep(100000);", "sleep(2);"));
    let (code, out) = ask();
    assert!(code == 3 && out.contains("safe only 2"), "{out}");
}

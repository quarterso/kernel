//! Rows 33 (RTT), 34 (semihosting), 37 (stepping) and 52 (reset and halt) against a GDB server that is not ours: the one of QEMU, with its
//! Cortex-M4 board mps2-an386. No chip is needed. Without qemu-system-arm or arm-none-eabi-gcc each test says so and ends.
//!
//! What QEMU cannot show: it has no DHCSR (it reads as 0, so "The core is halted" stays Not checked), no memory map and no
//! `vFlashErase` (row 35), and it lists its cores and no tasks of an RTOS (row 48). Row 151 needs no server.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run};
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const QEMU: &str = "qemu-system-arm";

const LINK: &str = "ENTRY(Reset_Handler)
MEMORY { FLASH (rx) : ORIGIN = 0, LENGTH = 256K
 RAM (xrw) : ORIGIN = 0x20000000, LENGTH = 64K }
SECTIONS {
 .text : { KEEP(*(.isr_vector)) *(.text*) *(.rodata*) } > FLASH
 .data : { *(.data*) } > RAM AT > FLASH
 .bss : { *(.bss*) *(COMMON) } > RAM
}
";

const VECTORS: &str = "
void Reset_Handler(void) { main(); for (;;) {} }
__attribute__((section(\".isr_vector\"), used)) void (*const vectors[16])(void) = { (void (*)(void))0x20010000, Reset_Handler };
";

const SEMIHOST: &str = "
static int semi(int op, const void *arg)
{
    register int r0 __asm(\"r0\") = op;
    register const void *r1 __asm(\"r1\") = arg;
    __asm volatile(\"bkpt 0xab\" : \"+r\"(r0) : \"r\"(r1) : \"memory\");
    return r0;
}
__attribute__((noinline)) int main(void)
{
    unsigned file[3] = { (unsigned)\"secret.txt\", 0, 10 };
    unsigned end[2] = { 0x20026, 3 };
    semi(0x04, \"hello\\n\");
    semi(0x01, file);
    semi(0x04, \"count=42\\n\");
    semi(0x20, end);
    return 0;
}
";

/// The control block of RTT as SEGGER lays it out: one up channel with a ring of 64 bytes, and no down channel.
const RTT: &str = "
struct up { const char *name; char *buffer; unsigned size, write, read, flags; };
volatile struct { char id[16]; int ups, downs; struct up up; } _SEGGER_RTT;
static volatile char ring[64];
__attribute__((noinline)) int main(void)
{
    static const char mark[] = \"SEGGER RTT\", text[] = \"boot\\ntemp 21\\n\";
    _SEGGER_RTT.ups = 1;
    _SEGGER_RTT.up.buffer = (char *)ring;
    _SEGGER_RTT.up.size = sizeof ring;
    for (int i = 0; i < 10; i++) _SEGGER_RTT.id[i] = mark[i];
    for (int i = 0; i < 13; i++) ring[i] = text[i];
    __asm volatile(\"dmb\" : : : \"memory\");
    _SEGGER_RTT.up.write = 13;
    for (;;) {}
}
";

/// Whether the two programs are there.
fn ready() -> bool {
    let there = |p: &str| Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success());
    let missing: Vec<&str> = [QEMU, "arm-none-eabi-gcc"].into_iter().filter(|p| !there(p)).collect();
    if !missing.is_empty() {
        println!("skipped: {} not installed", missing.join(" and "));
    }
    missing.is_empty()
}

struct Board {
    qemu: Child,
    at: String,
}

impl Drop for Board {
    fn drop(&mut self) {
        let _ = self.qemu.kill();
        let _ = self.qemu.wait();
    }
}

fn project(name: &str, code: &str) -> Project {
    let p = Project::new(name, &[("m.ld", LINK), ("fw.c", &format!("{code}{VECTORS}"))]);
    run("arm-none-eabi-gcc", &["-mcpu=cortex-m4", "-mthumb", "-O1", "-g", "-ffreestanding", "-nostdlib", "-Wl,--build-id=none", "-T", "m.ld", "fw.c", "-o", "fw.elf"], &p.root);
    p
}

/// QEMU with the program, standing before its first instruction.
fn board(p: &Project) -> Board {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let at = format!("127.0.0.1:{port}");
    let gdb = format!("tcp:{at}");
    let qemu = Command::new(QEMU)
        .args(["-M", "mps2-an386", "-display", "none", "-monitor", "none", "-serial", "none", "-semihosting-config", "enable=on,target=gdb", "-S", "-gdb", &gdb, "-kernel", "fw.elf"])
        .current_dir(&p.root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    Board { qemu, at }
}

/// Runs the command, again while QEMU has not opened its port yet.
fn ask(p: &Project, b: &Board, args: &[&str]) -> (i32, String) {
    let all = [args, &["--server", b.at.as_str()][..]].concat();
    for _ in 0..50 {
        let (code, out) = p.cli(&all);
        if !out.contains("cannot be reached") {
            return (code, out);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("QEMU did not open {}", b.at);
}

#[test]
fn row_34_semihosting_text_comes_from_qemu() {
    if !ready() {
        return;
    }
    let p = project("qemu-semihost", SEMIHOST);
    let (code, out) = ask(&p, &board(&p), &["semihost", "--seconds", "5"]);
    assert!(out.contains("  | hello\n  | count=42\n") && out.contains("15 bytes"), "{out}");
    assert!(out.contains("Asked for and refused"), "{out}");
    // QEMU 9.2 closes the connection at the end; one that sends the exit code gives a failure, since it is 3.
    assert!(code == 5 || code == 3 && out.contains("ended with code 3"), "{code} {out}");
}

#[test]
fn row_33_rtt_is_read_out_of_qemu() {
    if !ready() {
        return;
    }
    let p = project("qemu-rtt", RTT);
    let (code, out) = ask(&p, &board(&p), &["rtt", "--elf", "fw.elf", "--seconds", "1"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("  | boot\n  | temp 21\n") && out.contains("13 bytes"), "{out}");
}

#[test]
fn row_52_qemu_is_reset_and_goes_to_main() {
    if !ready() {
        return;
    }
    let p = project("qemu-reset", RTT);
    // QEMU says OK to a command that it does not know, and stands at the first instruction anyway: no pass.
    let (code, out) = ask(&p, &board(&p), &["reset-halt", "fw.elf"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("nothing shows that the chip was reset") && !out.contains("PASS        "), "{out}");
    let ways: [(&[&str], &str); 2] = [(&[], "It stands at the first instruction: Reset_Handler"), (&["--to", "main"], "It stands at the function: main")];
    for (more, line) in ways {
        let (code, out) = ask(&p, &board(&p), &[&["reset-halt", "fw.elf", "--reset", "system_reset"][..], more].concat());
        assert!(out.contains(line) && out.contains("are the same") && !out.contains("FAIL        ") && !out.contains("The chip was reset"), "{out}");
        assert!(code == 0 || code == 5 && out.contains("DHCSR"), "{code} {out}");
    }
}

#[test]
fn row_37_qemu_stops_at_main_and_goes_on_by_line() {
    if !ready() {
        return;
    }
    let p = project("qemu-debug", RTT);
    let (code, out) = ask(&p, &board(&p), &["chip-debug", "fw.elf", "--do", "break main; run; where; over; print _SEGGER_RTT.ups"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Breakpoint: main, fw.c:") && out.contains("#1 Reset_Handler, fw.c:") && out.contains("Stopped: main, fw.c:"), "{out}");
}

/// The same through the session that the window has, on a thread of its own. The vector table lies at address 0 and QEMU gives
/// the program memory, so the program is compared and there is no doubt.
#[test]
fn row_37_qemu_is_debugged_by_the_session_of_the_window() {
    use kernel::chip_debug::{ChipEvent, Order, Request, Session, Sight};
    if !ready() {
        return;
    }
    let p = project("qemu-session", RTT);
    let b = board(&p);
    let code = p.read("fw.c");
    let line = |text: &str| code.lines().position(|l| l.contains(text)).unwrap() as u32 + 1;
    let (send, events) = std::sync::mpsc::channel();
    let request = Request { elf: p.root.join("fw.elf"), root: p.root.clone(), server: b.at.clone(), patience: Duration::from_secs(5), points: vec![(p.root.join("fw.c"), line(".ups = 1"))], watches: vec!["_SEGGER_RTT.ups".into()] };
    let s = Session::start(request, move |e| _ = send.send(e));
    let stands = |what: &str| -> (String, Sight) {
        loop {
            match events.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|e| panic!("{what}: {e}")) {
                ChipEvent::Stands(why, sight) => return (why, sight),
                ChipEvent::Connected(about) => assert_eq!(about.doubt, None),
                ChipEvent::Ended { words, .. } => panic!("{what}: {words}"),
                _ => {}
            }
        }
    };
    let at = |s: &Sight| s.calls.iter().map(|c| c.function.clone()).collect::<Vec<_>>();
    assert_eq!(at(&stands("the first stop").1), ["Reset_Handler"]);
    s.order(Order::Go);
    let (why, seen) = stands("the breakpoint");
    assert_eq!((why.as_str(), at(&seen)), ("at a breakpoint", vec!["main".to_string(), "Reset_Handler".into()]));
    assert!(seen.watches[0].1.as_ref().is_ok_and(|w| w.value == "0"), "{seen:?}");
    // The loop at its end never ends by itself.
    s.order(Order::Go);
    std::thread::sleep(Duration::from_millis(300));
    s.pause();
    let (why, seen) = stands("the pause");
    assert_eq!(why, "paused");
    assert!(seen.watches[0].1.as_ref().is_ok_and(|w| w.value == "1"), "{seen:?}");
    s.leave();
    assert!(s.left(Duration::from_secs(10)), "the thread has ended");
}

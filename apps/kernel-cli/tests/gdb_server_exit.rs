//! Rows 33 (RTT), 34 (semihosting), 35 (a built image into the flash), 48 (tasks of an RTOS) and 52 (reset and halt at the first line), against a stand-in for a probe's GDB server: it speaks the
//! remote protocol over TCP and has registers, memory, a breakpoint and a list of semihosting calls. No real chip was tried.
//! The numbers of the operations are those of Arm's "Semihosting for AArch32 and AArch64".

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run, tools};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::JoinHandle;

const DHCSR: u32 = 0xe000_edf0;
/// Where the stand-in has its `BKPT 0xAB`.
const CALL: u32 = 0x0800_1000;
/// As an operation: the core stops at an instruction that is no semihosting call.
const FAULT: u32 = 0xffff;

#[derive(Default)]
struct Chip {
    regs: [u32; 16],
    mem: BTreeMap<u32, u8>,
    points: Vec<u32>,
    /// Where a reset leads. Nothing: the server does not know the command.
    entry: Option<u32>,
    /// The one reset command that it knows; empty is "reset halt". To another one it gives an error as text, as pyOCD does.
    takes: &'static str,
    /// The functions that the program comes to.
    comes_to: Vec<u32>,
    calls: Vec<(u32, u32)>,
    /// What a server that does semihosting itself asks GDB for, and at the end how the core stops.
    asks: Vec<&'static str>,
    replies: Vec<String>,
    /// What the firmware writes into its RTT channel each time that it goes on: the channel's descriptor, and the texts.
    rtt: (u32, Vec<&'static str>),
    /// The flash from 0x08000000 on, in sectors of 1 KiB: how many there are, and whether a write goes wrong in one bit.
    flash: (u32, bool),
    /// Every packet that changes the flash, without the bytes.
    flashed: Vec<String>,
    /// The tasks of an RTOS that the server knows: id, its words, pc and lr. The first one is the current one.
    tasks: Vec<(&'static str, &'static str, u32, u32)>,
    chosen: usize,
    /// Where the ELF has uxCurrentNumberOfTasks, once GDB has said it. As OpenOCD the server knows no task before.
    knows: u32,
    /// r0 as each call got it back.
    answers: Vec<u32>,
    waiting: bool,
    /// It asks for a file when it is to stop.
    stuck: bool,
}

impl Chip {
    fn put(&mut self, at: u32, b: &[u8]) {
        self.mem.extend(b.iter().enumerate().map(|(i, x)| (at + i as u32, *x)));
    }

    fn words(&mut self, at: u32, w: &[u32]) {
        for (i, v) in w.iter().enumerate() {
            self.put(at + 4 * i as u32, &v.to_le_bytes());
        }
    }

    /// `ADDRESS:BYTES`, where `}` stands before a byte that was changed by 0x20. Flash that is not erased only loses bits.
    fn flash_write(&mut self, p: &[u8]) {
        let colon = p.iter().position(|b| *b == b':').unwrap();
        let at = u32::from_str_radix(std::str::from_utf8(&p[..colon]).unwrap(), 16).unwrap();
        self.flashed.push(format!("vFlashWrite:{at:x}"));
        let (mut to, mut bytes) = (at, p[colon + 1..].iter());
        while let Some(b) = bytes.next() {
            let b = if *b == b'}' { bytes.next().unwrap() ^ 0x20 } else { *b };
            let b = if self.flash.1 && to == at { b & 0xfe } else { b };
            *self.mem.get_mut(&to).unwrap() &= b;
            to += 1;
        }
    }

    fn word(&self, at: u32) -> u32 {
        u32::from_le_bytes([0, 1, 2, 3].map(|i| self.mem[&(at + i)]))
    }

    /// Writes into the ring buffer as the firmware does. The test never lets it get full.
    fn print(&mut self, t: &str) {
        let d = self.rtt.0;
        let (buffer, size, mut write) = (self.word(d + 4), self.word(d + 8), self.word(d + 12));
        for b in t.bytes() {
            self.mem.insert(buffer + write, b);
            write = (write + 1) % size;
        }
        self.words(d + 12, &[write]);
    }

    /// The answer to a packet. Nothing: the core runs.
    fn answer(&mut self, p: &str) -> Option<String> {
        let number = |h: &str| u32::from_str_radix(h, 16).unwrap();
        let bytes = |h: &str| (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect::<Vec<u8>>();
        let ok = Some("OK".to_string());
        if let Some(r) = p.strip_prefix("qXfer:memory-map:read::").filter(|_| self.flash.0 > 0) {
            let map = format!("<?xml version=\"1.0\"?><!DOCTYPE memory-map PUBLIC \"+//IDN gnu.org//DTD GDB Memory Map V1.0//EN\" \"http://sourceware.org/gdb/gdb-memory-map.dtd\"><memory-map><memory type=\"ram\" start=\"0x20000000\" length=\"0x5000\"/><memory type=\"flash\" start=\"0x08000000\" length=\"{:#x}\"><property name=\"blocksize\">0x400</property></memory><!-- bank #1 --></memory-map>", self.flash.0 * 1024);
            // In two parts, as a server with short packets sends it, and with the # escaped.
            return Some(if number(r.split(',').next().unwrap()) == 0 { format!("m{}", &map[..100]) } else { format!("l{}", &map[100..]).replace('#', "}\u{3}") });
        }
        if let Some((at, n)) = p.strip_prefix("vFlashErase:").and_then(|r| r.split_once(',')) {
            self.flashed.push(p.into());
            self.put(number(at), &vec![0xff; number(n) as usize]);
            return ok;
        }
        if p == "vFlashDone" {
            self.flashed.push(p.into());
            return ok;
        }
        if !self.tasks.is_empty() {
            let hex = |t: &str| t.bytes().map(|b| format!("{b:02x}")).collect::<String>();
            match p {
                "qSymbol::" => return Some(format!("qSymbol:{}", hex("uxCurrentNumberOfTasks"))),
                "qfThreadInfo" if self.knows == 0 => return Some("l".into()),
                "qC" => return Some(format!("QC{}", self.tasks[0].0)),
                "qfThreadInfo" => return Some(format!("m{}", self.tasks[0].0)),
                "qsThreadInfo" if self.chosen == usize::MAX => return Some("l".into()),
                "qsThreadInfo" => {
                    self.chosen = usize::MAX;
                    let rest: Vec<&str> = self.tasks[1..].iter().map(|t| t.0).collect();
                    return Some(if rest.is_empty() { "l".into() } else { format!("m{}", rest.join(",")) });
                }
                _ => {}
            }
            if let Some((at, name)) = p.strip_prefix("qSymbol:").and_then(|r| r.split_once(':')) {
                if name == hex("uxCurrentNumberOfTasks") {
                    self.knows = number(at);
                    return Some(format!("qSymbol:{}", hex("uxTopUsedPriority")));
                }
                assert_eq!((at, name), ("", hex("uxTopUsedPriority").as_str()), "the ELF has no such symbol");
                return ok;
            }
            if let Some(id) = p.strip_prefix("qThreadExtraInfo,") {
                return Some(hex(self.tasks.iter().find(|t| t.0 == id).unwrap().1));
            }
            if let Some(id) = p.strip_prefix("Hg") {
                self.chosen = self.tasks.iter().position(|t| t.0 == id).unwrap();
                (self.regs[15], self.regs[14]) = (self.tasks[self.chosen].2, self.tasks[self.chosen].3);
                return ok;
            }
        }
        if p == "g" {
            return Some(self.regs.iter().flat_map(|r| r.to_le_bytes()).map(|b| format!("{b:02x}")).collect::<String>() + "xxxxxxxx");
        }
        if p == "c" && !self.rtt.1.is_empty() {
            let t = self.rtt.1.remove(0);
            self.print(t);
            return None;
        }
        if p == "c" && !self.asks.is_empty() {
            return Some(self.asks.remove(0).into());
        }
        if p.starts_with('F') {
            self.replies.push(p.into());
            // Behind an answer the core goes on by itself; an answer with C stops it.
            return if p.ends_with(",C") {
                Some("T02".into())
            } else if self.asks.is_empty() {
                None
            } else {
                Some(self.asks.remove(0).into())
            };
        }
        if p == "c" {
            if self.waiting {
                assert_eq!(self.regs[15], CALL + 2, "the call was stepped over");
                self.answers.push(self.regs[0]);
                self.waiting = false;
            }
            if let Some(at) = self.comes_to.iter().find(|a| self.points.contains(a)) {
                self.regs[15] = *at;
                return Some("T05thread:1;".into());
            }
            if self.calls.is_empty() {
                return None;
            }
            let (op, arg) = self.calls.remove(0);
            self.waiting = op != FAULT;
            (self.regs[0], self.regs[1], self.regs[15]) = (op, arg, if op == FAULT { CALL + 16 } else { CALL });
            return Some("T05".into());
        }
        if let Some(h) = p.strip_prefix("qRcmd,") {
            assert!(bytes(h).starts_with(b"reset"));
            let Some(entry) = self.entry else { return Some(String::new()) };
            let takes = if self.takes.is_empty() { "reset halt" } else { self.takes };
            if bytes(h) != takes.as_bytes() {
                // "Error"
                return Some("4572726f72".into());
            }
            self.regs[15] = entry;
            return ok;
        }
        if let Some((at, n)) = p.strip_prefix('m').and_then(|r| r.split_once(',')) {
            let (at, n) = (number(at), number(n));
            let all: Option<Vec<u8>> = (0..n).map(|i| self.mem.get(&(at + i)).copied()).collect();
            return Some(all.map_or("E01".into(), |b| b.iter().map(|x| format!("{x:02x}")).collect()));
        }
        if let Some((head, data)) = p.strip_prefix('M').and_then(|r| r.split_once(':')) {
            self.put(number(head.split(',').next().unwrap()), &bytes(data));
            return ok;
        }
        if let Some((n, v)) = p.strip_prefix('P').and_then(|r| r.split_once('=')) {
            let v = bytes(v);
            self.regs[number(n) as usize] = u32::from_le_bytes([v[0], v[1], v[2], v[3]]);
            return ok;
        }
        if let Some(r) = p.strip_prefix("Z1,") {
            self.points.push(number(r.split(',').next().unwrap()));
            return ok;
        }
        if let Some(r) = p.strip_prefix("z1,") {
            let at = number(r.split(',').next().unwrap());
            self.points.retain(|x| *x != at);
            return ok;
        }
        Some(String::new())
    }

    fn talk(mut self, mut s: TcpStream) -> Chip {
        let say = |s: &mut TcpStream, t: &str| {
            let sum = t.bytes().fold(0u8, u8::wrapping_add);
            let _ = s.write_all(format!("${t}#{sum:02x}").as_bytes());
        };
        let mut one = [0u8];
        loop {
            match s.read(&mut one) {
                Ok(1) => {}
                _ => return self,
            }
            match one[0] {
                3 => say(&mut s, if self.stuck { "Fwrite,1,20000000,1" } else { "S02" }),
                b'$' => {
                    let mut p = vec![];
                    while s.read_exact(&mut one).is_ok() && one[0] != b'#' {
                        p.push(one[0]);
                    }
                    let _ = s.read_exact(&mut [0u8; 2]);
                    if p.starts_with(b"vFlashWrite:") {
                        let _ = s.write_all(b"+");
                        self.flash_write(&p[12..]);
                        say(&mut s, "OK");
                        continue;
                    }
                    let p = String::from_utf8(p).unwrap();
                    let _ = s.write_all(b"+");
                    if p.starts_with("qRcmd,") {
                        // OpenOCD prints on its way: "halted", in hexadecimal digits.
                        say(&mut s, "O68616c746564");
                    }
                    if let Some(t) = self.answer(&p) {
                        say(&mut s, &t);
                    }
                }
                _ => {}
            }
        }
    }

    fn serve(self) -> (String, JoinHandle<Chip>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
        (at, std::thread::spawn(move || self.talk(l.accept().unwrap().0)))
    }
}

#[test]
fn row_52_the_chip_is_reset_and_halted_at_the_first_line() {
    if !tools(&["arm-none-eabi-gcc", "arm-none-eabi-objcopy", "arm-none-eabi-nm"]) {
        return;
    }
    let p = Project::new("reset-halt", &[("a.c", "int x;\nint main(void) { x = 1; return x; }\nvoid Reset_Handler(void) { main(); for (;;) {} }\n")]);
    run("arm-none-eabi-gcc", &["-mcpu=cortex-m4", "-mthumb", "-g", "-O0", "-nostdlib", "-Ttext=0x08000000", "-Wl,--build-id=none", "-Wl,-e,Reset_Handler", "a.c", "-o", "a.elf"], &p.root);
    run("arm-none-eabi-objcopy", &["-O", "binary", "-j", ".text", "a.elf", "a.bin"], &p.root);
    let symbols = run("arm-none-eabi-nm", &["a.elf"], &p.root);
    let at = |n: &str| symbols.lines().find(|l| l.ends_with(&format!(" {n}"))).and_then(|l| u32::from_str_radix(l.split(' ').next()?, 16).ok()).unwrap() & !1;
    let (first, main) = (at("Reset_Handler"), at("main"));
    let image = std::fs::read(p.root.join("a.bin")).unwrap();
    let chip = || {
        let mut c = Chip { entry: Some(first), comes_to: vec![main], ..Chip::default() };
        c.put(0x0800_0000, &image);
        c.words(DHCSR, &[0x0003_0003]);
        c
    };
    let go = |c: Chip, more: &[&str]| {
        let (server, chip) = c.serve();
        let (code, out) = p.cli(&[&["reset-halt", "a.elf", "--server", server.as_str()][..], more].concat());
        (code, out, chip.join().unwrap())
    };
    let (code, out, _) = go(chip(), &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(&format!("It stands at the first instruction: Reset_Handler, a.c:3 at {first:#010x}")) && out.contains("The server said: halted"), "{out}");
    let (code, out, after) = go(chip(), &["--to", "main"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(&format!("It stands at the function: main, a.c:2 at {main:#010x}")), "{out}");
    assert!(after.points.is_empty(), "the breakpoint is gone");
    // The function is never reached.
    let (code, out, after) = go(Chip { comes_to: vec![], ..chip() }, &["--to", "main", "--seconds", "1"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("t was not reached in 1 s") && after.points.is_empty(), "{out}");
    // A boot ROM comes first; the core says that it runs; another build is on the chip.
    let (code, out, _) = go(Chip { entry: Some(0), ..chip() }, &[]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("boot ROM"), "{out}");
    let mut runs = chip();
    runs.words(DHCSR, &[0x0001_0001]);
    let (code, out, _) = go(runs, &[]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("FAIL        The core is halted"), "{out}");
    let mut other = chip();
    *other.mem.get_mut(&first).unwrap() ^= 1;
    let (code, out, _) = go(other, &[]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("nother build is on the chip"), "{out}");
    // The server says OK and does not reset: the core stands in main from before. That is no pass.
    let (code, out, _) = go(Chip { entry: Some(main), ..chip() }, &["--to", "main"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("it was not reset") && !out.contains("PASS        "), "{out}");
    // It resets nothing and the core stands at the first instruction already: that is no pass, and the pc is put back.
    let mut stands = Chip { takes: "nothing", ..chip() };
    stands.regs[15] = first;
    let (code, out, after) = go(stands, &[]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("nothing shows that the chip was reset") && !out.contains("PASS        "), "{out}");
    assert_eq!(after.regs[15], first);
    // It says OK and does not reset, and the core stands somewhere in the program: that it comes to main proves no reset.
    let (code, out, _) = go(Chip { entry: Some(first + 2), ..chip() }, &["--to", "main"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("The chip was reset") && out.contains("not known to be where a reset leads"), "{out}");
    // A boot ROM comes first, and the vector table says so; or the core says itself that it was reset.
    let mut rom = Chip { entry: Some(0x0000_0400), ..chip() };
    rom.words(0xe000_ed08, &[0x0000_0000]);
    rom.words(0, &[0x2000_1000, 0x0000_0401]);
    let (code, out, _) = go(rom, &["--to", "main"]);
    assert_eq!(code, 0, "{out}");
    let mut says = Chip { entry: Some(0x0000_0400), ..chip() };
    says.words(DHCSR, &[0x0203_0003]);
    let (code, out, _) = go(says, &["--to", "main"]);
    assert_eq!(code, 0, "{out}");
    // Memory that OpenOCD could not read comes as zeros: neither a running core nor another build is claimed.
    let mut blind = chip();
    blind.mem.values_mut().for_each(|b| *b = 0);
    let (code, out, _) = go(blind, &[]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("DHCSR reads as 0") && out.contains("nly zeros came") && !out.contains("FAIL        "), "{out}");
    // A server that does not take the command: nothing is claimed.
    let (code, out, _) = go(Chip { entry: None, ..chip() }, &[]);
    assert_eq!(code, 5, "{out}");
    assert!(!out.contains("PASS        "), "{out}");
    assert_eq!(p.cli(&["reset-halt", "a.elf", "--server", "127.0.0.1:1", "--to", "nowhere"]).0, 2);
    assert_eq!(p.cli(&["reset-halt", "a.elf", "--server", "127.0.0.1:1", "--reset", "flash erase"]).0, 2);
}

#[test]
fn row_35_an_image_that_is_built_goes_into_the_flash_through_the_named_probe() {
    if !tools(&["arm-none-eabi-gcc", "arm-none-eabi-objcopy", "arm-none-eabi-nm"]) {
        return;
    }
    // `data` has a start value, so the ELF keeps it in the flash and the program copies it to the RAM.
    let script = "MEMORY { F (rx) : ORIGIN = 0x08000000, LENGTH = 4K\n R (rw) : ORIGIN = 0x20000000, LENGTH = 4K }\nSECTIONS { .text : { *(.text*) *(.rodata*) } > F\n .ARM.exidx : { *(.ARM.exidx*) } > F\n .data : { *(.data*) } > R AT > F\n .bss : { *(.bss*) } > R }\n";
    let p = Project::new("flash-image", &[("a.ld", script), ("a.c", "int data = 0x24232a7d;\nint none;\nvoid Reset_Handler(void) { none = data; for (;;) {} }\n")]);
    run("arm-none-eabi-gcc", &["-mcpu=cortex-m4", "-mthumb", "-nostdlib", "-Wl,--build-id=none", "-Wl,-e,Reset_Handler", "-T", "a.ld", "a.c", "-o", "a.elf"], &p.root);
    run("arm-none-eabi-objcopy", &["-O", "binary", "a.elf", "a.bin"], &p.root);
    run("arm-none-eabi-objcopy", &["-O", "ihex", "a.elf", "a.hex"], &p.root);
    let image = std::fs::read(p.root.join("a.bin")).unwrap();
    assert!(image.ends_with(&[0x7d, 0x2a, 0x23, 0x24]) && image.len() < 1024, "the last word is the four bytes that have to be escaped");
    // 4 KiB of flash with another program in it.
    let chip = || {
        let mut c = Chip { flash: (4, false), ..Chip::default() };
        c.put(0x0800_0000, &[0x55; 4096]);
        c
    };
    let go = |c: Chip, args: &[&str]| {
        let (server, chip) = c.serve();
        let (code, out) = p.cli(&[&["flash-image", "--server", server.as_str()][..], args].concat());
        (code, out, chip.join().unwrap())
    };
    let holds = |c: &Chip, at: u32| (at..).zip(&image).all(|(a, b)| c.mem[&a] == *b);
    // Without a yes nothing is changed.
    let (code, out, after) = go(chip(), &["a.elf"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("Sectors to erase: 1024 bytes, 0x08000000 to 0x080003ff") && out.contains("othing was changed"), "{out}");
    assert!(after.flashed.is_empty() && after.mem.values().all(|b| *b == 0x55));
    // The ELF, the HEX file and the binary give the same flash. The sector behind it is not touched.
    for args in [&["a.elf", "--yes"][..], &["a.hex", "--yes"], &["a.bin", "--base", "0x08000000", "--yes"]] {
        let (code, out, after) = go(chip(), args);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains(&format!("{} bytes read back", image.len())), "{out}");
        assert!(holds(&after, 0x0800_0000) && after.mem[&0x0800_0400] == 0x55 && after.mem[&0x0800_03ff] == 0xff);
        assert_eq!((after.flashed[0].as_str(), after.flashed.last().unwrap().as_str()), ("vFlashErase:8000000,400", "vFlashDone"));
    }
    // More than one packet, over two sectors, from the middle of one.
    p.put("long.txt", &"x}#$*".repeat(200));
    let (code, out, after) = go(chip(), &["long.txt", "--base", "0x08000600", "--yes"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(after.flashed, ["vFlashErase:8000400,800", "vFlashWrite:8000600", "vFlashWrite:8000800", "vFlashDone"]);
    // One bit is not as it should be: the reading back finds it.
    p.put("odd.txt", "odd");
    let (code, out, _) = go(Chip { flash: (4, true), ..chip() }, &["odd.txt", "--base", "0x08000000", "--yes"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("0x08000000 has 0x6e and should have 0x6f"), "{out}");
    // Not all of it lies in flash, a server without a map, a damaged HEX file: refused, and nothing is erased.
    let (code, out, after) = go(chip(), &["long.txt", "--base", "0x08000f00", "--yes"]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("0x08001000, where the chip has no flash") && after.flashed.is_empty(), "{out}");
    let (code, out, _) = go(Chip { flash: (0, false), ..chip() }, &["a.elf", "--yes"]);
    assert_eq!(code, 2, "{out}");
    let hex = p.read("a.hex");
    p.put("bad.hex", &hex.replacen(":02", ":03", 1));
    p.put("cut.hex", hex.split(":00000001FF").next().unwrap());
    for f in ["bad.hex", "cut.hex", "a.bin"] {
        assert_eq!(p.cli(&["flash-image", f, "--server", "127.0.0.1:1", "--yes"]).0, 2);
    }
}

#[test]
fn row_48_the_tasks_of_an_rtos_are_listed_with_their_places() {
    if !tools(&["arm-none-eabi-gcc", "arm-none-eabi-objcopy", "arm-none-eabi-nm"]) {
        return;
    }
    let p = Project::new("rtos-threads", &[("a.c", "static volatile unsigned long uxCurrentNumberOfTasks = 3;\nvoid wait(void) { uxCurrentNumberOfTasks; }\nvoid blink(void) { for (;;) wait(); }\nvoid idle(void) { for (;;) {} }\nvoid Reset_Handler(void) { blink(); idle(); }\n")]);
    run("arm-none-eabi-gcc", &["-mcpu=cortex-m4", "-mthumb", "-g", "-O0", "-nostdlib", "-Ttext=0x08000000", "-Wl,-Tdata=0x20000000", "-Wl,--build-id=none", "-Wl,-e,Reset_Handler", "a.c", "-o", "a.elf"], &p.root);
    let symbols = run("arm-none-eabi-nm", &["a.elf"], &p.root);
    let at = |n: &str| symbols.lines().find(|l| l.ends_with(&format!(" {n}"))).and_then(|l| u32::from_str_radix(l.split(' ').next()?, 16).ok()).unwrap() & !1;
    run("arm-none-eabi-objcopy", &["-O", "binary", "-j", ".text", "a.elf", "a.bin"], &p.root);
    let image = std::fs::read(p.root.join("a.bin")).unwrap();
    let (wait, blink, idle, counter) = (at("wait"), at("blink"), at("idle"), at("uxCurrentNumberOfTasks"));
    let chip = |tasks: &[(&'static str, &'static str, u32, u32)], count: u32| {
        let mut c = Chip { tasks: tasks.to_vec(), ..Chip::default() };
        c.words(DHCSR, &[0x0003_0003]);
        c.words(counter, &[count]);
        c.put(0x0800_0000, &image);
        c
    };
    let go = |c: Chip| {
        let (server, chip) = c.serve();
        let (code, out) = p.cli(&["rtos-threads", "a.elf", "--server", server.as_str()]);
        (code, out, chip.join().unwrap())
    };
    // blink has called wait: its lr is an address inside of blink, with the Thumb bit. The others have no return address.
    let three = [("20000100", "Name: IDLE, State: Running", idle, 0), ("20000200", "Name: blink", wait, blink + 9), ("20000300", "Name: log", blink, 0)];
    let (code, out, after) = go(chip(&three, 3));
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(&format!("* 20000100 (Name: IDLE, State: Running): idle, a.c:4 at {idle:#010x}\n")), "{out}");
    assert!(out.contains(&format!("  20000200 (Name: blink): wait, a.c:2 at {wait:#010x}, called from blink, a.c:3\n")), "{out}");
    assert!(out.contains("  20000300 (Name: log): blink, a.c:3") && out.contains("3 listed, FreeRTOS counts 3"), "{out}");
    assert_eq!(after.chosen, 0, "the server has the current task again");
    assert_eq!(after.knows, counter, "the server was told the symbol");
    // Another build is on the chip: the names would be wrong.
    let mut other = chip(&three, 3);
    *other.mem.get_mut(&wait).unwrap() ^= 1;
    let (code, out, _) = go(other);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("nother build is on the chip"), "{out}");
    // QEMU gives its core a name. That is no task, and no task is said to be missing.
    let (code, out, _) = go(chip(&[("01", "CPU#0 [halted ]", idle, 0)], 3));
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("no name of a task") && out.contains("uxTopUsedPriority") && !out.contains("FAIL        "), "{out}");
    // FreeRTOS has one more than the server lists; it has none yet; a place that is not in this ELF.
    let (code, out, _) = go(chip(&three, 4));
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("3 listed, FreeRTOS counts 4"), "{out}");
    assert_eq!(go(chip(&three, 0)).0, 5);
    let (code, out, _) = go(chip(&[three[0], three[1], ("20000300", "Name: log", 0x0900_0000, 0)], 3));
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("20000300 stands at 0x09000000, where this ELF has no code"), "{out}");
    // A server that does not know the RTOS: one thread without a name is no list of tasks, and no thread neither.
    let (code, out, _) = go(chip(&[("1", "", idle, 0)], 1));
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("t lists 1 thread and no name"), "{out}");
    let (code, out, _) = go(chip(&[], 3));
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("he GDB server does not list threads") && !out.contains("listed, FreeRTOS"), "{out}");
    // The core runs: no task is shown.
    let mut runs = chip(&three, 3);
    runs.words(DHCSR, &[0x0001_0001]);
    let (code, out, _) = go(runs);
    assert_eq!(code, 3, "{out}");
    assert!(!out.contains("IDLE"), "{out}");
}

#[test]
fn row_33_rtt_is_read_out_of_the_memory_through_any_probe() {
    if !tools(&["arm-none-eabi-gcc", "arm-none-eabi-objcopy", "arm-none-eabi-nm"]) {
        return;
    }
    let p = Project::new("rtt", &[("a.c", "char _SEGGER_RTT[168] = {1};\nvoid Reset_Handler(void) { for (;;) {} }\n")]);
    run("arm-none-eabi-gcc", &["-mcpu=cortex-m4", "-mthumb", "-nostdlib", "-Ttext=0x08000000", "-Wl,-Tdata=0x20000000", "-Wl,-e,Reset_Handler", "a.c", "-o", "a.elf"], &p.root);
    const BLOCK: u32 = 0x2000_0000;
    const BUFFER: u32 = 0x2000_0400;
    // One up channel with a ring of 64 bytes, of which the chip wrote up to `write` and 60 were read. `mode` 0 drops, 2 waits.
    let chip = |texts: &[&'static str], mode: u32| {
        let mut c = Chip { rtt: (BLOCK + 24, texts.to_vec()), entry: Some(0x0800_0000), ..Chip::default() };
        c.put(BLOCK, b"SEGGER RTT\0\0\0\0\0\0");
        c.words(BLOCK + 16, &[1, 0]);
        c.words(BLOCK + 24, &[0, BUFFER, 64, 60, 60, mode]);
        c.put(BUFFER, &[b'?'; 64]);
        c
    };
    let go = |c: Chip, more: &[&str]| {
        let (server, chip) = c.serve();
        let (code, out) = p.cli(&[&["rtt", "--server", server.as_str(), "--seconds", "1"][..], more].concat());
        (code, out, chip.join().unwrap())
    };
    // "boot\ntemp 21\n" is 13 bytes: it goes over the end of the ring, 4 bytes and 9. Then 3 more: 60 + 16 - 64 = 12.
    let (code, out, after) = go(chip(&["boot\ntemp 21\n", "ok\n"], 0), &["--elf", "a.elf", "--out", "rtt.txt"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("  | boot\n  | temp 21\n  | ok\n") && out.contains("16 bytes") && !out.contains('?'), "{out}");
    assert_eq!(p.read("rtt.txt"), "boot\ntemp 21\nok\n");
    assert_eq!((after.word(BLOCK + 24 + 12), after.word(BLOCK + 24 + 16)), (12, 12), "the chip has its room back");
    // 40 bytes at once in a ring of 64: a firmware that drops may have dropped more, one that waits has not.
    let long = "0123456789012345678901234567890123456789";
    let (code, out, _) = go(chip(&[long], 0), &["--at", "0x20000000"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains(long) && out.contains("ore than half full"), "{out}");
    assert_eq!(go(chip(&[long], 2), &["--at", "0x20000000"]).0, 0);
    // After a reset the block of the run before does not count: this program never makes a new one.
    let mut old = chip(&[], 0);
    old.words(BLOCK + 24 + 12, &[63]);
    let (code, out, _) = go(old, &["--at", "0x20000000", "--reset"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("o RTT control block") && !out.contains("  | "), "{out}");
    // A request for a file is no stop of the core.
    let (code, out, _) = go(Chip { stuck: true, ..chip(&["one\n"], 0) }, &["--at", "0x20000000"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("is not a stop of the core"), "{out}");
    // Nothing new, a channel that is not there, a ring that makes no sense, a core that stops by itself.
    let (code, out, _) = go(chip(&[], 0), &["--elf", "a.elf"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("othing came"), "{out}");
    let (code, out, _) = go(chip(&[], 0), &["--elf", "a.elf", "--channel", "1"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("he firmware has 1 up channels"), "{out}");
    let mut bad = chip(&[], 0);
    bad.words(BLOCK + 24 + 12, &[64]);
    let (code, out, _) = go(bad, &["--elf", "a.elf"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("no buffer that makes sense"), "{out}");
    let (code, out, _) = go(Chip { calls: vec![(FAULT, 0)], ..chip(&["last words\n"], 0) }, &["--elf", "a.elf"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("  | last words") && out.contains("he core stopped by itself"), "{out}");
    assert_eq!(p.cli(&["rtt", "--server", "127.0.0.1:1"]).0, 2);
    assert_eq!(p.cli(&["rtt", "--server", "127.0.0.1:1", "--at", "0x20000000", "--out", "rtt.txt"]).0, 2);
}

#[test]
fn row_34_the_text_of_a_program_comes_through_semihosting() {
    let p = Project::new("semihost", &[]);
    const RAM: u32 = 0x2000_0000;
    let chip = |calls: &[(u32, u32)]| {
        let mut c = Chip { calls: calls.to_vec(), entry: Some(0x0800_0000), ..Chip::default() };
        c.put(RAM, &[0; 4096]);
        c.put(0x0800_0000, &[0; 8192]);
        c.put(CALL, &[0xab, 0xbe]);
        // SYS_OPEN of ":tt" to write, and of a file to read; SYS_WRITE of 6 bytes to handle 2; SYS_HEAPINFO.
        c.words(RAM, &[RAM + 0x100, 4, 3]);
        c.put(RAM + 0x100, b":tt");
        c.words(RAM + 0x10, &[RAM + 0x110, 0, 11]);
        c.put(RAM + 0x110, b"/etc/passwd");
        c.words(RAM + 0x20, &[2, RAM + 0x120, 6]);
        c.put(RAM + 0x120, b"hello\n");
        c.words(RAM + 0x40, &[RAM + 0x400]);
        c.put(RAM + 0x400, &[0xff; 16]);
        // SYS_EXIT_EXTENDED with code 0 and with code 1.
        c.words(RAM + 0x500, &[0x20026, 0, 0x20026, 1]);
        // How newlib asks for the extensions: open, length, read 4 bytes, seek, read 1 byte.
        c.words(RAM + 0x510, &[RAM + 0x560, 0, 21]);
        c.put(RAM + 0x560, b":semihosting-features");
        c.words(RAM + 0x520, &[4, RAM + 0x580, 4]);
        c.words(RAM + 0x530, &[4, 4]);
        c.words(RAM + 0x540, &[4, RAM + 0x584, 1]);
        // A text that goes over a multiple of 32, and one that ends with the memory.
        c.put(RAM + 0x1fd, b"count=42\n");
        c.put(RAM + 0xffb, b"tick");
        c.put(RAM + 0x300, b"!");
        c
    };
    let go = |c: Chip, more: &[&str]| {
        let (server, chip) = c.serve();
        let (code, out) = p.cli(&[&["semihost", "--server", server.as_str()][..], more].concat());
        (code, out, chip.join().unwrap())
    };
    let all = [(0x01, RAM), (0x05, RAM + 0x20), (0x04, RAM + 0x1fd), (0x03, RAM + 0x300), (0x16, RAM + 0x40), (0x20, RAM + 0x500)];
    let (code, out, after) = go(chip(&all), &["--reset", "--out", "text.txt"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("  | hello\n  | count=42\n  | !\n") && out.contains("16 bytes") && out.contains("it ended with code 0"), "{out}");
    assert_eq!(p.read("text.txt"), "hello\ncount=42\n!");
    assert_eq!(after.answers, [2, 0, 0, 0, 0], "a handle, and nothing left unwritten");
    assert!((0..16).all(|i| after.mem[&(RAM + 0x400 + i)] == 0));
    // ST-LINK knows "reset" alone. A server that resets nothing is not read as if from the beginning.
    let (code, out, _) = go(Chip { takes: "reset", ..chip(&all) }, &["--reset"]);
    assert_eq!(code, 0, "{out}");
    let (code, out, _) = go(Chip { takes: "nothing", ..chip(&all) }, &["--reset"]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("nothing shows that the chip was reset"), "{out}");
    // The extension is offered, so a program that ends with 1 can say it.
    let asks = [(0x01, RAM + 0x510), (0x0c, RAM + 0x520), (0x06, RAM + 0x520), (0x0a, RAM + 0x530), (0x06, RAM + 0x540), (0x04, RAM + 0x1fd), (0x20, RAM + 0x508)];
    let (code, out, after) = go(chip(&asks), &[]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("it ended with code 1"), "{out}");
    assert_eq!(after.answers, [4, 5, 0, 0, 0, 0]);
    assert_eq!((0..5).map(|i| after.mem[&(RAM + 0x580 + i)]).collect::<Vec<_>>(), b"SHFB\x01");
    // SYS_EXIT has no exit code: newlib's exit(1) looks the same as exit(0), so it is no pass.
    let (code, out, _) = go(chip(&[(0x04, RAM + 0x1fd), (0x18, 0x20026)]), &[]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("does not carry the exit code"), "{out}");
    // A file and a command of this computer are refused, and the program ends with an error.
    let (code, out, after) = go(chip(&[(0x01, RAM + 0x10), (0x12, RAM + 0x10), (0x04, RAM + 0x1fd), (0x18, 0x20023)]), &[]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("asked for the file /etc/passwd") && out.contains("asked to run a command") && out.contains("  | count=42"), "{out}");
    assert_eq!(after.answers, [u32::MAX, u32::MAX, 0]);
    // A program that goes on: what came is shown.
    let (code, out, _) = go(chip(&[(0x04, RAM + 0xffb)]), &["--seconds", "1"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("  | tick") && out.contains("had not ended"), "{out}");
    // Nothing came, and a stop for another reason: neither passes.
    let (code, out, _) = go(chip(&[]), &["--seconds", "1"]);
    assert_eq!(code, 5, "{out}");
    let (code, out, _) = go(chip(&[(0x04, RAM + 0x1fd), (FAULT, 0)]), &[]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("another reason than semihosting"), "{out}");
    // A server that does semihosting itself asks GDB: the console is written, a file and a command are refused.
    let served = |asks: &[&'static str]| Chip { asks: asks.to_vec(), ..chip(&[]) };
    let (code, out, after) = go(served(&["Fisatty,1", "Fisatty,20000020", "Fwrite,1,20000120,6", "Fwrite,2,200001fd,9", "W03"]), &["--out", "asked.txt"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("  | hello\n  | count=42\n") && out.contains("15 bytes") && out.contains("ended with code 3"), "{out}");
    assert_eq!((p.read("asked.txt").as_str(), &after.replies[..]), ("hello\ncount=42\n", &["F1".to_string(), "F1".into(), "F6".into(), "F9".into()][..]));
    // It goes on: what came is read, and nothing is open.
    let (code, out, _) = go(served(&["Fwrite,1,20000120,6"]), &["--seconds", "1"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("  | hello") && out.contains("had not ended"), "{out}");
    // Its code 0 can stand for a program that gave none.
    let (code, out, _) = go(served(&["Fwrite,1,20000120,6", "W00"]), &[]);
    assert_eq!(code, 5, "{out}");
    let (code, out, after) = go(served(&["Fopen,20000110/c,0,0", "Fsystem,20000110/c", "Fwrite,1,20000120,6"]), &["--seconds", "1"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("asked for the file /etc/passwd") && out.contains("asked to run a command") && out.contains("  | hello"), "{out}");
    assert_eq!(after.replies, ["F-1,270f", "F-1,270f", "F6"]);
    // A file that is there is not written over.
    assert_eq!(p.cli(&["semihost", "--server", "127.0.0.1:1", "--out", "text.txt"]).0, 2);
}

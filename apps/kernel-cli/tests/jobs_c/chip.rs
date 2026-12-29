//! A chip that is made here, for the tests of the debugger of the command line and for those of the window (included with
//! `#[path]`). It is no list of answers: it takes the machine code that arm-none-eabi-gcc built, runs it instruction by
//! instruction (the 16-bit Thumb set of Armv6-M and BL), and is asked through the remote protocol of GDB, as the server of a
//! probe is. It has as many comparators as a test gives it. It is no real chip.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub const CODE: &str = "struct point { short x, y; };
enum mode { OFF, ON = 3 };
volatile int count;
struct point spot = { 3, -4 };
enum mode mode;
int add(int a, int b)
{
    int sum = a + b;
    return sum;
}
void tick(int by)
{
    count = add(count, by);
    mode = ON;
}
int main(void)
{
    int loops = 0;
    for (;;) {
        tick(2);
        loops = loops + 1;
    }
}
void Reset_Handler(void) { main(); }
";

pub const LINK: &str = "ENTRY(Reset_Handler)
MEMORY { F (rx) : ORIGIN = 0x08000000, LENGTH = 4K
 R (rw) : ORIGIN = 0x20000000, LENGTH = 4K }
SECTIONS { .text : { *(.text*) *(.rodata*) } > F
 .data : { *(.data*) } > R AT > F
 .bss : { *(.bss*) *(COMMON) } > R }
";

#[derive(Clone, Default)]
pub struct Chip {
    pub r: [u32; 16],
    pub n: bool,
    pub z: bool,
    pub c: bool,
    pub v: bool,
    pub mem: HashMap<u32, u8>,
    pub entry: u32,
    /// How many breakpoints and watchpoints it can hold.
    pub room: (usize, usize),
    pub points: Vec<u32>,
    pub watches: Vec<(char, u32, u32)>,
    /// The watchpoint that the last instruction met.
    pub hit: Option<(char, u32)>,
    /// The most breakpoints that were set at once.
    pub most: usize,
    pub erased: u32,
    /// How often the debugger stopped it.
    pub halts: usize,
    /// How many breakpoints were set when the debugger stopped it last.
    pub held: usize,
    /// The same memory as the bus shows it to the second port, also while the core runs.
    pub bus: Option<Arc<Mutex<HashMap<u32, u8>>>>,
    /// Memory that the server cannot read, from and to. The core itself still can.
    pub dark: Vec<(u32, u32)>,
    /// The server gives zeros for the flash, as OpenOCD does for memory that it cannot read.
    pub zeros: bool,
    /// The server refuses to let go of the chip.
    pub keeps: bool,
    /// The debugger let go of it.
    pub left: bool,
    /// The debugger told the server to let it run on. OpenOCD does not do that by itself when the debugger goes.
    pub resumed: bool,
    /// The server says yes to a breakpoint of its own and sets none, as OpenOCD does for an address in the flash.
    pub soft: bool,
    /// The connection, for a test that breaks it.
    pub wire: Arc<Mutex<Option<TcpStream>>>,
}

impl Chip {
    fn get(&self, at: u32, n: u32) -> u32 {
        (0..n).fold(0, |v, i| v | u32::from(*self.mem.get(&(at + i)).unwrap_or_else(|| panic!("nothing at {:#010x}, pc {:#010x}", at + i, self.r[15]))) << (8 * i))
    }

    pub fn put(&mut self, at: u32, b: &[u8]) {
        self.mem.extend(b.iter().enumerate().map(|(i, x)| (at + i as u32, *x)));
        if let Some(bus) = &self.bus {
            bus.lock().unwrap().extend(b.iter().enumerate().map(|(i, x)| (at + i as u32, *x)));
        }
    }

    fn meets(&mut self, at: u32, n: u32, kinds: [char; 2]) {
        if let Some(w) = self.watches.iter().find(|w| kinds.contains(&w.0) && w.1 < at + n && at < w.1 + w.2) {
            self.hit = Some((w.0, w.1));
        }
    }

    fn load(&mut self, at: u32, n: u32) -> u32 {
        self.meets(at, n, ['3', '4']);
        self.get(at, n)
    }

    fn store(&mut self, at: u32, n: u32, v: u32) {
        self.meets(at, n, ['2', '4']);
        self.put(at, &v.to_le_bytes()[..n as usize]);
    }

    fn flags(&mut self, v: u32) -> u32 {
        (self.n, self.z) = (v >> 31 != 0, v == 0);
        v
    }

    fn sum(&mut self, a: u32, b: u32, carry: u32) -> u32 {
        let s = u64::from(a) + u64::from(b) + u64::from(carry);
        let v = s as u32;
        self.c = s >> 32 != 0;
        self.v = (!(a ^ b) & (a ^ v)) >> 31 != 0;
        self.flags(v)
    }

    fn holds(&self, cond: u32) -> bool {
        let yes = match cond >> 1 {
            0 => self.z,
            1 => self.c,
            2 => self.n,
            3 => self.v,
            4 => self.c && !self.z,
            5 => self.n == self.v,
            6 => !self.z && self.n == self.v,
            _ => panic!("condition {cond}"),
        };
        yes == (cond & 1 == 0)
    }

    /// One instruction of the Armv6-M Architecture Reference Manual, chapter A5.
    fn step(&mut self) {
        let pc = self.r[15];
        let i = self.get(pc, 2);
        let mut next = pc + 2;
        let (lo, mid, hi) = ((i & 7) as usize, (i >> 3 & 7) as usize, (i >> 6 & 7) as usize);
        let (big, imm8, imm5) = ((i >> 8 & 7) as usize, i & 255, i >> 6 & 31);
        match i >> 12 {
            0 | 1 => {
                let a = self.r[mid];
                self.r[lo] = match i >> 11 & 3 {
                    0 => {
                        if imm5 > 0 {
                            self.c = a >> (32 - imm5) & 1 != 0;
                        }
                        self.flags(a << imm5)
                    }
                    1 => {
                        let n = if imm5 == 0 { 32 } else { imm5 };
                        self.c = a >> (n - 1) & 1 != 0;
                        self.flags(a.checked_shr(n).unwrap_or(0))
                    }
                    2 => {
                        let n = if imm5 == 0 { 32 } else { imm5 };
                        self.c = a as i32 >> (n - 1) & 1 != 0;
                        self.flags((a as i32 >> n.min(31)) as u32)
                    }
                    _ => {
                        let b = if i & 0x400 != 0 { hi as u32 } else { self.r[hi] };
                        if i & 0x200 != 0 { self.sum(a, !b, 1) } else { self.sum(a, b, 0) }
                    }
                };
            }
            2 | 3 => match i >> 11 & 3 {
                0 => self.r[big] = self.flags(imm8),
                1 => {
                    self.sum(self.r[big], !imm8, 1);
                }
                2 => self.r[big] = self.sum(self.r[big], imm8, 0),
                _ => self.r[big] = self.sum(self.r[big], !imm8, 1),
            },
            4 if i & 0x800 != 0 => self.r[big] = self.load(((pc + 4) & !3) + 4 * imm8, 4),
            4 if i & 0x400 != 0 => {
                let (from, to) = ((i >> 3 & 15) as usize, (i & 7 | i >> 4 & 8) as usize);
                let b = if from == 15 { pc + 4 } else { self.r[from] };
                match i >> 8 & 3 {
                    0 => self.r[to] = self.r[to].wrapping_add(b),
                    1 => {
                        self.sum(self.r[to], !b, 1);
                    }
                    2 => self.r[to] = b,
                    _ => {
                        if i & 0x80 != 0 {
                            self.r[14] = (pc + 2) | 1;
                        }
                        next = b & !1;
                    }
                }
                assert!(to != 15 || i >> 8 & 3 == 3, "a write to pc is not made here");
            }
            4 => {
                let (a, b) = (self.r[lo], self.r[mid]);
                match i >> 6 & 15 {
                    0 => self.r[lo] = self.flags(a & b),
                    1 => self.r[lo] = self.flags(a ^ b),
                    8 => {
                        self.flags(a & b);
                    }
                    9 => self.r[lo] = self.sum(!b, 0, 1),
                    10 => {
                        self.sum(a, !b, 1);
                    }
                    11 => {
                        self.sum(a, b, 0);
                    }
                    12 => self.r[lo] = self.flags(a | b),
                    13 => self.r[lo] = self.flags(a.wrapping_mul(b)),
                    14 => self.r[lo] = self.flags(a & !b),
                    15 => self.r[lo] = self.flags(!b),
                    _ => panic!("instruction {i:#06x} at {pc:#010x} is not made here"),
                }
            }
            5 => {
                let at = self.r[mid].wrapping_add(self.r[hi]);
                match i >> 9 & 7 {
                    0 => self.store(at, 4, self.r[lo]),
                    1 => self.store(at, 2, self.r[lo]),
                    2 => self.store(at, 1, self.r[lo]),
                    3 => self.r[lo] = self.load(at, 1) as u8 as i8 as u32,
                    4 => self.r[lo] = self.load(at, 4),
                    5 => self.r[lo] = self.load(at, 2),
                    6 => self.r[lo] = self.load(at, 1),
                    _ => self.r[lo] = self.load(at, 2) as u16 as i16 as u32,
                }
            }
            6..=8 => {
                let n = [4, 1, 2][(i >> 12) as usize - 6];
                let at = self.r[mid] + imm5 * n;
                if i & 0x800 != 0 { self.r[lo] = self.load(at, n) } else { self.store(at, n, self.r[lo]) }
            }
            9 => {
                let at = self.r[13] + 4 * imm8;
                if i & 0x800 != 0 { self.r[big] = self.load(at, 4) } else { self.store(at, 4, self.r[big]) }
            }
            10 => self.r[big] = if i & 0x800 != 0 { self.r[13] } else { (pc + 4) & !3 } + 4 * imm8,
            11 => match i >> 8 & 15 {
                0 if i & 0x80 != 0 => self.r[13] -= 4 * (i & 0x7f),
                0 => self.r[13] += 4 * (i & 0x7f),
                2 => {
                    let a = self.r[mid];
                    self.r[lo] = [a as u16 as i16 as u32, a as u8 as i8 as u32, a & 0xffff, a & 0xff][(i >> 6 & 3) as usize];
                }
                4 | 5 => {
                    let mut list: Vec<usize> = (0..8).filter(|n| i >> n & 1 != 0).collect();
                    list.extend((i & 0x100 != 0).then_some(14));
                    self.r[13] -= 4 * list.len() as u32;
                    for (k, n) in list.into_iter().enumerate() {
                        self.store(self.r[13] + 4 * k as u32, 4, self.r[n]);
                    }
                }
                12 | 13 => {
                    for n in (0..8).filter(|n| i >> n & 1 != 0) {
                        self.r[n] = self.load(self.r[13], 4);
                        self.r[13] += 4;
                    }
                    if i & 0x100 != 0 {
                        next = self.load(self.r[13], 4) & !1;
                        self.r[13] += 4;
                    }
                }
                15 if imm8 == 0 => {}
                _ => panic!("instruction {i:#06x} at {pc:#010x} is not made here"),
            },
            13 => {
                if self.holds(i >> 8 & 15) {
                    next = (pc + 4).wrapping_add_signed(i32::from(imm8 as u8 as i8) * 2);
                }
            }
            14 if i & 0x800 == 0 => next = (pc + 4).wrapping_add_signed((i << 21) as i32 >> 20),
            15 => {
                let b = self.get(pc + 2, 2);
                assert!(i & 0x800 == 0 && b & 0xd000 == 0xd000, "{i:#06x} {b:#06x} at {pc:#010x} is no BL");
                let s = i >> 10 & 1;
                let far = s << 24 | (1 ^ b >> 13 & 1 ^ s) << 23 | (1 ^ b >> 11 & 1 ^ s) << 22 | (i & 0x3ff) << 12 | (b & 0x7ff) << 1;
                self.r[14] = (pc + 4) | 1;
                next = (pc + 4).wrapping_add_signed((far << 7) as i32 >> 7);
            }
            _ => panic!("instruction {i:#06x} at {pc:#010x} is not made here"),
        }
        self.r[15] = next;
    }

    fn stop(&mut self) -> String {
        match self.hit.take() {
            Some((kind, at)) => format!("T05{}watch:{at:x};", match kind { '3' => "r", '4' => "a", _ => "" }),
            None => "T05thread:1;".into(),
        }
    }

    pub fn reset(&mut self) {
        self.r = [0; 16];
        (self.r[13], self.r[14], self.r[15]) = (0x2000_1000, 0xffff_ffff, self.entry);
    }

    fn answer(&mut self, p: &str) -> String {
        let number = |h: &str| u32::from_str_radix(h, 16).unwrap();
        let bytes = |h: &str| (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect::<Vec<u8>>();
        let ok = || "OK".to_string();
        let pair = |t: &str| t.split_once(',').map(|(a, b)| (number(a), number(b))).unwrap();
        if p == "?" {
            return "T05".into();
        }
        if p == "D" {
            self.left = !self.keeps;
            return if self.keeps { "E01".into() } else { ok() };
        }
        if p == "g" {
            return self.r.iter().flat_map(|r| r.to_le_bytes()).map(|b| format!("{b:02x}")).collect();
        }
        if p == "s" {
            self.step();
            return self.stop();
        }
        if let Some(h) = p.strip_prefix("qRcmd,") {
            match bytes(h).as_slice() {
                b"reset halt" => self.reset(),
                b"resume" if !self.keeps => self.resumed = true,
                _ => return "E01".into(),
            }
            return ok();
        }
        if p.starts_with("qXfer:memory-map:read::0,") {
            return "l<memory-map><memory type=\"flash\" start=\"0x08000000\" length=\"0x1000\"><property name=\"blocksize\">0x400</property></memory></memory-map>".into();
        }
        if let Some(t) = p.strip_prefix("vFlashErase:") {
            let (at, n) = pair(t);
            self.put(at, &vec![0xff; n as usize]);
            self.erased += n;
            return ok();
        }
        if p == "vFlashDone" {
            return ok();
        }
        if let Some(t) = p.strip_prefix('m') {
            let (at, n) = pair(t);
            if self.dark.iter().any(|d| at < d.1 && at + n > d.0) {
                return "E01".into();
            }
            if self.zeros && at < 0x2000_0000 {
                return "00".repeat(n as usize);
            }
            let all: Option<Vec<u8>> = (0..n).map(|i| self.mem.get(&(at + i)).copied()).collect();
            return all.map_or("E01".into(), |b| b.iter().map(|x| format!("{x:02x}")).collect());
        }
        if let Some((head, data)) = p.strip_prefix('M').and_then(|r| r.split_once(':')) {
            self.put(pair(head).0, &bytes(data));
            return ok();
        }
        if let Some((n, v)) = p.strip_prefix('P').and_then(|r| r.split_once('=')) {
            let v = bytes(v);
            self.r[number(n) as usize] = u32::from_le_bytes([v[0], v[1], v[2], v[3]]);
            return ok();
        }
        let mut words = p.splitn(2, ',');
        let (head, rest) = (words.next().unwrap(), words.next().unwrap_or(""));
        let mut c = head.chars();
        match (c.next(), c.next()) {
            (Some('Z'), Some('1')) if self.points.len() < self.room.0 => {
                self.points.push(pair(rest).0);
                self.most = self.most.max(self.points.len());
                ok()
            }
            (Some('z'), Some('1')) => {
                self.points.retain(|x| *x != pair(rest).0);
                ok()
            }
            (Some('Z'), Some(k @ '2'..='4')) if self.watches.len() < self.room.1 => {
                let (at, n) = pair(rest);
                self.watches.push((k, at, n));
                ok()
            }
            (Some('z'), Some(k @ '2'..='4')) => {
                self.watches.retain(|w| (w.0, w.1) != (k, pair(rest).0));
                ok()
            }
            (Some('Z' | 'z'), Some('0')) if self.soft => ok(),
            (Some('Z'), _) => "E0e".into(),
            _ => String::new(),
        }
    }

    /// Runs until a comparator meets or the debugger asks for a stop.
    fn go(&mut self, s: &mut TcpStream) -> String {
        s.set_nonblocking(true).unwrap();
        let said = 'run: loop {
            for _ in 0..200 {
                // BKPT, a breakpoint that stands in the code itself.
                if self.points.contains(&self.r[15]) || self.get(self.r[15], 2) >> 8 == 0xbe {
                    break 'run "T05thread:1;".to_string();
                }
                self.step();
                if self.hit.is_some() {
                    break 'run self.stop();
                }
            }
            let mut b = [0u8];
            match s.read(&mut b) {
                Ok(0) => break "S02".into(),
                Ok(_) if b[0] == 3 => {
                    self.halts += 1;
                    self.held = self.points.len();
                    break "S02".into();
                }
                Err(e) if e.kind() != ErrorKind::WouldBlock => break "S02".into(),
                _ => {}
            }
        };
        s.set_nonblocking(false).unwrap();
        said
    }

    fn talk(mut self, mut s: TcpStream) -> Chip {
        // An answer goes out at once, and does not wait for the + before it to be heard.
        let _ = s.set_nodelay(true);
        *self.wire.lock().unwrap() = s.try_clone().ok();
        let mut one = [0u8];
        loop {
            match s.read(&mut one) {
                Ok(1) => {}
                _ => {
                    *self.wire.lock().unwrap() = None;
                    return self;
                }
            }
            if one[0] != b'$' {
                continue;
            }
            let mut p = vec![];
            while s.read_exact(&mut one).is_ok() && one[0] != b'#' {
                p.push(one[0]);
            }
            let _ = s.read_exact(&mut [0u8; 2]);
            let _ = s.write_all(b"+");
            let said = if let Some(w) = p.strip_prefix(b"vFlashWrite:") {
                let colon = w.iter().position(|b| *b == b':').unwrap();
                let mut at = u32::from_str_radix(std::str::from_utf8(&w[..colon]).unwrap(), 16).unwrap();
                let mut all = w[colon + 1..].iter();
                while let Some(b) = all.next() {
                    let b = if *b == b'}' { all.next().unwrap() ^ 0x20 } else { *b };
                    self.put(at, &[b]);
                    at += 1;
                }
                "OK".to_string()
            } else if p == b"c" {
                self.go(&mut s)
            } else {
                self.answer(std::str::from_utf8(&p).unwrap())
            };
            let sum = said.bytes().fold(0u8, u8::wrapping_add);
            let _ = s.write_all(format!("${said}#{sum:02x}").as_bytes());
        }
    }

    pub fn serve(self) -> (String, JoinHandle<Chip>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
        (at, std::thread::spawn(move || self.talk(l.accept().unwrap().0)))
    }
}

/// Breaks the connection, as when the probe is pulled out.
pub fn pull(wire: &Arc<Mutex<Option<TcpStream>>>) {
    let s = wire.lock().unwrap().take().expect("the debugger has connected");
    s.shutdown(Shutdown::Both).unwrap();
}

/// Whether the tools for the chip are here. When one is not, the test says so, and what needs it is not proven here.
pub fn tools() -> bool {
    let missing: Vec<&str> = ["arm-none-eabi-gcc", "arm-none-eabi-objcopy", "arm-none-eabi-nm"].into_iter().filter(|p| !Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success())).collect();
    if !missing.is_empty() {
        println!("skipped: {} not installed", missing.join(" and "));
    }
    missing.is_empty()
}

pub fn run(program: &str, args: &[&str], dir: &Path) -> String {
    let out = Command::new(program).args(args).current_dir(dir).output().unwrap_or_else(|e| panic!("{program}: {e}"));
    assert!(out.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The address of a function or a variable of `a.elf`.
pub fn address(dir: &Path, name: &str) -> u32 {
    let symbols = run("arm-none-eabi-nm", &["a.elf"], dir);
    symbols.lines().find(|l| l.trim_end().ends_with(&format!(" {name}"))).and_then(|l| u32::from_str_radix(l.split(' ').next()?, 16).ok()).unwrap_or_else(|| panic!("no {name} in {symbols}")) & !1
}

/// Builds `CODE` in this folder as a.elf, and gives a chip that has it and stands at its first instruction. None without a
/// compiler for the chip.
pub fn build(dir: &Path) -> Option<Chip> {
    if !tools() {
        return None;
    }
    std::fs::write(dir.join("a.c"), CODE).unwrap();
    std::fs::write(dir.join("a.ld"), LINK).unwrap();
    run("arm-none-eabi-gcc", &["-mcpu=cortex-m0", "-mthumb", "-g", "-O0", "-ffreestanding", "-nostdlib", "-Wl,--build-id=none", "-T", "a.ld", "a.c", "-o", "a.elf"], dir);
    Some(loaded(dir))
}

/// A chip that has the a.elf of this folder and stands at its first instruction.
pub fn loaded(dir: &Path) -> Chip {
    run("arm-none-eabi-objcopy", &["-O", "binary", "a.elf", "a.bin"], dir);
    run("arm-none-eabi-objcopy", &["-O", "binary", "-j", ".data", "a.elf", "data.bin"], dir);
    let mut c = Chip { entry: address(dir, "Reset_Handler"), room: (6, 4), ..Chip::default() };
    c.put(0x0800_0000, &[0xff; 4096]);
    c.put(0x2000_0000, &[0; 4096]);
    c.put(0x0800_0000, &std::fs::read(dir.join("a.bin")).unwrap());
    c.put(0x2000_0000, &std::fs::read(dir.join("data.bin")).unwrap());
    c.put(0xe000_edf0, &0x0003_0003u32.to_le_bytes());
    c.reset();
    c
}

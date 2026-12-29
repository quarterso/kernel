//! `kernel-cli semihost --server HOST:PORT` (row 34): what a Cortex-M prints through semihosting, read through the GDB server
//! of its probe.
//!
//! A program that uses semihosting stops at `BKPT 0xAB` with the number of an operation in r0 and its argument in r1 (Arm,
//! "Semihosting for AArch32 and AArch64"). Kernel does the operation, puts the answer in r0, steps over the instruction and
//! lets the core go on. Only the console is served: text for `:tt` is kept. The chip gets no file of this computer, no input
//! and no command (`SYS_SYSTEM`): those are refused, as the standard allows, and said. A server that does semihosting itself
//! is read too: one that prints it to GDB (J-Link), and one that asks GDB for the files (GDB's File-I/O packets `F...`:
//! OpenOCD with `arm semihosting_fileio enable`, QEMU with `target=gdb`; QEMU 9.2 does not say the end of the program then). Of those too only the console is served. Exit 0 read, 3 the program ended with an error, 5 something was not read.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::field::{self, Line, Out, answer, verdict};
use crate::rsp::{PC, Server};

pub const USAGE: &str = "kernel-cli semihost --server HOST:PORT [--seconds N] [--reset] [--elf ELF] [--out FILE] [--json]\n\n  --server   the GDB server of the probe. A server that does semihosting itself must hand it to GDB (OpenOCD: arm semihosting_fileio enable)\n  --seconds  how long to listen (default 10); a program that ends is not waited for\n  --reset    reset the chip first, to read from the beginning\n  --elf      names the place when the program stops for another reason\n  --out      also save the bytes as they came, to a new file\n\nExit 0 read, 3 the program ended with an error, 5 something was not read or nothing came, 2 bad input.";

/// `BKPT 0xAB`.
const CALL: [u8; 2] = [0xab, 0xbe];
const MOST: usize = 16 * 1024 * 1024;
/// What `:semihosting-features` holds: its magic, and the bit for SYS_EXIT_EXTENDED. Without it newlib ends every program
/// with SYS_EXIT, which loses the exit code.
const FEATURES: [u8; 5] = *b"SHFB\x01";
/// The handle of that file. 1 to 3 are the console.
const FEATURES_HANDLE: u32 = 4;
/// The answer of GDB's File-I/O to what was not done: -1, and the error EUNKNOWN (9999).
const NOT_DONE: &str = "-1,270f";
/// ADP_Stopped_ApplicationExit.
const GOOD_END: u32 = 0x20026;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// Text from a board, for a terminal: no control characters but line ends and tabs.
pub(crate) fn shown(b: &[u8]) -> String {
    String::from_utf8_lossy(b).chars().filter(|c| *c != '\r').map(|c| if c.is_control() && c != '\n' && c != '\t' { '.' } else { c }).collect()
}

/// How it came to an end.
enum End {
    Time,
    /// `good` is nothing when the program did not say it.
    Exit { good: Option<bool>, how: String },
    Stopped(u32, String),
}

/// The answer of an operation that was not done.
const NO: u32 = u32::MAX;

fn refuse(all: &mut BTreeSet<String>, why: String) -> u32 {
    all.insert(why);
    NO
}

struct Host {
    s: Server,
    text: Vec<u8>,
    /// What was asked and not done.
    refused: BTreeSet<String>,
    since: Instant,
    /// How far the file of the features was read.
    features: usize,
}

impl Host {
    fn bytes(&mut self, at: u32, n: usize) -> Result<Vec<u8>, String> {
        self.s.all(at, n)
    }

    fn words<const N: usize>(&mut self, at: u32) -> Result<[u32; N], String> {
        let b = self.bytes(at, 4 * N)?;
        let mut out = [0; N];
        for (v, w) in out.iter_mut().zip(b.chunks_exact(4)) {
            *v = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
        }
        Ok(out)
    }

    /// A text that ends with a zero. It is read up to a multiple of 32 at a time, so never past the end of a memory.
    fn string(&mut self, at: u32) -> Result<Vec<u8>, String> {
        let mut out = vec![];
        while out.len() < 65536 {
            let from = at.checked_add(out.len() as u32).ok_or("a text goes past the end of the memory")?;
            let part = self.bytes(from, 32 - (from % 32) as usize)?;
            if let Some(end) = part.iter().position(|b| *b == 0) {
                out.extend(&part[..end]);
                return Ok(out);
            }
            out.extend(part);
        }
        self.refused.insert("a text of SYS_WRITE0 has no end: only its first 64 KiB were read".into());
        Ok(out)
    }

    /// Does one operation. Gives what goes into r0, or the end of the program.
    fn serve(&mut self, op: u32, arg: u32) -> Result<Result<u32, End>, String> {
        let r = match op {
            // SYS_OPEN: name, mode, length of the name. Mode 0 to 3 reads, 4 to 7 writes, 8 to 11 appends.
            0x01 => {
                let [name, mode, n] = self.words(arg)?;
                let name = self.bytes(name, n.min(1024) as usize)?;
                match (&name[..], mode) {
                    (b":tt", 0..=3) => 1,
                    (b":tt", 4..=7) => 2,
                    (b":tt", 8..=11) => 3,
                    (b":semihosting-features", 0..=1) => {
                        self.features = 0;
                        FEATURES_HANDLE
                    }
                    (b":semihosting-features", _) => NO,
                    _ => refuse(&mut self.refused, format!("the program asked for the file {}, which it did not get", shown(&name))),
                }
            }
            0x02 => 0,
            0x03 => {
                let b = self.bytes(arg, 1)?;
                self.text.extend(b);
                0
            }
            0x04 => {
                let t = self.string(arg)?;
                self.text.extend(t);
                0
            }
            // SYS_WRITE: handle, address, length. The answer is how many bytes were not written.
            0x05 => {
                let [handle, at, n] = self.words(arg)?;
                if handle != 2 && handle != 3 {
                    refuse(&mut self.refused, format!("the program wrote to handle {handle}, which was not opened while Kernel listened: use --reset"));
                    n
                } else if n as usize > MOST {
                    refuse(&mut self.refused, format!("one text of {n} bytes was not read"));
                    n
                } else {
                    let t = self.bytes(at, n as usize)?;
                    self.text.extend(t);
                    0
                }
            }
            // SYS_READ: the answer is how many bytes were not read; all of them is the end of the input.
            0x06 => {
                let [handle, at, n] = self.words(arg)?;
                if handle == FEATURES_HANDLE {
                    let part = &FEATURES[self.features..];
                    let part = &part[..part.len().min(n as usize)];
                    if !part.is_empty() {
                        self.s.write(at, part)?;
                    }
                    self.features += part.len();
                    n - part.len() as u32
                } else {
                    refuse(&mut self.refused, "the program asked for input, and got none".into());
                    n
                }
            }
            0x07 => refuse(&mut self.refused, "the program asked for input, and got none".into()),
            0x08 => {
                let [status] = self.words(arg)?;
                u32::from((status as i32) < 0)
            }
            0x09 => {
                let [handle] = self.words(arg)?;
                u32::from((1..=3).contains(&handle))
            }
            // SYS_SEEK: only in the file of the features.
            0x0a => {
                let [handle, to] = self.words(arg)?;
                if handle == FEATURES_HANDLE && to as usize <= FEATURES.len() {
                    self.features = to as usize;
                    0
                } else {
                    NO
                }
            }
            0x30 | 0x31 => NO,
            0x0c => {
                let [handle] = self.words(arg)?;
                match handle {
                    1..=3 => 0,
                    FEATURES_HANDLE => FEATURES.len() as u32,
                    _ => NO,
                }
            }
            0x0d => refuse(&mut self.refused, "the program asked for the name of a temporary file, and got none".into()),
            0x0e => refuse(&mut self.refused, "the program asked to delete a file, which was not done".into()),
            0x0f => refuse(&mut self.refused, "the program asked to rename a file, which was not done".into()),
            0x10 => (self.since.elapsed().as_millis() / 10) as u32,
            0x11 => std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as u32),
            0x12 => refuse(&mut self.refused, "the program asked to run a command on this computer, which was not done".into()),
            0x13 => 0,
            // SYS_GET_CMDLINE: an empty line. SYS_HEAPINFO: zeros say that nothing is known.
            0x15 => {
                let [at, n] = self.words(arg)?;
                if n == 0 {
                    NO
                } else {
                    self.s.write(at, &[0])?;
                    self.s.write(arg.wrapping_add(4), &[0; 4])?;
                    0
                }
            }
            0x16 => {
                let [at] = self.words(arg)?;
                self.s.write(at, &[0; 16])?;
                0
            }
            // newlib's exit(1) without the extension gives this good reason too, so it says nothing of the exit code.
            0x18 if arg == GOOD_END => return Ok(Err(End::Exit { good: None, how: "it ended by itself with SYS_EXIT, which does not carry the exit code".into() })),
            0x18 => return Ok(Err(End::Exit { good: Some(false), how: format!("it ended with the reason {arg:#x}") })),
            0x20 => {
                let [reason, code] = self.words(arg)?;
                return Ok(Err(End::Exit { good: Some(reason == GOOD_END && code == 0), how: if reason == GOOD_END { format!("it ended with code {}", code as i32) } else { format!("it ended with the reason {reason:#x}") } }));
            }
            _ => refuse(&mut self.refused, format!("the operation {op:#x} is not known")),
        };
        Ok(Ok(r))
    }

    /// One request of GDB's File-I/O protocol: `Fwrite,1,20000000,6`, all numbers in hexadecimal. Gives its answer, or nothing
    /// when it was not done.
    fn file_io(&mut self, packet: &str) -> Result<Option<u32>, String> {
        let mut parts = packet.strip_prefix('F').unwrap_or(packet).split(',');
        let name = parts.next().unwrap_or_default().to_string();
        // The address and the length of a text come as `ADDRESS/LENGTH`.
        let n: Vec<u32> = parts.flat_map(|p| p.split('/')).map_while(|h| u32::from_str_radix(h, 16).ok()).collect();
        let why = match (name.as_str(), &n[..]) {
            ("write", &[1 | 2, at, len]) if len as usize <= MOST => {
                let t = self.bytes(at, len as usize)?;
                self.text.extend(t);
                return Ok(Some(len));
            }
            ("write", &[1 | 2, _, len]) => format!("one text of {len} bytes was not read"),
            ("write", &[handle, ..]) => format!("the program wrote to handle {handle}, which is not the console"),
            // OpenOCD gives the address of the argument there, and not the handle in it.
            ("isatty", &[handle]) => {
                let handle = if handle > 0xffff { self.words::<1>(handle)?[0] } else { handle };
                return Ok(Some(u32::from(handle <= 2)));
            }
            ("close", &[0..=2]) => return Ok(Some(0)),
            ("open", &[at, len, ..]) => {
                let file = self.bytes(at, len.min(1024) as usize)?;
                format!("the program asked for the file {}, which it did not get", shown(file.strip_suffix(&[0]).unwrap_or(&file)))
            }
            ("read", &[0, ..]) => {
                refuse(&mut self.refused, "the program asked for input, and got none".into());
                return Ok(Some(0));
            }
            ("system", _) => "the program asked to run a command on this computer, which was not done".into(),
            _ => format!("the server asked GDB for \"{}\", which was not done", shown(name.as_bytes())),
        };
        refuse(&mut self.refused, why);
        Ok(None)
    }

    /// The most that is kept. What came behind it is said to be missing.
    fn full(&mut self) -> bool {
        let full = self.text.len() + self.s.console.len() > MOST;
        if full {
            self.refused.insert("more than 16 MiB of text came: the rest was not read".into());
        }
        full
    }

    /// Stops a core that runs. A request that comes meanwhile is still answered, with the mark that GDB was interrupted.
    fn quiet(&mut self) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(5);
        let mut stop = Some(self.s.halt()?);
        while let Some(t) = stop.take_if(|t| t.starts_with('F')) {
            let answer = self.file_io(&t)?.map_or_else(|| format!("F{NOT_DONE},C"), |v| format!("F{v:x},0,C"));
            self.s.send(&answer)?;
            stop = self.s.stopped(until)?;
            if Instant::now() > until {
                break;
            }
        }
        match stop {
            Some(t) if !t.starts_with('F') => Ok(()),
            _ => Err("the GDB server did not stop the core".into()),
        }
    }

    fn listen(&mut self, until: Instant) -> Result<End, String> {
        let mut why: Option<String> = None;
        loop {
            let regs = self.s.registers()?;
            let pc = regs[PC] & !1;
            if self.s.read(u64::from(pc), 2)?.is_some_and(|b| b == CALL) {
                match self.serve(regs[0], regs[1])? {
                    Err(end) => return Ok(end),
                    Ok(r0) => {
                        self.s.set_register(0, r0)?;
                        self.s.set_register(PC, pc.wrapping_add(2))?;
                    }
                }
            } else if let Some(why) = why {
                return Ok(End::Stopped(pc, why));
            }
            if self.full() || Instant::now() >= until {
                return Ok(End::Time);
            }
            self.s.go()?;
            let mut stop = self.s.stopped(until)?;
            // The core goes on by itself behind the answer to a request.
            while let Some(t) = stop.take_if(|t| t.starts_with('F')) {
                let answer = self.file_io(&t)?.map_or_else(|| format!("F{NOT_DONE}"), |v| format!("F{v:x}"));
                self.s.send(&answer)?;
                if self.full() || Instant::now() >= until {
                    break;
                }
                stop = self.s.stopped(until)?;
            }
            match stop {
                None => {
                    self.quiet()?;
                    return Ok(End::Time);
                }
                Some(t) if t.starts_with('W') => {
                    let code = t.get(1..3).and_then(|h| u8::from_str_radix(h, 16).ok());
                    // 0 is also what a server says of a SYS_EXIT, which has no exit code.
                    return Ok(match code {
                        Some(0) => End::Exit { good: None, how: "the server says that it ended with code 0, which it also says when the program gave no code".into() },
                        _ => End::Exit { good: code.map(|_| false), how: format!("the server says that it ended with code {}", code.map_or("unknown".to_string(), |c| c.to_string())) },
                    });
                }
                Some(t) if t.starts_with(['T', 'S']) => why = Some(t.get(1..3).unwrap_or_default().to_string()),
                Some(t) => return Err(format!("the server's answer \"{}\" is not known", shown(t.as_bytes()))),
            }
        }
    }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["server", "seconds", "elf", "out"], &["reset", "json"], USAGE)?;
    o.files(0, USAGE)?;
    let at = o.need("server", USAGE)?;
    let seconds: u64 = o.one("seconds")?.map_or(Ok(10), str::parse::<u64>).ok().filter(|s| (1..=3600).contains(s)).ok_or("--seconds is 1 to 3600")?;
    let names = o.one("elf")?.map(crate::elf_names::Names::read).transpose()?;
    let save = o.one("out")?;
    if save.is_some_and(|p| Path::new(p).exists()) {
        return Err(format!("{} is there already, and is never written over", save.unwrap_or_default()));
    }
    let mut s = Server::connect(at)?;
    if o.flag("reset") {
        crate::reset_halt::reset_any(&mut s)?;
        // What the server says about the reset is no text of the program.
        s.console.clear();
    }
    let now = Instant::now();
    let mut h = Host { s, text: vec![], refused: BTreeSet::new(), since: now, features: 0 };
    let end = h.listen(now + Duration::from_secs(seconds));
    let mut lines = vec![];
    let count = h.text.len();
    lines.push(if count > 0 {
        Line::new(verdict("Text of the program", Some(count as f64), format!("{count} bytes"), None, None, "bytes", answer(true)), "")
    } else if !h.s.console.is_empty() {
        Line::open("Text of the program", "the text below came from the server, which can be the program's or its own")
    } else {
        Line::open("Text of the program", "nothing came")
    });
    let mut facts = vec![("Server".to_string(), at.to_string())];
    match end {
        Ok(End::Time) => facts.push(("End".to_string(), "Kernel stopped listening and left the core halted; the program had not ended".to_string())),
        Ok(End::Exit { good: None, how }) => lines.push(Line::open("End of the program", how)),
        Ok(End::Exit { good: Some(good), how }) => lines.push(Line::new(verdict("End of the program", None, how, None, None, "", answer(good)), "")),
        Ok(End::Stopped(pc, signal)) => {
            let place = names.as_ref().and_then(|n| n.find(u64::from(pc))).map_or_else(String::new, |(f, by)| format!(", in {f} + {by}"));
            lines.push(Line::open("End of the program", format!("the core stopped at {pc:#010x}{place} for another reason than semihosting (signal {signal}): a breakpoint or a fault")));
        }
        Err(e) => lines.push(Line::open("Listening", e)),
    }
    lines.extend(h.refused.iter().map(|w| Line::open("Asked for and refused", w.clone())));
    let mut head = vec![];
    for (from, b) in [("The program", &h.text), ("The server", &h.s.console)] {
        if !b.is_empty() {
            head.push(format!("{from} wrote:"));
            head.extend(shown(b).lines().map(|l| format!("  | {l}")));
        }
    }
    if let Some(p) = save {
        // The text was read and is shown, also when it cannot be saved.
        match crate::sheet::write_new(Path::new(p), if count > 0 { &h.text } else { &h.s.console }) {
            Ok(()) => facts.push(("Saved".to_string(), p.to_string())),
            Err(e) => lines.push(Line::open("Save the text", e)),
        }
    }
    let out = Out { title: "Semihosting output".into(), head, facts, lines, notes: vec!["The core stands still during each operation, so the timing of the program is not its own.".into(), "No real probe or chip was tried with this command yet, only a stand-in.".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

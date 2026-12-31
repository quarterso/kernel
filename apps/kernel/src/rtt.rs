//! `kernel-cli rtt --server HOST:PORT (--elf ELF | --at ADDRESS)` (row 33): SEGGER RTT read out of the RAM of a Cortex-M through
//! the GDB server of any probe, also of one that has no RTT port of its own. `swo` reads SWO, ITM and such a port.
//!
//! The firmware keeps a control block `_SEGGER_RTT`: the text "SEGGER RTT", how many channels there are, and for each channel a
//! ring buffer with the place where the chip writes next and the place up to which was read (SEGGER, "Real Time Transfer").
//! Kernel halts the core for a moment, reads what is new, writes the read place back, and lets the core go on. With `--reset`
//! the mark of the block is cleared first, so the text of the run before is not taken for new. Nothing else is written.
//! Exit 0 read, 5 something was not read or can be missing, 2 bad input.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::field::{self, Line, Out, answer, verdict};
use crate::rsp::Server;

pub const USAGE: &str = "kernel-cli rtt --server HOST:PORT (--elf ELF | --at ADDRESS) [--channel N] [--seconds N] [--reset] [--out FILE] [--json]\n\n  --server   the GDB server of the probe (OpenOCD, J-Link, pyOCD, ST-LINK)\n  --elf      the program on the chip: its _SEGGER_RTT is read\n  --at       or the address of the control block, such as 0x20000000\n  --channel  the up channel (default 0, the terminal)\n  --seconds  how long to listen (default 5)\n  --reset    reset the chip first, to read from the beginning\n  --out      also save the bytes as they came, to a new file\n\nExit 0 read, 5 something was not read or can be missing, 2 bad input.";

const MARK: &[u8; 16] = b"SEGGER RTT\0\0\0\0\0\0";
const MOST: usize = 16 * 1024 * 1024;
/// How long the core runs between two looks.
const EVERY: Duration = Duration::from_millis(50);

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

struct Reader {
    s: Server,
    block: u32,
    channel: u32,
    text: Vec<u8>,
    /// The control block and the channel were there.
    seen: bool,
    /// Why text can be missing.
    lost: BTreeSet<String>,
}

fn word(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

fn beyond() -> String {
    "the control block points past the end of the memory".into()
}

impl Reader {
    /// Reads what is new. The core stands still.
    fn take(&mut self) -> Result<(), String> {
        let head = self.s.all(self.block, 24)?;
        if head[..16] != MARK[..] {
            // Before the program has made it.
            return if self.seen { Err("the control block of RTT was there and is gone: the chip was reset, or the memory was written over".into()) } else { Ok(()) };
        }
        let up = word(&head, 16);
        if self.channel >= up {
            return Err(format!("the firmware has {up} up channels, and channel {} is none of them", self.channel));
        }
        let at = self.channel.checked_mul(24).and_then(|n| n.checked_add(24)).and_then(|n| self.block.checked_add(n)).ok_or_else(beyond)?;
        let d = self.s.all(at, 24)?;
        let (buffer, size, write, read, flags) = (word(&d, 4), word(&d, 8), word(&d, 12), word(&d, 16), word(&d, 20));
        if buffer == 0 || size == 0 {
            // A channel that was not set up yet.
            return Ok(());
        }
        if size > 1024 * 1024 || write >= size || read >= size || buffer.checked_add(size).is_none() {
            return Err(format!("channel {} has no buffer that makes sense (size {size}, written to {write}, read to {read})", self.channel));
        }
        self.seen = true;
        let new = if write >= read { write - read } else { size - read + write };
        // Mode 2 lets the chip wait. In the others it throws away what has no room.
        if flags & 3 != 2 && new > (size - 1) / 2 {
            self.lost.insert(format!("the buffer of {size} bytes was more than half full, and this firmware drops what has no room: text can be missing. Make the buffer larger"));
        }
        let first = if write >= read { new } else { size - read };
        if first > 0 {
            let part = self.s.all(buffer + read, first as usize)?;
            self.text.extend(part);
        }
        if new > first {
            let part = self.s.all(buffer, (new - first) as usize)?;
            self.text.extend(part);
        }
        if new > 0 {
            self.s.write(at + 16, &write.to_le_bytes())?;
        }
        Ok(())
    }

    /// Nothing: the time is over. Otherwise why the core stopped by itself.
    fn listen(&mut self, until: Instant) -> Result<Option<String>, String> {
        loop {
            self.take()?;
            if self.text.len() > MOST {
                self.lost.insert("more than 16 MiB of text came: the rest was not read".into());
                return Ok(None);
            }
            if Instant::now() >= until {
                return Ok(None);
            }
            self.s.go()?;
            match self.s.stopped(Instant::now() + EVERY)? {
                None => {
                    let t = self.s.halt()?;
                    if !t.starts_with(['T', 'S']) {
                        return Err(format!("the server's answer \"{}\" is not a stop of the core; a program that also uses semihosting is read with kernel-cli semihost", crate::semihost::shown(t.as_bytes())));
                    }
                }
                Some(t) if t.starts_with(['T', 'S']) => {
                    self.take()?;
                    return Ok(Some(format!("the core stopped by itself (signal {}): a breakpoint or a fault", t.get(1..3).unwrap_or_default())));
                }
                Some(t) => return Err(format!("the server's answer \"{}\" is not a stop of the core", crate::semihost::shown(t.as_bytes()))),
            }
        }
    }
}

/// Follows up channel 0 for the window, until `stop` is set: each new piece of text goes to `tell`, with what Kernel has to
/// say in brackets. The program runs between the looks and is let run at the end.
pub fn follow(server: &str, elf: &Path, stop: &std::sync::atomic::AtomicBool, tell: &dyn Fn(String)) -> Result<(), String> {
    let path = elf.to_str().ok_or("the path of the program has signs that are no text")?;
    let block = crate::rtos_threads::variable(path, "_SEGGER_RTT")?.ok_or_else(|| format!("{} has no variable _SEGGER_RTT: the firmware does not write through RTT, or its symbols are stripped", field::name_of(path)))?.0;
    let mut r = Reader { s: Server::connect(server)?, block, channel: 0, text: vec![], seen: false, lost: BTreeSet::new() };
    let began = Instant::now();
    let (mut told, mut waited) = (BTreeSet::new(), false);
    let out = loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            break Ok(());
        }
        let got = r.listen(Instant::now() + Duration::from_millis(200));
        let text = std::mem::take(&mut r.text);
        if !text.is_empty() {
            tell(crate::semihost::shown(&text));
        }
        for l in &r.lost {
            if told.insert(l.clone()) {
                tell(format!("\n(Kernel: {l})\n"));
            }
        }
        if !waited && !r.seen && began.elapsed() > Duration::from_secs(3) {
            waited = true;
            tell("(Kernel: no RTT block in the memory yet. Is this the program on the chip, and has it called SEGGER_RTT_Init?)\n".into());
        }
        match got {
            Ok(None) => {}
            Ok(Some(why)) | Err(why) => break Err(why),
        }
    };
    // The looks leave the core halted.
    let _ = r.s.go();
    out
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["server", "elf", "at", "channel", "seconds", "out"], &["reset", "json"], USAGE)?;
    o.files(0, USAGE)?;
    let at = o.need("server", USAGE)?;
    let block = match (o.one("elf")?, o.one("at")?) {
        (Some(elf), None) => crate::rtos_threads::variable(elf, "_SEGGER_RTT")?.ok_or_else(|| format!("{} has no variable _SEGGER_RTT, or several: give --at", field::name_of(elf)))?.0,
        (None, Some(a)) => a.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok()).ok_or_else(|| format!("--at {a} is not an address such as 0x20000000"))?,
        _ => return Err(format!("give --elf or --at, one of them\n\n{USAGE}")),
    };
    let channel: u32 = o.one("channel")?.map_or(Ok(0), str::parse::<u32>).ok().filter(|c| *c < 256).ok_or("--channel is 0 to 255")?;
    let seconds: u64 = o.one("seconds")?.map_or(Ok(5), str::parse::<u64>).ok().filter(|s| (1..=3600).contains(s)).ok_or("--seconds is 1 to 3600")?;
    let save = o.one("out")?;
    if let Some(p) = save.filter(|p| std::fs::symlink_metadata(p).is_ok()) {
        return Err(format!("{p} is there already, and is never written over"));
    }
    let mut s = Server::connect(at)?;
    if o.flag("reset") {
        crate::reset_halt::reset_any(&mut s)?;
        s.write(block, &[0; 16])?;
    }
    let mut r = Reader { s, block, channel, text: vec![], seen: false, lost: BTreeSet::new() };
    let end = r.listen(Instant::now() + Duration::from_secs(seconds));
    let mut lines = vec![];
    let n = r.text.len();
    lines.push(if n > 0 {
        Line::new(verdict("Text of the channel", Some(n as f64), format!("{n} bytes"), None, None, "bytes", answer(true)), "")
    } else if r.seen {
        Line::open("Text of the channel", "nothing came")
    } else {
        Line::open("Text of the channel", format!("no RTT control block with this channel was seen at {block:#010x}"))
    });
    match end {
        Ok(None) => {}
        Ok(Some(why)) => lines.push(Line::open("End", why)),
        Err(e) => lines.push(Line::open("Listening", e)),
    }
    lines.extend(r.lost.iter().map(|w| Line::open("Nothing was dropped", w.clone())));
    let mut head = vec![];
    if n > 0 {
        head.push("The program wrote:".to_string());
        head.extend(crate::semihost::shown(&r.text).lines().map(|l| format!("  | {l}")));
    }
    let mut facts = vec![("Server".to_string(), at.to_string()), ("Control block".to_string(), format!("{block:#010x}, channel {channel}"))];
    if let Some(p) = save.filter(|_| n > 0) {
        match crate::sheet::write_new(Path::new(p), &r.text) {
            Ok(()) => facts.push(("Saved".to_string(), p.to_string())),
            Err(e) => lines.push(Line::open("Save the text", e)),
        }
    }
    let notes = vec![
        "The core stands still for a moment at each look, about 20 times a second, so the timing of the program is not its own. It is halted at the end.".to_string(),
        "A firmware that drops what has no room does not mark it: a text longer than half of the buffer can be missing without a word. No other program may read the same channel meanwhile.".to_string(),
        "No real probe or chip was tried with this command yet, only a stand-in.".to_string(),
    ];
    let out = Out { title: "RTT output".into(), head, facts, lines, notes, differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

#[cfg(test)]
mod follow_tests {
    use super::*;

    #[test]
    fn a_program_without_rtt_says_so_before_the_server_is_asked() {
        let elf = Path::new(env!("CARGO_MANIFEST_DIR")).join("crash-sample/thermometer.elf");
        let why = follow("127.0.0.1:1", &elf, &std::sync::atomic::AtomicBool::new(false), &|_| {}).unwrap_err();
        assert!(why.contains("_SEGGER_RTT"), "{why}");
    }
}

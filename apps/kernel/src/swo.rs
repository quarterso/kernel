//! Read what a board sends through the debug port: `kernel-cli swo (FILE | --tcp HOST:PORT [--seconds N]) [--format itm|rtt] [--port N] [--out FILE] [--json]`.
//!
//! `itm` (the default) is the ITM and DWT packet stream that comes out of SWO (ARMv7-M Architecture Reference Manual,
//! appendix D): the text of each stimulus port, PC samples, exception entry and exit, overflows. A saved capture is read, or a
//! probe server's trace port over TCP. `rtt` is the plain text of SEGGER RTT, which J-Link and OpenOCD serve on a TCP port.
//! Lost data (an overflow packet, a packet cut at the end, a header that is no packet) is Not checked, never passed over.
//! Exit 0 read whole, 5 something was lost or nothing came, 2 bad input.

use std::collections::BTreeMap;
use std::io::Read;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::field::{self, Line, Out, verdict};
use quarter_report::Answer;

pub const USAGE: &str = "kernel-cli swo (FILE | --tcp HOST:PORT [--seconds N]) [--format itm|rtt] [--port N] [--out FILE] [--json]\n\n  --port  print only the text of this stimulus port (printf is port 0)\n  --out   also save the bytes as they came, to a new file\n\nExit 0 read whole, 5 something was lost or nothing came, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

const MOST: usize = 64 * 1024 * 1024;

fn from_tcp(at: &str, seconds: u64) -> Result<Vec<u8>, String> {
    let addr = at.to_socket_addrs().map_err(|e| format!("{at}: {e}"))?.next().ok_or_else(|| format!("{at} names no address"))?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| format!("{at} cannot be reached: {e}. Is the probe's server running?"))?;
    s.set_read_timeout(Some(Duration::from_millis(100))).map_err(|e| e.to_string())?;
    let until = Instant::now() + Duration::from_secs(seconds);
    let (mut all, mut buf) = (vec![], [0u8; 4096]);
    while Instant::now() < until && all.len() < MOST {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => all.extend_from_slice(&buf[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(format!("{at}: {e}")),
        }
    }
    Ok(all)
}

/// The PC samples of a saved capture (`None` is the core asleep) and what was lost.
pub(crate) fn pc_samples(b: &[u8]) -> (BTreeMap<Option<u32>, u64>, Vec<String>) {
    let t = decode(b);
    let mut lost = t.lost;
    if t.overflows > 0 {
        lost.push(format!("{} overflow packets: samples were dropped", t.overflows));
    }
    (t.samples, lost)
}

#[derive(Default)]
struct Trace {
    ports: BTreeMap<u8, Vec<u8>>,
    /// Program counters sampled, and how often; `None` is the core asleep.
    samples: BTreeMap<Option<u32>, u64>,
    /// (exception number, what) in order.
    exceptions: Vec<(u16, &'static str)>,
    overflows: u64,
    syncs: u64,
    other_hardware: u64,
    lost: Vec<String>,
}

fn decode(b: &[u8]) -> Trace {
    let mut t = Trace::default();
    let mut i = 0;
    while i < b.len() {
        let h = b[i];
        i += 1;
        if h == 0 {
            // A synchronisation packet: at least five 00, then 80.
            let mut n = 1;
            while i < b.len() && b[i] == 0 {
                i += 1;
                n += 1;
            }
            if i < b.len() && b[i] == 0x80 && n >= 5 {
                i += 1;
                t.syncs += 1;
            } else if i < b.len() {
                t.lost.push(format!("zeros at byte {} that end in no synchronisation", i - n));
            }
            continue;
        }
        if h == 0x70 {
            t.overflows += 1;
            continue;
        }
        if h & 0x03 == 0 {
            // Timestamps and extension packets: while bit 7 is set, more follows.
            let mut more = h & 0x80 != 0;
            let mut n = 0;
            while more {
                if i >= b.len() || n == 6 {
                    t.lost.push("a timestamp or extension packet is cut".into());
                    return t;
                }
                more = b[i] & 0x80 != 0;
                i += 1;
                n += 1;
            }
            continue;
        }
        let size = match h & 0x03 {
            1 => 1,
            2 => 2,
            _ => 4,
        };
        if i + size > b.len() {
            t.lost.push(format!("the last packet (header 0x{h:02x}) is cut: {} of {size} bytes", b.len() - i));
            break;
        }
        let data = &b[i..i + size];
        i += size;
        let id = h >> 3;
        if h & 0x04 == 0 {
            t.ports.entry(id).or_default().extend_from_slice(data);
        } else if id == 2 {
            let pc = (size == 4).then(|| u32::from_le_bytes([data[0], data[1], data[2], data[3]]));
            *t.samples.entry(pc).or_insert(0) += 1;
        } else if id == 1 && size == 2 {
            let number = u16::from(data[0]) | (u16::from(data[1] & 1) << 8);
            let what = match (data[1] >> 4) & 3 {
                1 => "entered",
                2 => "exited",
                3 => "returned to",
                _ => "?",
            };
            t.exceptions.push((number, what));
        } else {
            t.other_hardware += 1;
        }
    }
    t
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["tcp", "seconds", "format", "port", "out"], &["json"], USAGE)?;
    // Before anything is read: a file that is there may be the only copy of an earlier capture.
    let out_file = o.one("out")?;
    if let Some(out) = out_file.filter(|p| std::fs::symlink_metadata(p).is_ok()) {
        return Err(format!("{out} is there already: a file that is there is never written over"));
    }
    let bytes = match (o.one("tcp")?, o.pos.as_slice()) {
        (Some(at), []) => {
            let seconds = o.one("seconds")?.map_or(Ok(5), |s| s.parse::<u64>().ok().filter(|n| (1..=3600).contains(n)).ok_or("--seconds is 1 to 3600"))?;
            from_tcp(at, seconds)?
        }
        (None, [f]) => {
            let meta = std::fs::metadata(f).map_err(|e| format!("{f} cannot be read: {e}"))?;
            if meta.len() > MOST as u64 {
                return Err(format!("{f} is larger than 64 MiB"));
            }
            std::fs::read(f).map_err(|e| format!("{f} cannot be read: {e}"))?
        }
        _ => return Err(format!("one file or --tcp is needed\n\n{USAGE}")),
    };
    // Nothing that came makes no file.
    if let Some(out) = out_file.filter(|_| !bytes.is_empty()) {
        crate::sheet::write_new(std::path::Path::new(out), &bytes)?;
    }
    let format = o.one("format")?.unwrap_or("itm");
    let port = o.one("port")?.map(|p| p.parse::<u8>().ok().filter(|n| *n < 32).ok_or("--port is 0 to 31")).transpose()?;
    if bytes.is_empty() {
        return Ok((field::finish(&Out { title: "Debug output".into(), head: vec![], facts: vec![], lines: vec![Line::open("Output", "nothing came")], notes: vec![], differs: false }, o.flag("json")).0, 5));
    }
    if format == "rtt" {
        if port.is_some() {
            return Err("--port is for itm; an RTT channel is its own TCP port".into());
        }
        let text = String::from_utf8_lossy(&bytes);
        let lines = if bytes.ends_with(b"\n") { vec![] } else { vec![Line::open("Last line", "it has no line end: more may have followed")] };
        let code = if lines.is_empty() { 0 } else { 5 };
        let note = lines.first().map(|l| format!("Not checked Last line: {}\n", l.note)).unwrap_or_default();
        return Ok((format!("{text}{}{note}", if bytes.ends_with(b"\n") { "" } else { "\n" }), code));
    }
    if format != "itm" {
        return Err("--format is itm or rtt".into());
    }
    let t = decode(&bytes);
    let mut lines: Vec<Line> = t.lost.iter().map(|l| Line::open("Stream", l.clone())).collect();
    if t.overflows > 0 {
        lines.push(Line::open("Stream", format!("{} overflow packet{}: the chip sent faster than the port takes, and data is missing", t.overflows, if t.overflows == 1 { "" } else { "s" })));
    }
    if t.ports.is_empty() && t.samples.is_empty() && t.exceptions.is_empty() {
        lines.push(Line::open("Output", "no ITM or DWT data was found: is it an ITM stream, and is the port's formatter off?"));
    }
    if let Some(p) = port {
        let text = t.ports.get(&p).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
        let mut out = text.clone();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        for l in &lines {
            out += &format!("Not checked {}: {}\n", l.v.what, l.note);
        }
        let code = if lines.is_empty() && !text.is_empty() { 0 } else { 5 };
        return Ok((out, code));
    }
    if lines.is_empty() {
        lines.push(Line::new(verdict("Stream", None, format!("{} bytes read", bytes.len()), None, None, "", Answer::Held), "no loss marked"));
    }
    // What is not listed is said to be left out.
    let more = |all: usize, shown: usize| if all > shown { format!(", and {} more", all - shown) } else { String::new() };
    let mut facts: Vec<(String, String)> = t.ports.iter().map(|(p, b)| (format!("Port {p}"), format!("{:?}", String::from_utf8_lossy(b)))).collect();
    if !t.samples.is_empty() {
        let mut s: Vec<_> = t.samples.iter().collect();
        s.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        facts.push(("PC samples, most first".into(), s.iter().take(20).map(|(pc, n)| format!("{} x{n}", pc.map_or_else(|| "asleep".to_string(), |p| format!("0x{p:08x}")))).collect::<Vec<_>>().join(", ") + &more(s.len(), 20)));
    }
    if !t.exceptions.is_empty() {
        facts.push(("Exceptions".into(), t.exceptions.iter().take(100).map(|(n, w)| format!("{w} {n}")).collect::<Vec<_>>().join(", ") + &more(t.exceptions.len(), 100)));
    }
    if t.other_hardware > 0 {
        facts.push(("Other DWT packets".into(), t.other_hardware.to_string()));
    }
    let out = Out { title: "SWO output".into(), head: vec![], facts, lines, notes: vec!["Loss that the chip did not mark cannot be seen.".into()], differs: false };
    Ok(field::finish_with(&out, o.flag("json"), vec![]))
}

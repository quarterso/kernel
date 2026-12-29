//! Bus captures decoded: `kernel-cli decode uart|i2c|spi|can CAPTURE.csv ...`. The CSV is what a logic analyser writes:
//! a time column (seconds, or ms, us, ns when the heading says so) and one column of 0 and 1 for each wire, one row for
//! each sample or for each change. A level holds until the next row.
//!
//! - `uart --rx COL --baud N [--bits 8] [--parity none|even|odd] [--stop 1] [--invert]`: each byte, sampled in the middle of
//!   each bit. A missing stop bit or a wrong parity bit FAILS.
//! - `i2c --scl COL --sda COL`: each transfer from START to STOP, the address, read or write, the bytes and ACK/NACK. An
//!   address that nothing acknowledges, a written byte that is not acknowledged and a transfer that stops inside a byte FAIL.
//! - `spi --sck COL --mosi COL [--miso COL] [--cs COL] --mode 0|1|2|3 [--bits 8] [--lsb-first]`: the words of each time
//!   chip select is low. A word cut by chip select FAILS.
//! CAN FD is not read: an FD frame is Not checked, never passed.
//!
//! - `can --rx COL --bitrate N [--sample 75]`: classic CAN frames (the logic side of the transceiver, 0 is dominant): id, data,
//!   CRC and ACK. A wrong CRC, a missing ACK and a stuffing error FAIL. CAN FD frames are Not checked.
//!
//! Samples by a clock with a hole in them are Not checked: what was sent then is not in the file.
//!
//! `--end TIME` (seconds) says until when the capture was recording. A byte or frame that is not over before the last row
//! (or `--end`) is Not checked: what the wire did then is not in the file.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use quarter_report::gaps;

use crate::field::{self, Line, Out, Table, answer, verdict};

pub const USAGE: &str = "kernel-cli decode uart|i2c|spi|can CAPTURE.csv [options] [--end SECONDS] [--json]\n\n  uart --rx COL --baud N [--bits 5..9] [--parity none|even|odd] [--stop 1|2] [--invert]\n  i2c  --scl COL --sda COL\n  spi  --sck COL --mosi COL [--miso COL] [--cs COL] --mode 0|1|2|3 [--bits N] [--lsb-first]\n  can  --rx COL --bitrate N [--sample PERCENT]   (classic CAN; CAN FD is not read and is Not checked)\n\nCOL is a heading of the CSV. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The level of each wire that is asked for, at the time of each row. Times are in picoseconds and never go back.
pub(crate) struct Wave {
    pub(crate) t: Vec<i128>,
    w: Vec<Vec<bool>>,
    pub(crate) end: i128,
}

impl Wave {
    fn at(&self, wire: usize, t: i128) -> bool {
        let i = self.t.partition_point(|x| *x <= t);
        self.w[wire][i.saturating_sub(1)]
    }
    /// The first row at or after `from` where the wire goes from `was` to the other level.
    pub(crate) fn edge(&self, wire: usize, from: i128, was: bool) -> Option<usize> {
        let start = self.t.partition_point(|x| *x < from).max(1);
        (start..self.t.len()).find(|&i| self.w[wire][i - 1] == was && self.w[wire][i] != was)
    }
    /// Where samples by a clock are missing, in words. A row for each change has long steps when nothing changes, and that is
    /// no hole: there every row changes a wire, and of samples many do not.
    fn hole(&self) -> Option<String> {
        let time: Vec<f64> = self.t.iter().map(|t| *t as f64 / 1e12).collect();
        let still = (1..self.t.len()).filter(|&i| self.w.iter().all(|w| w[i] == w[i - 1])).count();
        if 5 * still < self.t.len() || !gaps::even(&time) {
            return None;
        }
        gaps::first(&time).map(|h| format!("the capture has no sample from {} to {}", quarter_report::exact(h.from, "s"), quarter_report::exact(h.to, "s")))
    }
}

pub(crate) fn wave(table: &Table, name: &str, cols: &[usize], end: Option<i128>) -> Result<Wave, String> {
    let tcol = table.column("the time", None, &["time"])?;
    // A heading with a unit that is not known is refused: read as seconds, good bytes would show as broken ones.
    let head = &table.head[tcol];
    let unit = match field::head_unit(head, &["s", "sec", "seconds", "ms", "us", "µs", "μs", "ns"]).as_deref() {
        Some("sec" | "seconds") => "s".to_string(),
        Some(u) => u.to_string(),
        None if head.trim_end().ends_with([']', ')']) => return Err(format!("{name}: the time unit of \"{head}\" is not known: s, ms, us or ns")),
        None => "s".to_string(),
    };
    // Two wires that read one column always agree, whatever the bus did.
    if let Some(c) = cols.iter().enumerate().find_map(|(i, c)| cols[..i].contains(c).then_some(*c)) {
        return Err(format!("{name}: the column {} is named for two wires", table.head[c]));
    }
    let places = field::time_places(&unit).unwrap_or(12);
    let mut out = Wave { t: vec![], w: vec![Vec::new(); cols.len()], end: 0 };
    for (n, row) in &table.rows {
        // Finer digits than a picosecond are cut: no analyser samples that fast.
        let text = &row[tcol];
        let t = field::fixed(text, places).or_else(|_| field::float(text).map(|v| (v * 10f64.powi(places as i32)).round() as i128)).map_err(|e| format!("{name}: line {n}: time: {e}"))?;
        if out.t.last().is_some_and(|l| t < *l) {
            return Err(format!("{name}: line {n}: the time goes back"));
        }
        out.t.push(t);
        for (k, &c) in cols.iter().enumerate() {
            match row[c].as_str() {
                "0" => out.w[k].push(false),
                "1" => out.w[k].push(true),
                v => return Err(format!("{name}: line {n}: {} is \"{v}\", a wire is 0 or 1", table.head[c])),
            }
        }
    }
    let last = out.t.last().copied().unwrap_or(0);
    out.end = match end {
        Some(e) if e < last => return Err("--end is before the last row of the capture".into()),
        Some(e) => e,
        None => last,
    };
    Ok(out)
}

fn secs(t: i128) -> String {
    field::show_ps(t)
}

fn hex(v: u32, bits: u32) -> String {
    format!("0x{v:0w$X}", w = bits.div_ceil(4) as usize)
}

fn line(what: String, found: String, ok: bool, note: &str) -> Line {
    Line::new(verdict(&what, None, found, None, None, "", answer(ok)), note)
}

fn whole(s: &str, what: &str, least: i128, most: i128) -> Result<i128, String> {
    let v = field::fixed(s, 0).map_err(|e| format!("{what}: {e}"))?;
    if v < least || v > most {
        return Err(format!("{what}: {s} is not from {least} to {most}"));
    }
    Ok(v)
}

// ---- UART

struct Uart {
    baud: i128,
    bits: u32,
    parity: u8,
    stop: u32,
    invert: bool,
}

fn uart(w: &Wave, c: &Uart) -> (Vec<Line>, Vec<u32>) {
    let (mut lines, mut bytes) = (vec![], vec![]);
    let idle = !c.invert;
    // A wire that is not idle in the first row: the capture starts inside a byte, and that byte is not read.
    if w.w[0].first().is_some_and(|&v| v != idle) {
        lines.push(Line::open("Start of the capture", "the wire is not idle in the first row: the capture starts inside a byte, which is not read"));
    }
    // Time of half bit number `h` after the start edge.
    let half = |start: i128, h: i128| start + h * 1_000_000_000_000 / (2 * c.baud);
    let mut from = i128::MIN;
    while let Some(i) = w.edge(0, from, idle) {
        let start = w.t[i];
        let n = 1 + c.bits + u32::from(c.parity != 0) + c.stop;
        let last = half(start, i128::from(2 * n - 1));
        let what = format!("Byte at {}", secs(start));
        if last > w.end {
            lines.push(Line::open(&what, "the capture ends before the stop bit"));
            break;
        }
        let bit = |k: u32| w.at(0, half(start, i128::from(2 * k + 1))) != c.invert;
        if bit(0) {
            // A pulse shorter than half a bit is not a start bit.
            lines.push(line(what, "a pulse shorter than half a bit".into(), false, "noise, or the baud rate is wrong"));
            from = start + 1;
            continue;
        }
        let v = (0..c.bits).fold(0u32, |v, k| v | u32::from(bit(1 + k)) << k);
        let mut bad = vec![];
        if c.parity != 0 {
            let ones = v.count_ones() + u32::from(bit(1 + c.bits));
            if ones % 2 != u32::from(c.parity == 2) {
                bad.push("wrong parity bit");
            }
        }
        if (0..c.stop).any(|k| !bit(n - c.stop + k)) {
            bad.push("no stop bit (framing error)");
        }
        let text = char::from_u32(v).filter(|ch| ch.is_ascii_graphic() || *ch == ' ').map_or(String::new(), |ch| format!(" '{ch}'"));
        lines.push(line(what, format!("{}{text}", hex(v, c.bits)), bad.is_empty(), &bad.join(", ")));
        bytes.push(v);
        // The next start edge can come right after the middle of the last stop bit.
        from = last + 1;
    }
    (lines, bytes)
}

// ---- I2C

fn i2c(w: &Wave) -> Vec<Line> {
    const SCL: usize = 0;
    const SDA: usize = 1;
    struct Xfer {
        at: i128,
        bits: Vec<bool>,
        unsure: bool,
    }
    let mut lines = vec![];
    let mut open: Option<Xfer> = None;
    let close = |x: Xfer, stopped: bool, lines: &mut Vec<Line>| {
        let what = format!("Transfer at {}", secs(x.at));
        // The clock rise that sets up a STOP or a repeated START leaves one bit that belongs to no byte.
        let n = x.bits.len() - usize::from(stopped && x.bits.len() % 9 == 1);
        let bytes: Vec<(u32, bool)> = x.bits[..n - n % 9].chunks(9).map(|c| (c[..8].iter().fold(0, |v, b| v << 1 | u32::from(*b)), !c[8])).collect();
        let Some(&(a, a_ack)) = bytes.first() else {
            if !stopped {
                lines.push(Line::open(&what, "the capture ends inside the address"));
            } else {
                lines.push(line(what, "START and STOP with no whole byte".into(), false, "the transfer stopped inside a byte"));
            }
            return;
        };
        let read = a & 1 == 1;
        let ack = |k: bool| if k { "ACK" } else { "NACK" };
        let data: Vec<String> = bytes[1..].iter().map(|(v, k)| format!("{} {}", hex(*v, 8), ack(*k))).collect();
        let found = format!("{} 0x{:02X} {}{}{}", if read { "read from" } else { "write to" }, a >> 1, ack(a_ack), if data.is_empty() { "" } else { ": " }, data.join(", "));
        let mut bad = vec![];
        if !a_ack {
            bad.push("no device acknowledged the address".to_string());
        }
        if let Some(i) = bytes[1..].iter().position(|(_, k)| !*k).filter(|_| !read) {
            bad.push(format!("the device did not acknowledge byte {}", i + 1));
        }
        if stopped && n % 9 != 0 {
            bad.push(format!("stopped {} bits into a byte", n % 9));
        }
        if x.unsure {
            lines.push(Line::open(&what, format!("SCL and SDA change in the same row, so the order is not known. Read as: {found}")));
        } else if !bad.is_empty() {
            lines.push(line(what, found, false, &bad.join(", ")));
        } else if !stopped {
            lines.push(Line::open(&what, format!("the capture ends before STOP. So far: {found}")));
        } else {
            lines.push(line(what, found, true, ""));
        }
    };
    let mut outside = 0usize;
    for i in 1..w.t.len() {
        let (scl0, scl, sda0, sda) = (w.w[SCL][i - 1], w.w[SCL][i], w.w[SDA][i - 1], w.w[SDA][i]);
        if scl0 && scl && sda0 != sda {
            if let Some(x) = open.take() {
                close(x, true, &mut lines);
            }
            if !sda {
                open = Some(Xfer { at: w.t[i], bits: vec![], unsure: false });
            }
        } else if let Some(x) = open.as_mut() {
            if scl != scl0 && sda != sda0 {
                x.unsure = true;
            }
            if !scl0 && scl {
                x.bits.push(sda);
            }
        } else if !scl0 && scl {
            outside += 1;
        }
    }
    if outside > 0 {
        lines.push(Line::open("Clock pulses outside a transfer", format!("{outside} rises of SCL with no START before them are not read (the capture starts inside a transfer?)")));
    }
    if let Some(x) = open {
        close(x, false, &mut lines);
    }
    lines
}

// ---- SPI

fn spi(w: &Wave, miso: bool, cs: bool, mode: u32, bits: u32, lsb: bool) -> Vec<Line> {
    // Wires: 0 SCK, 1 MOSI, then MISO when given, then CS when given.
    let csw = cs.then(|| 2 + usize::from(miso));
    let rising = (mode >> 1) == (mode & 1);
    let mut lines = vec![];
    let (mut out, mut inp): (Vec<bool>, Vec<bool>) = (vec![], vec![]);
    let mut at = None;
    let word = |b: &[bool]| b.iter().enumerate().fold(0u32, |v, (k, x)| if lsb { v | u32::from(*x) << k } else { v << 1 | u32::from(*x) });
    let close = |at: i128, out: &[bool], inp: &[bool], ended: bool, lines: &mut Vec<Line>| {
        if out.is_empty() && csw.is_none() {
            return;
        }
        let words = |b: &[bool]| b.chunks_exact(bits as usize).map(|c| hex(word(c), bits)).collect::<Vec<_>>().join(" ");
        let what = format!("Transfer at {}", secs(at));
        let mut found = format!("MOSI {}", words(out));
        if miso {
            found += &format!(", MISO {}", words(inp));
        }
        let rest = out.len() % bits as usize;
        if !ended {
            lines.push(Line::open(&what, format!("the capture ends before chip select goes high. So far: {found}")));
        } else if rest != 0 {
            lines.push(line(what, found, false, &format!("{rest} bits of a word are left over")));
        } else if out.is_empty() {
            lines.push(line(what, "chip select went low with no clock".into(), false, ""));
        } else {
            lines.push(line(what, found, true, ""));
        }
    };
    if let Some(c) = csw {
        if w.w[c].first() == Some(&false) && w.w[0].windows(2).any(|x| x[0] != x[1]) {
            lines.push(Line::open("Start of the capture", "chip select is low in the first row: the capture starts inside a transfer, which is not read"));
        }
    }
    for i in 1..w.t.len() {
        let active = csw.is_none_or(|c| !w.w[c][i]);
        if let Some(c) = csw {
            if w.w[c][i - 1] && !w.w[c][i] {
                at = Some(w.t[i]);
                out.clear();
                inp.clear();
            }
            if !w.w[c][i - 1] && w.w[c][i] {
                if let Some(a) = at.take() {
                    close(a, &out, &inp, true, &mut lines);
                }
            }
        }
        if active && (csw.is_none() || at.is_some()) && w.w[0][i - 1] != w.w[0][i] && w.w[0][i] == rising {
            at.get_or_insert(w.t[i]);
            // The data wire holds what it had just before the clock edge.
            out.push(w.w[1][i - 1]);
            if miso {
                inp.push(w.w[2][i - 1]);
            }
        }
    }
    if let Some(a) = at {
        close(a, &out, &inp, csw.is_none(), &mut lines);
    }
    lines
}

// ---- CAN

pub fn crc15(bits: &[bool]) -> u32 {
    bits.iter().fold(0u32, |crc, &b| {
        let next = u32::from(b) ^ (crc >> 14);
        let c = (crc << 1) & 0x7FFF;
        if next & 1 == 1 { c ^ 0x4599 } else { c }
    })
}

/// Reads the bits of one frame, taking the stuffed bits out and setting the clock again on each fall of the wire.
struct CanBits<'a> {
    w: &'a Wave,
    bit: i128,
    sample: i128,
    edge: i128,
    k: i128,
    now: i128,
    run: u32,
    last: bool,
    seen: Vec<bool>,
}

enum Stop {
    Short,
    Stuff,
}

impl CanBits<'_> {
    fn raw(&mut self) -> Result<bool, Stop> {
        let mut t = self.edge + self.k * self.bit + self.sample;
        // A fall of the wire between the last sample and this one sets the start of this bit.
        if let Some(i) = self.w.edge(0, self.now + 1, true) {
            let e = self.w.t[i];
            // Only a fall near the start of this bit: one nearer the next start belongs to the next bit.
            if e < t && e < self.edge + self.k * self.bit + self.bit / 2 {
                (self.edge, self.k) = (e, 0);
                t = e + self.sample;
            }
        }
        if t > self.w.end {
            return Err(Stop::Short);
        }
        self.k += 1;
        self.now = t;
        Ok(self.w.at(0, t))
    }
    fn stuffed(&mut self) -> Result<bool, Stop> {
        if self.run == 5 {
            let s = self.raw()?;
            if s == self.last {
                return Err(Stop::Stuff);
            }
            (self.run, self.last) = (1, s);
        }
        let b = self.raw()?;
        self.run = if b == self.last { self.run + 1 } else { 1 };
        self.last = b;
        Ok(b)
    }
    fn field(&mut self, n: u32) -> Result<u32, Stop> {
        let mut v = 0;
        for _ in 0..n {
            let b = self.stuffed()?;
            self.seen.push(b);
            v = v << 1 | u32::from(b);
        }
        Ok(v)
    }
}

struct Frame {
    text: String,
    bad: Vec<String>,
    fd: bool,
}

fn frame(r: &mut CanBits) -> Result<Frame, Stop> {
    let sof = r.field(1)?;
    let mut id = r.field(11)?;
    let mut rtr = r.field(1)?;
    let ext = r.field(1)? == 1;
    if sof != 0 {
        return Ok(Frame { text: "a short pulse, not a start of frame".into(), bad: vec!["noise, or the bit rate is wrong".into()], fd: false });
    }
    if ext {
        id = id << 18 | r.field(18)?;
        rtr = r.field(1)?;
    }
    if r.field(1)? == 1 {
        return Ok(Frame { text: format!("id {id:#X}"), bad: vec![], fd: true });
    }
    if ext {
        r.field(1)?;
    }
    let dlc = r.field(4)?;
    let len = if rtr == 1 { 0 } else { dlc.min(8) };
    let data: Vec<String> = (0..len).map(|_| r.field(8).map(|v| format!("{v:02X}"))).collect::<Result<_, _>>()?;
    let want = crc15(&r.seen);
    let got = r.field(15)?;
    if r.run == 5 {
        let s = r.raw()?;
        if s == r.last {
            return Err(Stop::Stuff);
        }
    }
    let delimiter = r.raw()?;
    let no_ack = r.raw()?;
    let mut bad = vec![];
    if want != got {
        bad.push(format!("CRC 0x{got:04X} on the wire, 0x{want:04X} from the bits"));
    }
    if !delimiter {
        bad.push("no CRC delimiter".into());
    }
    if no_ack {
        bad.push("no node acknowledged the frame".into());
    }
    let ack_delimiter = r.raw()?;
    let mut eof = true;
    for _ in 0..7 {
        eof &= r.raw()?;
    }
    if !(ack_delimiter && eof) {
        bad.push("the end of the frame is broken (an error frame, or the wrong bit rate)".into());
    }
    let text = format!(
        "{} id 0x{id:0w$X}, DLC {dlc}{}{}, CRC 0x{got:04X}",
        if rtr == 1 { "remote frame" } else { "data frame" },
        if data.is_empty() { "" } else { ": " },
        data.join(" "),
        w = if ext { 8 } else { 3 },
    );
    Ok(Frame { text, bad, fd: false })
}

fn can(w: &Wave, bitrate: i128, sample_pct: i128) -> Vec<Line> {
    let bit = 1_000_000_000_000 / bitrate;
    let mut lines = vec![];
    if w.w[0].first() == Some(&false) {
        lines.push(Line::open("Start of the capture", "the wire is dominant in the first row: the capture starts inside a frame, which is not read"));
    }
    let mut from = i128::MIN;
    while let Some(i) = w.edge(0, from, true) {
        let start = w.t[i];
        let what = format!("Frame at {}", secs(start));
        let mut r = CanBits { w, bit, sample: bit * sample_pct / 100, edge: start, k: 0, now: start, run: 0, last: true, seen: vec![] };
        let done = frame(&mut r);
        match done {
            Ok(f) if f.fd => lines.push(Line::open(&what, format!("a CAN FD frame ({}): only classic CAN is read", f.text))),
            Ok(f) => lines.push(line(what.clone(), f.text, f.bad.is_empty(), &f.bad.join(", "))),
            Err(Stop::Short) => {
                lines.push(Line::open(&what, "the capture ends inside the frame"));
                break;
            }
            Err(Stop::Stuff) => lines.push(line(what.clone(), "six equal bits in a row".into(), false, "stuffing error: an error frame, or the wrong bit rate")),
        }
        // After a whole frame the next fall is the next start. After a broken one, wait for 8 recessive bit times.
        let broken = lines.last().is_some_and(|l| l.v.answer != quarter_report::Answer::Held);
        let mut t = r.now + 1;
        let mut passed = 0usize;
        from = loop {
            let Some(j) = w.edge(0, t, true) else {
                if passed > 0 {
                    lines.push(Line::open(&what, format!("{passed} falls of the wire after this frame were passed over")));
                }
                return lines;
            };
            let rose = (0..j).rev().find(|&k| !w.w[0][k]).map_or(w.t[0], |k| w.t[k + 1]);
            if !broken || w.t[j] - rose >= 8 * bit {
                if passed > 0 {
                    lines.push(Line::open(&what, format!("{passed} falls of the wire after this frame were passed over, up to 8 recessive bit times")));
                }
                break w.t[j];
            }
            passed += 1;
            t = w.t[j] + 1;
        };
    }
    lines
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["rx", "baud", "bits", "parity", "stop", "scl", "sda", "sck", "mosi", "miso", "cs", "mode", "bitrate", "sample", "end"], &["json", "invert", "lsb-first"], USAGE)?;
    let pos = o.files(2, USAGE)?;
    let (bus, path) = (pos[0].as_str(), pos[1].as_str());
    let name = field::name_of(path);
    let table = field::table(&field::read_text(path)?, &name)?;
    let end = o.one("end")?.map(|v| field::fixed(v, 12).map_err(|e| format!("--end: {e}"))).transpose()?;
    let col = |opt: &str| -> Result<usize, String> { table.column(opt, Some(o.need(opt, USAGE)?), &[]) };
    let mut facts = vec![("rows".to_string(), table.rows.len().to_string())];
    let hole: Option<String>;
    let (title, lines, note) = match bus {
        "uart" => {
            let c = Uart {
                baud: whole(o.need("baud", USAGE)?, "--baud", 1, 100_000_000)?,
                bits: whole(o.one("bits")?.unwrap_or("8"), "--bits", 5, 9)? as u32,
                parity: match o.one("parity")?.unwrap_or("none") {
                    "none" => 0,
                    "even" => 1,
                    "odd" => 2,
                    v => return Err(format!("--parity is none, even or odd, not {v}")),
                },
                stop: whole(o.one("stop")?.unwrap_or("1"), "--stop", 1, 2)? as u32,
                invert: o.flag("invert"),
            };
            let w = wave(&table, &name, &[col("rx")?], end)?;
            hole = w.hole();
            let (lines, bytes) = uart(&w, &c);
            facts.push(("bytes".into(), bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")));
            if c.bits == 8 && !bytes.is_empty() {
                facts.push(("as text".into(), bytes.iter().map(|&b| if (0x20..0x7F).contains(&b) { char::from(b as u8) } else { '.' }).collect()));
            }
            ("UART", lines, "each bit is sampled in its middle, counted from the start edge at the baud rate given")
        }
        "i2c" => {
            let w = wave(&table, &name, &[col("scl")?, col("sda")?], end)?;
            hole = w.hole();
            ("I2C", i2c(&w), "SDA is read at each rise of SCL; a change of SDA while SCL is high is START or STOP; addresses are 7-bit")
        }
        "spi" => {
            let miso = o.one("miso")?.is_some();
            let cs = o.one("cs")?.is_some();
            let mut cols = vec![col("sck")?, col("mosi")?];
            if miso {
                cols.push(col("miso")?);
            }
            if cs {
                cols.push(col("cs")?);
            }
            let mode = whole(o.need("mode", USAGE)?, "--mode", 0, 3)? as u32;
            let bits = whole(o.one("bits")?.unwrap_or("8"), "--bits", 1, 32)? as u32;
            let w = wave(&table, &name, &cols, end)?;
            hole = w.hole();
            ("SPI", spi(&w, miso, cs, mode, bits, o.flag("lsb-first")), "data is taken as it was just before the sampling edge of the mode given; chip select is active low")
        }
        "can" => {
            let rate = whole(o.need("bitrate", USAGE)?, "--bitrate", 1, 1_000_000)?;
            let sample = whole(o.one("sample")?.unwrap_or("75"), "--sample", 10, 95)?;
            let w = wave(&table, &name, &[col("rx")?], end)?;
            hole = w.hole();
            ("CAN", can(&w, rate, sample), "classic CAN by ISO 11898-1: stuffed bits taken out, CRC-15 (0x4599) worked from the bits read")
        }
        v => return Err(format!("{v} is not a bus this command reads (uart, i2c, spi, can)\n\n{USAGE}")),
    };
    let mut lines = lines;
    if lines.is_empty() {
        lines.push(Line::open("Traffic on the wires", "no start of a transfer was found in the capture"));
    }
    if let Some(why) = hole {
        lines.push(Line::open("Whole capture", format!("{why}, so what was on the wires then is not known, and a transfer over it is not read right")));
    }
    let out = Out { title: format!("{title} capture {name}"), head: vec![], facts, lines, notes: vec![note.into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 100 microseconds are 100 000 000 picoseconds, with either micro sign. A unit that is not known is refused.
    #[test]
    fn the_unit_of_the_time_heading_is_read_or_refused() {
        for head in ["Time [us]", "Time [\u{b5}s]", "Time (\u{3bc}s)"] {
            let t = field::table(&format!("{head},RX\n0,1\n100,0\n"), "a.csv").unwrap();
            assert_eq!(wave(&t, "a.csv", &[1], None).unwrap().t, [0, 100_000_000], "{head}");
        }
        let t = field::table("Time [min],RX\n0,1\n", "b.csv").unwrap();
        assert!(wave(&t, "b.csv", &[1], None).is_err());
    }
}

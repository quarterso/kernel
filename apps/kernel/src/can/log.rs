//! Saved CAN traffic: the logs of candump and ASC files.

use std::io::BufRead;

use super::{Problems, each_line};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Data,
    /// Asks another node for its data, and has none.
    Remote,
    /// The controller tells of a mistake on the bus. The bytes are those of Linux: `linux/can/error.h`.
    Error,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    /// Seconds as the log counts them: since 1970, or since the beginning. None when it does not say it as a number.
    pub t: Option<f64>,
    /// "can0", or the number of the channel.
    pub bus: String,
    /// 11 bits, or 29 when it is extended. For an error frame the kind of mistake.
    pub id: u32,
    pub extended: bool,
    pub kind: Kind,
    /// CAN FD, with up to 64 bytes.
    pub fd: bool,
    /// For a remote frame it is empty, and `asks` says how many bytes it wants.
    pub data: Vec<u8>,
    pub asks: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub frames: u64,
    /// Lines that are fine and hold no frame: heads, statistics, remarks.
    pub other: u64,
    pub problems: Problems,
}

/// Reads a log a line at a time, so it can be of any size. These are known:
///
/// - `candump -l`: `(1436509052.249713) vcan0 044#2A366C2BBA`, with CAN FD, remote and error frames;
/// - what candump prints: `can0  123   [8]  11 22 33 44 55 66 77 88`, also with the time before it;
/// - ASC files with classic frames: `0.015991 1  123  Rx  d 8 01 02 03 04 05 06 07 08`.
///
/// Damaged lines are counted and left out, and so is the end of a block that an ASC file has begun and not ended. A file without
/// any frame is an error.
pub fn read(from: impl BufRead, mut each: impl FnMut(&Frame)) -> Result<Summary, String> {
    let (mut out, mut problems) = (Summary::default(), Problems::default());
    let mut asc: Option<Asc> = None;
    let (mut begun, mut last) = (false, 0);
    each_line(from, &mut problems, |no, line, problems| {
        if line.is_empty() {
            return;
        }
        if !begun && (line.starts_with("date ") || line.starts_with("base ")) {
            asc = Some(Asc::default());
        }
        (begun, last) = (true, no);
        let got = match &mut asc {
            Some(a) => a.line(line),
            None => candump(line).map(Some),
        };
        match got {
            Ok(Some(f)) => {
                out.frames += 1;
                each(&f);
            }
            Ok(None) => out.other += 1,
            Err(e) => problems.add(no, e),
        }
    })?;
    // The program that writes the file writes the end of a block as the last thing. Without it, frames can be missing.
    if asc.is_some_and(|a| a.open) {
        problems.add(last, NO_END);
    }
    out.problems = problems;
    if out.frames == 0 {
        let why = out.problems.first.first().map_or(String::new(), |p| format!(": line {}: {}", p.0, p.1));
        return Err(format!("there are no CAN frames in it{why}"));
    }
    Ok(out)
}

type Maybe<T> = Result<T, &'static str>;

const NO_ID: &str = "the address is not understood";
const NO_DATA: &str = "the data is not understood";
const NO_END: &str = "the block that began before has no End TriggerBlock, so the file may be cut off";
const XL: &str = "a CAN XL frame, which is not read";

/// Two digits for each byte. Points may stand between them.
fn bytes(s: &str) -> Maybe<Vec<u8>> {
    let d: Vec<u8> = s.chars().filter(|c| *c != '.').map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>().ok_or(NO_DATA)?;
    if d.len() % 2 == 1 {
        return Err("half a byte is missing");
    }
    Ok(d.chunks(2).map(|p| p[0] << 4 | p[1]).collect())
}

fn hex(s: &str) -> Option<u32> {
    // The parser of the standard library would take a plus sign too.
    s.bytes().all(|b| b.is_ascii_hexdigit()).then(|| u32::from_str_radix(s, 16).ok()).flatten()
}

/// Three digits are an address of 11 bits, and eight one of 29 bits with the marks of Linux above it.
fn address(s: &str, f: &mut Frame) -> Maybe<()> {
    let id = hex(s).ok_or(NO_ID)?;
    match s.len() {
        3 if id <= 0x7ff => f.id = id,
        8 => {
            f.id = id & 0x1fff_ffff;
            f.extended = id & 0x2000_0000 == 0;
            if !f.extended {
                f.kind = Kind::Error;
            }
        }
        _ => return Err(NO_ID),
    }
    Ok(())
}

/// One line of candump. The compact form is described in `lib.h` of can-utils:
/// <https://github.com/linux-can/can-utils/blob/master/lib.h>
fn candump(line: &str) -> Maybe<Frame> {
    let mut f = Frame::default();
    let rest = match line.strip_prefix('(') {
        Some(r) => {
            let (t, r) = r.split_once(')').ok_or("the time has no end")?;
            f.t = t.trim().parse().ok().filter(|t: &f64| t.is_finite());
            r
        }
        None => line,
    };
    let mut words = rest.split_whitespace();
    f.bus = words.next().ok_or("it ends after the time")?.into();
    let mut word = words.next().ok_or("it ends after the name of the bus")?;
    if let Some((id, body)) = word.split_once('#') {
        if id.len() == 5 {
            return Err(XL);
        }
        address(id, &mut f)?;
        if let Some(body) = body.strip_prefix('#') {
            // One digit of flags, then the data.
            body.get(..1).and_then(hex).filter(|_| f.kind == Kind::Data).ok_or(NO_DATA)?;
            f.fd = true;
            f.data = bytes(&body[1..])?;
        } else {
            let body = body.split_once('_').map_or(body, |b| b.0);
            if let Some(n) = body.strip_prefix(['R', 'r']).filter(|_| f.kind == Kind::Data) {
                f.kind = Kind::Remote;
                f.asks = if n.is_empty() { 0 } else { n.parse().ok().filter(|n| *n <= 8).ok_or(NO_DATA)? };
            } else {
                f.data = bytes(body)?;
            }
        }
        return if f.data.len() > if f.fd { 64 } else { 8 } { Err("it has too many bytes") } else { Ok(f) };
    }
    if matches!(word, "RX" | "TX") {
        // Behind it stand two marks, for a fast frame and for a node with trouble: "RX - -", "TX B E".
        word = words.by_ref().find(|w| !matches!(*w, "-" | "B" | "E")).ok_or(NO_ID)?;
    }
    address(word, &mut f)?;
    let size = words.next().ok_or("it has no length")?;
    let n: Option<usize> = if let Some(s) = size.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        if s.len() > 2 {
            return Err(XL);
        }
        f.fd = s.len() == 2;
        s.parse().ok().filter(|n| *n <= if f.fd { 64 } else { 8 })
    } else {
        // "{B}" is a raw length above 8, and that means 8.
        size.strip_prefix('{').and_then(|s| s.strip_suffix('}')).and_then(hex).filter(|n| (9..16).contains(n)).map(|_| 8)
    };
    let n = n.ok_or("the length is not understood")?;
    if words.clone().next() == Some("remote") {
        (f.kind, f.asks) = (Kind::Remote, n);
        return Ok(f);
    }
    for _ in 0..n {
        let w = words.next().ok_or("it has fewer bytes than it says")?;
        f.data.push(hex(w).filter(|_| w.len() == 2).ok_or(NO_DATA)? as u8);
    }
    Ok(f)
}

/// What an ASC file has said in its head, and the time so far.
#[derive(Default)]
struct Asc {
    decimal: bool,
    /// Each time counts from the line before.
    relative: bool,
    now: f64,
    /// A block has begun and not ended.
    open: bool,
}

impl Asc {
    fn line(&mut self, line: &str) -> Maybe<Option<Frame>> {
        let w: Vec<&str> = line.split_whitespace().take(80).collect();
        if w[0] == "base" {
            self.decimal = w.get(1) == Some(&"dec");
            self.relative = w.get(2) == Some(&"timestamps") && w.get(3) == Some(&"relative");
            return Ok(None);
        }
        if w.get(1).is_some_and(|x| x.eq_ignore_ascii_case("triggerblock")) {
            let begins = w[0].eq_ignore_ascii_case("begin");
            if begins || w[0].eq_ignore_ascii_case("end") {
                let lost = begins && self.open;
                self.open = begins;
                return if lost { Err(NO_END) } else { Ok(None) };
            }
        }
        let Some(t) = w[0].parse::<f64>().ok().filter(|t| t.is_finite()) else {
            let frame = !w[0].starts_with("//") && matches!(w.get(3), Some(&("Rx" | "Tx")));
            return if frame { Err("the time is not understood") } else { Ok(None) };
        };
        self.now = if self.relative { self.now + t } else { t };
        let channel = w.get(1).copied().unwrap_or_default();
        if channel == "CANFD" {
            return Err("a CAN FD frame in an ASC file, which is not read");
        }
        if channel.is_empty() {
            return Err("it ends after its time");
        }
        if channel.parse::<u32>().is_err() {
            return Ok(None);
        }
        let mut f = Frame { t: Some(self.now), bus: channel.into(), ..Frame::default() };
        if w.get(2) == Some(&"ErrorFrame") {
            f.kind = Kind::Error;
            return Ok(Some(f));
        }
        let (id, kind) = match w.get(2..5) {
            Some(&[id, "Rx" | "Tx", kind @ ("d" | "r")]) => (id, kind),
            // It is a frame, and leaving it out in silence would hide its values.
            Some(&[_, "Rx" | "Tx", _]) => return Err("a frame of a kind that is not read"),
            _ if matches!(w.get(3), Some(&("Rx" | "Tx"))) => return Err("it ends before its data"),
            // A time and a channel alone, or with an address: the rest of the line is lost.
            _ if w.len() < 4 && w.get(2).is_none_or(|id| hex(id.trim_end_matches(['x', 'X'])).is_some()) => return Err("it ends before its data"),
            _ => return Ok(None),
        };
        let number = |s: &str| if self.decimal { s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse().ok()).flatten() } else { hex(s) };
        let digits = id.strip_suffix(['x', 'X']);
        f.extended = digits.is_some();
        f.id = number(digits.unwrap_or(id)).filter(|id| *id <= if f.extended { 0x1fff_ffff } else { 0x7ff }).ok_or(NO_ID)?;
        // The length is one digit up to f. All above 8 mean 8.
        let n = match w.get(5) {
            Some(s) => hex(s).filter(|n| *n < 16).ok_or("the length is not understood")?.min(8) as usize,
            None if kind == "r" => 0,
            None => return Err("it has no length"),
        };
        if kind == "r" {
            (f.kind, f.asks) = (Kind::Remote, n);
            return Ok(Some(f));
        }
        for s in w.get(6..6 + n).ok_or("it has fewer bytes than it says")? {
            f.data.push(number(s).filter(|b| *b < 256).ok_or(NO_DATA)? as u8);
        }
        Ok(Some(f))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(s: &str) -> (Vec<Frame>, Summary) {
        let mut v = vec![];
        let n = read(s.as_bytes(), |f| v.push(f.clone())).unwrap_or_else(|e| panic!("{e}: {s}"));
        (v, n)
    }

    #[test]
    fn the_examples_of_can_utils_are_read() {
        // From the remarks on parse_canframe: https://github.com/linux-can/can-utils/blob/master/lib.h
        let f = |id, data: &[u8]| Frame { bus: "c".into(), id, data: data.to_vec(), ..Frame::default() };
        let eight = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];
        for (s, want) in [
            ("123#", f(0x123, &[])),
            ("12345678#", Frame { extended: true, ..f(0x1234_5678, &[]) }),
            ("123#R", Frame { kind: Kind::Remote, ..f(0x123, &[]) }),
            ("123#R7", Frame { kind: Kind::Remote, asks: 7, ..f(0x123, &[]) }),
            ("123#R8_9", Frame { kind: Kind::Remote, asks: 8, ..f(0x123, &[]) }),
            ("7A1#r", Frame { kind: Kind::Remote, ..f(0x7a1, &[]) }),
            ("123#00", f(0x123, &[0])),
            ("123#1122334455667788_E", f(0x123, &eight)),
            ("123#11.2233.44556677.88", f(0x123, &eight)),
            ("32345678#112233", Frame { kind: Kind::Error, ..f(0x1234_5678, &eight[..3]) }),
            ("123##0112233", Frame { fd: true, ..f(0x123, &eight[..3]) }),
            ("123##3", Frame { fd: true, ..f(0x123, &[]) }),
        ] {
            assert_eq!(candump(&format!("c {s}")), Ok(want), "{s}");
        }
        assert_eq!(candump("c 45123#81:00:12345678#11223344.556677"), Err(XL));
        // And what it prints for people.
        for (s, want) in [
            ("12345678   [3]  11 22 33", Frame { extended: true, ..f(0x1234_5678, &eight[..3]) }),
            ("12345678   [0]  remote request", Frame { extended: true, kind: Kind::Remote, ..f(0x1234_5678, &[]) }),
            ("14B0DC51   [8]  4A 94 E8 2A EC 58 55 62   'J..*.XUb'", Frame { extended: true, ..f(0x14b0_dc51, &[0x4a, 0x94, 0xe8, 0x2a, 0xec, 0x58, 0x55, 0x62]) }),
            ("321   {B}  11 22 33 44 55 66 77 88", f(0x321, &eight)),
            ("20001111   [7]  C6 23 7B 32 69 98 3C      ERRORFRAME", Frame { kind: Kind::Error, ..f(0x1111, &[0xc6, 0x23, 0x7b, 0x32, 0x69, 0x98, 0x3c]) }),
            ("12345678  [03]  11 22 33", Frame { extended: true, fd: true, ..f(0x1234_5678, &eight[..3]) }),
            ("TX B -  123  [03]  11 22 33", Frame { fd: true, ..f(0x123, &eight[..3]) }),
        ] {
            assert_eq!(candump(&format!(" c  {s}")), Ok(want), "{s}");
        }
    }

    #[test]
    fn damaged_lines_are_counted_and_left_out() {
        let (f, s) = all("(1436509052.249713) vcan0 044#2A366C2BBA\n(1.5) can0 123#0\n(2.5) can0 123#112233445566778899\n(x) can1 7FF#\n\ncan0 123 [8] 11 22\ncan0 800#\n(3\n+12#00\ncan0 +12#00");
        assert_eq!(f.iter().map(|f| (f.t, f.bus.as_str(), f.id, f.data.len())).collect::<Vec<_>>(), [(Some(1_436_509_052.249_713), "vcan0", 0x44, 5), (None, "can1", 0x7ff, 0)]);
        assert_eq!((s.frames, s.problems.count), (2, 7));
        assert!(read(&b"hello world\n"[..], |_| ()).unwrap_err().contains("line 1"));
        assert!(read(&b""[..], |_| ()).is_err());
    }

    #[test]
    fn asc_files_are_read() {
        let head = |b: &str| format!("date Wed Apr 19 10:00:00.000 am 2017\nbase {b}\ninternal events logged\nBegin Triggerblock Wed Apr 19 10:00:00.000 am 2017\n   0.000000 Start of measurement\n");
        let t = head("hex  timestamps absolute")
            + "   0.015991 1  7B              Rx   d 8 01 02 03 04 05 06 07 F8  Length = 0 BitCount = 0\n   0.5 2  18EBFF00x       Tx   d 2 A0 0F\n   1.0 1  ErrorFrame\n   1.5 1  123 Rx r 4\n   2.0 1  Statistic: D 1 R 0\n   2.1 CANFD 1 Rx 123 1 0 8 8 01\n   2.2 1 800 Rx d 0\n   2.3 1 123 TxRq d 1 00\n   2.4 1 123 Rx q 1 00\nEnd TriggerBlock\n";
        let (f, s) = all(&t);
        assert_eq!(f.iter().map(|f| (f.t.unwrap(), f.id, f.extended, f.kind, f.data.len(), f.asks)).collect::<Vec<_>>(), [(0.015991, 0x7b, false, Kind::Data, 8, 0), (0.5, 0x18eb_ff00, true, Kind::Data, 2, 0), (1., 0, false, Kind::Error, 0, 0), (1.5, 0x123, false, Kind::Remote, 0, 4)]);
        assert_eq!((f[0].data[7], s.problems.count), (0xf8, 3));
        let (f, _) = all(&(head("dec  timestamps relative") + "   0.5 1  123 Rx d 2 10 255\n   0.25 1  123 Rx d 1 7\n"));
        assert_eq!(f.iter().map(|f| (f.t.unwrap(), f.id, f.data.clone())).collect::<Vec<_>>(), [(0.5, 123, vec![10, 255]), (0.75, 123, vec![7])]);
    }

    /// The program that writes the file writes "End TriggerBlock" last. A copy that stopped before it can have lost frames.
    #[test]
    fn an_asc_file_that_is_cut_after_a_whole_line_is_told() {
        let head = "date Wed Apr 19 10:00:00.000 am 2017\nbase hex  timestamps absolute\n";
        let (begin, end) = ("Begin Triggerblock Wed Apr 19 10:00:00.000 am 2017\n", "End TriggerBlock\n");
        let frames: String = (0..100).map(|n| format!("   {n}.000000 1  123             Rx   d 2 01 02\n")).collect();
        let (_, s) = all(&format!("{head}{begin}{frames}"));
        assert_eq!((s.frames, s.problems.count, s.problems.first[0].0), (100, 1, 103));
        assert!(s.problems.first[0].1.contains("no End TriggerBlock"), "{:?}", s.problems);
        // The whole file, two blocks one after the other, and a file that was written without blocks.
        for whole in [format!("{head}{begin}{frames}{end}"), format!("{head}{begin}{frames}{end}{begin}{frames}{end}"), format!("{head}{frames}")] {
            assert_eq!(all(&whole).1.problems.count, 0, "{whole}");
        }
        // The first of two blocks has lost its end.
        assert_eq!(all(&format!("{head}{begin}{frames}{begin}{frames}{end}")).1.problems.first[0].0, 104);
    }

    /// Each of these lines was a frame. Only heads, statistics and remarks are passed over without a word.
    #[test]
    fn a_damaged_line_of_an_asc_file_is_never_passed_over() {
        let of = |line: &str| all(&format!("date x\nbase hex  timestamps absolute\n0.1 1 123 Rx d 1 00\n{line}\n")).1.problems.count;
        for line in ["0.2 1 123 Rx", "0.2 1 123 Rx d", "0.2 1 123", "0.2 1", "0.2", "0.x2 1 123 Rx d 1 00", "0.2 1 12G Rx d 1 00"] {
            assert_eq!(of(line), 1, "{line}");
        }
        for line in ["0.2 1 123 Rx d 1 00", "0.2 1  Statistic: D 1 R 0", "0.2 1 OverloadFrame", "0.2 Start of measurement", "// 0.2 1 Rx d 1 00", "0.2 CAN 1 Status:chip status error active"] {
            assert_eq!(of(line), 0, "{line}");
        }
    }
}

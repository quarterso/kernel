//! DBC files: which signals stand in the frames of a CAN bus, and their values in real units.

use std::collections::HashMap;

use super::Problems;

/// How the bits of a signal are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Number {
    Unsigned,
    Signed,
    /// IEEE 754 with 32 or 64 bits.
    Float,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Signal {
    pub name: String,
    /// As the file counts: bit 0 is the lowest of the first byte, bit 8 the lowest of the second. It is the lowest bit of
    /// an Intel signal and the highest of a Motorola one.
    pub start: u32,
    /// 1 to 64 bits.
    pub bits: u32,
    /// The lowest byte comes first ("Intel", `@1`). Else the highest does ("Motorola", `@0`).
    pub intel: bool,
    pub number: Number,
    /// value = raw * factor + offset, in `unit`.
    pub factor: f64,
    pub offset: f64,
    /// In `unit`. Both are 0 when the file gives no limits.
    pub min: f64,
    pub max: f64,
    pub unit: String,
    /// Names for raw values.
    pub labels: HashMap<i128, String>,
    pub comment: String,
    /// It is only there for some values of another signal.
    pub when: Option<When>,
}

/// A condition on the raw value of another signal in the same message.
#[derive(Debug, Clone, PartialEq)]
pub struct When {
    /// Its place in `signals`. None when the file does not tell it, and then the signal is never there.
    pub switch: Option<usize>,
    /// From and to, both included.
    pub values: Vec<(u64, u64)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Message {
    pub id: u32,
    pub extended: bool,
    pub name: String,
    /// Bytes.
    pub size: u32,
    pub sender: String,
    pub comment: String,
    pub signals: Vec<Signal>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dbc {
    pub messages: Vec<Message>,
    pub problems: Problems,
    /// The first line that was left out and could change how a value is read, and not only leave one out.
    pub doubt: Option<(u64, String)>,
    by_id: HashMap<(u32, bool), usize>,
}

/// The value of one signal in one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading<'a> {
    pub signal: &'a Signal,
    /// Its place in the signals of the message.
    pub index: usize,
    /// The bits as a whole number, before factor and offset. For a float these are its bits.
    pub raw: i128,
    /// In `signal.unit`. The raw value goes in exactly up to 2^53.
    pub value: f64,
    pub label: Option<&'a str>,
    /// Beyond the limits that the file gives, or no number at all.
    pub outside: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Decoded<'a> {
    pub readings: Vec<Reading<'a>>,
    /// Signals for which the frame was too short, or too short to tell whether they are in it.
    pub short: Vec<&'a str>,
}

impl Signal {
    /// The bits out of the data, or None when it ends before.
    fn raw(&self, data: &[u8]) -> Option<u64> {
        let bit = |at: u32| data.get((at / 8) as usize).map(|b| u64::from(b >> (at % 8) & 1));
        if self.intel {
            (0..self.bits).try_fold(0, |x, k| Some(x | bit(self.start + k)? << k))
        } else {
            // From the highest bit down, and from the lowest of a byte on to the highest of the next.
            let mut at = self.start;
            (0..self.bits).try_fold(0, |x, _| {
                let v = x << 1 | bit(at)?;
                at = if at % 8 == 0 { at + 15 } else { at - 1 };
                Some(v)
            })
        }
    }

    /// How many bytes a frame must have for it.
    fn needs(&self) -> u32 {
        if self.intel { (self.start + self.bits).div_ceil(8) } else { self.start / 8 + (7 - self.start % 8 + self.bits).div_ceil(8) }
    }

    fn reading(&self, index: usize, bits: u64) -> Reading<'_> {
        let raw = match self.number {
            Number::Signed => i128::from((bits << (64 - self.bits)) as i64 >> (64 - self.bits)),
            _ => i128::from(bits),
        };
        let plain = match self.number {
            Number::Float if self.bits == 32 => f64::from(f32::from_bits(bits as u32)),
            Number::Float => f64::from_bits(bits),
            _ => raw as f64,
        };
        let value = plain * self.factor + self.offset;
        // 2047 * 0.01 + 250 can come out a little above 270.47, and that is not outside.
        let room = 1e-9 * self.min.abs().max(self.max.abs());
        let beyond = self.min < self.max && !(self.min - room..=self.max + room).contains(&value);
        // A name of a float belongs to its number, and not to its bits.
        let of = if self.number == Number::Float { whole(plain) } else { Some(raw) };
        let label = of.and_then(|n| self.labels.get(&n)).map(String::as_str);
        Reading { signal: self, index, raw, value, label, outside: beyond || !value.is_finite() }
    }
}

/// A number without a fraction, as the names of values are kept.
fn whole(v: f64) -> Option<i128> {
    (v.fract() == 0. && v.abs() < 1e19).then_some(v as i128)
}

/// A switch can stand behind another switch, so often at the most.
const DEEP: u32 = 8;

impl Message {
    /// The signals of one frame. Those that are switched off in it are left out.
    pub fn decode(&self, data: &[u8]) -> Decoded<'_> {
        let mut out = Decoded::default();
        for (i, s) in self.signals.iter().enumerate() {
            match (self.there(s, data, DEEP), s.raw(data)) {
                (Some(false), _) => {}
                (Some(true), Some(b)) => out.readings.push(s.reading(i, b)),
                _ => out.short.push(&s.name),
            }
        }
        out
    }

    /// None when the frame ends before its switch, so that nobody can say it.
    fn there(&self, s: &Signal, data: &[u8], deep: u32) -> Option<bool> {
        let Some(w) = &s.when else { return Some(true) };
        let Some(switch) = w.switch.and_then(|i| self.signals.get(i)).filter(|_| deep > 0) else { return Some(false) };
        if !self.there(switch, data, deep - 1)? {
            return Some(false);
        }
        let v = switch.raw(data)?;
        Some(w.values.iter().any(|r| (r.0..=r.1).contains(&v)))
    }
}

/// More signals than this in one message are no real file.
const SIGNALS: usize = 16_384;
/// Nor does a signal begin behind this bit. The largest J1939 message has 1785 bytes.
const START: u32 = 1 << 16;
/// A remark over several lines is given up after so many bytes: its end is missing.
const REMARK: usize = 1 << 16;
/// The number of VECTOR__INDEPENDENT_SIG_MSG, under which an editor keeps the signals that stand in no message.
const NOWHERE: u32 = 0xc000_0000;

impl Dbc {
    /// Reads a file in UTF-8 or Latin-1. Lines that cannot be understood are told in `problems` and left out. A file
    /// without any message is an error.
    pub fn read(bytes: &[u8]) -> Result<Dbc, String> {
        let text = match std::str::from_utf8(bytes) {
            Ok(t) => t.trim_start_matches('\u{feff}').to_string(),
            Err(_) => bytes.iter().map(|b| *b as char).collect(),
        };
        let mut r = Reader::default();
        let (mut rest, mut no) = (text.as_str(), 1);
        while !rest.is_empty() {
            let line_end = |from: usize| rest[from..].find('\n').map_or(rest.len(), |n| from + n);
            let mut end = line_end(0);
            let mut closed = true;
            // Only the text of a remark goes over several lines.
            if rest[..end].trim_start().starts_with("CM_ ") {
                let begin = rest[..end].find('"').map(|n| n + 1);
                if let Some(at) = begin.and_then(|b| Some(b + text_end(&rest.as_bytes()[b..rest.len().min(b + REMARK)])?)) {
                    let first = end;
                    end = line_end(at);
                    closed = end == first || rest[at + 1..end].trim() == ";";
                }
            }
            let line = rest[..end].trim();
            let told = if closed { r.line(line, no) } else { Err(NOT_CLOSED) };
            if let Err(e) = told {
                r.out.problems.add(no, e);
                // A switch that is lost can make another one look like the only one. A name that is lost can make 255 "Not
                // available" look like a measurement.
                let mark: Vec<&str> = line.split(':').next().unwrap_or("").split_whitespace().collect();
                let how = ["SIG_VALTYPE_", "VAL_"].iter().any(|k| line.starts_with(k)) || line.starts_with("SG_MUL_VAL_") || matches!(mark[..], ["SG_", _, m] if m.ends_with('M'));
                if r.out.doubt.is_none() && (e == NOT_CLOSED || e.contains("is there twice") || how && ![NO_SIGNAL, NO_MESSAGE].contains(&e)) {
                    r.out.doubt = Some((no, e.to_string()));
                }
            }
            no += rest[..end].bytes().filter(|b| *b == b'\n').count() as u64 + 1;
            rest = rest.get(end + 1..).unwrap_or("");
        }
        // The names of values stand at the end of the file. A line that is whole ends with a sign or with the end of the line.
        if !text.ends_with('\n') && !text.trim_end().ends_with(';') {
            let why = "it has no line end, so the file may be cut off. Add a line end if it is whole";
            r.out.problems.add(no - 1, why);
            r.out.doubt.get_or_insert_with(|| (no - 1, why.to_string()));
        }
        r.end()
    }

    /// The place in `messages`.
    pub fn place(&self, id: u32, extended: bool) -> Option<usize> {
        self.by_id.get(&(id, extended)).copied()
    }
}

/// The place of the mark that ends a text. One behind a backslash belongs to the text.
fn text_end(b: &[u8]) -> Option<usize> {
    (0..b.len()).find(|i| b[*i] == b'"' && (*i == 0 || b[i - 1] != b'\\'))
}

type Told<T> = Result<T, &'static str>;

const NO_NUMBER: &str = "a number in it is not understood";
const NO_SIGNAL: &str = "it speaks of a signal that is not there";
const NO_MESSAGE: &str = "it speaks of a message that is not there";
/// In "D:\logs\" the last mark can be read as one of the text, which then goes on up to the next mark of the file.
const NOT_CLOSED: &str = "its text goes over several lines and no ; ends it, so other lines of the file can be lost in it. Remove a backslash or a quotation mark in the text";

/// The rest of a line.
struct Cursor<'a>(&'a str);

impl<'a> Cursor<'a> {
    fn sign(&mut self, c: char) -> Told<()> {
        self.0 = self.0.trim_start().strip_prefix(c).ok_or("a sign is missing in it")?;
        Ok(())
    }

    /// Up to a space or one of the signs that stand between things.
    fn word(&mut self) -> &'a str {
        let s = self.0.trim_start();
        let n = s.find(|c: char| c.is_whitespace() || ":;|@()[],\"".contains(c)).unwrap_or(s.len());
        let (w, rest) = s.split_at(n);
        self.0 = rest;
        w
    }

    fn name(&mut self) -> Told<&'a str> {
        Some(self.word()).filter(|w| !w.is_empty()).ok_or("a name is missing in it")
    }

    fn number(&mut self) -> Told<u32> {
        self.word().parse().map_err(|_| NO_NUMBER)
    }

    fn real(&mut self) -> Told<f64> {
        self.word().parse().ok().filter(|v: &f64| v.is_finite()).ok_or(NO_NUMBER)
    }

    fn text(&mut self) -> Told<String> {
        self.sign('"')?;
        let end = text_end(self.0.as_bytes()).ok_or("a text in it has no end")?;
        let t = self.0[..end].replace("\\\"", "\"");
        self.0 = &self.0[end + 1..];
        Ok(t)
    }
}

/// How a signal stands in its line: "M", "m3", "m3M", or nothing.
#[derive(Clone, Copy)]
struct Mark {
    switch: bool,
    value: Option<u64>,
    line: u64,
}

#[derive(Default)]
struct Reader {
    out: Dbc,
    /// The place of each signal, by message and name.
    names: HashMap<(usize, String), usize>,
    /// For each message and signal.
    marks: Vec<Vec<Mark>>,
    /// The message whose signals come now. None after one that could not be read.
    now: Option<usize>,
}

impl Reader {
    fn line(&mut self, line: &str, no: u64) -> Told<()> {
        // In the list of keywords at the beginning each stands alone.
        let Some((key, rest)) = line.split_once(char::is_whitespace) else { return Ok(()) };
        let mut c = Cursor(rest);
        match key {
            "BO_" => return self.message(&mut c),
            "SG_" => return self.signal(&mut c, no),
            "VAL_" | "SIG_VALTYPE_" | "SG_MUL_VAL_" | "CM_" => {}
            _ => return Ok(()),
        }
        let remark = if key == "CM_" { c.word() } else { "" };
        if key == "CM_" && !matches!(remark, "BO_" | "SG_") {
            return Ok(());
        }
        let id = match c.number() {
            Ok(NOWHERE) => return Ok(()),
            Ok(id) => id,
            // The values of an environment variable: a name, and no damaged number.
            Err(_) if key == "VAL_" && !rest.trim_start().starts_with(|x: char| x.is_ascii_digit()) => return Ok(()),
            Err(e) => return Err(e),
        };
        let m = *self.out.by_id.get(&split(id)?).ok_or(NO_MESSAGE)?;
        if remark == "BO_" {
            self.out.messages[m].comment = c.text()?;
            return Ok(());
        }
        let mut place = || -> Told<usize> { self.names.get(&(m, c.name()?.to_string())).copied().ok_or(NO_SIGNAL) };
        let s = place()?;
        if key == "SG_MUL_VAL_" {
            // "SG_MUL_VAL_ 100 Signal Switch 1-1, 4-7;"
            // Without it, the signal would be read by the wrong switch.
            let switch = Some(place().map_err(|_| "its switch is not there")?);
            let mut values = vec![];
            while values.is_empty() || c.sign(',').is_ok() {
                let (a, z) = c.word().split_once('-').ok_or(NO_NUMBER)?;
                values.push((a.parse().map_err(|_| NO_NUMBER)?, z.parse().map_err(|_| NO_NUMBER)?));
            }
            self.out.messages[m].signals[s].when = Some(When { switch, values });
            return Ok(());
        }
        let s = &mut self.out.messages[m].signals[s];
        match key {
            "CM_" => s.comment = c.text()?,
            "VAL_" => {
                while c.sign(';').is_err() {
                    if c.0.trim_start().is_empty() {
                        return Err("it does not end with a ;, so a name of a value can be missing");
                    }
                    let w = c.word();
                    // Some write "1.0".
                    let v = w.parse().ok().or_else(|| w.parse().ok().and_then(whole)).ok_or(NO_NUMBER)?;
                    s.labels.insert(v, c.text()?);
                }
            }
            _ => {
                let _ = c.sign(':');
                match (c.number()?, s.bits) {
                    (0, _) => {}
                    (1, 32) | (2, 64) => s.number = Number::Float,
                    _ => return Err("a float has 32 or 64 bits"),
                }
            }
        }
        Ok(())
    }

    fn message(&mut self, c: &mut Cursor) -> Told<()> {
        self.now = None;
        let id = c.number()?;
        if id == NOWHERE {
            return Ok(());
        }
        let (id, extended) = split(id)?;
        let name = c.name()?.to_string();
        c.sign(':')?;
        let size = c.number()?;
        let sender = c.word().to_string();
        let at = self.out.messages.len();
        if self.out.by_id.contains_key(&(id, extended)) {
            return Err("the address is there twice, and the first one counts");
        }
        self.out.by_id.insert((id, extended), at);
        self.out.messages.push(Message { id, extended, name, size, sender, ..Message::default() });
        self.marks.push(vec![]);
        self.now = Some(at);
        Ok(())
    }

    fn signal(&mut self, c: &mut Cursor, no: u64) -> Told<()> {
        let Some(m) = self.now else { return Ok(()) };
        let name = c.name()?.to_string();
        let w = c.word();
        let value = w.strip_suffix('M').unwrap_or(w);
        let value = if value.is_empty() { None } else { Some(value.strip_prefix('m').and_then(|v| v.parse().ok()).ok_or("its switch is not understood")?) };
        let mark = Mark { switch: w.ends_with('M'), value, line: no };
        c.sign(':')?;
        let start = c.number()?;
        c.sign('|')?;
        let bits = c.number()?;
        c.sign('@')?;
        let (intel, number) = match c.word() {
            "0+" => (false, Number::Unsigned),
            "0-" => (false, Number::Signed),
            "1+" => (true, Number::Unsigned),
            "1-" => (true, Number::Signed),
            _ => return Err("its byte order is not understood"),
        };
        c.sign('(')?;
        let factor = c.real()?;
        c.sign(',')?;
        let offset = c.real()?;
        c.sign(')')?;
        c.sign('[')?;
        let min = c.real()?;
        c.sign('|')?;
        let max = c.real()?;
        c.sign(']')?;
        let unit = c.text()?;
        if !(1..=64).contains(&bits) {
            return Err("a signal has 1 to 64 bits");
        }
        let message = &mut self.out.messages[m];
        if start > START || message.signals.len() == SIGNALS {
            return Err("there is no message that large");
        }
        if self.names.contains_key(&(m, name.clone())) {
            return Err("the signal is there twice, and the first one counts");
        }
        self.names.insert((m, name.clone()), message.signals.len());
        self.marks[m].push(mark);
        let when = value.map(|v| When { switch: None, values: vec![(v, v)] });
        let s = Signal { name, start, bits, intel, number, factor, offset, min, max, unit, labels: HashMap::new(), comment: String::new(), when };
        let fits = s.needs() <= message.size;
        message.signals.push(s);
        if fits { Ok(()) } else { Err("the signal is larger than its message") }
    }

    /// A plain "m3" belongs to the one signal of its message that is a switch and stands behind none.
    fn end(mut self) -> Result<Dbc, String> {
        for (m, marks) in self.out.messages.iter_mut().zip(&self.marks) {
            let mut switches = (0..marks.len()).filter(|i| marks[*i].switch && marks[*i].value.is_none());
            let one = switches.next().filter(|_| switches.next().is_none());
            for (s, mark) in m.signals.iter_mut().zip(marks) {
                if let Some(w) = s.when.as_mut().filter(|w| w.switch.is_none()) {
                    w.switch = one;
                    if one.is_none() {
                        self.out.problems.add(mark.line, "it is not told which switch the signal belongs to, so it is never shown");
                    }
                }
            }
        }
        if self.out.messages.is_empty() {
            let why = self.out.problems.first.first().map_or(String::new(), |p| format!(": line {}: {}", p.0, p.1));
            return Err(format!("there are no messages in it{why}"));
        }
        Ok(self.out)
    }
}

/// The highest bit of the number in the file marks an address of 29 bits.
fn split(id: u32) -> Told<(u32, bool)> {
    let (n, extended) = (id & 0x7fff_ffff, id >> 31 == 1);
    if n <= if extended { 0x1fff_ffff } else { 0x7ff } { Ok((n, extended)) } else { Err("the address is larger than 11 or 29 bits") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(t: &str) -> Dbc {
        Dbc::read(t.as_bytes()).unwrap()
    }

    fn message(d: &Dbc, id: u32, extended: bool) -> &Message {
        &d.messages[d.place(id, extended).unwrap()]
    }

    /// From the tests of cantools (MIT):
    /// <https://github.com/cantools/cantools/blob/master/tests/files/dbc/motohawk.dbc>
    const MOTOHAWK: &str = "VERSION \"1.0\"\n\nNS_ :\n\tCM_\n\tVAL_\n\tSG_MUL_VAL_\n\nBS_:\n\nBU_: PCM1 FOO\n\nBO_ 496 ExampleMessage: 8 PCM1\n SG_ Temperature : 0|12@0- (0.01,250) [229.52|270.47] \"degK\"  PCM1,FOO\n SG_ AverageRadius : 6|6@0+ (0.1,0) [0|5] \"m\" Vector__XXX\n SG_ Enable : 7|1@0+ (1,0) [0|0] \"-\" Vector__XXX\n\nCM_ BO_ 496 \"Example message used as template in MotoHawk models.\";\nBA_DEF_ BO_  \"GenMsgCycleTime\" INT 0 65535;\n\nVAL_ 496 Enable 0 \"Disabled\" 1 \"Enabled\" ;\n";

    #[test]
    fn the_example_of_cantools_gives_its_values() {
        // Its README shows this frame and these values, under "The decode subcommand":
        // https://github.com/cantools/cantools/blob/master/README.rst
        let d = read(MOTOHAWK);
        assert_eq!(d.problems.count, 0, "{:?}", d.problems);
        let m = message(&d, 0x1f0, false);
        assert_eq!((m.name.as_str(), m.size, m.sender.as_str(), m.comment.len()), ("ExampleMessage", 8, "PCM1", 52));
        let got = m.decode(&[0x80, 0x4a, 0x0f, 0, 0, 0, 0, 0]);
        let r = |n: &str| got.readings.iter().find(|r| r.signal.name == n).unwrap();
        assert!((r("Temperature").value - 255.92).abs() < 1e-9 && r("Temperature").signal.unit == "degK");
        assert_eq!((r("AverageRadius").value, r("Enable").label), (0., Some("Enabled")));
        assert!(got.readings.iter().all(|r| !r.outside) && got.short.is_empty());
        // 12 bits with a sign reach from -2048 to 2047: 229.52 and 270.47, the limits that the file gives.
        let t = |b: &[u8]| m.decode(b).readings[0].clone();
        let (low, high) = (t(&[1, 0, 0]), t(&[0, 0xff, 0xe0]));
        assert_eq!((low.raw, high.raw, low.outside, high.outside), (-2048, 2047, false, false));
        assert!((low.value - 229.52).abs() < 1e-9 && (high.value - 270.47).abs() < 1e-9);
        assert_eq!(m.decode(&[0x80]).short, ["Temperature"]);
        assert!(d.place(0x1f0, true).is_none());
    }

    #[test]
    fn bits_are_where_whole_words_have_them() {
        // Another way to the same bits: the eight bytes as one number, moved and cut.
        let data = [0x9e, 0x37, 0x79, 0xb9, 0x7f, 0x4a, 0x7c, 0x15];
        let cut = |v: u64, n: u32| v & u64::MAX >> (64 - n);
        for start in 0..64u32 {
            for bits in 1..=64u32 {
                let s = |intel| Signal { name: String::new(), start, bits, intel, number: Number::Unsigned, factor: 1., offset: 0., min: 0., max: 0., unit: String::new(), labels: HashMap::new(), comment: String::new(), when: None };
                let want = (start + bits <= 64).then(|| cut(u64::from_le_bytes(data) >> start, bits));
                assert_eq!(s(true).raw(&data), want, "intel {start}|{bits}");
                assert_eq!(s(true).needs() <= 8, want.is_some());
                // The highest bit stands so far from the front.
                let front = start / 8 * 8 + 7 - start % 8;
                let want = (front + bits <= 64).then(|| cut(u64::from_be_bytes(data) >> (64 - front - bits), bits));
                assert_eq!(s(false).raw(&data), want, "motorola {start}|{bits}");
                assert_eq!(s(false).needs() <= 8, want.is_some());
            }
        }
    }

    #[test]
    fn signs_and_floats() {
        let d = read("BO_ 2147483649 A: 16 X\n SG_ I : 0|16@1- (0.5,-1) [-5|5] \"V\" X\n SG_ F : 32|32@1- (2,0) [0|0] \"\" X\n SG_ D : 71|64@0- (1,0) [0|0] \"\" X\n SG_ B : 16|64@1+ (1,0) [0|0] \"\" X\nSIG_VALTYPE_ 2147483649 F : 1;\nSIG_VALTYPE_ 2147483649 D : 2;\nVAL_ 2147483649 I -2 \"low \\\"x\\\"\" ;\n");
        assert_eq!(d.problems.count, 0, "{:?}", d.problems);
        let m = message(&d, 1, true);
        let mut b = [0u8; 16];
        b[..2].copy_from_slice(&(-2i16).to_le_bytes());
        b[4..8].copy_from_slice(&1.5f32.to_le_bytes());
        b[8..].copy_from_slice(&(-0.1f64).to_be_bytes());
        let r = m.decode(&b).readings;
        assert_eq!(r.iter().map(|r| r.value).take(3).collect::<Vec<_>>(), [-2., 3., -0.1]);
        assert_eq!((r[0].raw, r[0].label, r[0].outside), (-2, Some("low \"x\""), false));
        b[4..8].copy_from_slice(&f32::NAN.to_le_bytes());
        b[..2].copy_from_slice(&100i16.to_le_bytes());
        let r = m.decode(&b).readings;
        assert!(r[0].outside && r[0].value == 49. && r[1].outside && r[1].value.is_nan());
        b.fill(0xff);
        assert_eq!(m.decode(&b).readings[3].raw, i128::from(u64::MAX));
    }

    /// VAL_ names the number of a float. 0 and 1.5 in 32 bits have the bits 0 and 0x3fc00000.
    #[test]
    fn a_float_has_the_name_of_its_number() {
        let d = read("BO_ 1 A: 4 X\n SG_ f : 0|32@1- (1,0) [0|0] \"V\" X\nSIG_VALTYPE_ 1 f : 1;\nVAL_ 1 f -1 \"Not available\" 1069547520 \"bits\" ;\n");
        let of = |v: f32| d.messages[0].decode(&v.to_le_bytes()).readings[0].label.map(str::to_string);
        assert_eq!((of(-1.).as_deref(), of(1.5), of(1.), of(f32::NAN)), (Some("Not available"), None, None, None));
    }

    #[test]
    fn switched_signals_are_only_there_when_they_are() {
        let d = read("BO_ 100 M: 8 X\n SG_ S M : 0|8@1+ (1,0) [0|0] \"\" X\n SG_ A m0 : 8|8@1+ (1,0) [0|0] \"\" X\n SG_ B m1M : 8|8@1+ (1,0) [0|0] \"\" X\n SG_ C m2 : 16|8@1+ (1,0) [0|0] \"\" X\n SG_ E m3 : 24|8@1+ (1,0) [0|0] \"\" X\n SG_ Z : 56|8@1+ (1,0) [0|0] \"\" X\nSG_MUL_VAL_ 100 C B 2-3, 7-7;\n");
        assert_eq!(d.problems.count, 0, "{:?}", d.problems);
        let names = |b: &[u8]| d.messages[0].decode(b).readings.iter().map(|r| r.signal.name.clone()).collect::<String>();
        assert_eq!(names(&[0, 2, 0, 0, 0, 0, 0, 0]), "SAZ");
        assert_eq!(names(&[1, 1, 0, 0, 0, 0, 0, 0]), "SBZ");
        assert_eq!(names(&[1, 3, 0, 0, 0, 0, 0, 0]), "SBCZ");
        assert_eq!(names(&[1, 7, 0, 0, 0, 0, 0, 0]), "SBCZ");
        assert_eq!(names(&[3, 7, 0, 0, 0, 0, 0, 0]), "SEZ");
        assert_eq!(names(&[9, 7]), "S");
        // Without its switch nobody knows whether A is in the frame.
        assert_eq!(d.messages[0].decode(&[]).short, ["S", "A", "B", "C", "E", "Z"]);
        // A ring of switches ends, and a switch that is not told is said.
        let d = read("BO_ 1 M: 8 X\n SG_ A m0M : 0|8@1+ (1,0) [0|0] \"\" X\n SG_ B m0M : 8|8@1+ (1,0) [0|0] \"\" X\n SG_ C m0 : 8|8@1+ (1,0) [0|0] \"\" X\nSG_MUL_VAL_ 1 A B 0-0;\nSG_MUL_VAL_ 1 B A 0-0;\n");
        assert!(d.messages[0].decode(&[0; 8]).readings.is_empty());
        assert_eq!(d.problems.first[0].0, 4);
    }

    #[test]
    fn damaged_lines_are_told_and_left_out() {
        let d = read("BO_ 1 A: 1 X\n SG_ a : 0|8@1+ (1,0) [0|0] \"\" X\n SG_ a : 0|8@1+ (1,0) [0|0] \"\" X\n SG_ b : 0|65@1+ (1,0) [0|0] \"\" X\n SG_ c : 0|8@2+ (1,0) [0|0] \"\" X\n SG_ d : 0|8@1+ (inf,0) [0|0] \"\" X\n SG_ e : 0|8@1+ (1,0) [0|0] \"x\n SG_ f : 4|8@1+ (1,0) [0|0] \"\" X\nBO_ 1 B: 1 X\n SG_ g : 0|8@1+ (1,0) [0|0] \"\" X\nBO_ 2048 C: 1 X\nVAL_ 7 a 1 \"x\" ;\nVAL_ Env 1 \"x\" ;\nSIG_VALTYPE_ 1 a : 1;\nBO_ 3221225472 VECTOR__INDEPENDENT_SIG_MSG: 0 X\n SG_ h : 0|8@1+ (1,0) [0|0] \"\" X\nCM_ SG_ 1 a \"two\nlines\";\nVAL_ 1 a 5 \"five\" ;\nCM_ BO_ 1 \"no end\n");
        assert_eq!(d.problems.first.iter().map(|p| p.0).collect::<Vec<_>>(), [3, 4, 5, 6, 7, 8, 9, 11, 12, 14, 20], "{:?}", d.problems);
        assert_eq!(d.messages.iter().map(|m| m.signals.iter().map(|s| s.name.as_str()).collect::<String>()).collect::<Vec<_>>(), ["af"]);
        assert_eq!((d.messages[0].signals[0].comment.as_str(), d.messages[0].signals[0].labels[&5].as_str()), ("two\nlines", "five"));
        // A line that only leaves something out is no doubt. The same signal twice is one, and so is a float that is none.
        assert_eq!(d.doubt.as_ref().map(|x| x.0), Some(3));
        let of = |t: &str| read(&format!("BO_ 1 A: 1 X\n SG_ a : 0|8@1+ (1,0) [0|0] \"\" X\n{t}")).doubt;
        assert_eq!((of("VAL_ 7 a 1 \"x\" ;\n"), of("SIG_VALTYPE_ 7 a : 1;\n")), (None, None));
        assert_eq!(of("SIG_VALTYPE_ 1 a : 1;\n").map(|x| x.0), Some(3));
        // A switch that is not there, or that is lost, would leave the signal to another one.
        assert_eq!(of("SG_MUL_VAL_ 1 a gone 2-3;\n").map(|x| x.0), Some(3));
        assert_eq!(of(" SG_ s M : 0|99@1+ (1,0) [0|0] \"\" X\n").map(|x| x.0), Some(3));
        // The name of a value that is lost: 255 would look like a measurement. The names before it are kept.
        for t in ["VAL_ 1 a 0 \"Off\" 25x5 \"Not available\" ;\n", "VAL_ 1 a 0 \"Off\" 255 \"Not avail\n", "VAL_ 1 a 0 \"Off\"\n 255 \"Not available\" ;\n", "VAL_ 1 a 0 \"Off\""] {
            let d = read(&format!("BO_ 1 A: 1 X\n SG_ a : 0|8@1+ (1,0) [0|0] \"\" X\n{t}"));
            assert_eq!((d.doubt.map(|x| x.0), d.messages[0].signals[0].labels.len()), (Some(3), 1), "{t}");
        }
        assert_eq!((of("VAL_ 1 a 0 \"Off\" 255 \"Not available\" ;\n"), of("VAL_ 1 a 0 \"Off\" ;")), (None, None));
        assert_eq!((of("VAL_ 1x a 255 \"Not available\" ;\n").map(|x| x.0), of("VAL_ Env 255 \"Not available\" ;\n")), (Some(3), None));
        // Cut in the last line, which can be understood as it is.
        assert_eq!(Dbc::read(b"BO_ 1 A: 1 X\n SG_ a : 0|8@1+ (1,0) [0|0] \"\" X\nBO_ 2 B").unwrap().doubt.map(|x| x.0), Some(3));
        assert_eq!(Dbc::read(b"BO_ 1 A: 1 X\n SG_ a : 0|8@1+ (1,0) [0|0] \"\"").unwrap().problems.count, 1);
        assert!(Dbc::read(b"hello").is_err() && Dbc::read(b"").is_err());
    }

    /// The backslash before the last mark of a remark hides it, so the text goes on to the next mark: the one before "Not available".
    #[test]
    fn a_remark_that_takes_the_next_lines_with_it_is_a_doubt() {
        let of = |t: &str| read(&format!("BO_ 100 A: 1 X\n SG_ Temp : 0|8@1+ (1,0) [0|0] \"degC\" X\n{t}"));
        let name = "VAL_ 100 Temp 255 \"Not available\" ;\n";
        // The remark is on line 3, whatever it is about.
        for about in ["SG_ 100 Temp ", "BO_ 100 ", "BU_ X ", ""] {
            let d = of(&format!("CM_ {about}\"logs in D:\\\";\n{name}"));
            assert_eq!((d.problems.count, d.doubt.map(|x| x.0)), (1, Some(3)), "{about}");
        }
        // With a line between them, and with an empty name, whose two marks stand side by side.
        for t in [format!("SIG_VALTYPE_ 100 Temp : 0;\n{name}"), "VAL_ 100 Temp 255 \"\" ;\n".into()] {
            assert_eq!(of(&format!("CM_ SG_ 100 Temp \"D:\\\";\n{t}")).doubt.map(|x| x.0), Some(3), "{t}");
        }
        // Remarks that end: on one line, over several, with marks in them, and with the line ends of Windows.
        for text in ["in D:\\logs", "one\ntwo", "say \\\"x\\\"\nand go", "one\r\ntwo"] {
            let d = of(&format!("CM_ SG_ 100 Temp \"{text}\";\r\n{name}"));
            assert_eq!((d.problems.count, d.doubt.is_none(), d.messages[0].signals[0].labels.len()), (0, true, 1), "{text}");
        }
    }

    #[test]
    fn old_files_are_in_latin_1() {
        let d = Dbc::read(b"BO_ 1 A: 1 X\n SG_ T : 0|8@1+ (1,0) [0|0] \"\xb0C\" X\n").unwrap();
        assert_eq!(d.messages[0].signals[0].unit, "\u{b0}C");
    }
}

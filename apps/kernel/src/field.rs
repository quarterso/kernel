//! What the field commands share (`loop-timing`, `battery`, `flash-wear`, `tasks`, `config-diff`, `same-build`, `coverage`,
//! `reset-cause`): reading arguments, strict numbers, a table in CSV, and the answer in the words of every Quarter report.
//!
//! Numbers are read with `fixed`: exactly, as whole units of a small step (picoseconds for times), and refused when they have
//! more digits than the step. A number that cannot be read is refused with its line, never skipped. Comma decimals are refused.
//! A table is a CSV with a heading; a file whose last line has no line end is refused, since it may be cut.

use std::collections::BTreeMap;

use quarter_report::{Answer, Report, Verdict};
use serde_json::{Value, json};

/// The longest file that is read.
const MAX_FILE: u64 = 256 * 1024 * 1024;

pub fn read_text(path: &str) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{path} cannot be read: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{path} is not a file"));
    }
    if meta.len() > MAX_FILE {
        return Err(format!("{path} is larger than 256 MiB"));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{path} cannot be read: {e}"))?;
    if bytes.is_empty() {
        return Err(format!("{path} is empty"));
    }
    String::from_utf8(bytes).map_err(|_| format!("{path} is not text (not UTF-8)"))
}

pub fn name_of(path: &str) -> String {
    std::path::Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned())
}

pub fn wrap(r: Result<(String, i32), String>) -> (String, String, i32) {
    match r {
        Ok((out, code)) => (out, String::new(), code),
        Err(e) => (String::new(), e, 2),
    }
}

// ---- arguments

pub struct Opts {
    pub pos: Vec<String>,
    vals: BTreeMap<String, Vec<String>>,
    flags: Vec<String>,
}

/// `valued` options take the next word, `flags` do not. Anything else that starts with `--` is refused.
pub fn opts(args: &[String], valued: &[&str], flags: &[&str], usage: &str) -> Result<Opts, String> {
    let mut o = Opts { pos: vec![], vals: BTreeMap::new(), flags: vec![] };
    let mut words = args.iter();
    while let Some(w) = words.next() {
        if let Some(name) = w.strip_prefix("--") {
            if flags.contains(&name) {
                o.flags.push(name.to_string());
            } else if valued.contains(&name) {
                let v = words.next().filter(|v| !v.starts_with("--")).ok_or_else(|| format!("--{name} needs a value"))?;
                o.vals.entry(name.to_string()).or_default().push(v.clone());
            } else {
                return Err(format!("{w} is not an option of this command\n\n{usage}"));
            }
        } else {
            o.pos.push(w.clone());
        }
    }
    Ok(o)
}

impl Opts {
    pub fn one(&self, name: &str) -> Result<Option<&str>, String> {
        match self.vals.get(name).map(Vec::as_slice) {
            None => Ok(None),
            Some([v]) => Ok(Some(v.as_str())),
            Some(_) => Err(format!("--{name} is given twice")),
        }
    }
    pub fn many(&self, name: &str) -> Vec<&str> {
        self.vals.get(name).map(|v| v.iter().map(String::as_str).collect()).unwrap_or_default()
    }
    pub fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }
    pub fn need(&self, name: &str, usage: &str) -> Result<&str, String> {
        self.one(name)?.ok_or_else(|| format!("--{name} is needed\n\n{usage}"))
    }
    /// Exactly `n` words that are not options.
    pub fn files(&self, n: usize, usage: &str) -> Result<&[String], String> {
        if self.pos.len() == n {
            Ok(&self.pos)
        } else {
            Err(format!("{} file{} needed, {} given\n\n{usage}", n, if n == 1 { "" } else { "s" }, self.pos.len()))
        }
    }
}

// ---- numbers

/// `s` times 10^places as a whole number, exact. Refused: no digits, more digits than the step, text, a comma, too big.
pub fn fixed(s: &str, places: u32) -> Result<i128, String> {
    let bad = || format!("\"{s}\" is not a number");
    let t = s.trim();
    let (neg, t) = t.strip_prefix('-').map_or((false, t), |r| (true, r));
    let (mant, exp) = match t.find(['e', 'E']) {
        Some(i) => (&t[..i], t[i + 1..].parse::<i32>().map_err(|_| bad())?),
        None => (t, 0),
    };
    if exp.abs() > 60 {
        return Err(format!("\"{s}\" is too large or too small"));
    }
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    if int.is_empty() && frac.is_empty() || !int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let digits = format!("{int}{frac}");
    let digits = digits.trim_start_matches('0');
    if digits.len() > 30 {
        return Err(format!("\"{s}\" has too many digits"));
    }
    let m: i128 = if digits.is_empty() { 0 } else { digits.parse().map_err(|_| bad())? };
    let shift = i64::from(exp) - frac.len() as i64 + i64::from(places);
    let v = if m == 0 {
        0
    } else if shift >= 0 {
        let big = || format!("\"{s}\" is too large");
        if shift > 36 {
            return Err(big());
        }
        m.checked_mul(10i128.pow(shift as u32)).ok_or_else(big)?
    } else {
        let finer = || format!("\"{s}\" has finer digits than this command reads");
        if -shift > 36 {
            return Err(finer());
        }
        let div = 10i128.pow((-shift) as u32);
        if m % div != 0 {
            return Err(finer());
        }
        m / div
    };
    Ok(if neg { -v } else { v })
}

/// A plain number as f64: finite, no comma, no text.
pub fn float(s: &str) -> Result<f64, String> {
    let t = s.trim();
    if t.is_empty() || t.contains(',') || t.eq_ignore_ascii_case("nan") || t.to_lowercase().contains("inf") {
        return Err(format!("\"{s}\" is not a number"));
    }
    if !t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'e' | b'E' | b'+')) {
        return Err(format!("\"{s}\" is not a number"));
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("\"{s}\" is not a number"))
}

/// "1.5ms" or "1.5 ms" as ("1.5", "ms"). The unit is what is left; it may be empty.
pub fn num_unit(s: &str) -> (String, String) {
    let t = s.trim();
    let b = t.as_bytes();
    let (mut i, mut prev_e) = (0, false);
    while i < b.len() {
        let c = b[i];
        let is_e = (c == b'e' || c == b'E') && i > 0 && b.get(i + 1).is_some_and(|n| n.is_ascii_digit() || ((*n == b'-' || *n == b'+') && b.get(i + 2).is_some_and(u8::is_ascii_digit)));
        if !(c.is_ascii_digit() || c == b'.' || (c == b'-' && i == 0) || (prev_e && (c == b'-' || c == b'+')) || is_e) {
            break;
        }
        prev_e = is_e;
        i += 1;
    }
    (t[..i].to_string(), t[i..].trim().to_string())
}

/// Places that turn a time in this unit into picoseconds.
pub fn time_places(unit: &str) -> Option<u32> {
    match unit {
        "s" => Some(12),
        "ms" => Some(9),
        "us" | "µs" | "μs" => Some(6),
        "ns" => Some(3),
        "ps" => Some(0),
        _ => None,
    }
}

pub const TIME_UNITS: &str = "s, ms, us, ns, ps";

/// A time with its unit written, such as "1ms", in picoseconds. Zero and negative are the caller's to refuse.
pub fn time(s: &str) -> Result<i128, String> {
    let (n, u) = num_unit(s);
    if n.is_empty() {
        return Err(format!("\"{s}\" is not a time"));
    }
    let p = time_places(&u).ok_or_else(|| if u.is_empty() { format!("\"{s}\" has no unit: write a unit after the number ({TIME_UNITS})") } else { format!("\"{s}\": the time unit {u} is not known ({TIME_UNITS})") })?;
    fixed(&n, p).map_err(|e| format!("\"{s}\": {e}"))
}

/// A time that must be above zero.
pub fn time_pos(name: &str, s: &str) -> Result<i128, String> {
    let t = time(s).map_err(|e| format!("{name}: {e}"))?;
    if t <= 0 { Err(format!("{name}: {s} is not above zero")) } else { Ok(t) }
}

/// Picoseconds written exactly, in the largest unit that is at least 1.
pub fn show_ps(v: i128) -> String {
    let a = v.unsigned_abs();
    let (unit, scale) = [("s", 1_000_000_000_000u128), ("ms", 1_000_000_000), ("us", 1_000_000), ("ns", 1_000)].into_iter().find(|(_, s)| a >= *s).unwrap_or(("ps", 1));
    let (whole, rest) = (a / scale, a % scale);
    let mut t = if v < 0 { "-".to_string() } else { String::new() };
    t += &whole.to_string();
    if rest != 0 {
        let width = scale.to_string().len() - 1;
        let frac = format!("{rest:0width$}");
        t += &format!(".{}", frac.trim_end_matches('0'));
    }
    format!("{t} {unit}")
}

/// Places that turn a frequency in this unit into millihertz.
pub fn freq_places(unit: &str) -> Option<u32> {
    match unit {
        "Hz" => Some(3),
        "kHz" => Some(6),
        "MHz" => Some(9),
        "GHz" => Some(12),
        _ => None,
    }
}

pub const FREQ_UNITS: &str = "Hz, kHz, MHz, GHz";

/// A frequency with its unit written, such as "16MHz", in millihertz. Zero and negative are the caller's to refuse.
pub fn freq(s: &str) -> Result<i128, String> {
    let (n, u) = num_unit(s);
    if n.is_empty() {
        return Err(format!("\"{s}\" is not a frequency"));
    }
    let p = freq_places(&u).ok_or_else(|| if u.is_empty() { format!("\"{s}\" has no unit: write a unit after the number ({FREQ_UNITS})") } else { format!("\"{s}\": the frequency unit {u} is not known ({FREQ_UNITS})") })?;
    fixed(&n, p).map_err(|e| format!("\"{s}\": {e}"))
}

/// A whole number of the smallest step written exactly, in the largest unit of `units` (largest first) that is at least 1.
pub fn show_scaled(v: i128, units: &[(&str, u128)]) -> String {
    let a = v.unsigned_abs();
    let (unit, scale) = units.iter().copied().find(|(_, s)| a >= *s).or_else(|| units.last().copied()).unwrap_or(("", 1));
    let (whole, rest) = (a / scale, a % scale);
    let mut t = if v < 0 { "-".to_string() } else { String::new() };
    t += &whole.to_string();
    if rest != 0 {
        let width = scale.to_string().len() - 1;
        let frac = format!("{rest:0width$}");
        t += &format!(".{}", frac.trim_end_matches('0'));
    }
    format!("{t} {unit}")
}

/// Millionths written exactly as a decimal number, such as 2343750 as "2.34375".
pub fn show_micro(v: i128) -> String {
    let a = v.unsigned_abs();
    let (whole, rest) = (a / 1_000_000, a % 1_000_000);
    let mut t = if v < 0 { "-".to_string() } else { String::new() };
    t += &whole.to_string();
    if rest != 0 {
        t += &format!(".{}", format!("{rest:06}").trim_end_matches('0'));
    }
    t
}

/// Millihertz written exactly, in the largest unit that is at least 1.
pub fn show_mhz(v: i128) -> String {
    show_scaled(v, &[("GHz", 1_000_000_000_000), ("MHz", 1_000_000_000), ("kHz", 1_000_000), ("Hz", 1_000), ("mHz", 1)])
}

fn sig(v: f64, digits: usize) -> f64 {
    format!("{:.*e}", digits - 1, v).parse().unwrap_or(v)
}

/// A number written with enough digits that its rounding cannot tell another story than the verdict: it is on the same
/// side of `limit` as the real value, and equal to it only when the real value is.
pub fn show(v: f64, limit: f64) -> String {
    if v == limit {
        return short(v);
    }
    for d in 6..=17 {
        let p = sig(v, d);
        if (p <= limit) == (v <= limit) && (p >= limit) == (v >= limit) {
            return format!("{p}");
        }
    }
    format!("{v}")
}

/// A number with 6 digits, for what has no limit beside it.
pub fn short(v: f64) -> String {
    format!("{}", sig(v, 6))
}

// ---- a table in CSV

pub struct Table {
    pub head: Vec<String>,
    pub rows: Vec<(usize, Vec<String>)>,
}

pub fn table(text: &str, name: &str) -> Result<Table, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if !text.ends_with('\n') {
        return Err(format!("{name}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    if text.contains('"') {
        return Err(format!("{name}: quotes are not read. Write the file without them"));
    }
    let mut head: Option<Vec<String>> = None;
    let mut rows = vec![];
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let cells: Vec<String> = t.split(',').map(|c| c.trim().to_string()).collect();
        match &head {
            None => {
                if let Some(c) = cells.iter().find(|c| c.is_empty()) {
                    return Err(format!("{name}: line {n}: an empty heading ({c:?})"));
                }
                let mut seen: Vec<String> = cells.iter().map(|c| c.to_lowercase()).collect();
                seen.sort();
                if let Some(w) = seen.windows(2).find(|w| w[0] == w[1]) {
                    return Err(format!("{name}: line {n}: the heading {} is there twice", w[0]));
                }
                head = Some(cells);
            }
            Some(h) => {
                if cells.len() != h.len() {
                    return Err(format!("{name}: line {n}: {} cells, the heading has {}. A comma in a number is not read", cells.len(), h.len()));
                }
                rows.push((n, cells));
            }
        }
    }
    let head = head.ok_or_else(|| format!("{name}: no heading"))?;
    if rows.is_empty() {
        return Err(format!("{name}: a heading and no rows"));
    }
    Ok(Table { head, rows })
}

/// The unit a heading names: "time (ms)", "time [ms]" or "time_ms", when it is one of `known`.
pub fn head_unit(h: &str, known: &[&str]) -> Option<String> {
    let inner = [('(', ')'), ('[', ']')].iter().find_map(|(o, c)| {
        let end = h.trim_end().strip_suffix(*c)?;
        end.rfind(*o).map(|i| end[i + 1..].trim().to_string())
    });
    let cand = inner.or_else(|| h.rsplit_once('_').map(|(_, u)| u.trim().to_string()))?;
    known.iter().find(|k| **k == cand).map(|k| (*k).to_string())
}

impl Table {
    /// The one column whose heading starts with one of `starts` (case does not matter), or the one named `exact`.
    pub fn column(&self, what: &str, exact: Option<&str>, starts: &[&str]) -> Result<usize, String> {
        if let Some(e) = exact {
            return self.head.iter().position(|h| h.eq_ignore_ascii_case(e)).ok_or_else(|| format!("there is no column {e}. The columns are: {}", self.head.join(", ")));
        }
        let hits: Vec<usize> = (0..self.head.len()).filter(|i| starts.iter().any(|s| self.head[*i].to_lowercase().starts_with(s))).collect();
        match hits.as_slice() {
            [one] => Ok(*one),
            [] => Err(format!("no column for {what}: none of the headings starts with {}. The columns are: {}. Name it with an option", starts.join(" or "), self.head.join(", "))),
            _ => Err(format!("more than one column could be {what} ({}). Name it with an option", hits.iter().map(|i| self.head[*i].as_str()).collect::<Vec<_>>().join(", "))),
        }
    }
}

// ---- the answer

pub fn verdict(what: &str, value: Option<f64>, found: String, least: Option<f64>, most: Option<f64>, unit: &str, answer: Answer) -> Verdict {
    Verdict { place: vec![], what: what.into(), value, found, least, most, unit: unit.into(), answer }
}

pub struct Line {
    pub v: Verdict,
    pub note: String,
}

impl Line {
    pub fn new(v: Verdict, note: impl Into<String>) -> Line {
        let note = match (&v.answer, note.into()) {
            (Answer::NotChecked(w), n) if n.is_empty() => w.clone(),
            (_, n) => n,
        };
        Line { v, note }
    }
    /// Not checked, with its reason.
    pub fn open(what: &str, why: impl Into<String>) -> Line {
        let why = why.into();
        Line { v: verdict(what, None, String::new(), None, None, "", Answer::NotChecked(why.clone())), note: why }
    }
}

pub fn answer(ok: bool) -> Answer {
    if ok { Answer::Held } else { Answer::Crossed }
}

pub struct Out {
    pub title: String,
    pub head: Vec<String>,
    pub facts: Vec<(String, String)>,
    pub lines: Vec<Line>,
    /// What a person has to know before they believe it: the method and its limits.
    pub notes: Vec<String>,
    /// Something differs: the answer is 1 when every limit holds.
    pub differs: bool,
}

/// A reason begins with a capital, unless its first word is a path, a file or a name with an underscore: include/hal.h is
/// not Include/hal.h.
fn cap(s: &str) -> String {
    let first = s.split_whitespace().next().unwrap_or("").trim_end_matches(['.', ',', ':', ';']);
    if first.contains(['/', '\\', '.', '_']) {
        return s.to_string();
    }
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// As `finish_with`; when `told` is true (old lines that match nothing were told) and everything else passed, the exit code is 1.
pub fn finish_told(o: &mut Out, json: bool, extra: Vec<(&str, Value)>, told: bool) -> (String, i32) {
    if told && finish(o, false).1 == 0 {
        o.differs = true;
    }
    finish_with(o, json, extra)
}

/// As `finish`, with more keys in the JSON (a list of what was read, for a program that reads the answer). The text is the same.
pub fn finish_with(o: &Out, json: bool, extra: Vec<(&str, Value)>) -> (String, i32) {
    let (text, code) = finish(o, json);
    if !json {
        return (text, code);
    }
    let Ok(Value::Object(mut m)) = serde_json::from_str::<Value>(&text) else { return (text, code) };
    for (k, v) in extra {
        m.insert(k.to_string(), v);
    }
    (format!("{:#}\n", Value::Object(m)), code)
}

/// The text (or JSON) and the exit code: 0 all pass, 3 a limit fails, 5 something not checked, 1 when something differs and no limit failed.
pub fn finish(o: &Out, json: bool) -> (String, i32) {
    let rep = report(o);
    let code = rep.exit_code();
    finish_as(o, json, if (code == 0 || code == 5) && o.differs { 1 } else { code })
}

fn report(o: &Out) -> Report {
    Report { title: o.title.clone(), verdicts: o.lines.iter().map(|l| l.v.clone()).collect(), ..Report::default() }
}

/// As `finish`, for a command whose exit codes say more than its rows do. The caller gives the code, in the text of the JSON too.
pub fn finish_as(o: &Out, json: bool, code: i32) -> (String, i32) {
    let result = report(o).result();
    if json {
        let rows: Vec<Value> = o.lines.iter().map(|l| json!({"what": l.v.what, "answer": l.v.answer.word(), "found": l.v.found, "value": l.v.value, "unit": l.v.unit, "note": l.note})).collect();
        let facts: Map = o.facts.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
        let v = json!({"title": o.title, "head": o.head, "facts": facts, "result": result, "exit": code, "rows": rows, "notes": o.notes});
        return (format!("{v:#}\n"), code);
    }
    let mut out = format!("{}\n", o.title);
    for h in &o.head {
        out += &format!("{h}\n");
    }
    for (k, v) in &o.facts {
        out += &format!("  {k}: {v}\n");
    }
    if !o.lines.is_empty() {
        out += "\n";
    }
    for l in &o.lines {
        let found = if l.v.found.is_empty() { String::new() } else { format!(": {}", l.v.found) };
        let note = if l.note.is_empty() { String::new() } else { format!(". {}", cap(&l.note)) };
        out += &format!("{:<12}{}{found}{note}\n", l.v.answer.word(), l.v.what);
    }
    for n in &o.notes {
        out += &format!("Method: {n}\n");
    }
    out += &format!("{result}\n");
    (out, code)
}

type Map = serde_json::Map<String, Value>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_exact_or_refused() {
        assert_eq!(fixed("1.5", 3), Ok(1500));
        assert_eq!(fixed("1e3", 0), Ok(1000));
        assert_eq!(fixed("-0.25", 2), Ok(-25));
        assert!(fixed("1.5", 0).is_err() && fixed("1,5", 3).is_err() && fixed("nan", 3).is_err() && fixed("", 3).is_err() && fixed("1x", 3).is_err());
        assert_eq!(time("1ms"), Ok(1_000_000_000));
        assert_eq!(time("2.5 us"), Ok(2_500_000));
        assert!(time("5").is_err() && time("5 min").is_err());
        assert_eq!(show_ps(1_500_000_000), "1.5 ms");
        assert_eq!(show_ps(0), "0 ps");
        assert_eq!(show_ps(-2_000_000_000_000), "-2 s");
    }

    #[test]
    fn a_reason_begins_with_a_capital_and_a_file_keeps_its_name() {
        assert_eq!(cap("no row in the file"), "No row in the file");
        assert_eq!(cap("skipped: it was cut"), "Skipped: it was cut");
        assert_eq!(cap("include/hal.h belongs to no item"), "include/hal.h belongs to no item");
        assert_eq!(cap("fw.c line 13: under a condition"), "fw.c line 13: under a condition");
        assert_eq!(cap("spi_init is not used"), "spi_init is not used");
        assert_eq!(cap(""), "");
    }

    #[test]
    fn a_shown_number_never_crosses_the_limit() {
        let s = show(1.0000001, 1.0);
        assert!(s.parse::<f64>().unwrap() > 1.0, "{s}");
        assert_eq!(show(0.5, 1.0), "0.5");
    }

    #[test]
    fn units_come_from_headings() {
        assert_eq!(head_unit("time (ms)", &["s", "ms"]), Some("ms".into()));
        assert_eq!(head_unit("start_us", &["s", "us"]), Some("us".into()));
        assert_eq!(head_unit("start_time", &["s", "us"]), None);
    }
}

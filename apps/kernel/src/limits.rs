//! Size and speed limits in one file that fail a build: `kernel-cli limits LIMITS.txt --elf ELF [--map MAP] [--before ELF] [--measurements FILE]`.
//!
//! One limit on each line. A size limit is a line of `size-budget.txt` (read by the same reader as `kernel-cli size`, so
//! `FLASH used <= 480 KiB`, `RAM free >= 8 KiB`, `.bss <= 20 KiB` and `grow FLASH <= 2 KiB` mean the same here). A speed limit
//! starts with the word `speed`, then a name, the sign and a number with its unit:
//!
//! ```text
//! # made-up limits
//! FLASH used <= 480 KiB
//! speed boot_time <= 1.2 s
//! speed loop_rate >= 900 Hz
//! ```
//!
//! Speeds are never measured here. They come from the file of `--measurements`, a CSV with the heading `name,value,unit`;
//! a name that stands on several rows is several runs of the same measurement, and the worst run is held against the limit
//! (the largest for `<=`, the smallest for `>=`). Units are times (s, ms, us, ns, ps) or frequencies (Hz, kHz, MHz, GHz) and
//! the limit and the measurement of a name must be the same kind. A unit is never guessed.
//!
//! Each line gives PASS or FAIL with the margin, or Not checked with the reason (no map for a size in %, no measurement of
//! that name, no measurements file). A limit that is written twice, an unknown word, a zero or negative number, a number
//! with a comma and a file whose last line has no line end are refused with the line.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::collections::BTreeMap;
use std::path::Path;

use crate::budget::{self, Side};
use crate::field::{self, Line, Out, answer, verdict};
use crate::size;

pub const USAGE: &str = "kernel-cli limits LIMITS.txt [--elf ELF] [--map MAP] [--before ELF] [--measurements FILE] [--json]\n\n  LIMITS         one limit on each line: a size limit as in size-budget.txt (FLASH used <= 480 KiB),\n                 or a speed limit (speed boot_time <= 1.2 s, speed loop_rate >= 900 Hz)\n  --elf          the build, needed when the file has a size limit\n  --map          the linker's map: it gives the size of each memory\n  --before       the build before, for lines that say grow\n  --measurements CSV name,value,unit: the speeds, one row for each run; the worst run is held against the limit\n\nIn a CMake project with presets every size line is Not checked when the ELF may not be the build that is wanted, as for kernel-cli size.\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Time,
    Freq,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Time => "time",
            Kind::Freq => "frequency",
        }
    }
    fn unit(self) -> &'static str {
        match self {
            Kind::Time => "ps",
            Kind::Freq => "mHz",
        }
    }
    fn show(self, v: i128) -> String {
        match self {
            Kind::Time => field::show_ps(v),
            Kind::Freq => field::show_mhz(v),
        }
    }
}

struct Speed {
    text: String,
    name: String,
    side: Side,
    kind: Kind,
    limit: i128,
}

/// A number and its unit as a time (picoseconds) or a frequency (millihertz).
fn quantity(whole: &str) -> Result<(Kind, i128), String> {
    let (n, u) = field::num_unit(whole);
    if n.is_empty() {
        return Err(format!("\"{whole}\" is not a number"));
    }
    if let Some(p) = field::time_places(&u) {
        return field::fixed(&n, p).map(|v| (Kind::Time, v)).map_err(|e| format!("\"{whole}\": {e}"));
    }
    if let Some(p) = field::freq_places(&u) {
        return field::fixed(&n, p).map(|v| (Kind::Freq, v)).map_err(|e| format!("\"{whole}\": {e}"));
    }
    if u.is_empty() {
        Err(format!("\"{whole}\" has no unit: write one ({}, {})", field::TIME_UNITS, field::FREQ_UNITS))
    } else {
        Err(format!("\"{whole}\": the unit {u} is not known ({}, {})", field::TIME_UNITS, field::FREQ_UNITS))
    }
}

fn parse_speed(t: &str) -> Result<Speed, String> {
    let rest = t.get(5..).unwrap_or("").trim();
    let signs = [("<=", Side::Most), ("\u{2264}", Side::Most), (">=", Side::Least), ("\u{2265}", Side::Least)];
    let Some((at, sign, side)) = signs.iter().filter_map(|(s, side)| rest.find(s).map(|i| (i, *s, *side))).min_by_key(|f| f.0) else {
        return Err("use <= or >=, such as speed boot_time <= 1.2 s".into());
    };
    let name = rest[..at].trim();
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')) {
        return Err("write one name after speed, of letters, digits, _ . and -, such as speed boot_time <= 1.2 s".into());
    }
    let (kind, limit) = quantity(rest[at + sign.len()..].trim())?;
    if limit <= 0 {
        return Err("the limit is not above zero".into());
    }
    Ok(Speed { text: t.to_string(), name: name.to_string(), side, kind, limit })
}

struct Run {
    line: usize,
    value: i128,
}

struct Measured {
    kind: Kind,
    runs: Vec<Run>,
}

fn read_measurements(path: &str) -> Result<BTreeMap<String, Measured>, String> {
    let name = field::name_of(path);
    let t = field::table(&field::read_text(path)?, &name)?;
    let heads: Vec<String> = t.head.iter().map(|h| h.to_lowercase()).collect();
    if heads != ["name", "value", "unit"] {
        return Err(format!("{name}: the heading must be name,value,unit, it is {}", t.head.join(",")));
    }
    let mut out: BTreeMap<String, Measured> = BTreeMap::new();
    for (n, row) in &t.rows {
        if row[0].is_empty() || row[1].is_empty() || row[2].is_empty() {
            return Err(format!("{name}: line {n}: a cell is empty"));
        }
        let (kind, value) = quantity(&format!("{}{}", row[1], row[2])).map_err(|e| format!("{name}: line {n}: {e}"))?;
        if value <= 0 {
            return Err(format!("{name}: line {n}: the value is not above zero"));
        }
        let m = out.entry(row[0].clone()).or_insert(Measured { kind, runs: vec![] });
        if m.kind != kind {
            return Err(format!("{name}: line {n}: {} is a {} here and a {} on an earlier line", row[0], kind.word(), m.kind.word()));
        }
        m.runs.push(Run { line: *n, value });
    }
    Ok(out)
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["elf", "map", "before", "measurements"], &["json"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let name = field::name_of(file);
    let text = field::read_text(file)?;
    if !text.ends_with('\n') {
        return Err(format!("{name}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    let (mut sizes, mut speeds) = (String::new(), vec![]);
    let (mut seen, mut bad): (BTreeMap<String, usize>, Vec<String>) = (BTreeMap::new(), vec![]);
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let n = i + 1;
        let t = raw.trim();
        if t.is_empty() || t.starts_with('#') {
            sizes.push('\n');
            continue;
        }
        let key = t.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        if let Some(first) = seen.insert(key, n) {
            bad.push(format!("line {n}, \"{t}\": the same limit as line {first}"));
        }
        if t.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("speed")) {
            sizes.push('\n');
            match parse_speed(t) {
                Ok(s) => speeds.push(s),
                Err(e) => bad.push(format!("line {n}, \"{t}\": {e}")),
            }
        } else {
            sizes.push_str(t);
            sizes.push('\n');
        }
    }
    let has_size = !sizes.trim().is_empty();
    let rules = if has_size {
        match budget::parse(&sizes) {
            Ok(r) => r,
            Err(e) => {
                bad.push(e);
                vec![]
            }
        }
    } else {
        vec![]
    };
    if !bad.is_empty() {
        return Err(format!("{name}:\n{}", bad.join("\n")));
    }
    if rules.is_empty() && speeds.is_empty() {
        return Err(format!("{name} has no limits. Write one on a line, such as FLASH used <= 480 KiB or speed boot_time <= 1.2 s"));
    }
    if rules.is_empty() {
        for w in ["elf", "map", "before"] {
            if o.one(w)?.is_some() {
                return Err(format!("--{w} is given and {name} has no size limit"));
            }
        }
    }
    if speeds.is_empty() && o.one("measurements")?.is_some() {
        return Err(format!("--measurements is given and {name} has no speed limit"));
    }
    let mut lines = vec![];
    let mut facts = vec![];
    let mut head = vec![];
    if !rules.is_empty() {
        let elf = o.one("elf")?.ok_or_else(|| format!("{name} has size limits, so the build is needed: give --elf ELF\n\n{USAGE}"))?;
        let map = o.one("map")?;
        let now = size::read_files(Path::new(elf), map.map(Path::new), None, "link with -Wl,-Map=<name>.map").map_err(|e| format!("{elf}: {e}"))?;
        if let Some(b) = o.one("before")? {
            budget::not_itself(Path::new(elf), Path::new(b))?;
        }
        let before = o.one("before")?.map(|b| size::read_files(Path::new(b), None, None, "").map_err(|e| format!("{b}: {e}"))).transpose()?;
        let mut rows = budget::check(&rules, &now, before.as_ref());
        // The same doubt as `kernel-cli size`: an old build, or one of a different preset, holds no limit.
        let fit = crate::cmake_build::fit_of(Path::new(elf), &crate::cmake_build::places(file));
        if let Some(why) = &fit.doubt {
            rows = budget::in_doubt(rows, why);
        }
        head.extend(fit.open);
        rows.sort_by_key(|r| r.rule.line);
        for r in rows {
            let mut v = r.verdict.clone();
            v.what = r.rule.text.clone();
            lines.push(Line::new(v, r.note.clone()));
        }
        facts.push(("build".to_string(), field::name_of(elf)));
        if let Some(m) = map {
            facts.push(("map".to_string(), field::name_of(m)));
        }
    }
    if !speeds.is_empty() {
        let measured = o.one("measurements")?.map(|m| read_measurements(m).map(|t| (m, t))).transpose()?;
        if let Some((m, table)) = &measured {
            let runs: usize = table.values().map(|x| x.runs.len()).sum();
            facts.push(("measurements".to_string(), format!("{} ({} runs of {} names)", field::name_of(m), runs, table.len())));
            let unused: Vec<&str> = table.keys().filter(|k| !speeds.iter().any(|s| &s.name == *k)).map(String::as_str).collect();
            if !unused.is_empty() {
                head.push(format!("Measured, and held against no limit: {}.", unused.join(", ")));
            }
        }
        for s in &speeds {
            let Some((_, table)) = &measured else {
                lines.push(Line::open(&s.text, "no --measurements file was given"));
                continue;
            };
            let Some(me) = table.get(&s.name) else {
                let names: Vec<&str> = table.keys().map(String::as_str).collect();
                lines.push(Line::open(&s.text, format!("there is no measurement named {} in the file (names are matched exactly). It has: {}", s.name, names.join(", "))));
                continue;
            };
            if me.kind != s.kind {
                return Err(format!("{name}: \"{}\" is a limit in {} and the measurements of {} are {}", s.text, s.kind.word(), s.name, me.kind.word()));
            }
            let mut w = &me.runs[0];
            for r in &me.runs {
                let worse = if s.side == Side::Most { r.value > w.value } else { r.value < w.value };
                if worse {
                    w = r;
                }
            }
            let ok = if s.side == Side::Most { w.value <= s.limit } else { w.value >= s.limit };
            let gap = (w.value - s.limit).abs();
            let note = if ok {
                if gap == 0 { "exactly at the limit".to_string() } else { format!("{} to spare", s.kind.show(gap)) }
            } else if s.side == Side::Most {
                format!("{} over the limit", s.kind.show(gap))
            } else {
                format!("{} under the limit", s.kind.show(gap))
            };
            let runs = me.runs.len();
            let found = format!("{} (the worst of {runs} run{}, line {})", s.kind.show(w.value), if runs == 1 { "" } else { "s" }, w.line);
            let (least, most) = if s.side == Side::Most { (None, Some(s.limit as f64)) } else { (Some(s.limit as f64), None) };
            lines.push(Line::new(verdict(&s.text, Some(w.value as f64), found, least, most, s.kind.unit(), answer(ok)), note));
        }
    }
    let out = Out {
        title: format!("Limits of {name}"),
        head,
        facts,
        lines,
        notes: vec!["sizes are read from the ELF and the map as kernel-cli size reads them; a speed is only what your measurements file says, the worst of the runs of its name (the largest for <=, the smallest for >=), and nothing is measured here".into()],
        differs: false,
    };
    Ok(field::finish(&out, o.flag("json")))
}

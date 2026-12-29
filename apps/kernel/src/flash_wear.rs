//! Flash wear of settings and logs: `kernel-cli flash-wear FILE`. How many years until the flash is worn out, with the layout
//! worked through, and whether the records fit.
//!
//! ```text
//! # Flash wear plan (made up)
//! layout ring
//! record size 48 B
//! record header 4 B
//! write size 8 B
//! sector header 16 B
//! writes per day 2000
//! sector size 4 KiB
//! sectors 8
//! erase endurance 100000
//! keep records 500
//! required life 10 years
//! end
//! ```
//!
//! The file must end with `end` (a file cut in two does not pass). One word on each line, no key twice. Sizes need a unit (B, KiB
//! and MiB are 1024-based; kB and MB 1000-based). Counts are plain numbers. Required: `layout`, `record size`, `writes per day`,
//! `sector size`, `sectors`, `erase endurance`, `required life` (years or days: `10 years`, `28800 days`). Optional, and printed
//! when taken as they are: `record header` (0 B), `write size` (1 B), `sector header` (0 B), and `keep records` (ring) or `records`
//! (in-place), without which "Records fit" is Not checked.
//!
//! Layouts:
//! - `ring`: records are appended one after another, and a sector is erased only when the ring comes round to it, so every sector
//!   wears the same. A record takes its size and header rounded up to a whole `write size`. A sector holds
//!   `(sector size - sector header) / that`, rounded down. One sector is kept erased ahead of the writer: moving into it erases the oldest
//!   sector. The ring holds at most `(sectors - 1)` sectors of records, but what it always holds, right after a move, is
//!   `(sectors - 2)` sectors of records. `Records fit` is judged against that, exactly at it passes, one more fails. Two sectors
//!   guarantee 0 records, so any `keep records` above 0 fails. At least 2 sectors are needed. Erases a day = writes a day / records in a sector; the flash
//!   lasts `sectors x endurance` erases. `writes per day` is all writes of the ring.
//! - `in-place`: a record has its place; to change it the sector is erased and written again, so each write is an erase of its sector.
//!   `writes per day` is the writes to the busiest sector (add up all records in it), and the sector lasts `endurance` writes: more
//!   sectors do not help the busiest one. `records` is how many records have a place.
//!
//! Write amplification is the bytes of sector erased for each byte of record written (sector size / (records in a sector x record
//! size) for a ring; sector size / record size in place). Years use 365.25 days. The sums are exact (whole numbers); the endurance is
//! the figure you give, taken as it is: a datasheet gives it for a temperature, and the flash may last less when hot.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::collections::BTreeMap;

use crate::field::{self, Line, Out, answer, short, verdict};

pub const USAGE: &str = "kernel-cli flash-wear FILE [--json]\n\nFILE holds, one on each line: layout ring|in-place, record size 48 B, writes per day 2000, sector size 4 KiB, sectors 8, erase endurance 100000, required life 10 years; optionally record header, write size, sector header, keep records (ring) or records (in-place); and a last line: end.\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

const KEYS: [&str; 12] = ["layout", "record size", "record header", "write size", "sector header", "writes per day", "sector size", "sectors", "erase endurance", "keep records", "records", "required life"];

/// The most that any number may be: far above any flash, and keeps the sums inside 128 bits.
const BIG: u128 = 1_000_000_000_000;

fn bytes(s: &str, what: &str) -> Result<u128, String> {
    let (n, u) = field::num_unit(s);
    let per: i128 = match u.as_str() {
        "B" => 1,
        "KiB" => 1024,
        "MiB" => 1024 * 1024,
        "kB" => 1000,
        "MB" => 1_000_000,
        _ => return Err(format!("{what}: \"{s}\" needs a unit: B, KiB, MiB, kB or MB")),
    };
    let v = field::fixed(&n, 0).map_err(|e| format!("{what}: {e}"))?;
    if v < 0 {
        return Err(format!("{what}: {s} is below zero"));
    }
    let b = (v as u128).saturating_mul(per as u128);
    if b > BIG { Err(format!("{what}: {s} is larger than this command reads")) } else { Ok(b) }
}

fn count(s: &str, what: &str) -> Result<u128, String> {
    let v = field::fixed(s, 0).map_err(|e| format!("{what}: {e}"))?;
    if v < 0 {
        return Err(format!("{what}: {s} is below zero"));
    }
    if v as u128 > BIG {
        return Err(format!("{what}: {s} is larger than this command reads"));
    }
    Ok(v as u128)
}

fn up(a: u128, to: u128) -> u128 {
    a.div_ceil(to) * to
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &[], &["json"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let name = field::name_of(file);
    let text = field::read_text(file)?;
    let mut vals: BTreeMap<&str, (usize, String)> = BTreeMap::new();
    let mut ended = false;
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if ended {
            return Err(format!("{name}: line {n}: something follows the line end"));
        }
        if line == "end" {
            ended = true;
            continue;
        }
        // The longest key that starts the line.
        let key = KEYS.iter().filter(|k| line.strip_prefix(**k).is_some_and(|r| r.starts_with(' '))).max_by_key(|k| k.len()).ok_or_else(|| format!("{name}: line {n}: \"{line}\" does not start with a known word ({})", KEYS.join(", ")))?;
        let value = line[key.len()..].trim().to_string();
        if value.is_empty() {
            return Err(format!("{name}: line {n}: {key} has no value"));
        }
        if let Some((first, _)) = vals.insert(key, (n, value)) {
            return Err(format!("{name}: line {n}: {key} is there twice (line {first})"));
        }
    }
    if !ended {
        return Err(format!("{name}: the last line is not `end`. The file may be cut off"));
    }
    let at = |_k: &str, n: usize, e: String| format!("{name}: line {n}: {e}");
    let get = |k: &str| vals.get(k).map(|(n, v)| (*n, v.clone()));
    for k in ["layout", "record size", "writes per day", "sector size", "sectors", "erase endurance", "required life"] {
        if get(k).is_none() {
            return Err(format!("{name}: {k} is not in the file. Nothing is assumed for it\n\n{USAGE}"));
        }
    }
    let num = |k: &str| -> Result<Option<u128>, String> { get(k).map(|(n, v)| count(&v, k).map_err(|e| at(k, n, e))).transpose() };
    let size = |k: &str| -> Result<Option<u128>, String> { get(k).map(|(n, v)| bytes(&v, k).map_err(|e| at(k, n, e))).transpose() };
    let layout_word = get("layout").ok_or("layout is missing")?.1;
    let layout = match layout_word.as_str() {
        "ring" => true,
        "in-place" => false,
        other => return Err(format!("{name}: layout \"{other}\" is not ring or in-place")),
    };
    let record = size("record size")?.unwrap_or(0);
    let header = size("record header")?;
    let wsize = size("write size")?;
    let sheader = size("sector header")?;
    let sector = size("sector size")?.unwrap_or(0);
    let sectors = num("sectors")?.unwrap_or(0);
    let endurance = num("erase endurance")?.unwrap_or(0);
    let (wn, wv) = get("writes per day").ok_or("writes per day is missing")?;
    let writes_milli = field::fixed(&wv, 3).map_err(|e| at("writes per day", wn, e))?;
    if writes_milli <= 0 || writes_milli as u128 > BIG * 1000 {
        return Err(at("writes per day", wn, format!("{wv} is not above zero, or is larger than this command reads")));
    }
    let writes_milli = writes_milli as u128;
    let keep = if layout { num("keep records")? } else { num("records")? };
    if layout && get("records").is_some() {
        return Err(format!("{name}: `records` is for in-place. A ring has `keep records`"));
    }
    if !layout && get("keep records").is_some() {
        return Err(format!("{name}: `keep records` is for a ring. In-place has `records`"));
    }
    for (k, v) in [("record size", record), ("sector size", sector), ("sectors", sectors), ("erase endurance", endurance)] {
        if v == 0 {
            let n = get(k).map_or(0, |g| g.0);
            return Err(at(k, n, format!("{k} is zero")));
        }
    }
    if wsize == Some(0) {
        return Err(at("write size", get("write size").map_or(0, |g| g.0), "write size is zero".into()));
    }
    let (ln, lv) = get("required life").ok_or("required life is missing")?;
    let (rn, ru) = field::num_unit(&lv);
    let rv = field::fixed(&rn, 6).map_err(|e| at("required life", ln, e))?;
    let (req_num, req_den): (u128, u128) = match ru.as_str() {
        "years" | "year" | "y" => (rv.max(0) as u128 * 36525, 100_000_000),
        "days" | "day" | "d" => (rv.max(0) as u128, 1_000_000),
        _ => return Err(at("required life", ln, format!("\"{lv}\" needs a unit: years or days"))),
    };
    if rv <= 0 {
        return Err(at("required life", ln, format!("{lv} is not above zero")));
    }
    let sheader_v = sheader.unwrap_or(0);
    let (header_v, wsize_v) = (header.unwrap_or(0), wsize.unwrap_or(1));
    if sheader_v >= sector {
        return Err(format!("{name}: the sector header is not smaller than the sector"));
    }

    let rec = up(record + header_v, wsize_v);
    let usable = sector - sheader_v;
    let mut taken = vec![];
    if header.is_none() {
        taken.push("record header 0 B (not in the file)".to_string());
    }
    if wsize.is_none() {
        taken.push("write size 1 B (not in the file)".to_string());
    }
    if sheader.is_none() {
        taken.push("sector header 0 B (not in the file)".to_string());
    }
    let mut lines = vec![];
    let fits = rec <= usable;
    lines.push(Line::new(
        verdict("Record fits a sector", Some(rec as f64), format!("{rec} B in {usable} B"), None, Some(usable as f64), "B", answer(fits)),
        if fits { format!("{} B to spare", usable - rec) } else { format!("{} B too big", rec - usable) },
    ));
    let mut facts = vec![("layout".to_string(), (if layout { "ring" } else { "in-place" }).to_string()), ("a record takes".to_string(), format!("{rec} B ({record} B + header {header_v} B, rounded up to {wsize_v} B)"))];
    if !fits {
        for w in ["Records fit", "Years to wear-out"] {
            lines.push(Line::open(w, "the record does not fit in a sector, so there is nothing to wear out"));
        }
    } else {
        let per = usable / rec;
        facts.push(("records in a sector".to_string(), per.to_string()));
        // Records fit.
        let (cap, need_sectors_ok) = if layout { (sectors.saturating_sub(2) * per, sectors >= 2) } else { (sectors * per, true) };
        if layout {
            lines.push(Line::new(verdict("Sectors of a ring", Some(sectors as f64), format!("{sectors}"), Some(2.), None, "", answer(need_sectors_ok)), if need_sectors_ok { String::new() } else { "a ring needs 2 sectors at the least: one to write in and one erased to move to".to_string() }));
        }
        facts.push(if layout { ("ring always holds".to_string(), format!("{cap} records, at most {}", sectors.saturating_sub(1) * per)) } else { ("places for records".to_string(), format!("{cap} records")) });
        match keep {
            None => lines.push(Line::open("Records fit", format!("{} is not in the file, so it is not known how many records must fit. The {} {cap}", if layout { "keep records" } else { "records" }, if layout { "ring always holds" } else { "flash has places for" }))),
            Some(k) => {
                let ok = k <= cap && need_sectors_ok;
                let note = if ok { format!("{} to spare", cap - k) } else { format!("{} too many", k.saturating_sub(cap)) };
                lines.push(Line::new(verdict("Records fit", Some(k as f64), format!("{k} records in {cap}"), None, Some(cap as f64), "records", answer(ok)), note));
            }
        }
        // Wear: days = a / b, as whole numbers.
        let sums = if layout {
            sectors.checked_mul(endurance).and_then(|x| x.checked_mul(per)).and_then(|x| x.checked_mul(1000)).map(|a| (a, writes_milli))
        } else {
            endurance.checked_mul(1000).map(|a| (a, writes_milli))
        };
        let (da, db) = sums.ok_or_else(|| format!("{name}: the numbers are too large for this command"))?;
        let ok = da.checked_mul(req_den).zip(req_num.checked_mul(db)).map(|(l, r)| l >= r).ok_or_else(|| format!("{name}: the numbers are too large for this command"))?;
        let (days, req_days) = (da as f64 / db as f64, req_num as f64 / req_den as f64);
        let (years, req_years) = (days / 365.25, req_days / 365.25);
        let amp = if layout { sector as f64 / (per as f64 * record as f64) } else { sector as f64 / record as f64 };
        let erases = if layout { writes_milli as f64 / 1000.0 / per as f64 } else { writes_milli as f64 / 1000.0 };
        facts.push(("erases a day".to_string(), format!("{}{}", short(erases), if layout { format!(" in all, {} for each sector", short(erases / sectors as f64)) } else { " in the busiest sector".to_string() })));
        facts.push(("write amplification".to_string(), format!("{} (bytes of sector erased for each byte of record written)", short(amp))));
        let note = if ok { format!("{} years to spare of {} years", short(years - req_years), short(req_years)) } else { format!("{} years short of {} years", short(req_years - years), short(req_years)) };
        lines.push(Line::new(verdict("Years to wear-out", Some(years), format!("{} years ({} days)", field::show(years, req_years), short(days)), Some(req_years), None, "years", answer(ok)), note));
    }
    let mut head = vec![format!("Layout worked from the file; the endurance of {endurance} erases is taken as it is.")];
    if !taken.is_empty() {
        head.push(format!("Taken as they are: {}.", taken.join(", ")));
    }
    let out = Out { title: format!("Flash wear of {name}"), head, facts, lines, notes: vec!["whole-number sums; a year is 365.25 days; a ring wears every sector the same; in place, the busiest sector is the one that counts".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

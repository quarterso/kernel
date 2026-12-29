//! The anti-rollback counter record of a product: `kernel-cli rollback RECORD.csv [--release 2.0.0 --counter 4 --security-fix yes [--add]]`.
//!
//! A device with an anti-rollback counter refuses an image whose counter is lower than the one it has seen. The record is the
//! kept history of it, one row for each release, in the order of the releases, in a CSV that lives in the repository:
//!
//! ```text
//! release,counter,security_fix
//! 1.0.0,1,no
//! 1.1.0,2,yes
//! 1.1.1,2,no
//! ```
//!
//! The rules, each row against the rows above it (all of them, not only the one before):
//! - the first release has nothing to be held against;
//! - a counter lower than the highest counter of an earlier release FAILS: a device that took that release refuses this one;
//! - a counter equal to the highest earlier counter is a reused counter: it FAILS when the release has a security fix (an old
//!   image with the same counter still boots on a device that has the fix, so the fix cannot be told from the old image),
//!   and passes when it has none;
//! - a counter above them all passes.
//! `--max-counter N` is the largest value the counter of the device can hold (from its manual): a row above it FAILS, and the counts
//! that are left are shown. Without it the width of the counter is not checked.
//!
//! `--release NAME --counter N --security-fix yes|no` holds a new release against the record and writes nothing. With `--add` it is
//! also written to the end of the file, but only when the whole record and the new row pass; a file that is not there is made (the first
//! release). Release names are unique, a counter is a whole number from 0 up to 2^63, and the record is refused when its last line has
//! no line end (it may be cut off). The record is what was written down: no device is read here, so the counter of a
//! board stays unchecked.
//!
//! Exit 0 all pass, 3 one failed, 2 bad input.

use std::io::Write;

use quarter_report::Answer;

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli rollback RECORD.csv [--release NAME --counter N | --image APP.bin] [--security-fix yes|no [--add]] [--max-counter N] [--json]\n\n  --image         an ESP-IDF application image: the release and the counter are read from it\n  RECORD          CSV release,counter,security_fix, one row for each release in the order of the releases\n  --release       a new release to hold against the record (needs --counter and --security-fix)\n  --add           write the new release to the record when everything passes (a missing record is made)\n  --max-counter   the largest value the counter of the device holds, from its manual\n\nExit 0 all pass, 3 one failed, 2 bad input.";

struct Row {
    line: usize,
    release: String,
    counter: u64,
    fix: bool,
}

fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
}

fn number(what: &str, s: &str) -> Result<u64, String> {
    let v = field::fixed(s, 0).map_err(|e| format!("{what}: {e}"))?;
    if !(0..=(1i128 << 63)).contains(&v) {
        return Err(format!("{what}: {s} is not a whole number from 0 to 2^63"));
    }
    Ok(v as u64)
}

fn yes_no(what: &str, s: &str) -> Result<bool, String> {
    match s.to_lowercase().as_str() {
        "yes" => Ok(true),
        "no" => Ok(false),
        _ => Err(format!("{what}: \"{s}\" must be yes or no")),
    }
}

fn read_rows(text: &str, name: &str) -> Result<Vec<Row>, String> {
    let t = field::table(text, name)?;
    let heads: Vec<String> = t.head.iter().map(|h| h.to_lowercase()).collect();
    if heads != ["release", "counter", "security_fix"] {
        return Err(format!("{name}: the heading must be release,counter,security_fix, it is {}", t.head.join(",")));
    }
    let mut rows: Vec<Row> = vec![];
    for (n, c) in &t.rows {
        if !name_ok(&c[0]) {
            return Err(format!("{name}: line {n}: \"{}\" is not a release name (letters, digits and . _ - + only, up to 64)", c[0]));
        }
        if let Some(p) = rows.iter().find(|r| r.release == c[0]) {
            return Err(format!("{name}: line {n}: the release {} is already in line {}", c[0], p.line));
        }
        let counter = number(&format!("{name}: line {n}: counter"), &c[1])?;
        let fix = yes_no(&format!("{name}: line {n}: security_fix"), &c[2])?;
        rows.push(Row { line: *n, release: c[0].clone(), counter, fix });
    }
    Ok(rows)
}

/// The version and the secure_version that an ESP-IDF application image carries in its descriptor (esp_app_desc_t),
/// which follows the 24 byte image header and the 8 byte header of the first segment.
fn esp_descriptor(path: &str) -> Result<(String, u32), String> {
    let b = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let word = |at: usize| b.get(at..at + 4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
    if b.first() != Some(&0xE9) || word(32) != Some(0xABCD_5432) || b.len() < 80 {
        return Err(format!("{path} is not an ESP-IDF application image: there is no app descriptor at offset 32"));
    }
    let text: Vec<u8> = b[48..80].iter().copied().take_while(|c| *c != 0).collect();
    let version = String::from_utf8(text).map_err(|_| format!("{path}: the version in the image is not text"))?;
    Ok((version, word(36).unwrap_or(0)))
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["release", "counter", "security-fix", "max-counter", "image"], &["json", "add"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let name = field::name_of(file);
    let (mut rel, mut ctr, fix) = (o.one("release")?.map(str::to_string), o.one("counter")?.map(str::to_string), o.one("security-fix")?);
    if let Some(image) = o.one("image")? {
        if rel.is_some() || ctr.is_some() {
            return Err("--image gives the release and the counter: leave --release and --counter out".into());
        }
        let (v, c) = esp_descriptor(image)?;
        (rel, ctr) = (Some(v), Some(c.to_string()));
    }
    let (rel, ctr) = (rel.as_deref(), ctr.as_deref());
    if rel.is_none() && (ctr.is_some() || fix.is_some() || o.flag("add")) {
        return Err("--counter, --security-fix and --add go with --release NAME".into());
    }
    let max = o.one("max-counter")?.map(|v| number("--max-counter", v)).transpose()?;
    let exists = std::path::Path::new(file).exists();
    let mut rows = if exists {
        read_rows(&field::read_text(file)?, &name)?
    } else if o.flag("add") {
        vec![]
    } else {
        return Err(format!("{file} cannot be read: it is not there. A record is made by --add with the first release"));
    };
    let history = rows.len();
    let mut add_text = None;
    if let Some(r) = rel {
        if !name_ok(r) {
            return Err(format!("--release \"{r}\" is not a release name (letters, digits and . _ - + only, up to 64)"));
        }
        if let Some(p) = rows.iter().find(|p| p.release == r) {
            return Err(format!("--release {r} is already in the record, in line {}", p.line));
        }
        let c = number("--counter", ctr.ok_or_else(|| "--counter is needed with --release".to_string())?)?;
        let f = yes_no("--security-fix", fix.ok_or_else(|| "--security-fix is needed with --release (yes or no)".to_string())?)?;
        add_text = Some(format!("{r},{c},{}\n", if f { "yes" } else { "no" }));
        rows.push(Row { line: 0, release: r.to_string(), counter: c, fix: f });
    }

    let mut lines = vec![];
    let mut top: Option<(u64, usize)> = None;
    for (i, r) in rows.iter().enumerate() {
        let new = r.line == 0;
        let what = format!("{}{} (counter {}, security fix {})", if new { "New release " } else { "Release " }, r.release, r.counter, if r.fix { "yes" } else { "no" });
        let place = if new { String::new() } else { format!("line {}: ", r.line) };
        let (ok, found, note) = match top {
            None => (true, format!("{place}the first release"), String::new()),
            Some((m, at)) => {
                let holder = &rows[at].release;
                if r.counter < m {
                    (false, format!("{place}counter {} is lower than {m} of {holder}", r.counter), format!("a device that took {holder} refuses this release"))
                } else if r.counter == m {
                    if r.fix {
                        (false, format!("{place}counter {m} is the one of {holder}"), "this release has a security fix and reuses a counter: the older image still boots on a device that has the fix".to_string())
                    } else {
                        (true, format!("{place}counter {m} is the one of {holder}"), "a reused counter is fine without a security fix".to_string())
                    }
                } else {
                    (true, format!("{place}counter {} is above {m} of {holder}", r.counter), String::new())
                }
            }
        };
        lines.push(Line::new(verdict(&what, Some(r.counter as f64), found, None, None, "", answer(ok)), note));
        if let Some(m) = max {
            if r.counter > m {
                lines.push(Line::new(verdict(&format!("{what} fits the counter of the device"), Some(r.counter as f64), format!("{place}counter {} is above {m}", r.counter), None, Some(m as f64), "", answer(false)), "the counter of the device cannot hold this value"));
            }
        }
        if top.is_none_or(|(m, _)| r.counter > m) {
            top = Some((r.counter, i));
        }
    }
    let mut facts = vec![("releases".to_string(), format!("{history} in the record{}", if rel.is_some() { ", and 1 new" } else { "" }))];
    if let Some((m, at)) = top {
        facts.push(("highest counter".to_string(), format!("{m}, release {}", rows[at].release)));
        if let Some(mx) = max {
            facts.push(("counts left".to_string(), format!("{}", mx.saturating_sub(m))));
        }
    }
    let mut out = Out {
        title: format!("Anti-rollback record {name}"),
        head: vec!["The record is what was written down: no device was read.".to_string()],
        facts,
        lines,
        notes: vec!["each release against the highest counter of all releases above it: lower fails, reused with a security fix fails, reused without one and higher pass".into()],
        differs: false,
    };
    let any_fail = out.lines.iter().any(|l| l.v.answer == Answer::Crossed);
    if o.flag("add") {
        let text = add_text.unwrap_or_default();
        if any_fail {
            out.facts.push(("added".to_string(), "no: something failed, so nothing was written".to_string()));
        } else {
            if exists {
                let mut f = std::fs::OpenOptions::new().append(true).open(file).map_err(|e| format!("{file} cannot be written: {e}"))?;
                f.write_all(text.as_bytes()).map_err(|e| format!("{file} cannot be written: {e}"))?;
            } else {
                let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(file).map_err(|e| format!("{file} cannot be made: {e}"))?;
                f.write_all(format!("release,counter,security_fix\n{text}").as_bytes()).map_err(|e| format!("{file} cannot be written: {e}"))?;
            }
            out.facts.push(("added".to_string(), format!("yes, {}", text.trim_end())));
        }
    }
    Ok(field::finish(&out, o.flag("json")))
}

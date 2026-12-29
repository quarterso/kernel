//! Coverage of the tests from an lcov file: `kernel-cli coverage LCOV.info [--limits FILE] [--json]`.
//!
//! The file is the `.info` of `lcov`, `geninfo` or `llvm-cov export -format=lcov`: records of `SF:` (the source file), `FN:line,name`,
//! `FNDA:hits,name`, `DA:line,hits`, `BRDA:line,block,branch,taken` (`-` when the branch was never reached), the totals `FNF`, `FNH`,
//! `LF`, `LH`, `BRF`, `BRH`, `TN:`, and `end_of_record` that closes each record.
//!
//! - A file that is cut (a record without its `end_of_record`) is refused. So is a record whose totals (`LF`, `LH`, `FNF`, `FNH`,
//!   `BRF`, `BRH`) are not what its lines add up to, a number that is not a whole number, a line number of 0, a function hit that has
//!   no `FN`, and a key that is not part of the format (the `FNL` and `FNA` lines of lcov 2 are not read).
//! - Records of one file (several test runs added together) are merged by adding the hits of each line, function and branch.
//!   Lines, functions and branches are counted after the merge. A branch taken `-` is a branch that was not taken.
//! - Lines, functions and branches are counted for each file and for all of them. Percents are written cut down, never rounded up:
//!   79.999 % is 79.99 %, so it cannot look like 80.
//!
//! Limits, `--limits FILE`, one on each line (`*` is all files together):
//!
//! ```text
//! * lines >= 80 %
//! * branches >= 60 %
//! src/uart.c functions >= 90 %
//! ```
//!
//! The limit is held in whole numbers (a limit is read to three decimals: `71.428 %`), exactly at the limit passes. A file that the
//! limits name and the data does not have is Not checked, and so is a file or a total with nothing of that kind (a file with no
//! branches, or an lcov file made without branch data): there is no percent of nothing. A file is named by its path as the lcov
//! file writes it, or by the end of it from a folder name (`uart.c` or `src/uart.c`); a name that fits two files is refused.
//!
//! Exit 0 all pass (and 0 when there are no limits), 3 one failed, 5 one not checked, 2 bad input.

use std::collections::BTreeMap;

use crate::field::{self, Line, Out, answer, short, verdict};

pub const USAGE: &str = "kernel-cli coverage LCOV.info [--limits FILE] [--json]\n\n  LCOV.info   an lcov tracefile (lcov, geninfo, llvm-cov export -format=lcov)\n  --limits    lines such as: * lines >= 80 %   or   src/uart.c branches >= 60 %   (metrics: lines, branches, functions)\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

#[derive(Default, Clone)]
struct Cov {
    lines: BTreeMap<u64, u64>,
    funcs: BTreeMap<String, u64>,
    branches: BTreeMap<(u64, String, String), u64>,
}

/// Found and hit.
type Pair = (u128, u128);

impl Cov {
    fn lines(&self) -> Pair {
        (self.lines.len() as u128, self.lines.values().filter(|h| **h > 0).count() as u128)
    }
    fn funcs(&self) -> Pair {
        (self.funcs.len() as u128, self.funcs.values().filter(|h| **h > 0).count() as u128)
    }
    fn branches(&self) -> Pair {
        (self.branches.len() as u128, self.branches.values().filter(|h| **h > 0).count() as u128)
    }
}

fn num(s: &str, n: usize, what: &str) -> Result<u64, String> {
    s.trim().parse::<u64>().map_err(|_| format!("line {n}: {what} \"{s}\" is not a whole number"))
}

fn add<K: Ord>(map: &mut BTreeMap<K, u64>, key: K, hits: u64, n: usize) -> Result<(), String> {
    let e = map.entry(key).or_insert(0);
    *e = e.checked_add(hits).ok_or_else(|| format!("line {n}: the hits add up to more than a 64-bit number"))?;
    Ok(())
}

fn parse(text: &str, name: &str) -> Result<BTreeMap<String, Cov>, String> {
    let mut files: BTreeMap<String, Cov> = BTreeMap::new();
    // The open record: its file, what it holds by itself, and the totals it states.
    let mut open: Option<(String, Cov, BTreeMap<&'static str, (usize, u64)>, usize)> = None;
    let mut records = 0;
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let err = |m: String| format!("{name}: {m}");
        let (key, val) = line.split_once(':').map_or((line, ""), |(k, v)| (k, v));
        match (key, open.as_mut()) {
            ("TN", _) => {}
            ("SF", None) => {
                if val.trim().is_empty() {
                    return Err(err(format!("line {n}: SF has no file name")));
                }
                open = Some((val.trim().to_string(), Cov::default(), BTreeMap::new(), n));
            }
            ("SF", Some(o)) => return Err(err(format!("line {n}: a new SF, but the record of {} (line {}) has no end_of_record", o.0, o.3))),
            ("end_of_record", None) => return Err(err(format!("line {n}: end_of_record with no SF before it"))),
            (_, None) => return Err(err(format!("line {n}: \"{line}\" is outside a record (no SF before it)"))),
            ("end_of_record", Some(_)) => {
                let (file, cov, totals, _) = open.take().unwrap_or_default();
                for (k, (at, stated)) in &totals {
                    let (found, hit) = match *k {
                        "LF" | "LH" => cov.lines(),
                        "FNF" | "FNH" => cov.funcs(),
                        _ => cov.branches(),
                    };
                    let real = if k.ends_with('F') { found } else { hit };
                    if real != u128::from(*stated) {
                        return Err(err(format!("line {at}: {k} says {stated}, but the record of {file} adds up to {real}. The file is cut or was changed")));
                    }
                }
                let m = files.entry(file).or_default();
                for (l, h) in cov.lines {
                    add(&mut m.lines, l, h, n).map_err(&err)?;
                }
                for (f, h) in cov.funcs {
                    add(&mut m.funcs, f, h, n).map_err(&err)?;
                }
                for (b, h) in cov.branches {
                    add(&mut m.branches, b, h, n).map_err(&err)?;
                }
                records += 1;
            }
            (k, Some((file, cov, totals, _))) => match k {
                "FN" => {
                    let parts: Vec<&str> = val.splitn(3, ',').collect();
                    let (ln, fname) = match parts.as_slice() {
                        [l, e, f] if e.trim().parse::<u64>().is_ok() => (*l, *f),
                        [l, rest @ ..] if !rest.is_empty() => (*l, &val[l.len() + 1..]),
                        _ => return Err(err(format!("line {n}: FN needs a line and a name"))),
                    };
                    num(ln, n, "the line of FN").map_err(&err)?;
                    if fname.trim().is_empty() {
                        return Err(err(format!("line {n}: FN has no name")));
                    }
                    cov.funcs.entry(fname.trim().to_string()).or_insert(0);
                }
                "FNDA" => {
                    let (h, f) = val.split_once(',').ok_or_else(|| err(format!("line {n}: FNDA needs hits and a name")))?;
                    let hits = num(h, n, "the hits of FNDA").map_err(&err)?;
                    let f = f.trim();
                    if !cov.funcs.contains_key(f) {
                        return Err(err(format!("line {n}: FNDA names the function {f}, which has no FN line in the record of {file}")));
                    }
                    add(&mut cov.funcs, f.to_string(), hits, n).map_err(&err)?;
                }
                "DA" => {
                    let parts: Vec<&str> = val.split(',').collect();
                    if !(2..=3).contains(&parts.len()) {
                        return Err(err(format!("line {n}: DA needs a line and hits")));
                    }
                    let l = num(parts[0], n, "the line of DA").map_err(&err)?;
                    if l == 0 {
                        return Err(err(format!("line {n}: DA has a line number of 0")));
                    }
                    let hits = num(parts[1], n, "the hits of DA").map_err(&err)?;
                    add(&mut cov.lines, l, hits, n).map_err(&err)?;
                }
                "BRDA" => {
                    let p: Vec<&str> = val.split(',').collect();
                    if p.len() != 4 {
                        return Err(err(format!("line {n}: BRDA needs line, block, branch and taken")));
                    }
                    let l = num(p[0], n, "the line of BRDA").map_err(&err)?;
                    if l == 0 {
                        return Err(err(format!("line {n}: BRDA has a line number of 0")));
                    }
                    let taken = if p[3].trim() == "-" { 0 } else { num(p[3], n, "taken of BRDA").map_err(&err)? };
                    add(&mut cov.branches, (l, p[1].trim().to_string(), p[2].trim().to_string()), taken, n).map_err(&err)?;
                }
                "LF" | "LH" | "FNF" | "FNH" | "BRF" | "BRH" => {
                    let kk: &'static str = ["LF", "LH", "FNF", "FNH", "BRF", "BRH"].into_iter().find(|x| *x == k).unwrap_or("LF");
                    let v = num(val, n, k).map_err(&err)?;
                    if totals.insert(kk, (n, v)).is_some() {
                        return Err(err(format!("line {n}: {k} is there twice in the record")));
                    }
                }
                other => return Err(err(format!("line {n}: \"{other}\" is not a key that this reads (SF, FN, FNDA, DA, BRDA, LF, LH, FNF, FNH, BRF, BRH, TN, end_of_record)"))),
            },
        }
    }
    if let Some(o) = open {
        return Err(format!("{name}: the record of {} (line {}) has no end_of_record. The file is cut off", o.0, o.3));
    }
    if records == 0 {
        return Err(format!("{name}: no record in it"));
    }
    Ok(files)
}

/// "71.42" from found and hit, cut down.
fn pct_text((found, hit): Pair) -> String {
    if found == 0 {
        return "none".to_string();
    }
    let p = hit * 10000 / found;
    format!("{}.{:02} %", p / 100, p % 100)
}

fn row(name: &str, c: &Cov) -> (String, String) {
    let part = |label: &str, p: Pair| if p.0 == 0 { format!("{label} none") } else { format!("{label} {}/{} ({})", p.1, p.0, pct_text(p)) };
    (name.to_string(), format!("{}, {}, {}", part("lines", c.lines()), part("functions", c.funcs()), part("branches", c.branches())))
}

struct Limit {
    file: String,
    metric: &'static str,
    milli: u128,
    line: usize,
}

fn limits(text: &str, name: &str) -> Result<Vec<Limit>, String> {
    let mut out: Vec<Limit> = vec![];
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let how = || format!("{name}: line {n}: write a limit as FILE lines >= 80 % (FILE is a path or *; lines, branches or functions)");
        let (left, right) = line.split_once(">=").ok_or_else(how)?;
        let right = right.trim();
        let number = right.strip_suffix('%').ok_or_else(|| format!("{name}: line {n}: the limit \"{right}\" needs a % sign"))?.trim();
        let milli = field::fixed(number, 3).map_err(|e| format!("{name}: line {n}: {e}"))?;
        if !(0..=100_000).contains(&milli) {
            return Err(format!("{name}: line {n}: a percent is between 0 and 100"));
        }
        let mut words: Vec<&str> = left.split_whitespace().collect();
        let metric = match words.pop() {
            Some("lines") => "lines",
            Some("branches") => "branches",
            Some("functions") => "functions",
            _ => return Err(how()),
        };
        if words.is_empty() {
            return Err(how());
        }
        let file = words.join(" ");
        if out.iter().any(|l| l.file == file && l.metric == metric) {
            return Err(format!("{name}: line {n}: {file} {metric} has a limit already (line {})", out.iter().find(|l| l.file == file && l.metric == metric).map_or(0, |l| l.line)));
        }
        out.push(Limit { file, metric, milli: milli as u128, line: n });
    }
    if out.is_empty() {
        return Err(format!("{name}: no limit in it"));
    }
    Ok(out)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["limits"], &["json"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let name = field::name_of(file);
    let files = parse(&field::read_text(file)?, &name)?;
    // The total counts every line, function and branch of every file, each file once.
    let (mut tl, mut tf, mut tb): (Pair, Pair, Pair) = ((0, 0), (0, 0), (0, 0));
    for c in files.values() {
        for (t, p) in [(&mut tl, c.lines()), (&mut tf, c.funcs()), (&mut tb, c.branches())] {
            t.0 += p.0;
            t.1 += p.1;
        }
    }
    let mut facts = vec![];
    let part = |label: &str, p: Pair| if p.0 == 0 { format!("{label} none") } else { format!("{label} {}/{} ({})", p.1, p.0, pct_text(p)) };
    facts.push(("all files".to_string(), format!("{}, {}, {}", part("lines", tl), part("functions", tf), part("branches", tb))));
    for (f, c) in &files {
        facts.push(row(f, c));
    }
    let mut lines = vec![];
    if let Some(path) = o.one("limits")? {
        let lname = field::name_of(path);
        for l in limits(&field::read_text(path)?, &lname)? {
            let what = format!("{} {} >= {} % (limit line {})", l.file, l.metric, short(l.milli as f64 / 1000.0), l.line);
            let pair = if l.file == "*" {
                Some(match l.metric { "lines" => tl, "functions" => tf, _ => tb })
            } else {
                let exact: Vec<&String> = files.keys().filter(|k| **k == l.file).collect();
                let hits: Vec<&String> = if exact.is_empty() { files.keys().filter(|k| k.ends_with(&format!("/{}", l.file)) || k.ends_with(&format!("\\{}", l.file))).collect() } else { exact };
                match hits.as_slice() {
                    [] => None,
                    [one] => {
                        let c = &files[*one];
                        Some(match l.metric { "lines" => c.lines(), "functions" => c.funcs(), _ => c.branches() })
                    }
                    many => return Err(format!("{lname}: line {}: {} fits more than one file ({}). Write more of the path", l.line, l.file, many.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))),
                }
            };
            match pair {
                None => lines.push(Line::open(&what, format!("the coverage data has no file {}", l.file))),
                Some((0, _)) => lines.push(Line::open(&what, if l.metric == "branches" { format!("the data has no branches of {}: was branch coverage turned on?", if l.file == "*" { "any file" } else { &l.file }) } else { format!("the data has no {} of {}", l.metric, if l.file == "*" { "any file" } else { &l.file }) })),
                Some((found, hit)) => {
                    let ok = hit * 100_000 >= l.milli * found;
                    let pct = hit as f64 * 100.0 / found as f64;
                    let limit = l.milli as f64 / 1000.0;
                    let gap = (pct - limit).abs();
                    let note = if ok { format!("{} points to spare of {} %", if hit * 100_000 == l.milli * found { "0".to_string() } else { short(gap) }, short(limit)) } else { format!("{} points under {} %", short(gap), short(limit)) };
                    lines.push(Line::new(verdict(&what, Some(pct), format!("{hit} of {found}, {}", pct_text((found, hit))), Some(limit), None, "%", answer(ok)), note));
                }
            }
        }
    }
    let out = Out { title: format!("Coverage of {name}"), head: vec![format!("{} source file{} read; records of one file are merged by adding hits.", files.len(), if files.len() == 1 { "" } else { "s" })], facts, lines, notes: vec!["counted after merging; a branch that was not reached is not taken; percents are cut down, never rounded up".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

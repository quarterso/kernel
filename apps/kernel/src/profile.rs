//! Time and profile: `kernel-cli bench` runs a program several times and holds the times against a saved run;
//! `kernel-cli hot` turns sampled program counters and the ELF into the functions the time goes into.

use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::elf_names::Names;
use crate::field;

pub const BENCH_USAGE: &str = "kernel-cli bench [--runs 10] [--save FILE] [--baseline FILE] [--max-slower 10%] [--time-limit 600] [--repo FOLDER] -- PROGRAM [ARGUMENTS]\n\nOnly in a folder trusted in the window. One run first is not counted.\nExit 0 pass, 3 slower than allowed or a run failed, 5 not checked (too few runs, or the times overlap), 2 bad input.";
pub const HOT_USAGE: &str = "kernel-cli hot SAMPLES --elf ELF [--itm] [--top 10]\n\n  SAMPLES  one program counter in hex on each line (0x08000123), or with --itm a saved SWO capture with PC samples\n\nExit 0 named, 5 not checked (no samples, lost data, or over 5 % outside every function), 2 bad input.";

pub fn bench_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(bench(args))
}
pub fn hot_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(hot(args))
}

fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let n = s.len();
    if n % 2 == 1 { s[n / 2] } else { (s[n / 2 - 1] + s[n / 2]) / 2.0 }
}
fn low(v: &[f64]) -> f64 {
    v.iter().copied().fold(f64::INFINITY, f64::min)
}
fn high(v: &[f64]) -> f64 {
    v.iter().copied().fold(0.0, f64::max)
}

/// The verdict of new times against old ones, with `allowed` as a percentage.
fn judge(old: &[f64], new: &[f64], allowed: f64) -> (i32, String) {
    let change = (median(new) / median(old) - 1.0) * 100.0;
    let head = format!("median {:.4} s against {:.4} s: {change:+.1} %, allowed +{allowed} %", median(new), median(old));
    if old.len() < 5 || new.len() < 5 {
        (5, format!("Not checked: {head}. At least 5 runs on each side are needed."))
    } else if change <= allowed {
        (0, format!("PASS: {head}"))
    } else if low(new) > high(old) {
        (3, format!("FAIL: {head}"))
    } else {
        (5, format!("Not checked: {head}, but the two sets of times overlap. Run more, on a quiet computer."))
    }
}

fn once(argv: &[String], cwd: &str, limit: Duration) -> Result<(f64, Option<i32>), String> {
    let start = Instant::now();
    let mut child = Command::new(&argv[0]).args(&argv[1..]).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("{}: {e}", argv[0]))?;
    loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok((start.elapsed().as_secs_f64(), s.code()));
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("a run took more than {} s and was stopped", limit.as_secs()));
        }
        std::thread::sleep(Duration::from_micros(200));
    }
}

fn bench(args: &[String]) -> Result<(String, i32), String> {
    let cut = args.iter().position(|a| a == "--").ok_or_else(|| format!("the program comes after --\n\n{BENCH_USAGE}"))?;
    let o = field::opts(&args[..cut], &["runs", "save", "baseline", "max-slower", "time-limit", "repo"], &[], BENCH_USAGE)?;
    let argv = &args[cut + 1..];
    if argv.is_empty() || !o.pos.is_empty() {
        return Err(BENCH_USAGE.into());
    }
    let number = |name: &str, or: u64| -> Result<u64, String> { o.one(name)?.map_or(Ok(or), |v| v.parse().map_err(|_| format!("--{name} {v} is not a whole number"))) };
    let runs = number("runs", 10)?;
    if !(1..=10_000).contains(&runs) {
        return Err("--runs is 1 to 10000".into());
    }
    let limit = Duration::from_secs(number("time-limit", 600)?);
    let allowed = match o.one("max-slower")? {
        None => 10.0,
        Some(v) => v.strip_suffix('%').and_then(|n| n.trim().parse::<f64>().ok()).filter(|n| n.is_finite() && *n >= 0.0).ok_or("--max-slower is written as 10%")?,
    };
    let repo = o.one("repo")?.unwrap_or(".");
    let root = crate::place::real(repo).map_err(|e| format!("{repo}: {e}"))?;
    let old = o
        .one("baseline")?
        .map(|p| -> Result<Vec<f64>, String> {
            let v: serde_json::Value = serde_json::from_str(&field::read_text(p)?).map_err(|e| format!("{p}: {e}"))?;
            if v["command"] != json!(argv) {
                return Err(format!("{p} holds the times of another command"));
            }
            let times: Vec<f64> = v["seconds"].as_array().ok_or_else(|| format!("{p} holds no times"))?.iter().map(|x| x.as_f64().filter(|x| *x > 0.0).ok_or_else(|| format!("{p} holds a time that is not one"))).collect::<Result<_, _>>()?;
            if times.is_empty() {
                return Err(format!("{p} holds no times"));
            }
            Ok(times)
        })
        .transpose()?;
    let save = o.one("save")?;
    if let Some(p) = save {
        if std::path::Path::new(p).symlink_metadata().is_ok() {
            return Err(format!("{p} is there already: it is not overwritten"));
        }
    }
    crate::run_task::trusted(&root)?;
    let cwd = root.display().to_string();
    let mut times = vec![];
    for i in 0..=runs {
        let (secs, code) = once(argv, &cwd, limit)?;
        if code != Some(0) {
            return Ok((format!("FAIL: run {i} ended with {}: no times are given for a program that fails\n", code.map_or("a signal".into(), |c| format!("exit {c}"))), 3));
        }
        if i > 0 {
            times.push(secs);
        }
    }
    let mut t = format!("{}: {runs} runs\n  fastest {:.4} s, median {:.4} s, slowest {:.4} s\n", argv.join(" "), low(&times), median(&times), high(&times));
    let mut code = 0;
    if let Some(old) = old {
        let (c, line) = judge(&old, &times, allowed);
        code = c;
        t += &format!("{line}\n");
    }
    if let Some(p) = save {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(p).map_err(|e| format!("{p}: {e}"))?;
        writeln!(f, "{}", json!({"command": argv, "seconds": times})).map_err(|e| format!("{p}: {e}"))?;
        t += &format!("Saved to {p}\n");
    }
    Ok((t, code))
}

fn hot(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["elf", "top"], &["itm"], HOT_USAGE)?;
    let path = &o.files(1, HOT_USAGE)?[0];
    let names = Names::read(o.need("elf", HOT_USAGE)?)?;
    let top: usize = o.one("top")?.map_or(Ok(10), |v| v.parse().map_err(|_| "--top is a whole number".to_string()))?;
    let mut samples: BTreeMap<Option<u64>, u64> = BTreeMap::new();
    let mut lost = vec![];
    if o.flag("itm") {
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let (pcs, gone) = crate::swo::pc_samples(&bytes);
        samples.extend(pcs.into_iter().map(|(k, v)| (k.map(u64::from), v)));
        lost = gone;
    } else {
        let text = field::read_text(path)?;
        if !text.ends_with('\n') {
            lost.push("the last line has no end: the file may be cut".into());
        }
        for (i, l) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty() && !l.starts_with('#')) {
            let w = l.trim();
            let hex = w.strip_prefix("0x").unwrap_or(w);
            let a = u64::from_str_radix(hex, 16).map_err(|_| format!("line {}: \"{w}\" is not an address in hex", i + 1))?;
            *samples.entry(Some(a)).or_default() += 1;
        }
    }
    let total: u64 = samples.values().sum();
    if total == 0 {
        return Ok(("Not checked: there is no sample in the file.\n".into(), 5));
    }
    let mut by: BTreeMap<String, u64> = BTreeMap::new();
    let (mut asleep, mut outside) = (0u64, 0u64);
    for (pc, n) in &samples {
        match pc {
            None => asleep += n,
            Some(a) => match names.find(*a) {
                Some((f, _)) => *by.entry(f.to_string()).or_default() += n,
                None => outside += n,
            },
        }
    }
    let share = |n: u64| n as f64 * 100.0 / total as f64;
    let mut rows: Vec<(String, u64)> = by.into_iter().collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut t = format!("{total} samples. Where the time goes (share of all samples):\n");
    for (f, n) in rows.iter().take(top) {
        t += &format!("  {:5.1} %  {n:>7}  {f}\n", share(*n));
    }
    if rows.len() > top {
        t += &format!("  and {} more functions\n", rows.len() - top);
    }
    if asleep > 0 {
        t += &format!("  {:5.1} %  {asleep:>7}  (core asleep)\n", share(asleep));
    }
    if outside > 0 {
        t += &format!("  {:5.1} %  {outside:>7}  (in no function of this ELF)\n", share(outside));
    }
    for l in &lost {
        t += &format!("Not checked: {l}\n");
    }
    let bad = share(outside) > 5.0;
    if bad {
        t += "Not checked: over 5 % of the samples are in no function: is this the ELF that ran?\n";
    }
    t += "This ELF is taken on your word: samples carry no build id.\n";
    Ok((t, if bad || !lost.is_empty() { 5 } else { 0 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slower_is_judged_only_when_the_times_stand_apart() {
        let old = [1.0, 1.1, 1.0, 1.05, 1.0];
        assert_eq!(judge(&old, &[1.05, 1.0, 1.1, 1.0, 1.05], 10.0).0, 0);
        assert_eq!(judge(&old, &[1.3, 1.31, 1.32, 1.3, 1.3], 10.0).0, 3);
        assert_eq!(judge(&old, &[1.0, 1.3, 1.3, 1.3, 1.0], 10.0).0, 5);
        assert_eq!(judge(&old[..3], &[2.0; 5], 10.0).0, 5);
    }
}

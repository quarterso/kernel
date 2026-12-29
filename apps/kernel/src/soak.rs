//! `kernel-cli soak [--runs N] [--seed-env NAME] [--keep FOLDER] ... -- PROGRAM [ARGUMENTS]` (row 61): brings back a fault that
//! comes only now and then. The program (a test, a simulation, or a script that flashes a board and reads its port) is run
//! again and again. A run fails by its exit code, by a text that it prints, or when it takes too long. What a failing run
//! printed is kept, with its number and seed.
//!
//! With `--seed-env` each run gets a number of its own in that variable, for a program that takes its random choices from it.
//! The first seed that failed is then run ten more times: when each fails, the fault is there to be worked on. After the repair
//! `--seed N` runs that seed alone.
//!
//! Runs without a failure prove no absence. With none in n runs the true rate is, at 95 % confidence, below 1 - 0.05^(1/n); it
//! passes only when that is within `--max-rate`. This takes the runs as independent of each other.
//!
//! Exit 0 no failure and the rate is low enough, 3 it failed, 5 no failure and not enough runs to say more, 2 bad input.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::field;

pub const USAGE: &str = "kernel-cli soak [--runs 100] [--hours H] [--failures 1000] [--fail-text TEXT] [--time-limit 600] [--seed-env NAME [--seed N]] [--max-rate 1%] [--keep FOLDER] [--repo FOLDER] -- PROGRAM [ARGUMENTS]\n\n  --runs       how often at most\n  --hours      how long at most\n  --failures   end after so many failures\n  --fail-text  a run that prints this has failed too, such as HardFault\n  --time-limit  seconds after which a run hangs, and has failed\n  --seed-env   the variable in which each run gets its number, 1, 2, 3 and so on\n  --seed       this number in every run\n  --max-rate   the most that the fault may come and still pass\n  --keep       a new folder for what the failing runs printed\n\nOnly in a folder trusted in the window.\nExit 0 no failure and rare enough, 3 it failed, 5 no failure, and more runs are needed to say how rare, 2 bad input.";

/// How often the first seed that failed is tried again.
const AGAIN: u64 = 10;
/// What is kept of one run at most.
const MOST: u64 = 16 * 1024 * 1024;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The largest rate that still gives no failure in `n` runs once in twenty times.
fn bound(n: u64) -> f64 {
    1.0 - 0.05f64.powf(1.0 / n as f64)
}

struct Plan<'a> {
    argv: &'a [String],
    root: &'a Path,
    env: Option<&'a str>,
    text: Option<&'a str>,
    limit: Duration,
    /// What the run prints goes there first.
    log: PathBuf,
}

/// Runs it once. Something: why it failed.
fn once(p: &Plan, seed: u64) -> Result<Option<String>, String> {
    let file = std::fs::File::create(&p.log).map_err(|e| format!("{}: {e}", p.log.display()))?;
    let both = file.try_clone().map_err(|e| e.to_string())?;
    let mut c = Command::new(&p.argv[0]);
    c.args(&p.argv[1..]).current_dir(p.root).stdin(Stdio::null()).stdout(file).stderr(both);
    if let Some(name) = p.env {
        c.env(name, seed.to_string());
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    let began = Instant::now();
    let mut child = c.spawn().map_err(|e| format!("{}: {e}", p.argv[0]))?;
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if began.elapsed() > p.limit {
            crate::upload::end(&mut child);
            let _ = child.wait();
            return Ok(Some(format!("it hung: more than {} s", p.limit.as_secs())));
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    if !status.success() {
        return Ok(Some(format!("it ended with {status}")));
    }
    if let Some(t) = p.text {
        if has(&p.log, t.as_bytes())? {
            return Ok(Some(format!("it printed \"{t}\"")));
        }
    }
    Ok(None)
}

/// Whether a text stands anywhere in what was printed, however long that is.
fn has(log: &Path, text: &[u8]) -> Result<bool, String> {
    let mut f = std::fs::File::open(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let (mut held, mut part) = (vec![], vec![0u8; 1 << 20]);
    loop {
        let n = std::io::Read::read(&mut f, &mut part).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(false);
        }
        held.extend_from_slice(&part[..n]);
        if memchr::memmem::find(&held, text).is_some() {
            return Ok(true);
        }
        // The text can lie over the end of a part.
        held.drain(..held.len().saturating_sub(text.len() - 1));
    }
}

fn printed(log: &Path) -> Result<String, String> {
    let mut b = vec![];
    let f = std::fs::File::open(log).map_err(|e| format!("{}: {e}", log.display()))?;
    std::io::Read::read_to_end(&mut std::io::Read::take(f, MOST), &mut b).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let cut = args.iter().position(|a| a == "--").ok_or_else(|| format!("the program comes after --\n\n{USAGE}"))?;
    let o = field::opts(&args[..cut], &["runs", "hours", "failures", "fail-text", "time-limit", "seed-env", "seed", "max-rate", "keep", "repo"], &[], USAGE)?;
    let argv = &args[cut + 1..];
    if argv.is_empty() || !o.pos.is_empty() {
        return Err(USAGE.into());
    }
    let number = |name: &str, or: u64| -> Result<u64, String> { o.one(name)?.map_or(Ok(or), |v| v.parse().ok().filter(|n: &u64| *n > 0).ok_or_else(|| format!("--{name} {v} is not a whole number above 0"))) };
    let (runs, stop) = (number("runs", 100)?, number("failures", 1000)?);
    let hours = o.one("hours")?.map(|h| h.parse::<f64>().ok().filter(|h| *h > 0.0 && *h <= 10_000.0).ok_or_else(|| format!("--hours {h} is no time"))).transpose()?;
    let rate = o.one("max-rate")?.map(|r| r.strip_suffix('%').and_then(|r| r.trim().parse::<f64>().ok()).filter(|r| *r > 0.0 && *r < 100.0).ok_or("--max-rate is written as 1%")).transpose()?;
    let env = o.one("seed-env")?;
    if env.is_some_and(|e| e.is_empty() || !e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')) {
        return Err("--seed-env is the name of a variable".into());
    }
    let fixed = o.one("seed")?.map(|s| s.parse::<u64>().map_err(|_| format!("--seed {s} is not a whole number"))).transpose()?;
    if fixed.is_some() && env.is_none() {
        return Err("--seed goes with --seed-env".into());
    }
    let repo = o.one("repo")?.unwrap_or(".");
    let root = crate::place::real(repo).map_err(|e| format!("{repo}: {e}"))?;
    crate::run_task::trusted(&root)?;
    let keep = o.one("keep")?.map(PathBuf::from);
    if let Some(k) = &keep {
        std::fs::create_dir(k).map_err(|e| format!("{}: {e} (--keep makes a new folder)", k.display()))?;
    }
    // In a new folder of its own: a link that somebody else put into the shared one is not written through.
    let room = crate::unit_tests::Room::new("soak")?;
    let log = room.0.join("said.log");
    let plan = Plan { argv, root: &root, env, text: o.one("fail-text")?.filter(|t| !t.is_empty()), limit: Duration::from_secs(number("time-limit", 600)?), log };
    soak(&plan, runs, stop, hours, fixed, rate, keep.as_deref())
}

fn soak(p: &Plan, runs: u64, stop: u64, hours: Option<f64>, fixed: Option<u64>, rate: Option<f64>, keep: Option<&Path>) -> Result<(String, i32), String> {
    let began = Instant::now();
    let mut failed: Vec<(u64, u64, String)> = vec![];
    let mut n = 0;
    let mut first = String::new();
    while n < runs && (failed.len() as u64) < stop && hours.is_none_or(|h| began.elapsed().as_secs_f64() < h * 3600.0) {
        n += 1;
        let seed = fixed.unwrap_or(n);
        let Some(why) = once(p, seed)? else { continue };
        eprintln!("run {n}: {why}");
        if failed.is_empty() {
            first = printed(&p.log)?;
        }
        if let Some(k) = keep {
            let to = k.join(format!("run-{n}.log"));
            std::fs::copy(&p.log, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        }
        failed.push((n, seed, why));
    }
    let named = |f: &(u64, u64, String)| if p.env.is_some() { format!("run {} with seed {}: {}", f.0, f.1, f.2) } else { format!("run {}: {}", f.0, f.2) };
    let mut t = format!("{n} runs in {:.1} s, {} failed\n", began.elapsed().as_secs_f64(), failed.len());
    let Some(one) = failed.first() else {
        let b = 100.0 * bound(n);
        t += &format!("With no failure in {n} runs the fault comes, at 95 % confidence, in less than {b:.4} % of them, if the runs do not depend on each other.\n");
        return Ok(match rate {
            // The same seed again and again says nothing of the others.
            _ if fixed.is_some() => (format!("{t}Not checked: every run had the same seed, which does not say that it is gone. Run without --seed for the rate\n"), 5),
            Some(r) if b <= r => (format!("{t}PASS: at most {r} % is allowed\n"), 0),
            Some(r) => {
                let need = (0.05f64.ln() / (1.0 - r / 100.0).ln()).ceil();
                (format!("{t}Not checked: for at most {r} % it takes {need} runs without a failure\n"), 5)
            }
            None => (format!("{t}Not checked: that a fault did not come does not say that it is gone. --max-rate says how rare is rare enough\n"), 5),
        });
    };
    t += &format!("The fault came in {:.2} % of the runs\n", 100.0 * failed.len() as f64 / n as f64);
    for f in failed.iter().take(10) {
        t += &format!("  {}\n", named(f));
    }
    if failed.len() > 10 {
        t += &format!("  and {} more\n", failed.len() - 10);
    }
    let last: Vec<&str> = first.lines().rev().take(10).collect();
    if !last.is_empty() {
        t += "The last lines of the first one:\n";
        for l in last.iter().rev() {
            t += &format!("  | {l}\n");
        }
    }
    if let Some(k) = keep {
        t += &format!("What each failing run printed is in {}\n", k.display());
    }
    if let (Some(name), None) = (p.env, fixed) {
        let mut again = 0;
        for _ in 0..AGAIN {
            again += u64::from(once(p, one.1)?.is_some());
        }
        t += &match again {
            AGAIN => format!("Reproduced: with {name}={} it failed {AGAIN} of {AGAIN} times more. After the repair: soak --seed-env {name} --seed {}\n", one.1, one.1),
            0 => format!("Not reproduced: with {name}={} it failed in none of {AGAIN} more runs, so the seed does not decide it: time, load or what an earlier run left behind can\n", one.1),
            k => format!("Reproduced in part: with {name}={} it failed {k} of {AGAIN} times more, so something besides the seed decides it too\n", one.1),
        };
    }
    t += &format!("FAIL: {}\n", named(one));
    Ok((t, 3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_found_behind_the_first_megabytes_and_over_the_end_of_a_part() {
        let log = std::env::temp_dir().join(format!("kernel-soak-has-{}", std::process::id()));
        let mut b = vec![b'.'; (17 << 20) - 4];
        b.extend(b"HardFault\n");
        std::fs::write(&log, &b).unwrap();
        assert_eq!((has(&log, b"HardFault"), has(&log, b"BusFault")), (Ok(true), Ok(false)));
        std::fs::remove_file(&log).unwrap();
    }

    #[test]
    fn the_rule_of_three() {
        // 1 - 0.05^(1/299) is 0.997 %, and with 298 runs it is just over 1 %.
        assert!(bound(299) < 0.01 && bound(298) > 0.01);
        assert!((bound(1) - 0.95).abs() < 1e-12);
    }
}

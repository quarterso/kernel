//! The serial monitor that knows the build (next version, feature 2, engine side). A line that the board prints gets the
//! function and line of each code address in it, from the project's ELF. A fault that the board prints is found in the
//! log, so the window can offer "Analyze this fault" with the text filled in. And an upload leaves one marker line.
//!
//! Nothing here is proven unless the ELF is the build on the chip: an ELF older than the last upload is said to be so on
//! every name, and a fault page checks the build ID as it always does.

use std::ops::Range;
use std::path::Path;
use std::time::SystemTime;

use crate::crash::program::{At, Place, Program};
use crate::crash::read::{self, Reg};
use serde_json::{Value, json};

/// How many lines before the last one a fault is looked for in. A fault dump is a screen at most.
const FAULT_LINES: usize = 80;

/// One code address in a line, and what it is in the ELF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// Where the address stands in the line, in bytes.
    pub at: Range<usize>,
    pub address: u32,
    /// "read_sensor, main.c:26", or the function and how far into it.
    pub text: String,
    /// The ELF may not be the build on the chip: it is older than the last upload.
    pub unproven: bool,
}

/// Whether the names from this ELF can be trusted for what the board runs now: it was written at or after the last
/// upload. Without a known upload time it is not proven either.
pub fn proven(p: &Program, uploaded: Option<SystemTime>) -> bool {
    matches!((p.modified, uploaded), (Some(elf), Some(up)) if elf >= up)
}

/// Whether the board runs the build of this ELF, from what the board itself printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
    NotChecked,
}

impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Verdict::Pass => "PASS",
            Verdict::Fail => "FAIL",
            Verdict::NotChecked => "Not checked",
        }
    }
}

/// The verdict and the words that say how it came about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildCheck {
    pub verdict: Verdict,
    pub text: String,
}

/// Fewest hexadecimal digits that count as an ID. Fewer would match by chance.
const ID_DIGITS: usize = 8;
/// A hex word of at least this many digits after "build id" is taken as an attempt at an ID, so that one too short to
/// prove anything is said so instead of being skipped. Fewer (a version such as "1.4") is not an attempt.
const TRY_DIGITS: usize = 4;

/// What a line prints after the name of a build ID.
#[derive(Debug, PartialEq, Eq)]
enum Printed {
    /// The digits, and whether they are the start of the SHA-256 of the ELF (true) or the linker's ID (false).
    Id(bool, String),
    /// Hex digits that are too few to hold against the ELF.
    Short(String),
}

/// What a line says is the build: the digits after "build id" (the linker's ID), or after "ELF file SHA256" (what an
/// ESP-IDF boot prints, the start of the SHA-256 of the ELF).
fn printed_id(line: &str) -> Option<Printed> {
    let low = line.to_ascii_lowercase();
    let keys: [(&str, bool); 6] = [("elf file sha256", true), ("elf sha256", true), ("build id", false), ("build-id", false), ("build_id", false), ("buildid", false)];
    let (at, len, sum) = keys.iter().filter_map(|(k, sum)| low.find(k).map(|i| (i, k.len(), *sum))).min()?;
    let rest = &low.as_bytes()[at + len..];
    let mut short = None;
    let mut i = 0;
    while i < rest.len() {
        if rest[i].is_ascii_alphanumeric() && (i == 0 || !rest[i - 1].is_ascii_alphanumeric()) {
            let from = if rest[i] == b'0' && rest.get(i + 1) == Some(&b'x') { i + 2 } else { i };
            let end = from + rest[from..].iter().take_while(|c| c.is_ascii_alphanumeric()).count();
            let word = &low[at + len + from..at + len + end];
            if word.bytes().all(|c| c.is_ascii_hexdigit()) {
                if word.len() >= ID_DIGITS {
                    return Some(Printed::Id(sum, word.to_string()));
                }
                if word.len() >= TRY_DIGITS && short.is_none() {
                    short = Some(word.to_string());
                }
            }
            i = end.max(i + 1);
        } else {
            i += 1;
        }
    }
    short.map(Printed::Short)
}

/// What is said while the log holds no build ID.
pub fn not_printed() -> BuildCheck {
    BuildCheck { verdict: Verdict::NotChecked, text: "The board printed no build ID, so nothing says the names are from the build on it. Print the build ID at boot (the linker's --build-id gives it).".into() }
}

/// The last build ID the board printed in these lines, held against the ELF. None when no line prints one. The last
/// one counts: a board that restarted prints it again, and it is the build that runs now. An ID of fewer than eight
/// digits is Not checked, never a pass: it would match a wrong build by chance. An ID longer than the ELF's is
/// Not checked too, as the extra digits are not held against anything.
pub fn which_build_in(log: &[String], p: &Program) -> Option<BuildCheck> {
    let (sum, printed) = match log.iter().rev().find_map(|l| printed_id(l))? {
        Printed::Id(sum, printed) => (sum, printed),
        Printed::Short(d) => {
            return Some(BuildCheck { verdict: Verdict::NotChecked, text: format!("The board printed the build ID {d}, only {} digits. {ID_DIGITS} are the least that can show it is this ELF. Print more of it.", d.len()) });
        }
    };
    let (what, elf) = if sum { ("SHA-256", p.sha256.to_ascii_lowercase()) } else { ("build ID", p.build_id.to_ascii_lowercase()) };
    if elf.is_empty() {
        return Some(BuildCheck { verdict: Verdict::NotChecked, text: format!("The board printed {what} {printed}, but this ELF has no build ID to hold it against. Link with --build-id.") });
    }
    let n = printed.len().min(elf.len());
    let differs = printed.bytes().zip(elf.bytes()).position(|(a, b)| a != b);
    if differs.is_none() && printed.len() > elf.len() {
        return Some(BuildCheck { verdict: Verdict::NotChecked, text: format!("The board printed {what} {printed}, longer than the {} digits of this ELF. The extra digits cannot be held against it.", elf.len()) });
    }
    Some(match differs {
        None => BuildCheck { verdict: Verdict::Pass, text: format!("The board runs this ELF: its {what} {} matches ({n} of {} digits printed).", &printed[..n], elf.len()) },
        Some(d) => BuildCheck { verdict: Verdict::Fail, text: format!("The board runs {what} {printed}, this ELF is {}. They differ at digit {} of {n}: the names are from another build.", &elf[..n], d + 1) },
    })
}

/// [`which_build_in`] with the answer when nothing was printed.
pub fn which_build(log: &[String], p: &Program) -> BuildCheck {
    which_build_in(log, p).unwrap_or_else(not_printed)
}

/// The addresses in a line that lie in code of the ELF, with their function and line. Numbers that are not code, such
/// as a register value or a count, get nothing. An odd address behind a call is where that call returns to, so it gets the
/// line of the call, as on the crash page. When a function begins there too, the text names both: a pointer to that
/// function looks the same.
pub fn name_addresses(line: &str, p: &Program, proven: bool) -> Vec<Named> {
    let call = |a: u32| (a & 1 == 1).then(|| p.call_before(a)).flatten().map(|c| c.at);
    let found: Vec<(Range<usize>, u32)> = addresses(line).into_iter().filter(|(_, a)| is_code(p, *a) || call(*a).is_some()).collect();
    let here = p.places(&found.iter().map(|(_, a)| a & !1).collect::<Vec<_>>());
    let from = p.places(&found.iter().map(|(_, a)| call(*a).unwrap_or(a & !1)).collect::<Vec<_>>());
    found
        .into_iter()
        .zip(here.into_iter().zip(from))
        .filter(|(_, (_, place))| place.function.is_some() || !place.frames.is_empty())
        .map(|((at, address), (here, place))| Named { at, address, text: said(&here, &place), unproven: !proven })
        .collect()
}

/// `from` is the call that returns to `here`, or `here` itself.
fn said(here: &Place, from: &Place) -> String {
    match &here.function {
        Some((begins, 0)) if from.address != here.address => format!("{}, or the start of {begins}", from.first()),
        _ => from.first(),
    }
}

fn is_code(p: &Program, address: u32) -> bool {
    matches!(p.at(address & !1), At::Instruction | At::Inside | At::Code)
}

/// Every "0x" number of up to eight digits and every word of exactly eight hexadecimal digits, as boards print
/// addresses.
fn addresses(line: &str) -> Vec<(Range<usize>, u32)> {
    let b = line.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let word_start = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        if !word_start || !b[i].is_ascii_hexdigit() {
            i += 1;
            continue;
        }
        let digits_from = if b[i] == b'0' && matches!(b.get(i + 1), Some(b'x' | b'X')) { i + 2 } else { i };
        let end = digits_from + b[digits_from..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
        let n = end - digits_from;
        let whole = !b.get(end).is_some_and(u8::is_ascii_alphanumeric);
        let fits = if digits_from > i { (1..=8).contains(&n) } else { n == 8 };
        if whole && fits {
            if let Ok(v) = u32::from_str_radix(&line[digits_from..end], 16) {
                out.push((i..end, v));
            }
        }
        i = end.max(i + 1);
    }
    out
}

pub const NAME_USAGE: &str = "kernel-cli name-log LOG --elf ELF [--json]\n\n  LOG    a saved log of the board, as the serial monitor shows it\n  --elf  the ELF of the build that you think printed it\n\nEach code address in the log is named by function and line from the ELF, but only when the log prints a build ID (or an ELF SHA-256) that is this ELF's. A log from another build gets no names: it is refused with the digits that differ. A log that prints no build ID gets names marked not proven.\n\nExit 0 named from the same build, 3 the ELF is another build, 5 not checked (no build ID in the log, a short one, nothing to name), 2 bad input.";

/// `kernel-cli name-log LOG --elf ELF`: what to print, what to print on the error line, and the exit code.
pub fn name_log_cli(args: &[String]) -> (String, String, i32) {
    match name_log(args) {
        Ok((out, code)) => (out, String::new(), code),
        Err(e) => (String::new(), e, 2),
    }
}

/// A byte that was no text, or a zero.
fn damaged(c: char) -> bool {
    c == '\u{fffd}' || c == '\0'
}

/// Which build printed each line of a saved log. A board can be flashed again in the middle of one, so a line belongs to the
/// build ID printed above it, not to the last one of the file. What stands above the first ID is Not checked. One exception: a
/// crash of ESP-IDF ends with its own "ELF file SHA256" line, which is about the lines from the start of that crash.
fn build_of_each_line(lines: &[String], p: &Program) -> Vec<BuildCheck> {
    let none = || BuildCheck { verdict: Verdict::NotChecked, text: "No build ID is printed above these addresses, so nothing says which build printed them. Print the build ID at boot, before anything else (the linker's --build-id gives it).".into() };
    let mut out: Vec<BuildCheck> = Vec::with_capacity(lines.len());
    let (mut now, mut from) = (none(), 0);
    for (i, l) in lines.iter().enumerate() {
        if let Some(c) = which_build_in(std::slice::from_ref(l), p) {
            if l.trim_start().to_ascii_lowercase().starts_with("elf file sha256") {
                let starts = |l: &String| { let l = l.to_ascii_lowercase(); ["guru meditation", "abort()", "assert failed"].iter().any(|w| l.contains(w)) };
                if let Some(k) = (from..i).rev().take(60).find(|k| starts(&lines[*k])) {
                    out[k..].iter_mut().for_each(|x| *x = c.clone());
                }
            }
            (now, from) = (c, i + 1);
        }
        out.push(now.clone());
    }
    out
}

fn name_log(args: &[String]) -> Result<(String, i32), String> {
    let (mut log, mut elf, mut json) = (None, None, false);
    let mut words = args.iter();
    while let Some(w) = words.next() {
        match w.as_str() {
            "--elf" => elf = Some(words.next().filter(|v| !v.starts_with("--")).cloned().ok_or("--elf needs a file")?),
            "--json" => json = true,
            f if f.starts_with("--") => return Err(format!("name-log has no {f}\n\n{NAME_USAGE}")),
            file if log.is_none() => log = Some(file.to_string()),
            other => return Err(format!("{other} is a second log: name-log takes one")),
        }
    }
    let (Some(log), Some(elf)) = (log, elf) else { return Err(NAME_USAGE.to_string()) };
    let program = Program::open(Path::new(&elf))?;
    let bytes = std::fs::read(&log).map_err(|e| format!("the log {log} cannot be read: {e}"))?;
    // A serial line often holds a few damaged bytes, at the reset above all. A file that is mostly such bytes is no log.
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let odd = text.chars().filter(|c| damaged(*c)).count();
    if odd * 10 > text.chars().count() {
        return Err(format!("{log} is not text, so it is not a log of a board"));
    }
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let checks = build_of_each_line(&lines, &program);
    // Another build gets no names at all: a wrong name read as a right one is the worst answer.
    let mut named: Vec<(usize, Named)> = vec![];
    let (mut other, mut open) = (vec![], None::<String>);
    for (i, l) in lines.iter().enumerate() {
        let mut found = name_addresses(l, &program, checks[i].verdict == Verdict::Pass);
        // The file may stop inside an address: 0x0800005 is one too.
        let cut = i + 1 == lines.len() && !text.ends_with('\n') && found.last().is_some_and(|n| n.at.end == l.len());
        let hurt = cut || l.chars().any(damaged);
        found.iter_mut().for_each(|n| n.unproven |= hurt);
        if found.is_empty() {
            continue;
        }
        if checks[i].verdict == Verdict::Fail {
            other.push(i + 1);
            continue;
        }
        if checks[i].verdict == Verdict::NotChecked {
            open.get_or_insert_with(|| checks[i].text.clone());
        } else if hurt {
            open.get_or_insert_with(|| format!("Line {} {}, so an address in it may have lost a digit.", i + 1, if cut { "is the last one and has no line end" } else { "holds damaged bytes" }));
        }
        named.extend(found.into_iter().map(|n| (i + 1, n)));
    }
    let last = which_build(&lines, &program);
    let skipped = if other.is_empty() { String::new() } else { format!(" Not named, as another build printed them: line{} {}.", if other.len() == 1 { "" } else { "s" }, other.iter().map(usize::to_string).collect::<Vec<_>>().join(", ")) };
    let (word, code, said) = match (named.is_empty(), &open) {
        (true, _) if !other.is_empty() || last.verdict == Verdict::Fail => {
            let why = other.first().map_or(&last, |l| &checks[l - 1]);
            ("FAIL", 3, format!("No address was named. {}", why.text))
        }
        (true, _) if last.verdict == Verdict::Pass => ("Not checked", 5, "No address in the log lies in the code of this ELF, so nothing was named.".to_string()),
        (true, _) => ("Not checked", 5, format!("No address in the log lies in the code of this ELF, so nothing was named. {}", last.text)),
        (false, Some(why)) if named.iter().all(|n| n.1.unproven) => ("Not checked", 5, format!("The names are not proven. {why}{skipped}")),
        (false, Some(why)) => ("Not checked", 5, format!("Some of the names are not proven, and are marked. {why}{skipped}")),
        (false, None) if !other.is_empty() => ("Not checked", 5, format!("The log holds more than one build.{skipped}")),
        (false, None) => ("PASS", 0, named.first().map(|n| checks[n.0 - 1].text.clone()).unwrap_or_default()),
    };
    if json {
        let names: Vec<Value> = named.iter().map(|(l, n)| json!({"line": l, "address": format!("0x{:08x}", n.address), "name": n.text, "proven": !n.unproven})).collect();
        let v = json!({"log": log, "elf": elf, "result": word, "exit": code, "said": said, "names": names});
        return Ok((format!("{v:#}\n"), code));
    }
    let mut out = format!("{word}: {said}\n");
    for (i, l) in lines.iter().enumerate() {
        let here: Vec<&Named> = named.iter().filter(|n| n.0 == i + 1).map(|n| &n.1).collect();
        if here.is_empty() {
            continue;
        }
        out += &format!("line {}: {}\n", i + 1, l.trim_end());
        for n in here {
            out += &format!("    0x{:08x}  {}{}\n", n.address, n.text, if n.unproven { "  (not proven)" } else { "" });
        }
    }
    Ok((out, code))
}

/// A fault that the board printed, in the last lines of the log: the lines to fill the crash page with. Only when they
/// hold what the crash page reads: a fault status register, or a saved pc.
pub fn fault(log: &[String]) -> Option<String> {
    // Empty lines are left out: a board that ends its lines with \r\n through a terminal that makes \r a line of its own
    // gives one after each, and the crash reader reads a dump as one block.
    let kept: Vec<&str> = log.iter().map(|l| l.trim_end()).filter(|l| !l.is_empty()).collect();
    // A Zephyr core dump is longer than a screen: when one ended lately, it is taken from its first line.
    if kept.iter().rev().take(FAULT_LINES).any(|l| l.ends_with("#CD:END#")) {
        if let Some(begin) = kept.iter().rposition(|l| l.ends_with("#CD:BEGIN#")) {
            // With the lines that say the kind of fault: Zephyr prints them right before the dump.
            // Not with the end of a dump before that one.
            let last = kept[..begin].iter().rposition(|l| l.contains("#CD:")).map_or(0, |n| n + 1);
            let text = kept[last.max(begin.saturating_sub(FAULT_LINES))..].join("\n");
            return crate::crash::coredump::zephyr(&text).is_ok().then_some(text);
        }
    }
    // An ESP32's panic, from its first line, once its backtrace came.
    if let Some(text) = crate::crash::espidf::in_log(&kept) {
        return Some(text);
    }
    let from = kept.len().saturating_sub(FAULT_LINES);
    let text = kept[from..].join("\n");
    let c = read::read(&text);
    let has = |r: Reg| c.get(r).is_some();
    (has(Reg::Cfsr) || has(Reg::Hfsr) || (c.saved && has(Reg::Pc)) || !c.said.is_empty()).then_some(text)
}

/// The line drawn in the log when an upload ends: "new firmware, 14:03, commit abc1234". `time` is the clock time as the
/// window shows it. A folder with changes that are not committed says so, because the commit alone is then not what was
/// built.
pub fn upload_marker(root: &Path, time: &str) -> String {
    let git = quarter_engine::git::reads(root);
    let commit = git.text(&["rev-parse", "--short", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let changed = git.text(&["status", "--porcelain", "--untracked-files=no"]).is_ok_and(|s| !s.trim().is_empty());
    let what = match (commit, changed) {
        (Some(c), false) => format!("commit {c}"),
        (Some(c), true) => format!("commit {c} with changes that are not committed"),
        (None, _) => "no commit".into(),
    };
    format!("new firmware, {time}, {what}")
}

/// The ELF of the project's last build, where its tool leaves it. The newest when there are several (one for each
/// PlatformIO environment). None before the first build.
pub fn elf_of(tool: crate::upload::Tool, root: &Path) -> Option<std::path::PathBuf> {
    use crate::upload::Tool;
    let mut found: Vec<std::path::PathBuf> = vec![];
    let mut look = |dir: std::path::PathBuf, depth: usize, want: &dyn Fn(&Path) -> bool| {
        let mut todo = vec![(dir, 0)];
        while let Some((d, n)) = todo.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let path = e.path();
                let Ok(kind) = e.file_type() else { continue };
                if kind.is_dir() && n < depth && !e.file_name().to_string_lossy().starts_with('.') {
                    todo.push((path, n + 1));
                } else if kind.is_file() && want(&path) {
                    found.push(path);
                }
            }
        }
    };
    let elf = |p: &Path| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("elf"));
    match tool {
        Tool::PlatformIo => look(root.join(".pio/build"), 1, &|p| p.file_name().is_some_and(|n| n == "firmware.elf")),
        // build/bootloader holds the bootloader's own ELF: only the top of build/ is the application.
        Tool::EspIdf | Tool::Pico => look(root.join("build"), 0, &elf),
        Tool::West => look(root.join("build/zephyr"), 0, &|p| p.file_name().is_some_and(|n| n == "zephyr.elf")),
        Tool::Arduino => look(root.join("build"), 2, &elf),
        // A Makefile can put it anywhere: the newest program for a chip is taken.
        Tool::Make | Tool::Probe => return crate::upload::firmware(root).into_iter().next(),
        // cargo leaves the program without an ending, in target/<chip>/release.
        Tool::CargoEmbed => look(root.join("target"), 2, &|p| p.extension().is_none() && p.parent().is_some_and(|d| d.ends_with("release")) && std::fs::File::open(p).and_then(|mut f| { let mut b = [0u8; 4]; std::io::Read::read_exact(&mut f, &mut b).map(|()| b) }).is_ok_and(|b| &b == b"\x7fELF")),
    }
    found.into_iter().max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[u8] = include_bytes!("../crash-sample/thermometer.elf");

    #[test]
    fn addresses_are_found_as_boards_print_them() {
        let a = addresses("pc=0x08000050 lr 08000077 count 12345678x 0x1 val 1234 deadbeefcafe");
        assert_eq!(a.iter().map(|x| x.1).collect::<Vec<_>>(), [0x0800_0050, 0x0800_0077, 0x1]);
        assert_eq!(&"pc=0x08000050"[a[0].0.clone()], "0x08000050");
    }

    #[test]
    fn a_line_from_the_board_gets_the_function_and_line_of_its_code_addresses() {
        let p = Program::read("thermometer.elf", SAMPLE.to_vec()).unwrap();
        let line = "E (1234) fault at pc 0x08000050, r2=0x706d6574, ticks 00000010";
        let named = name_addresses(line, &p, true);
        assert_eq!(named.len(), 1, "{named:?}");
        assert_eq!((named[0].address, &line[named[0].at.clone()]), (0x0800_0050, "0x08000050"));
        assert!(named[0].text.starts_with("read_sensor, main.c:26"), "{}", named[0].text);
        assert!(!named[0].unproven);
        assert!(name_addresses(line, &p, false)[0].unproven);
    }

    #[test]
    fn an_elf_older_than_the_upload_is_not_proven() {
        let mut p = Program::read("thermometer.elf", SAMPLE.to_vec()).unwrap();
        let t = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
        p.modified = Some(t);
        assert!(proven(&p, Some(t)));
        assert!(!proven(&p, Some(t + std::time::Duration::from_secs(1))));
        assert!(!proven(&p, None));
    }

    #[test]
    fn a_fault_in_the_log_is_found_and_ordinary_lines_are_not() {
        let quiet: Vec<String> = ["boot", "temp=23.5", "pc counter 0x08000050"].iter().map(|s| s.to_string()).collect();
        assert_eq!(fault(&quiet), None);
        let mut log = quiet.clone();
        log.extend(include_str!("../crash-sample/crash.txt").lines().map(String::from));
        let text = fault(&log).expect("the fault in the log");
        assert!(text.contains("CFSR  = 0x00008200"));
        let c = read::read(&text);
        assert_eq!(c.get(Reg::Pc), Some(0x0800_0050));
        // The same with an empty line after each, and the lines a board prints before it.
        let spaced: Vec<String> = ["boot: thermometer 1.4", "temp=23.5", "E (5120) read_sensor: bad value, pc 0x08000050"].iter().map(|s| s.to_string()).chain(include_str!("../crash-sample/crash.txt").lines().map(String::from)).flat_map(|l| [l, String::new()]).collect();
        let text = fault(&spaced).expect("the fault between empty lines");
        assert_eq!(read::read(&text).get(Reg::Pc), Some(0x0800_0050));
    }

    #[test]
    fn the_elf_is_found_where_each_tool_leaves_it() {
        use crate::upload::Tool;
        let d = std::env::temp_dir().join(format!("kernel-elf-of-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let put = |f: &str| {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, SAMPLE).unwrap();
            p
        };
        assert_eq!(elf_of(Tool::PlatformIo, &d), None);
        let pio = put(".pio/build/uno/firmware.elf");
        assert_eq!(elf_of(Tool::PlatformIo, &d), Some(pio));
        put("build/bootloader/bootloader.elf");
        assert_eq!(elf_of(Tool::EspIdf, &d), None, "the bootloader is not the application");
        let app = put("build/blink.elf");
        assert_eq!(elf_of(Tool::EspIdf, &d), Some(app));
        let z = put("build/zephyr/zephyr.elf");
        assert_eq!(elf_of(Tool::West, &d), Some(z));
        let r = put("target/thumbv7em-none-eabihf/release/blinky");
        put("target/thumbv7em-none-eabihf/release/blinky.d");
        assert_eq!(elf_of(Tool::CargoEmbed, &d), Some(r));
        std::fs::remove_dir_all(d).unwrap();
    }

    const GCC: &[u8] = include_bytes!("../crash-sample/gcc-thermometer.elf");
    const GCC_ID: &str = "b23555ba5616de04312fa3bf7247b21894a430af";
    const GCC_SUM: &str = "aa3925a2247452cb64916a599d8b727077951338e19bad74262a46938ca06ca1";

    fn gcc() -> Program {
        Program::read("gcc-thermometer.elf", GCC.to_vec()).unwrap()
    }

    fn log(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|s| s.to_string()).collect()
    }

    /// The ELF of arm-none-eabi-gcc 14.2 is read as it is: the linker's ID and the sum are what readelf and sha256sum say,
    /// and an address of the board is named with the function and line of the file.
    #[test]
    fn a_real_arm_gcc_elf_has_the_ids_the_tools_say_and_names_its_code() {
        let p = gcc();
        assert_eq!((p.build_id.as_str(), p.sha256.as_str()), (GCC_ID, GCC_SUM));
        let named = name_addresses("HardFault at pc 0x08000015, lr 0x08000001", &p, true);
        assert!(named[0].text.starts_with("read_sensor, gcc-main.c:3"), "{named:?}");
        assert!(named[1].text.starts_with("Reset_Handler, gcc-main.c:"), "{named:?}");
    }

    #[test]
    fn the_board_that_prints_its_build_id_passes_when_it_is_this_elf() {
        let k = which_build(&log(&["boot", &format!("Build ID: {GCC_ID}"), "ready"]), &gcc());
        assert_eq!(k.verdict, Verdict::Pass, "{}", k.text);
        // The first eight digits are enough, and so is a 0x in front, and upper case.
        for line in ["build id: b23555ba", "BUILD_ID=0xB23555BA5616DE04", "fw 1.4 buildid b23555ba5616de04312fa3bf7247b21894a430af"] {
            assert_eq!(which_build(&log(&[line]), &gcc()).verdict, Verdict::Pass, "{line}");
        }
    }

    #[test]
    fn the_board_that_runs_another_build_fails_and_says_where_the_ids_part() {
        let k = which_build(&log(&["Build ID: b23555bb5616de04"]), &gcc());
        assert_eq!(k.verdict, Verdict::Fail);
        assert!(k.text.contains("differ at digit 8 of 16"), "{}", k.text);
        assert!(k.text.contains("b23555bb5616de04") && k.text.contains("b23555ba5616de04"), "{}", k.text);
        // Another ELF altogether.
        let other = Program::read("thermometer.elf", SAMPLE.to_vec()).unwrap();
        assert_eq!(which_build(&log(&[&format!("Build ID: {GCC_ID}")]), &other).verdict, Verdict::Fail);
    }

    #[test]
    fn a_log_with_no_usable_id_is_not_checked_and_never_passed() {
        let p = gcc();
        let k = which_build(&log(&["boot", "temp=23.5", "pc counter 0x08000050"]), &p);
        assert_eq!((k.verdict, k.text.as_str()), (Verdict::NotChecked, not_printed().text.as_str()));
        assert_eq!(which_build_in(&log(&["temp=23.5"]), &p), None);
        // Too few digits to mean anything, and a word that is no number.
        assert_eq!(which_build_in(&log(&["build id: 1.4"]), &p), None);
        assert_eq!(which_build_in(&log(&["build id: b23555"]), &p).unwrap().verdict, Verdict::NotChecked);
        assert_eq!(which_build_in(&log(&["build id: unknown"]), &p), None);
        // An ELF with no ID of its own cannot be held against the one printed.
        let mut bare = gcc();
        bare.build_id.clear();
        let k = which_build(&log(&[&format!("Build ID: {GCC_ID}")]), &bare);
        assert_eq!(k.verdict, Verdict::NotChecked);
        assert!(k.text.contains("--build-id"), "{}", k.text);
    }

    #[test]
    fn an_esp_boot_that_prints_the_elf_sum_is_held_against_the_sum() {
        let p = gcc();
        assert_eq!(which_build(&log(&["I (31) boot: ELF file SHA256:  aa3925a224745"]), &p).verdict, Verdict::Pass);
        let k = which_build(&log(&["I (31) boot: ELF file SHA256:  aa3925a224746"]), &p);
        assert_eq!(k.verdict, Verdict::Fail);
        assert!(k.text.contains("SHA-256") && k.text.contains("digit 13 of 13"), "{}", k.text);
    }

    #[test]
    fn the_last_id_printed_counts_because_the_board_restarted() {
        let p = gcc();
        let old = "Build ID: 0123456789abcdef";
        let new = format!("Build ID: {GCC_ID}");
        assert_eq!(which_build(&log(&[old, "reset", &new]), &p).verdict, Verdict::Pass);
        assert_eq!(which_build(&log(&[&new, "reset", old]), &p).verdict, Verdict::Fail);
    }

    #[test]
    fn the_upload_marker_names_the_commit_and_changes() {
        let d = std::env::temp_dir().join(format!("kernel-monitor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (at, hm) = ("14:03", "14:03");
        assert_eq!(upload_marker(&d, at), format!("new firmware, {hm}, no commit"));
        let git = |a: &[&str]| assert!(std::process::Command::new("git").args(["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false"]).args(a).current_dir(&d).status().unwrap().success());
        git(&["init", "-q"]);
        std::fs::write(d.join("main.c"), "int main;\n").unwrap();
        git(&["add", "main.c"]);
        git(&["commit", "-q", "-m", "one"]);
        let m = upload_marker(&d, at);
        assert!(m.starts_with(&format!("new firmware, {hm}, commit ")) && !m.contains("not committed"), "{m}");
        std::fs::write(d.join("main.c"), "int main2;\n").unwrap();
        assert!(upload_marker(&d, at).ends_with("with changes that are not committed"));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// 0x0800009b is the return address in the sample's own crash.txt. The BL is at 0x08000096, in line 55; what stands
    /// after it is the loop of line 54.
    #[test]
    fn a_return_address_gets_the_line_of_its_call() {
        let p = Program::read("thermometer.elf", SAMPLE.to_vec()).unwrap();
        let named = name_addresses("  20004ff8: 00000000 0800009b", &p, true);
        assert_eq!((named.len(), named[0].address), (1, 0x0800_009b), "{named:?}");
        assert!(named[0].text.starts_with("Reset_Handler, main.c:55"), "{}", named[0].text);
        // An even address is no return address: it is looked up as it is.
        assert!(name_addresses("pc 0x0800009a", &p, true)[0].text.starts_with("Reset_Handler, main.c:54"));
    }

    /// A call to a function that never returns can be the last of its function. What follows is the next function.
    #[test]
    fn a_call_at_the_end_of_a_function_is_not_told_as_the_next_function() {
        let place = |address: u32, name: &str, into: u32| Place { address, function: Some((name.into(), into)), ..Place::default() };
        assert_eq!(said(&place(0x106, "next_fn", 0), &place(0x102, "fail", 2)), "fail + 2, or the start of next_fn");
        assert_eq!(said(&place(0x106, "fail", 6), &place(0x102, "fail", 2)), "fail + 2");
        assert_eq!(said(&place(0x106, "next_fn", 0), &place(0x106, "next_fn", 0)), "next_fn + 0");
    }
}

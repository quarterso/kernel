//! Findings of a static analyser: the reports of cppcheck (XML version 2) and clang-tidy (text) read into one shape, and the running of
//! either tool. Used by `analyse` (row 100), `rule-class` (row 103) and `deviations` (row 102).
//!
//! A tool is run with an argument list and never through a shell: `cppcheck --xml --xml-version=2 ARG... PATH...` (its XML is on
//! standard error) and `clang-tidy ARG... PATH...` (its text is on standard output). A tool that is not on PATH is Not checked,
//! never a PASS. A report that was cut is told (`complete` is false) and no verdict may rest on it as a whole.
//!
//! cppcheck: `<results version="2">` with `<error id= severity= msg=>` and `<location file= line=>` children. The first location is
//! the place of the finding. The report is whole when `</results>` was read. Another version of the format is refused.
//!
//! clang-tidy: lines `FILE:LINE:COL: warning|error|fatal error: MESSAGE [check-name]`. Notes and source lines are not findings.
//! The same line twice (a header seen from two files) is one finding. The text has no end marker, so a saved one is whole only when it
//! ends with a line end and has a `N warnings generated` or `Suppressed` line, or `end of the report` written by the person.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::field::{self, Opts};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub rule: String,
    pub file: String,
    pub line: usize,
    pub message: String,
    pub severity: String,
}

pub struct Report {
    pub tool: String,
    pub findings: Vec<Finding>,
    pub complete: bool,
    pub why_incomplete: String,
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => ent.strip_prefix("#x").and_then(|h| u32::from_str_radix(h, 16).ok()).or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok())).and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

struct Tag {
    name: String,
    attrs: BTreeMap<String, String>,
    close: bool,
    selfclose: bool,
}

/// The next tag at or after `from`: the tag and where it ends. `None` when the text ends inside a tag or has no more.
fn next_tag(text: &str, mut from: usize) -> Option<(Tag, usize)> {
    loop {
        let i = from + text[from..].find('<')?;
        let rest = &text[i..];
        if rest.starts_with("<!--") {
            from = i + rest.find("-->")? + 3;
            continue;
        }
        if rest.starts_with("<?") || rest.starts_with("<!") {
            from = i + rest.find('>')? + 1;
            continue;
        }
        let b = rest.as_bytes();
        let (mut j, mut quote) = (1usize, None::<u8>);
        let mut end = None;
        while j < b.len() {
            match (quote, b[j]) {
                (None, b'"' | b'\'') => quote = Some(b[j]),
                (Some(q), c) if c == q => quote = None,
                (None, b'>') => {
                    end = Some(j);
                    break;
                }
                _ => {}
            }
            j += 1;
        }
        let end = end?;
        let inner = &rest[1..end];
        let (close, inner) = inner.strip_prefix('/').map_or((false, inner), |r| (true, r));
        let (selfclose, inner) = inner.strip_suffix('/').map_or((false, inner), |r| (true, r));
        let name_end = inner.find(|c: char| c.is_whitespace()).unwrap_or(inner.len());
        let name = inner[..name_end].to_string();
        let mut attrs = BTreeMap::new();
        let mut a = inner[name_end..].trim_start();
        while !a.is_empty() {
            let Some(eq) = a.find('=') else { break };
            let key = a[..eq].trim().to_string();
            let after = a[eq + 1..].trim_start();
            let Some(q) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else { break };
            let Some(e) = after[1..].find(q) else { break };
            attrs.insert(key, unescape(&after[1..1 + e]));
            a = after[e + 2..].trim_start();
        }
        return Some((Tag { name, attrs, close, selfclose }, i + end + 1));
    }
}

pub fn parse_cppcheck(text: &str) -> Result<Report, String> {
    let mut findings: Vec<Finding> = vec![];
    let (mut pos, mut seen_results, mut whole) = (0usize, false, false);
    let mut version = String::new();
    let mut open: Option<Finding> = None;
    let mut have_loc = false;
    while let Some((t, end)) = next_tag(text, pos) {
        pos = end;
        match (t.name.as_str(), t.close) {
            ("results", false) => {
                seen_results = true;
                match t.attrs.get("version").map(String::as_str) {
                    Some("2") => {}
                    Some(v) => return Err(format!("this is cppcheck XML version {v}: only version 2 is read (run cppcheck with --xml-version=2)")),
                    None => return Err("<results> has no version: only cppcheck XML version 2 is read".into()),
                }
            }
            ("cppcheck", false) => version = t.attrs.get("version").cloned().unwrap_or_default(),
            ("results", true) => whole = true,
            ("error", false) => {
                if let Some(f) = open.take() {
                    findings.push(f);
                }
                let f = Finding { rule: t.attrs.get("id").cloned().unwrap_or_default(), file: String::new(), line: 0, message: t.attrs.get("msg").cloned().unwrap_or_default(), severity: t.attrs.get("severity").cloned().unwrap_or_default() };
                if f.rule.is_empty() {
                    return Err("an <error> has no id".into());
                }
                have_loc = false;
                if t.selfclose {
                    findings.push(f);
                } else {
                    open = Some(f);
                }
            }
            ("location", false) => {
                if let Some(f) = open.as_mut().filter(|_| !have_loc) {
                    f.file = t.attrs.get("file").cloned().unwrap_or_default();
                    f.line = t.attrs.get("line").and_then(|l| l.parse().ok()).unwrap_or(0);
                    have_loc = true;
                }
            }
            ("error", true) => {
                if let Some(f) = open.take() {
                    findings.push(f);
                }
            }
            _ => {}
        }
    }
    if !seen_results {
        return Err("no <results> element: this is not a cppcheck XML report".into());
    }
    let cut_in_error = open.is_some();
    if let Some(f) = open.take() {
        findings.push(f);
    }
    let rest_has_tag_start = text.rfind('<').is_some_and(|i| !text[i..].contains('>'));
    let complete = whole && !cut_in_error && !rest_has_tag_start;
    let why = if complete { String::new() } else { "the report ends before </results>: it was cut off, so findings may be missing".to_string() };
    Ok(Report { tool: if version.is_empty() { "cppcheck".into() } else { format!("cppcheck {version}") }, findings, complete, why_incomplete: why })
}

pub fn parse_clang_tidy(text: &str) -> Result<Report, String> {
    let mut findings: Vec<Finding> = vec![];
    let mut summary = false;
    // What the summary lines count against what is here: with `2>&1` the count can stand before the findings, so a report
    // that is cut after it still has its summary.
    let (mut marked, mut stated, mut suppressed, mut read) = (false, 0usize, 0usize, 0usize);
    let number = |s: &str| s.split_whitespace().next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
    for l in text.lines() {
        let lower = l.trim();
        if lower.eq_ignore_ascii_case("end of the report") || lower.ends_with("warnings generated.") || lower.ends_with("warning generated.") || lower.starts_with("Suppressed ") || lower.starts_with("No relevant changes") {
            summary = true;
        }
        marked |= lower.eq_ignore_ascii_case("end of the report");
        if lower.ends_with("warnings generated.") || lower.ends_with("warning generated.") {
            stated = stated.saturating_add(number(lower));
        }
        suppressed = suppressed.saturating_add(lower.strip_prefix("Suppressed ").map_or(0, number));
        let mut hit = None;
        for (pat, sev) in [(": warning: ", "warning"), (": error: ", "error"), (": fatal error: ", "fatal error")] {
            if let Some(i) = l.find(pat) {
                hit = Some((i, pat.len(), sev));
                break;
            }
        }
        let Some((i, plen, sev)) = hit else { continue };
        let mut parts = l[..i].rsplitn(3, ':');
        let (Some(col), Some(line), Some(file)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let (Ok(_), Ok(line_n)) = (col.trim().parse::<usize>(), line.trim().parse::<usize>()) else { continue };
        let msg = l[i + plen..].trim();
        let (message, rule) = match msg.strip_suffix(']').and_then(|m| m.rfind('[').map(|k| (&m[..k], &m[k + 1..]))) {
            Some((m, r)) if !r.is_empty() && !r.contains(' ') => (m.trim().to_string(), r.to_string()),
            _ => (msg.to_string(), "(none)".to_string()),
        };
        read += 1;
        let f = Finding { rule, file: file.to_string(), line: line_n, message, severity: sev.to_string() };
        let same = |g: &Finding| g.rule == f.rule && g.file == f.file && g.line == f.line && g.message == f.message;
        if !findings.iter().any(same) {
            findings.push(f);
        }
    }
    let (complete, why) = if !text.ends_with('\n') {
        (false, "the last line has no line end: the text may be cut off".to_string())
    } else if !summary {
        (false, "no \"warnings generated\" line: it is not known that this is a whole clang-tidy report. When it is whole, write \"end of the report\" as its last line".to_string())
    } else if !marked && read.saturating_add(suppressed) < stated {
        (false, format!("it says {stated} warnings were generated, and holds {read} with {suppressed} suppressed: it may be cut short. When it is whole, write \"end of the report\" as its last line"))
    } else {
        (true, String::new())
    };
    Ok(Report { tool: "clang-tidy".into(), findings, complete, why_incomplete: why })
}

pub fn detect(text: &str) -> &'static str {
    if text.trim_start().starts_with("<?xml") || text.contains("<results") { "cppcheck" } else { "clang-tidy" }
}

pub fn parse(text: &str, format: Option<&str>) -> Result<Report, String> {
    match format.unwrap_or_else(|| detect(text)) {
        "cppcheck" => parse_cppcheck(text),
        "clang-tidy" => parse_clang_tidy(text),
        f => Err(format!("--format {f}: write cppcheck or clang-tidy")),
    }
}

pub fn find_on_path(name: &str) -> Option<PathBuf> {
    find_in(&std::env::var_os("PATH")?, name)
}

/// The same on a PATH given. Only its absolute folders count: a `.` or an empty entry would start a program that the project
/// brings, from a folder that nobody trusted.
fn find_in(path: &std::ffi::OsStr, name: &str) -> Option<PathBuf> {
    for dir in crate::trust::safe_path(path) {
        for cand in [name.to_string(), format!("{name}.exe")] {
            let p = dir.join(&cand);
            if let Ok(m) = std::fs::metadata(&p) {
                #[cfg(unix)]
                let exec = {
                    use std::os::unix::fs::PermissionsExt;
                    m.permissions().mode() & 0o111 != 0
                };
                #[cfg(not(unix))]
                let exec = true;
                if m.is_file() && exec {
                    return Some(p);
                }
            }
        }
    }
    None
}

pub enum Ran {
    Report(Report),
    /// The tool is not there, or did not run: Not checked, with the reason.
    Open(String),
}

/// Run `tool` (cppcheck or clang-tidy) on `paths` with `extra` arguments, each one argument of its own.
pub fn run_tool(tool: &str, paths: &[String], extra: &[&str]) -> Result<Ran, String> {
    if GCC_TOOLS.contains(&tool) {
        return run_gcc(tool, paths, extra);
    }
    if tool != "cppcheck" && tool != "clang-tidy" {
        return Err(format!("--run {tool}: write cppcheck or clang-tidy"));
    }
    let Some(exe) = find_on_path(tool) else { return Ok(Ran::Open(format!("{tool} is not installed (it is not on PATH), so nothing was analysed"))) };
    let mut c = Command::new(&exe);
    if tool == "cppcheck" {
        c.arg("--xml").arg("--xml-version=2");
    }
    c.args(extra).args(paths).stdin(Stdio::null());
    let out = match c.output() {
        Ok(o) => o,
        Err(e) => return Ok(Ran::Open(format!("{tool} could not be started: {e}"))),
    };
    let code = out.status.code();
    let (so, se) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
    let first = |s: &str| s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    if tool == "cppcheck" {
        let text = if se.contains("<results") { se.clone() } else { so.clone() };
        if !text.contains("<results") {
            return Ok(Ran::Open(format!("cppcheck gave no XML report (exit {}): {}", code.map_or("none".to_string(), |c| c.to_string()), first(&se))));
        }
        let mut r = parse_cppcheck(&text)?;
        if !r.complete {
            r.why_incomplete = format!("{} (cppcheck exit {})", r.why_incomplete, code.map_or("none".to_string(), |c| c.to_string()));
        }
        return Ok(Ran::Report(r));
    }
    match code {
        Some(0) | Some(1) => {}
        other => return Ok(Ran::Open(format!("clang-tidy ended with exit {}: {}", other.map_or("none (killed)".to_string(), |c| c.to_string()), first(&se)))),
    }
    let mut r = parse_clang_tidy(&so)?;
    if code == Some(1) && r.findings.is_empty() {
        return Ok(Ran::Open(format!("clang-tidy ended with exit 1 and no finding that explains it: {}", first(&se))));
    }
    // A file that the database has no command for is passed over, with exit 0.
    if let Some(l) = se.lines().find(|l| l.starts_with("Skipping ")) {
        r.complete = false;
        r.why_incomplete = format!("clang-tidy did not look at every file: {}", l.trim());
        return Ok(Ran::Report(r));
    }
    // The process ended by itself (exit 0 or 1): the text is whole, also when a clean run wrote nothing.
    r.complete = true;
    r.why_incomplete.clear();
    Ok(Ran::Report(r))
}

/// GCC's own static analyser (`-fanalyzer`), for the host and the two usual cross compilers.
pub const GCC_TOOLS: [&str; 3] = ["gcc-analyzer", "arm-none-eabi-gcc-analyzer", "riscv64-unknown-elf-gcc-analyzer"];

/// The findings in what GCC printed: its lines have the form of clang-tidy's.
fn parse_gcc(text: &str) -> Result<Report, String> {
    let mut r = parse_clang_tidy(text)?;
    r.tool = "gcc".into();
    for f in &mut r.findings {
        if let Some(s) = f.rule.strip_prefix("-W") {
            f.rule = s.to_string();
        }
    }
    Ok(r)
}

/// Each C file is compiled by itself with the analyser, to nowhere. Options that hide warnings, or that make GCC do
/// something else than compile, are refused. A file that does not compile, a pragma that turns an analyser warning off,
/// and an analysis that GCC gave up on make the report incomplete.
fn run_gcc(tool: &str, paths: &[String], extra: &[&str]) -> Result<Ran, String> {
    safe_args(extra)?;
    if let Some(p) = paths.iter().find(|p| !p.to_lowercase().ends_with(".c") || p.starts_with('-')) {
        return Err(format!("{p}: --run {tool} takes C files (.c), one or more"));
    }
    compile(tool.trim_end_matches("-analyzer"), true, std::path::Path::new("."), paths, extra)
}

/// Does the preprocessed text turn warnings off in a file of our own? The headers of the system (flag 3 of the line
/// marker) do so for themselves; a file of the project that is treated as a system header has its warnings hidden.
fn hides(preprocessed: &str, dir: &std::path::Path, system_dirs: &[PathBuf]) -> bool {
    let mut system = false;
    for l in preprocessed.lines() {
        let l = l.trim();
        if let Some((_, rest)) = l.strip_prefix("# ").and_then(|r| r.split_once('"')) {
            let (file, flags) = rest.split_once('"').unwrap_or((rest, ""));
            system = flags.split_whitespace().any(|f| f == "3");
            if system && !file.starts_with('<') && !crate::place::real(dir.join(file)).is_ok_and(|f| system_dirs.iter().any(|d| f.starts_with(d))) {
                return true;
            }
        } else if !system && l.starts_with("#pragma") && l.contains("diagnostic ignored") && l.contains("-W") {
            return true;
        }
    }
    false
}

/// The folders that the compiler itself looks for headers in, with the processor options of this run.
fn system_dirs(exe: &std::path::Path, cpp: bool, extra: &[&str]) -> Vec<PathBuf> {
    let o = Command::new(exe).args(extra.iter().filter(|a| a.starts_with("-m") || a.starts_with("-std="))).args(["-E", "-v", "-x", if cpp { "c++" } else { "c" }, "-"]).env("LC_ALL", "C").stdin(Stdio::null()).output();
    let said = o.map(|o| String::from_utf8_lossy(&o.stderr).into_owned()).unwrap_or_default();
    said.lines().skip_while(|l| !l.starts_with("#include <...>")).skip(1).take_while(|l| !l.starts_with("End of search list")).filter_map(|l| crate::place::real(l.trim()).ok()).collect()
}

/// The headers of the project that the compiler reads for these files (`-MM` leaves the system's out), made canonical.
pub(crate) fn included(program: &str, dir: &std::path::Path, paths: &[String], extra: &[&str]) -> std::collections::BTreeSet<PathBuf> {
    let Some(exe) = find_on_path(program) else { return Default::default() };
    let mut out = std::collections::BTreeSet::new();
    for p in paths {
        let Ok(o) = Command::new(&exe).current_dir(dir).arg("-MM").args(extra).arg(p).stdin(Stdio::null()).output() else { continue };
        let said = String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n").replace("\\\n", " ").replace("\\ ", "\u{1}");
        out.extend(said.split_whitespace().skip(1).filter_map(|w| crate::place::real(dir.join(w.replace('\u{1}', " "))).ok()));
    }
    out
}

/// Compile each file by itself to nowhere, from the folder `dir`, with `-fanalyzer` when asked.
pub(crate) fn compile(program: &str, analyzer: bool, dir: &std::path::Path, paths: &[String], extra: &[&str]) -> Result<Ran, String> {
    safe_args(extra)?;
    if let Some(p) = paths.iter().find(|p| p.starts_with(['-', '@'])) {
        return Err(format!("{p} is not a file name that goes to a compiler"));
    }
    let Some(exe) = find_on_path(program) else { return Ok(Ran::Open(format!("{program} is not installed (it is not on PATH), so nothing was analysed"))) };
    let (mut all, mut why) = (String::new(), Vec::new());
    let system = system_dirs(&exe, program.ends_with("++"), extra);
    for p in paths {
        if !dir.join(p).is_file() {
            return Err(format!("{p} is not a file"));
        }
        // GCC does not find a file by the long form that Windows gives for a real path.
        let source = crate::place::plain(std::path::Path::new(p));
        let pre = match Command::new(&exe).current_dir(dir).arg("-E").args(extra).arg(&source).stdin(Stdio::null()).output() {
            Ok(o) => o,
            Err(e) => return Ok(Ran::Open(format!("{program} could not be started: {e}"))),
        };
        let off = hides(&String::from_utf8_lossy(&pre.stdout), dir, &system);
        if off && !why.iter().any(|w: &String| w.contains("pragma")) {
            why.push(format!("a pragma in {p} or a header of it turns warnings off, so findings may be hidden"));
        }
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let checks: &[&str] = if analyzer { &["-fanalyzer", "-Wanalyzer-too-complex"] } else { &[] };
        // Twice: as asked for, and optimised, since some warnings (maybe-uninitialized) come only then. The analyser is
        // left out of the second pass: the optimiser takes away some of what it would see.
        for (first, pass) in [(true, checks), (false, &["-O2"][..])] {
            let mut c = Command::new(&exe);
            c.current_dir(dir).args(["-c", "-o", null, "-fdiagnostics-plain-output"]);
            if first {
                c.args(pass).args(extra);
            } else {
                c.args(extra).args(pass);
            }
            let out = match c.arg(&source).env("LC_ALL", "C").stdin(Stdio::null()).output() {
                Ok(o) => o,
                Err(e) => return Ok(Ran::Open(format!("{program} could not be started: {e}"))),
            };
            let se = String::from_utf8_lossy(&out.stderr);
            // The compiler proper speaks of its own options without a place: the option did not do what was asked.
            if let Some(l) = se.lines().find(|l| l.starts_with("cc1") && l.contains(": warning: ")) {
                let l = format!("a warning that was asked for does not apply to {p}: {}", l.trim());
                if !why.contains(&l) {
                    why.push(l);
                }
            }
            all.push_str(&se);
            all.push('\n');
            if !out.status.success() {
                why.push(format!("{p} did not compile, so it was not analysed: {}", se.lines().find(|l| l.contains("error")).unwrap_or("no message").trim()));
                break;
            }
        }
    }
    let mut r = parse_gcc(&all)?;
    // A compile error is no finding of the analyser: the file is Not checked above.
    r.findings.retain(|f| f.severity == "warning");
    if r.findings.iter().any(|f| f.rule == "analyzer-too-complex") {
        why.push("GCC gave up on a function that is too complex for it".into());
        r.findings.retain(|f| f.rule != "analyzer-too-complex");
    }
    r.complete = why.is_empty();
    r.why_incomplete = why.join("; ");
    Ok(Ran::Report(r))
}

/// The options that may go to GCC: where headers are, what is defined, the language, the processor, and warnings to
/// turn on. Everything else is refused, since GCC has options that hide findings, run programs and write files.
pub(crate) fn safe_args(extra: &[&str]) -> Result<(), String> {
    const EXACT: [&str; 13] = ["-mthumb", "-marm", "-ffreestanding", "-fno-common", "-fshort-enums", "-funsigned-char", "-fsigned-char", "-ffunction-sections", "-fdata-sections", "-pthread", "-fno-exceptions", "-fno-rtti", "-nostdinc"];
    const START: [&str; 6] = ["-std=", "-mcpu=", "-mfloat-abi=", "-mfpu=", "-march=", "-mabi="];
    const VALUED: [&str; 5] = ["-I", "-D", "-U", "-isystem", "-include"];
    let mut words = extra.iter();
    while let Some(a) = words.next() {
        if VALUED.contains(a) {
            if words.next().is_some_and(|v| !v.starts_with(['-', '@'])) {
                continue;
            }
            return Err(format!("{a} needs a value after it"));
        }
        let ok = EXACT.contains(a)
            || START.iter().any(|s| a.starts_with(s))
            || ["-I", "-D", "-U"].iter().any(|s| a.starts_with(s))
            || ["-O0", "-O1", "-O2", "-O3", "-Os", "-Og"].contains(a)
            // A level (-Wformat=0, -Wimplicit-fallthrough=0) can turn a warning off, so only -Werror= takes a value.
            || a.strip_prefix("-W").is_some_and(|w| {
                let w = w.strip_prefix("error=").unwrap_or(w);
                !w.is_empty() && !w.starts_with("no-") && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '+')
            });
        if !ok {
            return Err(format!("{a} is not passed to GCC: only -I -D -U -isystem -include -std= -O, processor options and -W warnings are"));
        }
    }
    Ok(())
}

pub struct Input {
    pub source: String,
    pub ran: Ran,
}

/// The words before a lone `--` are for the command; the words after it go to the tool as they are, each one argument.
pub fn split_args(args: &[String]) -> (&[String], &[String]) {
    match args.iter().position(|a| a == "--") {
        Some(i) => (&args[..i], &args[i + 1..]),
        None => (args, &[]),
    }
}

/// A report, from `--report FILE` or from `--run TOOL PATH...`: exactly one of the two. `tool_args` are the words after `--`.
pub fn input(o: &Opts, tool_args: &[String], usage: &str) -> Result<Input, String> {
    let (report, run) = (o.one("report")?, o.one("run")?);
    let format = o.one("format")?;
    match (report, run) {
        (Some(_), Some(_)) => Err(format!("give --report or --run, not both\n\n{usage}")),
        (None, None) => Err(format!("--report FILE or --run TOOL is needed\n\n{usage}")),
        (Some(p), None) => {
            if !o.pos.is_empty() {
                return Err(format!("{} is not read: PATHs go with --run\n\n{usage}", o.pos[0]));
            }
            if !tool_args.is_empty() {
                return Err(format!("the words after -- go to the tool, and a saved report is not run\n\n{usage}"));
            }
            let text = field::read_text(p)?;
            let r = parse(&text, format).map_err(|e| format!("{}: {e}", field::name_of(p)))?;
            Ok(Input { source: field::name_of(p), ran: Ran::Report(r) })
        }
        (None, Some(tool)) => {
            if o.pos.is_empty() {
                return Err(format!("--run needs the PATHs to analyse\n\n{usage}"));
            }
            let extra: Vec<&str> = tool_args.iter().map(String::as_str).collect();
            let r = run_tool(tool, &o.pos, &extra)?;
            Ok(Input { source: format!("{tool} run on {}", o.pos.join(" ")), ran: r })
        }
    }
}

#[cfg(all(test, unix))]
mod path_tests {
    use super::*;

    #[test]
    fn a_tool_is_never_taken_from_a_relative_folder_of_path() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("kernel-find-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let d = crate::place::real(&d).unwrap();
        std::fs::write(d.join("cppcheck"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(d.join("cppcheck"), std::fs::Permissions::from_mode(0o755)).unwrap();
        // The same folder, written from where the test runs.
        let up = crate::place::real(std::env::current_dir().unwrap()).unwrap().components().skip(1).map(|_| "..").collect::<Vec<_>>().join("/");
        let relative = format!("{up}{}", d.display());
        assert!(PathBuf::from(&relative).join("cppcheck").is_file(), "{relative}");
        assert_eq!(find_in(std::ffi::OsStr::new(&relative), "cppcheck"), None);
        assert_eq!(find_in(d.as_os_str(), "cppcheck"), Some(d.join("cppcheck")));
        std::fs::remove_dir_all(d).unwrap();
    }
}

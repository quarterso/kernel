//! A diff held against the team's rules (row 101) and a C++ or Rust tree held against a coding standard (row 104), by the
//! compiler's own findings:
//! `kernel-cli diff-review --repo FOLDER --since REF --classes FILE [-- GCC-OPTION ...]`
//! `kernel-cli standard --lang cpp|rust --repo FOLDER --classes FILE [FILE.cpp ...] [-- G++-OPTION ...]`
//!
//! The classes file is the one of `rule-class`: `RULE mandatory|required|advisory`. A rule named exactly is also turned on
//! in the compiler (`-W RULE`), so that it is checked and not only classed. C: `gcc -fanalyzer`. C++: g++ warnings. Rust:
//! `cargo clippy`, which runs the project's build scripts, so the folder must be trusted in the window.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::field::{self, Line, Out, answer, verdict};
use crate::findings::{self, Finding, Ran};
use crate::rules::{Class, Classes, read_classes};
use crate::walk::{norm, same_path};

pub const DIFF_USAGE: &str = "kernel-cli diff-review --repo FOLDER --since REF --classes FILE [-- GCC-OPTION ...]\n\n  C files changed since REF (commits, staged, not staged and new files) are analysed by gcc -fanalyzer\n\nExit 0 no finding of a mandatory or required rule in the changed lines, 3 there is one, 5 something is not checked, 2 bad input.";
pub const STD_USAGE: &str = "kernel-cli standard --lang cpp|rust --repo FOLDER --classes FILE [FILE.cpp ...] [-- G++-OPTION ...]\n\n  cpp   the files given, or every .cpp .cc .cxx file of the folder, with g++\n  rust  cargo clippy on the whole workspace (the folder must be trusted)\n\nExit 0 compliant, 3 a mandatory or required rule is broken, 5 something is not checked, 2 bad input.";

fn rule_names(c: &Classes) -> Vec<String> {
    // GCC names some findings with a trailing "=" (format=): the option without it turns them on.
    c.exact.keys().map(|r| r.trim_end_matches('=')).filter(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_alphanumeric() || "-_:+".contains(c))).map(str::to_string).collect()
}

/// The mandatory and required rules that nothing turns on: a name the compiler cannot be given, or one with a `*`. That
/// there is no finding says nothing of them.
fn untried(c: &Classes) -> Vec<Line> {
    let names = rule_names(c);
    let exact = c.exact.iter().filter(|(r, class)| **class != Class::Advisory && !names.iter().any(|n| n == r.trim_end_matches('='))).map(|(r, _)| r.clone());
    exact.chain(c.stars.iter().filter(|(_, class)| *class != Class::Advisory).map(|(p, _)| format!("{p}*"))).map(|r| Line::open(&format!("Rule {r}"), "this name cannot be turned on in the compiler, so it was not checked")).collect()
}

/// One finding against the classes: what it says in the report.
fn judge(classes: &Classes, f: &Finding, more: &str) -> Line {
    let what = format!("{} at {}:{}", f.rule, f.file, f.line);
    match classes.of(&f.rule) {
        None => Line::open(&what, format!("the rule has no class. {}", f.message)),
        Some(Class::Advisory) => Line::new(verdict(&what, None, f.message.clone(), None, None, "", answer(true)), format!("advisory{more}")),
        Some(c) => Line::new(verdict(&what, None, f.message.clone(), None, None, "", answer(false)), format!("{}{more}", c.word())),
    }
}

/// Lines of each file that are new or changed since the ref, and the other files that were touched.
fn changed(repo: &Path, since: &str) -> Result<BTreeMap<String, Vec<(usize, usize)>>, String> {
    if since.starts_with('-') || since.is_empty() {
        return Err("--since is a commit, a tag or a branch".into());
    }
    let git = quarter_engine::git::reads(repo);
    let fail = |e: String| format!("{}: git: {e}", repo.display());
    let mut out: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
    let names = git.text(&["diff", "--name-only", "--no-renames", "--diff-filter=d", "--relative", since, "--"]).map_err(fail)?;
    for name in names.lines().filter(|l| !l.is_empty()) {
        let d = git.text(&["diff", "--unified=0", "--no-color", "--no-ext-diff", "--no-renames", "--relative", since, "--", name]).map_err(fail)?;
        let ranges = out.entry(name.to_string()).or_default();
        for h in d.lines().filter(|l| l.starts_with("@@")) {
            let Some(new) = h.split(' ').find_map(|w| w.strip_prefix('+')) else { continue };
            let (a, n) = new.split_once(',').unwrap_or((new, "1"));
            let (Ok(a), Ok(n)) = (a.parse::<usize>(), n.parse::<usize>()) else { continue };
            // A hunk that only takes lines out stands between two lines: both count as changed.
            ranges.push(if n == 0 { (a, a + 1) } else { (a, a + n - 1) });
        }
    }
    let new = git.text(&["ls-files", "--others", "--exclude-standard"]).map_err(fail)?;
    for name in new.lines().filter(|l| !l.is_empty()) {
        out.insert(name.to_string(), vec![(1, usize::MAX)]);
    }
    Ok(out)
}

pub fn diff_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(diff(args))
}

fn diff(args: &[String]) -> Result<(String, i32), String> {
    let (own, tool) = findings::split_args(args);
    let o = field::opts(own, &["repo", "since", "classes"], &["json"], DIFF_USAGE)?;
    o.files(0, DIFF_USAGE)?;
    let repo = Path::new(o.need("repo", DIFF_USAGE)?);
    let classes = read_classes(o.need("classes", DIFF_USAGE)?)?;
    let files = changed(repo, o.need("since", DIFF_USAGE)?)?;
    let c_files: Vec<String> = files.keys().filter(|f| f.to_lowercase().ends_with(".c") && repo.join(f).is_file()).cloned().collect();
    let mut lines = vec![];
    for f in files.keys().filter(|f| [".cpp", ".cc", ".cxx", ".rs", ".s", ".ino", ".py", ".hpp", ".hh", ".hxx"].iter().any(|x| f.to_lowercase().ends_with(x))) {
        lines.push(Line::open(f, "changed, and only C is analysed by this command"));
    }
    let mut facts = vec![("files changed".to_string(), files.len().to_string()), ("C files analysed".into(), c_files.len().to_string())];
    let mut outside = 0;
    if c_files.is_empty() {
        lines.push(Line::open("Analysis", "no changed C file to analyse"));
    } else {
        // -Wformat-security and the other format rules do nothing without -Wformat.
        let mut extra: Vec<String> = vec!["-Wformat".into()];
        extra.extend(tool.to_vec());
        extra.extend(rule_names(&classes).iter().map(|r| format!("-W{r}")));
        let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
        match findings::compile("gcc", true, repo, &c_files, &extra)? {
            Ran::Open(why) => lines.push(Line::open("Analysis", why)),
            Ran::Report(r) => {
                if !r.complete {
                    lines.push(Line::open("Analysis", r.why_incomplete.clone()));
                }
                for f in &r.findings {
                    let hit = files.iter().find(|(n, _)| same_path(n, &f.file));
                    match hit {
                        Some((_, ranges)) if ranges.iter().any(|(a, b)| f.line >= *a && f.line <= *b) => lines.push(judge(&classes, f, ", in a changed line")),
                        Some(_) => {
                            outside += 1;
                            lines.push(Line::open(&format!("{} at {}:{}", f.rule, f.file, f.line), format!("in a changed file, outside the changed lines: the change may have caused it. {}", f.message)));
                        }
                        // A header: it counts when the header was changed.
                        None => outside += 1,
                    }
                }
                let headers: BTreeSet<&String> = files.keys().filter(|f| f.to_lowercase().ends_with(".h")).collect();
                for h in headers {
                    lines.push(Line::open(h, "a changed header: it is analysed only as far as the changed C files include it"));
                }
            }
        }
    }
    lines.extend(untried(&classes));
    if lines.is_empty() {
        lines.push(Line::new(verdict("Changed lines", None, "no finding".into(), None, None, "", answer(true)), ""));
    }
    facts.push(("findings outside the changed lines".into(), outside.to_string()));
    let out = Out { title: "Diff against the rules".into(), head: vec![], facts, lines, notes: vec!["gcc's warnings and analyser, in one configuration (your -D and -I); it is not MISRA".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

/// cargo clippy's findings, one for each place and lint.
fn clippy(repo: &Path, rules: &[String]) -> Result<Ran, String> {
    let mut c = Command::new("cargo");
    c.current_dir(repo).args(["clippy", "--workspace", "--all-targets", "--message-format=json", "--"]);
    for r in rules {
        c.arg("-W").arg(r);
    }
    let out = match c.stdin(Stdio::null()).output() {
        Ok(o) => o,
        Err(e) => return Ok(Ran::Open(format!("cargo could not be started: {e}"))),
    };
    let mut found: Vec<Finding> = vec![];
    let mut finished = false;
    let mut unknown: Vec<String> = vec![];
    for l in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        if v["reason"] == "build-finished" {
            finished = v["success"] == true;
        }
        let m = &v["message"];
        // A lint that the tool does not know (a typing error, or one that was removed) has no place in the source.
        let said = m["message"].as_str().unwrap_or("");
        if v["reason"] == "compiler-message" && (matches!(m["code"]["code"].as_str(), Some("unknown_lints" | "renamed_and_removed_lints" | "E0602")) || said.starts_with("unknown lint")) && !unknown.iter().any(|u| u == said) {
            unknown.push(said.to_string());
        }
        if v["reason"] != "compiler-message" || !matches!(m["level"].as_str(), Some("warning" | "error")) {
            continue;
        }
        let Some(span) = m["spans"].as_array().and_then(|s| s.iter().find(|s| s["is_primary"] == true)) else { continue };
        let f = Finding { rule: m["code"]["code"].as_str().unwrap_or("(none)").to_string(), file: crate::place::shown(Path::new(span["file_name"].as_str().unwrap_or(""))), line: span["line_start"].as_u64().unwrap_or(0) as usize, message: m["message"].as_str().unwrap_or("").to_string(), severity: m["level"].as_str().unwrap_or("").to_string() };
        if !found.iter().any(|g| g.rule == f.rule && g.file == f.file && g.line == f.line) {
            found.push(f);
        }
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    unknown.extend(stderr.lines().filter(|l| l.contains("unknown lint")).map(str::to_string));
    if !unknown.is_empty() {
        let why = format!("a rule was not checked: {}", unknown.join("; "));
        return Ok(Ran::Report(findings::Report { tool: "cargo clippy".into(), findings: found, complete: false, why_incomplete: why }));
    }
    let why = if out.status.success() && finished { String::new() } else { format!("cargo clippy did not finish: {}", String::from_utf8_lossy(&out.stderr).lines().find(|l| l.starts_with("error")).unwrap_or("no message")) };
    Ok(Ran::Report(findings::Report { tool: "cargo clippy".into(), findings: found, complete: why.is_empty(), why_incomplete: why }))
}

pub fn std_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(standard(args))
}

fn standard(args: &[String]) -> Result<(String, i32), String> {
    let (own, tool) = findings::split_args(args);
    let o = field::opts(own, &["lang", "repo", "classes"], &["json"], STD_USAGE)?;
    let repo = Path::new(o.need("repo", STD_USAGE)?);
    if !repo.is_dir() {
        return Err(format!("{} is not a folder", repo.display()));
    }
    let classes = read_classes(o.need("classes", STD_USAGE)?)?;
    let names = rule_names(&classes);
    let lang = o.need("lang", STD_USAGE)?;
    let cpp = |p: &str| [".cpp", ".cc", ".cxx"].iter().any(|x| p.to_lowercase().ends_with(x));
    let all = crate::walk::walk(&[repo.to_string_lossy().into_owned()], &["target", "build", "build-host", ".git", "node_modules"], None)?;
    let files: Vec<String> = all.files.iter().map(|p| norm(&p.to_string_lossy())).collect();
    let mut lines = vec![];
    for p in all.problems.iter().chain(&all.links) {
        lines.push(Line::open(p, "not looked through, so a file may be missing from the check"));
    }
    let ran = match lang {
        "rust" => {
            if !o.pos.is_empty() || !tool.is_empty() {
                return Err(format!("--lang rust takes the whole workspace: no files and no options\n\n{STD_USAGE}"));
            }
            crate::run_task::trusted(&std::path::absolute(repo).map_err(|e| e.to_string())?)?;
            let allows = files.iter().filter(|f| f.ends_with(".rs") && std::fs::read_to_string(f).is_ok_and(|t| t.contains("allow(") || t.contains("expect("))).count();
            if allows > 0 {
                lines.push(Line::open("Suppressions", format!("{allows} source files hold allow( or expect( : a rule may be turned off there without a record")));
            }
            clippy(repo, &names)?
        }
        "cpp" => {
            let targets: Vec<String> = if o.pos.is_empty() {
                let top = norm(&repo.to_string_lossy());
                files.iter().filter(|f| cpp(f)).map(|f| f.strip_prefix(&top).map_or(f.clone(), |r| r.trim_start_matches('/').to_string())).collect()
            } else {
                o.pos.clone()
            };
            if targets.is_empty() {
                return Err("there is no C++ file to check".into());
            }
            let mut extra: Vec<String> = vec!["-Wall".into(), "-Wextra".into()];
            extra.extend(tool.to_vec());
            extra.extend(names.iter().map(|r| format!("-W{r}")));
            let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
            let read = findings::included("g++", repo, &targets, &extra);
            let header = |p: &&String| [".h", ".hpp", ".hh", ".hxx"].iter().any(|x| p.to_lowercase().ends_with(x));
            for h in files.iter().filter(header).filter(|h| crate::place::real(h).map_or(true, |c| !read.contains(&c))) {
                lines.push(Line::open(h, "no checked file includes this header, so nothing in it was checked"));
            }
            findings::compile("g++", false, repo, &targets, &extra)?
        }
        l => return Err(format!("--lang {l}: write cpp or rust")),
    };
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    match ran {
        Ran::Open(why) => lines.push(Line::open("Analysis", why)),
        Ran::Report(r) => {
            if !r.complete {
                lines.push(Line::open("Analysis", r.why_incomplete.clone()));
            }
            for f in &r.findings {
                *count.entry(classes.of(&f.rule).map_or("no class", Class::word).to_string()).or_insert(0) += 1;
                lines.push(judge(&classes, f, ""));
            }
        }
    }
    lines.extend(untried(&classes));
    if lines.is_empty() {
        lines.push(Line::new(verdict("Standard", None, format!("no finding; {} rules turned on", names.len()), None, None, "", answer(true)), ""));
    }
    let facts = count.iter().map(|(k, v)| (format!("findings, {k}"), v.to_string())).collect();
    let out = Out { title: format!("Coding standard, {lang}"), head: vec![], facts, lines, notes: vec!["only rules that the compiler or clippy can check are checked; a rule of your standard that is not in the classes file as one of their names is not".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

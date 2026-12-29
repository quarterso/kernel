//! What an agent did, from its own session log and the repository:
//! `kernel-cli agent-changes --repo FOLDER --session LOG.jsonl [--since REF]` (row 117): every file that the edit tools
//! wrote, every shell command, and the changes in the tree that no edit tool made. `--out CHANGES.diff` writes every line that
//! changed, new files too, into a new file; a file that has no lines to show is named.
//! `kernel-cli agent-proof` with the same options (row 94): for each code file, whether a test of its language ran after
//! the last edit and ended without error. That is what was shown, not that the code is right. What the agent wrote about
//! tests ("all tests pass") is held against the log too: without a passing run after its last edit the claim is open.
//! A pass is Not checked when a limit was loosened, or a test was skipped, taken out or left with fewer checks, since the
//! commit before (`agent_weaker`). A changed limit whose way the text does not tell is said beside the pass.
//!
//! The log is Claude Code's JSONL (~/.claude/projects/...). Logs of other agents are not read. What is read of a shell command:
//! `is_error` and `content` (what it printed, a text or a list of texts) of its `tool_result`, and beside it, where they are
//! there, `backgroundTaskId` and `interrupted` of `toolUseResult`. What each command is stands in `agent_tests`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::agent_tests::{self, Counts, End, Kind};
use crate::agent_weaker::{self, Weak};
use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli agent-changes|agent-proof --repo FOLDER --session LOG.jsonl [--since REF] [--out CHANGES.diff] [--json]\n\n  --session  Claude Code's log of the session\n  --since    also the changes committed since REF\n  --out      agent-changes: every changed line, in a new file\n\nExit 0 nothing left open, 3 a file was not tested or its last test failed, 5 something is not checked, 2 bad input.";

struct Call {
    name: String,
    file: String,
    command: String,
    /// The folder the session was in at this call; empty when the log does not say.
    cwd: String,
    /// None until the result is in the log.
    failed: Option<bool>,
    /// What a shell command printed, as far as the log holds it.
    output: Option<String>,
    /// Why the result in the log is not how the command ended.
    unended: Option<&'static str>,
}

/// What a tool result says: a text, or a list of parts of which some are text.
fn printed(content: &Value) -> Option<String> {
    match content {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => Some(parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n")),
        _ => None,
    }
}

/// A command that went on in the background, was stopped, or was not allowed to run has a result in the log too.
fn unended(result: &Value, output: &str) -> Option<&'static str> {
    const BEHIND: [&str; 3] = ["Command running in background with ID", "Command was moved to the background", "Command did not complete within its"];
    const REFUSED: [&str; 5] = ["Permission to use Bash", "Permission for this command was denied", "PreToolUse:", "<tool_use_error>", "The user doesn't want to proceed"];
    if result["backgroundTaskId"].is_string() || BEHIND.iter().any(|b| output.starts_with(b)) {
        Some("it went on in the background, and how it ended is not in its result")
    } else if result["interrupted"] == true || output.starts_with("[Tool call interrupted") || output.starts_with("[Request interrupted") {
        Some("it was stopped before its end")
    } else if output.lines().take(2).any(|l| l.starts_with("Command timed out after")) {
        // The first line is "Exit code 143".
        Some("it was stopped at the time limit, before its end")
    } else if REFUSED.iter().any(|r| output.starts_with(r)) {
        Some("it was not allowed to run")
    } else {
        None
    }
}

struct Log {
    calls: Vec<Call>,
    /// What the agent wrote to the person, each with the number of calls before it.
    words: Vec<(usize, String)>,
    broken: Option<String>,
}

fn read_log(path: &str) -> Result<Log, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let mut calls: Vec<Call> = vec![];
    let mut words: Vec<(usize, String)> = vec![];
    let mut ids: BTreeMap<String, usize> = BTreeMap::new();
    let mut broken = (!text.ends_with('\n')).then(|| "the last line has no line end: the log may be cut".to_string());
    for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            broken = Some(format!("line {} is not JSON", n + 1));
            continue;
        };
        for p in v["message"]["content"].as_array().into_iter().flatten() {
            match p["type"].as_str() {
                Some("tool_use") => {
                    let i = &p["input"];
                    let text = |k: &str| i[k].as_str().unwrap_or("").to_string();
                    let file = if text("file_path").is_empty() { text("notebook_path") } else { text("file_path") };
                    ids.insert(p["id"].as_str().unwrap_or("").to_string(), calls.len());
                    calls.push(Call { name: p["name"].as_str().unwrap_or("").to_string(), file, command: text("command"), cwd: v["cwd"].as_str().unwrap_or("").to_string(), failed: None, output: None, unended: (i["run_in_background"] == true).then_some("it ran in the background, and how it ended is not in its result") });
                }
                Some("text") if v["type"] == "assistant" => words.push((calls.len(), p["text"].as_str().unwrap_or("").to_string())),
                Some("tool_result") => {
                    if let Some(i) = p["tool_use_id"].as_str().and_then(|id| ids.get(id)) {
                        let c = &mut calls[*i];
                        c.failed = Some(p["is_error"] == true);
                        if c.name == "Bash" {
                            c.output = printed(&p["content"]);
                            c.unended = c.unended.or_else(|| unended(&v["toolUseResult"], c.output.as_deref().unwrap_or("")));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if calls.is_empty() {
        return Err(format!("{path}: no tool call: this is not a Claude Code session that did anything"));
    }
    Ok(Log { calls, words, broken })
}

fn edit(c: &Call) -> bool {
    ["Edit", "Write", "MultiEdit", "NotebookEdit"].contains(&c.name.as_str()) && !c.file.is_empty()
}

/// How a run of this call ended.
fn ended(c: &Call, run: &agent_tests::Run) -> End {
    match c.unended {
        Some(why) => End::Open(why.to_string()),
        None => run.end(c.failed, c.output.as_deref()),
    }
}

/// A part of a shell command that is known to only read, or to keep what is there as it is.
pub(crate) fn only_reads(part: &str) -> bool {
    let words: Vec<&str> = part.split_whitespace().collect();
    match words.as_slice() {
        ["cd" | "ls" | "cat" | "head" | "tail" | "grep" | "rg" | "wc" | "pwd" | "echo" | "which" | "true" | "sleep", ..] => true,
        ["find", rest @ ..] => !rest.iter().any(|w| matches!(*w, "-delete" | "-exec" | "-execdir" | "-ok") || w.starts_with("-fprint")),
        ["git", "status" | "diff" | "log" | "show" | "add" | "commit" | "push", rest @ ..] => !rest.iter().any(|w| w.starts_with("--output")),
        _ => false,
    }
}

/// Whether a call may have written files that no edit tool shows: a helper agent, or a shell command that does more than to
/// test, build, flash and read.
fn may_write(c: &Call) -> bool {
    match c.name.as_str() {
        "Agent" | "Task" => true,
        "Bash" => {
            if agent_tests::changes_nothing(&c.command) {
                return false;
            }
            let s = c.command.replace("2>&1", " ").replace("2>/dev/null", " ").replace(">/dev/null", " ").replace("> /dev/null", " ");
            s.contains(['>', '`']) || s.contains("$(") || s.split([';', '|', '&', '\n']).map(str::trim).filter(|p| !p.is_empty()).any(|p| !only_reads(p))
        }
        _ => false,
    }
}

/// Whether a shell command takes changes out of the tree: a commit, a stash, or one that makes commits.
fn commits(command: &str) -> bool {
    command.split([';', '|', '&', '\n']).any(|part| {
        let mut words = part.split_whitespace().skip_while(|w| *w != "git").skip(1);
        while let Some(w) = words.next() {
            if w == "-C" || w == "-c" {
                words.next();
            } else if !w.starts_with('-') {
                return ["commit", "stash", "merge", "rebase", "cherry-pick", "revert", "am", "pull"].contains(&w);
            }
        }
        false
    })
}

/// The sentence in which the agent says that tests pass, if there is one. One with "not", "if" or the like is no claim.
fn claim(text: &str) -> Option<&str> {
    const SAYS: [&str; 10] = ["tests pass", "test passes", "test passed", "tests are passing", "tests are green", "tests all pass", "tests now pass", "suite passes", "tests succeed", "tests ran without"];
    const NOT: [&str; 12] = ["not", "n't", "if", "once", "until", "when", "should", "whether", "make", "ensure", "will", "before"];
    text.split(['.', '\n', '!', ';']).map(str::trim).find(|s| {
        let low = s.to_lowercase();
        SAYS.iter().any(|x| low.contains(x)) && !low.split(|c: char| !(c.is_alphanumeric() || c == '\'')).any(|w| NOT.iter().any(|n| w == *n || *n == "n't" && w.ends_with(n)))
    })
}

/// The claims about tests that the log does not bear out. Between the last edit before the claim and the claim a run of tests
/// has to end without error, no test command may have failed when it was last run, and "all" needs a run that was not narrowed.
fn unshown(log: &Log, repo: &Path) -> Vec<Line> {
    let mut out = vec![];
    for (at, text) in &log.words {
        let Some(said) = claim(text) else { continue };
        let before = &log.calls[..*at];
        let from = before.iter().rposition(edit).map_or(0, |i| i + 1);
        // Each test command with how it ended when it was last run, and whether it was a whole run.
        let mut last: BTreeMap<String, (bool, bool)> = BTreeMap::new();
        for c in before[from..].iter().filter(|c| c.name == "Bash") {
            for run in agent_tests::runs(&c.command, repo, &c.cwd).into_iter().filter(|r| matches!(r.kind, Kind::Test | Kind::Narrow)) {
                let end = ended(c, &run);
                if !matches!(end, End::Open(_)) {
                    last.insert(run.key, (end == End::Failed, run.kind == Kind::Test));
                }
            }
        }
        let every = said.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "all" | "every" | "suite"));
        let why = if !last.values().any(|(failed, _)| !failed) {
            "no test run that ended without error stands between its last edit and these words"
        } else if last.values().any(|(failed, _)| *failed) {
            "a test run after its last edit failed, and was not run again"
        } else if every && !last.values().any(|(_, whole)| *whole) {
            "only a part of the tests ran after its last edit"
        } else {
            continue;
        };
        out.push(Line::open("What the agent said", format!("\"{said}\", and {why}")));
    }
    out
}

/// Without `--since` only what is not committed is looked at, so a commit in the session hides what it took.
fn committed(log: &Log, since: bool) -> Option<Line> {
    let c = log.calls.iter().find(|c| !since && c.name == "Bash" && commits(&c.command))?;
    Some(Line::open("Commits", format!("`{}` ran in the session: what it took is not in the tree now; give --since with the commit that the session began at", c.command.replace('\n', " "))))
}

/// The path of a file in the repository, or None when it is outside.
fn inside(repo: &Path, file: &str) -> Option<String> {
    let p = Path::new(file);
    // An agent writes one path in many ways on Windows, and Git in another one.
    let rel = if p.is_absolute() { crate::place::below(repo, p)? } else { file.to_string() };
    (!Path::new(&rel).components().any(|c| c == std::path::Component::ParentDir)).then(|| rel.replace('\\', "/"))
}

fn tree(repo: &Path, since: Option<&str>) -> Result<Vec<String>, String> {
    let git = quarter_engine::git::reads(repo);
    let since = since.unwrap_or("HEAD");
    if since.starts_with('-') {
        return Err("--since is a commit, a tag or a branch".into());
    }
    let fail = |e: String| format!("{}: git: {e}", repo.display());
    let mut v: Vec<String> = git.text(&["diff", "--name-only", "--no-renames", "--relative", since, "--"]).map_err(fail)?.lines().map(str::to_string).collect();
    v.extend(git.text(&["ls-files", "--others", "--exclude-standard"]).map_err(fail)?.lines().map(str::to_string));
    v.retain(|l| !l.is_empty());
    v.sort();
    v.dedup();
    Ok(v)
}

/// Every changed line as one text, how many were added and taken out in each file, and the files with no lines to show.
fn every_line(repo: &Path, since: Option<&str>, changed: &[String]) -> Result<(String, Vec<String>, Vec<Line>), String> {
    let git = quarter_engine::git::reads(repo);
    let new = git.text(&["ls-files", "--others", "--exclude-standard"])?;
    let (mut all, mut counts, mut open) = (String::new(), vec![], vec![]);
    for f in changed {
        let text = if new.lines().any(|n| n == f) {
            let at = repo.join(f);
            let link = at.symlink_metadata().map_err(|e| format!("{f}: {e}"))?.file_type().is_symlink();
            match std::fs::read(&at).ok().filter(|b| !link && b.len() < 16 * 1024 * 1024).and_then(|b| String::from_utf8(b).ok()) {
                Some(t) if t.is_empty() => format!("--- /dev/null\n+++ b/{f}\n(a new empty file)\n"),
                Some(t) => {
                    let mut d = format!("--- /dev/null\n+++ b/{f}\n@@ -0,0 +1,{} @@\n", t.lines().count());
                    // With the "\r" of a line, and the sign that Git has for a last line without an end.
                    t.split_inclusive('\n').for_each(|l| d += &format!("+{l}"));
                    if !t.ends_with('\n') {
                        d += "\n\\ No newline at end of file\n";
                    }
                    d
                }
                None => String::new(),
            }
        } else {
            git.text(&["diff", "--no-renames", "--relative", since.unwrap_or("HEAD"), "--", f.as_str()])?
        };
        if text.is_empty() || text.contains("\nBinary files ") {
            open.push(Line::open(f, "changed, and it has no lines to show: it is not text, too large, or a link"));
        }
        // The lines of the head ("+++ b/x") stand before the first hunk.
        let body = text.find("\n@@").map_or("", |i| &text[i..]);
        let n = |sign: char| body.lines().filter(|l| l.starts_with(sign)).count();
        counts.push(format!("Lines: {f} +{} -{}", n('+'), n('-')));
        all += &text;
    }
    Ok((all, counts, open))
}

/// The project, the log, what changed, whether `--json` and whether `--since` was given.
fn open(args: &[String]) -> Result<(PathBuf, Log, Vec<String>, bool, bool), String> {
    let o = field::opts(args, &["repo", "session", "since", "out"], &["json"], USAGE)?;
    o.files(0, USAGE)?;
    let repo = std::path::absolute(o.need("repo", USAGE)?).map_err(|e| e.to_string())?;
    let log = read_log(o.need("session", USAGE)?)?;
    let since = o.one("since")?;
    let changed = tree(&repo, since)?;
    Ok((repo, log, changed, o.flag("json"), since.is_some()))
}

pub fn changes_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(changes(args))
}

fn changes(args: &[String]) -> Result<(String, i32), String> {
    let (repo, log, changed, json, since) = open(args)?;
    let mut by_tool: BTreeMap<String, usize> = BTreeMap::new();
    let mut outside = vec![];
    for c in log.calls.iter().filter(|c| edit(c) && c.failed != Some(true)) {
        match inside(&repo, &c.file) {
            Some(f) => *by_tool.entry(f).or_insert(0) += 1,
            None => outside.push(c.file.clone()),
        }
    }
    let mut head: Vec<String> = by_tool.iter().map(|(f, n)| format!("Edited: {f} ({n} times){}", if changed.contains(f) { "" } else { ", now the same as before, or committed" })).collect();
    head.extend(log.calls.iter().filter(|c| c.name == "Bash").map(|c| format!("Ran{}: {}", if c.failed == Some(true) { " (failed)" } else { "" }, c.command.replace('\n', " "))));
    let mut lines = vec![];
    let o = field::opts(args, &["repo", "session", "since", "out"], &["json"], USAGE)?;
    if let Some(out) = o.one("out")? {
        let (text, counts, unseen) = every_line(&repo, o.one("since")?, &changed)?;
        crate::sheet::write_new(Path::new(out), text.as_bytes())?;
        head.extend(counts);
        head.push(format!("Every changed line is in {out}."));
        lines.extend(unseen);
    }
    for f in changed.iter().filter(|f| !by_tool.contains_key(*f)) {
        lines.push(Line::open(f, "changed in the tree, and no edit tool of this session wrote it: a shell command, a helper agent or a person did"));
    }
    for f in by_tool.keys() {
        let name = Path::new(f).file_name().map_or_else(|| f.clone(), |n| n.to_string_lossy().into_owned());
        if let Some(c) = log.calls.iter().find(|c| c.name == "Bash" && c.command.contains(&name) && may_write(c)) {
            lines.push(Line::open(f, format!("a shell command of this session names it and may have written it: `{}`", c.command.replace('\n', " "))));
        }
    }
    lines.extend(committed(&log, since));
    for f in outside {
        lines.push(Line::open(&f, "written outside the project"));
    }
    for c in log.calls.iter().filter(|c| ["Agent", "Task"].contains(&c.name.as_str())).take(1) {
        lines.push(Line::open(&c.name, "helper agents ran: their edits are in logs of their own"));
    }
    if let Some(b) = log.broken {
        lines.push(Line::open("Log", b));
    }
    if lines.is_empty() {
        lines.push(Line::new(verdict("Changes", None, format!("every change in the tree was made by an edit tool; {} files edited", by_tool.len()), None, None, "", answer(true)), ""));
    }
    let out = Out { title: "Every change the agent made".into(), head, facts: vec![("changed in the tree".into(), changed.len().to_string())], lines, notes: vec!["what a shell command wrote is seen only as a change in the tree".into()], differs: false };
    Ok(field::finish(&out, json))
}

pub fn proof_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(proof(args))
}

/// One run of a test, a build or a flash after the last edit of a file.
struct Ran<'a> {
    kind: Kind,
    at: usize,
    command: String,
    call: &'a Call,
    end: End,
    /// It ran the program that an earlier build left.
    prebuilt: bool,
    /// The run without its pipe.
    key: String,
    counts: Option<Counts>,
}

fn known(r: &Ran) -> bool {
    !matches!(r.end, End::Open(_))
}

/// The last of the runs that is one of these.
fn newest<'r, 'a>(runs: &'r [Ran<'a>], want: impl Fn(&Ran) -> bool) -> Option<&'r Ran<'a>> {
    runs.iter().rev().find(|r| want(r))
}

/// Whether the same run counted fewer skipped tests earlier in the session, and passed more of them. When it had a failure
/// and passed as many, the test that failed may be the one that is skipped now.
fn skips_more(r: &Ran, now: &Counts, calls: &[Call], repo: &Path) -> bool {
    calls[..r.at].iter().filter(|c| c.name == "Bash").any(|c| {
        agent_tests::runs(&c.command, repo, &c.cwd).iter().filter(|x| x.key == r.key).filter_map(|x| x.counts(c.output.as_deref())).any(|was| now.skipped > was.skipped && (was.passed > now.passed || was.bad && was.passed == now.passed))
    })
}

/// What the calls after the last edit of a file, the one with the number `last`, show about it. `weak` is what asks for less
/// than before, and a pass does not stand beside it.
fn shown(f: &str, ext: &str, calls: &[Call], last: usize, repo: &Path, weak: &[Weak]) -> Line {
    let mut runs: Vec<Ran> = vec![];
    for (at, call) in calls.iter().enumerate().skip(last + 1).filter(|(_, c)| c.name == "Bash") {
        for run in agent_tests::runs(&call.command, repo, &call.cwd).into_iter().filter(|r| r.exts.contains(&ext)) {
            runs.push(Ran { kind: run.kind, at, command: call.command.trim().replace('\n', " "), call, end: ended(call, &run), prebuilt: run.prebuilt, counts: run.counts(call.output.as_deref()), key: run.key });
        }
    }
    let held = |ok: bool, found: String| Line::new(verdict(f, None, found, None, None, "", answer(ok)), "");
    // A part that failed after the whole had passed is a failure too.
    if let Some(r) = newest(&runs, |r| matches!(r.kind, Kind::Test | Kind::Narrow) && known(r)).filter(|r| r.end == End::Failed) {
        return held(false, format!("`{}` ran after the last edit and failed", r.command));
    }
    // A later run with an ending that nobody can see takes nothing from an earlier pass, unless its line ended with an error.
    if let Some(r) = newest(&runs, |r| r.kind == Kind::Test && (known(r) || r.call.failed == Some(true) && r.call.unended.is_none())).or_else(|| newest(&runs, |r| r.kind == Kind::Test)) {
        let how = match &r.end {
            End::Failed => return held(false, format!("`{}` ran after the last edit and failed", r.command)),
            End::Open(why) => return Line::open(f, format!("`{}` was started after the last edit, but {why}", r.command)),
            End::Passed(None) => "ended without error".to_string(),
            End::Passed(Some(count)) => format!("its output says that {count} passed. This was read from the output, since the exit code is not the test's own"),
        };
        let built = runs.iter().take_while(|x| !std::ptr::eq(*x, r)).filter(|x| matches!(x.kind, Kind::Build | Kind::Flash)).last();
        if let Some(b) = built.filter(|b| r.prebuilt && b.kind == Kind::Build && b.end == End::Failed) {
            return Line::open(f, format!("`{}` passed, but the build before it (`{}`) failed. It may have tested the old program", r.command, b.command));
        }
        let old = if r.prebuilt && built.is_none() { ". Kernel saw no build between the edit and this run, so the program may be the old one" } else { "" };
        return match calls[r.at + 1..].iter().find(|x| may_write(x)) {
            Some(x) => Line::open(f, format!("`{}` passed, and then {} ran that may have changed the file", r.command, if x.name == "Bash" { format!("`{}`", x.command.replace('\n', " ")) } else { "a helper agent".to_string() })),
            None => {
                let ran = format!("`{}` ran after the last edit and {how}", r.command);
                let left = r.counts.as_ref().filter(|c| c.skipped > 0);
                if let Some(why) = agent_weaker::why(weak, f, ext, r.counts.as_ref().is_some_and(|c| c.sure && c.skipped == 0)) {
                    Line::open(f, format!("{ran}, but {why}"))
                } else if left.is_some_and(|c| skips_more(r, c, calls, repo)) {
                    Line::open(f, format!("{ran}, but it skipped more tests than the same run did earlier in the session"))
                } else {
                    // A test that was skipped before the session too is no fault of it, and a person has to know of it.
                    let left = left.map_or(String::new(), |c| format!(". Its output counts {} skipped test{}", c.skipped, if c.skipped == 1 { "" } else { "s" }));
                    let look = agent_weaker::remarks(weak, f).map_or(String::new(), |w| format!(". Look at this yourself: {w}"));
                    held(true, format!("{ran}{left}{old}{look}"))
                }
            }
        };
    }
    if let Some(r) = newest(&runs, |r| r.kind == Kind::Narrow) {
        return match &r.end {
            End::Open(why) => Line::open(f, format!("only a narrowed run (`{}`) was started, and {why}", r.command)),
            _ => Line::open(f, format!("only a narrowed run (`{}`): it may not reach this file", r.command)),
        };
    }
    if let Some(c) = calls[last + 1..].iter().rev().find(|c| c.name == "Bash" && agent_tests::names_test(&c.command, ext)) {
        return Line::open(f, format!("`{}` names a test, but Kernel cannot tell from this line what ran and how it ended. Run the test on a line of its own", c.command.trim().replace('\n', " ")));
    }
    if let Some(r) = newest(&runs, |r| matches!(r.end, End::Passed(_))) {
        return Line::open(
            f,
            match r.kind {
                Kind::Build => format!("built (`{}`), not tested", r.command),
                Kind::Flash => format!("flashed (`{}`), not tested", r.command),
                Kind::Away => format!("`{}` ran outside the project: it shows nothing about this file", r.command),
                _ => format!("`{}` ran, and it is no test", r.command),
            },
        );
    }
    if let Some(r) = newest(&runs, |r| r.kind != Kind::Away) {
        return match r.end {
            End::Failed => held(false, format!("`{}` ran after the last edit and failed, and no test ran", r.command)),
            _ => Line::open(f, format!("`{}` was started after the last edit, and the log does not show how it ended. No test ran", r.command)),
        };
    }
    if !["rs", "py", "go", "js", "ts", "tsx", "jsx", "c", "h", "cpp", "hpp", "cc", "cxx", "s", "ino"].contains(&ext) {
        return Line::open(f, "not code that a test run shows anything about");
    }
    held(false, "no test or build of its language ran by itself after the last edit".to_string())
}

fn proof(args: &[String]) -> Result<(String, i32), String> {
    if args.iter().any(|a| a == "--out") {
        return Err("--out belongs to agent-changes".into());
    }
    let (repo, log, changed, json, since) = open(args)?;
    let mut files: BTreeMap<String, usize> = BTreeMap::new();
    for (i, c) in log.calls.iter().enumerate().filter(|(_, c)| edit(c) && c.failed != Some(true)) {
        if let Some(f) = inside(&repo, &c.file) {
            files.insert(f, i);
        }
    }
    let mut lines = vec![];
    let o = field::opts(args, &["repo", "session", "since", "out"], &["json"], USAGE)?;
    let weak = agent_weaker::find(&repo, o.one("since")?, &changed).unwrap_or_else(|why| {
        lines.push(Line::open("Tests and limits of before", why));
        vec![]
    });
    for f in changed.iter().filter(|f| !files.contains_key(*f)) {
        lines.push(Line::open(f, "changed, but not by an edit tool: when it changed is not known, so nothing is shown for it"));
    }
    for (f, last) in &files {
        let ext = Path::new(f).extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
        lines.push(shown(f, &ext, &log.calls, *last, &repo, &weak));
    }
    lines.extend(unshown(&log, &repo));
    lines.extend(committed(&log, since));
    if let Some(b) = log.broken {
        lines.push(Line::open("Log", b));
    }
    if lines.is_empty() {
        lines.push(Line::open("Proof", "the session edited no file"));
    }
    let out = Out { title: "What the agent showed, and did not".into(), head: vec![], facts: vec![("files edited".into(), files.len().to_string())], lines, notes: vec!["a passing run shows that the tests it holds passed, not that a file is tested by them. Limits and tests are held against the commit before by their text, so not every way to ask for less is seen".into()], differs: false };
    Ok(field::finish(&out, json))
}

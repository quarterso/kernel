//! Work in C: builds whose errors are told in plain words, and memory checks by one button. The reading of
//! compilers and checkers lives in `quarter-cdev`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, Div, FontWeight, Role, SharedString, div, prelude::*, px};
use kernel::code_now::{self, Code};
use quarter_cdev::build::{self, BuildRequest, BuildResult, Severity};
use quarter_cdev::make;
use quarter_cdev::memory::{self, MemReport, Program};
use quarter_compat::{Task, TaskGroup, TaskSource};
use quarter_kit::FollowsFocus;
use quarter_kit::{Kind, button, c, icon};

use crate::state::{Kernel, Project};
use crate::workspace::Below;

pub enum Work {
    Building(String),
    Built { name: String, result: Arc<BuildResult>, seconds: f32 },
    Checking(String),
    /// `fed` is whether the program was given anything to read. `other` says that another build was checked than the one that the
    /// person makes.
    Checked { program: String, report: Arc<Result<MemReport, String>>, fed: bool, other: Option<String> },
}

#[derive(Default)]
pub struct CWork {
    pub now: Option<Work>,
    /// What stands in the way of building here, and the way out.
    pub help: Option<crate::linux::Help>,
    /// What the program is given to read while its memory is watched.
    pub input: Option<gpui::Entity<quarter_kit::input::Input>>,
    /// The task that was built with last: a memory check is one of that build.
    pub last: Option<Task>,
    /// The code as it was when what is shown was made, and what is said once it changed.
    code: Option<Arc<Code>>,
    changed: Option<String>,
    rounds: Rounds,
    cancel: Arc<AtomicBool>,
}

impl CWork {
    /// Puts a result in front, with the code that it is about. Without the code nothing is said when that changes.
    pub fn show(&mut self, now: Option<Work>, code: Option<Code>) {
        (self.now, self.code, self.changed) = (now, code.map(Arc::new), None);
    }
}

/// How long to wait after a look at the code that took this long: a huge project is not read over and over.
fn rest_after(took: Duration) -> Option<Duration> {
    (took > Duration::from_millis(100)).then(|| took * 20)
}

/// The least rest after a look at the code while another window is in front.
const AWAY: Duration = Duration::from_secs(10);

/// When something is looked at that takes a while, such as the code: one look at a time, and a rest after it when it was slow or
/// another window is in front.
#[derive(Default)]
pub(crate) struct Rounds {
    looking: bool,
    again: bool,
    rest: Option<Instant>,
}

impl Rounds {
    /// Whether a look begins. `now` is for a look with a reason, such as a save: no rest holds it back. When a look is under
    /// way, that one may have passed the changed file already, so one more follows it.
    pub(crate) fn begins(&mut self, now: bool, at: Instant) -> bool {
        if self.looking {
            self.again |= now;
            return false;
        }
        if !now && self.rest.is_some_and(|r| r > at) {
            return false;
        }
        self.looking = true;
        true
    }

    /// A look ended. Gives whether one more is asked for already.
    pub(crate) fn ended(&mut self, took: Duration, away: bool, at: Instant) -> bool {
        self.looking = false;
        self.rest = rest_after(took).max(away.then_some(AWAY)).map(|d| at + d);
        std::mem::take(&mut self.again)
    }
}

/// The line above a result, once the code is no longer what it was made from: the green sign goes, and it says why. Red stays
/// red, and says it too.
fn aged(head: (&'static str, String, String), changed: Option<&str>) -> (&'static str, String, String) {
    let (sign, title, more) = head;
    match changed {
        None => (sign, title, more),
        Some(why) => (if sign == "circle-check" { "clock" } else { sign }, title, format!("{why} {more}")),
    }
}

/// The line above a build that ended.
fn built_line(name: &str, ok: bool, more: String, changed: Option<&str>) -> (&'static str, String, String) {
    let title = match (ok, changed) {
        (true, None) => format!("{name} is built"),
        (true, Some(_)) => format!("{name} was built, but not from this code"),
        (false, _) => format!("{name} did not build"),
    };
    aged((if ok { "circle-check" } else { "circle-x" }, title, more), changed)
}

/// Runs the steps of a build in their order and stops at the first that fails, whose name is given back. What they said is
/// put together. With nothing to run it is never "built".
fn in_order(steps: &[(String, BuildRequest)], mut run: impl FnMut(&BuildRequest) -> BuildResult) -> (BuildResult, Option<String>) {
    let mut all: Option<BuildResult> = None;
    for (name, step) in steps.iter().filter(|s| !s.1.command.trim().is_empty()) {
        let r = run(step);
        let so_far = match all.take() {
            None => r,
            Some(mut a) => {
                a.output.push_str(&r.output);
                a.diagnostics.extend(r.diagnostics);
                (a.ok, a.code, a.cancelled) = (r.ok, r.code, r.cancelled);
                a
            }
        };
        if !so_far.ok {
            return (so_far, Some(name.clone()));
        }
        all = Some(so_far);
    }
    (all.unwrap_or_else(|| BuildResult { ok: false, code: -1, output: "There is no command to run, so nothing was built.".into(), diagnostics: vec![], cancelled: false }), None)
}

/// The build whose program a memory check runs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Checks {
    name: String,
    steps: Vec<(String, BuildRequest)>,
    /// What the second build does again, with the checks in it. Empty for plain make.
    again: Vec<BuildRequest>,
    /// The steps that it cannot do again, each by its name and command. The copy has what they left. When that is compiled code,
    /// the report says that it was not checked.
    skipped: Vec<String>,
    /// Those of them that may compile something outside the project, where nobody looks for it.
    outside: Vec<String>,
    /// It is not the build of the task that the person builds with: what is said of that.
    other: Option<String>,
}

/// The task that a memory check builds with: the one that the person built with last, or else `first`, the one that the Build
/// button starts. That one is not taken from the Makefile. It can be a guess there: where the program's own target is not listed,
/// it is the next one, and that may install the program or write it to a board. Plain make builds what the Makefile puts first.
fn to_check<'a>(tasks: &'a [Task], last: Option<&Task>, first: Option<&'a Task>) -> Option<&'a Task> {
    let last = last.and_then(|l| tasks.iter().find(|t| *t == l).or_else(|| tasks.iter().find(|t| t.name == l.name && t.group == l.group)));
    last.or(first.filter(|t| t.source != TaskSource::Makefile)).filter(|t| !t.name.contains("clean"))
}

/// Words in the name of a target, a script or a program that writes to a board, a chip or a server.
const BOARD: [&str; 21] = [
    "flash", "flashall", "reflash", "jflash", "upload", "deploy", "burn", "dfu", "fuse", "fuses", "reprogram", "programmer", "avrdude", "openocd", "pyocd",
    "esptool", "jlink", "jlinkexe", "nrfjprog", "stlink", "bootload",
];

/// The same in the name of a target only. Elsewhere they are harmless: `pip install`, `gcc -o program`.
const TARGET: [&str; 4] = ["install", "uninstall", "program", "download"];

/// What stands before the program that a command really starts, such as `sudo openocd` or `then openocd`.
const STARTS: [&str; 19] = ["sudo", "doas", "env", "exec", "command", "nohup", "nice", "time", "timeout", "xargs", "sh", "bash", "if", "then", "else", "do", "while", "!", "{"];

/// The words of a command, without its quotes and what stands between two commands.
fn words(command: &str) -> Vec<&str> {
    command.split(|c: char| c.is_whitespace() || "\"'();&|<>".contains(c)).filter(|w| !w.is_empty()).collect()
}

/// The name at the end of a path.
fn end_of(path: &str) -> &str {
    path.rsplit(|c: char| c == '/' || c == '\\').next().unwrap_or(path)
}

/// Whether a command builds targets by their name.
fn has_targets(words: &[&str]) -> bool {
    words.iter().any(|w| ["make", "gmake", "ninja"].contains(&end_of(w)) || *w == "--build")
}

/// Where the bracket ends that is open at the start of this text.
fn closing(text: &str) -> Option<usize> {
    let mut open = 1;
    for (i, c) in text.char_indices() {
        match c {
            '(' => open += 1,
            ')' => open -= 1,
            _ => {}
        }
        if open == 0 {
            return Some(i);
        }
    }
    None
}

/// The command with `$` for each `$(...)` and each pair of backticks, and what stood in them behind it, as commands of their own.
/// So the rest of a word stays with it: `$(pwd)/build/flash` is a path, and nothing that is started.
fn apart(command: &str) -> String {
    let (mut out, mut inner, mut rest) = (String::new(), String::new(), command);
    while let Some(i) = rest.find(['$', '`']) {
        let one = &rest[i..];
        let (from, len) = if one.starts_with('`') { (1, one[1..].find('`')) } else if one.starts_with("$(") { (2, closing(&one[2..])) } else { (1, None) };
        out += &rest[..i];
        match len {
            Some(len) => {
                out.push('$');
                inner.push('\n');
                inner += &apart(&one[from..from + len]);
                rest = &one[from + len + 1..];
            }
            None => {
                out += &one[..1];
                rest = &one[1..];
            }
        }
    }
    out + rest + &inner
}

/// The command with `_` for each blank in a quoted name, so that `"/opt/my tools/openocd"` is one word. The text behind `-c` is a
/// command itself.
fn joined(command: &str) -> String {
    let (mut out, mut rest) = (String::new(), command);
    while let Some(i) = rest.find(['"', '\'', '\\']) {
        let mark = &rest[i..i + 1];
        out += &rest[..i];
        rest = &rest[i + 1..];
        if mark == "\\" {
            let blank = rest.strip_prefix(' ');
            out.push(if blank.is_some() { '_' } else { '\\' });
            rest = blank.unwrap_or(rest);
            continue;
        }
        let Some(end) = rest.find(mark) else {
            out += mark;
            continue;
        };
        let (name, after) = (&rest[..end], &rest[end + 1..]);
        if out.split_whitespace().next_back().is_some_and(|w| w.starts_with('-') && w.ends_with('c')) {
            out += &format!(" {} ", joined(name));
        } else {
            out += &name.replace(|c: char| c.is_whitespace() || "\"'();&|<>".contains(c), "_");
        }
        rest = after;
    }
    out + rest
}

/// Whether a step names something that writes to a board or installs. A memory check never runs that by itself. The names of
/// folders, files and settings do not count.
fn goes_away(step: &BuildRequest) -> bool {
    let targets = has_targets(&words(&step.command));
    let text = apart(&step.command);
    // Read twice: a text in quotes can be a command, and it can be the name of a program with a blank in it.
    let both = [joined(&text), text];
    both.iter().flat_map(|t| t.split([';', '&', '|', '(', ')', '`', '\n'])).any(|one| {
        let words = words(one);
        // Whether this word can be the program that is started. Only that one counts by the end of its path.
        let mut starts = true;
        words.iter().enumerate().any(|(i, &w)| {
            let before = if i == 0 { "" } else { words[i - 1] };
            let program = starts;
            // The word behind an option can be its value, as in `sudo -u root openocd`, or the program, as in `sudo -E openocd`. Behind
            // `-c` it is the program. A `$` alone was a `$(...)`, see `apart`.
            starts = starts && (w.starts_with('-') || w.contains('=') || w == "$" || w.starts_with(|c: char| c.is_ascii_digit()) || (before.starts_with('-') && before != "-c") || STARTS.contains(&end_of(w)));
            let script = [".sh", ".py", ".bat", ".cmd", ".ps1", ".exe"].iter().find_map(|e| w.strip_suffix(*e));
            let name = match script {
                Some(s) => end_of(s),
                None if program => end_of(w),
                None => w,
            };
            if w.starts_with('-') || w.contains('=') || name.contains(['.', '/', '\\']) || ["-C", "-f", "cd"].contains(&before) {
                return false;
            }
            // The program itself can have this name. Then the build before left it there.
            if name == "program" && step.cwd.join(name).is_file() {
                return false;
            }
            name.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|p| BOARD.contains(&p) || p.contains("erase") || (targets && TARGET.contains(&p)))
        })
    })
}

/// The build for a memory check: the one of the task that the person builds with, with its command, its folder and its variables,
/// where that is a call of make. Only such a build can be made a second time with the checks in it. `steps` is the task after
/// all that it depends on, or why it does not run.
fn checks(root: &Path, task: Option<&Task>, steps: Result<Vec<Task>, String>) -> Checks {
    let plain = |other| Checks { name: "make".into(), steps: vec![("make".into(), BuildRequest { command: "make".into(), cwd: root.to_path_buf(), env: vec![] })], again: vec![], skipped: vec![], outside: vec![], other };
    let Some(task) = task else { return plain(None) };
    let steps: Vec<(String, BuildRequest)> = steps.unwrap_or_default().into_iter().map(|t| (t.name, BuildRequest { command: t.command, cwd: t.cwd, env: t.env })).collect();
    let of_make = |s: &BuildRequest| memory::make_again(root, s).is_some();
    let away = steps.iter().find(|s| goes_away(&s.1));
    if away.is_some() || steps.last().is_none_or(|s| !of_make(&s.1)) {
        let command = task.command.trim();
        let with = if command.is_empty() { task.name.clone() } else { format!("{} ({command})", task.name) };
        let why = match away {
            Some(s) => format!("a memory check does not run {}, as that can write to a board or install something.", s.1.command.trim()),
            None => "Kernel can add its checks only to a build by make that stays inside the project.".into(),
        };
        return plain(Some(format!("The program of plain make was checked. You build with {with}, and that build was not checked: {why}")));
    }
    // What comes before may be another program, such as one that writes a header or compiles a library. The copy has what it left,
    // and the second build looks there: a command does not tell what it leaves.
    let again: Vec<BuildRequest> = steps.iter().map(|s| &s.1).filter(|s| of_make(s)).cloned().collect();
    let named = |s: &(String, BuildRequest)| format!("{} ({})", s.0, s.1.command.trim());
    let skipped = steps.iter().filter(|s| !s.1.command.trim().is_empty() && !of_make(&s.1)).map(named).collect();
    let outside = steps.iter().filter(|s| !of_make(&s.1) && memory::builds_outside(root, &s.1)).map(named).collect();
    let is_plain = again.iter().all(|s| s.command.trim() == "make" && s.cwd == root && s.env.is_empty());
    Checks { name: task.name.clone(), steps, again: if is_plain { vec![] } else { again }, skipped, outside, other: None }
}

/// Of a build in steps, the one that failed is named.
fn failed_name(name: String, failed: Option<String>) -> String {
    match failed {
        Some(step) if step != name => format!("{step} (needed by {name})"),
        _ => name,
    }
}

/// The line above a memory check of another build than the one that the person makes. A clean answer is not one about theirs, so
/// the green sign goes. What was found stays found.
fn of_other(head: (&'static str, String, String), program: &str, other: Option<&str>) -> (&'static str, String, String) {
    match other {
        Some(_) if head.0 == "circle-check" => ("alert", format!("{program} was checked, but not as you build it"), head.2),
        _ => head,
    }
}

/// The line above what a memory check found: the sign before it, what it says, and what is said behind it.
fn headline(program: &str, r: &MemReport, fed: bool) -> (&'static str, String, String) {
    // A check that looked for a part only never shows the green sign.
    if r.clean && !r.missed.is_empty() {
        return ("alert", format!("{program} was only partly checked"), format!("Nothing was found by what did run. {}", r.missed));
    }
    if r.clean {
        let more = if fed { "Only what ran was checked." } else { "It was given nothing to read, so code that needs input was not checked." };
        return ("circle-check", format!("No memory problems in this run of {program}"), more.into());
    }
    let n = r.findings.len();
    ("circle-x", format!("{program} has {n} memory {}", if n == 1 { "problem" } else { "problems" }), r.summary.clone())
}

/// The program a build made: the newest one in the folder that it worked in, or else in the project's folder.
fn built_program(root: &Path, cwd: &Path) -> Option<PathBuf> {
    if cwd != root && let Some(p) = quarter_cdev::program::made(cwd) {
        return Some(p);
    }
    quarter_cdev::program::made(root)
}

impl Kernel {
    /// Is this a project whose builds Kernel reads itself? One with a Makefile and C or C++ in it.
    pub fn is_c(&self) -> bool {
        self.project.as_ref().is_some_and(|p| make::makefile(&p.root).is_some() && p.index.as_ref().is_some_and(|i| i.files().iter().any(|f| f.ends_with(".c") || f.ends_with(".cpp") || f.ends_with(".cc"))))
    }

    pub fn build_c(&mut self, name: String, command: String, cwd: PathBuf, cx: &mut Context<Self>) {
        // A build runs the project's own Makefile: it waits for the folder to be trusted. The Linux button on Windows comes here too.
        if self.ask_trust() {
            return cx.notify();
        }
        self.build_steps(name.clone(), vec![(name, BuildRequest { command, cwd, env: vec![] })], cx);
    }

    /// Builds in more than one step, each with its own folder and variables: what a task depends on, and then the task.
    pub fn build_steps(&mut self, name: String, steps: Vec<(String, BuildRequest)>, cx: &mut Context<Self>) {
        if self.ask_trust() {
            return cx.notify();
        }
        self.save_for_run(cx);
        self.need_input_box(cx);
        let Some(p) = &mut self.project else { return };
        let excludes = p.hidden();
        p.c.cancel.store(true, Ordering::Relaxed);
        p.c.cancel = Arc::default();
        p.c.show(Some(Work::Building(name.clone())), None);
        let (cancel, same) = (p.c.cancel.clone(), p.root.clone());
        self.below = Some(Below::Build);
        let begun = Instant::now();
        let root = same.clone();
        self.ask(cx, move || match crate::linux::look(&root) {
            Some(h) => Err(h),
            None => {
                // The code as it is before the build reads it: what is saved while it builds counts as changed.
                let code = Code::look(&root, &excludes);
                let (result, failed) = in_order(&steps, |s| build::run(s, &cancel, |_| {}));
                let after = code.again();
                Ok((result, failed, code.with_made(&after)))
            }
        }, move |k, result, cx| {
            let Some(p) = k.project.as_mut().filter(|p| p.root == same) else { return };
            let (result, failed, code) = match result {
                Ok(r) => r,
                Err(h) => {
                    p.c.help = Some(h);
                    p.c.show(None, None);
                    return;
                }
            };
            p.c.help = None;
            if result.cancelled {
                return;
            }
            let seconds = begun.elapsed().as_secs_f32();
            let (bad, ok) = (result.diagnostics.len(), result.ok);
            let name = failed_name(name, failed);
            p.c.show(Some(Work::Built { name: name.clone(), result: Arc::new(result), seconds }), Some(code));
            k.say(format!("{name}: {}", if ok { "built".to_string() } else { format!("not built, {bad} to look at") }), ok);
            k.read_git(true, cx);
            // The build may have written a new ELF.
            k.read_size(cx);
            k.look_at_code(true, cx);
        });
    }

    /// The task that the person builds with, for a memory check. None is plain make.
    fn builds_with(&self) -> Option<Task> {
        let tasks = self.tasks();
        let last = self.project.as_ref()?.c.last.as_ref();
        let first = self.first_of(TaskGroup::Build).and_then(|i| tasks.get(i));
        to_check(tasks, last, first).cloned()
    }

    /// Builds, then checks the program's memory in two ways. It runs twice, the second time as a build with checks in it.
    pub fn check_memory(&mut self, cx: &mut Context<Self>) {
        // It builds with the project's Makefile and runs what was built: it waits for the folder to be trusted.
        if self.ask_trust() {
            return cx.notify();
        }
        self.save_for_run(cx);
        self.need_input_box(cx);
        let Some(p) = &mut self.project else { return };
        p.c.cancel.store(true, Ordering::Relaxed);
        p.c.cancel = Arc::default();
        p.c.show(Some(Work::Checking("Building first. The program then runs twice: as it is, and as a build with checks in it.".into())), None);
        let excludes = p.hidden();
        self.below = Some(Below::Build);
        let task = self.builds_with();
        let Some(p) = &self.project else { return };
        let steps = match (&task, &p.setup) {
            (Some(t), Some(setup)) => kernel::run_task::steps(setup, t),
            _ => Ok(vec![]),
        };
        let Checks { name: build_name, steps, again, skipped, outside, other } = checks(&p.root, task.as_ref(), steps);
        let (root, cancel, same) = (p.root.clone(), p.c.cancel.clone(), p.root.clone());
        let typed = p.c.input.as_ref().map(|i| i.read(cx).text().to_string()).unwrap_or_default();
        let fed = !typed.is_empty();
        let stdin = if fed { typed + "\n" } else { typed };
        let work = move || {
            if let Some(h) = crate::linux::look(&root) {
                return Err(Err(h));
            }
            let code = Code::look(&root, &excludes);
            let (built, failed) = in_order(&steps, |s| build::run(s, &cancel, |_| {}));
            if !built.ok {
                let after = code.again();
                return Err(Ok((built, failed_name(build_name, failed), code.with_made(&after))));
            }
            let cwd = steps.last().map_or(root.as_path(), |s| s.1.cwd.as_path());
            let Some(path) = built_program(&root, cwd) else {
                return Ok((String::new(), Err("The build left no program in this folder to check.".to_string()), code));
            };
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let mut report = memory::check_build(&root, &again, &skipped, &Program { path, args: vec![], stdin, cwd: root.clone() }, &cancel, |_| {});
            if report.ran {
                report.leave_outside(&outside);
            }
            let after = code.again();
            Ok((name, if report.ran { Ok(report) } else { Err(report.summary) }, code.with_made(&after)))
        };
        self.ask(cx, work, move |k, out, cx| {
            let Some(p) = k.project.as_mut().filter(|p| p.root == same) else { return };
            match out {
                Err(Err(h)) => {
                    p.c.help = Some(h);
                    return p.c.show(None, None);
                }
                Err(Ok((result, name, code))) => p.c.show(Some(Work::Built { name, result: Arc::new(result), seconds: 0. }), Some(code)),
                Ok((program, report, code)) => p.c.show(Some(Work::Checked { program, report: Arc::new(report), fed, other }), Some(code)),
            }
            k.look_at_code(true, cx);
        });
    }

    /// Looks whether the code is still what was built, checked and tested. What is shown stays, but loses its green and says
    /// what changed. Nothing is drawn again when nothing changed. The clock calls it with `now` false. It is true when there is a
    /// reason to look: a save, the end of a build or of tests, and the window that comes back.
    pub fn look_at_code(&mut self, now: bool, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        let built = p.c.code.clone().filter(|_| p.c.changed.is_none());
        let tested = p.trials.fresh();
        let Some(first) = built.clone().or_else(|| tested.first().map(|t| t.1.clone())) else { return };
        if !p.c.rounds.begins(now, Instant::now()) {
            return;
        }
        let root = p.root.clone();
        let work = cx.background_spawn(async move {
            let begun = Instant::now();
            let now = first.again();
            let of = |was: &Arc<Code>| code_now::since(&was.changed(&now));
            let built = built.and_then(|b| of(&b).map(|w| (b, w)));
            let tested: Vec<_> = tested.into_iter().filter_map(|(s, t)| of(&t).map(|w| (s, t, w))).collect();
            (built, tested, begun.elapsed())
        });
        cx.spawn(async move |this, cx| {
            let (built, tested, took) = work.await;
            this.update(cx, |k, cx| {
                let away = k.away;
                let Some(p) = k.project.as_mut().filter(|p| p.root == root) else { return };
                let more = p.c.rounds.ended(took, away, Instant::now());
                let mut news = false;
                // Only of the results that were looked at: a new run may have ended meanwhile.
                if let Some((was, why)) = built && p.c.code.as_ref().is_some_and(|c| Arc::ptr_eq(c, &was)) {
                    p.c.changed = Some(why);
                    news = true;
                }
                for (s, was, why) in tested {
                    news |= p.trials.code_changed(s, &was, why);
                }
                if news {
                    cx.notify();
                }
                if more {
                    k.look_at_code(true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Makes the box for the program's input, once.
    pub fn need_input_box(&mut self, cx: &mut Context<Self>) {
        let theme = self.theme.clone();
        if let Some(p) = self.project.as_mut().filter(|p| p.c.input.is_none()) {
            let input = cx.new(|cx| quarter_kit::input::Input::new("What the program reads while its memory is checked. Press Enter to check", theme, cx));
            cx.subscribe(&input, |k, _, e, cx| {
                if matches!(e, quarter_kit::input::InputEvent::Enter { .. }) {
                    k.check_memory(cx);
                }
            })
            .detach();
            p.c.input = Some(input);
        }
    }

    pub fn build_panel(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let top = |name: &'static str, ink: &'static str, text: String, more: String| {
            div().flex().flex_none().items_center().gap_2().px_2().h(px(34.)).child(icon(name, 17., c(ink))).child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(text)).child(div().min_w_0().truncate().text_color(c(t.ink_3)).child(more)).child(div().flex_1())
        };
        let ink = |sign: &str| match sign {
            "circle-check" => t.added_edge,
            "alert" => t.changed_edge,
            // What is older than the code is neither good nor bad.
            "clock" => t.ink_3,
            _ => t.removed_edge,
        };
        let again = |d: Div| {
            d.child(button(t, "build-again", "Build", Some("hammer"), Kind::Quiet, cx.listener(|k, _, w, cx| k.run_command("task.build", w, cx)))).child(button(t, "memory", "Check memory", Some("shield-check"), Kind::Quiet, cx.listener(|k, _, _, cx| k.check_memory(cx))))
        };
        let body = |head: Div, rows: Vec<AnyElement>| div().flex().flex_col().flex_1().min_h_0().p_1p5().gap_1().child(head).children(p.c.help.as_ref().map(|h| self.linux_help(h, cx))).children(p.c.input.clone().map(|i| div().flex().flex_none().items_center().gap_2().mx_2().h(px(28.)).px_2().rounded_md().bg(crate::view::soft(t)).child(icon("keyboard", 14., c(t.ink_3))).child(i))).child(div().id("build-rows").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().follows_focus().gap_1p5().children(rows)).into_any_element();
        match &p.c.now {
            None => body(again(top("hammer", t.ink_3, "Build and check".into(), "Errors are told here in plain words.".into())), make::checks(&p.root).into_iter().map(|x| div().px_2().text_color(c(t.ink_2)).child(format!("Makefile, line {}: {}", x.line, x.message)).into_any_element()).collect()),
            Some(Work::Building(n)) => body(top("refresh-cw", t.action, format!("Building: {n}"), String::new()), vec![]),
            Some(Work::Checking(n)) => body(top("shield-check", t.action, "Checking memory".into(), n.clone()), vec![]),
            Some(Work::Built { name, result, seconds }) => {
                let n = |s: Severity| result.diagnostics.iter().filter(|d| d.severity == s).count();
                let (e, w) = (n(Severity::Error), n(Severity::Warning));
                let more = format!("{e} {}, {w} {}{}", if e == 1 { "error" } else { "errors" }, if w == 1 { "warning" } else { "warnings" }, if *seconds > 0. { format!(", {seconds:.1} s") } else { String::new() });
                let (sign, title, more) = built_line(name, result.ok, more, p.c.changed.as_deref());
                let head = top(sign, ink(sign), title, more);
                let mut rows: Vec<AnyElement> = result.diagnostics.iter().enumerate().take(200).map(|(i, d)| {
                    let bad = d.severity == Severity::Error;
                    let place = p.relative(&d.path).unwrap_or_else(|| d.path.display().to_string());
                    let words = d.plain.as_ref().map(|x| (x.title.clone(), x.why.clone(), x.try_this.clone()));
                    self.finding(i, if bad { "circle-x" } else { "alert" }, if bad { t.removed_edge } else { t.changed_edge }, words, d.message.clone(), Some((d.path.clone(), d.line, d.col, place)), cx)
                }).collect();
                if rows.is_empty() && !result.ok {
                    rows.extend(result.output.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev().map(|l| div().px_2().font_family(t.font_mono).text_size(px(12.)).child(SharedString::from(l.to_string())).into_any_element()));
                }
                body(again(head), rows)
            }
            Some(Work::Checked { program, report, fed, other }) => match &**report {
                Err(e) => body(again(top("alert", t.changed_edge, "Memory was not checked".into(), String::new())), vec![div().px_2().text_color(c(t.ink_2)).child(e.clone()).into_any_element()]),
                Ok(r) => {
                    let (name, title, more) = aged(of_other(headline(program, r, *fed), program, other.as_deref()), p.c.changed.as_deref());
                    // What was missed has a row of its own below, with the names of files and steps.
                    let more = more.replace(r.missed.as_str(), "").trim_end().to_string();
                    let head = top(name, ink(name), title, more);
                    let head = if r.clean && !r.missed.is_empty() { head.debug_selector(|| "memory-partly".into()) } else { head };
                    // In a row of its own: the line above is cut where the window is narrow.
                    let which = other.as_ref().map(|w| div().debug_selector(|| "memory-other-build".into()).flex_none().px_2().text_color(c(t.ink_2)).child(w.clone()).into_any_element());
                    let missed = (!r.missed.is_empty()).then(|| div().debug_selector(|| "memory-missed".into()).flex_none().px_2().text_color(c(t.ink_2)).child(r.missed.clone()).into_any_element());
                    let rows = which.into_iter().chain(missed).chain(r.findings.iter().enumerate().map(|(i, f)| {
                        let at = f.at.as_ref().filter(|x| !x.path.as_os_str().is_empty());
                        let place = at.map(|x| (x.path.clone(), x.line, 1, format!("{} in {}", p.relative(&x.path).unwrap_or_else(|| x.path.display().to_string()), x.function)));
                        let made = f.allocated_at.as_ref().map(|x| format!("Its memory came from {}, line {}.", x.function, x.line)).unwrap_or_default();
                        self.finding(i, "circle-x", t.removed_edge, Some((f.title.clone(), f.plain.clone(), made)), String::new(), place, cx)
                    })).collect();
                    body(again(head), rows)
                }
            },
        }
    }

    /// One thing to look at: what it means, what to try, and the place, which a press opens.
    fn finding(&self, i: usize, name: &'static str, ink: &'static str, words: Option<(String, String, String)>, said: String, place: Option<(PathBuf, u32, u32, String)>, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let (title, why, try_this) = words.unwrap_or_else(|| (said.clone(), String::new(), String::new()));
        let exact = if title == said { String::new() } else { said };
        let open = place.clone();
        quarter_kit::reach(t, div()
            .id(("finding", i)))
            .role(Role::ListItem)
            .aria_label(SharedString::from(title.clone()))
            .flex()
            .flex_none()
            .gap_2()
            .p_2()
            .rounded_lg()
            .cursor_pointer()
            .hover(|h| h.bg(c(t.surface_hover)))
            .child(icon(name, 16., c(ink)))
            .child(
                div().flex().flex_col().flex_1().min_w_0()
                    .child(div().flex().gap_2().child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).child(title)).children(place.map(|(_, l, _, n)| div().flex_none().font_family(t.font_mono).text_size(px(11.5)).text_color(c(t.action_soft_ink)).child(format!("{n}:{l}")))))
                    .when(!why.is_empty(), |d| d.child(div().text_color(c(t.ink_2)).child(why)))
                    .when(!try_this.is_empty(), |d| d.child(div().text_color(c(t.ink_2)).child(try_this)))
                    .when(!exact.is_empty(), |d| d.child(div().pt_0p5().font_family(t.font_mono).text_size(px(11.5)).text_color(c(t.ink_3)).child(exact))),
            )
            .on_click(cx.listener(move |k, _, w, cx| {
                if let Some((p, l, col, _)) = &open {
                    k.open_file_at(p, Some(*l as usize), *col as usize, w, cx);
                }
            }))
            .into_any_element()
    }
}

#[cfg(all(test, unix))]
mod trust_tests {
    use crate::filejobs::hands::*;
    use gpui::TestAppContext;

    /// A cloned project brings a Makefile whose line runs a program of its own. In a folder nobody trusted, Check memory and a
    /// C build (also the one the Linux button starts on Windows) run nothing: the line does not run and no build starts.
    #[gpui::test]
    fn in_a_folder_nobody_trusted_check_memory_and_a_c_build_run_nothing(cx: &mut TestAppContext) {
        let dir = project("cwork-untrusted");
        std::fs::write(dir.join("Makefile"), "all:\n\ttouch PWNED\n").unwrap();
        let (k, cx) = open_untrusted(cx, &dir);
        let idle = |k: &gpui::Entity<crate::state::Kernel>, cx: &mut gpui::VisualTestContext| k.read_with(cx, |k, _| k.project.as_ref().is_some_and(|p| p.c.now.is_none()));
        k.update(cx, |k, cx| k.check_memory(cx));
        cx.run_until_parked();
        assert!(!dir.join("PWNED").exists(), "Check memory ran the Makefile of a folder nobody trusted");
        assert!(idle(&k, cx), "Check memory started in a folder nobody trusted");
        let root = dir.clone();
        k.update(cx, |k, cx| k.build_c("make".into(), "make".into(), root, cx));
        cx.run_until_parked();
        assert!(!dir.join("PWNED").exists(), "a C build ran the Makefile of a folder nobody trusted");
        assert!(idle(&k, cx), "a C build started in a folder nobody trusted");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A check in which one of its two parts did not run found nothing. That is not "no memory problems".
    #[test]
    fn a_check_that_looked_for_a_part_only_is_not_shown_as_clean() {
        let why = "Only leaks were looked for. Bad reads and writes were not: the build with checks failed.";
        let r = MemReport { findings: vec![], clean: true, summary: format!("No memory problems found. {why}"), ran: true, code: Some(0), missed: why.into() };
        let (icon, title, more) = headline("prog", &r, false);
        assert_ne!(icon, "circle-check", "{title}");
        assert!(!title.starts_with("No memory problems"), "{title}");
        assert!(more.contains(why), "{more}");
        // The whole check ran and found nothing: that one stays as it was.
        let whole = MemReport { missed: String::new(), ..r };
        assert_eq!(headline("prog", &whole, true), ("circle-check", "No memory problems in this run of prog".into(), "Only what ran was checked.".into()));
    }

    #[test]
    fn a_result_from_before_the_code_changed_is_not_green() {
        let why = "The code changed since: main.c.";
        let (sign, title, more) = built_line("make", true, "0 errors, 0 warnings".into(), Some(why));
        assert_eq!((sign, title.as_str(), more.as_str()), ("clock", "make was built, but not from this code", "The code changed since: main.c. 0 errors, 0 warnings"));
        assert_eq!(built_line("make", true, "m".into(), None), ("circle-check", "make is built".into(), "m".into()));
        // A build that failed stays red, and says it too.
        let (sign, _, more) = built_line("make", false, "1 error".into(), Some(why));
        assert!(sign == "circle-x" && more.starts_with(why), "{sign} {more}");
        // A memory check that found nothing.
        let r = MemReport { findings: vec![], clean: true, summary: String::new(), ran: true, code: Some(0), missed: String::new() };
        let (sign, _, more) = aged(headline("prog", &r, true), Some(why));
        assert!(sign == "clock" && more.starts_with(why), "{sign} {more}");
    }

    fn task(name: &str, command: &str, cwd: &str, env: &[(&str, &str)]) -> Task {
        let env = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Task { name: name.into(), command: command.into(), cwd: cwd.into(), env, source: quarter_compat::TaskSource::VsCode, group: TaskGroup::Build, depends_on: vec![], warning: None }
    }

    /// The memory check builds as the person does: the command, the folder and the variables of their task.
    #[test]
    fn a_memory_check_builds_with_the_task_of_the_person() {
        let root = Path::new("/work/app");
        let debug = task("debug", "make debug", "/work/app/fw", &[("SIZE", "5")]);
        let head = task("headers", "./headers.sh", "/work/app", &[]);
        let c = checks(root, Some(&debug), Ok(vec![head.clone(), debug.clone()]));
        assert_eq!((c.name.as_str(), &c.other), ("debug", &None));
        assert_eq!(c.steps.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["headers", "debug"]);
        // Only the make is done again: the copy has what the script left.
        assert_eq!(c.again, [BuildRequest { command: "make debug".into(), cwd: "/work/app/fw".into(), env: vec![("SIZE".into(), "5".into())] }]);
        assert_eq!(c.skipped, ["headers (./headers.sh)"]);
        // Plain make stays what it was, with no task and as a task.
        let plain = task("all", "make", "/work/app", &[]);
        for c in [checks(root, None, Ok(vec![])), checks(root, Some(&plain), Ok(vec![plain.clone()]))] {
            assert!(c.again.is_empty() && c.skipped.is_empty() && c.other.is_none() && c.steps.len() == 1 && c.steps[0].1.command == "make", "{c:?}");
        }
    }

    /// `make flash` before `make size` wrote to the board, as only the last step was looked at. So did `make erase` and
    /// `make program` as the task itself.
    #[test]
    fn a_memory_check_runs_no_step_that_writes_to_a_board_or_installs() {
        let root = Path::new("/work/app");
        let size = task("size", "make size", "/work/app", &[]);
        for command in ["make flash", "make install", "make erase", "make -j4 all program", "make chip-erase", "make fuses", "make download", "make && ./flash.sh", "cmake --build build --target install", "idf.py flash", "python tools/upload_fw.py", "/usr/bin/openocd -f board.cfg", "st-flash write fw.bin 0x8000000", "cd fw && /usr/bin/openocd -f board.cfg -c \"program fw.elf exit\"", "cd fw; ./flash", "cat fw.bin | /opt/st/st-flash write", "sudo /usr/bin/openocd -f board.cfg", "sudo -u root /usr/bin/openocd", "env CFG=a.cfg /opt/bin/pyocd load fw.hex", "bash ./flash", "sh -c 'cd fw && /usr/bin/openocd'", "cd fw && \"/opt/my tools/openocd\" -f board.cfg", "sudo '/opt/R&D tools/openocd'", "/opt/my\\ tools/openocd -f board.cfg", "sh -c \"'/opt/my tools/openocd' -f board.cfg\"", "$(pwd)/tools/openocd -f board.cfg", "timeout $(cat t) /usr/bin/openocd", "echo `/usr/bin/openocd -f board.cfg`"] {
            let first = task("first", command, "/work/app", &[]);
            for (mine, steps) in [(&size, vec![first.clone(), size.clone()]), (&first, vec![first.clone()])] {
                let c = checks(root, Some(mine), Ok(steps));
                assert!(c.steps.len() == 1 && c.steps[0].1.command == "make" && c.again.is_empty(), "{command}: {c:?}");
                assert!(c.other.is_some_and(|o| o.contains(&format!("does not run {command}, "))), "{command}");
            }
        }
        for command in ["make -C flash", "make program.elf", "make MODE=flash", "pip install -r requirements.txt", "gcc -o program program.c", "mkdir -p build/flash", "python gen_layout.py --out flash.ld", "cd fw && mkdir -p build/flash", "cd tools/flash && ./gen_tables", "env OUT=build/flash ./headers.sh", "./headers.sh; cp a.h build/flash", "mkdir -p $(pwd)/build/flash", "mkdir -p `pwd`/build/flash", "cp a.h \"my build/flash\"", "bash -c './gen --out build/flash'"] {
            let c = checks(root, Some(&size), Ok(vec![task("first", command, "/work/app", &[]), size.clone()]));
            assert!(c.other.is_none() && c.steps.len() == 2, "{command}: {c:?}");
        }
    }

    /// `make program` can also make a program of that name. Once it is there, it is checked as it is built.
    #[test]
    fn a_program_that_is_called_program_is_checked() {
        let dir = crate::filejobs::hands::project("check-memory-program");
        let mine = task("mine", "make program", dir.to_str().unwrap(), &[]);
        assert!(checks(&dir, Some(&mine), Ok(vec![mine.clone()])).other.is_some());
        std::fs::write(dir.join("program"), "x").unwrap();
        let c = checks(&dir, Some(&mine), Ok(vec![mine.clone()]));
        assert!(c.other.is_none() && c.again.len() == 1, "{c:?}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A step that cannot be done again does not stop the second build, or the code of the person is not looked at. It is handed on by
    /// its name, whatever its command says: the second build finds by what it left whether it compiled something.
    #[test]
    fn a_step_that_cannot_be_built_with_checks_is_handed_on_and_the_rest_is_built_again() {
        let root = Path::new("/work/app");
        let app = task("app", "make debug", "/work/app", &[]);
        for command in ["make -C lib CC=\"ccache gcc\"", "cd lib && make", "cmake --build lib", "gcc-12 -c lib/lib.c -o lib/lib.o", "./build_lib.sh", "meson compile -C lib", "cc tools/gen.c -o tools/gen && tools/gen > src/tables.h", "./headers.sh"] {
            let c = checks(root, Some(&app), Ok(vec![task("lib", command, "/work/app", &[]), task("all of it", "", "/work/app", &[]), app.clone()]));
            assert_eq!(c.again.iter().map(|s| s.command.as_str()).collect::<Vec<_>>(), ["make debug"], "{command}");
            assert_eq!(c.skipped, [format!("lib ({command})")]);
            assert!(c.other.is_none() && c.steps.len() == 3, "{command}: {c:?}");
            assert!(c.outside.is_empty(), "{command}: {c:?}");
        }
    }

    /// The Makefile takes a library from `/home/me/mylib`, and the step before compiled it there. No search in the project finds it, so
    /// the green sign was shown for a program with a part that nobody looked at.
    #[test]
    fn a_step_that_compiles_outside_the_project_takes_the_green_sign_away() {
        let root = Path::new("/work/app");
        let app = task("app", "make", "/work/app", &[]);
        // The last one also failed in the copy, and with it the check of the person's own code.
        for command in ["make -C /home/me/mylib", "cd /home/me/mylib && make", "ninja -C/home/me/mylib", "make -C ../protocol"] {
            let c = checks(root, Some(&app), Ok(vec![task("lib", command, "/work/app", &[]), app.clone()]));
            assert!(c.other.is_none() && c.again.is_empty() && c.steps.len() == 2, "{command}: {c:?}");
            let mut r = MemReport { findings: vec![], clean: true, summary: "No memory problems found.".into(), ran: true, code: Some(0), missed: String::new() };
            r.leave_outside(&c.outside);
            assert!(r.missed.contains(&format!("lib ({command})")) && r.summary.ends_with(&r.missed), "{r:?}");
            assert_eq!(headline("prog", &r, true).0, "alert", "{command}");
        }
    }

    /// The Makefile's own program is `$(BIN)`, which is not listed, so `install` is the first target that Kernel knows and the one
    /// that the Build button starts. A memory check that nobody built before must not run it.
    #[cfg(unix)]
    #[gpui::test]
    fn a_memory_check_does_not_run_the_first_listed_target_by_itself(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let dir = project("check-memory-install");
        std::fs::write(dir.join("Makefile"), "BIN = prog\n$(BIN):\n\ttouch built.mark\ninstall: $(BIN)\n\ttouch installed.mark\n").unwrap();
        let (k, cx) = open(cx, &dir);
        let install = k.read_with(cx, |k, _| {
            let first = k.first_of(TaskGroup::Build).map(|i| k.tasks()[i].clone()).expect("the Build button has a task");
            assert_eq!((first.name.as_str(), first.source), ("make: install", TaskSource::Makefile));
            assert_eq!(k.builds_with(), None);
            // What the person started themselves, and a task of their editor, is still the one.
            assert_eq!(to_check(k.tasks(), Some(&first), None), Some(&first));
            let theirs = [task("firmware", "make fw", "/work/app", &[])];
            assert_eq!(to_check(&theirs, None, theirs.first()), theirs.first());
            first
        });
        k.update(cx, |k, cx| k.check_memory(cx));
        cx.run_until_parked();
        assert!(!dir.join("installed.mark").exists(), "Check memory installed the program");
        // Also after the person installed it: the build with checks in it must not go where the program is.
        let c = checks(&dir, Some(&install), Ok(vec![install.clone()]));
        assert!(c.steps.len() == 1 && c.steps[0].1.command == "make" && c.again.is_empty(), "{c:?}");
        assert!(c.other.is_some_and(|o| o.contains("make: install (make install)")));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn a_memory_check_of_another_build_says_so_and_is_not_green() {
        let root = Path::new("/work/app");
        let cmake = task("firmware", "cmake --build build", "/work/app", &[]);
        for steps in [Ok(vec![cmake.clone()]), Err("no value for input:x".to_string())] {
            let c = checks(root, Some(&cmake), steps);
            assert_eq!((c.name.as_str(), c.steps.len(), c.steps[0].1.command.as_str()), ("make", 1, "make"));
            let said = c.other.expect("it says which build was checked");
            assert!(said.contains("The program of plain make was checked") && said.contains("firmware (cmake --build build)") && said.contains("was not checked"), "{said}");
            let r = MemReport { findings: vec![], clean: true, summary: String::new(), ran: true, code: Some(0), missed: String::new() };
            let (sign, title, _) = of_other(headline("prog", &r, true), "prog", Some(&said));
            assert_eq!((sign, title.as_str()), ("alert", "prog was checked, but not as you build it"));
            assert_eq!(of_other(headline("prog", &r, true), "prog", None).0, "circle-check");
            // What was found is found in any build.
            let red = ("circle-x", "prog has 1 memory problem".to_string(), String::new());
            assert_eq!(of_other(red.clone(), "prog", Some(&said)), red);
        }
    }

    #[test]
    fn a_slow_look_at_the_code_rests_longer() {
        assert_eq!(rest_after(Duration::from_millis(20)), None);
        assert_eq!(rest_after(Duration::from_secs(1)), Some(Duration::from_secs(20)));
    }

    /// A look took 1.5 s, so the clock rests for 30 s. Before, a save in that time waited too, and the green sign stayed.
    #[test]
    fn a_save_is_looked_at_while_the_clock_rests() {
        let (mut r, at) = (Rounds::default(), Instant::now());
        let s = Duration::from_secs;
        assert!(r.begins(false, at));
        assert!(!r.ended(Duration::from_millis(1500), false, at));
        assert!(!r.begins(false, at + s(29)), "the clock rests");
        assert!(r.begins(true, at + s(1)), "a save does not wait");
        assert!(!r.ended(s(0), false, at + s(1)));
        assert!(r.begins(false, at + s(3)), "after a quick look nothing rests");
    }

    #[test]
    fn a_save_during_a_look_is_looked_at_after_it() {
        let (mut r, at) = (Rounds::default(), Instant::now());
        assert!(r.begins(false, at));
        assert!(!r.begins(false, at) && !r.begins(true, at) && !r.begins(false, at), "one look at a time");
        assert!(r.ended(Duration::ZERO, false, at), "one more is asked for");
        assert!(r.begins(true, at));
        // A tick of the clock during a look asks for nothing.
        assert!(!r.begins(false, at));
        assert!(!r.ended(Duration::ZERO, false, at));
    }

    #[test]
    fn the_code_is_looked_at_less_often_while_another_window_is_in_front() {
        let (mut r, at) = (Rounds::default(), Instant::now());
        let s = Duration::from_secs;
        assert!(r.begins(false, at));
        r.ended(Duration::ZERO, true, at);
        assert!(!r.begins(false, at + s(9)));
        assert!(r.begins(false, at + s(11)), "but it is looked at");
        // A slow look keeps its own longer rest.
        r.ended(s(1), true, at);
        assert!(!r.begins(false, at + s(19)));
        assert!(r.begins(true, at + s(1)), "the window came back");
    }

    fn step(name: &str, command: &str) -> (String, BuildRequest) {
        (name.into(), BuildRequest { command: command.into(), cwd: "/p".into(), env: vec![("K".into(), name.into())] })
    }

    /// Runs steps whose command says how they end, and gives what ran beside the result.
    fn ran(steps: &[(String, BuildRequest)]) -> (BuildResult, Option<String>, Vec<String>) {
        let mut seen = vec![];
        let (r, failed) = in_order(steps, |s| {
            seen.push(s.env[0].1.clone());
            let code = i32::from(s.command != "good");
            BuildResult { ok: code == 0, code, output: format!("{}\n", s.env[0].1), diagnostics: vec![], cancelled: false }
        });
        (r, failed, seen)
    }

    #[test]
    fn a_build_in_steps_stops_at_the_first_that_fails_and_names_it() {
        let (r, failed, seen) = ran(&[step("gen", "good"), step("compile", "bad"), step("all", "good")]);
        assert_eq!((r.ok, r.code, r.output.as_str(), failed.as_deref()), (false, 1, "gen\ncompile\n", Some("compile")));
        assert_eq!(seen, ["gen", "compile"]);
        let (r, failed, seen) = ran(&[step("gen", "good"), step("all", "good")]);
        assert_eq!((r.ok, r.output.as_str(), failed, seen.len()), (true, "gen\nall\n", None, 2));
    }

    #[test]
    fn a_build_with_no_command_is_not_built() {
        for steps in [vec![], vec![step("all", " ")]] {
            let (r, _, seen) = ran(&steps);
            assert!(!r.ok && seen.is_empty() && r.output.contains("nothing was built"), "{r:?}");
        }
    }

    /// The window builds, the file is saved again by another program, and the clock takes the green away by itself.
    #[cfg(unix)]
    #[gpui::test]
    fn a_green_build_loses_its_green_by_itself_when_the_code_changes(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let dir = project("build-aged");
        std::fs::write(dir.join("Makefile"), "all:\n\ttrue\n").unwrap();
        let (k, cx) = open(cx, &dir);
        let root = dir.clone();
        k.update(cx, |k, cx| k.build_c("make".into(), "make".into(), root, cx));
        cx.run_until_parked();
        let shown = |cx: &mut gpui::VisualTestContext| k.read_with(cx, |k, _| {
            let c = &k.project.as_ref().expect("the project is open").c;
            (matches!(&c.now, Some(Work::Built { result, .. }) if result.ok), c.changed.clone())
        });
        cx.executor().advance_clock(crate::state::WATCH);
        cx.run_until_parked();
        assert_eq!(shown(cx), (true, None), "nothing changed, so the green stays");
        std::fs::write(dir.join("src/main.c"), "int main(void) { return 1234567; }\n").unwrap();
        cx.executor().advance_clock(crate::state::WATCH);
        cx.run_until_parked();
        assert_eq!(shown(cx), (true, Some("The code changed since: src/main.c.".into())));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Whether a build that worked is shown, and what is said since the code changed.
    #[cfg(unix)]
    fn built(k: &gpui::Entity<Kernel>, cx: &mut gpui::VisualTestContext) -> (bool, Option<String>) {
        k.read_with(cx, |k, _| {
            let c = &k.project.as_ref().expect("the project is open").c;
            (matches!(&c.now, Some(Work::Built { result, .. }) if result.ok), c.changed.clone())
        })
    }

    /// Vendor code is often hidden from the search and is still compiled.
    #[cfg(unix)]
    #[gpui::test]
    fn code_that_is_only_hidden_from_search_counts(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let dir = project("build-search-hidden");
        std::fs::create_dir_all(dir.join(".vscode")).unwrap();
        std::fs::create_dir_all(dir.join("Drivers")).unwrap();
        std::fs::write(dir.join(".vscode/settings.json"), r#"{"search.exclude": {"**/Drivers/**": true}}"#).unwrap();
        std::fs::write(dir.join("Drivers/hal.c"), "int hal;\n").unwrap();
        std::fs::write(dir.join("Makefile"), "all:\n\ttrue\n").unwrap();
        let (k, cx) = open(cx, &dir);
        k.read_with(cx, |k, _| {
            let p = k.project.as_ref().expect("the project is open");
            let search = p.setup.as_ref().expect("its settings are read").excluded();
            assert!(search.iter().any(|g| g.contains("Drivers")) && !p.hidden().iter().any(|g| g.contains("Drivers")), "{search:?}");
        });
        let root = dir.clone();
        k.update(cx, |k, cx| k.build_c("make".into(), "make".into(), root, cx));
        cx.run_until_parked();
        assert_eq!(built(&k, cx), (true, None));
        std::fs::write(dir.join("Drivers/hal.c"), "int hal = 12345;\n").unwrap();
        k.update(cx, |k, cx| k.look_at_code(true, cx));
        cx.run_until_parked();
        assert_eq!(built(&k, cx), (true, Some("The code changed since: Drivers/hal.c.".into())));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The editor is another program beside Kernel, and that one is in front.
    #[cfg(unix)]
    #[gpui::test]
    fn a_green_build_loses_its_green_while_another_window_is_in_front(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let dir = project("build-aged-away");
        std::fs::write(dir.join("Makefile"), "all:\n\ttrue\n").unwrap();
        let (k, cx) = open(cx, &dir);
        let root = dir.clone();
        k.update(cx, |k, cx| k.build_c("make".into(), "make".into(), root, cx));
        cx.run_until_parked();
        assert_eq!(built(&k, cx), (true, None));
        k.update(cx, |k, _| k.away = true);
        std::fs::write(dir.join("src/main.c"), "int main(void) { return 1234567; }\n").unwrap();
        cx.executor().advance_clock(crate::state::WATCH);
        cx.run_until_parked();
        assert_eq!(built(&k, cx), (true, Some("The code changed since: src/main.c.".into())));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `int a[4]; a[4] = 1;` writes one int past the end of `a`, at line 3. Valgrind and `leaks` watch blocks from malloc
    /// and do not see it. The sanitizer build does.
    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn check_memory_finds_a_write_past_an_array_on_the_stack(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let dir = project("check-memory-stack");
        std::fs::write(dir.join("prog.c"), "int main(void) {\n    int a[4];\n    a[4] = 1;\n    return 0;\n}\n").unwrap();
        std::fs::write(dir.join("Makefile"), "prog: prog.c\n\t$(CC) -g -O0 -o prog prog.c\n").unwrap();
        let (k, cx) = open(cx, &dir);
        k.update(cx, |k, cx| k.check_memory(cx));
        cx.run_until_parked();
        k.read_with(cx, |k, _| {
            let Some(Work::Checked { report, .. }) = &k.project.as_ref().expect("the project is open").c.now else { panic!("no check was made") };
            let r = report.as_ref().as_ref().expect("the check ran");
            assert!(!r.clean, "{r:?}");
            assert!(r.findings.iter().any(|f| f.kind == quarter_cdev::memory::Kind::Overflow && f.at.as_ref().is_some_and(|a| a.line == 3)), "{r:?}");
        });
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The Makefile and the program are the project's own code: in a folder that nobody trusted neither is run.
    #[cfg(unix)]
    #[gpui::test]
    fn check_memory_waits_for_trust(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let dir = project("check-memory-trust");
        std::fs::write(dir.join("Makefile"), "all:\n\ttouch ran.mark\n").unwrap();
        let (k, cx) = open_untrusted(cx, &dir);
        k.update(cx, |k, cx| k.check_memory(cx));
        cx.run_until_parked();
        assert!(!dir.join("ran.mark").exists(), "make ran in a folder nobody trusted");
        k.read_with(cx, |k, _| assert_eq!(k.notice.as_ref().map(|n| n.text.as_str()), Some(kernel::trust::ASK)));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[cfg(unix)]
    #[gpui::test]
    fn check_memory_says_that_the_program_runs_twice(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let dir = project("check-memory-twice");
        std::fs::write(dir.join("Makefile"), "all:\n\ttrue\n").unwrap();
        let (k, cx) = open(cx, &dir);
        k.update(cx, |k, cx| {
            k.check_memory(cx);
            let Some(Work::Checking(n)) = &k.project.as_ref().expect("the project is open").c.now else { panic!("no check is under way") };
            assert!(n.contains("runs twice"), "{n}");
        });
        cx.run_until_parked();
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

/// Check memory in the window, on C programs made here. It needs make, gcc and valgrind, so it runs on Linux.
#[cfg(all(test, target_os = "linux"))]
mod hunt_window {
    use std::path::Path;
    use std::sync::Arc;

    use gpui::{Entity, TestAppContext, VisualTestContext};
    use quarter_cdev::memory::{Kind as Fault, MemReport};

    use super::*;
    use crate::filejobs::hands::*;

    fn tools() -> bool {
        let have = ["make", "gcc", "valgrind"].iter().all(|p| kernel::tools::which(p).is_some());
        if !have {
            crate::rows4::aloud("SKIPPED: Check memory is NOT proven here: make, gcc or valgrind is missing");
        }
        have
    }

    /// Runs the window's work until `until` holds.
    fn wait(k: &Entity<Kernel>, cx: &mut VisualTestContext, until: impl Fn(&Kernel) -> bool) -> bool {
        cx.executor().allow_parking();
        for _ in 0..1800 {
            cx.run_until_parked();
            if k.read_with(cx, |k, _| until(k)) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        false
    }

    /// Presses Check memory and gives back the report.
    fn checked(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Arc<Result<MemReport, String>> {
        k.update(cx, |k, cx| k.check_memory(cx));
        assert!(wait(k, cx, |k| !matches!(k.project.as_ref().and_then(|p| p.c.now.as_ref()), Some(Work::Checking(_)))), "the check never ended");
        k.read_with(cx, |k, _| match k.project.as_ref().and_then(|p| p.c.now.as_ref()) {
            Some(Work::Checked { report, .. }) => report.clone(),
            _ => panic!("no report: the build did not work"),
        })
    }

    fn c_project(tag: &str, code: &str, recipe: &str) -> std::path::PathBuf {
        let dir = project(tag);
        std::fs::write(dir.join("prog.c"), code).unwrap();
        std::fs::write(dir.join("Makefile"), format!("prog: prog.c\n\t{recipe}\n")).unwrap();
        dir
    }

    /// `a[4] = 1` in `int a[4]` on the stack. Valgrind sees nothing there. By hand: line 5 writes one past the end.
    #[gpui::test]
    fn hunt_a_write_past_a_stack_array_is_found(cx: &mut TestAppContext) {
        if !tools() {
            return;
        }
        let code = "#include <stdio.h>\nint main(void) {\n    int a[4] = {0};\n    int i = 4;\n    a[i] = 1;\n    printf(\"%d\\n\", a[0]);\n    return 0;\n}\n";
        let dir = c_project("hunt-overflow", code, "gcc -g -O0 -fno-stack-protector -o prog prog.c");
        let (k, cx) = open(cx, &dir);
        let report = checked(&k, cx);
        let r = report.as_ref().as_ref().expect("the check ran");
        assert!(!r.clean, "a clean pass was told for a write past an array: {}", r.summary);
        assert!(r.findings.iter().any(|f| f.kind == Fault::Overflow && f.at.as_ref().is_some_and(|a| a.line == 5)), "{r:#?}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The task of tasks.json gives make a variable, and only with it line 5 writes past the end of `a`. Before, plain make was
    /// checked in its place, and the green sign was shown.
    #[gpui::test]
    fn the_program_of_the_task_with_its_variable_is_checked(cx: &mut TestAppContext) {
        if !tools() {
            return;
        }
        let code = "#ifndef N\n#define N 4\n#endif\nint main(void) {\n    int a[4]; for (int i = 0; i < N; i++) a[i] = i;\n    return a[0];\n}\n";
        let dir = c_project("memory-task", code, "gcc -g -O0 $(EXTRA) -o prog prog.c");
        std::fs::create_dir_all(dir.join(".vscode")).unwrap();
        let tasks = r#"{"version": "2.0.0", "tasks": [{"label": "big", "type": "shell", "command": "make prog", "options": {"env": {"EXTRA": "-DN=5"}}, "group": {"kind": "build", "isDefault": true}}]}"#;
        std::fs::write(dir.join(".vscode/tasks.json"), tasks).unwrap();
        let (k, cx) = open(cx, &dir);
        let first = k.read_with(cx, |k, _| k.first_of(TaskGroup::Build).map(|i| k.tasks()[i].name.clone()));
        assert_eq!(first.as_deref(), Some("big"), "the Build button starts the task of the person");
        let report = checked(&k, cx);
        let r = report.as_ref().as_ref().expect("the check ran");
        assert!(r.findings.iter().any(|f| f.at.as_ref().is_some_and(|a| a.line == 5)), "{r:#?}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The Makefile names its compiler by its whole path, so the second build with checks cannot be made. The window must
    /// say that not all was checked, and not show a clean pass.
    #[gpui::test]
    fn hunt_a_half_done_check_is_not_shown_as_a_clean_pass(cx: &mut TestAppContext) {
        if !tools() {
            return;
        }
        let dir = c_project("hunt-half", "int main(void) { return 0; }\n", "/usr/bin/gcc -g -o prog prog.c");
        let (k, cx) = open(cx, &dir);
        let report = checked(&k, cx);
        let r = report.as_ref().as_ref().expect("the first check ran");
        assert!(r.summary.contains("were not looked for"), "{}", r.summary);
        cx.run_until_parked();
        assert!(drawn(cx, "memory-partly"), "the window does not say that not all was checked");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A folder nobody trusted, whose Makefile writes a file. Check memory and a C build ask first, and nothing runs.
    #[gpui::test]
    fn hunt_a_memory_check_waits_for_trust(cx: &mut TestAppContext) {
        if !tools() {
            return;
        }
        let dir = project("hunt-untrusted-make");
        std::fs::write(dir.join("Makefile"), "all:\n\ttouch ran.mark\n").unwrap();
        let (k, cx) = open_untrusted(cx, &dir);
        let ran = |dir: &Path| dir.join("ran.mark").exists();
        let asked = |k: &Entity<Kernel>, cx: &mut VisualTestContext| k.read_with(cx, |k, _| k.notice.as_ref().is_some_and(|n| n.text == kernel::trust::ASK));
        k.update(cx, |k, cx| k.check_memory(cx));
        assert!(wait(&k, cx, |k| !matches!(k.project.as_ref().and_then(|p| p.c.now.as_ref()), Some(Work::Checking(_)))));
        assert!(!ran(&dir), "Check memory ran make in a folder nobody trusted");
        assert!(asked(&k, cx), "the trust question was not asked");
        k.update(cx, |k, cx| {
            k.notice = None;
            k.build_c("make".into(), "make".into(), dir.clone(), cx);
        });
        assert!(wait(&k, cx, |k| !matches!(k.project.as_ref().and_then(|p| p.c.now.as_ref()), Some(Work::Building(_)))));
        assert!(!ran(&dir), "a C build ran make in a folder nobody trusted");
        assert!(asked(&k, cx), "the trust question was not asked");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

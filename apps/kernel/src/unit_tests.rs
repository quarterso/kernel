//! Unit tests of firmware logic on the host without a build system (row 89): `kernel-cli unit-tests FOLDER --with SOURCE.c
//! ... [--include DIR ...] [--define NAME[=VALUE] ...] [--seconds 60] [--repo PROJECT]`. A project with CMake has `host-tests`.
//!
//! Each file `test_*.c` or `*_test.c` in FOLDER is a program: it is compiled with the sources of `--with` by the computer's
//! C compiler (`CC`, else `cc`) into a new folder outside the project, and run in the project's top folder. It passes when it
//! ends with 0, and the test library in it (Unity, GoogleTest, CppUTest) counted no failure and left no case out. A program
//! that says nothing about cases passes on its end alone, as one with `assert` does; one that says it ran none, and a test in
//! C++, are Not checked.
//!
//! This builds and runs the project's own code, so the folder must be trusted.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use quarter_trials::inner::Inner;

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli unit-tests FOLDER --with SOURCE.c [--with ...] [--include DIR ...] [--define NAME[=VALUE] ...] [--seconds 60] [--repo PROJECT] [--json]\n\n  FOLDER  each test_*.c or *_test.c in it is one test program\n  --with  a source file under test, or a mock (kernel-cli mocks writes them)\n\nExit 0 all pass, 3 one failed or was not built, 5 something did not run, 2 bad input.";

/// How a program ended, and what it printed. None when it had to be stopped.
pub(crate) struct Ran {
    pub code: Option<i32>,
    pub stopped: bool,
    pub said: String,
}

/// Runs a program until it ends, `enough` is true for what it printed so far, or the time is over. It prints into a file,
/// so one that prints a lot does not wait for us.
pub(crate) fn watch(c: &mut Command, log: &Path, limit: Duration, enough: &dyn Fn(&str) -> bool) -> Result<Ran, String> {
    let file = std::fs::File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let second = file.try_clone().map_err(|e| e.to_string())?;
    let mut child = c.stdin(Stdio::null()).stdout(file).stderr(second).spawn().map_err(|e| format!("{} could not start: {e}", c.get_program().to_string_lossy()))?;
    let read = || std::fs::read(log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let start = Instant::now();
    loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok(Ran { code: s.code(), stopped: false, said: read() });
        }
        if start.elapsed() >= limit || enough(&read()) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(Ran { code: None, stopped: true, said: read() });
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A new folder outside the project, gone when this is dropped.
pub(crate) struct Room(pub PathBuf);

impl Room {
    pub(crate) fn new(name: &str) -> Result<Room, String> {
        let at = std::env::temp_dir().join(format!("kernel-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        // A folder that could not be taken away is somebody else's, who could put another program where the test is run from.
        std::fs::create_dir(&at).map_err(|e| format!("{}: {e}", at.display()))?;
        Ok(Room(at))
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// A file or folder of the project by its real path. The person said yes to this folder, so a path or a link that leads out of
/// it is not run.
pub(crate) fn own(root: &Path, rel: &Path) -> Result<PathBuf, String> {
    let real = crate::place::real(root.join(rel)).map_err(|e| format!("{}: {e}", rel.display()))?;
    if real.starts_with(root) { Ok(real) } else { Err(format!("{} is outside of {}: only what is in the trusted folder is run", rel.display(), root.display())) }
}

fn is_test(name: &str) -> bool {
    name.strip_suffix(".c").is_some_and(|n| n.starts_with("test_") || n.ends_with("_test"))
}

/// A test program in C++, which is not built here.
fn is_cpp_test(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(n, x)| ["cpp", "cc", "cxx"].contains(&x) && (n.starts_with("test_") || n.ends_with("_test")))
}

/// The C compiler of this computer by its usual name. MinGW on Windows has a `gcc` and no `cc`.
pub(crate) fn usual_cc() -> &'static str {
    if cfg!(windows) && crate::findings::find_on_path("cc").is_none() { "gcc" } else { "cc" }
}

/// Whether the test library in the program says that it ran no case at all.
fn ran_none(said: &str) -> bool {
    said.lines().any(|l| {
        let l = quarter_trials::inner::plain(l);
        let w: Vec<&str> = l.split_whitespace().collect();
        w.ends_with(&["0", "Tests", "0", "Failures", "0", "Ignored"]) || l.contains("Running 0 tests from") || l.trim().starts_with("OK (") && l.contains(" 0 ran,")
    })
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["with", "include", "define", "seconds", "repo"], &["json"], USAGE)?;
    let root = crate::place::real(o.one("repo")?.unwrap_or(".")).map_err(|e| format!("--repo: {e}"))?;
    let folder = own(&root, Path::new(&o.files(1, USAGE)?[0]))?;
    let limit = o.one("seconds")?.map_or(Ok(60), |s| s.parse::<u64>().ok().filter(|s| (1..=3600).contains(s)).ok_or("--seconds is 1 to 3600"))?;
    let names: Vec<String> = std::fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let mut tests: Vec<String> = names.iter().filter(|n| is_test(n)).cloned().collect();
    tests.sort();
    for t in &tests {
        own(&root, &folder.join(t))?;
    }
    let with: Vec<PathBuf> = o.many("with").iter().map(|w| own(&root, Path::new(w))).collect::<Result<_, _>>()?;
    if let Some(w) = with.iter().find(|w| !w.is_file()) {
        return Err(format!("--with {} is not a file", w.display()));
    }
    crate::run_task::trusted(&root)?;
    let room = Room::new("unit-tests")?;
    let cc = std::env::var("CC").ok().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| usual_cc().into());
    let mut lines = vec![];
    let (mut passed, fail) = (0, |what: &str, found: String| Line::new(verdict(what, None, found, None, None, "", answer(false)), ""));
    for (i, t) in tests.iter().enumerate() {
        let what = format!("Test {t}");
        let exe = room.0.join(format!("t{i}{}", std::env::consts::EXE_SUFFIX));
        let mut c = Command::new(&cc);
        c.args(["-g", "-Wall"]).args(o.many("include").iter().map(|d| format!("-I{}", root.join(d).display()))).args(o.many("define").iter().map(|d| format!("-D{d}")));
        c.arg("-I").arg(&folder).arg("-o").arg(&exe).arg(folder.join(t)).args(&with).arg("-lm").current_dir(&root).stdin(Stdio::null());
        let built = c.output().map_err(|e| format!("{cc} could not start: {e}"))?;
        if !built.status.success() {
            let text = String::from_utf8_lossy(&built.stderr).into_owned();
            let why = text.lines().find(|l| l.contains("error") || l.contains("undefined")).or(text.lines().next()).unwrap_or("no message").trim().to_string();
            lines.push(fail(&what, format!("not built: {why}")));
            continue;
        }
        let r = watch(Command::new(&exe).current_dir(&root), &room.0.join("said"), Duration::from_secs(limit), &|_| false)?;
        let inner = Inner::of(&r.said);
        let first = r.said.lines().find(|l| l.contains(":FAIL") || l.contains("ssert") || l.contains("Failure")).map_or(String::new(), |l| format!(": {}", l.trim()));
        lines.push(match r.code {
            _ if r.stopped => fail(&what, format!("did not end in {limit} s and was stopped")),
            None => fail(&what, format!("was ended by a signal{first}")),
            Some(0) if inner.failed > 0 => fail(&what, inner.against().unwrap_or_default() + &first),
            Some(0) if inner.left > 0 => Line::open(&what, inner.against().unwrap_or_default()),
            Some(0) if ran_none(&r.said) => Line::open(&what, "the program ended with 0 and says that it ran no case"),
            Some(0) => {
                passed += 1;
                Line::new(verdict(&what, None, "passed, built from the files as they are".into(), None, None, "", answer(true)), "")
            }
            // Windows has no signals: a crash is an exit code of this form, such as 0xC0000005 for memory that is not its own.
            Some(n) if cfg!(windows) && (n as u32) >> 28 == 0xC => fail(&what, format!("crashed, and Windows ended it with {:#010X}{first}", n as u32)),
            Some(n) => fail(&what, format!("ended with {n}{first}")),
        });
    }
    for n in names.iter().filter(|n| is_cpp_test(n)) {
        lines.push(Line::open(&format!("Test {n}"), "it is C++, which is not built here: kernel-cli host-tests runs it from a CMake project"));
    }
    if tests.is_empty() {
        lines.push(Line::open("Tests", format!("no test_*.c or *_test.c in {}", folder.display())));
    }
    let out = Out { title: "Unit tests on the host".into(), head: vec![], facts: vec![("test programs".into(), format!("{passed} passed of {}", tests.len()))], lines, notes: vec!["the logic runs on this computer: sizes of int and long, and the hardware, are not those of the chip".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A folder of the same name that cannot be emptied, as another person of the computer can make one, was used as it was.
    #[test]
    fn a_folder_that_is_there_already_is_not_used() {
        use std::os::unix::fs::PermissionsExt;
        let at = std::env::temp_dir().join(format!("kernel-room-test-{}", std::process::id()));
        let inner = at.join("held");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("t0"), "theirs").unwrap();
        let rights = |mode| std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(mode));
        rights(0o500).unwrap();
        // Root can empty it, and then the folder is new.
        let fresh = match Room::new("room-test") {
            Ok(room) => !room.0.join("held").exists(),
            Err(_) => true,
        };
        let _ = rights(0o700);
        let _ = std::fs::remove_dir_all(&at);
        assert!(fresh);
    }
}

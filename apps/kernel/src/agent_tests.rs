//! What a shell command of an agent is, a test run, a build or a flash, and how a test run ended. `agent_log` asks it.
//!
//! The exit code in the log is that of the whole command. It is the test's own only when the test stands in no pipe and every
//! command after it is joined by `&&`. In `cargo test | tail -5` it is the one of `tail`, and it is not trusted then, with or
//! without `pipefail`. The output in the log is read instead: a pass needs the last summary of a known runner, with a count
//! above zero, no failing summary, and an output that is not cut and that no filter may have taken a failing line from.

use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Test,
    Narrow,
    Build,
    Flash,
    /// Sets up a build, or watches or resets a board.
    Other,
    /// Run outside the project.
    Away,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Runner {
    Cargo,
    Pytest,
    Unittest,
    Go,
    Npm,
    Ctest,
    /// `make test` and the like: the output is of the runner that it starts.
    Make,
    Pio,
    Twister,
    /// No test runner.
    Silent,
}

/// How a run ended, as far as the log shows it.
#[derive(Clone, PartialEq, Debug)]
pub enum End {
    /// By its exit code, or by its output, and then with what the output counted ("3 tests").
    Passed(Option<String>),
    Failed,
    /// Not shown, and why.
    Open(String),
}

/// The numbers in the summary of a test run.
pub struct Counts {
    pub passed: u64,
    pub skipped: u64,
    /// Something failed.
    pub bad: bool,
    /// This runner always writes how many it skipped, so none is none.
    pub sure: bool,
}

/// One test run, build or flash in a shell command.
pub struct Run {
    pub kind: Kind,
    pub exts: &'static [&'static str],
    /// The run without its pipe, so that it is known again when it is typed with another one.
    pub key: String,
    runner: Runner,
    /// Exit code 0 of the whole command says that this run ended without error.
    own: bool,
    /// Another command of the line may be the one that failed.
    others: bool,
    /// Another command of the line may have printed what stands in the output.
    mixed: bool,
    /// What may keep a failing line out of the output.
    hidden: Option<String>,
    /// A later command of the line may have changed source files.
    changed: bool,
    /// It runs the program that an earlier build left, and builds nothing itself.
    pub prebuilt: bool,
    /// A build before it in the line may fail, and the line goes on to the test all the same.
    loose: bool,
    /// What that build says is not all in the output.
    unseen: bool,
}

// ---- the shell command

/// One command between two pipes.
#[derive(Default)]
struct Part {
    /// Without their quotes.
    words: Vec<String>,
    /// The files that `>` writes.
    files: Vec<String>,
}

/// What stands between `&&`, `;` and line ends.
struct Step {
    parts: Vec<Part>,
    /// Joined to the next one by `&&`.
    and: bool,
}

fn new_step() -> Step {
    Step { parts: vec![Part::default()], and: false }
}

/// Puts the word that was read where it belongs.
fn close(word: &mut Option<String>, to_file: &mut bool, steps: &mut [Step]) {
    let Some(w) = word.take() else { return };
    if let Some(p) = steps.last_mut().and_then(|s| s.parts.last_mut()) {
        if *to_file { p.files.push(w) } else { p.words.push(w) }
    }
    *to_file = false;
}

/// The commands of a line. None when it holds more than words, quotes, `|`, `&&`, `;`, line ends and `>`: what it runs is then
/// not known well enough.
fn steps(command: &str) -> Option<Vec<Step>> {
    if command.contains('`') || command.contains("$(") {
        return None;
    }
    let mut out = vec![new_step()];
    let mut word: Option<String> = None;
    let mut to_file = false;
    let mut chars = command.trim().chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let w = word.get_or_insert_with(String::new);
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => w.push(c),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_with(String::new);
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' if chars.peek() == Some(&'"') => {
                            chars.next();
                            w.push('"');
                        }
                        c => w.push(c),
                    }
                }
            }
            '\\' => match chars.next()? {
                // A line that goes on.
                '\n' => close(&mut word, &mut to_file, &mut out),
                c => word.get_or_insert_with(String::new).push(c),
            },
            '#' if word.is_none() => {
                while chars.peek().is_some_and(|c| *c != '\n') {
                    chars.next();
                }
            }
            '>' => {
                // `2>`: the number is no word of the command.
                if word.as_deref().is_some_and(number) {
                    word = None;
                }
                close(&mut word, &mut to_file, &mut out);
                if chars.peek() == Some(&'>') {
                    chars.next();
                }
                if chars.peek() == Some(&'&') {
                    chars.next();
                    // Only `>&1` and `>&2`: both are in the output of the log.
                    if !matches!(chars.next()?, '1' | '2') {
                        return None;
                    }
                } else {
                    to_file = true;
                }
            }
            '<' | '(' | ')' => return None,
            '&' => {
                close(&mut word, &mut to_file, &mut out);
                match chars.next()? {
                    '&' => {
                        out.last_mut()?.and = true;
                        out.push(new_step());
                    }
                    '>' => to_file = true,
                    _ => return None,
                }
            }
            '|' => {
                close(&mut word, &mut to_file, &mut out);
                match chars.peek() {
                    Some('|') => return None,
                    Some('&') => {
                        chars.next();
                    }
                    _ => {}
                }
                out.last_mut()?.parts.push(Part::default());
            }
            ';' | '\n' => {
                close(&mut word, &mut to_file, &mut out);
                // Not for an empty line, or for one that goes on after `&&` or `|`.
                if !out.last()?.parts.last()?.words.is_empty() {
                    out.push(new_step());
                }
            }
            c if c.is_whitespace() => close(&mut word, &mut to_file, &mut out),
            c => word.get_or_insert_with(String::new).push(c),
        }
    }
    close(&mut word, &mut to_file, &mut out);
    if out.len() > 1 && out.last()?.parts.len() == 1 && out.last()?.parts[0].words.is_empty() {
        out.pop();
    }
    (!to_file && out.iter().flat_map(|s| &s.parts).all(|p| !p.words.is_empty())).then_some(out)
}

fn number(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

// ---- which tool it is

struct Tool {
    kind: Kind,
    exts: &'static [&'static str],
    runner: Runner,
    /// The folder that the command names for its tests.
    dir: Option<String>,
    /// It may change source files.
    touches: bool,
}

/// The command itself, without what stands before it: `RUST_BACKTRACE=1`, `time`, `timeout 300`, `uv run`. A variable that is
/// not known here may pick tests, and stays.
fn bare(words: &[String]) -> &[String] {
    const SAFE: [&str; 13] = ["RUST_BACKTRACE", "RUST_LOG", "CARGO_TERM_COLOR", "CARGO_TARGET_DIR", "CTEST_OUTPUT_ON_FAILURE", "CTEST_PARALLEL_LEVEL", "CI", "NO_COLOR", "FORCE_COLOR", "PYTHONPATH", "VERBOSE", "CC", "CXX"];
    let safe = |w: &str| w.split_once('=').is_some_and(|(name, _)| SAFE.contains(&name));
    let mut rest = words;
    loop {
        rest = match rest {
            [w, more @ ..] if w.as_str() == "time" || safe(w.as_str()) => more,
            [w, n, more @ ..] if w.as_str() == "timeout" && number(n.trim_end_matches(['s', 'm'])) => more,
            [w, run, more @ ..] if w.as_str() == "uv" && run.as_str() == "run" => more,
            _ => return rest,
        };
    }
}

const C: &[&str] = &["c", "h", "cpp", "hpp", "cc", "cxx", "s", "ino"];
/// What runs on a board.
const BOARD: &[&str] = &["c", "h", "cpp", "hpp", "cc", "cxx", "s", "ino", "rs"];
const RS: &[&str] = &["rs"];
const PY: &[&str] = &["py"];
const JS: &[&str] = &["js", "ts", "tsx", "jsx"];

/// The endings of all files of the language of this one. None when it is no code.
pub fn family(ext: &str) -> Option<&'static [&'static str]> {
    [C, RS, PY, JS, &["go"]].into_iter().find(|f| f.contains(&ext))
}

fn plain(kind: Kind, exts: &'static [&'static str]) -> Option<Tool> {
    Some(Tool { kind, exts, runner: Runner::Silent, dir: None, touches: false })
}

/// The words that follow an option, up to the next option.
fn after<'a>(rest: &[&'a str], names: &[&str]) -> Vec<&'a str> {
    let mut out = vec![];
    let mut on = false;
    for w in rest {
        if w.starts_with('-') {
            on = names.contains(w);
        } else if on {
            out.push(*w);
        }
    }
    out
}

/// What the targets of a build ask for, and whether one of them may change source files: `make format` may, and so may each
/// target that is not known.
fn aims(targets: &[&str]) -> (Kind, bool) {
    const KNOWN: [&str; 11] = ["all", "test", "check", "build", "app", "firmware", "size", "elf", "hex", "bin", "run"];
    let clean = |t: &str| ["clean", "fullclean", "distclean"].contains(&t);
    let flash = |t: &str| t.split(['-', '_']).any(|p| ["flash", "upload", "uploadfs", "program"].contains(&p));
    let known = |t: &str| clean(t) || flash(t) || KNOWN.contains(&t) || [".elf", ".hex", ".bin"].iter().any(|e| t.ends_with(e));
    let kind = if targets.iter().any(|t| matches!(*t, "test" | "check")) {
        Kind::Test
    } else if targets.iter().any(|t| flash(t)) {
        Kind::Flash
    } else if !targets.is_empty() && targets.iter().all(|t| clean(t)) {
        Kind::Other
    } else {
        Kind::Build
    };
    (kind, !targets.iter().all(|t| known(t)))
}

fn make(rest: &[&str]) -> Option<Tool> {
    let (mut targets, mut dir, mut narrow) = (vec![], None, false);
    let mut words = rest.iter().copied().peekable();
    while let Some(w) = words.next() {
        match w {
            "-n" | "--dry-run" | "--just-print" | "-q" | "--question" | "-t" | "--touch" | "-h" | "--help" | "-v" | "--version" => return None,
            "-C" | "--directory" => dir = words.next().map(String::from),
            "-j" => {
                words.next_if(|n| number(n));
            }
            "-s" | "--silent" | "-B" | "-w" | "--no-print-directory" | "V=1" | "VERBOSE=1" => {}
            w if w.starts_with("-j") => {}
            // `TEST=ramp` picks tests, and `-i` goes on after a failure.
            w if w.starts_with('-') || w.contains('=') => narrow = true,
            w => targets.push(w),
        }
    }
    let (kind, touches) = aims(&targets);
    let kind = if kind == Kind::Test && narrow { Kind::Narrow } else { kind };
    Some(Tool { kind, exts: C, runner: Runner::Make, dir, touches })
}

fn ninja(rest: &[&str]) -> Option<Tool> {
    let (mut targets, mut dir) = (vec![], None);
    let mut words = rest.iter().copied();
    while let Some(w) = words.next() {
        match w {
            "-C" => dir = words.next().map(String::from),
            "-j" => {
                words.next();
            }
            "-v" | "--verbose" | "--quiet" => {}
            w if w.starts_with("-j") => {}
            // -n runs nothing, -t is a tool of ninja, and -k goes on after a failure.
            w if w.starts_with('-') => return None,
            w => targets.push(w),
        }
    }
    let (kind, touches) = aims(&targets);
    Some(Tool { kind, exts: C, runner: Runner::Make, dir, touches })
}

fn cmake(rest: &[&str]) -> Option<Tool> {
    match rest {
        ["--build", more @ ..] => {
            if more.iter().any(|w| w.starts_with("--target=")) {
                return None;
            }
            // What stands after `--` goes to make or ninja.
            let (own, theirs) = more.split_at(more.iter().position(|w| *w == "--").unwrap_or(more.len()));
            let (kind, touches) = aims(&after(own, &["--target", "-t"]));
            // With `--preset` the folder is not in the command.
            let dir = own.first().filter(|d| !d.starts_with('-')).map(|d| d.to_string());
            let kind = if kind == Kind::Test && (theirs.iter().skip(1).any(|w| !w.starts_with("-j")) || dir.is_none()) { Kind::Narrow } else { kind };
            Some(Tool { kind, exts: C, runner: Runner::Make, dir, touches })
        }
        [first, ..] if !["-E", "-P", "--install", "--open", "--workflow", "--help", "--version"].contains(first) => plain(Kind::Other, C),
        _ => None,
    }
}

fn ctest(rest: &[&str]) -> Option<Tool> {
    let (mut dir, mut narrow) = (None, false);
    let mut words = rest.iter().copied().peekable();
    while let Some(w) = words.next() {
        match w {
            "-N" | "-h" | "--help" | "--version" | "--print-labels" => return None,
            w if w.starts_with("--show-only") => return None,
            "--test-dir" => dir = words.next().map(String::from),
            "-C" | "--build-config" | "--timeout" | "--output-junit" => {
                words.next();
            }
            "-j" | "--parallel" => {
                words.next_if(|n| number(n));
            }
            "-V" | "-VV" | "--verbose" | "--extra-verbose" | "--output-on-failure" | "-Q" | "--quiet" | "--progress" | "--stop-on-failure" | "--schedule-random" | "--no-tests=error" => {}
            w if w.starts_with("-j") => {}
            // -R, -E, -L, -LE, -I, --rerun-failed, --preset, and each option that is not known.
            _ => narrow = true,
        }
    }
    Some(Tool { kind: if narrow { Kind::Narrow } else { Kind::Test }, exts: C, runner: Runner::Ctest, dir, touches: false })
}

fn twister(rest: &[&str]) -> Option<Tool> {
    let (mut dir, mut kind) = (None, Kind::Test);
    let mut words = rest.iter().copied();
    while let Some(w) = words.next() {
        match w {
            "-h" | "--help" | "--list-tests" | "--list-tags" | "--dry-run" | "-y" => return None,
            "-b" | "--build-only" | "--cmake-only" => return plain(Kind::Build, C),
            "-T" | "--testsuite-root" if dir.is_none() => dir = words.next().map(String::from),
            // The platform picks where the tests run, not which of them.
            "-p" | "--platform" | "-O" | "--outdir" | "-j" | "--jobs" | "--device-serial" | "--device-serial-baud" | "--hardware-map" | "--timeout-multiplier" => {
                words.next();
            }
            "-v" | "-vv" | "-vvv" | "-i" | "--inline-logs" | "-c" | "--clobber-output" | "-n" | "--no-clean" | "--integration" | "-G" | "--device-testing" => {}
            w if w.starts_with("--west-flash") => {}
            _ => kind = Kind::Narrow,
        }
    }
    // Without -T it runs the tests of Zephyr.
    let kind = if dir.is_none() { Kind::Narrow } else { kind };
    Some(Tool { kind, exts: C, runner: Runner::Twister, dir, touches: false })
}

fn pio(rest: &[&str]) -> Option<Tool> {
    match rest {
        ["test", more @ ..] => {
            let (mut dir, mut kind) = (None, Kind::Test);
            let mut words = more.iter().copied();
            while let Some(w) = words.next() {
                match w {
                    "-h" | "--help" | "--list-tests" => return None,
                    "--without-testing" => return plain(Kind::Build, C),
                    "-d" | "--project-dir" => dir = words.next().map(String::from),
                    // The environment picks the board, not the tests.
                    "-e" | "--environment" | "--upload-port" | "--test-port" => {
                        words.next();
                    }
                    "-v" | "-vv" | "-vvv" | "--verbose" => {}
                    // -f and -i pick tests.
                    _ => kind = Kind::Narrow,
                }
            }
            Some(Tool { kind, exts: C, runner: Runner::Pio, dir, touches: false })
        }
        ["run", more @ ..] => {
            let (kind, touches) = aims(&after(more, &["-t", "--target"]));
            // A target of PlatformIO that is called test is not `pio test`.
            let kind = if kind == Kind::Test { Kind::Build } else { kind };
            Some(Tool { touches, ..plain(kind, C)? })
        }
        ["upload", ..] => plain(Kind::Flash, C),
        ["device", "monitor" | "list", ..] => plain(Kind::Other, C),
        _ => None,
    }
}

fn idf(rest: &[&str]) -> Option<Tool> {
    let mut kind: Option<Kind> = None;
    let mut touches = false;
    let mut words = rest.iter().copied();
    while let Some(w) = words.next() {
        match w {
            "-p" | "--port" | "-b" | "--baud" | "-B" | "--build-dir" | "-C" | "--project-dir" => {
                words.next();
            }
            "-v" | "--verbose" | "--ccache" | "--no-ccache" => {}
            w if w.starts_with("-D") => {}
            "build" | "app" | "all" | "bootloader" | "size" | "size-components" if kind != Some(Kind::Flash) => kind = Some(Kind::Build),
            "build" | "app" | "all" | "bootloader" | "size" | "size-components" => {}
            "flash" | "app-flash" | "bootloader-flash" | "erase-flash" | "erase_flash" => kind = Some(Kind::Flash),
            "monitor" | "clean" | "fullclean" | "reconfigure" => kind = kind.or(Some(Kind::Other)),
            // It writes sdkconfig.
            "set-target" => {
                words.next();
                kind = kind.or(Some(Kind::Other));
                touches = true;
            }
            // menuconfig, and what is not known here, may write files of the project.
            _ => return None,
        }
    }
    Some(Tool { touches, ..plain(kind?, C)? })
}

/// What the first command of a pipe is. None when it is not known.
fn tool(words: &[String]) -> Option<Tool> {
    let w: Vec<&str> = bare(words).iter().map(String::as_str).collect();
    match w.as_slice() {
        ["ctest", rest @ ..] => ctest(rest),
        ["cmake", rest @ ..] => cmake(rest),
        ["make" | "gmake", rest @ ..] => make(rest),
        ["ninja", rest @ ..] => ninja(rest),
        ["cargo", "clean", ..] => plain(Kind::Other, RS),
        ["cargo", "fmt", rest @ ..] if rest.contains(&"--check") => plain(Kind::Other, RS),
        ["west", "build", rest @ ..] => {
            let (kind, touches) = aims(&after(rest, &["-t", "--target"]));
            let kind = if kind == Kind::Test { Kind::Build } else { kind };
            Some(Tool { touches, ..plain(kind, C)? })
        }
        ["west", "twister", rest @ ..] => twister(rest),
        ["west", "flash", ..] => plain(Kind::Flash, C),
        ["idf.py", rest @ ..] => idf(rest),
        ["pio" | "platformio", rest @ ..] => pio(rest),
        ["openocd", rest @ ..] => {
            // -c "program app.elf verify reset exit"
            let program = rest.iter().any(|w| w.split([' ', ';']).any(|w| matches!(w, "program" | "flash")));
            plain(if program { Kind::Flash } else { Kind::Other }, BOARD)
        }
        ["probe-rs", "run" | "download", ..] => plain(Kind::Flash, BOARD),
        ["probe-rs", "attach" | "info" | "list" | "reset" | "erase", ..] => plain(Kind::Other, BOARD),
        ["st-flash", rest @ ..] if rest.contains(&"write") => plain(Kind::Flash, BOARD),
        ["st-flash", rest @ ..] if rest.iter().any(|w| matches!(*w, "reset" | "erase")) => plain(Kind::Other, BOARD),
        ["esptool" | "esptool.py", rest @ ..] | ["python" | "python3", "-m", "esptool", rest @ ..] => {
            if rest.iter().any(|w| matches!(*w, "write_flash" | "write-flash")) {
                plain(Kind::Flash, BOARD)
            } else if rest.iter().any(|w| matches!(*w, "erase_flash" | "erase-flash" | "chip_id" | "chip-id" | "flash_id" | "flash-id")) {
                plain(Kind::Other, BOARD)
            } else {
                None
            }
        }
        w => simple(w),
    }
}

/// The runners and builders of which only the first words count.
fn simple(words: &[&str]) -> Option<Tool> {
    let known: [(&str, Kind, Runner, &'static [&'static str]); 12] = [
        ("cargo test", Kind::Test, Runner::Cargo, RS),
        ("cargo build", Kind::Build, Runner::Silent, RS),
        ("cargo check", Kind::Build, Runner::Silent, RS),
        ("cargo clippy", Kind::Build, Runner::Silent, RS),
        ("pytest", Kind::Test, Runner::Pytest, PY),
        ("python -m pytest", Kind::Test, Runner::Pytest, PY),
        ("python3 -m pytest", Kind::Test, Runner::Pytest, PY),
        ("python -m unittest", Kind::Test, Runner::Unittest, PY),
        ("python3 -m unittest", Kind::Test, Runner::Unittest, PY),
        ("go test", Kind::Test, Runner::Go, &["go"]),
        ("npm test", Kind::Test, Runner::Npm, JS),
        ("npm run test", Kind::Test, Runner::Npm, JS),
    ];
    let (start, kind, runner, exts) = known.into_iter().find(|(k, _, _, _)| {
        let k: Vec<&str> = k.split(' ').collect();
        words.len() >= k.len() && words[..k.len()] == k[..]
    })?;
    let rest = &words[start.split(' ').count()..];
    // `pytest -n 4` runs the tests in four processes. For the others -n is a run that does nothing.
    let split = runner == Runner::Pytest;
    if rest.iter().any(|w| ["--no-run", "--collect-only", "--help", "-h", "-N", "--dry-run", "--version", "--list", "clean"].contains(w) || *w == "-n" && !split) {
        return None;
    }
    // Options that change what is printed, or how the tests are built and run, and leave no test out.
    const WIDE: [&str; 26] = [
        "-q", "--quiet", "-v", "-vv", "--verbose", "--release", "--workspace", "--all", "./...", "--all-targets", "-j", "--all-features", "--locked", "--offline", "--no-fail-fast", "--", "--nocapture", "--show-output", "-x", "-s", "--no-header",
        "--tb=short", "--tb=line", "--tb=no", "-race", "-count=1",
    ];
    let count = |i: usize, w: &str| i > 0 && (rest[i - 1] == "-j" && number(w) || split && rest[i - 1] == "-n" && (number(w) || w == "auto"));
    let wide = |i: usize, w: &str| WIDE.contains(&w) || w.strip_prefix("-j").is_some_and(number) || split && w == "-n" || count(i, w) || w.starts_with("--test-threads=") || runner == Runner::Unittest && w == "discover";
    // They say for what the tests are built. The word after them is their value.
    let value = |w: &str| runner == Runner::Cargo && ["--target", "--features"].contains(&w);
    let all = rest.iter().enumerate().all(|(i, w)| wide(i, w) || value(w) || i > 0 && value(rest[i - 1]));
    // Without ./... Go tests one folder.
    let narrow = kind == Kind::Test && (!all || runner == Runner::Go && !rest.contains(&"./..."));
    Some(Tool { kind: if narrow { Kind::Narrow } else { kind }, exts, runner, dir: None, touches: rest.contains(&"--fix") })
}

// ---- what stands around it

/// A log that a run writes, and no file of the project that a build or a test could use.
fn is_log(file: &str) -> bool {
    let p = Path::new(file);
    let name = p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    let ext = p.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
    let named = ["log", "out", "txt"].contains(&ext.as_str()) || ext.is_empty() && file.starts_with("/tmp/");
    file == "/dev/null" || named && !["CMakeLists.txt", "Makefile"].contains(&name.as_str())
}

/// A command behind a pipe that writes nothing but a log.
fn filter(p: &Part) -> bool {
    let w: Vec<&str> = p.words.iter().map(String::as_str).collect();
    p.files.iter().all(|f| is_log(f))
        && match w.as_slice() {
            ["tee", files @ ..] => files.iter().all(|f| *f == "-a" || is_log(f)),
            ["tail" | "head" | "cat" | "grep" | "egrep" | "rg" | "wc" | "cut" | "tr", ..] => true,
            _ => false,
        }
}

/// A command that sets something up for the next one and writes no file.
fn sets_up(words: &[String]) -> bool {
    let w: Vec<&str> = words.iter().map(String::as_str).collect();
    match w.as_slice() {
        ["cd" | "set" | "mkdir" | "true" | "sleep", ..] => true,
        // A fresh start of the build.
        ["rm", flag, dirs @ ..] if flag.starts_with('-') => !dirs.is_empty() && dirs.iter().all(|d| build_folder(d.trim_start_matches("./"))),
        // The scripts by which ESP-IDF, Zephyr and Python set their paths.
        ["source" | ".", file] => ["export.sh", "zephyr-env.sh", "activate"].iter().any(|n| Path::new(file).ends_with(n)),
        _ => false,
    }
}

/// Whether every command of the line is known, and none of them writes more than what it builds and a log.
fn known(steps: &[Step]) -> bool {
    steps.iter().all(|s| {
        let first = &s.parts[0];
        let start = if tool(&first.words).is_some() {
            first.files.iter().all(|f| is_log(f))
        } else {
            first.files.iter().all(|f| f == "/dev/null") && (sets_up(&first.words) || crate::agent_log::only_reads(&first.words.join(" ")))
        };
        start && s.parts[1..].iter().all(filter)
    })
}

/// Whether a command only tests, builds, flashes and reads: no source file is another one after it.
pub fn changes_nothing(command: &str) -> bool {
    steps(command).is_some_and(|s| known(&s) && !s.iter().filter_map(|s| tool(&s.parts[0].words)).any(|t| t.touches))
}

/// Whether a line that `runs` cannot take apart names a test for files with this ending: `cargo test || true`, `(cd build &&
/// ctest)`, `if ctest; then ...`, `TESTS=ramp make test`.
pub fn names_test(command: &str, ext: &str) -> bool {
    if steps(command).is_some_and(|s| known(&s)) {
        return false;
    }
    command.split([';', '|', '&', '\n', '(', ')', '{', '}']).any(|part| {
        let words: Vec<String> = part.split_whitespace().skip_while(|w| w.contains('=') || ["if", "then", "else", "do", "while", "until", "!"].contains(w)).map(String::from).collect();
        tool(&words).is_some_and(|t| matches!(t.kind, Kind::Test | Kind::Narrow) && t.exts.contains(&ext))
    })
}

/// Whether a filter behind a pipe may hide that the run failed.
fn hides(p: &Part, runner: Runner) -> bool {
    let w: Vec<&str> = p.words.iter().map(String::as_str).collect();
    if !p.files.is_empty() {
        return true;
    }
    match w.as_slice() {
        ["tee", ..] | ["cat"] | ["tail"] => false,
        // The end of the output is there. `tail -5 old.log` reads another file, and `-c` cuts within a line.
        ["tail", "-n", n] => !number(n.trim_start_matches(['-', '+'])),
        ["tail", n] => !n.strip_prefix("-n").or_else(|| n.strip_prefix(['-', '+'])).is_some_and(number),
        ["grep" | "egrep", rest @ ..] => {
            // What a failed run writes, and the filter has to let through. Of the others, one line holds the whole count.
            let fell: &[&str] = match runner {
                Runner::Cargo => &["test result: FAILED. 1 passed; 1 failed;", "error: test failed, to rerun pass"],
                Runner::Go => &["FAIL"],
                Runner::Pytest | Runner::Twister => &[],
                _ => return true,
            };
            let (flags, words): (Vec<&str>, Vec<&str>) = rest.iter().copied().partition(|w| w.starts_with('-'));
            let [pattern] = words[..] else { return true };
            if flags.iter().any(|f| !["-E", "-i", "-iE", "-Ei"].contains(f)) {
                return true;
            }
            let same = |s: &str| if flags.iter().any(|f| f.contains('i')) { s.to_lowercase() } else { s.to_string() };
            let pattern = same(pattern);
            let parts: Vec<&str> = pattern.split('|').map(|p| p.trim_matches(|c: char| c == '\\' || c == '^' || c == '(' || c == ')')).filter(|p| !p.is_empty()).collect();
            fell.iter().any(|f| !parts.iter().any(|p| same(f).contains(*p)))
        }
        _ => true,
    }
}

/// Whether a command of the line prints nothing that could be taken for the summary of a test.
fn silent(s: &Step) -> bool {
    let words = &s.parts[0].words;
    if s.parts[1..].iter().any(|p| hides(p, Runner::Silent)) {
        return false;
    }
    let said = words.join(" ").to_lowercase();
    let quiet = ["ls", "pwd", "which", "git add", "git status"].iter().any(|q| said == *q || said.starts_with(&format!("{q} ")));
    quiet || sets_up(words) || tool(words).is_some_and(|t| !matches!(t.kind, Kind::Test | Kind::Narrow)) || words[0] == "echo" && !["pass", "ok", "fail", "test"].iter().any(|w| said.contains(w))
}

/// A path with `.` and `..` taken out by its words.
fn flat(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Whether a folder of this name in the top folder of the project is for what a build makes.
fn build_name(n: &str) -> bool {
    n == "out" || n == "build" || n == "_build" || n.starts_with("build-") || n.starts_with("build_") || n.starts_with("cmake-build")
}

/// Whether this folder of the project is the top of its CMake build, by its name: `build`, `build/debug`, `out/build/arm-debug`.
/// `build/tests` is a part of one, and `ctest` runs only that part there.
fn build_folder(below: &str) -> bool {
    let low = below.to_lowercase();
    let mut names = low.split(['/', '\\']).filter(|n| !n.is_empty());
    names.next().is_some_and(build_name) && names.all(|n| ["build", "debug", "release", "relwithdebinfo", "minsizerel"].contains(&n) || n.ends_with("-debug") || n.ends_with("-release"))
}

/// The test runs, builds and flashes of a command. None of them when something else in it is not known. `cwd` is where the
/// session was: a test run is a whole one only in the top folder of the project, and with CMake also in its build folder.
pub fn runs(command: &str, repo: &Path, cwd: &str) -> Vec<Run> {
    let Some(steps) = steps(command).filter(|s| known(s)) else { return vec![] };
    let mut dir = if cwd.is_empty() { repo.to_path_buf() } else { PathBuf::from(cwd) };
    let mut out = vec![];
    for (i, s) in steps.iter().enumerate() {
        let first = &s.parts[0];
        // In a pipe `cd` moves only its own part.
        if first.words[0] == "cd" && s.parts.len() == 1 {
            dir = dir.join(first.words.get(1).map_or("/", String::as_str));
        }
        let Some(t) = tool(&first.words) else { continue };
        let at = t.dir.as_ref().map_or_else(|| dir.clone(), |d| dir.join(d));
        let below = crate::place::below(&flat(repo), &flat(&at));
        let whole = |b: &str| {
            b.is_empty()
                || match t.runner {
                    // CMake writes its cache to the top folder of a build, whatever that is called: `build/host`.
                    Runner::Ctest | Runner::Make => build_folder(b) || b.split('/').next().is_some_and(build_name) && at.join("CMakeCache.txt").is_file(),
                    Runner::Twister => ["tests", "test"].contains(&b),
                    _ => false,
                }
        };
        let kind = match &below {
            None => Kind::Away,
            Some(b) if t.kind == Kind::Test && !whole(b) => Kind::Narrow,
            _ => t.kind,
        };
        let other = |n: usize| n != i && tool(&steps[n].parts[0].words).is_some_and(|t| matches!(t.kind, Kind::Test | Kind::Narrow));
        let hidden = if first.files.is_empty() { s.parts[1..].iter().find(|p| hides(p, t.runner)).map(|p| p.words.join(" ")) } else { Some(format!("> {}", first.files[0])) };
        let prebuilt = t.runner == Runner::Ctest || t.runner == Runner::Make && below.as_ref().is_some_and(|b| !b.is_empty());
        // The builds before it whose failure does not stop the line: in a pipe, or with a `;` behind them.
        let builds: Vec<&Step> = (0..i).filter(|n| tool(&steps[*n].parts[0].words).is_some_and(|t| t.kind == Kind::Build) && !(steps[*n].parts.len() == 1 && steps[*n..i].iter().all(|s| s.and))).map(|n| &steps[n]).collect();
        out.push(Run {
            kind,
            exts: t.exts,
            key: format!("{} in {}", first.words.join(" "), at.display()),
            runner: t.runner,
            own: s.parts.len() == 1 && steps[i..steps.len() - 1].iter().all(|s| s.and),
            others: i + 1 < steps.len() || (0..steps.len()).any(other),
            mixed: steps.iter().enumerate().any(|(n, s)| n != i && !silent(s)),
            hidden,
            changed: steps[i + 1..].iter().filter_map(|s| tool(&s.parts[0].words)).any(|t| t.touches),
            prebuilt,
            loose: prebuilt && !builds.is_empty(),
            unseen: builds.iter().any(|b| !b.parts[0].files.is_empty() || b.parts[1..].iter().any(|p| hides(p, Runner::Silent))),
        });
    }
    out
}

impl Run {
    /// How it ended. `failed` is what the log says of the whole command, `output` what it printed.
    pub fn end(&self, failed: Option<bool>, output: Option<&str>) -> End {
        let end = self.ending(failed, output);
        if !self.loose || end == End::Failed {
            return end;
        }
        // The tests of the old program pass also when the new one did not build.
        match output {
            Some(o) if build_failed(o) => End::Open("the build before it in the same line failed, so it may have tested the old program".to_string()),
            Some(o) if !self.unseen && !is_cut(o) => end,
            _ if !matches!(end, End::Passed(_)) => end,
            _ => End::Open("the log does not show whether the build before it in the same line worked. If it failed, the old program was tested".to_string()),
        }
    }

    /// What its output counts. None when the output is cut, filtered or of more than this run, or holds no summary.
    pub fn counts(&self, output: Option<&str>) -> Option<Counts> {
        let output = output.filter(|o| !self.mixed && self.hidden.is_none() && !is_cut(o))?;
        let s = read(self.runner, output);
        s.any.then_some(Counts { passed: s.passed, skipped: s.skipped, bad: s.bad, sure: matches!(self.runner, Runner::Pytest | Runner::Unittest) })
    }

    fn ending(&self, failed: Option<bool>, output: Option<&str>) -> End {
        let open = |why: &str| End::Open(why.to_string());
        let Some(failed) = failed else { return open("its result is not in the log") };
        if self.changed {
            return open("a later command of the same line may have changed source files");
        }
        let cut = output.is_some_and(is_cut);
        let seen = output.map_or_else(Seen::default, |o| read(self.runner, o));
        if self.own {
            return match failed {
                true if seen.bad && !self.mixed || !self.others => End::Failed,
                true => open("the line ended with an error, and the log does not show which of its commands failed"),
                false if seen.bad => open("it ended without error although its output holds a failing summary"),
                false if seen.any && seen.passed == 0 && !cut => open("its output says that no test ran"),
                false => End::Passed(None),
            };
        }
        if self.mixed {
            return open("the exit code is not the test's own, and another command of the line may have written what is in the output");
        }
        if seen.bad {
            return End::Failed;
        }
        if cut {
            return open("the exit code is not the test's own, and its output is cut in the log");
        }
        if let Some(by) = &self.hidden {
            return End::Open(format!("the exit code is not the test's own, and `{by}` may hide a failing line"));
        }
        if !seen.any {
            return open("the exit code is not the test's own, and the output in the log holds no summary of a known test runner");
        }
        if failed || seen.doubt {
            return open("the exit code is not the test's own, and its output does not show that all of it passed");
        }
        if seen.passed == 0 {
            return open("the exit code is not the test's own, and the output in the log counts no test that passed");
        }
        let what = match self.runner {
            Runner::Go => "package",
            Runner::Twister => "test configuration",
            _ => "test",
        };
        End::Passed(Some(format!("{} {what}{}", seen.passed, if seen.passed == 1 { "" } else { "s" })))
    }
}

// ---- what the output says

/// Claude Code's own marks of an output that is not whole in the log.
fn is_cut(output: &str) -> bool {
    output.contains("<persisted-output>") || output.contains(" characters truncated]")
}

/// "make: *** [Makefile:12: all] Error 2" or "ninja: build stopped: subcommand failed."
fn make_failed(l: &str) -> bool {
    (l.starts_with("make") || l.starts_with("gmake")) && (l.contains(": *** ") || l.contains("] Error ")) || l.starts_with("ninja: build stopped")
}

/// Whether a build says that it failed: make, ninja, west, idf.py or the compiler.
fn build_failed(output: &str) -> bool {
    uncoloured(output).lines().map(str::trim).any(|l| make_failed(l) || l.starts_with("FATAL ERROR: command exited") || l.starts_with("ninja failed") || l.contains(": error: ") || l.contains(": fatal error: "))
}

#[derive(Default)]
struct Seen {
    /// There is a summary.
    any: bool,
    passed: u64,
    /// Tests that did not run, or whose failure was expected.
    skipped: u64,
    /// A failing summary.
    bad: bool,
    /// Something else than a failing summary speaks against a pass.
    doubt: bool,
}

/// Without colours, and each line that was written over as a line of its own.
fn uncoloured(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                if chars.next() == Some('[') {
                    let _ = chars.find(|c| c.is_ascii_alphabetic());
                }
            }
            '\r' => out.push('\n'),
            c => out.push(c),
        }
    }
    out
}

fn read(runner: Runner, output: &str) -> Seen {
    let text = uncoloured(output);
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let mut s = match runner {
        Runner::Cargo => cargo(&lines),
        Runner::Pytest => pytest(&lines),
        Runner::Unittest => unittest(&lines),
        Runner::Go => go(&lines),
        Runner::Npm => npm(&lines),
        Runner::Ctest => ctests(&lines),
        Runner::Pio => platformio(&lines),
        Runner::Twister => zephyr(&lines),
        Runner::Silent => Seen::default(),
        Runner::Make => {
            let mut all = Seen::default();
            for s in [ctests(&lines), unity(&lines), googletest(&lines), pytest(&lines), unittest(&lines), cargo(&lines)] {
                all.any |= s.any;
                all.passed += s.passed;
                all.bad |= s.bad;
                all.doubt |= s.doubt;
            }
            all.bad |= lines.iter().any(|l| make_failed(l));
            // "make: 'test' is up to date." There is a file or a folder of that name, and nothing ran. Old ones quote `test'.
            all.any |= lines.iter().any(|l| quarter_trials::make_ran_nothing(l));
            all
        }
    };
    s.skipped = lines.iter().map(|l| skipped(l)).sum();
    s
}

/// How many tests a line of the output says were left out. Only the summary of a runner counts, and not what a program prints.
fn skipped(l: &str) -> u64 {
    let digits = |r: &str| r.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u64>().unwrap_or(0);
    let unity = matches!(l.split_whitespace().collect::<Vec<_>>()[..], [_, "Tests", _, "Failures", _, "Ignored"]);
    let summary = ["test result: ", "Tests: ", "Tests "].iter().any(|w| l.starts_with(w)) || ["test configurations passed", " test cases: ", " test case: "].iter().any(|w| l.contains(w));
    if l.starts_with(|c: char| c.is_ascii_digit()) && (l.ends_with("(Skipped)") || l.ends_with("(Disabled)")) || l.starts_with("--- SKIP: ") {
        1
    } else if let Some(r) = l.strip_prefix("[  SKIPPED ]") {
        before(r, "tests").or_else(|| before(r, "test")).unwrap_or(0)
    } else if l.starts_with("OK (") || l.starts_with("FAILED (") {
        l.split_once("skipped=").map_or(0, |(_, r)| digits(r))
    } else if l.starts_with(['#', 'ℹ']) {
        l.trim_start_matches(['#', 'ℹ', ' ']).strip_prefix("skipped ").map_or(0, digits)
    } else if unity || summary || pytest_counts(l).is_some() {
        ["skipped", "ignored", "Ignored", "xfailed"].iter().filter_map(|w| before(l, w)).sum()
    } else {
        0
    }
}

/// The number that stands right before a word: 5 for "passed" in "1 failed, 5 passed in 0.12s".
fn before(line: &str, word: &str) -> Option<u64> {
    let words: Vec<&str> = line.split_whitespace().map(|w| w.trim_matches(|c: char| ",;.()|".contains(c))).collect();
    words.windows(2).find(|w| w[1] == word && number(w[0])).and_then(|w| w[0].parse().ok())
}

/// "test result: ok. 5 passed; 0 failed; ...", one for each test program. After a failure cargo ends with "error: test failed".
fn cargo(lines: &[&str]) -> Seen {
    let mut s = Seen::default();
    let mut begun = false;
    for l in lines {
        if let Some(r) = l.strip_prefix("test result: ") {
            s.any = true;
            begun = false;
            s.passed += before(r, "passed").unwrap_or(0);
            match before(r, "failed") {
                Some(0) if r.starts_with("ok") => {}
                Some(_) => s.bad = true,
                None => s.doubt = true,
            }
        } else if l.starts_with("running ") && (l.ends_with(" tests") || l.ends_with(" test")) {
            begun = true;
        } else if l.starts_with("error: test failed") || l.starts_with("error: doctest failed") || l.starts_with("error: could not compile") || l.starts_with("error: ") && (l.contains(" target failed") || l.contains(" targets failed")) {
            s.bad = true;
        } else if l.starts_with("error: ") || l.starts_with("error[") {
            s.doubt = true;
        }
    }
    // A test program that began and has no summary.
    s.doubt |= begun;
    s
}

/// The counts in "===== 1 failed, 5 passed, 2 skipped in 0.12s =====", or the same without the signs.
fn pytest_counts(l: &str) -> Option<&str> {
    let (list, time) = l.trim_matches(|c: char| c == '=' || c == ' ').rsplit_once(" in ")?;
    let counts = list.split(", ").all(|p| p.split_once(' ').is_some_and(|(n, _)| number(n)));
    (time.starts_with(|c: char| c.is_ascii_digit()) && (counts || list == "no tests ran")).then_some(list)
}

fn pytest(lines: &[&str]) -> Seen {
    let mut s = Seen::default();
    for l in lines {
        // "!!!!! KeyboardInterrupt !!!!!", and a limit of pytest-cov that was not reached.
        s.doubt |= l.starts_with("!!!") || l.starts_with("FAIL Required test coverage") || l.starts_with("INTERNALERROR>");
        let Some(list) = pytest_counts(l) else { continue };
        s.any = true;
        s.passed = before(list, "passed").unwrap_or(0);
        s.bad |= ["failed", "error", "errors"].iter().any(|w| before(list, w).is_some_and(|n| n > 0));
    }
    s
}

/// "Ran 5 tests in 0.001s", and then "OK", "OK (skipped=1)" or "FAILED (failures=1)".
fn unittest(lines: &[&str]) -> Seen {
    let mut s = Seen::default();
    for (i, l) in lines.iter().enumerate() {
        let Some(r) = l.strip_prefix("Ran ").filter(|r| r.contains(" in ")) else { continue };
        let Some(n) = before(r, "tests").or_else(|| before(r, "test")) else { continue };
        s.any = true;
        match lines.get(i + 1) {
            Some(w) if *w == "OK" || w.starts_with("OK (") => {
                let left: u64 = w.split_once("skipped=").map_or(0, |(_, k)| k.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0));
                s.passed += n.saturating_sub(left);
            }
            Some(w) if w.starts_with("FAILED") => s.bad = true,
            _ => s.doubt = true,
        }
    }
    s
}

/// "100% tests passed, 0 tests failed out of 5". Tests that were skipped are in that count, and are listed after it.
fn ctests(lines: &[&str]) -> Seen {
    let mut s = Seen::default();
    for l in lines {
        if let Some((_, r)) = l.split_once("% tests passed, ") {
            s.any = true;
            let all: Option<u64> = r.split_whitespace().next_back().and_then(|n| n.parse().ok());
            match (before(r, "tests").or_else(|| before(r, "test")), all) {
                (Some(fell), Some(all)) => {
                    s.bad |= fell > 0;
                    s.passed += all.saturating_sub(fell);
                }
                _ => s.doubt = true,
            }
        } else if l.starts_with("No tests were found") {
            s.any = true;
        } else if l.starts_with("Errors while running CTest") {
            s.bad = true;
        } else if l.ends_with("(Skipped)") {
            s.passed = s.passed.saturating_sub(1);
        }
    }
    s
}

/// "5 Tests 0 Failures 1 Ignored", one for each test program.
fn unity(lines: &[&str]) -> Seen {
    let mut s = Seen::default();
    for l in lines {
        let w: Vec<&str> = l.split_whitespace().collect();
        if let [n, "Tests", fell, "Failures", left, "Ignored"] = w[..] {
            let count = |t: &str| t.parse::<u64>().ok();
            s.any = true;
            match (count(n), count(fell), count(left)) {
                (Some(n), Some(fell), Some(left)) => {
                    s.bad |= fell > 0;
                    s.passed += n.saturating_sub(fell).saturating_sub(left);
                }
                _ => s.doubt = true,
            }
        }
    }
    s
}

/// "[  PASSED  ] 5 tests.", and "[  FAILED  ] ..." for each test that failed.
fn googletest(lines: &[&str]) -> Seen {
    let mut s = Seen::default();
    let mut begun = false;
    for l in lines {
        if let Some(r) = l.strip_prefix("[  PASSED  ]") {
            s.any = true;
            begun = false;
            s.passed += before(r, "tests").or_else(|| before(r, "test")).unwrap_or(0);
        } else if l.starts_with("[  FAILED  ]") {
            s.any = true;
            s.bad = true;
        } else if l.starts_with("[ RUN      ]") {
            begun = true;
        }
    }
    s.doubt |= begun;
    s
}

/// "12 of 12 executed test configurations passed (100.00%), 0 built (not run), 0 failed, 0 errored, ...". Older ones say
/// "12 of 12 test configurations passed (100.00%), 0 failed, 3 skipped ...".
fn zephyr(lines: &[&str]) -> Seen {
    let mut s = Seen::default();
    for l in lines.iter().filter(|l| l.contains("test configurations passed")) {
        let w: Vec<&str> = l.split_whitespace().collect();
        let count = w.windows(3).find(|w| w[1] == "of" && number(w[0]) && number(w[2]));
        s.any = true;
        s.passed = count.and_then(|w| w[0].parse().ok()).unwrap_or(0);
        s.bad = ["failed", "errored"].iter().any(|k| before(l, k).is_some_and(|n| n > 0));
        s.doubt = before(l, "failed").is_none() || count.is_some_and(|w| w[0] != w[2]);
    }
    s
}

/// "==== 3 test cases: 1 failed, 2 succeeded in 00:00:05.123 ====". An environment that did not build is only in the table above
/// it, so the head of the table has to be there.
fn platformio(lines: &[&str]) -> Seen {
    let mut s = Seen::default();
    let mut table = false;
    for l in lines {
        table |= l.starts_with("Environment") && l.contains("Status");
        if table && l.split_whitespace().any(|w| w == "FAILED" || w == "ERRORED") {
            s.bad = true;
        }
        let t = l.trim_matches(|c: char| c == '=' || c == ' ');
        if t.contains(" test cases: ") || t.contains(" test case: ") {
            s.any = true;
            s.passed = before(t, "succeeded").unwrap_or(0);
            s.bad |= ["failed", "errored"].iter().any(|k| before(t, k).is_some_and(|n| n > 0));
        }
    }
    s.doubt = !table;
    s
}

/// "ok  	example.com/ramp	0.012s" and "FAIL	example.com/ramp", one for each package, and "FAIL" alone at the end.
fn go(lines: &[&str]) -> Seen {
    let mut s = Seen::default();
    for l in lines {
        let w: Vec<&str> = l.split_whitespace().collect();
        if w[0] == "FAIL" || l.starts_with("--- FAIL:") {
            s.any = true;
            s.bad = true;
        } else if l.ends_with("[no test files]") {
            s.any = true;
        } else if w[0] == "ok" && w.get(2).is_some_and(|t| *t == "(cached)" || t.starts_with(|c: char| c.is_ascii_digit()) && t.ends_with('s')) {
            s.any = true;
            s.passed += u64::from(!l.contains("[no tests to run]"));
        }
    }
    s
}

/// The runners that `npm test` starts: Jest, Vitest, Mocha, and the one of Node.
fn npm(lines: &[&str]) -> Seen {
    let mut s = Seen::default();
    // Jest and Vitest count the files too: one that could not be loaded has no test that failed.
    let (mut tests, mut files, mut node) = (false, false, 0);
    for l in lines {
        let fell = before(l, "failed").is_some_and(|n| n > 0);
        let w: Vec<&str> = l.trim_start_matches(['#', 'ℹ', ' ']).split_whitespace().collect();
        if l.starts_with("npm ERR!") || l.starts_with("npm error") {
            s.bad = true;
        } else if l.starts_with("Test Suites: ") || l.starts_with("Test Files ") {
            files = true;
            s.any = true;
            s.bad |= fell;
        } else if l.starts_with("Tests: ") || l.starts_with("Tests ") && before(l, "passed").or(before(l, "failed")).is_some() {
            tests = true;
            s.any = true;
            s.bad |= fell;
            s.passed += before(l, "passed").unwrap_or(0);
        } else if l.starts_with("Errors ") && before(l, "error").or(before(l, "errors")).is_some() {
            s.bad = true;
        } else if let [n, "passing", ..] = w[..] {
            s.any |= number(n);
            s.passed += n.parse::<u64>().unwrap_or(0);
        } else if let [n, "failing", ..] = w[..] {
            s.bad |= number(n);
        } else if let (true, [word @ ("pass" | "fail" | "cancelled"), n]) = (l.starts_with(['#', 'ℹ']), &w[..]) {
            let n: u64 = n.parse().unwrap_or(0);
            s.any = true;
            node += 1;
            if *word == "pass" { s.passed += n } else { s.bad |= n > 0 }
        }
    }
    s.doubt = tests != files || node % 3 != 0;
    s
}

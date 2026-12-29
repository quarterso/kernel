//! Starts a suite and hands its lines to the reader.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use quarter_cdev::proc;
use quarter_cdev::wsl::{Place, place_of, quote};

use crate::{Kit, Reader, Report, Suite, Trial, is_doc};

/// A folder for one run, gone when it is over.
struct Folder(PathBuf);

impl Folder {
    fn new() -> std::io::Result<Folder> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("kernel-tests-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        // Somebody else's folder of this name is not taken.
        std::fs::create_dir(&d)?;
        Ok(Folder(d))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A word for the shell of that side. What has only plain signs stays as it is, so the line can be read.
fn word(s: &str, unix: bool) -> String {
    if unix {
        return quote(s);
    }
    let plain = !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || "_-./:=,@+\\".contains(c));
    if plain { s.into() } else { format!("\"{}\"", s.replace('"', "\\\"")) }
}

/// A name as a pattern that fits only itself.
fn exact(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        if r"\.+*?()|[]{}^$".contains(c) {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// Parts that each fit in one line for the shell.
fn parts(only: &[String], most: usize) -> Vec<&[String]> {
    let (mut out, mut from, mut long) = (vec![], 0, 0);
    for (i, s) in only.iter().enumerate() {
        if long + s.len() > most && i > from {
            out.push(&only[from..i]);
            (from, long) = (i, 0);
        }
        long += s.len() + 4;
    }
    out.push(&only[from..]);
    out
}

impl Suite {
    /// The lines for the shell, for all tests, or for some by their ids. `tmp` is the folder of this run, as the side
    /// where it runs names it.
    pub(crate) fn lines(&self, only: &[String], tmp: &str, unix: bool) -> Vec<String> {
        let w = |s: &str| word(s, unix);
        let list = |v: &[String]| v.iter().map(|s| format!(" {}", w(s))).collect::<String>();
        let place = place_of(&self.dir);
        // A path of ours as a program there. A name such as "cargo" stays one.
        let with = w(&if self.with.contains(['/', '\\']) { place.path(Path::new(&self.with)) } else { self.with.clone() });
        let args = list(&self.args);
        // cmd takes 8191 letters, and Linux 128 KB in one word.
        let most = if unix { 60_000 } else { 5_000 };
        let either = |v: &[String]| format!("^({})$", v.join("|"));
        match self.kit {
            Kit::Cargo => {
                let all = format!("{with} test --no-fail-fast{args}");
                let (docs, code): (Vec<String>, Vec<String>) = only.iter().cloned().partition(|s| is_doc(s));
                let mut out = vec![];
                if only.is_empty() {
                    out.push(all.clone());
                }
                if !code.is_empty() {
                    // Names after "--" are each a test of their own.
                    out.extend(parts(&code, most).iter().map(|p| format!("{all} -- --exact{}", list(p))));
                }
                if !docs.is_empty() {
                    // rustdoc cuts a name at its spaces, so here it is the file.
                    let mut files: Vec<String> = docs.iter().filter_map(|d| d.split_once(" - ")).map(|d| d.0.to_string()).collect();
                    files.sort();
                    files.dedup();
                    out.push(format!("{with} test --no-fail-fast --doc{args} --{}", list(&files)));
                }
                out
            }
            // A runner of ours, with a file of what is asked for.
            Kit::Pytest | Kit::Unittest => vec![format!("{with} {} {}", w(&format!("{tmp}/kernel_tests.py")), w(&format!("{tmp}/only.json")))],
            Kit::Go if only.is_empty() => vec![format!("{with} test -json ./...")],
            Kit::Go => parts(only, most).iter().map(|v| {
                // "pkg TestA/one" is the name of a package, and of a test in it.
                let (mut p, mut n): (Vec<String>, Vec<String>) = v.iter().filter_map(|s| s.split_once(' ')).map(|(p, n)| (p.to_string(), n.split('/').next().unwrap_or(n).to_string())).unzip();
                (p.sort(), n.sort());
                (p.dedup(), n.dedup());
                format!("{with} test -json -run {}{}", w(&either(&n)), list(&p))
            }).collect(),
            Kit::Ctest => {
                // Without this it would test the programs of the last time.
                let build = if self.dir.join("CMakeCache.txt").is_file() { format!("cmake --build .{} && ", self.args.get(1).map_or(String::new(), |k| format!(" --config {}", w(k)))) } else { String::new() };
                // -V: also what a passed test printed, as its library may have counted a failure in it.
                let all = format!("{with} -V --output-on-failure{args}");
                // The list first: it names the tests that are meant to fail.
                let both = |pick: &str| format!("{build}{with} --show-only=json-v1{args}{pick} && {all}{pick}");
                if only.is_empty() { vec![both("")] } else { parts(only, most / 2).iter().map(|v| both(&format!(" -R {}", w(&either(&v.iter().map(|s| exact(s)).collect::<Vec<_>>()))))).collect() }
            }
            Kit::Vitest | Kit::Jest => {
                let report = w(&format!("{tmp}/report.json"));
                let all = if self.kit == Kit::Vitest { format!("{with} run{args} --reporter=json --outputFile={report} --bail=0") } else { format!("{with}{args} --json --testLocationInResults --outputFile={report} --bail=0") };
                if only.is_empty() {
                    return vec![all];
                }
                // Only the last report would be left of many runs, so a long list runs whole files.
                let mut files: Vec<String> = only.iter().map(|s| s.split_once('\n').map_or(s.as_str(), |x| x.0).to_string()).collect();
                files.sort();
                files.dedup();
                let names: Option<Vec<String>> = only.iter().map(|s| s.split_once('\n').map(|x| exact(x.1))).collect();
                // Vitest 2 and older put a space in front of a test that stands in no "describe".
                let names = names.map(|n| format!("^\\s?({})$", n.join("|"))).filter(|n| n.len() < if unix { 60_000 } else { 4_000 }).map_or(String::new(), |n| format!(" -t {}", w(&n)));
                // Jest reads a path as a pattern, and "[id]" stands in many.
                vec![format!("{all}{names}{}{}", if self.kit == Kit::Jest { " --runTestsByPath" } else { "" }, list(&files))]
            }
            Kit::PlatformIo if only.is_empty() => vec![format!("{with} test")],
            Kit::PlatformIo => {
                let mut v: Vec<(String, String)> = only.iter().filter_map(|s| { let mut p = s.split('\n'); Some((p.next()?.into(), p.next()?.into())) }).collect();
                v.sort();
                v.dedup();
                v.iter().map(|(folder, board)| format!("{with} test -e {} -f {}", w(board), w(folder))).collect()
            }
            Kit::Make => vec![format!("make {with}")],
        }
    }
}

/// Runs a suite, all of it or some tests. `told` hears of each test as it ends. What it said may come later, and stands
/// in the report.
pub fn run(s: &Suite, only: &[String], env: &[(String, String)], cancel: &AtomicBool, told: &mut dyn FnMut(&Trial)) -> Report {
    let began = Instant::now();
    let place = place_of(&s.dir);
    let unix = !cfg!(windows) || matches!(place, Place::Wsl(_));
    let no = |e: String| Report { broken: Some(format!("{} did not start: {e}", s.kit.name())), seconds: began.elapsed().as_secs_f64(), ..Report::default() };
    let tmp = match Folder::new() { Ok(t) => t, Err(e) => return no(e.to_string()) };
    if let Some(code) = match s.kit { Kit::Pytest => Some(include_str!("tell/pytest.py")), Kit::Unittest => Some(include_str!("tell/unit.py")), _ => None } {
        let ids = serde_json::to_string(only).unwrap_or_default();
        if let Err(e) = std::fs::write(tmp.0.join("kernel_tests.py"), code).and_then(|_| std::fs::write(tmp.0.join("only.json"), ids)) {
            return no(e.to_string());
        }
    }
    let mut vars: Vec<(String, String)> = [("CARGO_TERM_COLOR", "never"), ("NO_COLOR", "1"), ("FORCE_COLOR", "0"), ("PYTHONUNBUFFERED", "1"), ("PYTHONIOENCODING", "utf-8"), ("CLICOLOR", "0"), ("TERM", "dumb"), ("CI", "1")].map(|(a, b)| (a.to_string(), b.to_string())).to_vec();
    // "CI" keeps the tools of JavaScript from waiting for changes. For the others it can change what a test does.
    vars.retain(|v| v.0 != "CI" || matches!(s.kit, Kit::Vitest | Kit::Jest));
    vars.extend(s.env.iter().chain(env).cloned());
    let mut r = Reader::new(s.kit, &s.dir, only);
    let (mut good, mut stopped) = (true, false);
    for line in s.lines(only, &place.path(&tmp.0), unix) {
        #[cfg(unix)]
        let ready = {
            // The shell of the person, as in the terminal: else a program that stands only in its PATH is not found here.
            let shell = std::env::var("SHELL").ok().filter(|s| Path::new(s).is_file()).unwrap_or("/bin/sh".into());
            let mut c = std::process::Command::new(shell);
            c.args(["-l", "-c", &line]).current_dir(&s.dir).envs(vars.iter().map(|(a, b)| (a, b)));
            c.into()
        };
        #[cfg(not(unix))]
        let ready = place.shell(&line, &s.dir, &vars);
        match proc::run(ready, "", true, cancel, &mut |_, l| {
            // After a stop, what still waits in the pipe is of no use.
            if !cancel.load(Ordering::Relaxed) { r.line(l).iter().for_each(&mut *told) }
        }) {
            Ok(e) => (good, stopped) = (good && e.code == 0, stopped || e.cancelled),
            Err(e) => return no(e.to_string()),
        }
        if stopped {
            break;
        }
    }
    if matches!(s.kit, Kit::Vitest | Kit::Jest) && !stopped {
        r.report(&std::fs::read_to_string(tmp.0.join("report.json")).unwrap_or_default());
    }
    let mut out = r.end(good, stopped);
    if !stopped && out.broken.is_none() {
        let there: std::collections::HashSet<&str> = out.trials.iter().map(|t| t.id.as_str()).collect();
        out.gone = only.iter().filter(|o| !there.contains(o.as_str())).cloned().collect();
    }
    if only.is_empty() && out.trials.is_empty() && out.broken.is_none() && !stopped && s.kit != Kit::Cargo {
        out.broken = Some(format!("{} found no tests in {}.", s.kit.name(), s.dir.display()));
    }
    out.seconds = began.elapsed().as_secs_f64();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_test_can_be_run_by_itself() {
        let l = |kit, with: &str, v: &[&str]| Suite { kit, dir: PathBuf::new(), with: with.into(), args: vec![], env: vec![] }.lines(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "/t", true);
        assert_eq!(l(Kit::Cargo, "cargo", &[]), ["cargo test --no-fail-fast"]);
        assert_eq!(l(Kit::Cargo, "cargo", &["a::b", "src/lib.rs - two (line 3)", "c"]), ["cargo test --no-fail-fast -- --exact a::b c", "cargo test --no-fail-fast --doc -- src/lib.rs"]);
        assert_eq!(l(Kit::Go, "go", &["x/y TestA/one", "x/y TestB", "x/z TestA"]), ["go test -json -run '^(TestA|TestB)$' x/y x/z"]);
        assert_eq!(l(Kit::Ctest, "ctest", &["a.b+"]), ["ctest --show-only=json-v1 -R '^(a\\.b\\+)$' && ctest -V --output-on-failure -R '^(a\\.b\\+)$'"]);
        assert_eq!(l(Kit::Vitest, "v", &["src/a.test.ts\nsums add (1)"]), ["v run --reporter=json --outputFile=/t/report.json --bail=0 -t '^\\s?(sums add \\(1\\))$' src/a.test.ts"]);
        assert_eq!(l(Kit::Jest, "j", &["app/[id]/a.test.ts", "b.test.ts\nx"]), ["j --json --testLocationInResults --outputFile=/t/report.json --bail=0 --runTestsByPath 'app/[id]/a.test.ts' b.test.ts"]);
        assert_eq!(l(Kit::PlatformIo, "pio", &["test_io\nuno\ntest_pin", "test_io\nuno\ntest_two"]), ["pio test -e uno -f test_io"]);
        assert_eq!(l(Kit::Pytest, "/a b/python", &["x"]), ["'/a b/python' /t/kernel_tests.py /t/only.json"]);
    }

    #[test]
    fn a_long_list_is_cut_in_parts() {
        let v: Vec<String> = (0..10).map(|i| format!("{i}{}", "x".repeat(99))).collect();
        assert_eq!(parts(&v, 400).iter().map(|p| p.len()).collect::<Vec<_>>(), [3, 3, 3, 1]);
        assert_eq!((parts(&v, 5).len(), parts(&[], 5).len()), (10, 1));
    }
}

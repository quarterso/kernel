//! The tests of a project as a list. A project says by its files which test tools it has. Each is started in its own
//! way, and a person sees every test as soon as it is through, with what it said and where it went wrong.
//!
//! What must never happen is that a test which failed looks like one that passed. So Python's tools are started by a
//! small runner of ours that tells of each test in a line of its own (`tell/`), Vitest and Jest write their report in
//! a file, and a run that ended badly with no failed test in it is told as broken.

mod find;
pub mod inner;
mod read;
mod run;

use std::path::{Path, PathBuf};

pub use find::{covers, find};
pub use read::{Reader, make_ran_nothing};
pub use run::run;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kit {
    Cargo,
    Pytest,
    Unittest,
    Go,
    Ctest,
    Vitest,
    Jest,
    /// Unity tests on a computer or a board.
    PlatformIo,
    /// "make test" or "make check", whatever stands behind it.
    Make,
}

impl Kit {
    pub fn name(self) -> &'static str {
        match self { Kit::Cargo => "cargo test", Kit::Pytest => "pytest", Kit::Unittest => "unittest", Kit::Go => "go test", Kit::Ctest => "ctest", Kit::Vitest => "Vitest", Kit::Jest => "Jest", Kit::PlatformIo => "PlatformIO", Kit::Make => "make test" }
    }

    /// Whether one test can be run by itself. With PlatformIO it is its folder.
    pub fn picks(self) -> bool {
        self != Kit::Make
    }
}

/// A test tool, and the folder that it works in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Suite {
    pub kit: Kit,
    pub dir: PathBuf,
    /// The program that starts it, or the target of make.
    pub with: String,
    /// What the project gives to its tool each time.
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Passed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Trial {
    /// As its tool names it, to run it again.
    pub id: String,
    /// The file or the part that it belongs to.
    pub group: String,
    /// No other test of its group has this name in the same run. The second of two gets a number.
    pub name: String,
    pub state: State,
    pub seconds: Option<f64>,
    /// What it said when it failed, or why it was left out.
    pub said: String,
    /// Where it failed. The path begins at the folder of the suite, or is a whole one.
    pub place: Option<(PathBuf, usize)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub trials: Vec<Trial>,
    /// Not all of it could be run: something does not build, a program crashed, or its tool is not there.
    pub broken: Option<String>,
    /// Tests that were asked for, and are not there any more.
    pub gone: Vec<String>,
    pub stopped: bool,
    pub seconds: f64,
}

impl Report {
    pub fn count(&self, s: State) -> usize {
        self.trials.iter().filter(|t| t.state == s).count()
    }
}

/// A test in the documentation of Rust: "src/lib.rs - sums::add (line 3)".
fn is_doc(id: &str) -> bool {
    id.contains(" - ") && id.contains("(line ")
}

/// Where a test is written: its file, and the line of its name.
pub fn definition(s: &Suite, t: &Trial) -> Option<(PathBuf, usize)> {
    // "Sums test_x[a b]" ends in "test_x".
    let last = t.name.split('[').next().unwrap_or("").rsplit([' ', ':', '.', '/']).next().unwrap_or("");
    let look = |f: &Path, fits: &dyn Fn(&str) -> bool| std::fs::read_to_string(f).ok()?.lines().position(fits).map(|n| (f.to_path_buf(), n + 1));
    // "fn name(", and never "fn name_too(".
    let called = |l: &str, w: &str, n: &str| l.split_once(w).is_some_and(|x| x.1.trim_start().strip_prefix(n).is_some_and(|r| r.starts_with(['(', '<', ' '])));
    match s.kit {
        Kit::Pytest | Kit::Unittest => look(&s.dir.join(&t.group), &|l| called(l, "def ", last)).or_else(|| Some((s.dir.join(&t.group), 1)).filter(|f| f.0.is_file())),
        // "src/lib.rs - sums::add (line 3)"
        Kit::Cargo if is_doc(&t.id) => { let (f, r) = t.id.split_once(" - ")?; Some((locate(&s.dir, Path::new(f))?, r.rsplit_once("(line ")?.1.split(')').next()?.parse().ok()?)) }
        Kit::Vitest | Kit::Jest => {
            let f = s.dir.join(&t.group);
            // The last words of the whole name stand there in quotes.
            look(&f, &|l| l.split(['"', '\'', '`']).skip(1).step_by(2).any(|w| !w.is_empty() && (t.name == w || t.name.ends_with(&format!(" {w}"))) && (l.contains("it") || l.contains("test")))).or(Some((f, 1)))
        }
        Kit::Cargo | Kit::Go => {
            let name = if s.kit == Kit::Go { t.name.split('/').next().unwrap_or("") } else { last };
            let (kind, word) = if s.kit == Kit::Go { ("go", "func ") } else { ("rs", "fn ") };
            let parts: Vec<&str> = t.id.split([':', '/', ' ']).filter(|p| !p.is_empty() && *p != "tests").collect();
            let (mut todo, mut files) = (vec![s.dir.clone()], vec![]);
            while let Some(d) = todo.pop() {
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    let (p, n) = (e.path(), e.file_name().to_string_lossy().into_owned());
                    if n.starts_with('.') || n == "target" || n == "node_modules" || n == "vendor" { continue }
                    if e.file_type().is_ok_and(|k| k.is_dir()) { todo.push(p) } else if p.extension().is_some_and(|x| x == kind) && files.len() < 20_000 { files.push(p) }
                }
            }
            // The file whose path has most of the parts of the name first.
            let own = t.group.split_once(": ").map_or("", |x| x.1);
            let near = |p: &Path| { let q = p.to_string_lossy().replace('\\', "/"); parts.iter().filter(|x| q.contains(*x)).count() * 2 + usize::from(!own.is_empty() && q.ends_with(own)) * 3 };
            files.sort_by_cached_key(|p| (std::cmp::Reverse(near(p)), p.clone()));
            files.iter().find_map(|f| look(f, &|l| called(l, word, name)))
        }
        Kit::Ctest | Kit::PlatformIo | Kit::Make => t.place.as_ref().and_then(|p| Some((locate(&s.dir, &p.0)?, p.1))),
    }
}

/// The file that a tool named, where it really is: from the folder of the suite, or further up or down.
pub fn locate(dir: &Path, p: &Path) -> Option<PathBuf> {
    if p.is_absolute() {
        return p.is_file().then(|| p.into());
    }
    if let Some(f) = dir.ancestors().take(4).map(|d| d.join(p)).find(|f| f.is_file()) {
        return Some(f);
    }
    let (mut todo, mut seen) = (vec![(dir.to_path_buf(), 0)], 0);
    while let Some((d, deep)) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
            seen += 1;
            let n = e.file_name();
            if seen > 4000 || n.to_string_lossy().starts_with('.') || n == "target" || n == "node_modules" {
                continue;
            }
            let f = e.path().join(p);
            if f.is_file() {
                return Some(f);
            }
            if deep < 4 {
                todo.push((e.path(), deep + 1));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::*;

    pub fn place(n: &str, files: &[(&str, &str)]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("quarter-trials-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (f, t) in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        }
        d
    }

    fn here(tool: &str, args: &[&str]) -> bool {
        let yes = Command::new(tool).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        if !yes { println!("SKIPPED {tool}: it is not here") }
        yes
    }

    fn all(s: &Suite, only: &[&str], env: &[(String, String)]) -> Report {
        run(s, &only.iter().map(|s| s.to_string()).collect::<Vec<_>>(), env, &AtomicBool::new(false), &mut |_| {})
    }

    fn states(r: &Report) -> Vec<String> {
        let mut v: Vec<String> = r.trials.iter().map(|t| format!("{} {:?}", t.name, t.state)).collect();
        v.sort();
        v
    }

    #[cfg(unix)]
    #[test]
    fn a_run_is_told_as_it_goes_and_can_be_stopped() {
        let d = place("run", &[("Makefile", "test:\n\t@echo 'ok 1 - first'; echo 'not ok 2 - second'; echo '# wrong at a.c:7'; echo 'ok 3 - third # SKIP no board'; exit 1\nlong:\n\t@echo 'ok 1 - first'; sleep 30 & sleep 30\nloud:\n\t@echo 'ok 1 - first'; yes\ncrash:\n\t@echo 'ok 1 - first'; echo 'what it said'; kill -SEGV $$$$\n")]);
        let mut heard = vec![];
        let s = find(&d).remove(0);
        let r = run(&s, &[], &[], &AtomicBool::new(false), &mut |t| heard.push((t.name.clone(), t.state)));
        assert_eq!(heard, [("first".to_string(), State::Passed), ("second".into(), State::Failed), ("third".into(), State::Skipped)]);
        assert_eq!((r.count(State::Passed), r.count(State::Failed), r.count(State::Skipped), &r.broken), (1, 1, 1, &None));
        assert!(r.trials[1].said.contains("wrong at a.c:7"), "{r:?}");
        for with in ["long", "loud"] {
            let t = Instant::now();
            let stop = AtomicBool::new(false);
            let r = run(&Suite { with: with.into(), ..s.clone() }, &[], &[], &stop, &mut |_| stop.store(true, Ordering::Relaxed));
            assert!(r.stopped && t.elapsed() < Duration::from_secs(5) && r.trials.len() == 1, "{with}: {r:?}");
        }
        // All that was heard is good, and then it crashed. That is not good.
        let r = all(&Suite { with: "crash".into(), ..s }, &[], &[]);
        assert!(r.count(State::Failed) == 0 && r.broken.as_ref().is_some_and(|b| b.contains("what it said")), "{r:?}");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The small C project that the builds, the debugger and the memory checks are tried on too.
    #[cfg(unix)]
    #[test]
    fn the_tests_of_a_c_project_are_told_one_by_one() {
        if !here("make", &["--version"]) || !here("gcc", &["--version"]) { return }
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cdev/tests/c/words");
        let files: Vec<(String, String)> = std::fs::read_dir(from).unwrap().map(|e| { let p = e.unwrap().path(); (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(p).unwrap()) }).collect();
        let d = place("words", &files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect::<Vec<_>>());
        let r = all(&find(&d).remove(0), &[], &[]);
        assert_eq!(states(&r), ["a word never seen Failed", "a word seen once Passed", "a word seen twice Passed"], "{r:?}");
        let wrong = r.trials.iter().find(|t| t.state == State::Failed).unwrap();
        let line = files.iter().find(|f| f.0 == "test_table.c").unwrap().1.lines().position(|l| l.contains("a word never seen")).unwrap() + 1;
        assert_eq!(wrong.place, Some((PathBuf::from("test_table.c"), line)));
        assert!(wrong.said.contains("wanted 1, got 0"), "{wrong:?}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn cargo_is_run() {
        if !here("cargo", &["--version"]) { return }
        let d = place("cargo", &[
            ("Cargo.toml", "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\nmembers = [\"b\"]\n"),
            ("src/lib.rs", "/// One and one.\n/// ```\n/// assert_eq!(demo::two(), 3);\n/// ```\npub fn two() -> u32 { 2 }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() { assert_eq!(1 + 1, 2); }\n    #[test]\n    fn is_wrong() {\n        for i in 0..900 { println!(\"hint {i}\"); }\n        assert_eq!(1, 2, \"not the same\");\n    }\n    #[test]\n    #[ignore = \"needs a board\"]\n    fn on_a_board() {}\n}\n"),
            ("tests/cli.rs", "#[test]\nfn it_works() { panic!(\"no\") }\n"),
            ("b/Cargo.toml", "[package]\nname = \"b\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
            ("b/src/lib.rs", ""),
            ("b/tests/cli.rs", "#[test]\nfn it_works() {}\n"),
        ]);
        let env = [("CARGO_TARGET_DIR".to_string(), d.join("target").to_string_lossy().into_owned())];
        let s = find(&d).remove(0);
        let r = all(&s, &[], &env);
        assert_eq!(r.broken, None);
        // Two crates have a test of the same name in a file of the same name. One failed, and stays so.
        // Cargo writes the name with the slash of the system, and takes it back only so.
        let two = format!("src{}lib.rs - two (line 2) Failed", std::path::MAIN_SEPARATOR);
        assert_eq!(states(&r), ["it_works Failed", "it_works Passed", two.as_str(), "tests::adds Passed", "tests::is_wrong Failed", "tests::on_a_board Skipped"], "{r:#?}");
        let w = r.trials.iter().find(|t| t.name == "tests::is_wrong").unwrap();
        assert!(w.said.contains("hint 1\n") && w.said.contains("not the same") && w.said.contains("left out here"), "{}", w.said);
        assert_eq!(w.place, Some(("src/lib.rs".into(), 13)));
        assert_eq!(definition(&s, w).map(|x| x.1), Some(11));
        let doc = r.trials.iter().find(|t| is_doc(&t.id)).unwrap();
        assert_eq!(definition(&s, doc).map(|x| x.1), Some(2));
        assert_eq!(states(&all(&s, &["tests::is_wrong"], &env)), ["tests::is_wrong Failed"]);
        assert_eq!(states(&all(&s, &[&doc.id], &env)), [two.as_str()]);
        // One that is not there any more is said to be so.
        assert_eq!(all(&s, &["tests::adds", "tests::old"], &env).gone, ["tests::old"]);
        // A crash after good tests is not good.
        std::fs::write(d.join("src/lib.rs"), "#[test]\nfn a_good() {}\n#[test]\nfn b_dies() { std::thread::sleep(std::time::Duration::from_millis(300)); println!(\"last words\"); std::process::abort() }\n").unwrap();
        let r = all(&s, &[], &env);
        assert!(r.broken.as_ref().is_some_and(|b| b.contains("didn't exit successfully")), "{r:#?}");
        // One that does not build is said to be so, from the mistake on.
        std::fs::write(d.join("src/lib.rs"), "use std::io::Error;\nfn a() { let x: u8 = \"a\"; }\n").unwrap();
        let r = all(&s, &[], &env);
        assert!(r.broken.as_ref().is_some_and(|b| b.starts_with("error") && b.contains("mismatched types")), "{r:?}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn go_is_run() {
        if !here("go", &["version"]) { return }
        let d = place("go", &[
            ("go.mod", "module demo\n\ngo 1.20\n"),
            ("sums/a_test.go", "package sums\n\nimport (\n\t\"fmt\"\n\t\"testing\"\n)\n\nfunc TestAdds(t *testing.T) {}\n\nfunc TestIsWrong(t *testing.T) {\n\tfmt.Println(\"FAIL: wanted 3\")\n\tt.Run(\"one\", func(t *testing.T) { t.Errorf(\"not %d\", 2) })\n}\n\nfunc TestOnABoard(t *testing.T) { t.Skip(\"needs a board\") }\n"),
        ]);
        let s = find(&d).remove(0);
        let r = all(&s, &[], &[]);
        assert_eq!((states(&r), &r.broken), (vec!["TestAdds Passed".to_string(), "TestIsWrong Failed".into(), "TestIsWrong/one Failed".into(), "TestOnABoard Skipped".into()], &None));
        let one = r.trials.iter().find(|t| t.name == "TestIsWrong/one").unwrap();
        assert_eq!(one.place, Some(("sums/a_test.go".into(), 12)));
        assert!(r.trials.iter().any(|t| t.name == "TestIsWrong" && t.said.contains("FAIL: wanted 3")), "{r:#?}");
        assert_eq!(definition(&s, one).map(|x| x.1), Some(10));
        assert_eq!(states(&all(&s, &["demo/sums TestAdds"], &[])), ["TestAdds Passed"]);
        std::fs::write(d.join("sums/b_test.go"), "package sums\n\nimport (\n\t\"os\"\n\t\"testing\"\n)\n\nfunc TestDies(t *testing.T) { os.Exit(3) }\n").unwrap();
        let r = all(&s, &["demo/sums TestAdds", "demo/sums TestDies"], &[]);
        assert_eq!(states(&r), ["TestAdds Passed", "TestDies Failed"], "{r:#?}");
        std::fs::remove_dir_all(d).unwrap();
    }

    const PY: &str = "import unittest\nclass Sums(unittest.TestCase):\n    def test_a_table(self):\n        for n in range(3):\n            with self.subTest(n=n):\n                self.assertEqual(n, 1)\n    def test_b(self): pass\n    def test_c(self):\n        print('ok')\n        self.fail('no')\n    def test_d(self):\n        print('.', end='')\n        self.assertEqual(1, 2)\n    @unittest.expectedFailure\n    def test_e(self): pass\n    @unittest.skip('needs a board')\n    def test_f(self): pass\nclass Bad(unittest.TestCase):\n    @classmethod\n    def setUpClass(cls): raise OSError('no port')\n    def test_x(self): pass\n";

    #[test]
    fn unittest_is_run() {
        let with = if cfg!(windows) { "python" } else { "python3" };
        if !here(with, &["--version"]) { return }
        let d = place("unit", &[("tests/test_a.py", PY), ("tests/test_c.py", "import nothing\n"), ("tests/unit/test_u.py", "import unittest, os\nimport app\nclass U(unittest.TestCase):\n    def test_u(self): self.assertEqual(app.two(), 2)\n"), ("app.py", "def two(): return 2\n")]);
        let s = find(&d).remove(0);
        assert_eq!(s.kit, Kit::Unittest);
        let r = all(&s, &[], &[]);
        assert_eq!(states(&r), ["Bad setUpClass Failed", "Sums test_a_table Failed", "Sums test_b Passed", "Sums test_c Failed", "Sums test_d Failed", "Sums test_e Failed", "Sums test_f Skipped", "U test_u Passed", "the file could not be read Failed"], "{r:#?}");
        let t = |n: &str| r.trials.iter().find(|t| t.name == n).unwrap();
        assert_eq!((t("Sums test_a_table").place.clone(), t("Sums test_f").said.as_str()), (Some(("tests/test_a.py".into(), 6)), "needs a board"));
        assert!(t("Sums test_c").said.contains("AssertionError: no") && t("Sums test_c").said.contains("ok"));
        assert_eq!(definition(&s, t("Sums test_b")).map(|x| x.1), Some(7));
        assert_eq!(states(&all(&s, &["test_a.Sums.test_b"], &[])), ["Sums test_b Passed"]);
        // A file that could not be read, put right.
        std::fs::write(d.join("tests/test_c.py"), "import unittest\nclass C(unittest.TestCase):\n    def test_c(self): pass\n").unwrap();
        let r = all(&s, &[&t("the file could not be read").id.clone()], &[]);
        assert_eq!((states(&r), r.gone.len()), (vec!["C test_c Passed".to_string()], 1), "{r:#?}");
        // One that ends the whole program.
        std::fs::write(d.join("tests/test_c.py"), "import unittest, os\nclass C(unittest.TestCase):\n    def test_c(self): os._exit(0)\n").unwrap();
        let r = all(&s, &["test_a.Sums.test_b", "test_c"], &[]);
        assert_eq!(states(&r), ["C test_c Failed", "Sums test_b Passed"], "{r:#?}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn pytest_is_run() {
        // `PYTEST` names a Python that has it, where the one of the computer has not.
        let with = std::env::var("PYTEST").unwrap_or(if cfg!(windows) { "python".into() } else { "python3".into() });
        // The shell of the person can find another Python than this test does, and that one runs the tests.
        let mut ask = if cfg!(unix) { Command::new(std::env::var("SHELL").unwrap_or("/bin/sh".into())) } else { Command::new(&with) };
        if cfg!(unix) { ask.args(["-l", "-c", &format!("'{with}' -m pytest --version")]) } else { ask.args(["-m", "pytest", "--version"]) };
        if !ask.stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) { return println!("SKIPPED pytest: {with} does not have it") }
        let d = place("pytest", &[
            ("pytest.ini", "[pytest]\naddopts = -ra -q -x --tb=no\nlog_cli = true\n"),
            ("tests/test_a.py", "import pytest, logging\ndef test_ok():\n    logging.warning('x')\n    print('loud')\n@pytest.mark.parametrize('n', ['a ' * 60, 'b'], ids=['a ' * 60, 'b'])\ndef test_rejects(n):\n    print('=====')\n    print('banner')\n    assert n == 'b'\n@pytest.fixture\ndef port(): raise OSError('no port')\ndef test_setup(port): pass\n@pytest.fixture\ndef down():\n    yield\n    raise OSError('cannot close')\ndef test_teardown(down): pass\n@pytest.mark.skip(reason='needs a board')\ndef test_board(): pass\n@pytest.mark.xfail\ndef test_known(): assert 0\nclass Test:\n    def test_in(self): helper()\ndef helper():\n    raise ValueError('deep')\n"),
            ("tests/test_c.py", "import nothing\n"),
        ]);
        let s = Suite { with: with.clone(), ..find(&d).remove(0) };
        assert_eq!(s.kit, Kit::Pytest);
        let r = all(&s, &[], &[]);
        let long = format!("test_rejects[{}] Failed", "a ".repeat(60));
        assert_eq!(states(&r), ["Test test_in Failed", "test_board Skipped", "test_known Passed", "test_ok Passed", &long, "test_rejects[b] Passed", "test_setup Failed", "test_teardown Failed", "the file could not be read Failed"], "{r:#?}");
        let t = |n: &str| r.trials.iter().find(|t| t.name.starts_with(n)).unwrap();
        assert!(t("test_rejects[a").said.contains("banner") && t("test_board").said == "needs a board" && r.broken.is_none());
        assert_eq!((t("Test test_in").place.clone(), definition(&s, t("test_rejects[b")).map(|x| x.1)), (Some(("tests/test_a.py".into(), 25)), Some(6)));
        let r = all(&s, &["tests/test_a.py::test_ok", "tests/test_a.py::test_old"], &[]);
        assert_eq!((states(&r), r.gone, r.broken), (vec!["test_ok Passed".to_string()], vec!["tests/test_a.py::test_old".to_string()], None));
        std::fs::write(d.join("tests/test_c.py"), "import os\ndef test_dies(): os._exit(0)\n").unwrap();
        assert_eq!(states(&all(&s, &["tests/test_c.py"], &[])), ["test_dies Failed"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn ctest_builds_first() {
        if !here("cmake", &["--version"]) || !here("cc", &["--version"]) { return }
        let d = place("ctest", &[("CMakeLists.txt", "cmake_minimum_required(VERSION 3.10)\nproject(a C)\nenable_testing()\nadd_executable(t t.c)\nadd_test(NAME sums COMMAND t)\n"), ("t.c", "int main(void) { return 1; }\n")]);
        assert!(Command::new("cmake").args(["-S", ".", "-B", "build"]).current_dir(&d).stdout(Stdio::null()).status().unwrap().success());
        let s = find(&d).remove(0);
        // A Mac has make 3.81, which compares whole seconds. An edit in the second of the last build is no news to it.
        let write = |text: &str| {
            let second = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
            let built = second(std::fs::metadata(d.join("build/t")).unwrap().modified().unwrap());
            while second(std::time::SystemTime::now()) <= built { std::thread::sleep(Duration::from_millis(20)) }
            std::fs::write(d.join("t.c"), text).unwrap();
        };
        assert_eq!(states(&all(&s, &[], &[])), ["sums Failed"]);
        write("int main(void) { return 0; }  \n");
        assert_eq!(states(&all(&s, &["sums"], &[])), ["sums Passed"]);
        write("int main(void) { return x; }  \n\n");
        assert!(all(&s, &[], &[]).broken.is_some_and(|b| b.contains("undeclared") || b.contains("undefined")));
        std::fs::remove_dir_all(d).unwrap();
    }
}

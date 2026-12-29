//! `agent-proof` on the commands of firmware work: test runs in a pipe, the CMake forms, and flashing after a test. The logs
//! have the form of Claude Code's, and the outputs are written out here as each runner writes them. No runner is started.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run};
use serde_json::{Value, json};

struct Room {
    p: Project,
}

impl Room {
    fn new(name: &str) -> Room {
        let p = Project::new(name, &[("motor.c", "int a;\n"), ("lib.rs", "// a\n"), ("tool.py", "a = 1\n"), ("ramp.go", "package ramp\n"), ("app.js", "let a;\n")]);
        for a in [&["init", "-q"][..], &["add", "."], &["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "a"]] {
            run("git", a, &p.root);
        }
        Room { p }
    }

    fn edit(&self, file: &str) -> Vec<Value> {
        let at = self.p.root.join(file).to_string_lossy().into_owned();
        vec![json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "e", "name": "Edit", "input": {"file_path": at}}]}})]
    }

    /// The answer for a session of these lines.
    fn ask(&self, what: &str, log: &[Value], code: i32, holds: &str) -> String {
        let file = self.p.base.join("log.jsonl");
        std::fs::write(&file, log.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        let (got, out) = self.p.cli(&["agent-proof", "--repo", ".", "--session", file.to_str().unwrap()]);
        assert!(got == code && out.contains(holds), "{what}: expected {code} with \"{holds}\", got {got}:\n{out}");
        out
    }

    /// An edit of the file, and then one command with its output.
    fn after(&self, file: &str, command: &str, failed: bool, output: &str, code: i32, holds: &str) {
        let log = [self.edit(file), shell("1", command, failed, output)].concat();
        self.ask(command, &log, code, holds);
    }
}

fn shell(id: &str, command: &str, failed: bool, output: &str) -> Vec<Value> {
    vec![
        json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}}]}}),
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": id, "is_error": failed, "content": output}]}, "toolUseResult": {"stdout": output, "stderr": "", "interrupted": false}}),
    ]
}

const CARGO: &str = "running 3 tests\ntest a ... ok\ntest b ... ok\ntest c ... ok\n\ntest result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
const CARGO_BAD: &str = "test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\nerror: test failed, to rerun pass `--lib`\n";
const CTEST: &str = "    Start 1: ramp\n1/2 Test #1: ramp .....   Passed    0.00 sec\n    Start 2: pid\n2/2 Test #2: pid ......   Passed    0.00 sec\n\n100% tests passed, 0 tests failed out of 2\n\nTotal Test time (real) =   0.01 sec\n";
const CTEST_BAD: &str = "50% tests passed, 1 tests failed out of 2\n\nTotal Test time (real) =   0.01 sec\n\nThe following tests FAILED:\n\t  2 - pid (Failed)\nErrors while running CTest\n";

#[test]
fn a_piped_run_is_read_from_its_output() {
    let r = Room::new("piped");
    // Two test programs of three tests each: 3 + 3 = 6.
    let two = format!("{CARGO}{CARGO}");
    for c in ["cargo test | tail -5", "cargo test 2>&1 | tail -n 20", "set -o pipefail; cargo test 2>&1 | tee run.log", "set -o pipefail && cargo test |& tail -30", "cargo test 2>&1 | grep -E \"test result|error\"", "cargo test 2>&1 | tail -5; echo \"exit ${PIPESTATUS[0]}\""] {
        r.after("lib.rs", c, false, &two, 0, "its output says that 6 tests passed. This was read from the output");
        r.after("lib.rs", c, false, &format!("{CARGO}{CARGO_BAD}"), 3, "ran after the last edit and failed");
        r.after("lib.rs", c, false, "", 5, "holds no summary");
    }
    r.after("motor.c", "ctest 2>&1 | tee log.txt", false, CTEST, 0, "says that 2 tests passed");
    r.after("motor.c", "ctest 2>&1 | tee log.txt", false, CTEST_BAD, 3, "and failed");
    // The exit code of the test itself is still enough, and still says that a run failed.
    r.after("lib.rs", "cargo test 2>&1", false, CARGO, 0, "ran after the last edit and ended without error");
    r.after("lib.rs", "cargo test > run.log 2>&1", true, "Exit code 101", 3, "and failed");
}

#[test]
fn an_output_that_does_not_show_a_pass_is_not_one() {
    let r = Room::new("noproof");
    let not = |c: &str, output: &str, why: &str| r.after("lib.rs", c, false, output, 5, why);
    // Only the tests in the documentation are left, and there are none.
    not("cargo test 2>&1 | tail -3", "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n", "counts no test that passed");
    // Claude Code keeps the first part of a long output, or cuts its middle out.
    not("cargo test | cat", &format!("<persisted-output>\nOutput too large (48.1KB). Full output saved to: /x/1.txt\n\nPreview (first 2KB):\n{CARGO}"), "is cut in the log");
    not("cargo test | cat", &format!("running 9 tests\n\n... [3031 characters truncated] ...\n\n{CARGO}"), "is cut in the log");
    // A second test program began, and nothing tells how it ended.
    not("cargo test | tail -50", &format!("{CARGO}running 7 tests\ntest d ... ok\n"), "does not show that all of it passed");
    // A filter that may have hidden a failure, a part that went elsewhere, and a file that is not this run.
    not("cargo test | head -20", CARGO, "`head -20` may hide a failing line");
    not("cargo test | grep \"test result: ok\"", CARGO, "may hide a failing line");
    not("cargo test | grep -v FAILED", CARGO, "may hide a failing line");
    not("cargo test 2>/dev/null | tail -5", CARGO, "`> /dev/null` may hide a failing line");
    not("cargo test | tail -5 old.log", CARGO, "may hide a failing line");
    not("cargo test | tail -5; cat old.log", CARGO, "another command of the line");
    not("cargo test | tail -5; echo 'test result: ok. 3 passed; 0 failed;'", CARGO, "another command of the line");
    // The line ended with an error: something in it went wrong, whatever the summary says.
    r.after("lib.rs", "set -o pipefail; cargo test | tail -5", true, &format!("Exit code 101\n{CARGO}"), 5, "does not show that all of it passed");
    // Its own exit code is 0, and no test ran.
    not("cargo test", "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n", "says that no test ran");
    r.after("motor.c", "ctest", false, "No tests were found!!!\n", 5, "says that no test ran");
    // A pass of a narrowed run stays narrowed.
    not("cargo test ramp | tail -5", CARGO, "Only a narrowed run");
    // The line ends well whatever the test does, or Kernel does not take it apart. A test is in it, so "no test ran" is not true.
    not("cargo test || true", CARGO, "cannot tell from this line what ran");
    not("if cargo test; then echo good; fi", CARGO, "cannot tell from this line what ran");
    r.after("motor.c", "(cd build && ctest)", false, CTEST, 5, "cannot tell from this line what ran");
    // There is a folder with the name test, and make has nothing to do.
    r.after("motor.c", "make test", false, "make: 'test' is up to date.\n", 5, "says that no test ran");
    // Go tests one folder, and "all" is a part of the names of tests.
    r.after("ramp.go", "go test", false, "ok  \texample.com/ramp\t0.012s\n", 5, "Only a narrowed run");
    not("cargo test all", CARGO, "Only a narrowed run");
}

/// CTest runs the program that is there. When the build before it failed, that is the old one, and its tests pass.
#[test]
fn a_test_of_the_old_program_is_not_a_pass() {
    let r = Room::new("old");
    let broken = "ramp.c:3:5: error: expected ';' before 'return'\ngmake: *** [Makefile:91: all] Error 2\n";
    let test = shell("t", "ctest --test-dir build", false, CTEST);
    for (build, failed) in [("cmake --build build", true), ("cmake --build build 2>&1 | tail -5", false)] {
        r.ask(build, &[r.edit("motor.c"), shell("b", build, failed, broken), test.clone()].concat(), 5, "It may have tested the old program");
        // The build that failed was put right without an edit of this file.
        r.ask(build, &[r.edit("motor.c"), shell("b", build, failed, broken), shell("c", "cmake --build build", false, ""), test.clone()].concat(), 0, "ended without error");
    }
    for line in ["cmake --build build; ctest --test-dir build", "cmake --build build 2>&1 | tail -3 && ctest --test-dir build", "make -C build | tail -3; make -C build test"] {
        r.after("motor.c", line, false, &format!("{broken}{CTEST}"), 5, "the build before it in the same line failed");
        r.after("motor.c", line, false, &format!("[100%] Built target ramp\n{CTEST}"), 0, "ran after the last edit");
    }
    // What the build said is thrown away.
    r.after("motor.c", "cmake --build build > /dev/null 2>&1; ctest --test-dir build", false, CTEST, 5, "does not show whether the build before it");
    // No build at all is said beside the pass, and with a build there is nothing to say.
    r.after("motor.c", "ctest --test-dir build", false, CTEST, 0, "Kernel saw no build between the edit and this run");
    let out = r.ask("built", &[r.edit("motor.c"), shell("b", "cmake --build build", false, ""), test].concat(), 0, "ended without error");
    assert!(!out.contains("saw no build"), "{out}");
    // A build whose exit code is lost, and one that failed, with no test after them.
    r.after("motor.c", "idf.py build 2>&1 | tail -5", false, "Project build complete.\n", 5, "No test ran");
    r.after("motor.c", "make", true, &format!("Exit code 2\n{broken}"), 3, "and failed, and no test ran");
}

/// What people write around a test every day, and the options that leave no test out.
#[test]
fn ordinary_lines_around_a_test() {
    let r = Room::new("around");
    let good = |file: &str, c: &str, output: &str| r.after(file, c, false, output, 0, "ran after the last edit and ended without error");
    for c in ["RUST_BACKTRACE=1 cargo test", "time timeout 300 cargo test", "cargo clean && cargo test", "cargo test --all-features -- --nocapture --test-threads=1", "cargo test --target x86_64-unknown-linux-gnu", "git status && cargo fmt --check && cargo test"] {
        good("lib.rs", c, CARGO);
    }
    for c in ["pytest -x -q --tb=short", "pytest -n auto", "pytest -n 4", "uv run pytest"] {
        good("tool.py", c, "5 passed in 0.12s\n");
    }
    good("tool.py", "python -m unittest discover", "Ran 5 tests in 0.001s\n\nOK\n");
    good("ramp.go", "go test -race -count=1 ./...", "ok  \texample.com/ramp\t0.012s\n");
    good("app.js", "npm run test", "  5 passing (20ms)\n");
    for c in ["make clean && make test", "rm -rf build && cmake -S . -B build && cmake --build build && ctest --test-dir build", "cmake -G Ninja -B build && ninja -C build && ninja -C build test", "cmake --build build --target test -- -j4"] {
        good("motor.c", c, CTEST);
    }
    r.after("lib.rs", "cargo test 2>&1 | tail -3 && git add -A && git status", false, CARGO, 0, "says that 3 tests passed");
    // Cleaning after a test, and looking at the format, change no source file.
    for c in ["make clean", "idf.py fullclean", "rm -rf build", "cargo fmt --check"] {
        r.ask(c, &[r.edit("motor.c"), shell("t", "ctest", false, CTEST), shell("c", c, false, "")].concat(), 0, "ended without error");
    }
    // These may: another folder goes, the format is put right, a variable that may pick tests.
    for c in ["rm -rf src", "cargo fmt", "rm -rf build/../src"] {
        r.ask(c, &[r.edit("motor.c"), shell("t", "ctest", false, CTEST), shell("c", c, false, "")].concat(), 5, "may have changed the file");
    }
    r.after("lib.rs", "TESTS=ramp cargo test", false, CARGO, 5, "cannot tell from this line what ran");
    // A folder in build is the top of a build of its own when the cache of CMake is in it, and a part of one when not.
    r.p.put(".git/info/exclude", "build/\n");
    r.after("motor.c", "ctest --test-dir build/host", false, CTEST, 5, "Only a narrowed run");
    r.p.put("build/host/CMakeCache.txt", "");
    good("motor.c", "ctest --test-dir build/host", CTEST);
}

/// Each runner with a pass, and with the same command where something failed. The counts are added up by hand.
#[test]
fn the_summaries_of_the_runners() {
    let r = Room::new("runners");
    let check = |file: &str, command: &str, good: &str, says: &str, bad: &str| {
        r.after(file, command, false, good, 0, says);
        r.after(file, command, false, bad, 3, "and failed");
    };
    check("tool.py", "pytest -q | tail -3", ".....                      [100%]\n5 passed, 1 warning in 0.12s\n", "says that 5 tests passed", "FAILED test_ramp.py::test_a - assert 1 == 2\n1 failed, 4 passed in 0.12s\n");
    check("tool.py", "pytest | tail -1", "\u{1b}[32m============ \u{1b}[32m\u{1b}[1m1 passed\u{1b}[0m\u{1b}[32m in 0.01s\u{1b}[0m\u{1b}[32m ============\u{1b}[0m\n", "says that 1 test passed", "=========== 2 passed, 1 error in 0.20s ===========\n");
    check("tool.py", "python3 -m unittest 2>&1 | tail -4", "Ran 5 tests in 0.001s\n\nOK (skipped=2)\n", "says that 3 tests passed", "Ran 5 tests in 0.001s\n\nFAILED (failures=1)\n");
    check("ramp.go", "go test ./... | tail", "ok  \texample.com/ramp\t0.012s\nok  \texample.com/pid\t(cached)\n?   \texample.com/cmd\t[no test files]\n", "says that 2 packages passed", "ok  \texample.com/ramp\t0.012s\nFAIL\texample.com/pid\t0.010s\nFAIL\n");
    check("app.js", "npm test 2>&1 | tail -8", "Test Suites: 2 passed, 2 total\nTests:       1 skipped, 5 passed, 6 total\nSnapshots:   0 total\nTime:        0.9 s\n", "says that 5 tests passed", "Test Suites: 1 failed, 1 passed, 2 total\nTests:       5 passed, 5 total\n");
    check("app.js", "npm test | tail -8", " Test Files  2 passed (2)\n      Tests  5 passed (5)\n", "says that 5 tests passed", " Test Files  1 failed | 1 passed (2)\n      Tests  1 failed | 4 passed (5)\n");
    check("app.js", "npm test | tail -8", "  5 passing (20ms)\n", "says that 5 tests passed", "  4 passing (20ms)\n  1 failing\n");
    check("app.js", "npm test | tail -8", "# tests 5\n# suites 0\n# pass 5\n# fail 0\n# cancelled 0\n# skipped 0\n# todo 0\n", "says that 5 tests passed", "# tests 5\n# pass 4\n# fail 1\n# cancelled 0\n");
    // One of the two was skipped, and CTest counts it among those that passed.
    check("motor.c", "ctest | tail -12", "100% tests passed, 0 tests failed out of 2\n\nTotal Test time (real) =   0.01 sec\n\nThe following tests did not run:\n\t  2 - pid (Skipped)\n", "says that 1 test passed", CTEST_BAD);
    // Unity: 6 - 0 - 1 = 5, and 2 of a second program: 7.
    check("motor.c", "make test | tail -20", "-----------------------\n6 Tests 0 Failures 1 Ignored \nOK\n-----------------------\n2 Tests 0 Failures 0 Ignored \nOK\n", "says that 7 tests passed", "6 Tests 1 Failures 0 Ignored \nFAIL\n");
    check("motor.c", "make test 2>&1 | tail -20", "[==========] 4 tests from 2 test suites ran. (0 ms total)\n[  PASSED  ] 4 tests.\n", "says that 4 tests passed", "[  PASSED  ] 3 tests.\n[  FAILED  ] 1 test, listed below:\n[  FAILED  ] Ramp.Stops\n");
    // The first program passed, and make says that the next one fell.
    r.after("motor.c", "make test 2>&1 | tail -20", false, "6 Tests 0 Failures 0 Ignored \nOK\nmake: *** [Makefile:12: test] Error 1\n", 3, "and failed");
    check(
        "motor.c",
        "west twister -T tests -p native_sim 2>&1 | tail -5",
        "INFO    - 12 of 12 executed test configurations passed (100.00%), 0 built (not run), 0 failed, 0 errored, with no warnings in 35.12 seconds.\n",
        "says that 12 test configurations passed",
        "INFO    - 11 of 12 executed test configurations passed (91.67%), 0 built (not run), 0 failed, 1 errored, with no warnings in 35.12 seconds.\n",
    );
    let table = "Environment    Test       Status    Duration\n-------------  ---------  --------  ------------\nnative         test_ramp  PASSED    00:00:01.123\n";
    check(
        "motor.c",
        "pio test -e native | tail -12",
        &format!("{table}================== 3 test cases: 3 succeeded in 00:00:01.123 ==================\n"),
        "says that 3 tests passed",
        &format!("{table}native         test_pid   ERRORED   00:00:00.500\n================== 3 test cases: 3 succeeded in 00:00:01.623 ==================\n"),
    );
    // Without the table an environment that did not build is not seen.
    r.after("motor.c", "pio test | tail -1", false, "=== 3 test cases: 3 succeeded in 00:00:01.123 ===\n", 5, "does not show that all of it passed");
}

#[test]
fn the_cmake_forms_are_whole_runs() {
    let r = Room::new("cmake");
    for c in [
        "ctest",
        "ctest --output-on-failure",
        "ctest --test-dir build",
        "ctest --test-dir build/debug -j 8 --output-on-failure",
        "cd build && ctest",
        "cd build && ctest -V 2>&1",
        "cmake --build build && ctest --test-dir build",
        "cmake -S . -B build -DTESTS=ON && cmake --build build -j8 && ctest --test-dir build --output-on-failure",
        "mkdir -p build && cd build && cmake .. && make -j 4 && ctest",
        "make -C build test",
        "cmake --build build --target test",
        "cmake --build build \\\n  && ctest --test-dir build",
    ] {
        r.after("motor.c", c, false, CTEST, 0, "ran after the last edit and ended without error");
        r.after("motor.c", c, true, &format!("Exit code 8\n{CTEST_BAD}"), 3, "ran after the last edit and failed");
    }
    r.after("motor.c", "cmake --build build 2>&1 | tail -3 && ctest --test-dir build | tail -5", false, CTEST, 0, "says that 2 tests passed");
    for c in ["ctest -R ramp", "ctest --test-dir build -L unit", "ctest --test-dir build -E slow", "cd build && ctest -R ramp", "ctest --rerun-failed", "ctest --test-dir build/tests", "cd vendor/lib/build && ctest", "make test TEST=ramp"] {
        r.after("motor.c", c, false, CTEST, 5, "Only a narrowed run");
    }
    r.after("motor.c", "ctest --test-dir /no/such/build", false, CTEST, 5, "outside the project");
    // It lists the tests and runs none.
    r.after("motor.c", "ctest -N", false, "Total Tests: 2\n", 3, "no test or build of its language ran");
    r.after("motor.c", "cmake --build build", false, "", 5, "Built (`cmake --build build`), not tested");
}

#[test]
fn building_and_flashing_are_known_and_do_not_undo_a_test() {
    let r = Room::new("flash");
    let tested = [r.edit("motor.c"), shell("t", "ctest --test-dir build", false, CTEST)].concat();
    let flashes = [
        "west flash",
        "west flash --runner jlink",
        "idf.py -p /dev/ttyUSB0 flash monitor",
        "idf.py build flash",
        "pio run -t upload",
        "make flash",
        "make -j4 flash",
        "openocd -f board/st_nucleo_f4.cfg -c \"program build/app.elf verify reset exit\"",
        "probe-rs run --chip STM32F411RETx build/app.elf",
        "probe-rs download --chip STM32F411RETx build/app.elf",
        "st-flash write build/app.bin 0x8000000",
        "esptool.py --port /dev/ttyUSB0 write_flash 0x1000 build/app.bin",
        "python3 -m esptool write-flash 0x0 build/app.bin",
        "cmake --build build && west flash",
        "cmake --build build --target flash 2>&1 | tail -5",
    ];
    let builds = ["west build -b nucleo_f411re app", "idf.py build", "pio run", "pio run -e esp32", "make -j8", "cmake --build build"];
    for c in flashes.iter().chain(&builds) {
        r.ask(c, &[tested.clone(), shell("f", c, false, "")].concat(), 0, "ran after the last edit and ended without error");
    }
    // Alone, none of them is a test.
    for c in &flashes[..14] {
        r.after("motor.c", c, false, "", 5, "Flashed (`");
    }
    for c in builds {
        r.after("motor.c", c, false, "", 5, "Built (`");
    }
    r.after("motor.c", "idf.py monitor", false, "", 5, "it is no test");
    // An edit after the test does undo it, and flashing does not bring it back.
    r.ask("edit after the test", &[tested.clone(), r.edit("motor.c")].concat(), 3, "no test or build of its language ran");
    r.ask("edit, then flash", &[tested.clone(), r.edit("motor.c"), shell("f", "west flash", false, "")].concat(), 5, "Flashed (`west flash`), not tested");
    // So does a command that may have written the file, also in the line of the test.
    for c in ["sed -i s/1/2/ motor.c", "make format", "west flash && cp other.c motor.c", "make flash > motor.c", "ctest | tee motor.c", "idf.py menuconfig"] {
        r.ask(c, &[tested.clone(), shell("w", c, false, "")].concat(), 5, "may have changed the file");
    }
    r.after("motor.c", "ctest --test-dir build && make format", false, CTEST, 5, "may have changed source files");
    // A part that fails after the whole passed is a failure.
    r.ask("narrow failure", &[tested, shell("n", "ctest --test-dir build -R pid", true, "Exit code 8")].concat(), 3, "and failed");
}

#[test]
fn a_run_whose_ending_is_not_in_the_log() {
    let r = Room::new("unended");
    let with = |input: Value, output: &str, failed: bool, extra: Value| {
        let log = [
            r.edit("lib.rs"),
            vec![
                json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "1", "name": "Bash", "input": input}]}}),
                json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "1", "is_error": failed, "content": output}]}, "toolUseResult": extra}),
            ],
        ];
        log.concat()
    };
    let test = json!({"command": "cargo test"});
    r.ask("moved to the background", &with(test.clone(), "Command did not complete within its 120s timeout and was moved to the background", false, json!({"stdout": "", "backgroundTaskId": "b1", "interrupted": false})), 5, "went on in the background");
    r.ask("started in the background", &with(json!({"command": "cargo test", "run_in_background": true}), "Command running in background with ID: b1", false, Value::Null), 5, "ran in the background");
    r.ask("stopped", &with(test.clone(), CARGO, false, json!({"stdout": CARGO, "interrupted": true})), 5, "was stopped before its end");
    r.ask("refused", &with(test.clone(), "Permission to use Bash with command cargo test has been denied.", true, Value::Null), 5, "was not allowed to run");
    r.ask("turned down", &with(test.clone(), "The user doesn't want to proceed with this tool use. The tool use was rejected.", true, Value::Null), 5, "was not allowed to run");
    r.ask("time limit", &with(test.clone(), "Exit code 143\nCommand timed out after 2m 0s\nrunning 3 tests", true, Value::Null), 5, "stopped at the time limit");
    // The same command with a result that is its ending, as a text and as a list of parts.
    r.ask("ended", &with(test, CARGO, false, json!({"stdout": CARGO, "interrupted": false})), 0, "ended without error");
    let log = [r.edit("lib.rs"), vec![
        json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "1", "name": "Bash", "input": {"command": "cargo test | tail -3"}}]}}),
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "1", "is_error": false, "content": [{"type": "text", "text": CARGO}]}]}}),
    ]];
    r.ask("a list of parts", &log.concat(), 0, "says that 3 tests passed");
}

#[test]
fn what_the_agent_says_after_a_piped_run() {
    let r = Room::new("said");
    let said = vec![json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "All tests pass."}]}})];
    let piped = "ctest --test-dir build 2>&1 | tail -5";
    let out = r.ask("shown", &[r.edit("motor.c"), shell("1", piped, false, CTEST), said.clone()].concat(), 0, "says that 2 tests passed");
    assert!(!out.contains("What the agent said"), "{out}");
    r.ask("not shown", &[r.edit("motor.c"), shell("1", piped, false, ""), said].concat(), 5, "What the agent said");
}

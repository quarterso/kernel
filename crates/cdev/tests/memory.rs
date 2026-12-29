//! Each kind of memory error as a small real C program, run on real tools where they are, and read from recorded
//! output everywhere.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::{Folder, GO_ON, cc, compile, line_of, needs};
use quarter_cdev::memory::{
    Finding, Kind, MemReport, MemTool, Program, check, check_project, read_leaks, read_sanitizers,
    read_valgrind, sanitizer_flags,
};

/// Program, what valgrind finds, what the sanitizers find, the line it is on.
type Case = (&'static str, &'static [Kind], &'static [Kind], &'static str);
const CASES: &[Case] = &[
    ("leak", &[Kind::Leak], &[Kind::Leak], "malloc("),
    (
        "invalid_read",
        &[Kind::Overflow],
        &[Kind::Overflow],
        "sum += a[i]",
    ),
    (
        "invalid_write",
        &[Kind::Overflow],
        &[Kind::Overflow],
        "s[n] = '!'",
    ),
    (
        "use_after_free",
        &[Kind::UseAfterFree],
        &[Kind::UseAfterFree],
        "printf(",
    ),
    (
        "double_free",
        &[Kind::DoubleFree],
        &[Kind::DoubleFree],
        "free(p)",
    ),
    ("bad_free", &[Kind::BadFree], &[Kind::BadFree], "free(q)"),
    (
        "uninitialised",
        &[Kind::Uninitialised],
        &[],
        "if (p[1] > 3)",
    ),
    (
        "null",
        &[Kind::InvalidRead],
        &[Kind::InvalidRead],
        "head->value",
    ),
    // Valgrind does not watch local arrays. The sanitizers do.
    ("stack_buffer", &[], &[Kind::Overflow], "nums[i] = 9"),
    ("fd_leak", &[Kind::FdLeak, Kind::Leak], &[], "fopen("),
    ("ub", &[], &[Kind::Other, Kind::Other], "big + 1"),
    ("clean", &[], &[], "main"),
];

fn recorded(name: &str) -> String {
    std::fs::read_to_string(common::root().join("tests/data/mem").join(name)).unwrap_or_default()
}

fn fits(name: &str, found: &[Finding], want: &[Kind], text: &str) {
    let kinds: Vec<Kind> = found.iter().map(|f| f.kind).collect();
    assert_eq!(kinds, want, "{name}: {found:#?}");
    for f in found {
        assert!(
            f.plain.ends_with('.') && !f.title.is_empty() && !f.plain.contains("  "),
            "{f:?}"
        );
    }
    let Some(first) = found.first() else { return };
    let at = first
        .at
        .as_ref()
        .unwrap_or_else(|| panic!("{name} has no place: {first:#?}"));
    let mut line = line_of(&format!("mem/{name}.c"), text);
    if name == "double_free" {
        line += 1; // The second free is the wrong one.
    }
    assert_eq!(
        (at.line, at.path.file_name().unwrap().to_str().unwrap()),
        (line, format!("{name}.c").as_str()),
        "{first:#?}"
    );
    assert!(
        first.stack[0].yours,
        "{name}: the person's frame comes first"
    );
}

#[test]
fn recorded_valgrind_reports() {
    for (name, want, _, text) in CASES {
        let xml = recorded(&format!("{name}.valgrind.xml"));
        assert!(!xml.is_empty());
        fits(name, &read_valgrind(&xml, "/tmp/hw".as_ref()), want, text);
    }
}

#[test]
fn recorded_sanitizer_reports() {
    for (name, _, want, text) in CASES {
        let gcc = read_sanitizers(&recorded(&format!("{name}.gcc.txt")), "/tmp/hw".as_ref());
        fits(name, &gcc, want, text);
        // clang had no symbolizer when this was recorded, so only the kinds can be told.
        let clang = recorded(&format!("{name}.clang.txt"));
        if !clang.is_empty() {
            let kinds: Vec<Kind> = read_sanitizers(&clang, "/tmp/hw".as_ref())
                .iter()
                .map(|f| f.kind)
                .collect();
            assert!(want.iter().all(|k| kinds.contains(k)), "{name}: {kinds:?}");
        }
    }
}

#[test]
fn the_words_hold_the_facts() {
    let first = |name: &str| read_valgrind(&recorded(name), "/tmp/hw".as_ref()).remove(0);
    let read = first("invalid_read.valgrind.xml");
    assert_eq!(read.title, "Read past the end of a block");
    assert_eq!(
        read.plain,
        "This reads 4 bytes past the end of a block of 20 bytes. The block was allocated at line 5 of invalid_read.c. An array of n elements has indexes 0 to n - 1."
    );
    let leak = first("leak.valgrind.xml");
    assert_eq!((leak.bytes, leak.blocks), (40, 1));
    assert!(
        leak.plain
            .starts_with("1 block of 40 bytes allocated at line 5 of leak.c was never freed."),
        "{}",
        leak.plain
    );
    let twice = first("double_free.valgrind.xml");
    assert_eq!(
        (
            twice.freed_at.unwrap().line,
            twice.allocated_at.unwrap().line
        ),
        (6, 5)
    );
    let fd = first("fd_leak.valgrind.xml");
    assert!(
        fd.plain.contains("/etc/passwd was opened at line 5"),
        "{}",
        fd.plain
    );
    let null = first("null.valgrind.xml");
    assert_eq!(null.title, "Read through a NULL pointer");
    let stack = read_sanitizers(&recorded("stack_buffer.gcc.txt"), "/tmp/hw".as_ref()).remove(0);
    assert!(
        stack.title == "Write past the end of nums" && stack.plain.contains("declared on line 5"),
        "{stack:#?}"
    );
}

#[test]
fn apples_leaks_report() {
    let found = read_leaks(&recorded("mac-leaks.txt"), "/tmp/hw".as_ref());
    assert_eq!(
        found
            .iter()
            .map(|f| (f.kind, f.bytes, f.blocks, f.at.as_ref().unwrap().line))
            .collect::<Vec<_>>(),
        [(Kind::Leak, 48, 1, 5), (Kind::Leak, 32, 1, 5)]
    );
    assert_eq!(found[0].stack[0].function, "make");
}

#[test]
fn broken_reports_never_panic() {
    let xml = recorded("double_free.valgrind.xml");
    let text = recorded("use_after_free.gcc.txt");
    for cut in (0..xml.len()).step_by(97) {
        read_valgrind(&xml[..cut], "/tmp/hw".as_ref());
    }
    for cut in (0..text.len())
        .step_by(53)
        .filter(|c| text.is_char_boundary(*c))
    {
        read_sanitizers(&text[..cut], "".as_ref());
        read_leaks(&text[..cut], "".as_ref());
    }
}

fn program(folder: &Folder, name: &str) -> Program {
    Program {
        path: folder.0.join(name),
        args: vec![],
        stdin: "typed\n".into(),
        cwd: folder.0.clone(),
    }
}

#[test]
fn real_valgrind() {
    if !needs(&["valgrind", "clang"]) {
        return;
    }
    for (name, want, _, text) in CASES {
        let folder = Folder::new();
        compile(&folder, &format!("mem/{name}.c"), cc(), &["-g"]);
        let mut lines = String::new();
        let report = check(&program(&folder, name), MemTool::Valgrind, &GO_ON, |l| {
            lines.push_str(l)
        });
        assert!(report.ran, "{report:?}");
        fits(name, &report.findings, want, text);
        assert_eq!(report.clean, want.is_empty(), "{report:?}");
        if *name == "clean" {
            assert_eq!((lines.as_str(), report.code), ("hello typed", Some(0)));
        }
    }
}

#[test]
fn real_sanitizers_with_both_compilers() {
    for compiler in ["clang", "gcc"] {
        if !needs(&[compiler]) || cfg!(windows) && compiler == "gcc" {
            continue; // gcc on Windows comes without the sanitizers.
        }
        for (name, _, want, text) in CASES {
            let folder = Folder::new();
            compile(
                &folder,
                &format!("mem/{name}.c"),
                compiler,
                sanitizer_flags(),
            );
            let report = check(&program(&folder, name), MemTool::Sanitizers, &GO_ON, |_| {});
            assert!(report.ran, "{report:?}");
            // LeakSanitizer looks for pointers in old stack memory too, and then a lost block does not look lost.
            if *name == "leak" && report.findings.is_empty() {
                println!("{compiler}: the leak was hidden by an old copy of the pointer");
                continue;
            }
            fits(name, &report.findings, want, text);
        }
    }
}

/// A program whose library is gone does nothing and ends with 127. That is no clean run. One that ends with 127 by itself is.
#[cfg(unix)]
#[test]
fn a_program_that_lacks_a_library_is_not_called_clean() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("cdev-lacks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The name in the comment is what tells a build with checks in it.
    let run = |says: &str| {
        let path = dir.join("app");
        std::fs::write(&path, format!("#!/bin/sh\n# __asan_\necho '{says}' >&2\nexit 127\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let p = Program { path, args: vec![], stdin: String::new(), cwd: dir.clone() };
        check(&p, MemTool::Sanitizers, &GO_ON, |_| {})
    };
    let r = run("./app: error while loading shared libraries: libx.so: cannot open shared object file: No such file or directory");
    assert!(!r.ran && !r.clean && r.summary.contains("libx.so"), "{r:?}");
    let r = run("nothing to do");
    assert!(r.ran && r.clean, "{r:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_plain_build_is_not_called_clean() {
    if !needs(&["clang"]) {
        return;
    }
    let folder = Folder::new();
    compile(&folder, "mem/clean.c", "clang", &["-g"]);
    let report: MemReport = check(
        &program(&folder, "clean"),
        MemTool::Sanitizers,
        &GO_ON,
        |_| {},
    );
    assert!(
        !report.ran && !report.clean && report.summary.contains("-fsanitize=address"),
        "{report:?}"
    );
    let gone = check(
        &program(&folder, "nothing"),
        MemTool::Valgrind,
        &GO_ON,
        |_| {},
    );
    assert!(
        !gone.ran && gone.summary.contains("Build the program first"),
        "{gone:?}"
    );
}

/// The small project under tests/c/words, in a folder of its own, built by its own Makefile.
fn words(folder: &Folder) -> std::path::PathBuf {
    for e in std::fs::read_dir(common::root().join("tests/c/words")).unwrap() {
        let from = e.unwrap().path();
        std::fs::copy(&from, folder.0.join(from.file_name().unwrap())).unwrap();
    }
    let done = std::process::Command::new("make")
        .current_dir(&folder.0)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
    folder.0.join("words")
}

#[test]
fn a_project_with_a_makefile_is_checked_in_two_ways() {
    if cfg!(not(target_os = "linux")) || !needs(&["make", "gcc", "valgrind"]) {
        return;
    }
    let folder = Folder::new();
    let path = words(&folder);
    let made = std::fs::metadata(&path).unwrap().modified().unwrap();
    let run = |args: &[&str], stdin: &str| {
        let program = Program {
            path: path.clone(),
            args: args.iter().map(|a| a.to_string()).collect(),
            stdin: stdin.into(),
            cwd: folder.0.clone(),
        };
        let mut heard = vec![];
        let r = check_project(&folder.0, &program, &GO_ON, |l| heard.push(l.to_string()));
        assert!(r.ran && !r.clean && r.missed.is_empty(), "{r:?}");
        (r, heard)
    };
    let places = |r: &MemReport| -> Vec<(Kind, String, u32)> {
        let place = |f: &Finding| {
            let at = f.at.as_ref().unwrap_or_else(|| panic!("{f:?}"));
            assert!(at.path.starts_with(&folder.0), "{at:?}");
            let name = at.path.file_name().unwrap().to_string_lossy();
            (f.kind, name.into_owned(), at.line)
        };
        r.findings.iter().map(place).collect()
    };
    let line = |file: &str, text: &str| line_of(&format!("words/{file}"), text);
    let made_at = line("table.c", "n->word = malloc");
    let leak = (Kind::Leak, "table.c".to_string(), made_at);

    // Without arguments only the leak is there. It is told once, though both checks see it.
    let (r, heard) = run(&[], "tree leaf tree\n");
    assert_eq!(places(&r), [leak.clone()], "{r:#?}");
    assert_eq!((r.findings[0].bytes, r.findings[0].blocks), (10, 2));
    assert_eq!(heard, ["leaf 1", "tree 2"]);

    let (r, _) = run(&["-d", "tree"], "tree leaf tree\n");
    let freed = line("table.c", "*at = n->next");
    let freed = (Kind::UseAfterFree, "table.c".to_string(), freed);
    assert_eq!(places(&r), [freed, leak.clone()], "{r:#?}");

    // Valgrind sees nothing wrong with a write past an array on the stack.
    let (r, _) = run(&["-s"], "tree pointers\n");
    let past = line("main.c", "big[i] = '\\0'");
    let past = (Kind::Overflow, "main.c".to_string(), past);
    assert_eq!(places(&r), [past, leak], "{r:#?}");
    assert!(r.findings[0].plain.contains("big"), "{r:#?}");

    // The project stays as it was.
    let now = std::fs::metadata(&path).unwrap().modified().unwrap();
    assert_eq!(now, made);
    let bytes = std::fs::read(&path).unwrap();
    assert!(!bytes.windows(7).any(|w| w == b"__asan_"));
}

#[test]
fn a_project_that_cannot_be_built_twice_says_so() {
    if cfg!(not(target_os = "linux")) || !needs(&["make", "gcc", "valgrind"]) {
        return;
    }
    let folder = Folder::new();
    folder.write("a.c", "int main(void) { return 0; }\n");
    // Its compiler is named by its whole path, so nothing can be put before it.
    folder.write("Makefile", "a: a.c\n\t/usr/bin/gcc -g -o a a.c\n");
    let done = std::process::Command::new("make")
        .current_dir(&folder.0)
        .status()
        .unwrap();
    assert!(done.success());
    let r = check_project(&folder.0, &program(&folder, "a"), &GO_ON, |_| {});
    assert!(r.ran && r.clean, "{r:?}");
    assert!(
        r.missed.starts_with("Writes past the end"),
        "{r:?}"
    );
    assert!(
        r.summary.contains("were not looked for") && r.summary.contains("without the sanitizers"),
        "{}",
        r.summary
    );
}

#[test]
fn without_debug_info_it_asks_for_it() {
    if !needs(&["valgrind", "clang"]) {
        return;
    }
    let folder = Folder::new();
    compile(&folder, "mem/invalid_read.c", cc(), &[]);
    let report = check(
        &program(&folder, "invalid_read"),
        MemTool::Valgrind,
        &GO_ON,
        |_| {},
    );
    assert!(
        report.summary.ends_with("Build with -g to see the lines."),
        "{report:?}"
    );
}

#[test]
fn an_endless_program_can_be_stopped_and_still_reports() {
    if !needs(&["valgrind", "clang"]) {
        return;
    }
    let folder = Folder::new();
    folder.write("loop.c", "#include <stdio.h>\n#include <stdlib.h>\nint main(void) {\n    int *p = malloc(4);\n    if (p[0]) puts(\"x\");\n    puts(\"go\");\n    fflush(stdout);\n    for (;;) { }\n}\n");
    let done = std::process::Command::new("clang")
        .args(["-g", "-w", "loop.c", "-o", "loop"])
        .current_dir(&folder.0)
        .status()
        .unwrap();
    assert!(done.success());
    let cancel = AtomicBool::new(false);
    let start = Instant::now();
    let report = check(&program(&folder, "loop"), MemTool::Valgrind, &cancel, |l| {
        if l == "go" {
            cancel.store(true, Ordering::Relaxed);
        }
    });
    assert!(start.elapsed() < Duration::from_secs(30) && !report.clean);
    assert_eq!(
        report.findings.iter().map(|f| f.kind).collect::<Vec<_>>(),
        [Kind::Uninitialised],
        "{report:?}"
    );
    assert!(report.summary.contains("stopped"), "{}", report.summary);
}

/// The task of the person sets a variable, and with it the loop writes one int past the end of `a`. Plain make builds the program
/// without the variable, in which nothing is wrong. The check has to be of the first one, and leaves the project as it is.
#[test]
fn the_second_build_has_the_command_and_the_variables_of_the_task() {
    if cfg!(not(target_os = "linux")) || !needs(&["make", "gcc"]) {
        return;
    }
    let folder = Folder::new();
    folder.write("a.c", "#ifndef N\n#define N 4\n#endif\nint main(void) {\n    int a[4];\n    for (int i = 0; i < N; i++)\n        a[i] = i;\n    return a[0];\n}\n");
    folder.write("Makefile", "other:\n\t@true\nprog: a.c\n\t$(CC) -g -O0 $(EXTRA) -o prog a.c\n");
    let step = quarter_cdev::build::BuildRequest { command: "make prog".into(), cwd: folder.0.clone(), env: vec![("EXTRA".into(), "-DN=5".into())] };
    let built = quarter_cdev::build::run(&step, &GO_ON, |_| {});
    assert!(built.ok, "{built:?}");
    let made = std::fs::read(folder.0.join("prog")).unwrap();
    let r = quarter_cdev::memory::check_build(&folder.0, &[step], &[], &program(&folder, "prog"), &GO_ON, |_| {});
    assert!(r.findings.iter().any(|f| f.kind == Kind::Overflow && f.at.as_ref().is_some_and(|a| a.line == 7)), "{r:?}");
    assert!(std::fs::read(folder.0.join("prog")).unwrap() == made, "the real program was written over");
    // A task that makes another program is no check of this one.
    let step = quarter_cdev::build::BuildRequest { command: "make other".into(), cwd: folder.0.clone(), env: vec![] };
    let r = quarter_cdev::memory::check_build(&folder.0, &[step], &[], &program(&folder, "prog"), &GO_ON, |_| {});
    assert!(!r.clean || !r.missed.is_empty(), "{r:?}");
    assert!(r.summary.contains("this build does not make prog"), "{r:?}");
}

/// A script compiled `lib/libx.a`, which the second build cannot do. The person's own code is checked all the same, and the library
/// is named. A tool that only wrote a header takes nothing away.
#[test]
fn a_library_of_a_step_that_is_not_repeated_is_named_and_the_own_code_is_checked() {
    if cfg!(not(target_os = "linux")) || !needs(&["make", "gcc", "ar", "valgrind"]) {
        return;
    }
    let folder = Folder::new();
    let sh = |line: &str| {
        let done = std::process::Command::new("sh").args(["-c", line]).current_dir(&folder.0).output().unwrap();
        assert!(done.status.success(), "{done:?}");
    };
    let skipped = ["lib (./build_lib.sh)".to_string()];
    let checked = || quarter_cdev::memory::check_build(&folder.0, &[], &skipped, &program(&folder, "prog"), &GO_ON, |_| {});
    std::fs::create_dir_all(folder.0.join("lib")).unwrap();
    folder.write("lib/x.c", "static struct { int a[2]; int room; } s;\nint past(int i) { s.a[i] = 1; return 0; }\n");
    folder.write("Makefile", "prog: main.c\n\tgcc -g -O0 -fno-stack-protector -o prog main.c lib/libx.a\n");
    folder.write("main.c", "int past(int i);\nint main(void) {\n    int a[4];\n    int i = 4;\n    a[i] = 1;\n    return past(2);\n}\n");
    sh("cd lib && gcc -g -c x.c && ar rcs libx.a x.o && cd .. && make");
    let r = checked();
    assert!(r.findings.iter().any(|f| f.at.as_ref().is_some_and(|a| a.line == 5)), "{r:#?}");
    assert!(r.missed.contains("lib/libx.a") && r.missed.contains(&skipped[0]), "{r:#?}");
    // The own code is right, and the library still writes past its array: no clean pass.
    folder.write("main.c", "int past(int i);\nint main(void) { return past(2); }\n");
    sh("make");
    let r = checked();
    assert!(r.clean && r.missed.contains("lib/libx.a"), "{r:#?}");
    // A tool, and the header that it wrote.
    folder.write("Makefile", "prog: main.c gen.h\n\tgcc -g -O0 -o prog main.c\n");
    folder.write("main.c", "#include \"gen.h\"\nint main(void) { return N; }\n");
    folder.write("gen.c", "#include <stdio.h>\nint main(void) { puts(\"#define N 0\"); return 0; }\n");
    sh("rm -r lib && gcc gen.c -o gen && ./gen > gen.h && make");
    let r = checked();
    assert!(r.clean && r.missed.is_empty(), "{r:#?}");
}

/// The program finds its library by `./lib`, from the folder that it runs in. That is the real project, so the program with checks took
/// the library without them, and the write past the array in it was not seen. With `$ORIGIN` it takes the one of the copy.
#[test]
fn a_library_that_is_found_from_the_folder_of_the_run_is_named() {
    if cfg!(not(target_os = "linux")) || !needs(&["make", "gcc", "ldd", "valgrind"]) {
        return;
    }
    let folder = Folder::new();
    std::fs::create_dir_all(folder.0.join("lib")).unwrap();
    folder.write("lib/x.c", "static struct { int a[2]; int room; } s;\nint past(int i) { s.a[i] = 1; return 0; }\n");
    folder.write("main.c", "int past(int i);\nint main(void) { return past(2); }\n");
    let checked = |rpath: &str| {
        folder.write("Makefile", &format!("prog: main.c lib/x.c\n\tgcc -g -O0 -shared -fPIC -o lib/libx.so lib/x.c\n\tgcc -g -O0 -o prog main.c -Llib -lx -Wl,-rpath,{rpath}\n"));
        let done = std::process::Command::new("make").arg("-B").current_dir(&folder.0).output().unwrap();
        assert!(done.status.success(), "{done:?}");
        check_project(&folder.0, &program(&folder, "prog"), &GO_ON, |_| {})
    };
    let r = checked("./lib");
    assert!(r.clean && r.missed.contains("lib/libx.so") && r.missed.contains("from the project itself"), "{r:#?}");
    let r = checked("'$$ORIGIN/lib'");
    assert!(r.findings.iter().any(|f| f.at.as_ref().is_some_and(|a| a.line == 2 && a.path.ends_with("lib/x.c"))), "{r:#?}");
    assert!(r.missed.is_empty(), "{r:#?}");
}

/// `out` is a link to `bin` by its whole path, and the Makefile writes the program through it. The second build works on
/// a copy of the project: it must not write through that link into the project.
#[cfg(unix)]
#[test]
fn the_second_build_leaves_the_real_program_as_it_was() {
    if cfg!(not(target_os = "linux")) || !needs(&["make", "gcc"]) {
        return;
    }
    let folder = Folder::new();
    folder.write("a.c", "int main(void) { return 0; }\n");
    folder.write("Makefile", "all: a.c\n\tgcc -g -o out/prog a.c\n");
    std::fs::create_dir_all(folder.0.join("bin")).unwrap();
    std::os::unix::fs::symlink(folder.0.join("bin"), folder.0.join("out")).unwrap();
    let done = std::process::Command::new("make").current_dir(&folder.0).output().unwrap();
    assert!(done.status.success(), "{done:?}");
    let made = std::fs::read(folder.0.join("bin/prog")).unwrap();
    let r = check_project(&folder.0, &program(&folder, "bin/prog"), &GO_ON, |_| {});
    assert!(r.ran, "{r:?}");
    assert!(std::fs::read(folder.0.join("bin/prog")).unwrap() == made, "the real program was written over");
}

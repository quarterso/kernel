//! Real compilers on small wrong programs, and the same output recorded, so this also checks without them.

mod common;

use common::{Folder, GO_ON, needs};
use quarter_cdev::build::{BuildRequest, BuildResult, Severity, read, run};

/// The title we expect, then the program. `gcc:` or `clang:` in front when only that one says it. `-lm:` when it is a
/// mistake only where the math library stands apart. On a Mac it is a part of the system's own.
const WRONG: &[(&str, &str)] = &[
    (
        "count has not been declared here",
        "int main(void) { return count; }",
    ),
    (
        "area is called before the compiler has seen it",
        "int main(void) { return area(2); }",
    ),
    (
        "malloc needs its header",
        "int main(void) { char *p = malloc(3); return p == 0; }",
    ),
    (
        "uint32_t needs its header",
        "int main(void) { uint32_t x = 0; return x; }",
    ),
    (
        "list_t is not a type the compiler knows",
        "int f(list_t *x);\nint main(void) { return 0; }",
    ),
    (
        "The file list.h was not found",
        "#include \"list.h\"\nint main(void) { return 0; }",
    ),
    (
        "A semicolon is missing",
        "int main(void) { int a = 1\n return a; }",
    ),
    (
        "A semicolon is missing",
        "struct p { int x; }\nint main(void) { return 0; }",
    ),
    (
        "One closing brace too many",
        "int main(void) { return 0; }\n}",
    ),
    (
        "A closing brace is missing",
        "int main(void) { if (1) { return 0; }",
    ),
    (
        "A closing parenthesis is missing",
        "int f(int);\nint main(void) { return f(1; }",
    ),
    (
        "A quote is never closed",
        "int puts(const char *);\nint main(void) { puts(\"hi); return 0; }",
    ),
    (
        "This else has no if",
        "int main(int n, char **v) { (void)v; if (n) ; n = 1; else n = 2; return n; }",
    ),
    ("A name was expected here", "int main(void);\n{ return 0; }"),
    (
        "A value was expected here",
        "int main(void) { int a = 1 + ; return a; }",
    ),
    (
        "f is declared in two different ways",
        "int f(int);\nlong f(int a) { return a; }\nint main(void) { return 0; }",
    ),
    (
        "f is static here but not where it was declared first",
        "int f(void);\nstatic int f(void) { return 1; }\nint main(void) { return f(); }",
    ),
    (
        "a is defined twice",
        "int main(void) { int a = 1; int a = 2; return a; }",
    ),
    ("main must return int", "void main(void) { }"),
    (
        "A type is missing",
        "static x = 3;\nint main(void) { return x; }",
    ),
    (
        "Some path reaches the end without a return",
        "int f(int a) { if (a) return 1; }\nint main(void) { return f(0); }",
    ),
    (
        "clang:f must return a value here",
        "int f(void) { return; }\nint main(void) { return f(); }",
    ),
    (
        "gcc:This return needs a value",
        "int f(void) { return; }\nint main(void) { return f(); }",
    ),
    (
        "clang:f is void and cannot return a value",
        "void f(void) { return 3; }\nint main(void) { f(); return 0; }",
    ),
    (
        "gcc:A void function cannot return a value",
        "void f(void) { return 3; }\nint main(void) { f(); return 0; }",
    ),
    (
        "missing an argument",
        "int f(int a, int b);\nint main(void) { return f(1); }",
    ),
    (
        "an argument too many",
        "int f(int a);\nint main(void) { return f(1, 2); }",
    ),
    (
        "This is not a function, but it is called like one",
        "int main(void) { int a = 2; return a(3); }",
    ),
    (
        "The two pointers point to different types",
        "int main(void) { double d = 1; int *p = &d; return *p; }",
    ),
    (
        "The two pointers point to different types",
        "void f(int *p);\nint main(void) { char c = 1; f(&c); return 0; }",
    ),
    (
        "A number is used where an address is needed",
        "int main(void) { int a = 2; int *p = a; return *p; }",
    ),
    (
        "An address is used where a number is needed",
        "int main(void) { int a = \"x\"; return a; }",
    ),
    (
        "* needs a pointer, and this is int",
        "int main(void) { int a = 2; return *a; }",
    ),
    (
        "[ ] is used on something that is not an array",
        "int main(void) { int a = 2; return a[0]; }",
    ),
    (
        "Use -> here, not .",
        "struct p { int x; };\nint f(struct p *q) { return q.x; }\nint main(void) { return 0; }",
    ),
    (
        "Use . here, not ->",
        "struct p { int x; };\nint f(struct p q) { return q->x; }\nint main(void) { return 0; }",
    ),
    (
        "struct p has no field y",
        "struct p { int x; };\nint f(struct p q) { return q.y; }\nint main(void) { return 0; }",
    ),
    (
        "The left side of the . is not a struct",
        "int main(void) { int a = 1; return a.x; }",
    ),
    (
        "The compiler has not seen what is inside struct node",
        "struct node;\nint f(struct node *n) { return n->v; }\nint main(void) { return 0; }",
    ),
    (
        "These two values cannot be combined like this",
        "struct p { int x; };\nint main(void) { struct p a = {1}; return a + 1; }",
    ),
    (
        "An array cannot be assigned with =",
        "int main(void) { char s[4]; s = \"abc\"; return s[0]; }",
    ),
    (
        "The left side cannot be changed",
        "int main(void) { int a = 1; a + 1 = 2; return a; }",
    ),
    (
        "n is const and cannot be changed",
        "int main(void) { const int n = 1; n = 2; return n; }",
    ),
    (
        "This memory is const and cannot be changed",
        "int main(void) { const char *s = \"a\"; *s = 'b'; return 0; }",
    ),
    (
        "A const promise is lost here",
        "int main(void) { const char *s = \"a\"; char *t = s; return *t; }",
    ),
    (
        "does not match",
        "#include <stdio.h>\nint main(void) { long n = 1; printf(\"%d\\n\", n); return 0; }",
    ),
    (
        "The format asks for more values than it gets",
        "#include <stdio.h>\nint main(void) { printf(\"%d %d\\n\", 1); return 0; }",
    ),
    (
        "There are more values than % places",
        "#include <stdio.h>\nint main(void) { printf(\"%d\\n\", 1, 2); return 0; }",
    ),
    (
        "The format should be fixed text",
        "#include <stdio.h>\nint main(int c, char **v) { (void)c; printf(v[0]); return 0; }",
    ),
    (
        "printf does not know this %",
        "#include <stdio.h>\nint main(void) { printf(\"%y\\n\", 1); return 0; }",
    ),
    (
        "sum is read before it has a value",
        "int main(void) { int sum; return sum; }",
    ),
    (
        "clang:sum is read before it has a value",
        "int main(int c, char **v) { int sum; (void)v; if (c > 1) sum = 2; return sum; }",
    ),
    ("n is never used", "int main(void) { int n = 2; return 0; }"),
    (
        "n gets a value that nobody reads",
        "int main(void) { int n; n = 2; return 0; }",
    ),
    (
        "The parameter b is never used",
        "int f(int a, int b) { return a; }\nint main(void) { return f(1, 2); }",
    ),
    (
        "helper is never used",
        "static int helper(void) { return 1; }\nint main(void) { return 0; }",
    ),
    (
        "This line does nothing",
        "int main(void) { int a = 1; a == 2; return a; }",
    ),
    (
        "= sets a value, == compares",
        "int main(void) { int a = 1; if (a = 2) return 1; return a; }",
    ),
    (
        "== does not compare text",
        "int main(int c, char **v) { (void)c; return v[0] == \"x\"; }",
    ),
    (
        "A signed and an unsigned number are compared",
        "#include <stddef.h>\nint main(void) { size_t n = 3; int k = 0; for (int i = 0; i < n; i++) k++; return k; }",
    ),
    (
        "gcc:This comparison always has the same answer",
        "int main(int c, char **v) { (void)v; unsigned u = (unsigned)c; return u >= 0; }",
    ),
    (
        "This divides by zero",
        "int main(void) { int a = 1; return a / 0; }",
    ),
    (
        "The result does not fit",
        "int main(void) { int a = 2147483647 + 1; return a; }",
    ),
    (
        "clang:Index 4 is past the end of the array",
        "int main(void) { int a[4] = {0}; a[4] = 1; return a[0]; }",
    ),
    (
        "There are more values than places",
        "int main(void) { int a[2] = {1, 2, 3}; return a[0]; }",
    ),
    (
        "This returns the address of a local variable",
        "int *f(void) { int a = 1; return &a; }\nint main(void) { return *f(); }",
    ),
    (
        "gcc:Memory is used after free",
        "#include <stdlib.h>\nint main(void) { int *p = malloc(4); if (!p) return 1; *p = 1; free(p); return *p; }",
    ),
    (
        "sizeof gives the size of a pointer here",
        "int f(int a[4]) { return (int)sizeof(a); }\nint main(void) { return f(0); }",
    ),
    (
        "Single quotes hold one character",
        "int main(void) { int a = 'ab'; return a; }",
    ),
    (
        "This break is not inside a loop or a switch",
        "int main(void) { break; return 0; }",
    ),
    (
        "This continue is not inside a loop",
        "int main(void) { continue; return 0; }",
    ),
    (
        "Two cases have the same value",
        "int main(int c, char **v) { (void)v; switch (c) { case 1: return 1; case 1: return 2; } return 0; }",
    ),
    (
        "This case runs on into the next one",
        "int main(int c, char **v) { (void)v; switch (c) { case 1: c = 4; case 2: c = 3; } return c; }",
    ),
    (
        "A semicolon ends this before its body",
        "int main(int c, char **v) { (void)v; if (c > 1);\n { c = 2; } return c; }",
    ),
    (
        "This line looks like it is inside, but it is not",
        "int main(int c, char **v) {\n    (void)v;\n    if (c > 1)\n        c = 2;\n        c = 3;\n    return c;\n}",
    ),
    (
        "This function calls itself forever",
        "int f(int a) { return f(a + 1); }\nint main(void) { return f(1); }",
    ),
    (
        "An #if has no #endif",
        "#ifndef A_H\nint main(void) { return 0; }",
    ),
    (
        "The word after # is not one the compiler knows",
        "#inclde <stdio.h>\nint main(void) { return 0; }",
    ),
    (
        "#include needs a file name in quotes or < >",
        "#include stdio.h\nint main(void) { return 0; }",
    ),
    ("This file has no code", "// nothing yet\n"),
    (
        "-lm:The math library is not linked",
        "#include <math.h>\nint main(int c, char **v) { (void)v; return (int)pow(c, 2.5); }",
    ),
    (
        "list_push is used but never defined",
        "int list_push(int);\nint main(void) { return list_push(1); }",
    ),
    ("No main function was linked", "int f(void) { return 1; }"),
];

const FLAGS: &str =
    "-std=c17 -Wall -Wextra -Wpedantic -Wimplicit-fallthrough -Wuninitialized -O1 -g";

fn build(folder: &Folder, command: &str) -> BuildResult {
    let request = BuildRequest {
        command: command.into(),
        cwd: folder.0.clone(),
        env: vec![],
    };
    let mut lines = String::new();
    let result = run(&request, &GO_ON, |l| {
        lines.push_str(l);
        lines.push('\n');
    });
    assert_eq!(lines, result.output);
    result
}

fn titles(found: &[quarter_cdev::build::Diagnostic]) -> Vec<String> {
    found
        .iter()
        .filter_map(|d| d.plain.as_ref())
        .map(|p| p.title.clone())
        .collect()
}

/// Set CDEV_RECORD to a folder to write the recorded files again from the compilers on this machine.
#[test]
fn each_common_mistake_is_explained_by_both_compilers() {
    if !needs(&["clang", "gcc"]) {
        return;
    }
    let (mut record, mut bad) = (String::new(), Vec::new());
    for compiler in ["clang", "gcc"] {
        // Apple's gcc is clang under another name, and says what clang says.
        let version = std::process::Command::new(compiler).arg("--version").output().unwrap().stdout;
        let speaks = if String::from_utf8_lossy(&version).contains("clang") { "clang" } else { "gcc" };
        for (title, code) in WRONG {
            let want = match title.split_once(':') {
                Some((who, rest)) if who == "gcc" || who == "clang" => {
                    if who != speaks {
                        continue;
                    }
                    rest
                }
                Some(("-lm", _)) if cfg!(target_os = "macos") => {
                    let folder = Folder::new();
                    folder.write("main.c", code);
                    let result = build(&folder, &format!("{compiler} {FLAGS} main.c -o prog"));
                    assert!(result.ok && result.diagnostics.is_empty(), "{result:?}");
                    continue;
                }
                Some(("-lm", rest)) => rest,
                _ => title,
            };
            let folder = Folder::new();
            folder.write("main.c", code);
            let result = build(&folder, &format!("{compiler} {FLAGS} main.c -o prog"));
            if !titles(&result.diagnostics).iter().any(|t| t.contains(want)) {
                bad.push(format!(
                    "{compiler}: wanted {want:?}, got {:?} from\n{}",
                    titles(&result.diagnostics),
                    result.output
                ));
            }
            for d in result.diagnostics.iter().filter(|d| d.line > 0) {
                assert_eq!(d.path, folder.0.join("main.c"), "{}", result.output);
            }
            let output = result
                .output
                .replace(&*folder.0.to_string_lossy(), "/home/student/asgn1");
            record.push_str(&format!("### {compiler} ### {want}\n{output}"));
        }
    }
    if let Some(to) = std::env::var_os("CDEV_RECORD") {
        std::fs::write(std::path::Path::new(&to).join("compilers.txt"), &record).unwrap();
    }
    assert!(bad.is_empty(), "{} wrong\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn the_recorded_compiler_output_reads_the_same_everywhere() {
    let mut count = 0;
    for part in include_str!("data/compilers.txt")
        .split("### ")
        .skip(1)
        .collect::<Vec<_>>()
        .chunks(2)
    {
        let [compiler, rest] = part else {
            panic!("a broken record")
        };
        let (want, output) = rest.split_once('\n').unwrap();
        let found = read(output, "/home/student/asgn1".as_ref());
        assert!(
            titles(&found).iter().any(|t| t.contains(want)),
            "{compiler} {want:?}\n{output}"
        );
        count += 1;
    }
    assert!(count > 150, "{count}");
}

#[test]
fn the_parts_of_one_message() {
    let text = "main.c:4:9: warning: unused variable \u{2018}n\u{2019} [-Werror=unused-variable]\nutil.h:2:3: error: conflicting types for 'f'\nutil.h:1:1: note: previous declaration is here\nutil.h:2:3: error: conflicting types for 'f'\nutil.h:1:1: note: previous declaration is here\n";
    let found = read(text, "/w".as_ref());
    assert_eq!(
        found.len(),
        2,
        "the second copy from the same header is dropped"
    );
    assert_eq!(
        (found[0].line, found[0].col, found[0].severity),
        (4, 9, Severity::Warning)
    );
    assert_eq!(found[0].flag.as_deref(), Some("-Wunused-variable"));
    assert_eq!(found[1].notes.len(), 1);
    assert_eq!(found[1].notes[0].line, 1);
}

/// Apple clang 21 on 15 December 2026. A tab is shown as spaces, so its column 2 is not where the word stands.
#[test]
fn a_lone_else_is_told_with_clangs_words() {
    let found = |text: &str| titles(&read(text, "/w".as_ref()));
    let tab = "e.c:5:2: error: expected expression\n    5 |         else\n      |         ^\n1 error generated.\n";
    assert_eq!(found(tab), ["This else has no if"]);
    // clang 13 and older put no number before the line.
    let old = "e.c:1:17: error: expected expression\nif (n) ; n = 1; else n = 2;\n                ^\n";
    assert_eq!(found(old), ["This else has no if"]);
    let other = "e2.c:1:38: error: expected expression\n    1 | int main(void) { return elsewhere + ; }\n      |                                     ^\n";
    assert_eq!(found(other), ["A value was expected here"]);
    let name = "e2.c:1:3: error: expected expression\n    1 | + elsewhere\n      |   ^\n";
    assert_eq!(found(name), ["A value was expected here"]);
}

#[test]
fn make_changes_folders_and_paths_follow() {
    let text = "make[1]: Entering directory '/w/lib'\na.c:1:1: error: unknown type name 'foo'\nmake[1]: *** [Makefile:3: a.o] Error 1\nmake[1]: Leaving directory '/w/lib'\nmake: *** [Makefile:9: all] Error 2\n";
    let found = read(text, "/w".as_ref());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].path, std::path::Path::new("/w/lib/a.c"));
}

/// The Mac part is recorded from a Mac. The MSVC part follows Microsoft's own examples, not a run.
#[test]
fn the_mac_linker_and_msvc() {
    let found = read(include_str!("data/mac-ld.txt"), "/w".as_ref());
    assert_eq!(
        titles(&found),
        [
            "list_push is used but never defined",
            "total is defined in more than one file",
            "The library nothere was not found"
        ],
        "{found:?}"
    );
    assert_eq!(found[0].notes.len(), 1);
    let msvc = "main.c\nmain.c(5): error C2065: 'x': undeclared identifier\nC:\\w\\main.c(7,12): warning C4013: 'f' undefined; assuming extern returning int\nmain.obj : error LNK2019: unresolved external symbol f referenced in function main\nmain.exe : fatal error LNK1120: 1 unresolved externals\n";
    let found = read(msvc, "/w".as_ref());
    let flags: Vec<_> = found.iter().filter_map(|d| d.flag.as_deref()).collect();
    assert_eq!(flags, ["C2065", "C4013", "LNK2019"]);
    assert!(found.iter().all(|d| d.plain.is_some()), "{found:?}");
    assert_eq!((found[1].line, found[1].col), (7, 12));
}

#[test]
fn the_forms_of_a_linker_message() {
    let text = "/usr/bin/ld: util.o: in function `f':\n/w/util.c:3: multiple definition of `f'; main.o:/w/main.c:9: first defined here\n/usr/bin/ld: main.o:main.c:(.text+0x5): undefined reference to `g'\n/usr/bin/ld: a.o:(.data+0x0): multiple definition of `n'; /usr/bin/ld: DWARF error: mangled\nb.o:(.data+0x0): first defined here\n/usr/bin/ld: cannot find -lnope: No such file or directory\ncollect2: error: ld returned 1 exit status\n";
    let found = read(text, "/w".as_ref());
    let path = |p: &str| std::path::PathBuf::from(p);
    let at: Vec<_> = found
        .iter()
        .map(|d| (d.path.clone(), d.line, d.notes.len()))
        .collect();
    assert_eq!(
        at,
        [
            (path("/w/util.c"), 3, 1),
            (path("/w/main.c"), 0, 0),
            (path(""), 0, 2),
            (path(""), 0, 0)
        ],
        "{found:?}"
    );
    assert_eq!(
        (found[0].notes[0].path.clone(), found[0].notes[0].line),
        (path("/w/main.c"), 9)
    );
    assert!(found.iter().all(|d| d.plain.is_some()), "{found:?}");
}

#[test]
fn a_real_failing_make() {
    if !needs(&["make", "clang"]) {
        return;
    }
    let folder = Folder::new();
    folder.write("Makefile", "CC = clang\nprog: main.o util.o\n\t$(CC) main.o util.o -o prog\nmain.o: main.c\n\t$(CC) -g -Wall -c main.c\nutil.o: util.c\n\t$(CC) -g -c util.c\nbad: nofile.c\n");
    folder.write(
        "main.c",
        "int twice(int);\nint total;\nint main(void) {\n    return twice(2) + other();\n}\n",
    );
    folder.write(
        "util.c",
        "int total = 1;\nint twice(int a) { return 2 * a; }\n",
    );
    let result = build(&folder, "make");
    assert!(!result.ok && result.code == 2);
    assert_eq!(
        titles(&result.diagnostics),
        ["other is called before the compiler has seen it"],
        "{}",
        result.output
    );
    assert_eq!(result.diagnostics[0].line, 4);

    folder.write("main.c", "int twice(int);\nint other(void);\nint total = 3;\nint main(void) {\n    return twice(2) + other();\n}\n");
    let result = build(&folder, "make");
    let mut found = titles(&result.diagnostics);
    found.sort();
    let both = ["other is used but never defined", "total is defined in more than one file"];
    if cfg!(target_os = "macos") {
        // Apple's linker stops at the first kind of mistake, and says the other one when that is gone. It names the
        // object file and the function, and no line.
        assert_eq!(found, both[..1], "{}", result.output);
        assert_eq!(result.diagnostics[0].notes[0].message, "used in main, in main.o");
        folder.write("other.c", "int other(void) { return 1; }\n");
        let result = build(&folder, "clang main.o util.o other.c -o prog");
        assert_eq!(titles(&result.diagnostics), both[1..], "{}", result.output);
    } else {
        assert_eq!(found, both, "{}", result.output);
    }
    let missing = result
        .diagnostics
        .iter()
        .find(|d| d.message.contains("other"))
        .unwrap();
    if !cfg!(target_os = "macos") {
        assert_eq!((missing.path.clone(), missing.line), (folder.0.join("main.c"), 5), "{}", result.output);
    }

    assert_eq!(
        titles(&build(&folder, "make bad").diagnostics),
        ["bad needs nofile.c, and make cannot find or build it"]
    );
    assert_eq!(
        titles(&build(&folder, "make nothing").diagnostics),
        ["The Makefile has no target nothing"]
    );
    assert_eq!(
        titles(&build(&folder, "clagn main.c").diagnostics),
        ["clagn is not installed, or not on the path"]
    );
    folder.write("Makefile", "prog: main.c\n    clang main.c\n");
    let result = build(&folder, "make");
    assert_eq!(
        titles(&result.diagnostics),
        ["A recipe line must start with a tab"],
        "{}",
        result.output
    );
    assert_eq!(
        (
            result.diagnostics[0].path.clone(),
            result.diagnostics[0].line
        ),
        (folder.0.join("Makefile"), 2)
    );
    folder.write("Makefile", "run:\n\t@exit 3\n");
    let result = build(&folder, "make");
    assert_eq!(
        result.diagnostics[0].message,
        "The recipe for run failed: Error 3"
    );
}

#[test]
fn clean_code_gives_nothing_and_a_missing_folder_says_so() {
    let gone = run(
        &BuildRequest {
            command: "make".into(),
            cwd: "/no/such/folder".into(),
            env: vec![],
        },
        &GO_ON,
        |_| {},
    );
    assert!(!gone.ok && gone.output.contains("is not there"), "{gone:?}");
    if needs(&["clang"]) {
        let folder = Folder::new();
        folder.write(
            "main.c",
            "#include <stdio.h>\n\nint main(void) {\n    puts(\"hi\");\n    return 0;\n}\n",
        );
        let result = build(
            &folder,
            "clang -Wall -Wpedantic -Werror -Wextra main.c -o main && ./main",
        );
        assert!(
            result.ok && result.diagnostics.is_empty() && result.output == "hi\n",
            "{result:?}"
        );
    }
}

/// A program that never ends, with a child of its own. Both must be gone after cancel.
#[cfg(unix)]
#[test]
fn cancel_ends_everything_it_started() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    let mark = format!("{}.5", 70000 + std::process::id() % 10000);
    let cancel = AtomicBool::new(false);
    let start = Instant::now();
    let request = BuildRequest {
        command: format!("sleep {mark} & echo up; sleep {mark}"),
        cwd: "/".into(),
        env: vec![],
    };
    let result = run(&request, &cancel, |_| cancel.store(true, Ordering::Relaxed));
    assert!(result.cancelled && !result.ok && start.elapsed() < Duration::from_secs(5));
    let left = std::process::Command::new("pgrep")
        .args(["-f", &format!("^sleep {mark}")])
        .output();
    if let Ok(left) = left {
        assert!(
            left.stdout.is_empty(),
            "left running: {}",
            String::from_utf8_lossy(&left.stdout)
        );
    }
}

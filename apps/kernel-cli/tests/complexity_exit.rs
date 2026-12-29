//! `kernel-cli complexity` as a program, on made-up C and C++ files. Hand sums (counted a second way, by a python3 script that strips
//! comments and strings with one regular expression and counts the words; it is not a copy of the Rust):
//! - `clamp`: 1 + `if` + `if` = 3; its name is on line 5 and its brace on line 12: 8 lines; 3 parameters.
//! - `classify`: 1 + for + if + && + if + || + case + case + while + ? = 10; lines 15 to 32 = 18; 2 parameters. `default` and `switch` add nothing.
//! - `traps`: a string with `if (a && b) ? while {`, a character `'?'`, a block comment and a line comment full of keywords, and a
//!   string `"}"`: complexity 1. `noargs()` has 0 parameters, `variadic(const char *f, ...)` has 2.
//! - The `#else` function: both branches hold one and two `if`: 1 + 3 = 4 if they were counted together, which is why it is Not checked.
//! - The C++ file: `speed` is 1 + `&&` + `?` = 3 with 2 parameters (the comma of `map<int, int>` is not a second parameter);
//!   `fast` holds `auto&& r`, which counts as an `&&` (documented: a count too high, never too low): 2.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const A_C: &str = "/* made-up example: not a real product */
#include <stdio.h>
#define LIMIT 10

static int clamp(int v, int lo, int hi) {
    if (v < lo) {
        return lo;
    } else if (v > hi) {
        return hi;
    }
    return v;
}

int classify(int a, int b)
{
    int r = 0;
    for (int i = 0; i < a; i++) {
        if (i % 2 == 0 && b > 0) {
            r++;
        } else if (i == 5 || b < -3) {
            r--;
        }
    }
    switch (b) {
        case 1: r += 1; break;
        case 2: r += 2; break;
        default: break;
    }
    while (r > LIMIT) r -= 10;
    return r > 0 ? r : -r;
}

void traps(void) {
    const char *s = \"if (a && b) ? while { \";
    char c = '?';
    /* if (x) { while (y) { */
    // for (;;) {
    puts(\"}\");
    puts(s);
    (void)c;
}

int noargs() { return 0; }
int variadic(const char *f, ...) { return f != 0; }
";

const ELSE_C: &str = "int g(int a)
{
#ifdef FAST
    if (a > 1) { a = 1; }
#else
    if (a > 2) { a = 2; }
    if (a > 3) { a = 3; }
#endif
    return a;
}
";

const MACRO_C: &str = "#define CHECK(x) if (!(x)) return -1
#define SAFE(x) (x)
int h(int a) { CHECK(a); return SAFE(a); }
int k(int a) { ASSERT_OK(a); return a; }
int m(int a) { SAFE(a); return a ? 1 : 0; }
";

const EXT_H: &str = "#ifdef __cplusplus
extern \"C\" {
#endif
int ext(int a);
static inline int tw(int a) { return a ? 1 : 0; }
#ifdef __cplusplus
}
#endif
";

const CPP: &str = "#include <string>
namespace app {
class Motor {
public:
    Motor(int a, int b) : a_(a), b_(b) {}
    int speed(int x, std::map<int, int> m) const { return x > 0 && !m.empty() ? x : 0; }
    int fast() { auto&& r = rr(); return r; }
private:
    int a_, b_;
};
int Motor::slow(int q) { const char* t = R\"x(if ( ) { while && ? )x\"; return q; }
}
const int big = 1'000'000;
int digits() { return 1'000 + 2'000; }
";

fn tree(files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kernel-cli-cx-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    for (rel, text) in files {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

fn cx(dir: &Path, rel: &[&str], args: &[&str]) -> (Option<i32>, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kernel-cli"));
    c.arg("complexity");
    for r in rel {
        c.arg(dir.join(r));
    }
    let out = c.args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_hand_sums_hold_and_each_limit_passes_exactly_at_its_edge() {
    let dir = tree(&[("a.c", A_C)]);
    let (code, out, err) = cx(&dir, &["a.c"], &["--max-complexity", "10", "--max-lines", "18", "--max-params", "3"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("Function clamp (") && out.contains("complexity 3 (limit 10, 7 to spare), lines 8 (limit 18, 10 to spare), params 3 (exactly at the limit 3)"), "{out}");
    assert!(out.contains("Function classify (") && out.contains("complexity 10 (exactly at the limit 10), lines 18 (exactly at the limit 18), params 2 (limit 3, 1 to spare)"), "{out}");
    assert!(out.contains("Function traps (") && out.contains("complexity 1 (limit 10, 9 to spare), lines 9"), "{out}");
    assert!(out.contains("Function noargs (") && out.contains("lines 1 (limit 18, 17 to spare), params 0"), "{out}");
    assert!(out.contains("Function variadic (") && out.contains("params 2"), "{out}");
    assert!(out.contains("All 5 checks PASS.") && out.contains("functions: 5") && out.contains("Method: complexity = 1 + if, for, while"), "{out}");
    // One step past each edge.
    let (code, out, _) = cx(&dir, &["a.c"], &["--max-complexity", "9"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Function classify (") && out.contains("complexity 10 (limit 9, 1 over)"), "{out}");
    assert!(out.contains("1 FAILED"), "{out}");
    let (code, out, _) = cx(&dir, &["a.c"], &["--max-lines", "17"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("lines 18 (limit 17, 1 over)"), "{out}");
    let (code, out, _) = cx(&dir, &["a.c"], &["--max-params", "2"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Function clamp (") && out.contains("params 3 (limit 2, 1 over)"), "{out}");
    // The failing ones are listed first.
    assert!(out.find("FAIL        Function clamp").unwrap() < out.find("PASS        Function classify").unwrap(), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keywords_in_strings_comments_and_characters_count_for_nothing() {
    let nasty = "int a(int x) {
    const char *p = \"say \\\"if (x) {\\\" && while\";
    char q = '\"';
    char r = '\\'';
    /* a comment with a quote \" and a brace { and ? */
    // a line comment with a brace { and if (x) and \\
       a second line of the same comment: while (y) {
    return p[0] + q + r + x; /* } */
}
int b(void) { return 0; }
";
    let dir = tree(&[("n.c", nasty)]);
    let (code, out, _) = cx(&dir, &["n.c"], &["--max-complexity", "1"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Function a (") && out.contains("complexity 1 (exactly at the limit 1)") && out.contains("Function b ("), "{out}");
    // The same file with Windows line ends gives the same counts.
    let crlf = nasty.replace('\n', "\r\n");
    let dir2 = tree(&[("n.c", crlf.as_str())]);
    let (code, out2, _) = cx(&dir2, &["n.c"], &["--max-lines", "9"]);
    assert_eq!(code, Some(0), "{out2}");
    assert!(out2.contains("lines 9 (exactly at the limit 9)"), "{out2}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[test]
fn a_file_whose_braces_do_not_balance_is_not_checked_and_the_others_are_still_read() {
    let dir = tree(&[("a.c", A_C), ("b.c", "void f(void) {\n    if (x) {\n        y();\n    }\n"), ("c.c", "void f(void) { y(); }\n}\n")]);
    let (code, out, _) = cx(&dir, &["."], &["--max-complexity", "10"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked") && out.contains("b.c") && out.contains("is never closed: the braces do not balance"), "{out}");
    assert!(out.contains("c.c") && out.contains("closes nothing"), "{out}");
    assert!(out.contains("PASS        Function classify ("), "{out}");
    // A failing function in another file still fails: FAIL beats Not checked.
    let (code, out, _) = cx(&dir, &["."], &["--max-complexity", "9"]);
    assert_eq!(code, Some(3), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_function_with_an_else_branch_is_not_checked_for_complexity() {
    let dir = tree(&[("g.c", ELSE_C)]);
    let (code, out, _) = cx(&dir, &["g.c"], &["--max-complexity", "20"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked") && out.contains("#else or #elif at line 5") && out.contains("complexity not counted"), "{out}");
    // Its size is still measured: lines 1 to 10 = 10. A limit that is crossed fails.
    let (code, out, _) = cx(&dir, &["g.c"], &["--max-complexity", "20", "--max-lines", "10"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("lines 10 (exactly at the limit 10)"), "{out}");
    let (code, out, _) = cx(&dir, &["g.c"], &["--max-complexity", "20", "--max-lines", "9"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("lines 10 (limit 9, 1 over)"), "{out}");
    // A group with no else counts as if it were on, and passes.
    let plain = "int p(int a)\n{\n#ifdef DEBUG\n    if (a > 1) { a = 1; }\n#endif\n    return a;\n}\n";
    let dir2 = tree(&[("p.c", plain)]);
    let (code, out, _) = cx(&dir2, &["p.c"], &["--max-complexity", "2"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("complexity 2 (exactly at the limit 2)"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[test]
fn a_brace_that_comes_and_goes_with_an_if_inside_a_function_is_not_read() {
    let src = "void f(int x) {\n#ifdef A\n    if (x) {\n#endif\n    y();\n#ifdef A\n    }\n#endif\n}\n";
    let dir = tree(&[("i.c", src)]);
    let (code, out, _) = cx(&dir, &["i.c"], &["--max-complexity", "10"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("adds or removes a brace inside the function f"), "{out}");
    // Two alternatives that open a different function head are refused too.
    let alt = "void f(void) {\n#ifdef A\n    if (x) {\n#else\n    if (y) { z(); }\n#endif\n    }\n}\n";
    let dir2 = tree(&[("j.c", alt)]);
    let (code, out, _) = cx(&dir2, &["j.c"], &["--max-complexity", "10"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("does not end where it began"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[test]
fn macros_that_may_hide_decisions_are_not_a_pass() {
    let dir = tree(&[("d.c", MACRO_C)]);
    let (code, out, _) = cx(&dir, &["d.c"], &["--max-complexity", "5"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked") && out.contains("Function h (") && out.contains("CHECK (defined here with a decision or an unbalanced brace)"), "{out}");
    assert!(out.contains("Function k (") && out.contains("ASSERT_OK (defined in none of the files given)"), "{out}");
    // SAFE hides nothing, and m has one ?: 2.
    assert!(out.contains("PASS        Function m (") && out.contains("complexity 2 (limit 5, 3 to spare)"), "{out}");
    // Said to hide nothing: the unknown one passes; the one defined here with an if still does not.
    let (code, out, _) = cx(&dir, &["d.c"], &["--max-complexity", "5", "--no-decisions", "ASSERT_OK"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("PASS        Function k (") && out.contains("Not checked") && out.contains("Function h ("), "{out}");
    assert!(out.contains("macros said to hide no decision: ASSERT_OK"), "{out}");
    let (code, out, _) = cx(&dir, &["d.c"], &["--max-complexity", "5", "--no-decisions", "ASSERT_OK,CHECK"]);
    assert_eq!(code, Some(0), "{out}");
    // The counted part alone can already fail: hidden decisions only add.
    let (code, out, _) = cx(&dir, &["d.c"], &["--max-complexity", "1"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Function m (") && out.contains("complexity 2 (limit 1, 1 over)"), "{out}");
    assert!(out.contains("Not checked") && out.contains("Function h ("), "{out}");
    // An unknown macro and a count that is already over the limit: FAIL, since hidden decisions only add.
    let over = "int z(int a) { UNKNOWN_M(a); return a ? (a > 1 ? 1 : 2) : 3; }\n";
    let dir3 = tree(&[("z.c", over)]);
    let (code, out, _) = cx(&dir3, &["z.c"], &["--max-complexity", "2"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Function z (") && out.contains("complexity at least 3 (limit 2, 1 over, hidden decisions only add)"), "{out}");
    let _ = std::fs::remove_dir_all(&dir3);
    // Only a size limit: the macros do not matter.
    let (code, out, _) = cx(&dir, &["d.c"], &["--max-lines", "1"]);
    assert_eq!(code, Some(0), "{out}");
    // A macro defined in a header that is given is known.
    let hdr = "#define MIN(a, b) ((a) < (b) ? (a) : (b))\n";
    let user = "int q(int a, int b) { return MIN(a, b); }\n";
    let dir2 = tree(&[("m.h", hdr), ("q.c", user)]);
    let (code, out, _) = cx(&dir2, &["m.h", "q.c"], &["--max-complexity", "1"]);
    assert_eq!(code, Some(5), "MIN holds a ?: {out}");
    assert!(out.contains("MIN (defined here"), "{out}");
    let (code, out, _) = cx(&dir2, &["q.c"], &["--max-complexity", "1"]);
    assert_eq!(code, Some(5), "MIN is unknown: {out}");
    assert!(out.contains("MIN (defined in none of the files given)"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[test]
fn a_c_header_with_extern_c_and_a_cpp_file_are_read() {
    let dir = tree(&[("e.h", EXT_H), ("f.cpp", CPP)]);
    let (code, out, _) = cx(&dir, &["e.h"], &["--max-complexity", "2", "--max-params", "1"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Function tw (") && out.contains("complexity 2 (exactly at the limit 2), lines 1, params 1 (exactly at the limit 1)"), "{out}");
    let (code, out, _) = cx(&dir, &["f.cpp"], &["--max-complexity", "3", "--max-params", "2"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Function Motor ("), "{out}");
    assert!(out.contains("Function speed (") && out.contains("complexity 3 (exactly at the limit 3)") && out.contains("params 2 (exactly at the limit 2)"), "{out}");
    assert!(out.contains("Function fast (") && out.contains("complexity 2 (limit 3, 1 to spare)"), "{out}");
    assert!(out.contains("Function Motor::slow (") && out.contains("complexity 1 (limit 3, 2 to spare), lines 1, params 1 (limit 2, 1 to spare)"), "{out}");
    assert!(out.contains("Function digits (") && out.contains("complexity 1"), "{out}");
    assert!(out.contains("functions: 5"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_cannot_be_read_is_not_checked_with_its_line() {
    let cases: [(&str, &str, &str); 5] = [
        ("struct S { S() : a{1} {} int a; };\n", "s.cpp", "constructor initialiser list with braces in line 1"),
        ("char *s = \"abc;\nint f(void) { return 0; }\n", "t.c", "the string in line 1 is not closed"),
        ("int f(void) { return 0; }\n/* never closed\n", "u.c", "the comment that starts in line 2 is never closed"),
        ("int f(int a) <% return a; %>\n", "v.c", "digraph <%"),
        ("void (*get(int))(void) { return 0; }\n", "w.c", "is not read as a function"),
    ];
    for (src, name, why) in cases {
        let dir = tree(&[(name, src)]);
        let (code, out, _) = cx(&dir, &[name], &["--max-complexity", "10"]);
        assert_eq!(code, Some(5), "{name}: {out}");
        assert!(out.contains("Not checked") && out.to_lowercase().contains(&why.to_lowercase()), "{name}: {out}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    // A header with declarations only has no function: nothing was checked.
    let dir = tree(&[("decl.h", "int f(int a);\nextern int x;\n")]);
    let (code, out, _) = cx(&dir, &["decl.h"], &["--max-lines", "5"]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.to_lowercase().contains("no function was found in the files read"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_folder_is_walked_and_json_lists_each_function() {
    let dir = tree(&[("src/a.c", A_C), ("src/notes.txt", "int bad( {"), (".git/x.c", "int broken( {"), ("src/deep/e.h", EXT_H)]);
    let (code, out, _) = cx(&dir, &["."], &["--max-complexity", "10", "--json"]);
    assert_eq!(code, Some(0), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let f = v["functions"].as_array().unwrap();
    assert_eq!(f.len(), 6, "{out}");
    let classify = f.iter().find(|x| x["function"] == "classify").unwrap();
    assert_eq!((classify["complexity"].as_u64(), classify["lines"].as_u64(), classify["params"].as_u64()), (Some(10), Some(18), Some(2)));
    assert_eq!(v["exit"], 0);
    assert!(v["rows"].as_array().unwrap().iter().all(|r| r["answer"] == "PASS"), "{out}");
    // A file that is named is read whatever it is called.
    let (code, out, _) = cx(&dir, &["src/notes.txt"], &["--max-lines", "5"]);
    assert_eq!(code, Some(5), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bad_input_is_refused_with_a_reason() {
    let dir = tree(&[("a.c", A_C), ("empty/readme.txt", "x")]);
    let a = dir.join("a.c").display().to_string();
    let e = dir.join("empty").display().to_string();
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec![], "a file or a folder is needed"),
        (vec![a.as_str()], "at least one limit is needed"),
        (vec![a.as_str(), "--max-lines", "0"], "0 is not a limit"),
        (vec![a.as_str(), "--max-lines", "abc"], "is not a whole number"),
        (vec![a.as_str(), "--max-lines", "1.5"], "is not a whole number"),
        (vec![a.as_str(), "--max-complexity", "-3"], "is not a whole number"),
        (vec![a.as_str(), "--max-params", "NaN"], "is not a whole number"),
        (vec![a.as_str(), "--max-lines", "5", "--max-lines", "6"], "--max-lines is given twice"),
        (vec![a.as_str(), "--max-lines"], "--max-lines needs a value"),
        (vec![a.as_str(), "--max-lines", "5", "--wat"], "not an option of this command"),
        (vec!["/no/such/file.c", "--max-lines", "5"], "cannot be read"),
        (vec![a.as_str(), "--max-lines", "5", "--no-decisions", "lower"], "write a macro name in capitals"),
        (vec![e.as_str(), "--max-lines", "5"], "no C or C++ file was found"),
        (vec![a.as_str(), "--max-lines", "1,5"], "is not a whole number"),
    ];
    for (args, why) in cases {
        let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("complexity").args(&args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {err}");
        assert!(err.contains(why), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// 1 + if + and + or = 4 in C++. In C they are names like any other: 1 + if = 2.
#[test]
fn the_words_and_and_or_of_cpp_are_decisions() {
    let dir = tree(&[("a.cpp", "int f(int a, int b, int c) {\n    if (a and b or c) {\n        return 1;\n    }\n    return 0;\n}\n"), ("b.c", "int g(int and, int or) {\n    if (and) {\n        return or;\n    }\n    return 0;\n}\n")]);
    let (code, out, _) = cx(&dir, &["a.cpp"], &["--max-complexity", "3"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("complexity 4 (limit 3, 1 over)"), "{out}");
    let (code, out, _) = cx(&dir, &["b.c"], &["--max-complexity", "2"]);
    assert_eq!(code, Some(0), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

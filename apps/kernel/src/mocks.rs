//! Mocks for hardware code on the host: `kernel-cli mocks HEADER.h --out DIR`. For each function the header declares it
//! writes `mock_HEADER.h` and `mock_HEADER.c`: build the .c with a host compiler in place of the driver, and the code under
//! test calls the mock. A test reads how often and with what each function was called, and says what it returns.
//!
//! ```c
//! mock_hal_reset();                              /* all counts and values to zero */
//! mock_hal_adc_read.returns = 512;               /* every call returns this */
//! mock_hal_adc_read.returns_in_turn[0] = 100;    /* or: the first call, the second ... */
//! mock_hal_adc_read.returns_n = 1;
//! mock_hal_adc_read.fake = my_adc;               /* or: a function of the test does the work */
//! mock_hal_adc_read.calls;                       /* how often it was called */
//! mock_hal_adc_read.saw_channel[0];              /* the argument `channel` of the first call (16 calls are kept) */
//! ```
//!
//! A pointer argument is kept as the pointer, not what it points at. Not mocked, and told by name: variadic functions,
//! functions that take or return a function pointer written out (give it a typedef), and functions whose body is in the
//! header. A declaration inside an `#if` is mocked whatever the condition: take it out of the mock if the host build does
//! not have it. A file that this command did not make is never written over.
//!
//! Exit 0 every function is mocked, 5 one is not (the rest are written), 2 bad input.

use std::path::Path;

use quarter_report::Answer;

use crate::field::{self, Line, Out, verdict};

pub const USAGE: &str = "kernel-cli mocks HEADER.h --out DIR [--only NAME,NAME] [--json]\n\n  HEADER  a C header with the functions of a driver\n  --out   the folder that gets mock_HEADER.h and mock_HEADER.c\n  --only  mock only these functions\n\nExit 0 all mocked, 5 one not mocked, 2 bad input.";

const MARK: &str = "Made by kernel-cli mocks";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

#[derive(Debug, PartialEq)]
struct Proto {
    name: String,
    ret: String,
    /// Type and name of each argument.
    args: Vec<(String, String)>,
}

/// The text without comments, with every line end kept, and string contents emptied.
fn no_comments(src: &str) -> Result<String, String> {
    let b: Vec<char> = src.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == '/' && b.get(i + 1) == Some(&'*') {
            let end = (i + 2..b.len().saturating_sub(1)).find(|&j| b[j] == '*' && b[j + 1] == '/').ok_or("a comment is never closed")?;
            // A comment is one space, also when it spans lines: what follows it stays on the line it began on, as the
            // preprocessor reads it (a comment opened on a #define line is part of that line).
            out.push(' ');
            i = end + 2;
        } else if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '"' || c == '\'' {
            let mut j = i + 1;
            while j < b.len() && b[j] != c && b[j] != '\n' {
                j += if b[j] == '\\' { 2 } else { 1 };
            }
            out.push(c);
            out.push(c);
            i = j + 1;
        } else {
            out.push(c);
            i += 1;
        }
    }
    Ok(out)
}

/// The header without comments, string contents and preprocessor lines.
fn clean(src: &str) -> Result<String, String> {
    let (mut out, mut directive) = (String::new(), false);
    for line in no_comments(src)?.lines() {
        if directive || line.trim_start().starts_with('#') {
            directive = line.trim_end().ends_with('\\');
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    Ok(out)
}

fn ident(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Words and single signs.
fn words(s: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            cur.push(c);
            continue;
        }
        if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        if !c.is_whitespace() {
            out.push(c.to_string());
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Takes out `__attribute__((...))`, `__declspec(...)` and the words that only say how a function is linked.
fn plain(w: Vec<String>) -> Vec<String> {
    let mut out = vec![];
    let mut i = 0;
    while i < w.len() {
        if matches!(w[i].as_str(), "__attribute__" | "__declspec") {
            let mut depth = 0;
            i += 1;
            while i < w.len() {
                depth += i32::from(w[i] == "(") - i32::from(w[i] == ")");
                i += 1;
                if depth == 0 {
                    break;
                }
            }
            continue;
        }
        if !matches!(w[i].as_str(), "extern" | "__weak" | "_Noreturn" | "__noreturn" | "static" | "inline" | "__inline" | "__STATIC_INLINE" | "__STATIC_FORCEINLINE") {
            out.push(w[i].clone());
        }
        i += 1;
    }
    out
}

fn join(w: &[String]) -> String {
    let mut s = String::new();
    for x in w {
        if !s.is_empty() && !s.ends_with('*') {
            s.push(' ');
        }
        s += x;
    }
    s
}

const TYPE_WORDS: [&str; 12] = ["void", "char", "short", "int", "long", "float", "double", "signed", "unsigned", "const", "volatile", "_Bool"];

fn argument(w: &[String], n: usize) -> Result<(String, String), String> {
    if w.iter().any(|x| x == "(") {
        return Err("a function pointer is written out in its arguments".into());
    }
    if w.iter().any(|x| x == ".") {
        return Err("it takes any number of arguments".into());
    }
    let mut w = w.to_vec();
    let mut pointer = 0;
    if let Some(i) = w.iter().position(|x| x == "[") {
        pointer = w.iter().filter(|x| *x == "[").count();
        w.truncate(i);
    }
    if pointer > 1 {
        return Err("an argument is an array of arrays".into());
    }
    // The last word is the name when a type stands before it.
    let named = w.len() > 1 && w.last().is_some_and(|x| ident(x) && !TYPE_WORDS.contains(&x.as_str())) && !matches!(w[w.len() - 2].as_str(), "struct" | "union" | "enum") && w[..w.len() - 1].iter().any(|x| !matches!(x.as_str(), "const" | "volatile"));
    let name = if named { w.pop().unwrap_or_default() } else { format!("arg{n}") };
    w.extend(std::iter::repeat_n("*".to_string(), pointer));
    Ok((join(&w), name))
}

/// The declarations of functions, and those that are not mocked with why.
fn protos(src: &str) -> Result<(Vec<Proto>, Vec<(String, String)>), String> {
    let text = clean(src)?;
    let (mut found, mut not) = (vec![], vec![]);
    let mut cur = String::new();
    let mut chars = text.chars();
    // `extern "C" {` holds declarations; every other brace holds a type or a body.
    let mut inside = 0usize;
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                let w = words(&cur);
                if w.iter().map(String::as_str).collect::<Vec<_>>().ends_with(&["extern", "\"", "\""]) {
                    inside += 1;
                    cur.clear();
                    continue;
                }
                let body_of = w.last().filter(|x| *x == ")").and_then(|_| w.iter().position(|x| x == "(")).filter(|&i| i > 0).map(|i| w[i - 1].clone());
                let mut depth = 1;
                for c in chars.by_ref() {
                    depth += i32::from(c == '{') - i32::from(c == '}');
                    if depth == 0 {
                        break;
                    }
                }
                if depth != 0 {
                    return Err("a { is never closed".into());
                }
                match body_of {
                    Some(name) => {
                        not.push((name, "its body is in the header".to_string()));
                        cur.clear();
                    }
                    // The body of a struct or enum: the statement goes on to its `;`.
                    None => cur.push_str(" {} "),
                }
            }
            '}' => {
                inside = inside.checked_sub(1).ok_or("a } closes nothing")?;
                cur.clear();
            }
            ';' => {
                let w = plain(words(&cur));
                cur.clear();
                let Some(open) = w.iter().position(|x| x == "(") else { continue };
                if w.first().is_some_and(|x| x == "typedef") || w[..open].iter().any(|x| x == "=" || x == "{") {
                    continue;
                }
                if open == 0 || w.get(open + 1).is_some_and(|x| x == "*") {
                    // `int (*handler)(void);` is a variable; a function that returns a function pointer looks the same.
                    let name = w.iter().skip(open + 2).find(|x| ident(x)).cloned().unwrap_or_default();
                    if w.iter().skip(open + 2).skip_while(|x| **x != name).nth(1).is_some_and(|x| x == "(") {
                        not.push((name, "it returns a function pointer written out".into()));
                    }
                    continue;
                }
                let name = w[open - 1].clone();
                if !ident(&name) || open < 2 || w.last().is_none_or(|x| x != ")") {
                    // A macro call such as DECLARE_THING(x); has no return type.
                    not.push((name, "it is not a plain declaration (a macro?)".into()));
                    continue;
                }
                let inner = &w[open + 1..w.len() - 1];
                let mut parts: Vec<Vec<String>> = vec![vec![]];
                let mut depth = 0;
                for x in inner {
                    depth += i32::from(x == "(") - i32::from(x == ")");
                    if x == "," && depth == 0 {
                        parts.push(vec![]);
                    } else if let Some(p) = parts.last_mut() {
                        p.push(x.clone());
                    }
                }
                if parts.len() == 1 && (parts[0].is_empty() || parts[0] == ["void"]) {
                    parts.clear();
                }
                match parts.iter().enumerate().map(|(i, p)| argument(p, i + 1)).collect::<Result<Vec<_>, _>>() {
                    // Anything but names and stars in a type would give a mock that does not compile.
                    Ok(args) if !w[..open - 1].iter().chain(parts.iter().flatten()).all(|x| ident(x) || matches!(x.as_str(), "*" | "[" | "]") || x.chars().all(|c| c.is_ascii_digit())) => {
                        let _ = args;
                        not.push((name, "its type holds signs that are not read".into()));
                    }
                    Ok(args) => found.push(Proto { name, ret: join(&w[..open - 1]), args }),
                    Err(why) => not.push((name, why)),
                }
            }
            c => cur.push(c),
        }
    }
    let _ = inside;
    found.dedup_by(|a: &mut Proto, b: &mut Proto| a.name == b.name);
    Ok((found, not))
}

/// A type that a variable can be given: `const int` is kept as `int`, `const char *` stays.
fn storable(t: &str) -> String {
    if t.contains('*') {
        t.trim_end_matches(" const").replace("*const", "*")
    } else {
        t.split(' ').filter(|w| *w != "const").collect::<Vec<_>>().join(" ")
    }
}

fn sources(stem: &str, header: &str, protos: &[Proto]) -> (String, String) {
    let guard = format!("MOCK_{}_H", stem.to_uppercase());
    let mut h = format!("/* {MARK} from {header}. Do not edit: run the command again. */\n#ifndef {guard}\n#define {guard}\n\n#include <stddef.h>\n#include <stdint.h>\n#include <stdbool.h>\n#include \"{header}\"\n\n#define KMOCK_KEPT 16\n\n");
    let mut c = format!("/* {MARK} from {header}. Do not edit: run the command again. */\n#include <string.h>\n#include \"mock_{stem}.h\"\n\n");
    let mut reset = String::new();
    for p in protos {
        let params = if p.args.is_empty() { "void".to_string() } else { p.args.iter().map(|(t, n)| format!("{t} {n}")).collect::<Vec<_>>().join(", ") };
        let names = p.args.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(", ");
        let void = p.ret == "void";
        h += "typedef struct {\n    unsigned calls;\n";
        for (t, n) in &p.args {
            h += &format!("    {} saw_{n}[KMOCK_KEPT];\n", storable(t));
        }
        if !void {
            let r = storable(&p.ret);
            h += &format!("    {r} returns;\n    {r} returns_in_turn[KMOCK_KEPT];\n    unsigned returns_n;\n");
        }
        h += &format!("    {} (*fake)({params});\n}} mock_{n}_t;\nextern mock_{n}_t mock_{n};\n\n", p.ret, n = p.name);
        c += &format!("mock_{n}_t mock_{n};\n{} {n}({params})\n{{\n", p.ret, n = p.name);
        if !p.args.is_empty() {
            c += &format!("    if (mock_{}.calls < KMOCK_KEPT) {{\n", p.name);
            for (_, n) in &p.args {
                c += &format!("        mock_{f}.saw_{n}[mock_{f}.calls] = {n};\n", f = p.name);
            }
            c += "    }\n";
        }
        c += &format!("    mock_{}.calls++;\n", p.name);
        if void {
            c += &format!("    if (mock_{n}.fake) {{\n        mock_{n}.fake({names});\n    }}\n}}\n\n", n = p.name);
        } else {
            c += &format!("    if (mock_{n}.fake) {{\n        return mock_{n}.fake({names});\n    }}\n    if (mock_{n}.calls <= mock_{n}.returns_n && mock_{n}.calls <= KMOCK_KEPT) {{\n        return mock_{n}.returns_in_turn[mock_{n}.calls - 1];\n    }}\n    return mock_{n}.returns;\n}}\n\n", n = p.name);
        }
        reset += &format!("    memset(&mock_{n}, 0, sizeof mock_{n});\n", n = p.name);
    }
    h += &format!("void mock_{stem}_reset(void);\n\n#endif\n");
    c += &format!("void mock_{stem}_reset(void)\n{{\n{reset}}}\n");
    (h, c)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["out", "only"], &["json"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let dir = Path::new(o.need("out", USAGE)?);
    let header = field::name_of(path);
    let stem: String = header.rsplit_once('.').map_or(header.as_str(), |x| x.0).chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let (mut found, mut not) = protos(&field::read_text(path)?).map_err(|e| format!("{header}: {e}"))?;
    if let Some(only) = o.one("only")? {
        let only: Vec<&str> = only.split(',').collect();
        if let Some(n) = only.iter().find(|n| !found.iter().any(|p| p.name == **n) && !not.iter().any(|p| p.0 == **n)) {
            return Err(format!("--only {n}: {header} declares no such function"));
        }
        found.retain(|p| only.contains(&p.name.as_str()));
        not.retain(|p| only.contains(&p.0.as_str()));
    }
    if found.is_empty() {
        return Err(format!("{header}: no function declaration that can be mocked"));
    }
    let (h, c) = sources(&stem, &header, &found);
    let files = [(dir.join(format!("mock_{stem}.h")), h), (dir.join(format!("mock_{stem}.c")), c)];
    for (f, _) in &files {
        // `exists` follows a link, and a link to nothing would be written through.
        let there = std::fs::symlink_metadata(f).ok();
        if there.as_ref().is_some_and(std::fs::Metadata::is_symlink) {
            return Err(format!("{} is a link: it is not written through", f.display()));
        }
        if there.is_some() && !std::fs::read_to_string(f).is_ok_and(|t| t.starts_with(&format!("/* {MARK}"))) {
            return Err(format!("{} is there and was not made by this command: it is not written over", f.display()));
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{} cannot be made: {e}", dir.display()))?;
    for (f, text) in &files {
        std::fs::write(f, text).map_err(|e| format!("{} cannot be written: {e}", f.display()))?;
    }
    let mut lines: Vec<Line> = found
        .iter()
        .map(|p| {
            let sig = format!("{} {}({})", p.ret, p.name, p.args.iter().map(|(t, n)| format!("{t} {n}")).collect::<Vec<_>>().join(", "));
            Line::new(verdict(&format!("{} is mocked", p.name), None, sig, None, None, "", Answer::Held), "")
        })
        .collect();
    lines.extend(not.iter().map(|(n, why)| Line::open(&format!("{n} is mocked"), why.clone())));
    let out = Out {
        title: format!("Mocks of {header}"),
        head: vec![],
        facts: vec![("written".into(), files.iter().map(|f| f.0.display().to_string()).collect::<Vec<_>>().join(", "))],
        lines,
        notes: vec![format!("build mock_{stem}.c with the code under test in place of the driver, with the folder of {header} on the include path")],
        differs: false,
    };
    Ok(field::finish(&out, o.flag("json")))
}

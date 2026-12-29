//! Cyclomatic complexity and size of each C or C++ function, held against limits that the person types:
//! `kernel-cli complexity FILE-OR-FOLDER ... [--max-complexity 10] [--max-lines 60] [--max-params 5] [--no-decisions NAME,NAME] [--json]`
//!
//! The counting rule (also printed with the answer):
//! - complexity = 1 + the number of `if`, `for`, `while`, `case` and `catch` and of `&&`, `||` and `?` in the function body. `else`,
//!   `default` and `switch` add nothing; `else if` adds one (its `if`); a `do ... while` adds one.
//! - lines = from the line of the function name to the line of its closing brace, inclusive (blank lines and comments are in it).
//! - params = the parameters between the brackets of the name: `()` and `(void)` are 0, an ellipsis counts as one.
//!
//! What is read: comments, strings, character literals and C++ raw strings are taken out first, so a keyword inside them counts
//! for nothing. A preprocessor line is not code. A folder is read for `.c .h .cc .cpp .cxx .hpp .hh .hxx`; a file that is named is read whatever it is called.
//!
//! What is never a PASS (it is Not checked, with its reason):
//! - a file whose braces do not balance, a `#if` whose branches do not each balance, a comment or string that is not closed,
//!   a C++ constructor initialiser list with braces, a block that is not read as a function (shown with its line);
//! - the complexity of a function that holds a `#else` or `#elif` (both branches would be counted as one function);
//! - the complexity of a function that uses a macro whose definition (in the files given) holds a decision or an unbalanced brace,
//!   or that calls a macro written in capitals (`ASSERT(x)`) that is defined nowhere in the files given. Say with `--no-decisions`
//!   that such a macro hides none. When the counted complexity already passes the limit the function FAILS: hidden decisions only add.
//!
//! Known limits, so a person does not read more into the answer: code in a `#if` with no `#else` is counted as if the condition were true;
//! in C++ the `&&` of `T&& x` cannot be told from the logical and and counts (a count that is too high, never too low); a lambda is part of the
//! function that holds it; macros that are not capitals or come from files not given are not expanded.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::collections::BTreeMap;

use serde_json::json;

use crate::field::{self, Line, Out, answer, verdict};
use crate::walk;

pub const USAGE: &str = "kernel-cli complexity FILE-OR-FOLDER ... [--max-complexity N] [--max-lines N] [--max-params N] [--no-decisions NAME,NAME] [--json]\n\n  FILE-OR-FOLDER  C or C++ files, or folders (read for .c .h .cc .cpp .cxx .hpp .hh .hxx)\n  --max-complexity, --max-lines, --max-params  the limits (at least one); a value exactly at its limit passes\n  --no-decisions  macros written in capitals that you say hide no if, loop, && || or ?\n\nComplexity is 1 + the if, for, while, case, catch, &&, || and ? of the function. Lines run from the line of the name to the closing brace.\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

const EXTS: [&str; 8] = ["c", "h", "cc", "cpp", "cxx", "hpp", "hh", "hxx"];
const MAX_FILE: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum K {
    Ident,
    Num,
    Str,
    Punct,
}

#[derive(Clone, Debug)]
pub(crate) struct Tok {
    pub(crate) text: String,
    pub(crate) line: usize,
    pub(crate) kind: K,
}

pub(crate) struct Dir {
    pub(crate) line: usize,
    /// How many code tokens came before it.
    pub(crate) after: usize,
    pub(crate) toks: Vec<Tok>,
}

pub(crate) struct Lexed {
    pub(crate) toks: Vec<Tok>,
    pub(crate) dirs: Vec<Dir>,
}

fn emit(toks: &mut Vec<Tok>, cur: &mut Option<Dir>, t: Tok) {
    match cur.as_mut() {
        Some(d) => d.toks.push(t),
        None => toks.push(t),
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

pub(crate) fn lex(src: &str) -> Result<Lexed, String> {
    let src = src.replace("\r\n", "\n");
    let c: Vec<char> = src.chars().collect();
    let (mut i, mut line) = (0usize, 1usize);
    let mut toks: Vec<Tok> = vec![];
    let mut dirs: Vec<Dir> = vec![];
    let mut cur: Option<Dir> = None;
    let mut line_start = true;
    let mut last_end = usize::MAX;
    while i < c.len() {
        let ch = c[i];
        if ch == '\n' {
            line += 1;
            i += 1;
            if let Some(d) = cur.take() {
                dirs.push(d);
            }
            line_start = true;
            continue;
        }
        if ch == '\\' && c.get(i + 1) == Some(&'\n') {
            line += 1;
            i += 2;
            continue;
        }
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch == '/' && c.get(i + 1) == Some(&'/') {
            while i < c.len() && c[i] != '\n' {
                if c[i] == '\\' && c.get(i + 1) == Some(&'\n') {
                    line += 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if ch == '/' && c.get(i + 1) == Some(&'*') {
            let start = line;
            i += 2;
            loop {
                if i >= c.len() {
                    return Err(format!("the comment that starts in line {start} is never closed"));
                }
                if c[i] == '*' && c.get(i + 1) == Some(&'/') {
                    i += 2;
                    break;
                }
                if c[i] == '\n' {
                    line += 1;
                }
                i += 1;
            }
            continue;
        }
        let in_dir = cur.is_some();
        if ch == '#' && line_start && !in_dir {
            cur = Some(Dir { line, after: toks.len(), toks: vec![] });
            line_start = false;
            i += 1;
            continue;
        }
        line_start = false;
        let start_line = line;
        if ch == '"' {
            // A C++ raw string: R"delim( ... )delim", also with a u8, u, U or L before the R, and nothing between.
            let prev_is_r = last_end == i
                && match cur.as_ref().map_or(toks.last(), |d| d.toks.last()) {
                    Some(t) => t.kind == K::Ident && matches!(t.text.as_str(), "R" | "u8R" | "uR" | "UR" | "LR"),
                    None => false,
                };
            if prev_is_r {
                let mut j = i + 1;
                let mut delim = String::new();
                while j < c.len() && c[j] != '(' && delim.len() <= 16 && !c[j].is_whitespace() && c[j] != ')' && c[j] != '\\' && c[j] != '"' {
                    delim.push(c[j]);
                    j += 1;
                }
                if c.get(j) != Some(&'(') {
                    return Err(format!("the raw string in line {line} has no ( after its delimiter"));
                }
                let close: Vec<char> = format!("){delim}\"").chars().collect();
                j += 1;
                loop {
                    if j + close.len() > c.len() {
                        return Err(format!("the raw string that starts in line {start_line} is never closed"));
                    }
                    if c[j..j + close.len()] == close[..] {
                        j += close.len();
                        break;
                    }
                    if c[j] == '\n' {
                        line += 1;
                    }
                    j += 1;
                }
                match cur.as_mut() {
                    Some(d) => {
                        d.toks.pop();
                    }
                    None => {
                        toks.pop();
                    }
                }
                emit(&mut toks, &mut cur, Tok { text: "\"\"".into(), line: start_line, kind: K::Str });
                i = j;
                last_end = i;
                continue;
            }
        }
        if ch == '"' || ch == '\'' {
            let q = ch;
            let mut j = i + 1;
            let mut closed = false;
            let mut nl = 0usize;
            while j < c.len() && c[j] != '\n' {
                if c[j] == '\\' && j + 1 < c.len() {
                    if c[j + 1] == '\n' {
                        nl += 1;
                        j += 2;
                        continue;
                    }
                    j += 2;
                    continue;
                }
                if c[j] == q {
                    closed = true;
                    j += 1;
                    break;
                }
                j += 1;
            }
            if !closed {
                if in_dir {
                    // In a directive (`#error don't`) a lone quote is only text.
                    emit(&mut toks, &mut cur, Tok { text: q.to_string(), line, kind: K::Punct });
                    i += 1;
                    last_end = i;
                    continue;
                }
                return Err(format!("the {} in line {line} is not closed", if q == '"' { "string" } else { "character literal" }));
            }
            line += nl;
            emit(&mut toks, &mut cur, Tok { text: "\"\"".into(), line: start_line, kind: K::Str });
            i = j;
            last_end = i;
            continue;
        }
        if ch.is_ascii_digit() || (ch == '.' && c.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let mut j = i + 1;
            while j < c.len() {
                let d = c[j];
                if d.is_alphanumeric() || d == '.' || d == '_' || (d == '\'' && c.get(j + 1).is_some_and(|n| n.is_alphanumeric())) || ((d == '+' || d == '-') && matches!(c[j - 1], 'e' | 'E' | 'p' | 'P')) {
                    j += 1;
                } else {
                    break;
                }
            }
            emit(&mut toks, &mut cur, Tok { text: c[i..j].iter().collect(), line, kind: K::Num });
            i = j;
            last_end = i;
            continue;
        }
        if is_ident_start(ch) {
            let mut j = i + 1;
            while j < c.len() && (c[j].is_alphanumeric() || c[j] == '_' || c[j] == '$') {
                j += 1;
            }
            emit(&mut toks, &mut cur, Tok { text: c[i..j].iter().collect(), line, kind: K::Ident });
            i = j;
            last_end = i;
            continue;
        }
        let two: String = c[i..(i + 2).min(c.len())].iter().collect();
        if matches!(two.as_str(), "<%" | "%>") {
            return Err(format!("the digraph {two} in line {line} is not read, so the braces cannot be counted"));
        }
        if matches!(two.as_str(), "&&" | "||" | "::" | "->") {
            emit(&mut toks, &mut cur, Tok { text: two, line, kind: K::Punct });
            i += 2;
        } else {
            emit(&mut toks, &mut cur, Tok { text: ch.to_string(), line, kind: K::Punct });
            i += 1;
        }
        last_end = i;
    }
    if let Some(d) = cur.take() {
        dirs.push(d);
    }
    Ok(Lexed { toks, dirs })
}

/// Braces: every `}` closes a `{`, and every `#if` that has an `#else` or `#elif` ends each branch at the depth where it began.
/// Returns the depth before each token, and the `#if` groups with no `#else` that add or remove a brace (`extern "C" {` in a header is
/// one): as (code tokens before the #if, code tokens before the #endif, line of the #if).
fn depths(l: &Lexed) -> Result<(Vec<i64>, Vec<(usize, usize, usize)>), String> {
    let mut out = Vec::with_capacity(l.toks.len() + 1);
    let (mut d, mut open): (i64, Vec<usize>) = (0, vec![]);
    for t in &l.toks {
        out.push(d);
        if t.kind == K::Punct && t.text == "{" {
            d += 1;
            open.push(t.line);
        } else if t.kind == K::Punct && t.text == "}" {
            if open.pop().is_none() {
                return Err(format!("the }} in line {} closes nothing: the braces do not balance", t.line));
            }
            d -= 1;
        }
    }
    out.push(d);
    if let Some(l) = open.last() {
        return Err(format!("the {{ in line {l} is never closed: the braces do not balance"));
    }
    // line of the #if, depth at it, code tokens before it, has an #else or #elif
    let mut groups: Vec<(usize, i64, usize, bool)> = vec![];
    let mut moving: Vec<(usize, usize, usize)> = vec![];
    for dir in &l.dirs {
        let word = dir.toks.first().map_or("", |t| t.text.as_str());
        let here = out[dir.after.min(out.len() - 1)];
        match word {
            "if" | "ifdef" | "ifndef" => groups.push((dir.line, here, dir.after, false)),
            "elif" | "else" | "endif" => {
                let Some(g) = groups.last_mut() else { return Err(format!("the #{word} in line {} has no #if", dir.line)) };
                let (gl, gd, ga) = (g.0, g.1, g.2);
                if word != "endif" {
                    g.3 = true;
                }
                let has_else = g.3;
                if gd != here && (word != "endif" || has_else) {
                    return Err(format!("a branch of the #if in line {gl} does not end where it began (braces differ at line {}): both branches would be counted together", dir.line));
                }
                if word == "endif" {
                    if gd != here {
                        moving.push((ga, dir.after, gl));
                    }
                    groups.pop();
                }
            }
            _ => {}
        }
    }
    if let Some(g) = groups.last() {
        return Err(format!("the #if in line {} has no #endif", g.0));
    }
    Ok((out, moving))
}

enum Head {
    Func { name: String, name_line: usize, params: usize },
    Container,
    Other,
    Unread(String),
}

const NOT_A_NAME: [&str; 25] = ["if", "while", "for", "switch", "return", "sizeof", "do", "else", "case", "void", "int", "char", "short", "long", "float", "double", "signed", "unsigned", "bool", "struct", "union", "enum", "typeof", "__typeof__", "catch"];
const ATTRS: [&str; 6] = ["__attribute__", "__declspec", "alignas", "__asm__", "asm", "_Alignas"];

fn count_params(p: &[Tok], cpp: bool) -> usize {
    if p.is_empty() || (p.len() == 1 && p[0].text == "void") {
        return 0;
    }
    let (mut depth, mut angle, mut n) = (0i32, 0i32, 1usize);
    for (k, t) in p.iter().enumerate() {
        match t.text.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            "<" if cpp && k > 0 && p[k - 1].kind == K::Ident => angle += 1,
            ">" if cpp && angle > 0 => angle -= 1,
            "," if depth == 0 && angle == 0 => n += 1,
            _ => {}
        }
    }
    n
}

fn head_kind(h: &[Tok], cpp: bool) -> Result<Head, String> {
    let has = |w: &str| h.iter().any(|t| t.kind == K::Ident && t.text == w);
    let has_paren = h.iter().any(|t| t.text == "(");
    if h.len() == 2 && h[0].text == "extern" && h[1].kind == K::Str {
        return Ok(Head::Container);
    }
    if has("namespace") && !has_paren {
        return Ok(Head::Container);
    }
    let mut depth = 0i32;
    let mut eq = false;
    for t in h {
        match t.text.as_str() {
            "(" | "[" => depth += 1,
            ")" | "]" => depth -= 1,
            "=" if depth == 0 => eq = true,
            _ => {}
        }
    }
    if eq {
        return Ok(Head::Other);
    }
    if !has_paren {
        if has("enum") {
            return Ok(Head::Other);
        }
        if has("class") || has("struct") || has("union") {
            return Ok(Head::Container);
        }
        return Ok(Head::Other);
    }
    let mut depth = 0i32;
    let mut open = None;
    for (k, t) in h.iter().enumerate() {
        match t.text.as_str() {
            "(" => {
                if depth == 0 && k > 0 && !(h[k - 1].kind == K::Ident && ATTRS.contains(&h[k - 1].text.as_str())) {
                    open = Some(k);
                    break;
                }
                depth += 1;
            }
            ")" => depth -= 1,
            _ => {}
        }
    }
    let last_line = h.last().map_or(0, |t| t.line);
    let Some(open) = open else { return Ok(Head::Unread(format!("the block that ends the header in line {last_line} has no name and brackets that can be read as a function"))) };
    let p = &h[open - 1];
    let name_at;
    let mut name;
    if p.kind == K::Ident && !NOT_A_NAME.contains(&p.text.as_str()) {
        name_at = open - 1;
        name = p.text.clone();
    } else if p.kind == K::Punct {
        let mut k = open;
        while k > 0 && h[k - 1].kind == K::Punct && open - k < 3 {
            k -= 1;
        }
        if k > 0 && h[k - 1].kind == K::Ident && h[k - 1].text == "operator" {
            name_at = k - 1;
            name = format!("operator{}", h[k..open].iter().map(|t| t.text.as_str()).collect::<String>());
        } else {
            return Ok(Head::Unread(format!("the header in line {} is not read as a function (a function pointer or a macro?)", p.line)));
        }
    } else {
        return Ok(Head::Unread(format!("the header in line {} is not read as a function ({} before the bracket)", p.line, p.text)));
    }
    let mut k = name_at;
    if k > 0 && h[k - 1].text == "~" {
        name.insert(0, '~');
        k -= 1;
    }
    while k >= 2 && h[k - 1].text == "::" && h[k - 2].kind == K::Ident {
        name = format!("{}::{name}", h[k - 2].text);
        k -= 2;
    }
    let (mut depth, mut close) = (0i32, None);
    for (j, t) in h.iter().enumerate().skip(open) {
        if t.text == "(" {
            depth += 1;
        } else if t.text == ")" {
            depth -= 1;
            if depth == 0 {
                close = Some(j);
                break;
            }
        }
    }
    let Some(close) = close else { return Ok(Head::Unread(format!("the bracket in line {} is not closed before the block", p.line))) };
    let rest = &h[close + 1..];
    if rest.iter().any(|t| t.text == ":") && h.last().is_some_and(|t| t.kind == K::Ident) {
        return Err(format!("the constructor initialiser list with braces in line {last_line} is not read"));
    }
    Ok(Head::Func { name, name_line: h[name_at].line, params: count_params(&h[open + 1..close], cpp) })
}

pub(crate) struct Func {
    pub(crate) name: String,
    pub(crate) line: usize,
    pub(crate) end: usize,
    pub(crate) lo: usize,
    pub(crate) hi: usize,
    pub(crate) params: usize,
}

pub(crate) struct Parsed {
    pub(crate) funcs: Vec<Func>,
    pub(crate) unread: Vec<(usize, String)>,
}

pub(crate) fn matching(toks: &[Tok], open: usize) -> Result<usize, String> {
    let mut d = 0i32;
    for (j, t) in toks.iter().enumerate().skip(open) {
        if t.kind == K::Punct && t.text == "{" {
            d += 1;
        } else if t.kind == K::Punct && t.text == "}" {
            d -= 1;
            if d == 0 {
                return Ok(j);
            }
        }
    }
    Err(format!("the {{ in line {} is never closed", toks[open].line))
}

pub(crate) fn parse(l: &Lexed, cpp: bool) -> Result<Parsed, String> {
    let (_, moving) = depths(l)?;
    let toks = &l.toks;
    let mut p = Parsed { funcs: vec![], unread: vec![] };
    let (mut i, mut hs) = (0usize, 0usize);
    while i < toks.len() {
        let t = &toks[i];
        if t.kind != K::Punct {
            i += 1;
            continue;
        }
        match t.text.as_str() {
            ";" => {
                hs = i + 1;
                i += 1;
            }
            "}" => {
                hs = i + 1;
                i += 1;
            }
            "{" => match head_kind(&toks[hs..i], cpp)? {
                Head::Func { name, name_line, params } => {
                    let j = matching(toks, i)?;
                    p.funcs.push(Func { name, line: name_line, end: toks[j].line, lo: i, hi: j, params });
                    i = j + 1;
                    hs = i;
                }
                Head::Container => {
                    i += 1;
                    hs = i;
                }
                Head::Other => {
                    let j = matching(toks, i)?;
                    i = j + 1;
                    hs = i;
                }
                Head::Unread(why) => {
                    let j = matching(toks, i)?;
                    p.unread.push((t.line, why));
                    i = j + 1;
                    hs = i;
                }
            },
            _ => i += 1,
        }
    }
    for (a, b, line) in moving {
        if let Some(f) = p.funcs.iter().find(|f| (f.lo < a && a <= f.hi) || (f.lo < b && b <= f.hi)) {
            return Err(format!("the #if in line {line} adds or removes a brace inside the function {}: the function cannot be read", f.name));
        }
    }
    Ok(p)
}

const DECISIONS: [&str; 5] = ["if", "for", "while", "case", "catch"];

fn decision(t: &Tok) -> bool {
    match t.kind {
        K::Ident => DECISIONS.contains(&t.text.as_str()),
        K::Punct => matches!(t.text.as_str(), "&&" | "||" | "?"),
        _ => false,
    }
}

/// A macro whose definition holds a decision, or braces that do not pair.
fn macro_hides(d: &Dir) -> Option<(String, bool)> {
    if d.toks.first().map(|t| t.text.as_str()) != Some("define") {
        return None;
    }
    let name = d.toks.get(1).filter(|t| t.kind == K::Ident)?.text.clone();
    let body = &d.toks[2..];
    let braces = body.iter().filter(|t| t.text == "{").count() != body.iter().filter(|t| t.text == "}").count();
    Some((name, braces || body.iter().any(decision)))
}

fn capitals(s: &str) -> bool {
    s.len() >= 2 && s.chars().any(|c| c.is_ascii_uppercase()) && s.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

struct Info {
    file: String,
    name: String,
    line: usize,
    complexity: usize,
    lines: usize,
    params: usize,
    else_line: Option<usize>,
    hidden: Vec<String>,
    unknown: Vec<String>,
}

fn rank(l: &Line) -> u8 {
    match l.v.answer {
        quarter_report::Answer::Crossed => 0,
        quarter_report::Answer::NotChecked(_) => 1,
        quarter_report::Answer::Held => 2,
    }
}

fn limit_number(name: &str, s: &str) -> Result<usize, String> {
    let n: usize = s.trim().parse().map_err(|_| format!("{name}: \"{s}\" is not a whole number"))?;
    if n == 0 {
        return Err(format!("{name}: 0 is not a limit that any function can meet"));
    }
    Ok(n)
}

fn spare(v: usize, max: usize) -> String {
    if v == max {
        format!("exactly at the limit {max}")
    } else if v < max {
        format!("limit {max}, {} to spare", max - v)
    } else {
        format!("limit {max}, {} over", v - max)
    }
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["max-complexity", "max-lines", "max-params", "no-decisions"], &["json"], USAGE)?;
    if o.pos.is_empty() {
        return Err(format!("a file or a folder is needed\n\n{USAGE}"));
    }
    let lim = |n: &str| -> Result<Option<usize>, String> { o.one(n)?.map(|s| limit_number(&format!("--{n}"), s)).transpose() };
    let (max_cx, max_ln, max_pr) = (lim("max-complexity")?, lim("max-lines")?, lim("max-params")?);
    if max_cx.is_none() && max_ln.is_none() && max_pr.is_none() {
        return Err(format!("at least one limit is needed: --max-complexity, --max-lines or --max-params\n\n{USAGE}"));
    }
    let mut free: Vec<String> = vec![];
    for list in o.many("no-decisions") {
        for n in list.split(',') {
            let n = n.trim();
            if !capitals(n) {
                return Err(format!("--no-decisions {n}: write a macro name in capitals"));
            }
            free.push(n.to_string());
        }
    }
    let w = walk::walk(&o.pos, &[".git"], Some(&EXTS[..]))?;
    if w.files.is_empty() && w.problems.is_empty() {
        return Err("no C or C++ file was found".into());
    }
    let mut lines: Vec<Line> = vec![];
    for p in &w.problems {
        lines.push(Line::open("Folder", p.clone()));
    }
    // Pass one: read every file and note the macros that hide decisions.
    let mut files: Vec<(String, bool, Result<Lexed, String>)> = vec![];
    for f in &w.files {
        let shown = crate::place::shown(f);
        let cpp = !matches!(f.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref(), Some("c"));
        let lexed = (|| -> Result<Lexed, String> {
            let meta = std::fs::metadata(f).map_err(|e| format!("cannot be read: {e}"))?;
            if meta.len() > MAX_FILE {
                return Err("is larger than 16 MiB and is not read".into());
            }
            let bytes = std::fs::read(f).map_err(|e| format!("cannot be read: {e}"))?;
            lex(&String::from_utf8_lossy(&bytes))
        })();
        files.push((shown, cpp, lexed));
    }
    let mut macros: BTreeMap<String, bool> = BTreeMap::new();
    for (_, _, l) in &files {
        if let Ok(l) = l {
            for d in &l.dirs {
                if let Some((n, hides)) = macro_hides(d) {
                    let e = macros.entry(n).or_insert(false);
                    *e = *e || hides;
                }
            }
        }
    }
    let mut infos: Vec<Info> = vec![];
    let mut nfiles = 0usize;
    for (shown, cpp, l) in &files {
        let l = match l {
            Ok(l) => l,
            Err(e) => {
                lines.push(Line::open(&format!("File {shown}"), e.clone()));
                continue;
            }
        };
        let parsed = match parse(l, *cpp) {
            Ok(p) => p,
            Err(e) => {
                lines.push(Line::open(&format!("File {shown}"), e));
                continue;
            }
        };
        nfiles += 1;
        for (line, why) in &parsed.unread {
            lines.push(Line::open(&format!("Block at {shown}:{line}"), why.clone()));
        }
        for f in &parsed.funcs {
            let body = &l.toks[f.lo + 1..f.hi];
            // C++ also writes && and || as the words `and` and `or`.
            let word = |t: &Tok| *cpp && t.kind == K::Ident && matches!(t.text.as_str(), "and" | "or");
            let complexity = 1 + body.iter().filter(|t| decision(t) || word(t)).count();
            let else_line = l.dirs.iter().find(|d| d.after > f.lo && d.after <= f.hi && matches!(d.toks.first().map(|t| t.text.as_str()), Some("else" | "elif"))).map(|d| d.line);
            let (mut hidden, mut unknown): (Vec<String>, Vec<String>) = (vec![], vec![]);
            for (k, t) in body.iter().enumerate() {
                if t.kind != K::Ident {
                    continue;
                }
                if let Some(h) = macros.get(&t.text) {
                    if *h && !free.contains(&t.text) && !hidden.contains(&t.text) {
                        hidden.push(t.text.clone());
                    }
                } else if capitals(&t.text) && body.get(k + 1).is_some_and(|n| n.text == "(") && !free.contains(&t.text) && !unknown.contains(&t.text) {
                    unknown.push(t.text.clone());
                }
            }
            infos.push(Info { file: shown.clone(), name: f.name.clone(), line: f.line, complexity, lines: f.end - f.line + 1, params: f.params, else_line, hidden, unknown });
        }
    }
    let mut table: Vec<Line> = vec![];
    let mut rows = vec![];
    for f in &infos {
        let what = format!("Function {} ({}:{})", f.name, f.file, f.line);
        let (mut fail, mut open): (bool, Vec<String>) = (false, vec![]);
        let mut found: Vec<String> = vec![];
        if let Some(max) = max_cx {
            if let Some(el) = f.else_line {
                found.push("complexity not counted".to_string());
                open.push(format!("it holds a #else or #elif at line {el}, so both branches would be counted as one function"));
            } else if !f.hidden.is_empty() || !f.unknown.is_empty() {
                let which: Vec<String> = f.hidden.iter().map(|m| format!("{m} (defined here with a decision or an unbalanced brace)")).chain(f.unknown.iter().map(|m| format!("{m} (defined in none of the files given)"))).collect();
                if f.complexity > max {
                    fail = true;
                    found.push(format!("complexity at least {} ({}, hidden decisions only add)", f.complexity, spare(f.complexity, max)));
                } else {
                    found.push(format!("complexity {} without the macros", f.complexity));
                    open.push(format!("the complexity counts no decision inside the macro {}; give its file, or say --no-decisions NAME", which.join(", ")));
                }
            } else {
                fail |= f.complexity > max;
                found.push(format!("complexity {} ({})", f.complexity, spare(f.complexity, max)));
            }
        } else {
            found.push(format!("complexity {}", f.complexity));
        }
        match max_ln {
            Some(m) => {
                fail |= f.lines > m;
                found.push(format!("lines {} ({})", f.lines, spare(f.lines, m)));
            }
            None => found.push(format!("lines {}", f.lines)),
        }
        match max_pr {
            Some(m) => {
                fail |= f.params > m;
                found.push(format!("params {} ({})", f.params, spare(f.params, m)));
            }
            None => found.push(format!("params {}", f.params)),
        }
        let ans = if fail {
            answer(false)
        } else if !open.is_empty() {
            quarter_report::Answer::NotChecked(open.join("; "))
        } else {
            answer(true)
        };
        table.push(Line::new(verdict(&what, Some(f.complexity as f64), found.join(", "), None, max_cx.map(|m| m as f64), "", ans), ""));
        rows.push(json!({"file": f.file, "function": f.name, "line": f.line, "complexity": f.complexity, "lines": f.lines, "params": f.params}));
    }
    table.sort_by_key(|l| rank(l));
    lines.extend(table);
    if infos.is_empty() && lines.is_empty() {
        lines.push(Line::open("Functions", "no function was found in the files read, so nothing was checked"));
    } else if infos.is_empty() {
        lines.push(Line::open("Functions", "no function was read, so nothing was checked"));
    }
    let mut lim_text: Vec<String> = vec![];
    if let Some(m) = max_cx {
        lim_text.push(format!("complexity <= {m}"));
    }
    if let Some(m) = max_ln {
        lim_text.push(format!("lines <= {m}"));
    }
    if let Some(m) = max_pr {
        lim_text.push(format!("params <= {m}"));
    }
    let mut facts = vec![("files read".to_string(), nfiles.to_string()), ("functions".to_string(), infos.len().to_string()), ("limits".to_string(), lim_text.join(", "))];
    if !free.is_empty() {
        facts.push(("macros said to hide no decision".into(), free.join(", ")));
    }
    if !w.links.is_empty() {
        facts.push(("links not followed".into(), w.links.len().to_string()));
    }
    let out = Out {
        title: "Complexity and size of each function".into(),
        head: vec![],
        facts,
        lines,
        notes: vec![
            "complexity = 1 + if, for, while, case, catch, &&, || and ? of the function body; lines = from the line of the name to the closing brace; params = the parameters of the name".into(),
            "comments, strings and preprocessor lines are not code; code in an #if with no #else counts as if it were on; macros are not expanded".into(),
        ],
        differs: false,
    };
    Ok(field::finish_with(&out, o.flag("json"), vec![("functions", json!(rows))]))
}

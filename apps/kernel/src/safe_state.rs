//! Safe state on a lost command or a watchdog reset: `kernel-cli safe-state RULES.txt SOURCE.c ...`. The rules name each
//! handler and the statements that put the outputs in their safe state:
//!
//! ```text
//! handler on_command_timeout
//!   sets HAL_GPIO_WritePin(MOTOR_EN_GPIO_Port, MOTOR_EN_Pin, GPIO_PIN_RESET)
//!   sets TIM1->CCR1 = 0
//! handler main
//!   sets motor_off() before HAL_IWDG_Init
//! ```
//!
//! A `sets` statement holds when it stands in the handler's own body, not inside any `if`, loop or `switch`, or in a
//! function that the body calls the same way. Spaces and comments do not count. `before NAME` also asks that it stands
//! before the first use of NAME in the handler. What `#if 0` leaves out is not read, what stands under another `#if` may
//! not be there, and what stands after a `return` or an endless loop never runs.
//!
//! `allow NAME` under a handler names functions that you say leave the outputs alone.
//!
//! It never answers PASS. Reading the text cannot prove a handler safe, so the best answer is Not checked: "nothing
//! unsafe found by reading the text; this does not prove it". Where something after the setting cannot be followed (a
//! condition, a macro, a pointer or register write, an unknown call) the answer names it.
//!
//! FAIL: the handler is not there, a statement is missing, never runs or stands only after `before`, or is undone later:
//! the same left side given another value, the same function called with another last argument (the value), or the pin
//! toggled. Under a condition that is Not checked. Not checked: a statement only under a condition, a handler defined more than once
//! (an #if is not worked out), a handler that nothing in the sources names (unless it is `main` or a vector: a name ending
//! in _Handler or _IRQHandler). Whether the value is safe for the machine is the rule writer's word.
//!
//! Never answers PASS: reading the text cannot prove a handler safe. Exit 3 one failed, 5 one not checked, 2 bad input.

use std::collections::BTreeSet;

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli safe-state RULES.txt SOURCE.c ... [--json]\n\nRULES holds `handler NAME` lines, each followed by `sets STATEMENT` lines (with `before NAME` at the end if the order matters) and `allow NAME` lines.\n\nNever answers PASS: reading the text cannot prove a handler safe. Exit 3 one failed, 5 one not checked, 2 bad input.";

/// The best answer there is: this command never says PASS.
pub(crate) const NOT_PROVEN: &str = "nothing unsafe found by reading the text; this does not prove it";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// A word of the source: its line, and whether a preprocessor condition that is not worked out stands over it.
struct Word {
    line: usize,
    text: String,
    pp: bool,
}

/// The words and signs of C, without comments, preprocessor lines and the text that `#if 0` leaves out. Two-sign
/// operators are one word.
fn words(src: &str) -> Result<Vec<Word>, String> {
    // Comments go first, so that one opened on a directive line does not leak.
    let b: Vec<char> = src.chars().collect();
    let mut plain = String::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == '/' && b.get(i + 1) == Some(&'*') {
            let end = (i + 2..b.len().saturating_sub(1)).find(|&j| b[j] == '*' && b[j + 1] == '/').ok_or("a comment is never closed")?;
            plain.push(' ');
            // The line numbers stay: the lines of the comment are given back after the line it ends on.
            let lines = b[i..end].iter().filter(|&&c| c == '\n').count();
            plain.extend(std::iter::repeat_n('\u{1}', lines));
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
            j = (j + 1).min(b.len());
            plain.extend(&b[i..j]);
            i = j;
        } else {
            plain.push(c);
            i += 1;
        }
    }
    let mut out = vec![];
    // For each open #if: (compiled, not worked out, a branch was surely taken).
    let mut conds: Vec<(bool, bool, bool)> = vec![];
    let mut directive: Option<String> = None;
    let mut line = 1usize;
    for text in plain.split('\n') {
        let extra = text.matches('\u{1}').count();
        let text = text.replace('\u{1}', "");
        let t = text.trim();
        if directive.is_some() || t.starts_with('#') {
            let mut d = directive.take().unwrap_or_default();
            d.push_str(t.trim_end_matches('\\'));
            if t.ends_with('\\') {
                directive = Some(d);
            } else {
                let d = d.trim_start_matches('#').trim();
                let (word, rest) = d.split_at(d.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(d.len()));
                let rest = rest.trim();
                match word {
                    "if" | "ifdef" | "ifndef" => conds.push(match (word, rest) {
                        ("if", "0") => (false, false, false),
                        ("if", "1") => (true, false, true),
                        _ => (true, true, false),
                    }),
                    "elif" | "else" => {
                        if let Some(c) = conds.last_mut() {
                            *c = match (c.2, c.1) {
                                (true, _) => (false, false, true),
                                (false, true) => (true, true, false),
                                // After `#if 0`: an `#else` is compiled, an `#elif` may be.
                                (false, false) if word == "else" || rest == "1" => (true, false, true),
                                (false, false) => (rest != "0", rest != "0", false),
                            };
                        }
                    }
                    "endif" => {
                        conds.pop();
                    }
                    _ => {}
                }
            }
        } else if conds.iter().all(|c| c.0) {
            let pp = conds.iter().any(|c| c.1);
            tokens(&text, line, pp, &mut out);
        }
        line += 1 + extra;
    }
    Ok(out)
}

fn tokens(text: &str, line: usize, pp: bool, out: &mut Vec<Word>) {
    let b: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        if c.is_ascii_alphanumeric() || c == '_' {
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == '_' || (b[j] == '.' && c.is_ascii_digit())) {
                j += 1;
            }
        } else if c == '"' || c == '\'' {
            while j < b.len() && b[j] != c {
                j += if b[j] == '\\' { 2 } else { 1 };
            }
            j += 1;
        } else {
            let two: String = b[i..(i + 3).min(b.len())].iter().collect();
            let n = ["<<=", ">>="].iter().find(|o| two.starts_with(**o)).map(|o| o.len()).or_else(|| ["->", "==", "!=", "<=", ">=", "&&", "||", "<<", ">>", "+=", "-=", "*=", "/=", "&=", "|=", "^=", "++", "--", "::"].iter().find(|o| two.starts_with(**o)).map(|o| o.len()));
            j = i + n.unwrap_or(1);
        }
        out.push(Word { line, text: b[i..j.min(b.len())].iter().collect(), pp });
        i = j;
    }
}

struct Func {
    name: String,
    file: usize,
    /// The words between the braces of the body.
    lo: usize,
    hi: usize,
}

fn closing(w: &[Word], open: usize, a: &str, z: &str) -> Option<usize> {
    let mut depth = 0i32;
    for (j, x) in w.iter().enumerate().skip(open) {
        depth += i32::from(x.text == a) - i32::from(x.text == z);
        if depth == 0 {
            return Some(j);
        }
    }
    None
}

/// The function definitions: a name, `(...)` and `{` outside every other brace.
fn functions(w: &[Word], file: usize) -> Result<Vec<Func>, String> {
    let mut out = vec![];
    let mut i = 0;
    while i < w.len() {
        if w[i].text == "(" && i > 0 {
            let end = closing(w, i, "(", ")").ok_or_else(|| format!("the ( in line {} is never closed", w[i].line))?;
            if w.get(end + 1).is_some_and(|x| x.text == "{") {
                let hi = closing(w, end + 1, "{", "}").ok_or_else(|| format!("the {{ in line {} is never closed", w[end + 1].line))?;
                out.push(Func { name: w[i - 1].text.clone(), file, lo: end + 2, hi });
                i = hi + 1;
                continue;
            }
            i = end + 1;
            continue;
        }
        i += 1;
    }
    Ok(out)
}

/// Whether a statement runs: every time, perhaps, or never (it stands after a `return` or an endless loop).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Runs {
    Always,
    Maybe,
    Never,
}

struct Stmt {
    line: usize,
    words: Vec<String>,
    runs: Runs,
    looped: bool,
}

/// Whether a function never comes back (an endless loop, `abort()`), or only perhaps.
#[derive(Clone, Copy, Default)]
struct Halt {
    always: bool,
    maybe: bool,
}

const NO_RETURN: [&str; 4] = ["abort", "exit", "NVIC_SystemReset", "__builtin_trap"];

#[derive(Clone, Copy)]
enum Brace {
    /// `forever`: written to never end. `unsure`: its condition is made of constants only. `broke`: a `break` leaves it.
    Loop { forever: bool, unsure: bool, broke: bool, is_do: bool },
    Switch,
    Other,
}

/// `while (1)` and `for (;;)`, at the start of the words.
fn endless(c: &[String]) -> bool {
    let w: Vec<&str> = c.iter().take(5).map(String::as_str).collect();
    matches!(w.as_slice(), ["while", "(", "1" | "true", ")", ..] | ["for", "(", ";", ";", ")"])
}

/// A loop whose condition holds no variable and no call, so that whether it ends is not to be read: `while (!0)`.
fn constant(c: &[String]) -> bool {
    if c.first().is_none_or(|t| t != "while") {
        return false;
    }
    let mut depth = 0i32;
    for (i, t) in c.iter().enumerate().skip(1) {
        depth += i32::from(t == "(") - i32::from(t == ")");
        if matches!(t.as_str(), "->" | ".") || t.chars().any(|c| c.is_ascii_lowercase()) && !t.starts_with(|c: char| c.is_ascii_digit()) && t != "true" || i > 1 && t == "(" && c[i - 1].chars().all(|c| c.is_alphanumeric() || c == '_') {
            return false;
        }
        if depth == 0 {
            // `while (0)` never runs a second time.
            return !(i == 3 && matches!(c[2].as_str(), "0" | "false"));
        }
    }
    false
}

/// Each statement of a body in the order they stand, the headers of its blocks included, and whether it comes back.
fn statements(w: &[Word]) -> (Vec<Stmt>, Halt) {
    let mut out = vec![];
    let mut cur: Vec<String> = vec![];
    let (mut line, mut pp) = (0, false);
    // For each open brace: whether what is in it is under a condition, and what opened it.
    let mut braces: Vec<(bool, Brace)> = vec![];
    let mut paren = 0i32;
    // Set once a `return` or `goto` under a condition may skip the rest, and once the rest can never run.
    let (mut may_skip, mut dead, mut returned, mut do_left) = (false, false, false, false);
    let mut halt = Halt::default();
    let in_loop = |braces: &[(bool, Brace)], c: &[String]| braces.iter().any(|b| matches!(b.1, Brace::Loop { .. })) || c.iter().any(|t| t == "for" || t == "while");
    let conditional = |c: &[String]| c.iter().any(|t| matches!(t.as_str(), "if" | "else" | "while" | "for" | "switch" | "do" | "case" | "?" | "&&" | "||"));
    for x in w {
        let t = &x.text;
        if cur.is_empty() {
            (line, pp) = (x.line, false);
        }
        pp |= x.pp;
        paren += i32::from(t == "(") - i32::from(t == ")");
        let outer = braces.last().is_some_and(|b| b.0) || pp;
        match t.as_str() {
            "{" if paren == 0 => {
                let at = cur.iter().rposition(|t| matches!(t.as_str(), "for" | "while" | "do"));
                let kind = match at {
                    Some(i) => Brace::Loop { forever: endless(&cur[i..]), unsure: constant(&cur[i..]) && !endless(&cur[i..]), broke: false, is_do: cur[i] == "do" },
                    None if cur.iter().any(|t| t == "switch") => Brace::Switch,
                    None => Brace::Other,
                };
                let forever = matches!(kind, Brace::Loop { forever: true, .. });
                let under = outer || conditional(&cur) && !forever;
                if !cur.is_empty() {
                    // What the header calls runs as the block's surroundings do.
                    let runs = if dead { Runs::Never } else if outer || may_skip || cur[0] == "else" { Runs::Maybe } else { Runs::Always };
                    let looped = in_loop(&braces, &cur);
                    out.push(Stmt { line, words: std::mem::take(&mut cur), runs, looped });
                }
                braces.push((under, kind));
            }
            "}" if paren == 0 => {
                if let Some((_, Brace::Loop { forever, unsure, broke, is_do })) = braces.pop() {
                    do_left = is_do && broke;
                    let around = braces.last().is_some_and(|b| b.0) || may_skip || returned;
                    if forever && !broke {
                        dead = true;
                        halt.maybe |= around;
                        halt.always |= !around;
                    } else if unsure && !broke {
                        may_skip = true;
                        halt.maybe = true;
                    }
                }
                cur.clear();
            }
            ";" if paren == 0 => {
                let under = outer || conditional(&cur);
                let runs = if dead { Runs::Never } else if under || may_skip { Runs::Maybe } else { Runs::Always };
                let has = |k: &str| cur.iter().any(|t| t == k);
                let own_loop = has("for") || has("while");
                if has("break") && !own_loop {
                    // It leaves the nearest loop or switch, and only that one.
                    if let Some((_, Brace::Loop { broke, .. })) = braces.iter_mut().rev().find(|b| !matches!(b.1, Brace::Other)) {
                        *broke = true;
                    }
                }
                let calls_end = (0..cur.len()).any(|i| NO_RETURN.contains(&cur[i].as_str()) && cur.get(i + 1).is_some_and(|t| t == "(") && (i == 0 || !matches!(cur[i - 1].as_str(), "." | "->")));
                let after_do = std::mem::take(&mut do_left) && cur.first().is_some_and(|t| t == "while");
                let forever = endless(&cur) && !has("break") && !after_do;
                if constant(&cur) && !endless(&cur) && !after_do {
                    may_skip = true;
                    halt.maybe = true;
                }
                let halts = calls_end || forever;
                if halts || has("return") || has("goto") {
                    returned |= has("return");
                    // `while (1);` is a loop by its words, not a condition on itself.
                    if (under && !(forever && !outer)) || (has("goto") && !has("return")) || pp {
                        may_skip = true;
                        halt.maybe |= halts;
                    } else {
                        if halts {
                            halt.maybe |= may_skip;
                            halt.always |= !may_skip;
                        }
                        // `return x();` still runs x.
                        let looped = in_loop(&braces, &cur);
                        out.push(Stmt { line, words: std::mem::take(&mut cur), runs: if forever && !dead && !may_skip { Runs::Always } else { runs }, looped });
                        dead = true;
                        continue;
                    }
                }
                let looped = in_loop(&braces, &cur);
                out.push(Stmt { line, words: std::mem::take(&mut cur), runs, looped });
            }
            _ => cur.push(t.clone()),
        }
    }
    (out, halt)
}

struct Placed {
    file: usize,
    line: usize,
    words: Vec<String>,
    runs: Runs,
    /// How many calls deep it stands.
    depth: usize,
    /// In a loop, its own or a caller's.
    looped: bool,
    /// It calls a function that is not followed again (recursion).
    again: bool,
}

/// The statements of a function with those of the functions it calls after the calling statement, as deep as they go.
fn expand(f: &Func, under: Runs, looped: bool, funcs: &[Func], sources: &[(String, Vec<Word>)], seen: &mut Vec<String>, out: &mut Vec<Placed>) -> Halt {
    seen.push(f.name.clone());
    let (body, mut halt) = statements(&sources[f.file].1[f.lo..f.hi]);
    // Set once a called function may not come back.
    let mut after = Runs::Always;
    for s in body {
        let runs = s.runs.max(under).max(after);
        let calls: Vec<String> = s.words.windows(2).filter(|w| w[1] == "(").map(|w| w[0].clone()).collect();
        let (own, looped) = (s.runs, s.looped || looped);
        let here = out.len();
        out.push(Placed { file: f.file, line: s.line, words: s.words, runs, depth: seen.len(), looped, again: false });
        for c in calls {
            if let [g] = funcs.iter().filter(|g| g.name == c).collect::<Vec<_>>().as_slice() {
                if !seen.contains(&g.name) && out.len() < 100_000 {
                    let h = expand(g, runs, looped, funcs, sources, seen, out);
                    if h.always && own == Runs::Always {
                        after = Runs::Never;
                        halt.always = true;
                    } else if h.always || h.maybe {
                        after = after.max(Runs::Maybe);
                        halt.maybe = true;
                    }
                } else {
                    out[here].again = true;
                }
            }
        }
    }
    seen.pop();
    halt
}

fn ident(t: &str) -> bool {
    t.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
}

fn capitals(t: &str) -> bool {
    t.chars().any(|c| c.is_ascii_uppercase()) && !t.chars().any(|c| c.is_ascii_lowercase())
}

/// What the sources say, against which a statement is judged.
struct Known<'a> {
    funcs: &'a [Func],
    allow: &'a [String],
    macros: &'a [String],
    /// Names that a declaration in the sources gives to a variable.
    variables: BTreeSet<String>,
}

/// The names that the sources declare: a type, perhaps stars, the name, then `;`, `=`, `,`, `[` or `)`.
fn variables(w: &[Word]) -> impl Iterator<Item = String> + '_ {
    (1..w.len().saturating_sub(1)).filter_map(|i| {
        let t = |k: usize| w[k].text.as_str();
        let mut k = i - 1;
        while k > 0 && t(k) == "*" {
            k -= 1;
        }
        let typed = ident(t(k)) && !matches!(t(k), "return" | "goto" | "case" | "else" | "sizeof") && (k == i - 1 || k == 0 || matches!(t(k - 1), ";" | "{" | "}" | "(" | "," | "static" | "volatile" | "const" | "struct" | "extern"));
        (typed && ident(t(i)) && matches!(t(i + 1), ";" | "=" | "," | "[" | ")")).then(|| t(i).to_string())
    })
}

/// An expression that only reads: no assignment, no address taken, and no call but of functions that are followed or
/// allowed.
fn reads_only(e: &[String], k: &Known) -> Result<(), String> {
    for i in 0..e.len() {
        let t = e[i].as_str();
        if ASSIGN.contains(&t) {
            return Err("changes something inside an expression".into());
        }
        if t == "&" && (i == 0 || matches!(e[i - 1].as_str(), "(" | "," | "=")) {
            return Err("takes an address".into());
        }
        if t != "(" || i == 0 {
            continue;
        }
        let prev = e[i - 1].as_str();
        if prev == ")" || prev == "]" {
            return Err("calls through a pointer".into());
        }
        if !ident(prev) || prev == "sizeof" || k.allow.iter().any(|a| a == prev) {
            continue;
        }
        if i >= 2 && matches!(e[i - 2].as_str(), "->" | ".") {
            return Err(format!("calls {prev} through a pointer or a structure"));
        }
        match k.funcs.iter().filter(|f| f.name == prev).count() {
            1 => {}
            0 => return Err(format!("calls {prev}, which is not in these sources (`allow {prev}` in the rules if it leaves the outputs alone)")),
            n => return Err(format!("calls {prev}, which is defined {n} times")),
        }
    }
    Ok(())
}

/// `GPIOB` and `GPIO_PIN_3` written out: a port and a pin that are known by their names.
fn literal_pin<'a>(port: &'a [String], pin: &[String]) -> Option<(&'a str, u32)> {
    let [port] = port else { return None };
    let [pin] = pin else { return None };
    let letter = port.strip_prefix("GPIO").filter(|l| l.len() == 1 && l.chars().all(|c| c.is_ascii_uppercase()))?;
    Some((letter, pin.strip_prefix("GPIO_PIN_")?.parse().ok()?))
}

/// Ok only when the statement is one that is understood to leave what `want` set as it is. Anything else is an error
/// with the reason.
fn harmless(want: &[String], p: &Placed, k: &Known) -> Result<(), String> {
    let s = p.words.as_slice();
    if s == want {
        return Ok(());
    }
    const CONTROL: [&str; 10] = ["if", "else", "for", "while", "do", "switch", "case", "goto", "?", "&&"];
    if s.iter().any(|t| CONTROL.contains(&t.as_str()) || t == "||") || p.runs == Runs::Maybe {
        return Err("is a condition or a loop, or stands under one".into());
    }
    if p.again {
        return Err("calls a function that is already running".into());
    }
    if let Some(m) = s.iter().find(|t| k.macros.contains(t) && !want.contains(t)) {
        return Err(format!("uses the macro {m}"));
    }
    match s.first().map(String::as_str) {
        None | Some("break" | "continue") => return Ok(()),
        Some("return") => return reads_only(&s[1..], k),
        _ => {}
    }
    // A call that is the whole statement.
    if s.len() >= 3 && ident(&s[0]) && s[1] == "(" && s.last().is_some_and(|t| t == ")") {
        let name = s[0].as_str();
        let args = arguments(s, 0).ok_or("is not read")?;
        reads_only(&s[2..s.len() - 1], k)?;
        if k.allow.iter().any(|a| a == name) || name == "HAL_GPIO_ReadPin" {
            return Ok(());
        }
        if matches!(name, "HAL_GPIO_WritePin" | "HAL_GPIO_TogglePin") {
            // It writes a GPIO port only, so a timer's register is not touched.
            if want.first().is_some_and(|b| b.starts_with("TIM")) && want.get(1).is_some_and(|t| t == "->") {
                return Ok(());
            }
            let other = arguments(want, 0).filter(|w| want[0] == "HAL_GPIO_WritePin" && w.len() == 3 && args.len() >= 2);
            if let Some(w) = other {
                if let (Some(a), Some(b)) = (literal_pin(&w[0], &w[1]), literal_pin(&args[0], &args[1])) {
                    if a != b {
                        return Ok(());
                    }
                }
            }
            return Err("writes a pin that may be the same one, which may drive the same output".into());
        }
        // Followed: its statements are judged one by one.
        return match k.funcs.iter().filter(|f| f.name == name).count() {
            1 => Ok(()),
            0 => Err(format!("calls {name}, which is not in these sources (`allow {name}` in the rules if it leaves the outputs alone)")),
            n => Err(format!("calls {name}, which is defined {n} times")),
        };
    }
    // A declaration without a value.
    let is_decl = |l: &[String]| l.len() >= 2 && ident(&l[0]) && ident(&l[l.len() - 1]) && l.iter().all(|t| ident(t) || t == "*") && !capitals(&l[l.len() - 1]);
    let Some(at) = s.iter().position(|t| ASSIGN.contains(&t.as_str())) else {
        return if is_decl(s) { Ok(()) } else { Err("is not a statement that is understood".into()) };
    };
    let (lhs, rhs) = if at == 0 { (&s[1..], &s[s.len()..]) } else { (&s[..at], &s[at + 1..]) };
    reads_only(rhs, k)?;
    if is_decl(lhs) {
        return Ok(());
    }
    let shown = lhs.join("");
    // A variable of the sources, or a field of one.
    let plain = lhs.first().is_some_and(|n| k.variables.contains(n) && !capitals(n)) && lhs.len() % 2 == 1 && lhs.iter().skip(1).step_by(2).all(|t| t == ".") && lhs.iter().step_by(2).all(|t| ident(t) && !capitals(t));
    if plain {
        return Ok(());
    }
    Err(format!("writes {shown}, which is not a variable of these sources and may drive the same output"))
}

const ASSIGN: [&str; 13] = ["=", "|=", "&=", "^=", "+=", "-=", "*=", "/=", "<<=", ">>=", "++", "--", "%="];

/// The arguments of the call whose name is at `at`, and whether the words hold one.
fn arguments(w: &[String], at: usize) -> Option<Vec<Vec<String>>> {
    if w.get(at + 1).is_none_or(|t| t != "(") {
        return None;
    }
    let mut args: Vec<Vec<String>> = vec![vec![]];
    let mut depth = 0i32;
    for t in &w[at + 1..] {
        depth += i32::from(t == "(") - i32::from(t == ")");
        if depth == 0 {
            return Some(args);
        }
        if depth == 1 && t == "," {
            args.push(vec![]);
        } else if !(depth == 1 && t == "(") {
            args.last_mut()?.push(t.clone());
        }
    }
    None
}

/// Whether a later statement gives what `want` set another value: an assignment to the same left side, a call of the same
/// function with the same arguments but for the last (the value), or a toggle of the same pin.
fn overrides(want: &[String], s: &[String]) -> bool {
    if let Some(i) = want.iter().position(|t| ASSIGN.contains(&t.as_str())) {
        let left = &want[..i];
        if left.is_empty() {
            return false;
        }
        return (0..s.len()).any(|k| {
            s[k..].starts_with(left)
                && s.get(k + left.len()).is_some_and(|t| ASSIGN.contains(&t.as_str()))
                && (k == 0 || !matches!(s[k - 1].as_str(), "." | "->"))
                && s[k..] != *want
        });
    }
    let Some(a) = arguments(want, 0) else { return false };
    (0..s.len()).any(|k| {
        let Some(b) = arguments(s, k) else { return false };
        if s[k] == want[0] {
            return b.len() == a.len() && b[..b.len() - 1] == a[..a.len() - 1] && b.last() != a.last();
        }
        want[0] == "HAL_GPIO_WritePin" && s[k] == "HAL_GPIO_TogglePin" && a.len() == 3 && b.len() == 2 && b[..] == a[..2]
    })
}

struct Rule {
    handler: String,
    /// Functions that the rule writer says leave the outputs alone.
    allow: Vec<String>,
    sets: Vec<(usize, String, Vec<String>, Option<String>)>,
}

fn rules(path: &str) -> Result<Vec<Rule>, String> {
    let name = field::name_of(path);
    let mut out: Vec<Rule> = vec![];
    for (i, l) in field::read_text(path)?.lines().enumerate() {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(h) = t.strip_prefix("handler ") {
            out.push(Rule { handler: h.trim().to_string(), allow: vec![], sets: vec![] });
        } else if let Some(a) = t.strip_prefix("allow ") {
            let rule = out.last_mut().ok_or_else(|| format!("{name}: line {}: `allow` comes before any `handler`", i + 1))?;
            rule.allow.extend(a.split([',', ' ']).filter(|x| !x.is_empty()).map(String::from));
        } else if let Some(s) = t.strip_prefix("sets ") {
            let rule = out.last_mut().ok_or_else(|| format!("{name}: line {}: `sets` comes before any `handler`", i + 1))?;
            let (stmt, before) = s.rsplit_once(" before ").map_or((s, None), |(a, b)| (a, Some(b.trim().to_string())));
            let w: Vec<String> = words(stmt.trim().trim_end_matches(';'))?.into_iter().map(|x| x.text).collect();
            if w.is_empty() {
                return Err(format!("{name}: line {}: nothing after `sets`", i + 1));
            }
            rule.sets.push((i + 1, stmt.trim().trim_end_matches(';').to_string(), w, before));
        } else {
            return Err(format!("{name}: line {}: \"{t}\" is not a `handler`, `sets` or `allow` line", i + 1));
        }
    }
    if out.is_empty() || out.iter().any(|r| r.sets.is_empty()) {
        return Err(format!("{name}: each handler needs at least one `sets` line"));
    }
    Ok(out)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &[], &["json"], USAGE)?;
    if o.pos.len() < 2 {
        return Err(format!("the rules and at least one source are needed\n\n{USAGE}"));
    }
    let rules = rules(&o.pos[0])?;
    let mut sources = vec![];
    let mut funcs = vec![];
    let mut macros = vec![];
    for (i, path) in o.pos[1..].iter().enumerate() {
        let text = field::read_text(path)?;
        for l in text.lines() {
            if let Some(d) = l.trim_start().strip_prefix('#').and_then(|d| d.trim_start().strip_prefix("define ")) {
                macros.push(d.trim_start().chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>());
            }
        }
        let w = words(&text).map_err(|e| format!("{path}: {e}"))?;
        funcs.extend(functions(&w, i).map_err(|e| format!("{path}: {e}"))?);
        sources.push((field::name_of(path), w));
    }
    let mut lines = vec![];
    for r in &rules {
        let defs: Vec<&Func> = funcs.iter().filter(|f| f.name == r.handler).collect();
        let f = match defs.as_slice() {
            [f] => *f,
            [] => {
                lines.push(Line::new(verdict(&format!("Handler {}", r.handler), None, "it is not defined in these sources".into(), None, None, "", answer(false)), ""));
                continue;
            }
            _ => {
                lines.push(Line::open(&format!("Handler {}", r.handler), format!("it is defined {} times; which one is built is not worked out", defs.len())));
                continue;
            }
        };
        let vector = r.handler == "main" || r.handler.ends_with("_Handler") || r.handler.ends_with("_IRQHandler");
        // Named somewhere that is not its own definition.
        let uses = sources.iter().map(|(_, w)| w.iter().filter(|x| x.text == r.handler).count()).sum::<usize>();
        if !vector && uses <= defs.len() {
            lines.push(Line::open(&format!("Handler {} is run", r.handler), "nothing in these sources names it: it may never be called"));
        }
        // The handler's statements, with those of the functions it calls in their place.
        let mut all: Vec<Placed> = vec![];
        expand(f, Runs::Always, false, &funcs, &sources, &mut vec![], &mut all);
        let known = Known { funcs: &funcs, allow: &r.allow, macros: &macros, variables: sources.iter().flat_map(|(_, w)| variables(w)).collect() };
        let place = |s: &Placed| format!("{} line {}", sources[s.file].0, s.line);
        for (_, text, want, before) in &r.sets {
            let what = format!("{} sets {text}{}", r.handler, before.as_ref().map_or_else(String::new, |b| format!(" before {b}")));
            let limit = match before {
                None => all.len(),
                Some(b) => match all.iter().position(|s| s.words.iter().any(|t| t == b)) {
                    Some(i) => i,
                    None => {
                        lines.push(Line::open(&what, format!("{b} is not used in {}", r.handler)));
                        continue;
                    }
                },
            };
            let line = |found: String, note: String| Line::new(verdict(&what, None, found, None, None, "", answer(false)), note);
            let holds = |s: &Placed| s.words.windows(want.len()).any(|w| w == want.as_slice());
            let v = match all[..limit].iter().position(|s| &s.words == want && s.runs == Runs::Always) {
                Some(i) => {
                    // What the matched statement itself calls is what the rule names, and is not looked into again.
                    let own = all[i + 1..].iter().take_while(|s| s.depth > all[i].depth).count();
                    let rest = &all[i + 1 + own..];
                    // In a loop, what stands before it runs after it too.
                    let before_it = if all[i].looped { &all[..i] } else { &all[..0] };
                    let lost = before_it.iter().chain(rest).filter(|s| s.runs != Runs::Never).find_map(|s| harmless(want, s, &known).err().map(|why| (s, why)));
                    let mut later = rest.iter().filter(|s| s.runs != Runs::Never && overrides(want, &s.words));
                    match later.clone().find(|s| s.runs == Runs::Always).or_else(|| later.next()) {
                        Some(s) if s.runs == Runs::Always => line(place(&all[i]), format!("{} gives it another value afterwards", place(s))),
                        Some(s) => Line::open(&what, format!("{} may give it another value afterwards, under a condition", place(s))),
                        None => match lost {
                            Some((s, why)) => Line::open(&what, format!("{} {why}: whether it undoes this is not read", place(s))),
                            None => Line::open(&what, format!("{}: {NOT_PROVEN}", place(&all[i]))),
                        },
                    }
                }
                None => match all.iter().enumerate().filter(|(_, s)| holds(s)).min_by_key(|(_, s)| s.runs) {
                    Some((i, s)) if s.runs == Runs::Maybe && i < limit => Line::open(&what, format!("{}: it is under a condition, so it may be skipped", place(s))),
                    Some((_, s)) if s.runs == Runs::Never => line(place(s), "it never runs: it stands after a return or an endless loop".into()),
                    Some((_, s)) => line(place(s), "it stands only after that".into()),
                    None => line("not in the handler".into(), String::new()),
                },
            };
            lines.push(v);
        }
    }
    let out = Out { title: "Safe state".into(), head: vec![], facts: vec![("sources".into(), sources.iter().map(|s| s.0.clone()).collect::<Vec<_>>().join(", "))], lines, notes: vec!["the source is read as text: conditions of the preprocessor other than #if 0 and #if 1, function pointers and registers that act on another register (such as BSRR) are not worked out; the pins are not read on a board".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

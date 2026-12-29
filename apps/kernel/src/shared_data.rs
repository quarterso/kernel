//! Data that an interrupt and the rest of the program both use: `kernel-cli shared FILE-OR-FOLDER ... [--isr NAME] [--critical-enter NAMES --critical-exit NAMES] [--json]`.
//!
//! An interrupt is a function whose name ends in `_IRQHandler`, `_Handler`, `_ISR` or `_isr`, one written `ISR(vector)`, or one
//! named with `--isr`. What it calls, by name, runs in the interrupt too. Every variable declared at file level that is used
//! both there and elsewhere is listed with where. It FAILS when it is not `volatile` or `_Atomic` (the other side may keep an old
//! copy), or when the rest of the program reads-and-writes it (`x++`, `x += 1`) or it is wider than one access of a 32-bit core
//! (64-bit types, `double`, structures, arrays) outside a critical section. A critical section is the lines between a call that
//! turns interrupts off and the one that turns them on (`__disable_irq` / `__enable_irq`, `taskENTER_CRITICAL` /
//! `taskEXIT_CRITICAL`, `cli` / `sei`, `portENTER_CRITICAL` / `portEXIT_CRITICAL`, `noInterrupts` / `interrupts`, or yours).
//! Putting back a saved mask (`__set_PRIMASK`, `__set_BASEPRI`, `SREG =`) ends one too. `__enable_irq`, `sei` and `interrupts` turn
//! interrupts on however often they were turned off before. With an `ISR(vector)` in the files the chip is an 8-bit AVR, where
//! one access is one byte.
//! Not seen: use through a pointer, a function called through a pointer, a macro that hides a use, and how two interrupts of
//! different priority meet. A variable whose address is taken is Not checked. Exit 0 all pass, 3 one failed, 5 one not checked.

use std::collections::{BTreeMap, BTreeSet};

use quarter_report::Answer;

use crate::c_code::{self, Source};
use crate::complexity::{K, Tok};
use crate::field::{self, Line, Out, verdict};

pub const USAGE: &str = "kernel-cli shared FILE-OR-FOLDER ... [--isr NAME,NAME] [--critical-enter NAMES] [--critical-exit NAMES] [--json]\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

#[derive(Debug, Default, Clone)]
struct Global {
    at: String,
    volatile: bool,
    wide: Option<&'static str>,
    /// A type that no file given declares.
    unknown: Option<String>,
    /// Whether it is one byte, or atomic. None when its type does not say it.
    byte: Option<bool>,
}

/// What a type name stands for: `None` is one value of the processor's width or less.
type Types = BTreeMap<String, Option<&'static str>>;

const PLAIN: [&str; 23] = ["char", "short", "int", "long", "float", "unsigned", "signed", "bool", "_Bool", "void", "int8_t", "int16_t", "int32_t", "uint8_t", "uint16_t", "uint32_t", "size_t", "intptr_t", "uintptr_t", "sig_atomic_t", "TickType_t", "BaseType_t", "UBaseType_t"];
const QUALIFIERS: [&str; 8] = ["static", "volatile", "const", "_Atomic", "register", "__IO", "__IM", "extern"];

/// The width of a type from its words: `Err` names a word that is not known.
fn width(words: &[&str], types: &Types) -> Result<Option<&'static str>, String> {
    if words.iter().any(|w| matches!(*w, "uint64_t" | "int64_t" | "double")) || words.windows(2).any(|w| w == ["long", "long"]) {
        return Ok(Some("64 bits wide"));
    }
    if words.iter().any(|w| matches!(*w, "struct" | "union")) {
        return Ok(Some("a structure"));
    }
    if words.contains(&"enum") {
        return Ok(None);
    }
    for w in words.iter().filter(|w| !QUALIFIERS.contains(w)) {
        if let Some(x) = types.get(*w) {
            return Ok(*x);
        }
        if !PLAIN.contains(w) && !w.starts_with("atomic_") {
            return Err((*w).to_string());
        }
    }
    Ok(None)
}

/// Whether one value of a type is one byte, from its words. None for a name that hides it.
fn one_byte(words: &[&str]) -> Option<bool> {
    if words.iter().any(|w| matches!(*w, "char" | "int8_t" | "uint8_t" | "bool" | "_Bool" | "sig_atomic_t" | "_Atomic") || w.starts_with("atomic_")) {
        return Some(true);
    }
    let mut own = words.iter().filter(|w| !QUALIFIERS.contains(w)).peekable();
    (own.peek().is_some() && own.all(|w| PLAIN.contains(w) && !w.starts_with("TickType") && !w.ends_with("BaseType_t"))).then_some(false)
}

/// `typedef ... NAME;` of the files, so a structure behind a name is seen as one.
fn typedefs(stmts: &[Vec<&Tok>], types: &mut Types) {
    for s in stmts.iter().filter(|s| s.first().is_some_and(|t| t.text == "typedef")) {
        let (mut depth, mut pointer, mut array) = (0i32, false, false);
        let mut words: Vec<&str> = vec![];
        for t in &s[1..] {
            match t.text.as_str() {
                "{" => depth += 1,
                "}" => depth -= 1,
                "*" if depth == 0 => pointer = true,
                "[" if depth == 0 => array = true,
                _ if depth == 0 && t.kind == K::Ident && !array => words.push(t.text.as_str()),
                _ => {}
            }
        }
        let Some(name) = words.pop() else { continue };
        let wide = if array {
            Some("an array")
        } else if pointer {
            None
        } else {
            match width(&words, types) {
                Ok(w) => w,
                Err(_) => continue,
            }
        };
        types.insert(name.to_string(), wide);
    }
}

struct Use {
    var: String,
    func: String,
    at: String,
    write: bool,
    read_write: bool,
    guarded: bool,
    address: bool,
}

const KEYWORDS: [&str; 12] = ["return", "else", "case", "sizeof", "goto", "do", "if", "while", "for", "switch", "typedef", "break"];

/// The names one file-level statement declares, each with its facts. Functions, types and constants declare none.
fn declared(stmt: &[&Tok], file: &str, types: &Types) -> Vec<(String, Global)> {
    let has = |w: &str| stmt.iter().any(|t| t.text == w);
    if has("typedef") || has("extern") || stmt.first().is_some_and(|t| t.text == "using") {
        return vec![];
    }
    // The type's words come first; a brace of a struct body is skipped.
    let mut i = 0;
    if let Some(open) = stmt.iter().position(|t| t.text == "{") {
        let eq = stmt.iter().position(|t| t.text == "=");
        if eq.is_none_or(|e| open < e) {
            let mut d = 0;
            i = open;
            while i < stmt.len() {
                match stmt[i].text.as_str() {
                    "{" => d += 1,
                    "}" => d -= 1,
                    _ => {}
                }
                i += 1;
                if d == 0 {
                    break;
                }
            }
        }
    }
    // Split the declarators at top-level commas.
    let mut parts: Vec<Vec<&Tok>> = vec![vec![]];
    let mut d = 0i32;
    for t in &stmt[i..] {
        match t.text.as_str() {
            "(" | "[" | "{" => d += 1,
            ")" | "]" | "}" => d -= 1,
            "," if d == 0 => {
                parts.push(vec![]);
                continue;
            }
            _ => {}
        }
        parts.last_mut().expect("one").push(t);
    }
    let head: Vec<&str> = stmt.iter().take_while(|t| !matches!(t.text.as_str(), "=" | "[" | "(" | ",")).map(|t| t.text.as_str()).collect();
    let keeps = |w: &str| w == "volatile" || w == "__IO" || w == "__IM" || w == "_Atomic" || w == "sig_atomic_t" || w.starts_with("atomic_");
    let mut out = vec![];
    for p in &parts {
        let decl: Vec<&&Tok> = p.iter().take_while(|t| t.text != "=").collect();
        // A prototype: a name then "(" with no "*" before it.
        if let Some(k) = decl.iter().position(|t| t.text == "(") {
            if decl.get(k + 1).is_none_or(|t| t.text != "*") {
                continue;
            }
        }
        let array = decl.iter().any(|t| t.text == "[");
        let pointer = decl.iter().any(|t| t.text == "*");
        let name = decl.iter().take_while(|t| t.text != "[").filter(|t| t.kind == K::Ident).map(|t| t.text.as_str()).filter(|w| *w != "volatile" && *w != "const").last();
        let Some(name) = name else { continue };
        // `volatile uint8_t *p` is a pointer to volatile bytes: p itself is volatile only when the word stands after the
        // last `*`. A later name of one statement has its own stars, and the type's words from the first part.
        let volatile = match decl.iter().rposition(|t| t.text == "*") {
            Some(star) => decl[star..].iter().take_while(|t| t.text != ")").any(|t| keeps(&t.text)),
            None => head.iter().any(|w| keeps(w)),
        };
        // `int x` needs a type before the name; a lone word is a macro.
        if p.len() == stmt.len() && stmt.iter().filter(|t| t.kind == K::Ident).count() < 2 {
            continue;
        }
        let constant = head.contains(&"const") && (!pointer || decl.windows(2).any(|w| w[0].text == "*" && w[1].text == "const"));
        if constant {
            continue;
        }
        // The type is what stands before the first name. A structure written out here says so itself.
        let mut words: Vec<&str> = head.iter().copied().filter(|w| *w != "*").collect();
        words.pop();
        if stmt[..i.min(stmt.len())].iter().any(|t| t.text == "struct" || t.text == "union") {
            words.push("struct");
        }
        let (wide, unknown) = if array {
            (Some("an array"), None)
        } else if pointer {
            (None, None)
        } else {
            match width(&words, types) {
                Ok(w) => (w, None),
                Err(u) => (None, Some(u)),
            }
        };
        let byte = if pointer { Some(false) } else { one_byte(&words) };
        out.push((name.to_string(), Global { at: format!("{file}:{}", p[0].line), volatile, wide, unknown, byte }));
    }
    out
}

fn uses(s: &Source, func: &crate::complexity::Func, name: &str, globals: &BTreeMap<String, Global>, enter: &[String], exit: &[String]) -> Vec<Use> {
    let body = &s.lexed.toks[func.lo + 1..func.hi];
    // Names declared inside the function hide the global one: `type name` followed by `;`, `=`, `[` or `,`.
    let mut local = BTreeSet::new();
    for k in 1..body.len() {
        let p = &body[k - 1];
        let typed = (p.kind == K::Ident && !KEYWORDS.contains(&p.text.as_str())) || (p.text == "*" && k >= 2 && body[k - 2].kind == K::Ident && (k < 3 || matches!(body[k - 3].text.as_str(), ";" | "{" | "}")));
        if body[k].kind == K::Ident && typed && body.get(k + 1).is_some_and(|n| matches!(n.text.as_str(), ";" | "=" | "[" | ",")) {
            local.insert(body[k].text.as_str());
        }
    }
    let mut out = vec![];
    let mut depth = 0i32;
    let at = |i: usize| body.get(i).map_or("", |t| t.text.as_str());
    for (k, t) in body.iter().enumerate() {
        if t.kind != K::Ident {
            continue;
        }
        let called = body.get(k + 1).is_some_and(|n| n.text == "(");
        if called && enter.contains(&t.text) {
            depth += 1;
        } else if called && exit.contains(&t.text) {
            // These turn interrupts on at once. The others count how deep they are.
            depth = if matches!(t.text.as_str(), "__enable_irq" | "sei" | "interrupts") { 0 } else { (depth - 1).max(0) };
        }
        // Putting back a saved mask turns interrupts on again when they were on before: one section ends.
        let next = |i: usize| body.get(k + i).map_or("", |n| n.text.as_str());
        let restore = (called && matches!(t.text.as_str(), "__set_PRIMASK" | "__set_BASEPRI"))
            || (t.text == "SREG" && (next(1) == "=" && next(2) != "=" || next(1) == "|" && next(2) == "="));
        if restore {
            depth = (depth - 1).max(0);
        }
        let w = t.text.as_str();
        if !globals.contains_key(w) || local.contains(w) || (k > 0 && matches!(at(k - 1), "." | "->")) {
            continue;
        }
        // Skip over indices and members: `a[i].b = 1` writes a.
        let mut j = k + 1;
        loop {
            match at(j) {
                "[" => {
                    let mut d = 0;
                    while j < body.len() {
                        match at(j) {
                            "[" => d += 1,
                            "]" => d -= 1,
                            _ => {}
                        }
                        j += 1;
                        if d == 0 {
                            break;
                        }
                    }
                }
                "." => j += 2,
                _ => break,
            }
        }
        let (a, b, c) = (at(j), at(j + 1), at(j + 2));
        let op = |x: &str| matches!(x, "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^");
        let step = |x: &str, y: &str| (x == "+" && y == "+") || (x == "-" && y == "-");
        let after = step(a, b);
        let before = k >= 2 && step(at(k - 2), at(k - 1));
        let compound = (op(a) && b == "=") || (matches!(a, "<" | ">") && b == a && c == "=");
        let plain = a == "=" && b != "=";
        // `x = x - 1` reads it and writes it too: look for the name in what is assigned, to the end of the statement.
        let again = plain && {
            let mut d = 0i32;
            let mut found = false;
            for i in j + 1..body.len() {
                match at(i) {
                    "(" | "[" | "{" => d += 1,
                    ")" | "]" | "}" => d -= 1,
                    ";" | "," if d == 0 => break,
                    x => found |= x == w && !matches!(at(i - 1), "." | "->"),
                }
                if d < 0 {
                    break;
                }
            }
            found
        };
        let read_write = after || before || compound || again;
        let address = k > 0 && at(k - 1) == "&" && (k == 1 || matches!(at(k - 2), "(" | "," | "=" | "{" | ";" | "return"));
        out.push(Use { var: w.to_string(), func: name.to_string(), at: format!("{}:{}", s.name, t.line), write: plain || read_write, read_write, guarded: depth > 0, address });
    }
    out
}

fn names(o: &field::Opts, option: &str, built: &[&str]) -> Vec<String> {
    built.iter().map(|s| (*s).to_string()).chain(o.many(option).iter().flat_map(|l| l.split(',')).map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).collect()
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["isr", "critical-enter", "critical-exit"], &["json"], USAGE)?;
    if o.pos.is_empty() {
        return Err(format!("a file or a folder is needed\n\n{USAGE}"));
    }
    let enter = names(&o, "critical-enter", &["__disable_irq", "taskENTER_CRITICAL", "cli", "portENTER_CRITICAL", "noInterrupts"]);
    let exit = names(&o, "critical-exit", &["__enable_irq", "taskEXIT_CRITICAL", "sei", "portEXIT_CRITICAL", "interrupts"]);
    let named = names(&o, "isr", &[]);
    let src = c_code::read(&o.pos)?;
    let mut globals: BTreeMap<String, Global> = BTreeMap::new();
    let mut types = Types::new();
    // Twice, so a name made from a name of another file is found.
    for _ in 0..2 {
        for s in &src.files {
            typedefs(&c_code::top_statements(s), &mut types);
        }
    }
    for s in &src.files {
        for stmt in c_code::top_statements(s) {
            for (n, g) in declared(&stmt, &s.name, &types) {
                let e = globals.entry(n).or_insert_with(|| g.clone());
                e.volatile |= g.volatile;
                e.wide = e.wide.or(g.wide);
            }
        }
    }
    // Every function: its name, what it calls, and whether it is an interrupt.
    let mut funcs = vec![];
    for s in &src.files {
        for f in &s.parsed.funcs {
            let mut name = f.name.clone();
            let mut isr = false;
            if name == "ISR" {
                // `ISR(TIMER1_COMPA_vect) {`: the vector is the name.
                if let Some(v) = f.lo.checked_sub(2).and_then(|i| s.lexed.toks.get(i)) {
                    name = format!("ISR({})", v.text);
                    isr = true;
                }
            }
            isr |= ["_IRQHandler", "_Handler", "_ISR", "_isr"].iter().any(|e| name.ends_with(e)) || named.contains(&name);
            let body = &s.lexed.toks[f.lo + 1..f.hi];
            let calls: BTreeSet<String> = body.windows(2).filter(|w| w[0].kind == K::Ident && w[1].text == "(").map(|w| w[0].text.clone()).collect();
            funcs.push((s, f, name, calls, isr));
        }
    }
    for n in &named {
        if !funcs.iter().any(|f| &f.2 == n) {
            return Err(format!("--isr {n}: there is no function of that name in the files given"));
        }
    }
    let mut in_isr: BTreeSet<String> = funcs.iter().filter(|f| f.4).map(|f| f.2.clone()).collect();
    loop {
        let called: Vec<String> = funcs.iter().filter(|f| in_isr.contains(&f.2)).flat_map(|f| f.3.iter()).filter(|c| funcs.iter().any(|g| &g.2 == *c) && !in_isr.contains(*c)).cloned().collect();
        if called.is_empty() {
            break;
        }
        in_isr.extend(called);
    }
    // A function called by both sides runs on both.
    let mut in_main: BTreeSet<String> = funcs.iter().filter(|f| !in_isr.contains(&f.2)).map(|f| f.2.clone()).collect();
    loop {
        let called: Vec<String> = funcs.iter().filter(|f| in_main.contains(&f.2)).flat_map(|f| f.3.iter()).filter(|c| funcs.iter().any(|g| &g.2 == *c && !g.4) && !in_main.contains(*c)).cloned().collect();
        if called.is_empty() {
            break;
        }
        in_main.extend(called);
    }
    // A function that nothing in the files calls, a callback, or one whose address is passed on may be run by an interrupt
    // handler that is not here (HAL_GPIO_EXTI_Callback), so what it shares is not passed.
    let called: BTreeSet<&String> = funcs.iter().flat_map(|f| f.3.iter()).collect();
    let passed: BTreeSet<&str> = src.files.iter().flat_map(|s| s.lexed.toks.windows(2).filter(|w| w[0].kind == K::Ident && matches!(w[1].text.as_str(), "," | ")" | ";" | "}")).map(|w| w[0].text.as_str())).collect();
    let mut maybe: BTreeSet<String> = funcs
        .iter()
        .filter(|f| !in_isr.contains(&f.2) && !["main", "setup", "loop"].contains(&f.2.as_str()))
        .filter(|f| !called.contains(&f.2) || passed.contains(f.2.as_str()) || ["Callback", "callback", "_cb"].iter().any(|e| f.2.ends_with(e)))
        .map(|f| f.2.clone())
        .collect();
    loop {
        let more: Vec<String> = funcs.iter().filter(|f| maybe.contains(&f.2)).flat_map(|f| f.3.iter()).filter(|c| funcs.iter().any(|g| &g.2 == *c) && !maybe.contains(*c) && !in_isr.contains(*c)).cloned().collect();
        if more.is_empty() {
            break;
        }
        maybe.extend(more);
    }
    let all: Vec<Use> = funcs.iter().flat_map(|(s, f, name, ..)| uses(s, f, name, &globals, &enter, &exit)).collect();
    let mut lines: Vec<Line> = src.problems.iter().map(|p| Line::open("File", p.clone())).collect();
    let handlers: Vec<&str> = funcs.iter().filter(|f| f.4).map(|f| f.2.as_str()).collect();
    if handlers.is_empty() {
        lines.push(Line::open("Interrupts", "no function was taken as an interrupt handler: name them with --isr"));
    }
    let mut shared = 0;
    let avr = funcs.iter().any(|f| f.2.starts_with("ISR("));
    for (name, g) in &globals {
        let isr: Vec<&Use> = all.iter().filter(|u| &u.var == name && in_isr.contains(&u.func)).collect();
        let main: Vec<&Use> = all.iter().filter(|u| &u.var == name && in_main.contains(&u.func)).collect();
        if isr.is_empty() || main.is_empty() || !isr.iter().chain(&main).any(|u| u.write) {
            let every: Vec<&Use> = all.iter().filter(|u| &u.var == name).collect();
            let odd: BTreeSet<&str> = every.iter().filter(|u| maybe.contains(&u.func)).map(|u| u.func.as_str()).collect();
            let users: BTreeSet<&str> = every.iter().map(|u| u.func.as_str()).collect();
            if !odd.is_empty() && users.len() > 1 && every.iter().any(|u| u.write) {
                let who = odd.into_iter().collect::<Vec<_>>().join(", ");
                lines.push(Line::open(&format!("Variable {name} ({})", g.at), format!("{who} may be run by an interrupt that is not in these files: if it is, name it with --isr")));
            }
            continue;
        }
        shared += 1;
        let place = |v: &[&Use]| v.iter().map(|u| format!("{} {} {}", u.func, if u.write { "writes" } else { "reads" }, u.at)).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(", ");
        let mut wrong = vec![];
        if !g.volatile {
            wrong.push("it is not volatile or _Atomic".to_string());
        }
        for u in main.iter().filter(|u| !u.guarded && u.read_write) {
            wrong.push(format!("{} reads and writes it with interrupts on ({})", u.func, u.at));
        }
        if let Some(w) = g.wide {
            // Only a case where one side writes can tear.
            for u in main.iter().filter(|u| !u.guarded && (u.write || isr.iter().any(|i| i.write))) {
                wrong.push(format!("it is {w} and {} uses it with interrupts on ({})", u.func, u.at));
            }
        }
        // An AVR reads and writes one byte at a time: an interrupt can come between the two halves of an `int`.
        let mut halves = None;
        if avr && g.wide.is_none() && g.byte != Some(true) {
            for u in main.iter().filter(|u| !u.guarded && (u.write || isr.iter().any(|i| i.write))) {
                if g.byte == Some(false) {
                    wrong.push(format!("it is wider than one byte, which is one access of an AVR, and {} uses it with interrupts on ({})", u.func, u.at));
                } else {
                    halves = Some(format!("whether it is one byte, which is one access of an AVR, is not known, and {} uses it with interrupts on ({})", u.func, u.at));
                }
            }
        }
        wrong.dedup();
        let what = format!("Variable {name} ({})", g.at);
        let found = format!("interrupt: {}; rest: {}", place(&isr), place(&main));
        let ans = if !wrong.is_empty() {
            Answer::Crossed
        } else if let Some(t) = &g.unknown {
            Answer::NotChecked(format!("its type {t} is not declared in the files given, so its width is not known"))
        } else if isr.iter().chain(&main).any(|u| u.address) {
            Answer::NotChecked("its address is taken, so it may be used through a pointer".into())
        } else if let Some(why) = halves {
            Answer::NotChecked(why)
        } else {
            Answer::Held
        };
        lines.push(Line::new(verdict(&what, None, found, None, None, "", ans), wrong.join("; ")));
    }
    let mut out = Out {
        title: "Data shared between interrupts and the rest".into(),
        head: vec![],
        facts: vec![
            ("Files".into(), src.files.len().to_string()),
            ("Interrupt handlers".into(), if handlers.is_empty() { "none".into() } else { handlers.join(", ") }),
            ("Variables at file level".into(), globals.len().to_string()),
            ("Used on both sides and written".into(), shared.to_string()),
        ],
        lines,
        notes: vec!["Names are matched as text: a use through a pointer or inside a macro is not seen, and two interrupts of different priority are not held against each other.".into()],
        differs: false,
    };
    if out.lines.is_empty() {
        out.head.push("No variable is used on both sides and written.".into());
    }
    Ok(field::finish_with(&out, o.flag("json"), vec![]))
}

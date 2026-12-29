//! A linker script against the map: `kernel-cli link-check SCRIPT.ld --map MAP [--min-free FLASH=4KiB] [--json]`.
//!
//! What is read of the script (GNU ld syntax; comments `/* */` are dropped):
//! - `MEMORY { NAME (attributes) : ORIGIN = expr, LENGTH = expr }`, one memory on each line. An expression is a number (decimal,
//!   `0x` hex, with `K` or `M` as 1024 and 1024 x 1024), `ORIGIN(name)` or `LENGTH(name)` of an earlier memory, `+`, `-`, `*` and
//!   parentheses (at most 200 inside each other). Anything else (a symbol, `/`, a shift, a function) cannot be evaluated here: that memory is Not checked, with its
//!   line, and checks that need it say so. Nothing is ever skipped quietly.
//! - `SECTIONS { name : { ... } > MEMORY AT> MEMORY }`: only the memory that each output section is sent to (and the memory of its
//!   load address after `AT>`). The script's own location counter is not evaluated: the addresses come from the map.
//! - `OVERLAY`, `REGION_ALIAS` and `INCLUDE` are not read. Each one found is a line of its own, Not checked.
//!
//! The map (GNU ld or LLVM lld, as `kernel-cli size` reads it) gives where each output section really went. Checks:
//! 1. memories that overlap each other;
//! 2. the memories of the map are those of the script (a map from another script, or from before an edit, fails);
//! 3. each output section lies inside the memory the script sends it to, and its load address inside the `AT>` memory;
//! 4. each section of the map with a size lies inside some memory (sections at address 0 that are not loaded, such as `.debug_*`,
//!    `.comment`, `.ARM.attributes`, `.stab*`, `.note*`, `.gnu.*`, `.symtab`, `.strtab` and `.shstrtab`, are not counted);
//! 5. with `--min-free NAME=SIZE`: the free space of a memory.
//! Free space is shown for every memory: the end of the last section that lies in it (by its address, or by its load address when
//! the script says `AT> NAME`) less its start, so gaps count as used, as `ld --print-memory-usage` counts.
//! When the map stores a section in a memory and the script has no `AT>` for it, `--min-free` is Not checked if that section would decide it.
//! A section in the script
//! that the map does not have once is Not checked. A map of GNU ld that lacks its line `OUTPUT(...)` was cut off, so checks 4 and 5 do
//! not pass on it. A script with no `MEMORY` is refused: there is nothing to check against.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::collections::BTreeMap;

use quarter_elf_size as es;

use crate::budget;
use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli link-check SCRIPT.ld --map MAP [--min-free NAME=SIZE ...] [--json]\n\n  SCRIPT     the GNU ld linker script (MEMORY and SECTIONS are read; one memory on each line)\n  --map      the map that the linker wrote with it (GNU ld or LLVM lld)\n  --min-free the least free space a memory must keep, such as FLASH=4KiB (B, KiB, MiB, kB, MB); it can be given more than once\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

const MAX_TOKENS: usize = 2_000_000;

/// The most brackets inside each other in one expression: each is a call inside a call, and the stack has an end.
const DEEPEST: usize = 200;

struct Tok {
    text: String,
    line: usize,
}

fn line_of(src: &[u8], pos: usize) -> usize {
    1 + src[..pos.min(src.len())].iter().filter(|b| **b == b'\n').count()
}

/// The script with every `/* */` comment blanked out and every line break kept.
fn strip_comments(src: &str) -> Result<String, String> {
    let mut v = src.as_bytes().to_vec();
    let mut i = 0;
    while i < v.len() {
        if v[i] == b'/' && v.get(i + 1) == Some(&b'*') {
            let start = i;
            let mut j = i + 2;
            loop {
                if j + 1 >= v.len() {
                    return Err(format!("line {}: a comment is not closed. The file may be cut off", line_of(src.as_bytes(), start)));
                }
                if v[j] == b'*' && v[j + 1] == b'/' {
                    j += 2;
                    break;
                }
                j += 1;
            }
            for byte in &mut v[start..j] {
                if *byte != b'\n' {
                    *byte = b' ';
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    String::from_utf8(v).map_err(|_| "the script is not text".to_string())
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '$')
}

fn tokens(s: &str) -> Result<Vec<Tok>, String> {
    let (mut out, mut line) = (vec![], 1usize);
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else if is_word_char(c) {
            let st = i;
            while i < b.len() && is_word_char(b[i]) {
                i += 1;
            }
            out.push(Tok { text: b[st..i].iter().collect(), line });
        } else if c == '"' {
            let st = i;
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\n' {
                    line += 1;
                }
                i += 1;
            }
            i = (i + 1).min(b.len());
            out.push(Tok { text: b[st..i].iter().collect(), line });
        } else {
            out.push(Tok { text: c.to_string(), line });
            i += 1;
        }
        if out.len() > MAX_TOKENS {
            return Err("the script has more than 2 million words: it is not read".into());
        }
    }
    let mut depth = 0i64;
    for t in &out {
        match t.text.as_str() {
            "{" => depth += 1,
            "}" => {
                depth -= 1;
                if depth < 0 {
                    return Err(format!("line {}: a }} with no {{ before it", t.line));
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return Err("the braces do not match: the script may be cut off".into());
    }
    Ok(out)
}

/// The tokens between the braces that follow `word` at the top level, and the index of its closing brace.
fn block<'a>(toks: &'a [Tok], word: &str) -> Result<Option<&'a [Tok]>, String> {
    let (mut depth, mut found): (i64, Option<&[Tok]>) = (0, None);
    let mut i = 0;
    while i < toks.len() {
        match toks[i].text.as_str() {
            "{" => depth += 1,
            "}" => depth -= 1,
            w if depth == 0 && w == word && toks.get(i + 1).is_some_and(|t| t.text == "{") => {
                let mut d = 0i64;
                let mut j = i + 1;
                while j < toks.len() {
                    match toks[j].text.as_str() {
                        "{" => d += 1,
                        "}" => {
                            d -= 1;
                            if d == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                if found.is_some() {
                    return Err(format!("line {}: {word} is there twice. A script has one {word}", toks[i].line));
                }
                found = Some(&toks[i + 2..j.min(toks.len())]);
            }
            _ => {}
        }
        i += 1;
    }
    Ok(found)
}

struct Mem {
    name: String,
    line: usize,
    /// (origin, length), or why the line cannot be evaluated here.
    span: Result<(u64, u64), String>,
}

fn number(w: &str) -> Option<i128> {
    let (digits, mult): (&str, i128) = match w.strip_suffix(['K', 'k']) {
        Some(d) => (d, 1 << 10),
        None => match w.strip_suffix(['M', 'm']) {
            Some(d) => (d, 1 << 20),
            None => (w, 1),
        },
    };
    let v = if let Some(h) = digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
        if h.is_empty() || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        i128::from_str_radix(h, 16).ok()?
    } else {
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<i128>().ok()?
    };
    v.checked_mul(mult)
}

struct Ev<'a> {
    t: &'a [Tok],
    i: usize,
    /// How many brackets are open around this place.
    depth: usize,
    known: &'a BTreeMap<String, (u64, u64)>,
    failed: &'a [String],
}

impl<'a> Ev<'a> {
    fn peek(&self) -> Option<&'a str> {
        let t: &'a [Tok] = self.t;
        t.get(self.i).map(|x| x.text.as_str())
    }
    fn expr(&mut self) -> Result<i128, String> {
        let mut v = self.term()?;
        while let Some(op) = self.peek() {
            if op != "+" && op != "-" {
                break;
            }
            self.i += 1;
            let r = self.term()?;
            v = if op == "+" { v.checked_add(r) } else { v.checked_sub(r) }.ok_or_else(|| "the number is too large".to_string())?;
        }
        Ok(v)
    }
    fn term(&mut self) -> Result<i128, String> {
        let mut v = self.factor()?;
        while self.peek() == Some("*") {
            self.i += 1;
            let r = self.factor()?;
            v = v.checked_mul(r).ok_or_else(|| "the number is too large".to_string())?;
        }
        Ok(v)
    }
    fn factor(&mut self) -> Result<i128, String> {
        let Some(w) = self.peek() else { return Err("the expression ends too soon".into()) };
        self.i += 1;
        if w == "(" {
            self.depth += 1;
            if self.depth > DEEPEST {
                return Err(format!("more than {DEEPEST} brackets stand inside each other"));
            }
            let v = self.expr()?;
            self.depth -= 1;
            if self.peek() != Some(")") {
                return Err("a ) is missing".into());
            }
            self.i += 1;
            return Ok(v);
        }
        if w == "ORIGIN" || w == "LENGTH" {
            let (open, name, close) = (self.peek(), self.t.get(self.i + 1).map(|x| x.text.as_str()), self.t.get(self.i + 2).map(|x| x.text.as_str()));
            let (Some("("), Some(name), Some(")")) = (open, name, close) else { return Err(format!("{w} needs a memory name in brackets")) };
            self.i += 3;
            if self.failed.iter().any(|f| f == name) {
                return Err(format!("{w}({name}) needs the memory {name}, which is not evaluated here"));
            }
            let Some((o, l)) = self.known.get(name) else { return Err(format!("{w}({name}): {name} is not a memory defined before this line")) };
            return Ok(i128::from(if w == "ORIGIN" { *o } else { *l }));
        }
        if w.starts_with(|c: char| c.is_ascii_digit()) {
            return number(w).ok_or_else(|| format!("\"{w}\" is not a number that is read here"));
        }
        if w.starts_with(is_word_char) {
            return Err(format!("{w} is a symbol or a function of the script: it is not evaluated here"));
        }
        Err(format!("the sign {w} is not evaluated here"))
    }
}

fn evaluate(toks: &[Tok], known: &BTreeMap<String, (u64, u64)>, failed: &[String]) -> Result<u64, String> {
    let mut ev = Ev { t: toks, i: 0, depth: 0, known, failed };
    let v = ev.expr()?;
    if let Some(rest) = ev.peek() {
        return Err(format!("{rest} follows the expression, and is not evaluated here"));
    }
    u64::try_from(v).map_err(|_| "the value is below zero or above 64 bits".to_string())
}

/// The memories of the MEMORY block, one on each line.
fn memories(body: &[Tok]) -> Result<Vec<Mem>, String> {
    let mut out: Vec<Mem> = vec![];
    let mut known: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut failed: Vec<String> = vec![];
    let mut at = 0;
    while at < body.len() {
        let line = body[at].line;
        let mut end = at;
        while end < body.len() && body[end].line == line {
            end += 1;
        }
        let g = &body[at..end];
        at = end;
        let bad = |why: &str| format!("line {line}: {why}. Write each memory on one line: NAME (rx) : ORIGIN = 0x08000000, LENGTH = 512K");
        let name = g[0].text.as_str();
        if !name.starts_with(is_word_char) || name.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(bad(&format!("\"{name}\" is not a memory name")));
        }
        let mut i = 1;
        if g.get(i).is_some_and(|t| t.text == "(") {
            while i < g.len() && g[i].text != ")" {
                i += 1;
            }
            i += 1;
        }
        if g.get(i).is_none_or(|t| t.text != ":") {
            return Err(bad("there is no : after the name"));
        }
        i += 1;
        // Two parts, cut at the comma that is not inside brackets.
        let (mut depth, mut cuts) = (0i64, vec![]);
        for (k, t) in g.iter().enumerate().skip(i) {
            match t.text.as_str() {
                "(" => depth += 1,
                ")" => depth -= 1,
                "," if depth == 0 => cuts.push(k),
                _ => {}
            }
        }
        if cuts.len() != 1 {
            return Err(bad("a memory needs ORIGIN and LENGTH, with one comma between them"));
        }
        let (a, b) = (&g[i..cuts[0]], &g[cuts[0] + 1..]);
        let (mut origin, mut length): (Option<&[Tok]>, Option<&[Tok]>) = (None, None);
        for part in [a, b] {
            let kw = part.first().map(|t| t.text.to_lowercase()).unwrap_or_default();
            if part.get(1).is_none_or(|t| t.text != "=") || part.len() < 3 {
                return Err(bad("expected ORIGIN = value or LENGTH = value"));
            }
            match kw.as_str() {
                "origin" | "org" | "o" if origin.is_none() => origin = Some(&part[2..]),
                "length" | "len" | "l" if length.is_none() => length = Some(&part[2..]),
                _ => return Err(bad("expected one ORIGIN = value and one LENGTH = value")),
            }
        }
        let (Some(o), Some(l)) = (origin, length) else { return Err(bad("a memory needs ORIGIN and LENGTH")) };
        if out.iter().any(|m| m.name == name) {
            return Err(bad(&format!("the memory {name} is there twice")));
        }
        let span = evaluate(o, &known, &failed).map_err(|e| format!("ORIGIN: {e}")).and_then(|origin| evaluate(l, &known, &failed).map_err(|e| format!("LENGTH: {e}")).map(|length| (origin, length)));
        match &span {
            Ok((origin, length)) => {
                if *length == 0 {
                    return Err(bad(&format!("the memory {name} has length 0")));
                }
                if u128::from(*origin) + u128::from(*length) > 1u128 << 64 {
                    return Err(bad(&format!("the memory {name} runs past the 64-bit addresses")));
                }
                known.insert(name.to_string(), (*origin, *length));
            }
            Err(_) => failed.push(name.to_string()),
        }
        out.push(Mem { name: name.to_string(), line, span });
    }
    Ok(out)
}

struct Placed {
    name: String,
    line: usize,
    vma: Option<String>,
    lma: Option<String>,
    at_expr: bool,
}

/// The output sections of the SECTIONS block, and what could not be read in it.
fn placements(body: &[Tok]) -> (Vec<Placed>, Vec<(usize, String)>) {
    let (mut out, mut unread) = (vec![], vec![]);
    let (mut i, mut start) = (0usize, 0usize);
    while i < body.len() {
        match body[i].text.as_str() {
            "INCLUDE" => {
                i += 2;
                start = i;
            }
            ";" => {
                i += 1;
                start = i;
            }
            "{" => {
                let header = &body[start.min(i)..i];
                let mut d = 0i64;
                let mut j = i;
                while j < body.len() {
                    match body[j].text.as_str() {
                        "{" => d += 1,
                        "}" => {
                            d -= 1;
                            if d == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                let (mut vma, mut lma) = (None, None);
                let mut k = j + 1;
                loop {
                    let here = body.get(k).map(|t| t.text.as_str());
                    let next = body.get(k + 1).map(|t| t.text.as_str());
                    match (here, next) {
                        (Some(">"), Some(r)) => {
                            vma = Some(r.to_string());
                            k += 2;
                        }
                        (Some("AT"), Some(">")) => {
                            lma = body.get(k + 2).map(|t| t.text.clone());
                            k += 3;
                        }
                        (Some(":"), Some(_)) => k += 2,
                        (Some("="), Some(n)) => {
                            k += 2;
                            if n == "(" {
                                while k < body.len() && body[k - 1].text != ")" {
                                    k += 1;
                                }
                            }
                        }
                        _ => break,
                    }
                }
                let first = header.first().map(|t| t.text.as_str()).unwrap_or("");
                if first == "OVERLAY" || first == "/" {
                    // Said by the scan of the whole script, or a /DISCARD/ block that keeps nothing.
                } else if header.iter().any(|t| t.text == ":") && first.starts_with(is_word_char) {
                    let at_expr = header.windows(2).any(|w| w[0].text == "AT" && w[1].text == "(");
                    out.push(Placed { name: first.to_string(), line: header[0].line, vma, lma, at_expr });
                } else {
                    unread.push((body[i].line, "A block that is not an output section".to_string()));
                }
                i = k;
                start = k;
            }
            _ => i += 1,
        }
    }
    (out, unread)
}

fn hex(v: u128) -> String {
    format!("0x{v:08x}")
}

fn skipped_at_zero(name: &str) -> bool {
    [".debug", ".comment", ".ARM.attributes", ".stab", ".note", ".riscv.attributes", ".gnu.", ".symtab", ".strtab", ".shstrtab"].iter().any(|p| name.starts_with(p))
}

/// Sections that take room when the program runs and hold no bytes in the file, known by their usual names.
fn holds_nothing(name: &str) -> bool {
    ["bss", "noinit", "stack", "heap"].iter().any(|w| name.to_ascii_lowercase().contains(w))
}

fn size_text(s: &str) -> Result<u64, String> {
    let (n, u) = field::num_unit(s);
    let factor: i128 = match u.as_str() {
        "B" => 1,
        "KiB" => 1024,
        "MiB" => 1_048_576,
        "kB" => 1000,
        "MB" => 1_000_000,
        "" => return Err(format!("\"{s}\" has no unit: write B, KiB, MiB, kB or MB")),
        _ => return Err(format!("\"{s}\": the unit {u} is not one of B, KiB, MiB, kB, MB")),
    };
    if n.is_empty() {
        return Err(format!("\"{s}\" is not a size"));
    }
    let milli = field::fixed(&n, 3).map_err(|e| format!("\"{s}\": {e}"))?;
    let total = milli.checked_mul(factor).ok_or_else(|| format!("\"{s}\" is too large"))?;
    if total < 0 || total % 1000 != 0 {
        return Err(format!("\"{s}\" is not a whole number of bytes above or at zero"));
    }
    u64::try_from(total / 1000).map_err(|_| format!("\"{s}\" is too large"))
}

/// GNU ld writes `OUTPUT(name format)` once, behind the sections of the script. A map without it was cut, and sections are missing.
fn has_end(map_path: &str) -> Result<bool, String> {
    let bytes = std::fs::read(map_path).map_err(|e| format!("{map_path} cannot be read: {e}"))?;
    Ok(String::from_utf8_lossy(&bytes).lines().any(|l| l.starts_with("OUTPUT(")))
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["map", "min-free"], &["json"], USAGE)?;
    let file = &o.files(1, USAGE)?[0];
    let name = field::name_of(file);
    let map_path = o.need("map", USAGE)?;
    let mut min_free: Vec<(String, u64)> = vec![];
    for m in o.many("min-free") {
        let (n, s) = m.split_once('=').ok_or_else(|| format!("--min-free {m}: write NAME=SIZE, such as FLASH=4KiB"))?;
        if min_free.iter().any(|(x, _)| x == n) {
            return Err(format!("--min-free {n} is given twice"));
        }
        min_free.push((n.to_string(), size_text(s).map_err(|e| format!("--min-free {n}: {e}"))?));
    }
    let src = field::read_text(file)?;
    let clean = strip_comments(&src).map_err(|e| format!("{name}: {e}"))?;
    let toks = tokens(&clean).map_err(|e| format!("{name}: {e}"))?;
    let mem_body = block(&toks, "MEMORY").map_err(|e| format!("{name}: {e}"))?.ok_or_else(|| format!("{name} has no MEMORY command, so there are no memories to check against"))?;
    let mems = memories(mem_body).map_err(|e| format!("{name}: {e}"))?;
    if mems.is_empty() {
        return Err(format!("{name}: the MEMORY command is empty"));
    }
    for (n, _) in &min_free {
        if !mems.iter().any(|m| &m.name == n) {
            return Err(format!("--min-free {n}: the script has no memory {n}"));
        }
    }
    let sections_body = block(&toks, "SECTIONS").map_err(|e| format!("{name}: {e}"))?;
    let (placed, mut unread) = sections_body.map_or((vec![], vec![]), placements);
    for t in &toks {
        if matches!(t.text.as_str(), "OVERLAY" | "REGION_ALIAS" | "INCLUDE") {
            unread.push((t.line, t.text.clone()));
        }
    }
    let map = es::Map::open(std::path::Path::new(map_path))?;
    let cut = map.linker == es::Linker::Gnu && !has_end(map_path)?;

    let mut lines: Vec<Line> = vec![];
    let mut facts: Vec<(String, String)> = vec![];
    let ok: Vec<(&Mem, u64, u64)> = mems.iter().filter_map(|m| m.span.as_ref().ok().map(|(o, l)| (m, *o, *l))).collect();
    let region_of = |n: &str| ok.iter().find(|r| r.0.name == n).map(|r| (r.1, r.2));
    for m in &mems {
        if let Err(why) = &m.span {
            lines.push(Line::open(&format!("Memory {}", m.name), format!("line {}: {why}", m.line)));
        }
    }
    for (line, what) in &unread {
        lines.push(Line::open(&format!("{what} at line {line}"), "this statement is not read, so what it does is not checked"));
    }

    // 1. Memories that overlap.
    let mut overlaps = 0;
    for (a, b) in (0..ok.len()).flat_map(|i| (i + 1..ok.len()).map(move |j| (i, j))) {
        let (x, y) = (&ok[a], &ok[b]);
        let (xe, ye) = (u128::from(x.1) + u128::from(x.2), u128::from(y.1) + u128::from(y.2));
        if u128::from(x.1) < ye && u128::from(y.1) < xe {
            overlaps += 1;
            let (from, to) = (u128::from(x.1).max(u128::from(y.1)), xe.min(ye));
            let v = verdict(&format!("Memories {} and {}", x.0.name, y.0.name), Some((to - from) as f64), format!("overlap by {} B, from {} to {}", to - from, hex(from), hex(to)), None, Some(0.), "B", answer(false));
            lines.push(Line::new(v, "two memories of the script share addresses"));
        }
    }
    if ok.len() < mems.len() {
        lines.push(Line::open("Overlap of memories", "a memory was not evaluated, so overlaps with it are not checked"));
    }
    if overlaps == 0 && ok.len() >= 2 {
        lines.push(Line::new(verdict("Memories do not overlap", Some(0.), format!("{} memories compared", ok.len()), None, Some(0.), "B", answer(true)), ""));
    }

    // 2. The map is the map of this script.
    if map.regions.is_empty() {
        lines.push(Line::open("Memories of the map against the script", "the map lists no memories (LLVM lld writes none), so it cannot be compared with the script"));
    } else {
        for (m, o, l) in &ok {
            let found = match map.regions.iter().find(|r| r.name == m.name) {
                None => (false, format!("the map has no memory {}", m.name)),
                Some(r) if r.origin == *o && r.length == *l => (true, format!("{} + {} B, as in the script", hex(u128::from(*o)), l)),
                Some(r) => (false, format!("the script says {} + {} B, the map says {} + {} B", hex(u128::from(*o)), l, hex(u128::from(r.origin)), r.length)),
            };
            let note = if found.0 { String::new() } else { "the map was made by another script, or before an edit of this one".to_string() };
            lines.push(Line::new(verdict(&format!("Memory {} in the map", m.name), None, found.1, None, None, "", answer(found.0)), note));
        }
        for r in &map.regions {
            if !mems.iter().any(|m| m.name == r.name) {
                lines.push(Line::new(verdict(&format!("Memory {} in the map", r.name), None, "the script has no such memory".into(), None, None, "", answer(false)), "the map was made by another script, or before an edit of this one"));
            }
        }
    }

    // 3. Each output section of the script, where the map put it.
    for p in &placed {
        let hits: Vec<&es::OutSection> = map.sections.iter().filter(|s| s.name == p.name).collect();
        let what = format!("Section {}", p.name);
        let Some(vma) = &p.vma else {
            lines.push(Line::open(&what, format!("line {}: the script gives it no memory (> NAME): it goes to the default memory, which is not resolved here", p.line)));
            continue;
        };
        let sec = match hits.as_slice() {
            [one] => *one,
            [] => {
                lines.push(Line::open(&what, format!("line {}: the map has no section of this name", p.line)));
                continue;
            }
            more => {
                lines.push(Line::open(&what, format!("line {}: the map has {} sections of this name, and which one is meant is not guessed", p.line, more.len())));
                continue;
            }
        };
        let mut jobs: Vec<(String, &str, u128)> = vec![(format!("{what} in {vma}"), vma.as_str(), u128::from(sec.address))];
        if let Some(l) = &p.lma {
            jobs.push((format!("{what} load address in {l}"), l.as_str(), u128::from(sec.load.unwrap_or(sec.address))));
        } else if p.at_expr {
            lines.push(Line::open(&format!("{what} load address"), format!("line {}: the script gives it an AT(...) address, which is not evaluated here", p.line)));
        }
        for (title, region, start) in jobs {
            if !mems.iter().any(|m| m.name == region) {
                lines.push(Line::new(verdict(&title, None, format!("the script has no memory {region}"), None, None, "", answer(false)), "the section is sent to a memory that MEMORY does not define"));
                continue;
            }
            let Some((ro, rl)) = region_of(region) else {
                lines.push(Line::open(&title, format!("the memory {region} was not evaluated")));
                continue;
            };
            let (rs, re) = (u128::from(ro), u128::from(ro) + u128::from(rl));
            let end = start + u128::from(sec.size);
            let found = format!("{} + {} B", hex(start), sec.size);
            let (ok_here, note) = if start < rs || start > re || (start == re && sec.size > 0) {
                (false, format!("it starts at {} outside {region} ({} to {})", hex(start), hex(rs), hex(re)))
            } else if end > re {
                (false, format!("it ends {} B past the end of {region}", end - re))
            } else if end == re {
                (true, format!("it ends exactly at the end of {region}"))
            } else {
                (true, format!("{} B left below the end of {region}", re - end))
            };
            lines.push(Line::new(verdict(&title, Some(end as f64), found, None, Some(re as f64), "", answer(ok_here)), note));
        }
    }

    // 4. Every section of the map lies in a memory.
    let counted = |s: &&es::OutSection| s.size > 0 && !(s.address == 0 && skipped_at_zero(&s.name));
    let with_size = map.sections.iter().filter(counted).count();
    if with_size == 0 {
        lines.push(Line::open("Every section of the map is in a memory", "the map has no section with a size: it may be cut off, or of no program"));
    } else if ok.len() == mems.len() {
        let mut outside = 0;
        for s in map.sections.iter().filter(counted) {
            for (title, start) in [("", u128::from(s.address)), (" load address", u128::from(s.load.unwrap_or(s.address)))] {
                if title == " load address" && s.load.is_none_or(|l| l == s.address) {
                    continue;
                }
                let end = start + u128::from(s.size);
                if !ok.iter().any(|r| start >= u128::from(r.1) && end <= u128::from(r.1) + u128::from(r.2)) {
                    outside += 1;
                    lines.push(Line::new(verdict(&format!("Section {}{title} is in a memory", s.name), None, format!("{} + {} B", hex(start), s.size), None, None, "", answer(false)), "no memory of the script holds all of it"));
                }
            }
        }
        if outside == 0 && cut {
            lines.push(Line::open("Every section of the map is in a memory", format!("the map has no line OUTPUT(...), which GNU ld writes behind the sections, so it may be cut off. The {with_size} sections that it has are in a memory")));
        } else if outside == 0 {
            lines.push(Line::new(verdict("Every section of the map is in a memory", Some(0.), format!("{with_size} sections with a size"), None, Some(0.), "", answer(true)), ""));
        }
    } else {
        lines.push(Line::open("Every section of the map is in a memory", "a memory was not evaluated, so a section may lie in it"));
    }

    // 5. Free space.
    for (m, o, l) in &ok {
        let (rs, re) = (u128::from(*o), u128::from(*o) + u128::from(*l));
        let mut top = rs;
        for s in map.sections.iter().filter(counted) {
            let a = u128::from(s.address);
            if a >= rs && a < re {
                top = top.max(a + u128::from(s.size));
            }
        }
        for p in placed.iter().filter(|p| p.lma.as_deref() == Some(m.name.as_str())) {
            let found: Vec<&es::OutSection> = map.sections.iter().filter(|s| s.name == p.name).collect();
            if let [s] = found.as_slice() {
                let a = u128::from(s.load.unwrap_or(s.address));
                if s.size > 0 && a >= rs && a < re {
                    top = top.max(a + u128::from(s.size));
                }
            }
        }
        // A section that the script gives no `AT>` can still be stored here: GNU ld lets it follow the section before it. The map says so. It also
        // says so of sections that hold no bytes in the file (.bss, a stack), which the map cannot tell apart: those are known by their name.
        let (mut stored, mut whose) = (top, vec![]);
        for s in map.sections.iter().filter(counted) {
            let Some(a) = s.load.filter(|a| *a != s.address).map(u128::from) else { continue };
            let said = placed.iter().any(|p| p.name == s.name && p.lma.is_some());
            let end = a + u128::from(s.size);
            if !said && !holds_nothing(&s.name) && a >= rs && a < re && end > top {
                stored = stored.max(end);
                whose.push(s.name.as_str());
            }
        }
        let used = top - rs;
        let free = i128::from(*l) - used as i128;
        let word = if free < 0 { format!("over by {} B", -free) } else { format!("{free} B free") };
        facts.push((m.name.clone(), format!("{} to {}: {} used, {word}, of {}", hex(rs), hex(re), budget::bytes(used as f64), budget::bytes(*l as f64))));
        if let Some((_, need)) = min_free.iter().find(|(n, _)| n == &m.name) {
            let good = free >= i128::from(*need);
            if good && (with_size == 0 || cut) {
                let why = if with_size == 0 { "the map has no section with a size, so what is used is not known".to_string() } else { format!("the map has no line OUTPUT(...) at its end, so it may be cut off. {free} B are free of what it has") };
                lines.push(Line::open(&format!("Free space in {} >= {need} B", m.name), why));
                continue;
            }
            let least = i128::from(*l) - (stored - rs) as i128;
            if good && least < i128::from(*need) {
                lines.push(Line::open(&format!("Free space in {} >= {need} B", m.name), format!("the map gives {} a load address in {} and the script has no AT> for it. If it holds data, {least} B are free, else {free} B. Write AT> {} in the script to settle it", whose.join(", "), m.name, m.name)));
                continue;
            }
            let gap = (free - i128::from(*need)).unsigned_abs();
            let note = if good { if gap == 0 { "exactly at the limit".to_string() } else { format!("{gap} B to spare") } } else { format!("{gap} B short") };
            lines.push(Line::new(verdict(&format!("Free space in {} >= {need} B", m.name), Some(free as f64), format!("{free} B free"), Some(*need as f64), None, "B", answer(good)), note));
        }
    }
    for (n, _) in &min_free {
        if let Some(m) = mems.iter().find(|m| &m.name == n) {
            if let Err(why) = &m.span {
                lines.push(Line::open(&format!("Free space in {n}"), format!("the memory was not evaluated: {why}")));
            }
        }
    }

    if lines.is_empty() {
        lines.push(Line::open("The script against the map", "nothing could be compared"));
    }
    let out = Out {
        title: format!("Linker script {name} against {}", field::name_of(map_path)),
        head: vec![format!("{} memories in the script, {} output sections sent to a memory, {} sections in the map.", mems.len(), placed.len(), map.sections.len())],
        facts,
        lines,
        notes: vec!["the memories are read from MEMORY (numbers, K and M, ORIGIN(), LENGTH(), + - *); SECTIONS is read only for > MEMORY and AT> MEMORY; where a section went comes from the map, and the script's own location counter is never evaluated".into()],
        differs: false,
    };
    Ok(field::finish(&out, o.flag("json")))
}

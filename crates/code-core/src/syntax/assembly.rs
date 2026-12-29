//! Assembly, for the notations in use: GNU as for x86, ARM and RISC-V, and NASM. The one grammar on crates.io knows
//! few of them, and every statement is one line, so this reads line by line.

use super::highlight::{LONG_LINE, line_range};
use super::{Span, Symbol, SymbolKind, TokenKind};
use TokenKind::*;
use std::ops::Range;

pub(super) fn highlight(text: &str, starts: &[usize], lines: Range<usize>, out: &mut [Vec<Span>]) {
    let mut block = false;
    for l in 0..lines.end.min(starts.len()) {
        let line = &text[line_range(text, starts, l)];
        if line.len() > LONG_LINE {
            continue;
        }
        if l >= lines.start {
            out[l - lines.start] = statement(line, &mut block);
        } else if block || line.contains("/*") {
            // Above the wanted lines only an open comment matters.
            statement(line, &mut block);
        }
    }
}

/// Words of the C preprocessor, which runs over a `.S` file first.
const DIRECTIVES: [&str; 11] =
    ["include", "define", "undef", "if", "ifdef", "ifndef", "elif", "else", "endif", "error", "pragma"];

fn statement(line: &str, block: &mut bool) -> Vec<Span> {
    let mut out = Vec::new();
    let mut at = 0;
    // The instruction is the first word that is not a label. What comes after it are operands.
    let mut instruction = false;
    let mut directive = false;
    loop {
        if *block {
            let end = line[at..].find("*/").map(|n| at + n + 2);
            *block = end.is_none();
            let end = end.unwrap_or(line.len());
            if end > at {
                out.push(Span { range: at..end, kind: Comment });
            }
            at = end;
        }
        let rest = &line[at..];
        at += rest.len() - rest.trim_start().len();
        let rest = &line[at..];
        let Some(c) = rest.chars().next() else { return out };
        if let Some(inside) = rest.strip_prefix("/*") {
            // Step over the opener first, so that `/*/` does not close itself.
            let end = inside.find("*/").map(|n| at + n + 4);
            *block = end.is_none();
            let end = end.unwrap_or(line.len());
            out.push(Span { range: at..end, kind: Comment });
            at = end;
            if *block {
                return out;
            }
            continue;
        }
        if !instruction
            && let Some(word) = rest.strip_prefix('#')
            && DIRECTIVES.iter().any(|d| word.trim_start().split(|c: char| !c.is_alphabetic()).next() == Some(d))
        {
            out.push(Span { range: at..line.trim_end().len(), kind: Preprocessor });
            return out;
        }
        if is_comment(line, at) {
            out.push(Span { range: at..line.trim_end().len(), kind: Comment });
            return out;
        }
        let (len, kind) = if c == '"' || c == '\'' || c == '`' {
            (quoted(rest, c), String)
        } else if is_name(c) || ".%$@".contains(c) && rest[1..].starts_with(is_name) {
            let tail = &rest[c.len_utf8()..];
            let len = rest.len() - tail.len() + tail.find(|c| !is_name(c) && c != '.' && c != '$').unwrap_or(tail.len());
            let word = &rest[..len];
            let colon = rest[len..].trim_start().starts_with(':');
            let kind = if !instruction && colon {
                Function
            } else if c.is_ascii_digit() {
                Number
            } else if !instruction {
                instruction = true;
                directive = c == '.';
                if directive { Preprocessor } else { Keyword }
            } else if directive {
                if c == '.' || c == '@' || c == '%' { Constant } else { Variable }
            } else if c == '$' {
                // An immediate in GNU x86: `$5`, `$0x80` or the address of a name.
                if word[1..].starts_with(|c: char| c.is_ascii_digit()) { Number } else { Constant }
            } else if c == '%' && rest[len..].starts_with('(') {
                // `%hi(name)` of RISC-V.
                Function
            } else if is_register(word) {
                Type
            } else {
                Variable
            };
            (len, kind)
        } else if "()[]{},:;".contains(c) {
            (1, Punctuation)
        } else {
            (c.len_utf8(), Operator)
        };
        // NASM defines data as `name db 1`, and the name is in the place of the instruction.
        let last = out.last().map(|s: &Span| (s.range.clone(), s.kind));
        if let Some((range, Keyword)) = last
            && out.iter().filter(|s| s.kind == Keyword).count() == 1
            && kind == Variable
            && is_data(&line[at..at + len])
            && let Some(name) = out.last_mut()
        {
            *name = Span { range, kind: Variable };
            out.push(Span { range: at..at + len, kind: Keyword });
        } else {
            out.push(Span { range: at..at + len, kind });
        }
        at += len;
    }
}

fn is_data(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    ["db", "dw", "dd", "dq", "dt", "resb", "resw", "resd", "resq", "equ", "proc", "endp"].contains(&word.as_str())
}

fn is_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The length of quoted text with its quotes. A string that does not close ends with the line.
fn quoted(rest: &str, quote: char) -> usize {
    let mut chars = rest.char_indices().skip(1);
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == quote {
            return i + 1;
        }
    }
    rest.trim_end().len()
}

fn is_comment(line: &str, at: usize) -> bool {
    let rest = &line[at..];
    if rest.starts_with(';') || rest.starts_with("//") {
        return true;
    }
    if let Some(after) = rest.strip_prefix('#') {
        // In ARM code `#5` after a comma or a bracket is a number. Everywhere else `#` starts a comment.
        let number = after.starts_with(|c: char| c.is_ascii_digit() || "-+:('_".contains(c) || c.is_alphabetic());
        return !(number && line[..at].trim_end().ends_with([',', '[']));
    }
    // ARM comments. `@function` without a space is a symbol type.
    rest.strip_prefix('@').is_some_and(|after| after.is_empty() || after.starts_with(char::is_whitespace))
}

fn is_register(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    let (name, marked) = match word.strip_prefix('%') {
        Some(name) => (name, true),
        None => (word.as_str(), false),
    };
    const NAMES: &str = " zero ra sp gp tp fp pc lr ip sl xzr wzr xsp wsp cpsr spsr \
        rax rbx rcx rdx rsi rdi rbp rsp rip eax ebx ecx edx esi edi ebp esp eip ax bx cx dx si di bp \
        al ah bl bh cl ch dl dh sil dil bpl spl cs ds es fs gs ss rflags eflags ";
    if NAMES.contains(&format!(" {name} ")) {
        return true;
    }
    // A short stem and a number: x0 to x31, t0, s11, ft3, r8d, xmm15, v2.
    let stem = name.trim_end_matches(['b', 'w', 'd', 'l']);
    let stem = if name.starts_with('r') { stem } else { name };
    let letters = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = &stem[letters.len()..];
    const STEMS: [&str; 20] =
        ["x", "w", "r", "a", "s", "t", "f", "ft", "fa", "fs", "v", "q", "d", "xmm", "ymm", "zmm", "mm", "cr", "dr", "st"];
    STEMS.contains(&letters) && number.parse::<u8>().is_ok_and(|n| n < 32) || marked && !name.is_empty() && number.is_empty() && letters.len() == 2
}

pub(super) fn symbols(text: &str, starts: &[usize]) -> Vec<Symbol> {
    let mut out: Vec<Symbol> = Vec::new();
    let mut block = false;
    for l in 0..starts.len() {
        let line = &text[line_range(text, starts, l)];
        if line.len() > LONG_LINE {
            continue;
        }
        for s in statement(line, &mut block) {
            let name = &line[s.range.clone()];
            // `.L3` and `1:` are labels that a compiler or a loop made up.
            let local = name.starts_with('.') || name.starts_with(|c: char| c.is_ascii_digit());
            let label = s.kind == Function && line[s.range.end..].trim_start().starts_with(':');
            if label && !local {
                if let Some(last) = out.last_mut() {
                    last.end_line = last.line.max(l - 1);
                }
                out.push(Symbol { name: name.into(), kind: SymbolKind::Section, line: l, end_line: l, depth: 0 });
            }
        }
    }
    if let Some(last) = out.last_mut() {
        last.end_line = (starts.len() - 1 - text.ends_with('\n') as usize).max(last.line);
    }
    out
}

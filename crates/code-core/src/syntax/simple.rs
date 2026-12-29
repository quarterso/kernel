//! Colours for a language without a grammar: its comments, strings, numbers and the words on its list. It reads from
//! the top, because a comment may have begun far above the lines that are asked for.

use super::highlight::{LONG_LINE, line_range};
use super::more::Info;
use super::{Span, Symbol, SymbolKind, TokenKind};
use TokenKind::*;
use std::ops::Range;

#[derive(Clone, Copy)]
pub(super) struct Words {
    /// Apart from each other by spaces.
    pub keywords: &'static str,
    pub types: &'static str,
    /// Small and large letters are the same.
    pub any_case: bool,
    /// The sign that begins a command, as `\` does in LaTeX.
    pub command: Option<char>,
    /// Commands whose `{text}` is a part of the document.
    pub section: Option<&'static str>,
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub(super) fn highlight(i: &Info, w: &Words, text: &str, starts: &[usize], lines: Range<usize>, out: &mut [Vec<Span>]) {
    let mut inside = false;
    for l in 0..lines.end.min(starts.len()) {
        let line = &text[line_range(text, starts, l)];
        if line.len() > LONG_LINE {
            continue;
        }
        let mut spans = vec![];
        one_line(i, w, line, &mut inside, &mut spans);
        if l >= lines.start {
            out[l - lines.start] = spans;
        }
    }
}

fn one_line(i: &Info, w: &Words, line: &str, inside: &mut bool, out: &mut Vec<Span>) {
    let listed = |all: &str, x: &str| all.split(' ').any(|k| !k.is_empty() && if w.any_case { k.eq_ignore_ascii_case(x) } else { k == x });
    let mut push = |range: Range<usize>, kind| {
        if range.start < range.end {
            out.push(Span { range, kind });
        }
    };
    let mut at = 0;
    while at < line.len() {
        let rest = &line[at..];
        if *inside {
            let close = i.block.map_or("", |b| b.1);
            let end = rest.find(close).map(|e| e + close.len());
            *inside = end.is_none();
            push(at..at + end.unwrap_or(rest.len()), Comment);
            at += end.unwrap_or(rest.len());
            continue;
        }
        let Some(c) = rest.chars().next() else { break };
        let first = line[..at].trim().is_empty();
        if let Some(open) = i.line.filter(|o| starts_with(rest, o, w.any_case)) {
            // `rem` and `"` begin a comment only where a statement begins.
            let alone = open.chars().all(char::is_alphabetic) && rest[open.len()..].chars().next().is_some_and(word);
            if first && !alone || !(open == "\"" || open.chars().all(char::is_alphabetic)) {
                push(at..line.len(), Comment);
                return;
            }
        }
        if i.block.is_some_and(|b| rest.starts_with(b.0)) {
            *inside = true;
            let open = i.block.map_or(0, |b| b.0.len());
            let close = i.block.map_or("", |b| b.1);
            let end = rest[open..].find(close).map(|e| open + e + close.len());
            *inside = end.is_none();
            push(at..at + end.unwrap_or(rest.len()), Comment);
            at += end.unwrap_or(rest.len());
            continue;
        }
        if c == '"' || c == '\'' && i.single {
            let mut skip = false;
            let end = rest.char_indices().skip(1).find(|(_, x)| {
                let hit = *x == c && !skip;
                skip = *x == '\\' && !skip;
                hit
            });
            let end = end.map_or(rest.len(), |(e, _)| e + c.len_utf8());
            push(at..at + end, String);
            at += end;
            continue;
        }
        if w.command == Some(c) {
            let end = 1 + rest[1..].find(|x: char| !x.is_alphabetic()).unwrap_or(rest.len() - 1);
            // `\%` is one sign.
            let end = if end == 1 { 1 + rest[1..].chars().next().map_or(0, char::len_utf8) } else { end };
            push(at..at + end, if end > 2 { Keyword } else { Escape });
            at += end;
            continue;
        }
        if c == '$' || c == '%' && i.line.is_none_or(|l| !l.starts_with('%')) && w.any_case {
            let name = rest[1..].find(|x: char| !word(x)).unwrap_or(rest.len() - 1);
            if name > 0 {
                push(at..at + 1 + name, Variable);
                at += 1 + name;
                continue;
            }
        }
        if c.is_ascii_digit() {
            let end = rest.find(|x: char| !(word(x) || x == '.')).unwrap_or(rest.len());
            push(at..at + end, Number);
            at += end;
            continue;
        }
        // `G1 X-10.5`: the letter says what the number is.
        if w.any_case && w.keywords.is_empty() && c.is_ascii_alphabetic() && rest[1..].starts_with(|d: char| d.is_ascii_digit() || "+-.".contains(d)) {
            let end = 2 + rest[2..].find(|x: char| !(x.is_ascii_digit() || x == '.')).unwrap_or(rest.len() - 2);
            push(at..at + end, if "GMT".contains(c.to_ascii_uppercase()) { Keyword } else { Property });
            at += end;
            continue;
        }
        if word(c) {
            let end = rest.find(|x: char| !(word(x) || x == '-' && (w.keywords.contains('-') || w.types.contains('-')))).unwrap_or(rest.len());
            let x = &rest[..end];
            let kind = if listed(w.keywords, x) {
                Some(Keyword)
            } else if listed(w.types, x) {
                Some(Type)
            } else if rest[end..].starts_with('(') && !w.any_case {
                Some(Function)
            } else {
                None
            };
            if let Some(kind) = kind {
                push(at..at + end, kind);
            }
            at += end;
            continue;
        }
        if "()[]{};,".contains(c) {
            push(at..at + 1, Punctuation);
        } else if "=+-*/<>!&|^~?:%".contains(c) {
            push(at..at + 1, Operator);
        }
        at += c.len_utf8();
    }
}

fn starts_with(s: &str, sign: &str, any_case: bool) -> bool {
    s.starts_with(sign) || any_case && s.get(..sign.len()).is_some_and(|x| x.eq_ignore_ascii_case(sign))
}

/// The parts of a document, and for the others the lines that begin with a word that makes something.
pub(super) fn symbols(w: &Words, text: &str, starts: &[usize]) -> Vec<Symbol> {
    const MAKES: [(&str, SymbolKind); 22] = [
        ("proc", SymbolKind::Function), ("func", SymbolKind::Function), ("def", SymbolKind::Function), ("function", SymbolKind::Function), ("template", SymbolKind::Function), ("macro", SymbolKind::Macro),
        ("class", SymbolKind::Class), ("struct", SymbolKind::Struct), ("enum", SymbolKind::Enum), ("service", SymbolKind::Interface), ("interface", SymbolKind::Interface), ("module", SymbolKind::Module),
        ("namespace", SymbolKind::Module), ("type", SymbolKind::Type), ("rule", SymbolKind::Section), ("build", SymbolKind::Section), ("gate", SymbolKind::Function), ("program", SymbolKind::Module),
        ("function_block", SymbolKind::Class), ("method", SymbolKind::Method), ("subgraph", SymbolKind::Section), ("exception", SymbolKind::Struct),
    ];
    let mut out = vec![];
    for l in 0..starts.len() {
        let line = text[line_range(text, starts, l)].trim_start();
        if line.len() > LONG_LINE {
            continue;
        }
        let mut add = |name: &str, kind| {
            if !name.is_empty() {
                out.push(Symbol { name: name.chars().take(200).collect(), kind, line: l, end_line: l, depth: 0 });
            }
        };
        if let Some(all) = w.section {
            if let Some(name) = all.split(' ').find_map(|s| line.strip_prefix(s)?.trim_start_matches('*').strip_prefix('{')) {
                add(name.split('}').next().unwrap_or_default().trim(), SymbolKind::Section);
            }
            continue;
        }
        let Some((head, rest)) = line.split_once(char::is_whitespace) else { continue };
        let Some((_, kind)) = MAKES.iter().find(|(m, _)| if w.any_case { m.eq_ignore_ascii_case(head) } else { *m == head }) else { continue };
        if w.keywords.split(' ').any(|k| k.eq_ignore_ascii_case(head)) {
            let rest = rest.trim_start();
            add(&rest[..rest.find(|c: char| !(word(c) || ".:".contains(c))).unwrap_or(rest.len())].trim_end_matches(':').to_string(), *kind);
        }
    }
    out
}

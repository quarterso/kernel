//! SPICE netlists, as LTspice, ngspice and HSPICE write them. A line is one statement and its first letter says what
//! it is, so a tokenizer by line is exact and cannot be thrown off by an error further up.

use super::highlight::{LONG_LINE, line_range};
use super::{Span, Symbol, SymbolKind, TokenKind};
use TokenKind::*;
use std::ops::Range;

/// What the next word of a statement is.
#[derive(Clone, Copy, PartialEq)]
enum Want {
    /// This many more nodes, then a value or a model.
    Nodes(usize),
    /// The name after `.subckt` or `.model`.
    Name,
    /// Names of nodes up to the first `name=value`, and the last of them is the subcircuit: an `X` line.
    Call,
    Value,
}

/// The state that a `+` line takes over from the line above it.
#[derive(Clone, Copy)]
struct State {
    want: Want,
    /// Inside `.control` and `.endc`, where ngspice commands stand.
    control: bool,
}

pub(super) fn highlight(text: &str, starts: &[usize], lines: Range<usize>, out: &mut [Vec<Span>]) {
    let mut state = State { want: Want::Value, control: control_at(text, starts, lines.start) };
    let mut first = lines.start;
    // A `+` line needs the statement it belongs to, and comments may stand between the two.
    while first > 0 && first < starts.len() {
        let line = text[line_range(text, starts, first)].trim_start();
        if !(line.is_empty() || line.starts_with(['+', '*'])) {
            break;
        }
        first -= 1;
    }
    for l in first..lines.end {
        let line = &text[line_range(text, starts, l)];
        if line.len() > LONG_LINE {
            continue;
        }
        let spans = statement(line, l == 0, &mut state);
        if l >= lines.start {
            out[l - lines.start] = spans;
        }
    }
}

fn control_at(text: &str, starts: &[usize], line: usize) -> bool {
    let Some(&end) = starts.get(line) else { return false };
    let mut inside = false;
    for l in text[..end].lines() {
        if let Some(word) = l.trim_start().strip_prefix('.') {
            match word.split_whitespace().next().unwrap_or_default().to_ascii_lowercase().as_str() {
                "control" => inside = true,
                "endc" => inside = false,
                _ => {}
            }
        }
    }
    inside
}

/// How many nodes an element has before its value or model, by its letter.
fn nodes(letter: char) -> Option<Want> {
    Some(match letter.to_ascii_uppercase() {
        'R' | 'C' | 'L' | 'V' | 'I' | 'D' | 'B' | 'F' | 'H' | 'W' => Want::Nodes(2),
        'Q' | 'J' | 'Z' | 'U' => Want::Nodes(3),
        'M' | 'E' | 'G' | 'S' | 'T' | 'O' => Want::Nodes(4),
        'X' => Want::Call,
        'K' | 'A' | 'N' | 'P' | 'Y' => Want::Value,
        _ => return None,
    })
}

const WAVES: [&str; 11] =
    ["ac", "dc", "sin", "sine", "pulse", "pwl", "exp", "sffm", "am", "wavefile", "trnoise"];

fn statement(line: &str, title: bool, state: &mut State) -> Vec<Span> {
    let mut out = Vec::new();
    let lead = line.len() - line.trim_start().len();
    let body = line[lead..].trim_end();
    let Some(first) = body.chars().next() else { return out };
    let mut push = |range: Range<usize>, kind| out.push(Span { range, kind });
    if first == '*' {
        push(lead..lead + body.len(), Comment);
        return out;
    }
    // A simulator never runs the first line of a netlist. Coloured as a title, an element there stands out.
    if title && first != '.' {
        push(lead..lead + body.len(), Heading);
        return out;
    }
    let mut at = lead;
    // What follows the name in `.subckt name` is pins, and in `.model name` the type and its values.
    let mut after_name = Want::Value;
    let first_word = Words { line, at, names: false }.next().unwrap_or(lead..lead);
    let word = line[first_word.clone()].to_ascii_lowercase();
    if first == '+' {
        push(lead..lead + 1, Operator);
        at += 1;
    } else if let Some(directive) = word.strip_prefix('.') {
        push(first_word.clone(), Keyword);
        at = first_word.end;
        state.want = if matches!(directive, "subckt" | "model" | "ends" | "macro") { Want::Name } else { Want::Value };
        match directive {
            "subckt" | "macro" => after_name = Want::Nodes(usize::MAX),
            "control" => state.control = true,
            "endc" => state.control = false,
            _ => {}
        }
    } else if first == ';' {
        state.want = Want::Value;
    } else if state.control {
        push(first_word.clone(), Keyword);
        at = first_word.end;
        state.want = Want::Value;
    } else if let Some(want) = nodes(first) {
        push(first_word.clone(), Function);
        at = first_word.end;
        state.want = want;
    } else {
        state.want = Want::Value;
    }

    // On an `X` line the subcircuit is the last word before the parameters.
    let call = (state.want == Want::Call)
        .then(|| {
            let mut name = None;
            for w in (Words { line, at, names: true }) {
                if is_comment(line, &w) || line[w.end..].trim_start().starts_with('=') {
                    break;
                }
                if !line[w.clone()].eq_ignore_ascii_case("params:") && !line[w.clone()].starts_with(is_mark) {
                    name = Some(w);
                }
            }
            name
        })
        .flatten();
    let mut words = Words { line, at, names: false };
    loop {
        words.names = matches!(state.want, Want::Nodes(_) | Want::Call | Want::Name);
        let Some(w) = words.next() else { break };
        let word = &line[w.clone()];
        let c = word.chars().next().unwrap_or(' ');
        if is_comment(line, &w) {
            push(w.start..line.trim_end().len(), Comment);
            break;
        }
        let next = line[w.end..].trim_start().chars().next();
        let kind = if c == '"' || c == '\'' {
            String
        } else if "(){}[],".contains(c) {
            Punctuation
        } else if "=+-*/<>!&|^~?:".contains(c) && word.len() == c.len_utf8() {
            Operator
        } else if next == Some('=') && !line[w.end..].trim_start().starts_with("==") {
            state.want = Want::Value;
            Property
        } else if word.eq_ignore_ascii_case("params:") {
            Keyword
        } else {
            match state.want {
                Want::Nodes(n) => {
                    state.want = if n > 1 { Want::Nodes(n - 1) } else { Want::Value };
                    Variable
                }
                Want::Name => {
                    state.want = after_name;
                    Type
                }
                Want::Call if Some(&w) == call.as_ref() => Type,
                Want::Call => Variable,
                Want::Value if is_number(word) => Number,
                Want::Value if WAVES.contains(&word.to_ascii_lowercase().as_str()) => Keyword,
                Want::Value if next == Some('(') => Function,
                Want::Value => Constant,
            }
        };
        push(w, kind);
    }
    out
}

fn is_comment(line: &str, word: &Range<usize>) -> bool {
    // LTspice writes `;`. In HSPICE and ngspice a `$` that stands alone starts a comment.
    line[word.start..].starts_with(';') || line[word.clone()] == *"$"
}

/// A number with an optional scale and unit: `10`, `4.7k`, `1e-12`, `10uF`, `4k7`. Not `2N3904`, which is a part.
fn is_number(word: &str) -> bool {
    let digits = |w: &str| w.find(|c: char| !c.is_ascii_digit()).unwrap_or(w.len());
    if digits(word.strip_prefix('.').unwrap_or(word)) == 0 {
        return false;
    }
    let mut rest = word.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    if let Some(power) = rest.strip_prefix(['e', 'E']).map(|r| r.strip_prefix(['+', '-']).unwrap_or(r)) {
        rest = &power[digits(power)..];
    }
    let rest = rest.trim_start_matches(char::is_alphabetic);
    rest.len() <= 2 && digits(rest) == rest.len()
}

/// Cuts a line into words, quoted text and single marks. Text after a `;` is one word.
struct Words<'a> {
    line: &'a str,
    at: usize,
    /// Names are next, and those may hold `+` and `-`, as the inputs of an amplifier do.
    names: bool,
}

impl Iterator for Words<'_> {
    type Item = Range<usize>;

    fn next(&mut self) -> Option<Range<usize>> {
        let rest = &self.line[self.at..];
        let start = self.at + (rest.len() - rest.trim_start().len());
        let rest = &self.line[start..];
        let first = rest.chars().next()?;
        let len = if first == ';' {
            rest.trim_end().len()
        } else if first == '"' || first == '\'' {
            rest[1..].find(first).map_or(rest.trim_end().len(), |n| n + 2)
        } else if is_mark(first) && !(self.names && "+-".contains(first)) {
            first.len_utf8()
        } else {
            let mut end = rest.find(|c| ends(c, self.names)).unwrap_or(rest.len());
            // The sign in `1e-12` is part of the number.
            let word = &rest[..end];
            if word.starts_with(|c: char| c.is_ascii_digit() || c == '.') && word.ends_with(['e', 'E']) && rest[end..].starts_with(['+', '-']) {
                let tail = &rest[end + 1..];
                let more = tail.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(tail.len());
                if tail.starts_with(|c: char| c.is_ascii_digit()) {
                    end += 1 + more;
                }
            }
            end
        };
        self.at = start + len;
        Some(start..start + len)
    }
}

fn ends(c: char, names: bool) -> bool {
    c.is_whitespace() || c == ';' || is_mark(c) && (!names || "(){}[],=\"'".contains(c))
}

fn is_mark(c: char) -> bool {
    "(){}[],=+-*/<>!&|^~?\"'".contains(c)
}

pub(super) fn symbols(text: &str, starts: &[usize]) -> Vec<Symbol> {
    let mut out: Vec<Symbol> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for l in 0..starts.len() {
        let mut words = text[line_range(text, starts, l)].split_whitespace();
        let first = words.next().unwrap_or_default().to_ascii_lowercase();
        let kind = match first.as_str() {
            ".subckt" => SymbolKind::Module,
            ".model" => SymbolKind::Type,
            ".ends" => {
                if let Some(i) = open.pop() {
                    out[i].end_line = l;
                }
                continue;
            }
            _ => continue,
        };
        let Some(name) = words.next() else { continue };
        if kind == SymbolKind::Module {
            open.push(out.len());
        }
        let name = name.split('(').next().unwrap_or(name).to_string();
        out.push(Symbol { name, kind, line: l, end_line: l, depth: 0 });
    }
    out
}

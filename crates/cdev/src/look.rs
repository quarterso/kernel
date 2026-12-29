//! What a person sees when a program stands still: the calls that led there, and the values as a tree with those parts
//! that are open. Asked for anew at every stop, since a debugger forgets its numbers when the program moves.

use std::collections::{BTreeMap, HashSet};

use crate::debug::{Debugger, StackFrame, Variable};

/// A tree with more lines is no help, and takes long to ask for.
const MOST: usize = 1500;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    /// Stays the same from stop to stop: "Locals/head/next".
    pub key: String,
    pub depth: usize,
    pub name: String,
    /// For a struct or an array what it is, since it has no value of its own.
    pub value: String,
    pub kind: String,
    pub parts: bool,
    pub open: bool,
    /// Other than at the last stop.
    pub changed: bool,
    /// With its name, for [`Debugger::set_variable`]. 0 where nothing can be set.
    pub of: i64,
    /// How C names it.
    pub expression: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub frames: Vec<StackFrame>,
    /// Which of them the values are of.
    pub frame: usize,
    pub rows: Vec<Row>,
    pub watches: Vec<(String, Result<Variable, String>)>,
    /// The plain values in sight by their names.
    pub plain: BTreeMap<String, String>,
}

/// Scopes that are open without being asked for.
fn begins_open(scope: &str) -> bool {
    scope.starts_with("Arg") || scope.starts_with("Local")
}

/// Asks for all of it. `frame` is None right after a stop: then it is the innermost call of the person's own code.
/// `turned` has the keys of rows that are the other way round than they begin.
pub fn look(d: &Debugger, frame: Option<usize>, turned: &HashSet<String>, watches: &[String]) -> Look {
    let frames = d.stack();
    let frame = frame.filter(|f| *f < frames.len()).or(frames.iter().position(|f| f.yours)).unwrap_or(0);
    let mut out = Look { frame, ..Look::default() };
    if let Some(f) = frames.get(frame) {
        for s in d.scopes(f.id) {
            let open = begins_open(&s.name) && !s.expensive;
            let open = open != turned.contains(&s.name);
            let parts = if open { d.variables(s.reference) } else { vec![] };
            if open && parts.is_empty() && begins_open(&s.name) {
                continue;
            }
            out.rows.push(Row { key: s.name.clone(), name: s.name.clone(), parts: true, open, ..Row::default() });
            for v in parts {
                if begins_open(&s.name) && !v.value.is_empty() {
                    out.plain.insert(v.name.clone(), v.value.clone());
                }
                add(d, &mut out.rows, v, &s.name, s.reference, 1, turned);
            }
        }
        out.watches = watches.iter().map(|w| (w.clone(), d.evaluate(w, f.id))).collect();
    }
    out.frames = frames;
    out
}

fn add(d: &Debugger, rows: &mut Vec<Row>, v: Variable, above: &str, of: i64, depth: usize, turned: &HashSet<String>) {
    if rows.len() >= MOST || depth > 40 {
        return;
    }
    let key = format!("{above}/{}", v.name);
    let open = v.reference > 0 && turned.contains(&key);
    rows.push(Row { key: key.clone(), depth, name: v.name, value: v.value, kind: v.type_name, parts: v.reference > 0, open, changed: v.changed, of, expression: v.expression });
    if open {
        for p in d.variables(v.reference) {
            add(d, rows, p, &key, v.reference, depth + 1, turned);
        }
    }
}

/// The values of the names that stand in a line of code, such as "i = 3   sum = 7". The text of a long value is cut.
pub fn beside(line: &str, plain: &BTreeMap<String, String>) -> String {
    let code = line.split("//").next().unwrap_or("");
    let (mut seen, mut out) = (HashSet::new(), vec![]);
    let mut before = ' ';
    for w in code.split_inclusive(|c: char| !(c.is_alphanumeric() || c == '_')) {
        let name = w.trim_end_matches(|c: char| !(c.is_alphanumeric() || c == '_'));
        // "p.x" and "p->x" name a part of something, and not the variable x.
        if !matches!(before, '.' | '>') && seen.insert(name) && let Some(v) = plain.get(name) {
            let short: String = v.chars().take(48).collect();
            out.push(format!("{name} = {short}{}", if short.len() < v.len() { "…" } else { "" }));
        }
        before = w.chars().last().unwrap_or(' ');
    }
    out.join("   ")
}

/// The name at a place of a line, with what it is a part of: "head->next" when the pointer stands on "next". Never
/// what would change the program when the debugger is asked for it: a call, or `++`, `--` and `=` in a bracket.
pub fn name_at(line: &str, at: usize) -> Option<String> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let at = (0..=at.min(line.len())).rev().find(|i| line.is_char_boundary(*i))?;
    let end = line[at..].find(|c| !word(c)).map_or(line.len(), |e| at + e);
    let mut from = line[..at].rfind(|c| !word(c)).map_or(0, |i| i + line[i..].chars().next().map_or(1, char::len_utf8));
    if from >= end || line[from..end].starts_with(|c: char| c.is_ascii_digit()) || line[end..].trim_start().starts_with('(') {
        return None;
    }
    while let Some(rest) = line[..from].strip_suffix("->").or(line[..from].strip_suffix('.')) {
        // "a[i].b" goes on before its bracket.
        let mut r = rest;
        while r.ends_with(']') {
            let mut deep = 0;
            let i = r.char_indices().rev().find(|(_, c)| { match c { ']' => deep += 1, '[' => deep -= 1, _ => {} } deep == 0 })?.0;
            if r[i..].contains('(') { return None }
            r = &r[..i];
        }
        let begin = r.rfind(|c| !word(c)).map_or(0, |i| i + r[i..].chars().next().map_or(1, char::len_utf8));
        // Behind a call, or behind nothing.
        if begin == r.len() {
            return None;
        }
        from = begin;
    }
    let name = &line[from..end];
    (!crate::debug::writes(name)).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_shows_the_values_of_its_names() {
        let v = BTreeMap::from([("i".to_string(), "3".to_string()), ("sum".into(), "7".into()), ("x".into(), "1".into()), ("s".into(), "\"".to_string() + &"a".repeat(80))]);
        assert_eq!(beside("        sum += many[i] + p->x * sum; // x", &v), "sum = 7   i = 3");
        assert_eq!(beside("if (x) {", &v), "x = 1");
        assert!(beside("puts(s);", &v).ends_with("a…"));
        assert_eq!(beside("", &v), "");
    }

    /// The debugger runs what it is asked, so a name whose brackets change something is not asked for: with top == 3 one
    /// rest on `value` in `stack[--top].value` would leave top at 2.
    #[test]
    fn a_name_that_would_change_the_program_is_not_asked_for() {
        let n = |l: &str| name_at(&l.replacen('|', "", 1), l.find('|').unwrap());
        for l in ["x = stack[--top].va|lue;", "q[head++].i|d = 1;", "v[n++]->na|me", "a[i = 2].x|", "a[n += 1].x|", "a[i <<= 1].x|", "g[i++][j].x|"] {
            assert_eq!(n(l), None, "{l}");
        }
        for (l, want) in [("x = stack[--to|p].value;", "top"), ("x = sta|ck[--top].value;", "stack"), ("a[i >= 1].x|", "a[i >= 1].x"), ("a[i == n - 1].x|", "a[i == n - 1].x"), ("stack[top - 1].va|lue", "stack[top - 1].value")] {
            assert_eq!(n(l).as_deref(), Some(want), "{l}");
        }
    }

    #[test]
    fn a_name_is_read_with_what_it_is_a_part_of() {
        let n = |l: &str| name_at(&l.replacen('|', "", 1), l.find('|').unwrap());
        for (l, want) in [("sum += ma|ny[i];", Some("many")), ("x = head->ne|xt;", Some("head->next")), ("a[i + 1].po|s.x", Some("a[i + 1].pos")), ("pu|ts(s)", None), ("x = 1|2", None), ("f(a).b|", None), ("|", None), ("größe| = 1", Some("größe")), ("a = b|", Some("b")), ("a[f(1)].x|", None)] {
            assert_eq!(n(l).as_deref(), want, "{l}");
        }
    }
}

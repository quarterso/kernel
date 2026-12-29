//! State machines in C: `kernel-cli state-machine FILE-OR-FOLDER ... [--setter NAME] [--final NAME] [--initial NAME] [--json]`.
//!
//! A state machine is a `switch` whose case labels are values of one `enum`. For each the flow is listed (from state, to state,
//! line), and checked: every value of the enum has a case (a `default` leaves the rest Not checked); every state has a way out,
//! unless named with `--final`; every state is set somewhere and can be reached from the initial one. A move is `var = STATE`,
//! `return STATE` or `setter(STATE)` (named with `--setter`) inside the case. A case that calls a function which sets the
//! variable counts that function's moves. A value whose name ends in `_COUNT`, `_NUM` or `_MAX` is taken as a count, not a state.
//! The initial state is the one the variable is declared with, or `--initial`. Exit 0 all pass, 3 one failed, 5 not checked.

use std::collections::{BTreeMap, BTreeSet};

use quarter_report::Answer;

use crate::c_code::{self, Source, Sources};
use crate::complexity::{K, Tok};
use crate::field::{self, Line, Out, verdict};

pub const USAGE: &str = "kernel-cli state-machine FILE-OR-FOLDER ... [--setter NAMES] [--final NAMES] [--initial NAMES] [--json]\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The enums of the files: the values of each, in order.
fn enums(src: &Sources) -> Vec<Vec<String>> {
    let mut out = vec![];
    for s in &src.files {
        let t = &s.lexed.toks;
        for i in 0..t.len() {
            if t[i].text != "enum" {
                continue;
            }
            let mut j = i + 1;
            while j < t.len() && !matches!(t[j].text.as_str(), "{" | ";" | "(" | ")" | "=" | ",") {
                j += 1;
            }
            if t.get(j).is_none_or(|x| x.text != "{") {
                continue;
            }
            let (mut depth, mut want, mut values) = (0i32, true, vec![]);
            for x in &t[j + 1..] {
                match x.text.as_str() {
                    "(" => depth += 1,
                    ")" => depth -= 1,
                    "}" if depth == 0 => break,
                    "," if depth == 0 => want = true,
                    _ if want && x.kind == K::Ident => {
                        values.push(x.text.clone());
                        want = false;
                    }
                    _ => {}
                }
            }
            if !values.is_empty() {
                out.push(values);
            }
        }
    }
    out
}

fn text(t: &[Tok]) -> String {
    t.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join("")
}

/// The moves made by these tokens: `var = S`, `return S`, `setter(S)`, and the names of functions called.
fn moves(t: &[Tok], var: &str, states: &BTreeSet<&str>, setters: &[String], returns: bool) -> (Vec<(String, usize)>, BTreeSet<String>) {
    let (mut to, mut calls) = (vec![], BTreeSet::new());
    let var_last = var.rsplit(['>', '.']).next().unwrap_or(var);
    for k in 0..t.len() {
        let w = t[k].text.as_str();
        if t[k].kind == K::Ident && t.get(k + 1).is_some_and(|n| n.text == "(") {
            calls.insert(w.to_string());
        }
        if !states.contains(w) || k == 0 {
            continue;
        }
        let p = t[k - 1].text.as_str();
        // `var = S;` or the two sides of `var = c ? A : B;`
        let mut j = k - 1;
        let assigned = loop {
            let q = t[j].text.as_str();
            if q == "=" {
                let compare = j > 0 && matches!(t[j - 1].text.as_str(), "=" | "!" | "<" | ">");
                break !compare && t[..j].last().is_some_and(|v| v.text == var_last);
            }
            if matches!(q, ";" | "{" | "}") || j == 0 || (p != "=" && !matches!(p, "?" | ":")) {
                break false;
            }
            j -= 1;
        };
        let returned = returns && p == "return";
        let set = k >= 2 && (p == "(" || p == ",") && {
            let mut j = k - 1;
            while j > 0 && t[j].text != "(" {
                j -= 1;
            }
            j > 0 && setters.contains(&t[j - 1].text)
        };
        if assigned || returned || set {
            to.push((w.to_string(), t[k].line));
        }
    }
    (to, calls)
}

struct Machine<'a> {
    file: &'a Source,
    func: String,
    line: usize,
    var: String,
    values: Vec<String>,
    /// state -> the tokens of its case
    cases: BTreeMap<String, Vec<(usize, usize)>>,
    default: bool,
}

fn machines<'a>(src: &'a Sources, all: &[Vec<String>]) -> Vec<Machine<'a>> {
    let mut out = vec![];
    for s in &src.files {
        let t = &s.lexed.toks;
        for f in &s.parsed.funcs {
            let mut i = f.lo;
            while i < f.hi {
                if t[i].text != "switch" || t.get(i + 1).is_none_or(|x| x.text != "(") {
                    i += 1;
                    continue;
                }
                let (mut d, mut close) = (0, i + 1);
                while close < f.hi {
                    match t[close].text.as_str() {
                        "(" => d += 1,
                        ")" => d -= 1,
                        _ => {}
                    }
                    if d == 0 {
                        break;
                    }
                    close += 1;
                }
                let var = text(&t[i + 2..close]);
                let Ok(end) = crate::complexity::matching(t, close + 1) else { break };
                // The labels at the switch's own depth.
                let mut labels: Vec<(Option<String>, usize, usize)> = vec![];
                let mut depth = 0;
                for k in close + 1..=end {
                    match t[k].text.as_str() {
                        "{" => depth += 1,
                        "}" => depth -= 1,
                        "case" if depth == 1 || depth == 2 && t[k - 1].text == "{" => {
                            if let Some(n) = t.get(k + 1) {
                                labels.push((Some(n.text.clone()), k, k + 3));
                            }
                        }
                        "default" if depth == 1 => labels.push((None, k, k + 2)),
                        _ => {}
                    }
                }
                let found = all.iter().find(|v| labels.iter().any(|(n, ..)| n.as_ref().is_some_and(|n| v.contains(n))));
                if let Some(values) = found {
                    let mut cases: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
                    let mut waiting: Vec<String> = vec![];
                    for (n, (name, _, body)) in labels.iter().enumerate() {
                        let stop = labels.get(n + 1).map_or(end, |x| x.1);
                        if let Some(name) = name {
                            waiting.push(name.clone());
                        }
                        // `case A: case B:` share the code; a case that does not end in break or return goes on into the next.
                        if *body >= stop {
                            continue;
                        }
                        for w in &waiting {
                            cases.entry(w.clone()).or_default().push((*body, stop));
                        }
                        let ends = t[*body..stop].iter().rev().take(8).any(|x| x.text == "break" || x.text == "return" || x.text == "continue");
                        if ends {
                            waiting.clear();
                        }
                    }
                    for w in &waiting {
                        cases.entry(w.clone()).or_default();
                    }
                    out.push(Machine { file: s, func: f.name.clone(), line: t[i].line, var, values: values.clone(), cases, default: labels.iter().any(|l| l.0.is_none()) });
                }
                i = close;
            }
        }
    }
    out
}

fn list(o: &field::Opts, name: &str) -> Vec<String> {
    o.many(name).iter().flat_map(|l| l.split(',')).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["setter", "final", "initial"], &["json"], USAGE)?;
    if o.pos.is_empty() {
        return Err(format!("a file or a folder is needed\n\n{USAGE}"));
    }
    let (setters, finals, initial) = (list(&o, "setter"), list(&o, "final"), list(&o, "initial"));
    let src = c_code::read(&o.pos)?;
    let all = enums(&src);
    let found = machines(&src, &all);
    let mut lines: Vec<Line> = src.problems.iter().map(|p| Line::open("File", p.clone())).collect();
    if found.is_empty() {
        lines.push(Line::open("State machine", "no switch with the values of an enum as its cases was found"));
    }
    let mut facts = vec![("Files".to_string(), src.files.len().to_string()), ("State machines".to_string(), found.len().to_string())];
    for m in &found {
        let t = &m.file.lexed.toks;
        let states: Vec<&String> = m.values.iter().filter(|v| !["_COUNT", "_NUM", "_MAX"].iter().any(|e| v.ends_with(e))).collect();
        let set: BTreeSet<&str> = states.iter().map(|s| s.as_str()).collect();
        let id = format!("switch ({}) in {} ({}:{})", m.var, m.func, m.file.name, m.line);
        let var_last = m.var.rsplit(['>', '.']).next().unwrap_or(&m.var).to_string();
        // A state in a struct moves with the whole struct, whose address has another name.
        let by_address = var_last != m.var || src.files.iter().any(|f| f.lexed.toks.windows(2).any(|w| w[0].text == "&" && w[1].text == var_last));
        // The moves of each state, following the functions its case calls.
        let mut to: BTreeMap<&str, BTreeSet<(String, usize)>> = BTreeMap::new();
        let mut unknown: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for s in &states {
            for (a, b) in m.cases.get(*s).map(Vec::as_slice).unwrap_or_default() {
                let (moved, calls) = moves(&t[*a..*b], &var_last, &set, &setters, true);
                to.entry(s).or_default().extend(moved);
                let mut seen = BTreeSet::new();
                let mut queue: Vec<String> = calls.into_iter().filter(|c| !setters.contains(c)).collect();
                while let Some(c) = queue.pop() {
                    if !seen.insert(c.clone()) {
                        continue;
                    }
                    let body = src.files.iter().find_map(|f| f.parsed.funcs.iter().find(|x| x.name == c).map(|x| &f.lexed.toks[x.lo + 1..x.hi]));
                    match body {
                        // FreeRTOS moves no state of the program, unless it is given the address of it.
                        None if !by_address && crate::task_flow::of_rtos(&c) => {}
                        Some(body) => {
                            let (moved, calls) = moves(body, &var_last, &set, &setters, false);
                            to.entry(s).or_default().extend(moved);
                            queue.extend(calls.into_iter().filter(|c| !setters.contains(c)));
                        }
                        None => {
                            unknown.entry(s).or_default().insert(c);
                        }
                    }
                }
            }
        }
        // Where the variable is set anywhere else: the start state, and moves from interrupts or functions outside the switch.
        let mut anywhere: BTreeSet<String> = BTreeSet::new();
        let mut starts: BTreeSet<String> = initial.iter().filter(|i| set.contains(i.as_str())).cloned().collect();
        let mut outside: BTreeSet<String> = BTreeSet::new();
        for f in &src.files {
            let t = &f.lexed.toks;
            let (moved, _) = moves(t, &var_last, &set, &setters, false);
            anywhere.extend(moved.into_iter().map(|x| x.0));
            for stmt in c_code::top_statements(f) {
                for w in stmt.windows(3) {
                    if w[0].text == var_last && w[1].text == "=" && set.contains(w[2].text.as_str()) {
                        anywhere.insert(w[2].text.clone());
                        starts.insert(w[2].text.clone());
                    }
                }
            }
            for func in &f.parsed.funcs {
                if f.name == m.file.name && func.name == m.func {
                    continue;
                }
                let (moved, _) = moves(&t[func.lo + 1..func.hi], &var_last, &set, &setters, false);
                outside.extend(moved.into_iter().map(|x| x.0));
            }
        }
        let flow: Vec<String> = states.iter().flat_map(|s| to.get(s.as_str()).into_iter().flatten().map(move |(n, l)| format!("{s} -> {n} (line {l})"))).collect();
        facts.push((format!("Flow of {id}"), if flow.is_empty() { "no move".into() } else { flow.join("; ") }));
        let mut line = |what: String, ans: Answer, found: String| lines.push(Line::new(verdict(&what, None, found, None, None, "", ans), ""));
        let missing: Vec<&str> = states.iter().filter(|s| !m.cases.contains_key(**s)).map(|s| s.as_str()).collect();
        let ans = match (missing.is_empty(), m.default) {
            (true, _) => Answer::Held,
            (false, false) => Answer::Crossed,
            (false, true) => Answer::NotChecked(format!("{} fall to default; whether that is meant is not known", missing.join(", "))),
        };
        line(format!("Every state has a case, {id}"), ans, if missing.is_empty() { format!("{} states", states.len()) } else { format!("no case for {}", missing.join(", ")) });
        for s in states.iter().filter(|s| m.cases.contains_key(**s)) {
            let out: Vec<String> = to.get(s.as_str()).into_iter().flatten().filter(|(n, _)| n != *s).map(|(n, _)| n.clone()).collect::<BTreeSet<_>>().into_iter().collect();
            let ans = if !out.is_empty() || finals.contains(s) {
                Answer::Held
            } else if let Some(u) = unknown.get(s.as_str()) {
                Answer::NotChecked(format!("it calls {}, which is not in the files given and may move the state (name it with --setter)", u.iter().cloned().collect::<Vec<_>>().join(", ")))
            } else {
                Answer::Crossed
            };
            line(format!("{s} has a way out ({var_last})"), ans, if out.is_empty() { "none".into() } else { format!("to {}", out.join(", ")) });
        }
        // Reachable from the start state.
        if starts.is_empty() {
            line(format!("Every state can be reached ({var_last})"), Answer::NotChecked("the state at the start is not written: give --initial".into()), String::new());
            continue;
        }
        let mut seen: BTreeSet<String> = starts.union(&outside).cloned().collect();
        let mut queue: Vec<String> = seen.iter().cloned().collect();
        while let Some(s) = queue.pop() {
            for (n, _) in to.get(s.as_str()).into_iter().flatten() {
                if seen.insert(n.clone()) {
                    queue.push(n.clone());
                }
            }
        }
        let lost: Vec<&str> = states.iter().filter(|s| !seen.contains(s.as_str())).map(|s| s.as_str()).collect();
        let never: Vec<&str> = lost.iter().copied().filter(|s| !anywhere.contains(*s)).collect();
        let ans = if lost.is_empty() {
            Answer::Held
        } else if !unknown.is_empty() {
            Answer::NotChecked("a function that is not in the files given may move the state".into())
        } else {
            Answer::Crossed
        };
        let found = if lost.is_empty() { format!("from {}", starts.iter().cloned().collect::<Vec<_>>().join(", ")) } else { format!("not reached: {}{}", lost.join(", "), if never.is_empty() { String::new() } else { format!(" (never set: {})", never.join(", ")) }) };
        line(format!("Every state can be reached ({var_last})"), ans, found);
    }
    let out = Out {
        title: "State machines".into(),
        head: vec![],
        facts,
        lines,
        notes: vec!["Read from the text: a move made through a pointer or inside a macro is not seen, and the conditions of a move are not judged.".into()],
        differs: false,
    };
    Ok(field::finish_with(&out, o.flag("json"), vec![]))
}

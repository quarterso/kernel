//! What changed between two configurations of a build: `kernel-cli config-diff OLD NEW [--rules FILE] [--json]`.
//!
//! Kconfig (`.config` of Zephyr, Linux and others, and the `sdkconfig` of ESP-IDF): lines `CONFIG_X=y`, `CONFIG_X=115200`,
//! `CONFIG_X="text"`, `# CONFIG_X is not set`, and other `#` comments (not compared). A symbol that `is not set` is `n`. Two numbers
//! are the same when they are the same number (`0x10` and `16`). A symbol that is in one file only is added or removed, and said so:
//! it is not turned into `n`, since a symbol that a dependency hides is not in the file. A line that is none of these, an empty
//! value, and a symbol twice in one file are refused with the line.
//!
//! `--rules FILE`: symbols that must have a value in NEW, one on each line:
//!
//! ```text
//! CONFIG_WATCHDOG must be y
//! CONFIG_UART_BAUD must be 115200
//! CONFIG_DEBUG must be unset
//! CONFIG_LOG_LEVEL must be set
//! CONFIG_ASSERT must not be n
//! ```
//!
//! `unset` is `n`; `set` is anything but `n`; `must not be unset` is `must be set`, and `must not be set` is `must be unset`.
//! The quotes around a text are not part of it. Each rule gives PASS or FAIL. A symbol that is not in NEW is Not checked, never passed:
//! the name may be wrong, or a dependency has switched the symbol off. With rules the exit is theirs (0, 3 or 5); without, it is
//! 1 when the files differ and 0 when they do not.
//!
//! Devicetree: two final `zephyr.dts` files (preprocessed, no includes). Nodes are known by their path, such as
//! `/soc/serial@4000`, and a label is only said beside it. What is reported: nodes added and removed, and for a node in both,
//! each property added, removed or changed. `phandle` properties are not compared (the numbers are made again in each build).
//! Values are compared as written, with the white space made the same; `<0x10>` and `<16>` are two different values here, and are
//! reported. A file with braces that do not close is refused as cut off. Rules do not apply to devicetree.
//!
//! What this does not do: say what a changed setting changed in the firmware (its size, its behaviour). That is a second step.
//!
//! Exit 0 nothing differs or every rule passes, 1 files differ (no rules), 3 a rule fails, 5 a rule is not checked, 2 bad input.

use std::collections::BTreeMap;

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli config-diff OLD NEW [--rules FILE] [--json]\n\n  OLD NEW   two Kconfig files (.config, sdkconfig) or two final zephyr.dts files\n  --rules   Kconfig only: lines such as CONFIG_X must be y | must not be y | must be set | must be unset | must be 115200\n\nExit 0 nothing differs or every rule passes, 1 they differ, 3 a rule fails, 5 a rule is not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn is_dts(text: &str) -> bool {
    text.lines().map(str::trim).any(|l| l.starts_with("/dts-v1/") || l.starts_with("/ {") || l == "/{")
}

fn symbol_ok(s: &str) -> bool {
    s.starts_with("CONFIG_") && s.len() > 7 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(crate) type Config = BTreeMap<String, (usize, String)>;

pub(crate) fn kconfig(text: &str, name: &str) -> Result<Config, String> {
    let mut m = Config::new();
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let (sym, val) = if let Some(rest) = line.strip_prefix("# CONFIG_") {
            match rest.strip_suffix(" is not set") {
                Some(s) => (format!("CONFIG_{s}"), "n".to_string()),
                None => continue,
            }
        } else if line.starts_with('#') {
            continue;
        } else if let Some((s, v)) = line.split_once('=') {
            if v.trim().is_empty() {
                return Err(format!("{name}: line {n}: {} has no value", s.trim()));
            }
            (s.trim().to_string(), v.trim().to_string())
        } else {
            return Err(format!("{name}: line {n}: \"{line}\" is not CONFIG_X=value, \"# CONFIG_X is not set\" or a comment"));
        };
        if !symbol_ok(&sym) {
            return Err(format!("{name}: line {n}: \"{sym}\" is not a symbol (CONFIG_ and letters, digits, _)"));
        }
        if let Some((first, _)) = m.insert(sym.clone(), (n, val)) {
            return Err(format!("{name}: line {n}: {sym} is there twice (line {first})"));
        }
    }
    if m.is_empty() {
        return Err(format!("{name}: no CONFIG_ symbol in it. Is it a Kconfig file?"));
    }
    Ok(m)
}

pub(crate) fn number(v: &str) -> Option<i128> {
    let (neg, t) = v.strip_prefix('-').map_or((false, v), |r| (true, r));
    let n = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(h) => i128::from_str_radix(h, 16).ok()?,
        None => t.parse::<i128>().ok()?,
    };
    Some(if neg { -n } else { n })
}

fn same(a: &str, b: &str) -> bool {
    a == b || number(a).zip(number(b)).is_some_and(|(x, y)| x == y)
}

/// Whether a symbol has the value that a rule names. The quotes around a text are not part of it. A text "n" is a text,
/// not a symbol that is not set.
fn has(value: &str, wanted: &str) -> bool {
    fn bare(v: &str) -> &str {
        v.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(v)
    }
    same(value, wanted) || (bare(wanted) != "n" && bare(value) == bare(wanted))
}

fn rules(text: &str, name: &str) -> Result<Vec<(usize, String, Rule)>, String> {
    let mut out: Vec<(usize, String, Rule)> = vec![];
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let how = || format!("{name}: line {n}: write a rule as CONFIG_X must be y, must not be y, must be set or must be unset");
        let (sym, rest) = line.split_once(char::is_whitespace).ok_or_else(how)?;
        if !symbol_ok(sym) {
            return Err(format!("{name}: line {n}: \"{sym}\" is not a symbol (CONFIG_ and letters, digits, _)"));
        }
        let rest = rest.trim();
        let rule = if let Some(v) = rest.strip_prefix("must not be ") {
            match v.trim() {
                "unset" => Rule::Set,
                "set" => Rule::Is("n".into()),
                other => Rule::Not(other.to_string()),
            }
        } else if let Some(v) = rest.strip_prefix("must be ") {
            match v.trim() {
                "set" => Rule::Set,
                "unset" => Rule::Is("n".into()),
                other => Rule::Is(other.to_string()),
            }
        } else {
            return Err(how());
        };
        if matches!(&rule, Rule::Is(v) | Rule::Not(v) if v.is_empty()) {
            return Err(how());
        }
        if out.iter().any(|o| o.1 == sym && o.2 == rule) {
            return Err(format!("{name}: line {n}: this rule is there twice"));
        }
        out.push((n, sym.to_string(), rule));
    }
    if out.is_empty() {
        return Err(format!("{name}: no rule in it"));
    }
    Ok(out)
}

#[derive(PartialEq, Debug)]
enum Rule {
    Is(String),
    Not(String),
    Set,
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["rules"], &["json"], USAGE)?;
    let files = o.files(2, USAGE)?;
    let (a, b) = (field::read_text(&files[0])?, field::read_text(&files[1])?);
    let (na, nb) = (field::name_of(&files[0]), field::name_of(&files[1]));
    let (da, db) = (is_dts(&a), is_dts(&b));
    if da != db {
        return Err(format!("{na} and {nb} are not the same kind: one is a devicetree and one is not"));
    }
    let (mut head, mut facts, mut lines) = (vec![], vec![], vec![]);
    let differs;
    if da {
        if o.one("rules")?.is_some() {
            return Err("--rules is for Kconfig files; rules for a devicetree are not read".into());
        }
        let (x, y) = (dts(&a, &na)?, dts(&b, &nb)?);
        let d = dts_diff(&x, &y);
        differs = !d.lines.is_empty();
        facts.push(("kind".to_string(), "devicetree".to_string()));
        facts.push(("nodes".to_string(), format!("{} in {na}, {} in {nb}", x.nodes.len(), y.nodes.len())));
        facts.push(("nodes added, removed".to_string(), format!("{}, {}", d.added, d.removed)));
        facts.push(("properties added, removed, changed".to_string(), format!("{}, {}, {}", d.p_added, d.p_removed, d.p_changed)));
        head.extend(d.lines);
        if !differs {
            head.push("No node or property differs.".to_string());
        }
    } else {
        let (x, y) = (kconfig(&a, &na)?, kconfig(&b, &nb)?);
        let (mut added, mut removed, mut changed) = (vec![], vec![], vec![]);
        for (k, (_, v)) in &y {
            match x.get(k) {
                None => added.push(format!("added {k}={v}")),
                Some((_, ov)) if !same(ov, v) => changed.push(format!("changed {k}: {ov} -> {v}")),
                _ => {}
            }
        }
        for (k, (_, v)) in &x {
            if !y.contains_key(k) {
                removed.push(format!("removed {k} (was {v})"));
            }
        }
        differs = !(added.is_empty() && removed.is_empty() && changed.is_empty());
        facts.push(("kind".to_string(), "Kconfig".to_string()));
        facts.push(("symbols".to_string(), format!("{} in {na}, {} in {nb}", x.len(), y.len())));
        facts.push(("added, removed, changed".to_string(), format!("{}, {}, {}", added.len(), removed.len(), changed.len())));
        head.extend(changed);
        head.extend(added);
        head.extend(removed);
        if !differs {
            head.push("No symbol differs. A symbol that is not set is the same as n.".to_string());
        }
        if let Some(path) = o.one("rules")? {
            let rn = field::name_of(path);
            for (n, sym, rule) in rules(&field::read_text(path)?, &rn)? {
                let text = match &rule {
                    Rule::Is(v) => format!("{sym} must be {v}"),
                    Rule::Not(v) => format!("{sym} must not be {v}"),
                    Rule::Set => format!("{sym} must be set"),
                };
                let what = format!("{text} ({rn} line {n})");
                match y.get(&sym) {
                    None => lines.push(Line::open(&what, format!("{sym} is not in {nb}: its name may be wrong, or a dependency has switched it off"))),
                    Some((_, v)) => {
                        let ok = match &rule {
                            Rule::Is(w) => has(v, w),
                            Rule::Not(w) => !has(v, w),
                            Rule::Set => v != "n",
                        };
                        lines.push(Line::new(verdict(&what, None, format!("it is {v}"), None, None, "", answer(ok)), String::new()));
                    }
                }
            }
        }
    }
    let with_rules = !lines.is_empty();
    let out = Out { title: format!("Configuration {na} -> {nb}"), head, facts, lines, notes: vec!["a symbol is compared as written (numbers as numbers); not set is n; a symbol in one file only is added or removed".into()], differs: differs && !with_rules };
    Ok(field::finish(&out, o.flag("json")))
}

// ---- devicetree

pub(crate) struct Dts {
    pub(crate) nodes: BTreeMap<String, Node>,
}

#[derive(Default)]
pub(crate) struct Node {
    pub(crate) label: Option<String>,
    pub(crate) props: BTreeMap<String, String>,
}

struct DtsDiff {
    lines: Vec<String>,
    added: usize,
    removed: usize,
    p_added: usize,
    p_removed: usize,
    p_changed: usize,
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn dts(text: &str, name: &str) -> Result<Dts, String> {
    let (b, mut i) = (text.as_bytes(), 0usize);
    let mut stack: Vec<String> = vec![];
    let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
    let mut cur = String::new();
    let mut line = 1usize;
    let cut = |what: &str| format!("{name}: {what}. The file may be cut off");
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
        }
        // Comments and strings.
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            let end = text[i + 2..].find("*/").ok_or_else(|| cut(&format!("line {line}: a comment does not end")))?;
            line += text[i..i + 2 + end].matches('\n').count();
            i += end + 4;
            cur.push(' ');
            continue;
        }
        if c == b'"' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != b'"' {
                if b[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            if i >= b.len() {
                return Err(cut(&format!("line {line}: a string does not end")));
            }
            i += 1;
            cur.push_str(&text[start..i]);
            continue;
        }
        if c == b'&' && b.get(i + 1) == Some(&b'{') {
            let end = text[i..].find('}').ok_or_else(|| cut(&format!("line {line}: a path in &{{...}} does not end")))?;
            cur.push_str(&text[i..i + end + 1]);
            i += end + 1;
            continue;
        }
        match c {
            b'{' => {
                let header = squash(&cur);
                cur.clear();
                let words: Vec<&str> = header.split(' ').filter(|w| !w.is_empty()).collect();
                let label = words.iter().find(|w| w.ends_with(':')).map(|w| w.trim_end_matches(':').to_string());
                let nm = words.iter().rev().find(|w| !w.ends_with(':')).ok_or_else(|| format!("{name}: line {line}: a {{ with no node name"))?;
                let path = match stack.last() {
                    None => nm.to_string(),
                    Some(p) if p == "/" => format!("/{nm}"),
                    Some(p) => format!("{p}/{nm}"),
                };
                let node = nodes.entry(path.clone()).or_default();
                if node.label.is_none() {
                    node.label = label;
                }
                stack.push(path);
            }
            b'}' => {
                if !cur.trim().is_empty() {
                    return Err(format!("{name}: line {line}: a property without its ;"));
                }
                stack.pop().ok_or_else(|| format!("{name}: line {line}: a }} with no {{"))?;
            }
            b';' => {
                let st = squash(&cur);
                cur.clear();
                if st.is_empty() || st.starts_with('/') && !st.contains('=') && st != "/" {
                    // `/dts-v1/;`, `/plugin/;`, `/delete-node/ name;` and the like are not properties.
                    if st.starts_with("/delete-") && !stack.is_empty() {
                        return Err(format!("{name}: line {line}: \"{st}\" is not read: this file must be a final zephyr.dts"));
                    }
                } else if let Some(path) = stack.last() {
                    let (k, v) = match st.split_once('=') {
                        Some((k, v)) => (k.trim().to_string(), v.trim().to_string()),
                        None => (st.clone(), String::new()),
                    };
                    if let Some(n) = nodes.get_mut(path) {
                        n.props.insert(k, v);
                    }
                } else {
                    return Err(format!("{name}: line {line}: \"{st}\" is outside any node"));
                }
            }
            _ => {
                let ch = text[i..].chars().next().unwrap_or(' ');
                cur.push(ch);
                i += ch.len_utf8();
                continue;
            }
        }
        i += 1;
    }
    if !stack.is_empty() {
        return Err(cut(&format!("{} node{} not closed at the end", stack.len(), if stack.len() == 1 { " is" } else { "s are" })));
    }
    if !cur.trim().is_empty() {
        return Err(cut("text without its ; at the end"));
    }
    if nodes.is_empty() {
        return Err(format!("{name}: no node in it"));
    }
    Ok(Dts { nodes })
}

fn dts_diff(a: &Dts, b: &Dts) -> DtsDiff {
    let mut d = DtsDiff { lines: vec![], added: 0, removed: 0, p_added: 0, p_removed: 0, p_changed: 0 };
    let tag = |path: &str, n: &Node| n.label.as_ref().map_or(path.to_string(), |l| format!("{path} ({l})"));
    for (path, nb) in &b.nodes {
        match a.nodes.get(path) {
            None => {
                d.added += 1;
                d.lines.push(format!("added node {} with {} properties", tag(path, nb), nb.props.len()));
            }
            Some(na) => {
                for (k, v) in &nb.props {
                    if k == "phandle" || k == "linux,phandle" {
                        continue;
                    }
                    match na.props.get(k) {
                        None => {
                            d.p_added += 1;
                            d.lines.push(format!("{} added property {k}{}", tag(path, nb), if v.is_empty() { String::new() } else { format!(" = {v}") }));
                        }
                        Some(ov) if ov != v => {
                            d.p_changed += 1;
                            d.lines.push(format!("{} changed {k}: {} -> {}", tag(path, nb), if ov.is_empty() { "(set)" } else { ov }, if v.is_empty() { "(set)" } else { v }));
                        }
                        _ => {}
                    }
                }
                for (k, v) in &na.props {
                    if k != "phandle" && k != "linux,phandle" && !nb.props.contains_key(k) {
                        d.p_removed += 1;
                        d.lines.push(format!("{} removed property {k}{}", tag(path, nb), if v.is_empty() { String::new() } else { format!(" (was {v})") }));
                    }
                }
            }
        }
    }
    for (path, na) in &a.nodes {
        if !b.nodes.contains_key(path) {
            d.removed += 1;
            d.lines.push(format!("removed node {}", tag(path, na)));
        }
    }
    d
}

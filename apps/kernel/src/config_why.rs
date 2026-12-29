//! Did the settings asked for end up in the build, and which file set them:
//! `kernel-cli config-why FINAL.config FRAGMENT ...` (prj.conf, board conf, in the order the build applies them) or
//! `kernel-cli config-why FINAL.dts OVERLAY ...`.
//!
//! Kconfig: for each symbol a fragment sets, the last file that sets it, the files it overrides, and the value in the final
//! file. FAIL when the final value differs, or the symbol is not in the final file and was not asked to be off (a dependency is
//! not met, or the name is wrong). Devicetree overlays: each property under `&label` or a node path, held against the final
//! zephyr.dts; numbers are compared as numbers. A value with a macro or an expression in it is Not checked.
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::collections::BTreeMap;

use quarter_report::Answer;

use crate::config_diff::{Config, dts, kconfig, number};
use crate::field::{self, Line, Out, answer, name_of, read_text, verdict};

pub const USAGE: &str = "kernel-cli config-why FINAL FRAGMENT ... [--json]\n\n  FINAL     the final .config (sdkconfig) or zephyr.dts of the build\n  FRAGMENT  what was asked for, in the order the build applies it: .conf files, or .overlay files for a .dts\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn kconfig_lines(fin: &Config, asks: &BTreeMap<String, Vec<(String, usize, String)>>) -> Vec<Line> {
    let mut out = vec![];
    for (sym, by) in asks {
        let (file, line, want) = by.last().expect("one at least");
        let earlier: Vec<String> = by[..by.len() - 1].iter().map(|(f, l, v)| format!("{v} by {f} line {l}")).collect();
        let note = if earlier.is_empty() { String::new() } else { format!("overrides {}", earlier.join(", ")) };
        let what = format!("{sym}={want} ({file} line {line})");
        let same = |a: &str, b: &str| a == b || matches!((number(a), number(b)), (Some(x), Some(y)) if x == y);
        let (ok, found) = match fin.get(sym) {
            Some((_, v)) => (same(v, want), format!("the build has {v}")),
            None => (want == "n", "not in the final file".to_string()),
        };
        let why = match (ok, fin.contains_key(sym)) {
            (true, _) => note,
            (false, false) => "a dependency of it is not met, or the name is wrong".into(),
            (false, true) => "another file, a select or a dependency changed it".into(),
        };
        out.push(Line::new(verdict(&what, None, found, None, None, "", answer(ok)), why));
    }
    out
}

/// A property value made comparable: cells and numbers as numbers; None when it holds a macro or an expression.
fn cells(v: &str) -> Option<String> {
    if v.starts_with('"') {
        return Some(v.to_string());
    }
    let spaced = v.replace('<', " < ").replace('>', " > ").replace(',', " , ");
    let mut out = vec![];
    for w in spaced.split_whitespace() {
        if let Some(n) = number(w) {
            out.push(n.to_string());
        } else if matches!(w, "<" | ">" | ",") || w.starts_with('&') || w.starts_with('"') || w.starts_with('[') || w.ends_with(']') {
            out.push(w.to_string());
        } else {
            return None;
        }
    }
    Some(out.join(" "))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &[], &["json"], USAGE)?;
    let [final_path, fragments @ ..] = o.pos.as_slice() else { return Err(format!("the final file and at least one fragment are needed\n\n{USAGE}")) };
    if fragments.is_empty() {
        return Err(format!("at least one fragment is needed\n\n{USAGE}"));
    }
    let final_text = read_text(final_path)?;
    if !final_text.ends_with('\n') {
        return Err(format!("{final_path} does not end with a line end: it may be cut off"));
    }
    let is_dts = final_path.ends_with(".dts");
    let lines = if is_dts {
        let fin = dts(&final_text, &name_of(final_path))?;
        let by_label: BTreeMap<&str, &str> = fin.nodes.iter().filter_map(|(p, n)| Some((n.label.as_deref()?, p.as_str()))).collect();
        // (node, property) -> who asked, in order
        let mut asks: BTreeMap<(String, String), Vec<(String, String)>> = BTreeMap::new();
        let mut lines = vec![];
        for f in fragments {
            let text = read_text(f)?;
            let name = name_of(f);
            if text.contains("/delete-") {
                lines.push(Line::open(&format!("Deletions in {name}"), "/delete-property/ and /delete-node/ are not followed"));
            }
            // A header only names numbers; any other file that is included can set properties, and is not read.
            for l in text.lines().map(str::trim).filter(|l| l.starts_with("#include") || l.starts_with("/include/")) {
                if !l.trim_end_matches(['>', '"', ' ']).ends_with(".h") {
                    lines.push(Line::open(&format!("{l} in {name}"), "the included file is not read: give it as a file of its own, before this one"));
                }
            }
            let kept: String = text.lines().filter(|l| !l.trim_start().starts_with("#include") && !l.trim_start().starts_with("/include/") && !l.contains("/delete-")).map(|l| format!("{l}\n")).collect();
            let over = dts(&kept, &name)?;
            for (path, node) in &over.nodes {
                for (k, v) in &node.props {
                    asks.entry((path.clone(), k.clone())).or_default().push((name.clone(), v.clone()));
                }
            }
        }
        for ((path, prop), by) in asks {
            let (file, want) = by.last().expect("one at least");
            let what = format!("{path} {prop} = {want} ({file})");
            let (head, rest) = path.split_once('/').map_or((path.as_str(), None), |(h, r)| (h, Some(r)));
            let full = if let Some(label) = head.strip_prefix('&') {
                let Some(base) = by_label.get(label) else {
                    lines.push(Line::new(verdict(&what, None, format!("no node has the label {label}"), None, None, "", Answer::Crossed), "the overlay names a node that is not in the build"));
                    continue;
                };
                rest.map_or_else(|| (*base).to_string(), |r| format!("{base}/{r}"))
            } else {
                path.clone()
            };
            let Some(node) = fin.nodes.get(&full) else {
                lines.push(Line::new(verdict(&what, None, format!("no node {full}"), None, None, "", Answer::Crossed), "the node is not in the build"));
                continue;
            };
            let Some(have) = node.props.get(&prop) else {
                lines.push(Line::new(verdict(&what, None, "not in the node".into(), None, None, "", Answer::Crossed), "the overlay did not reach the build"));
                continue;
            };
            let found = format!("the build has {}", if have.is_empty() { "it" } else { have });
            lines.push(match (cells(want), cells(have)) {
                _ if want == have => Line::new(verdict(&what, None, found, None, None, "", Answer::Held), ""),
                (Some(a), Some(b)) => Line::new(verdict(&what, None, found, None, None, "", answer(a == b)), if a == b { "" } else { "a later file or the board's own tree won" }),
                _ => Line::open(&what, format!("the value holds a macro or an expression, which only the preprocessor can work out ({found})")),
            });
        }
        lines
    } else {
        let fin = kconfig(&final_text, &name_of(final_path))?;
        let mut asks: BTreeMap<String, Vec<(String, usize, String)>> = BTreeMap::new();
        for f in fragments {
            let text = read_text(f)?;
            let name = name_of(f);
            for (sym, (line, v)) in kconfig(&text, &name)? {
                asks.entry(sym).or_default().push((name.clone(), line, v));
            }
        }
        kconfig_lines(&fin, &asks)
    };
    if lines.is_empty() {
        return Err("the fragments set nothing".into());
    }
    let out = Out {
        title: "Settings asked for, and what the build has".into(),
        head: vec![],
        facts: vec![("Final".into(), name_of(final_path)), ("Asked in".into(), fragments.iter().map(|f| name_of(f)).collect::<Vec<_>>().join(", "))],
        lines,
        notes: vec!["The fragments are applied in the order given. Which Kconfig dependency is not met is not worked out.".into()],
        differs: false,
    };
    Ok(field::finish_with(&out, o.flag("json"), vec![]))
}

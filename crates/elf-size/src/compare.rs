//! What changed between two builds.

use std::collections::BTreeMap;

use crate::{Binding, Class, Elf, Files, Stacks, Use, total};

/// One thing in two builds, in bytes. None where it does not exist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub name: String,
    /// The source file, for what is known by one.
    pub file: Option<String>,
    pub before: Option<u64>,
    pub after: Option<u64>,
}

impl Change {
    /// Bytes more than before, or fewer.
    pub fn delta(&self) -> i128 {
        i128::from(self.after.unwrap_or(0)) - i128::from(self.before.unwrap_or(0))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Difference {
    pub before: Use,
    pub after: Use,
    /// Only what has another size now, the largest change first. The same for the symbols.
    pub sections: Vec<Change>,
    pub symbols: Vec<Change>,
}

/// A name without what a compiler numbers anew in each build: the hash at the end of a Rust name, `count.1234` of GCC,
/// `.llvm.123` and `.lto_priv.0`. What says something stays, as `.constprop` and `.cold`.
pub fn plain_name(name: &str) -> String {
    let mut parts = name.split('.');
    let mut out = parts.next().unwrap_or_default().to_string();
    for p in parts {
        let number = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
        if !(number || p == "llvm" || p == "lto_priv") {
            out.push('.');
            out.push_str(p);
        }
    }
    // The older way of Rust: _ZN4core3fmt5Write17h0123456789abcdefE
    let hash = out.strip_suffix('E').and_then(|s| s.len().checked_sub(19)).filter(|at| {
        out.starts_with("_ZN")
            && out.as_bytes()[*at..].starts_with(b"17h")
            && out.as_bytes()[at + 3..at + 19].iter().all(u8::is_ascii_hexdigit)
    });
    if let Some(at) = hash {
        out.truncate(at);
        out.push('E');
    }
    out
}

type Key = (String, Option<String>);
type Pair<V> = (Key, Option<V>, Option<V>);
/// What only one of the two has.
type Lone<V> = (Vec<(Key, V)>, Vec<(Key, V)>);

/// Finds the same thing in both. What is left over is tried again by `short`, where that fits one on each side.
fn pair<V>(before: BTreeMap<Key, V>, mut after: BTreeMap<Key, V>, short: impl Fn(&Key) -> String) -> Vec<Pair<V>> {
    let mut out = Vec::new();
    let mut lone: BTreeMap<String, Lone<V>> = BTreeMap::new();
    for (k, v) in before {
        match after.remove(&k) {
            Some(w) => out.push((k, Some(v), Some(w))),
            None => lone.entry(short(&k)).or_default().0.push((k, v)),
        }
    }
    for (k, v) in after {
        lone.entry(short(&k)).or_default().1.push((k, v));
    }
    for (mut b, mut a) in lone.into_values() {
        if b.len() == 1 && a.len() == 1 {
            let ((_, v), (k, w)) = (b.remove(0), a.remove(0));
            out.push((k, Some(v), Some(w)));
        } else {
            out.extend(b.into_iter().map(|(k, v)| (k, Some(v), None)));
            out.extend(a.into_iter().map(|(k, w)| (k, None, Some(w))));
        }
    }
    out
}

fn changes(pairs: Vec<Pair<u64>>) -> Vec<Change> {
    let mut all: Vec<Change> = pairs
        .into_iter()
        .filter(|(_, b, a)| b != a)
        .map(|((name, file), before, after)| Change { name, file, before, after })
        .collect();
    all.sort_by(|a, b| {
        let key = |c: &Change| (std::cmp::Reverse(c.delta().unsigned_abs()), c.name.clone(), c.file.clone());
        key(a).cmp(&key(b))
    });
    all
}

/// Two builds by section and by symbol. It looks at sizes: code that changed and kept its size is not seen.
///
/// Symbols are told by [`plain_name`], local ones also by their source file. Several with one name are added up.
pub fn compare(before: &Elf, after: &Elf) -> Difference {
    let sections = |e: &Elf| {
        let mut out: BTreeMap<Key, u64> = BTreeMap::new();
        for s in e.sections.iter().filter(|s| s.class != Class::NotLoaded && s.size > 0) {
            let n = out.entry((s.name.clone(), None)).or_default();
            *n = n.saturating_add(s.size);
        }
        out
    };
    let symbols = |e: &Elf| {
        let mut out: BTreeMap<Key, u64> = BTreeMap::new();
        for s in e.pieces() {
            if s.section.is_none_or(|i| e.sections[i].class == Class::NotLoaded) {
                continue;
            }
            let file = s.file.clone().filter(|_| s.binding == Binding::Local);
            let n = out.entry((plain_name(&s.name), file)).or_default();
            *n = n.saturating_add(s.size);
        }
        out
    };
    Difference {
        before: total(before),
        after: total(after),
        sections: changes(pair(sections(before), sections(after), |k| k.0.clone())),
        symbols: changes(pair(symbols(before), symbols(after), |k| k.0.clone())),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileChange {
    pub name: String,
    pub before: Option<Use>,
    pub after: Option<Use>,
}

impl FileChange {
    /// Bytes of flash and of RAM more than before, or fewer.
    pub fn delta(&self) -> (i128, i128) {
        let (b, a) = (self.before.unwrap_or_default(), self.after.unwrap_or_default());
        (i128::from(a.flash) - i128::from(b.flash), i128::from(a.ram) - i128::from(b.ram))
    }
}

fn last_part(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).into()
}

/// Two builds by compiled file, the largest change first. A file that lies in another folder now is found by its name, if
/// only one has that name.
pub fn compare_files(before: &Files, after: &Files) -> Vec<FileChange> {
    let map = |f: &Files| f.files.iter().map(|f| ((f.name.clone(), None), f.bytes)).collect::<BTreeMap<Key, Use>>();
    let mut all: Vec<FileChange> = pair(map(before), map(after), |k| last_part(&k.0))
        .into_iter()
        .filter(|(_, b, a)| b != a)
        .map(|((name, _), before, after)| FileChange { name, before, after })
        .collect();
    all.sort_by_key(|c| {
        let (flash, ram) = c.delta();
        (std::cmp::Reverse(flash.unsigned_abs() + ram.unsigned_abs()), c.name.clone())
    });
    all
}

/// The stack of each function in two builds, the largest change first. Of several with one name in one file the largest
/// counts.
pub fn compare_stacks(before: &Stacks, after: &Stacks) -> Vec<Change> {
    let map = |s: &Stacks| {
        let mut out: BTreeMap<Key, u64> = BTreeMap::new();
        for f in &s.frames {
            let n = out.entry((plain_name(&f.function), Some(f.path.clone()))).or_default();
            *n = f.bytes.max(*n);
        }
        out
    };
    changes(pair(map(before), map(after), |k| format!("{}\t{}", last_part(k.1.as_deref().unwrap_or("")), k.0)))
}

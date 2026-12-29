//! A settings struct that changed between two versions of the firmware, and the migration of what a device stored:
//! `kernel-cli migrate --old LAYOUT --new LAYOUT --rules RULES [--image OLD.bin --expect VALUES [--out NEW.bin]] [--json]`.
//!
//! A layout file describes the struct as it is stored (nothing is read from a compiler):
//!
//! ```text
//! # made-up layout, version 1
//! endian little
//! size 12
//! version u16 @0 = 1
//! baud    u32 @4 = 115200
//! gain    f32 @8 = 1.5
//! ```
//!
//! `endian` (little or big) and `size` (bytes) are needed. A field is `NAME TYPE [@OFFSET] [= DEFAULT]`. TYPE is `u8 i8 u16 i16 u32 i32 u64
//! i64 f32 f64` or `bytesN` (N raw bytes). With no `@OFFSET` the field follows the one before it with no gap ("in order": a compiler that pads
//! needs the offsets written). A default is a number (`0x` for hex) or, for `bytesN`, `0x` and 2N hex digits. A field outside the size, two
//! fields that overlap, a name twice, a default that does not fit its type are refused with the line.
//!
//! The rules say how each change is carried over, one line each (`#` starts a comment; a file of only comments is for two layouts that
//! need none):
//! - `move NAME` the field has the same name and type and another offset in the new layout;
//! - `drop NAME` a field of the old layout is not in the new one, and its value is no longer needed;
//! - `rename OLD NEW` the field is the same under another name (this covers a move that comes with it, not a change of type);
//! - `convert NAME exact|saturate|pad|truncate` the type changed (NAME is the new name): `exact` fails when the value does not
//!   fit or loses digits; `saturate` clamps one integer into another; `pad` (more bytes, zeros after) and `truncate` (fewer bytes, the cut
//!   part must be zero) are for `bytesN`. Numbers and bytes are not converted into each other;
//! - `default NAME [VALUE]` a field that is only in the new layout takes VALUE (a number of its type), or with no value the default of the
//!   new layout;
//! - `set NAME VALUE` after the migration the field holds VALUE whatever it held (the version number of the struct, for one).
//!
//! Every change between the layouts must be covered by a rule that fits it: an uncovered change FAILS (with the line to write). A rule that
//! covers nothing is told. With `--image` (a made-up image of the old struct, exactly its size) and `--expect` (lines `NAME = VALUE`, for the
//! fields of the new layout) the rules are run on the image, and each migrated value is held against what it must be: PASS, FAIL, or Not
//! checked when no value was typed for it, when a rule is missing, or when the old image holds non-zero bytes that no field of the old layout
//! owns (the layout may be incomplete). A float is compared as its type stores it. `--out` writes the new image when every value passed.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 1 only old rules told, 2 bad input.

use std::collections::BTreeMap;

use serde_json::json;

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli migrate --old LAYOUT --new LAYOUT --rules RULES [--image OLD.bin --expect VALUES [--out NEW.bin]] [--json]\n\n  LAYOUT   endian little|big, size N, then NAME TYPE [@OFFSET] [= DEFAULT] (u8 i8 u16 i16 u32 i32 u64 i64 f32 f64 bytesN)\n  RULES    move NAME | drop NAME | rename OLD NEW | convert NAME exact|saturate|pad|truncate | default NAME [VALUE] | set NAME VALUE\n  --image  a made-up image of the old struct, exactly as big as the old layout says\n  --expect lines NAME = VALUE: what each field of the new layout must hold after the migration\n\nExit 0 all pass, 3 one failed (a change no rule covers, a wrong value), 5 one not checked, 1 old rules, 2 bad input.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ty {
    U(u32),
    I(u32),
    F32,
    F64,
    Bytes(usize),
}

impl Ty {
    fn size(self) -> usize {
        match self {
            Ty::U(b) | Ty::I(b) => (b / 8) as usize,
            Ty::F32 => 4,
            Ty::F64 => 8,
            Ty::Bytes(n) => n,
        }
    }
    fn name(self) -> String {
        match self {
            Ty::U(b) => format!("u{b}"),
            Ty::I(b) => format!("i{b}"),
            Ty::F32 => "f32".into(),
            Ty::F64 => "f64".into(),
            Ty::Bytes(n) => format!("bytes{n}"),
        }
    }
    fn int_range(self) -> Option<(i128, i128)> {
        match self {
            Ty::U(b) => Some((0, (1i128 << b) - 1)),
            Ty::I(b) => Some((-(1i128 << (b - 1)), (1i128 << (b - 1)) - 1)),
            _ => None,
        }
    }
    fn is_float(self) -> bool {
        matches!(self, Ty::F32 | Ty::F64)
    }
}

fn parse_ty(s: &str) -> Option<Ty> {
    Some(match s {
        "u8" => Ty::U(8),
        "u16" => Ty::U(16),
        "u32" => Ty::U(32),
        "u64" => Ty::U(64),
        "i8" => Ty::I(8),
        "i16" => Ty::I(16),
        "i32" => Ty::I(32),
        "i64" => Ty::I(64),
        "f32" => Ty::F32,
        "f64" => Ty::F64,
        _ => {
            let n: usize = s.strip_prefix("bytes")?.parse().ok()?;
            if n == 0 || n > 4096 {
                return None;
            }
            Ty::Bytes(n)
        }
    })
}

#[derive(Clone, PartialEq, Debug)]
enum V {
    I(i128),
    F(f64),
    B(Vec<u8>),
}

fn show(v: &V, ty: Ty) -> String {
    match v {
        V::I(i) => i.to_string(),
        V::F(f) => if ty == Ty::F32 { format!("{}", *f as f32) } else { format!("{f}") },
        V::B(b) => format!("0x{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>()),
    }
}

fn parse_value(s: &str, ty: Ty) -> Result<V, String> {
    match ty {
        Ty::Bytes(n) => {
            let h = s.strip_prefix("0x").ok_or_else(|| format!("\"{s}\" is not bytes: write 0x and {} hex digits", 2 * n))?;
            if h.len() != 2 * n || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!("\"{s}\" is not {} hex digits after 0x", 2 * n));
            }
            Ok(V::B((0..n).map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap_or(0)).collect()))
        }
        Ty::F32 | Ty::F64 => {
            let f = field::float(s)?;
            if ty == Ty::F32 && !(f as f32).is_finite() {
                return Err(format!("\"{s}\" does not fit an f32"));
            }
            Ok(V::F(if ty == Ty::F32 { f64::from(f as f32) } else { f }))
        }
        _ => {
            let (neg, t) = s.strip_prefix('-').map_or((false, s), |r| (true, r));
            let n: i128 = if let Some(h) = t.strip_prefix("0x") { i128::from_str_radix(h, 16).map_err(|_| format!("\"{s}\" is not a number"))? } else if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) { t.parse().map_err(|_| format!("\"{s}\" is not a number"))? } else { return Err(format!("\"{s}\" is not a whole number")) };
            let n = if neg { -n } else { n };
            let (lo, hi) = ty.int_range().unwrap_or((0, 0));
            if n < lo || n > hi {
                return Err(format!("{s} does not fit {} ({lo} to {hi})", ty.name()));
            }
            Ok(V::I(n))
        }
    }
}

fn decode(img: &[u8], off: usize, ty: Ty, big: bool) -> V {
    let bytes = &img[off..off + ty.size()];
    let mut u: u128 = 0;
    if !matches!(ty, Ty::Bytes(_)) {
        if big {
            for b in bytes {
                u = (u << 8) | u128::from(*b);
            }
        } else {
            for b in bytes.iter().rev() {
                u = (u << 8) | u128::from(*b);
            }
        }
    }
    match ty {
        Ty::U(_) => V::I(u as i128),
        Ty::I(b) => {
            let i = u as i128;
            V::I(if i >= 1i128 << (b - 1) { i - (1i128 << b) } else { i })
        }
        Ty::F32 => V::F(f64::from(f32::from_bits(u as u32))),
        Ty::F64 => V::F(f64::from_bits(u as u64)),
        Ty::Bytes(_) => V::B(bytes.to_vec()),
    }
}

fn encode(v: &V, ty: Ty, big: bool) -> Vec<u8> {
    let n = ty.size();
    let u: u128 = match (v, ty) {
        (V::B(b), _) => return b.clone(),
        (V::I(i), _) => (*i as u128) & ((1u128 << (8 * n)) - 1),
        (V::F(f), Ty::F32) => u128::from((*f as f32).to_bits()),
        (V::F(f), _) => u128::from(f.to_bits()),
    };
    let le: Vec<u8> = (0..n).map(|i| ((u >> (8 * i)) & 0xff) as u8).collect();
    if big { le.into_iter().rev().collect() } else { le }
}

struct Field {
    name: String,
    ty: Ty,
    off: usize,
    def: Option<V>,
}

struct Layout {
    file: String,
    big: bool,
    size: usize,
    fields: Vec<Field>,
}

impl Layout {
    fn find(&self, n: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == n)
    }
}

fn read_layout(path: &str) -> Result<Layout, String> {
    let file = field::name_of(path);
    let text = field::read_text(path)?;
    if !text.ends_with('\n') {
        return Err(format!("{file}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    let (mut big, mut size): (Option<bool>, Option<usize>) = (None, None);
    let mut fields: Vec<Field> = vec![];
    let mut next = 0usize;
    for (i, l) in text.lines().enumerate() {
        let n = i + 1;
        let t = l.split('#').next().unwrap_or("").trim();
        if t.is_empty() {
            continue;
        }
        let w: Vec<&str> = t.split_whitespace().collect();
        let e = |m: String| format!("{file}: line {n}: {m}");
        match w[0] {
            "endian" => {
                if big.is_some() {
                    return Err(e("endian is given twice".into()));
                }
                big = Some(match w.get(1).copied() {
                    Some("little") if w.len() == 2 => false,
                    Some("big") if w.len() == 2 => true,
                    _ => return Err(e("write endian little or endian big".into())),
                });
            }
            "size" => {
                if size.is_some() {
                    return Err(e("size is given twice".into()));
                }
                size = Some(w.get(1).filter(|_| w.len() == 2).and_then(|s| s.parse::<usize>().ok()).filter(|s| *s > 0 && *s <= 1 << 20).ok_or_else(|| e("write size and a whole number of bytes, 1 or more".into()))?);
            }
            name => {
                if !name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    return Err(e(format!("\"{name}\" is not a field name or a known word (endian, size)")));
                }
                if fields.iter().any(|f| f.name == name) {
                    return Err(e(format!("the field {name} is there twice")));
                }
                let ty = w.get(1).and_then(|s| parse_ty(s)).ok_or_else(|| e(format!("the type of {name} is missing or not known (u8 i8 u16 i16 u32 i32 u64 i64 f32 f64 bytesN)")))?;
                let (mut off, mut def_text): (Option<usize>, Option<String>) = (None, None);
                let mut k = 2;
                while k < w.len() {
                    if let Some(o) = w[k].strip_prefix('@') {
                        let o = o.strip_prefix("0x").map_or_else(|| o.parse::<usize>().ok(), |h| usize::from_str_radix(h, 16).ok());
                        if off.is_some() {
                            return Err(e("the offset is there twice".into()));
                        }
                        off = Some(o.ok_or_else(|| e(format!("the offset {} is not a whole number", w[k])))?);
                    } else if w[k] == "=" {
                        k += 1;
                        def_text = Some(w.get(k).ok_or_else(|| e("a = needs a value after it".into()))?.to_string());
                    } else if let Some(d) = w[k].strip_prefix('=') {
                        def_text = Some(d.to_string());
                    } else {
                        return Err(e(format!("\"{}\" is not read: write NAME TYPE [@OFFSET] [= DEFAULT]", w[k])));
                    }
                    k += 1;
                }
                let off = off.unwrap_or(next);
                let def = def_text.map(|d| parse_value(&d, ty).map_err(|m| e(format!("the default of {name}: {m}")))).transpose()?;
                next = off + ty.size();
                fields.push(Field { name: name.to_string(), ty, off, def });
            }
        }
    }
    let big = big.ok_or_else(|| format!("{file}: endian is needed (little or big): it is not guessed"))?;
    let size = size.ok_or_else(|| format!("{file}: size is needed"))?;
    if fields.is_empty() {
        return Err(format!("{file}: no field is described"));
    }
    for f in &fields {
        if f.off + f.ty.size() > size {
            return Err(format!("{file}: the field {} ends at byte {}, past the size {size}", f.name, f.off + f.ty.size()));
        }
    }
    let mut sorted: Vec<&Field> = fields.iter().collect();
    sorted.sort_by_key(|f| f.off);
    for p in sorted.windows(2) {
        if p[0].off + p[0].ty.size() > p[1].off {
            return Err(format!("{file}: the fields {} and {} overlap", p[0].name, p[1].name));
        }
    }
    Ok(Layout { file, big, size, fields })
}

#[derive(Clone, Debug)]
enum Rule {
    Move(String),
    Drop(String),
    Rename(String, String),
    Convert(String, String),
    Default(String, Option<String>),
    Set(String, String),
}

fn rule_text(r: &Rule) -> String {
    match r {
        Rule::Move(a) => format!("move {a}"),
        Rule::Drop(a) => format!("drop {a}"),
        Rule::Rename(a, b) => format!("rename {a} {b}"),
        Rule::Convert(a, m) => format!("convert {a} {m}"),
        Rule::Default(a, None) => format!("default {a}"),
        Rule::Default(a, Some(v)) => format!("default {a} {v}"),
        Rule::Set(a, v) => format!("set {a} {v}"),
    }
}

fn read_rules(path: &str) -> Result<Vec<(usize, Rule)>, String> {
    let file = field::name_of(path);
    let text = field::read_text(path)?;
    if !text.ends_with('\n') {
        return Err(format!("{file}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    let mut out: Vec<(usize, Rule)> = vec![];
    for (i, l) in text.lines().enumerate() {
        let n = i + 1;
        let t = l.split('#').next().unwrap_or("").trim();
        if t.is_empty() {
            continue;
        }
        let w: Vec<&str> = t.split_whitespace().collect();
        let e = |m: String| format!("{file}: line {n}: {m}");
        let rule = match (w[0], w.len()) {
            ("move", 2) => Rule::Move(w[1].into()),
            ("drop", 2) => Rule::Drop(w[1].into()),
            ("rename", 3) => Rule::Rename(w[1].into(), w[2].into()),
            ("convert", 3) => {
                if !matches!(w[2], "exact" | "saturate" | "pad" | "truncate") {
                    return Err(e(format!("the mode {} is not known: write exact, saturate, pad or truncate", w[2])));
                }
                Rule::Convert(w[1].into(), w[2].into())
            }
            ("default", 2) => Rule::Default(w[1].into(), None),
            ("default", 3) => Rule::Default(w[1].into(), Some(w[2].into())),
            ("set", 3) => Rule::Set(w[1].into(), w[2].into()),
            ("move" | "drop" | "rename" | "convert" | "default" | "set", c) => return Err(e(format!("{} has the wrong number of words ({} after the verb)", w[0], c - 1))),
            (v, _) => return Err(e(format!("the word {v} is not a rule: write move, drop, rename, convert, default or set"))),
        };
        let key = |r: &Rule| match r {
            Rule::Move(a) => format!("move {a}"),
            Rule::Drop(a) => format!("drop {a}"),
            Rule::Rename(a, _) => format!("rename {a}"),
            Rule::Convert(a, _) => format!("convert {a}"),
            Rule::Default(a, _) => format!("default {a}"),
            Rule::Set(a, _) => format!("set {a}"),
        };
        if let Some((first, _)) = out.iter().find(|(_, r)| key(r) == key(&rule)) {
            return Err(e(format!("the same rule (\"{}\") is in line {first} already", key(&rule))));
        }
        if let Rule::Rename(_, to) = &rule {
            if let Some((first, _)) = out.iter().find(|(_, r)| matches!(r, Rule::Rename(_, b) if b == to)) {
                return Err(e(format!("line {first} renames another field to {to} already: only one value can be kept there")));
            }
        }
        out.push((n, rule));
    }
    Ok(out)
}

fn read_expect(path: &str, new: &Layout) -> Result<BTreeMap<String, V>, String> {
    let file = field::name_of(path);
    let text = field::read_text(path)?;
    if !text.ends_with('\n') {
        return Err(format!("{file}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    let mut out = BTreeMap::new();
    for (i, l) in text.lines().enumerate() {
        let n = i + 1;
        let t = l.split('#').next().unwrap_or("").trim();
        if t.is_empty() {
            continue;
        }
        let (name, val) = t.split_once('=').ok_or_else(|| format!("{file}: line {n}: write NAME = VALUE"))?;
        let (name, val) = (name.trim(), val.trim());
        let f = new.find(name).ok_or_else(|| format!("{file}: line {n}: {name} is not a field of the new layout"))?;
        if out.contains_key(name) {
            return Err(format!("{file}: line {n}: {name} is there twice"));
        }
        out.insert(name.to_string(), parse_value(val, f.ty).map_err(|m| format!("{file}: line {n}: {name}: {m}"))?);
    }
    if out.is_empty() {
        return Err(format!("{file}: no value is written"));
    }
    Ok(out)
}

/// Whether a conversion mode fits the two types.
fn mode_fits(from: Ty, to: Ty, mode: &str) -> Result<(), String> {
    match (from, to, mode) {
        (Ty::Bytes(a), Ty::Bytes(b), "pad") if b > a => Ok(()),
        (Ty::Bytes(a), Ty::Bytes(b), "truncate") if b < a => Ok(()),
        (Ty::Bytes(_), Ty::Bytes(_), m) => Err(format!("{m} does not fit {} to {}: use pad to grow, truncate to shrink", from.name(), to.name())),
        (Ty::Bytes(_), _, _) | (_, Ty::Bytes(_), _) => Err("bytes and numbers are not converted into each other".into()),
        (_, _, "pad" | "truncate") => Err(format!("{mode} is for bytesN, not {} to {}", from.name(), to.name())),
        (a, b, "saturate") if a.int_range().is_some() && b.int_range().is_some() => Ok(()),
        (_, _, "saturate") => Err("saturate is for one integer type into another".into()),
        (_, _, _) => Ok(()),
    }
}

fn convert(v: &V, from: Ty, to: Ty, mode: &str) -> Result<V, String> {
    match (v, to) {
        (V::B(b), Ty::Bytes(n)) => {
            if n >= b.len() {
                let mut o = b.clone();
                o.resize(n, 0);
                Ok(V::B(o))
            } else if b[n..].iter().all(|x| *x == 0) {
                Ok(V::B(b[..n].to_vec()))
            } else {
                Err("the part that is cut off is not all zero".into())
            }
        }
        (V::I(i), t) if t.int_range().is_some() => {
            let (lo, hi) = t.int_range().unwrap_or((0, 0));
            if *i >= lo && *i <= hi {
                Ok(V::I(*i))
            } else if mode == "saturate" {
                Ok(V::I((*i).clamp(lo, hi)))
            } else {
                Err(format!("{i} does not fit {} ({lo} to {hi})", to.name()))
            }
        }
        (V::I(i), Ty::F32) => {
            let f = *i as f32;
            if f.is_finite() && f as i128 == *i { Ok(V::F(f64::from(f))) } else { Err(format!("{i} is not exact in f32")) }
        }
        (V::I(i), Ty::F64) => {
            let f = *i as f64;
            if f as i128 == *i { Ok(V::F(f)) } else { Err(format!("{i} is not exact in f64")) }
        }
        (V::F(f), t) if t.int_range().is_some() => {
            let (lo, hi) = t.int_range().unwrap_or((0, 0));
            if !f.is_finite() || f.fract() != 0.0 || f.abs() > 1e30 {
                return Err(format!("{} is not a whole number", show(v, from)));
            }
            let i = *f as i128;
            if i < lo || i > hi { Err(format!("{i} does not fit {} ({lo} to {hi})", to.name())) } else { Ok(V::I(i)) }
        }
        (V::F(f), Ty::F32) => {
            let g = *f as f32;
            if f64::from(g) == *f { Ok(V::F(*f)) } else { Err(format!("{f} loses digits in f32")) }
        }
        (V::F(f), _) => Ok(V::F(*f)),
        _ => Err("this conversion is not offered".into()),
    }
}

enum Plan {
    Copy { old: usize, mode: Option<String> },
    Default(V, String),
    None(String),
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["old", "new", "rules", "image", "expect", "out"], &["json"], USAGE)?;
    let (old, new) = (read_layout(o.need("old", USAGE)?)?, read_layout(o.need("new", USAGE)?)?);
    let rules = read_rules(o.need("rules", USAGE)?)?;
    let (image_path, expect_path) = (o.one("image")?, o.one("expect")?);
    if image_path.is_some() != expect_path.is_some() {
        return Err(format!("--image and --expect go together: the image is run, and each value is held against what you typed\n\n{USAGE}"));
    }
    if o.one("out")?.is_some() && image_path.is_none() {
        return Err(format!("--out needs --image and --expect\n\n{USAGE}"));
    }
    let image: Option<Vec<u8>> = match image_path {
        Some(p) => {
            let b = std::fs::read(p).map_err(|e| format!("{p} cannot be read: {e}"))?;
            if b.len() != old.size {
                return Err(format!("{}: the image has {} bytes and the old layout {} says {}: it is cut off, or it is another layout", field::name_of(p), b.len(), old.file, old.size));
            }
            Some(b)
        }
        None => None,
    };
    let expect = expect_path.map(|p| read_expect(p, &new)).transpose()?;
    let mut used = vec![false; rules.len()];
    let find_rule = |pred: &dyn Fn(&Rule) -> bool| rules.iter().position(|(_, r)| pred(r));
    let mut lines: Vec<Line> = vec![];
    let mut rows = vec![];
    let mut plans: BTreeMap<String, Plan> = BTreeMap::new();
    let mut matched_new: Vec<String> = vec![];
    let mut unchanged = 0usize;
    for of in &old.fields {
        let renamed_to = find_rule(&|r| matches!(r, Rule::Rename(a, _) if a == &of.name)).map(|i| {
            used[i] = true;
            match &rules[i].1 {
                Rule::Rename(_, b) => (b.clone(), rules[i].0),
                _ => (String::new(), 0),
            }
        });
        let target = renamed_to.as_ref().map_or(of.name.clone(), |(b, _)| b.clone());
        let what = format!("Field {}", of.name);
        // A rename gives the name of this field to the value of another, so this value has no place.
        let taken = renamed_to.is_none() && rules.iter().any(|(_, r)| matches!(r, Rule::Rename(a, b) if b == &of.name && a != b && old.find(a).is_some()));
        let gone = if taken { "is lost: a rename gives its name to another field" } else { "is not in the new layout" };
        let Some(nf) = new.find(&target).filter(|_| !taken) else {
            // Lost.
            match find_rule(&|r| matches!(r, Rule::Drop(a) if a == &of.name)) {
                Some(i) => {
                    used[i] = true;
                    lines.push(Line::new(verdict(&what, None, format!("{} at offset {} is lost", of.ty.name(), of.off), None, None, "", answer(true)), format!("dropped by the rule in line {}", rules[i].0)));
                }
                None => lines.push(Line::new(verdict(&what, None, format!("{} at offset {} {gone}", of.ty.name(), of.off), None, None, "", answer(false)), format!("no rule covers it: write \"drop {}\" if its value is no longer needed, or \"rename {} NEWNAME\"", of.name, of.name))),
            }
            rows.push(json!({"field": of.name, "change": "lost"}));
            continue;
        };
        matched_new.push(nf.name.clone());
        let idx = old.fields.iter().position(|f| f.name == of.name).unwrap_or(0);
        let mut notes: Vec<String> = vec![];
        let mut bad: Vec<String> = vec![];
        let mut change = false;
        if let Some((b, line)) = &renamed_to {
            change = true;
            notes.push(format!("renamed to {b} by the rule in line {line}"));
        }
        let mut mode: Option<String> = None;
        if of.ty != nf.ty {
            change = true;
            let verb = if of.ty.size() != nf.ty.size() { "changes size and type" } else { "changes type" };
            match find_rule(&|r| matches!(r, Rule::Convert(a, _) if a == &nf.name)) {
                Some(i) => {
                    used[i] = true;
                    let m = match &rules[i].1 {
                        Rule::Convert(_, m) => m.clone(),
                        _ => String::new(),
                    };
                    match mode_fits(of.ty, nf.ty, &m) {
                        Ok(()) => {
                            notes.push(format!("{verb}, {} to {}, by the rule \"convert {} {m}\" in line {}", of.ty.name(), nf.ty.name(), nf.name, rules[i].0));
                            mode = Some(m);
                        }
                        Err(why) => bad.push(format!("{verb}, {} to {}, and the rule in line {} does not fit: {why}", of.ty.name(), nf.ty.name(), rules[i].0)),
                    }
                }
                None => bad.push(format!("{verb}, {} to {}, and no rule covers it: write \"convert {} exact\" (or saturate, pad, truncate)", of.ty.name(), nf.ty.name(), nf.name)),
            }
        }
        if of.off != nf.off && renamed_to.is_none() {
            change = true;
            match find_rule(&|r| matches!(r, Rule::Move(a) if a == &nf.name)) {
                Some(i) => {
                    used[i] = true;
                    notes.push(format!("moves from offset {} to {} by the rule in line {}", of.off, nf.off, rules[i].0));
                }
                None => bad.push(format!("moves from offset {} to {} and no rule covers it: write \"move {}\"", of.off, nf.off, nf.name)),
            }
        } else if of.off != nf.off {
            notes.push(format!("moves from offset {} to {}, with the rename", of.off, nf.off));
        }
        if !change {
            unchanged += 1;
            plans.insert(nf.name.clone(), Plan::Copy { old: idx, mode: None });
            continue;
        }
        if bad.is_empty() {
            lines.push(Line::new(verdict(&what, None, notes.join("; "), None, None, "", answer(true)), ""));
            plans.insert(nf.name.clone(), Plan::Copy { old: idx, mode });
        } else {
            lines.push(Line::new(verdict(&what, None, bad.join("; "), None, None, "", answer(false)), ""));
            plans.insert(nf.name.clone(), Plan::None("a change of the field is not covered by a rule".into()));
        }
        rows.push(json!({"field": of.name, "change": "changed", "covered": bad.is_empty()}));
    }
    // Added fields.
    for nf in &new.fields {
        if matched_new.contains(&nf.name) {
            continue;
        }
        let what = format!("Field {}", nf.name);
        match find_rule(&|r| matches!(r, Rule::Default(a, _) if a == &nf.name)) {
            Some(i) => {
                used[i] = true;
                let given = match &rules[i].1 {
                    Rule::Default(_, v) => v.clone(),
                    _ => None,
                };
                let val = match &given {
                    Some(t) => parse_value(t, nf.ty).map_err(|m| format!("rules line {}: the default of {}: {m}", rules[i].0, nf.name))?,
                    None => match &nf.def {
                        Some(d) => d.clone(),
                        None => {
                            lines.push(Line::new(verdict(&what, None, format!("new, {} at offset {}, and the rule in line {} gives no value while the new layout has no default", nf.ty.name(), nf.off, rules[i].0), None, None, "", answer(false)), "write \"default NAME VALUE\""));
                            plans.insert(nf.name.clone(), Plan::None("no default value".into()));
                            rows.push(json!({"field": nf.name, "change": "added", "covered": false}));
                            continue;
                        }
                    },
                };
                lines.push(Line::new(verdict(&what, None, format!("new, {} at offset {}, takes {} by the rule in line {}", nf.ty.name(), nf.off, show(&val, nf.ty), rules[i].0), None, None, "", answer(true)), ""));
                plans.insert(nf.name.clone(), Plan::Default(val, format!("by the default of the rule in line {}", rules[i].0)));
                rows.push(json!({"field": nf.name, "change": "added", "covered": true}));
            }
            None => {
                lines.push(Line::new(verdict(&what, None, format!("new, {} at offset {}, and nothing says what it holds after a migration", nf.ty.name(), nf.off), None, None, "", answer(false)), format!("needs a default: write \"default {} VALUE\"", nf.name)));
                plans.insert(nf.name.clone(), Plan::None("no default".into()));
                rows.push(json!({"field": nf.name, "change": "added", "covered": false}));
            }
        }
    }
    // A value that the rules set after the migration (the version number, for one).
    for (i, (n, r)) in rules.iter().enumerate() {
        if let Rule::Set(name, text) = r {
            if let Some(nf) = new.find(name) {
                used[i] = true;
                let val = parse_value(text, nf.ty).map_err(|m| format!("rules line {n}: set {name}: {m}"))?;
                lines.push(Line::new(verdict(&format!("Field {name}"), None, format!("set to {} by the rule in line {n}", show(&val, nf.ty)), None, None, "", answer(true)), ""));
                plans.insert(name.clone(), Plan::Default(val, format!("by the rule in line {n}")));
            }
        }
    }
    // Run on the image.
    let mut values = vec![];
    let mut head: Vec<String> = vec![];
    let mut new_image = vec![0u8; new.size];
    let mut run_ok = true;
    if let (Some(img), Some(exp)) = (&image, &expect) {
        let mut owned = vec![false; old.size];
        for f in &old.fields {
            for b in owned.iter_mut().skip(f.off).take(f.ty.size()) {
                *b = true;
            }
        }
        let stray: Vec<usize> = (0..old.size).filter(|i| !owned[*i] && img[*i] != 0).collect();
        if !stray.is_empty() {
            run_ok = false;
            lines.push(Line::open("Old image", format!("{} non-zero byte{} at offset{} {} belong to no field of the old layout, so the layout may be incomplete and a value may be lost", stray.len(), if stray.len() == 1 { "" } else { "s" }, if stray.len() == 1 { "" } else { "s" }, stray.iter().take(8).map(usize::to_string).collect::<Vec<_>>().join(", "))));
        }
        for nf in &new.fields {
            let what = format!("Value {}", nf.name);
            let got: Result<(V, String), String> = match plans.get(&nf.name) {
                Some(Plan::Copy { old: oi, mode }) => {
                    let of = &old.fields[*oi];
                    let v = decode(img, of.off, of.ty, old.big);
                    if let V::F(x) = &v {
                        if !x.is_finite() {
                            lines.push(Line::new(verdict(&what, None, format!("the old value at offset {} is not a number (NaN or infinity)", of.off), None, None, "", answer(false)), "a value that is not a number cannot be held to a value"));
                            run_ok = false;
                            continue;
                        }
                    }
                    if of.ty == nf.ty { Ok((v, format!("from {} at offset {}", of.name, of.off))) } else { convert(&v, of.ty, nf.ty, mode.as_deref().unwrap_or("exact")).map(|c| (c, format!("from {} at offset {}, {} to {}", of.name, of.off, of.ty.name(), nf.ty.name()))) }
                }
                Some(Plan::Default(v, why)) => Ok((v.clone(), why.clone())),
                Some(Plan::None(why)) => {
                    lines.push(Line::open(&what, format!("{why}, so no value was migrated (see the line of the field)")));
                    run_ok = false;
                    continue;
                }
                None => Err("no plan".into()),
            };
            match got {
                Err(why) => {
                    lines.push(Line::new(verdict(&what, None, format!("the migration fails: {why}"), None, None, "", answer(false)), ""));
                    run_ok = false;
                }
                Ok((v, from)) => {
                    new_image[nf.off..nf.off + nf.ty.size()].copy_from_slice(&encode(&v, nf.ty, new.big));
                    let held = decode(&new_image, nf.off, nf.ty, new.big);
                    match exp.get(&nf.name) {
                        None => {
                            lines.push(Line::open(&what, format!("{} {from}; no value was typed for it in the expect file, so it is not held", show(&held, nf.ty))));
                            run_ok = false;
                        }
                        Some(want) => {
                            let same = match (&held, want) {
                                (V::F(a), V::F(b)) => if nf.ty == Ty::F32 { (*a as f32).to_bits() == (*b as f32).to_bits() } else { a.to_bits() == b.to_bits() },
                                (a, b) => a == b,
                            };
                            if !same {
                                run_ok = false;
                            }
                            lines.push(Line::new(verdict(&what, None, format!("{} {from}", show(&held, nf.ty)), None, None, "", answer(same)), if same { format!("equals the value typed, {}", show(want, nf.ty)) } else { format!("must be {}", show(want, nf.ty)) }));
                        }
                    }
                    values.push(json!({"field": nf.name, "type": nf.ty.name(), "offset": nf.off, "value": show(&held, nf.ty)}));
                }
            }
        }
        if let Some(p) = o.one("out")? {
            if run_ok {
                std::fs::write(p, &new_image).map_err(|e| format!("{p} cannot be written: {e}"))?;
                head.push(format!("--out: the migrated image of {} bytes was written to {p}.", new.size));
            } else {
                head.push(format!("--out: {p} was not written, since not every value passed."));
            }
        }
    } else {
        lines.push(Line::open("Run on an image", "no --image and --expect were given, so the migration was not run and no value was held"));
    }
    let mut stale = 0usize;
    for (i, (n, r)) in rules.iter().enumerate() {
        if !used[i] {
            stale += 1;
            head.push(format!("Old rule, line {n}: \"{}\" covers no change between the two layouts.", rule_text(r)));
        }
    }
    if lines.is_empty() {
        lines.push(Line::new(verdict("Layouts", None, format!("the two layouts are the same, {unchanged} fields"), None, None, "", answer(true)), ""));
    }
    let facts = vec![
        ("old".to_string(), format!("{}, {} bytes, {} endian, {} fields", old.file, old.size, if old.big { "big" } else { "little" }, old.fields.len())),
        ("new".to_string(), format!("{}, {} bytes, {} endian, {} fields", new.file, new.size, if new.big { "big" } else { "little" }, new.fields.len())),
        ("fields that did not change".to_string(), unchanged.to_string()),
    ];
    let mut out = Out { title: "Settings migration".into(), head, facts, lines, notes: vec!["every change between the two layouts needs a rule that fits it; a float is compared as its type stores it; bytes of the old image that no field owns are not carried over".into()], differs: false };
    Ok(field::finish_told(&mut out, o.flag("json"), vec![("changes", json!(rows)), ("values", json!(values))], stale > 0))
}

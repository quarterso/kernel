//! Secrets in a tree: `kernel-cli secrets PATH ... [--allow FILE] [--skip NAME] [--json]`.
//!
//! What is looked for, line by line (no regular expressions, and nothing is sent anywhere):
//! - known key shapes: an AWS access key id (`AKIA` or `ASIA` and 16 capitals or digits), a GitHub token (`ghp_`, `gho_`, `ghu_`, `ghs_`,
//!   `ghr_` and 36 or more letters or digits; `github_pat_` and 40 or more), a Slack token (`xoxb-` and the like, 10 or more), a Google API
//!   key (`AIza` and 35), a live Stripe key (`sk_live_` or `rk_live_` and 16 or more), a JSON web token (`eyJ` and three parts), and a private
//!   key block (a `-----BEGIN ... PRIVATE KEY-----` line);
//! - an assignment of a long random-looking string: a name that holds one of secret, token, password, passwd, pwd, passphrase, key, auth,
//!   authorization, credential (also in a `#define NAME VALUE`; the name is cut at `_`, `-`, `.` and a capital after a small letter, so `keyboard` is not `key`), then `=`, `:`,
//!   `:=` or `=>`, then a value of 20 or more characters (quoted or not) without space, bracket, comma, semicolon or colon, with a letter
//!   and a digit and a Shannon entropy of 3.5 bits a character or more (3.0 when it is hex digits only). A `==` or `!=` is not an assignment. A value with `example`, `your`,
//!   `changeme`, `placeholder`, `dummy`, `xxxx`, `replace`, or a `$`, `%`, `<` or `{` is a placeholder and is not taken.
//! - a password of any length: a name that holds password, passwd, pwd, passphrase or pass, and a value in double or single quotes of 4 or more characters
//!   with no space in it. The same placeholders are not taken, nor a value that is only such a word itself (`"password"`).
//!
//! A text saved as UTF-16 with its mark (some Windows editors) is read as text.
//!
//! A found secret is never printed whole: the first 4 characters (at most a quarter of a short one) and the length, in the text and in `--json`. The line is not printed.
//!
//! The tree: a folder is read down to 64 levels; `.git` is left out and said (more with `--skip NAME`, a folder name). A binary file (a NUL in
//! its first 8 KiB) is searched for the key shapes only. A file that cannot be read, a file over 16 MiB, a folder that cannot be read and
//! a link (it is not followed, so what it points to may not be scanned) are Not checked with their path: they prevent a PASS.
//!
//! The allow file, one line each: `PATH[:LINE] | REASON`. The reason must be written. A line holds for the file whose path ends the same way
//! (and for that line only, when a number is given). An allowed finding is still shown, as PASS with its reason; an allow line that matches nothing is told.
//!
//! A tree with nothing found is not a proof that it holds no secret: the rules above are all that is looked for.
//! Exit 0 nothing found (or all allowed), 3 a secret found, 5 something not read, 1 only old allow lines told, 2 bad input.

use serde_json::json;

use crate::field::{self, Line, Out, answer, verdict};
use crate::walk::{self, same_path};

pub const USAGE: &str = "kernel-cli secrets PATH ... [--allow FILE] [--skip NAME] [--json]\n\n  PATH     a file or a folder (.git is left out)\n  --allow  one line each: PATH[:LINE] | REASON (the reason is needed)\n  --skip   a folder name to leave out, as often as needed\n\nA found secret is never printed whole: its first 4 characters and its length.\nExit 0 nothing found, 3 a secret found, 5 a file could not be read, 1 old allow lines, 2 bad input.";

const MAX_FILE: u64 = 16 * 1024 * 1024;

struct Allow {
    line: usize,
    file: String,
    at: Option<usize>,
    reason: String,
}

fn read_allow(path: &str) -> Result<Vec<Allow>, String> {
    let name = field::name_of(path);
    let text = field::read_text(path)?;
    if !text.ends_with('\n') {
        return Err(format!("{name}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    let mut out: Vec<Allow> = vec![];
    for (i, l) in text.lines().enumerate() {
        let n = i + 1;
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let Some((target, reason)) = t.split_once('|') else { return Err(format!("{name}: line {n}: write PATH[:LINE] | REASON, with a | before the reason")) };
        let (target, reason) = (target.trim(), reason.trim());
        if target.is_empty() {
            return Err(format!("{name}: line {n}: the path is empty"));
        }
        if reason.is_empty() {
            return Err(format!("{name}: line {n}: an allowed secret needs its reason after the |"));
        }
        let (file, at) = match target.rsplit_once(':') {
            Some((f, l)) if !f.is_empty() && !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()) => (f.to_string(), Some(l.parse::<usize>().map_err(|_| format!("{name}: line {n}: the line number {l} is too large"))?)),
            _ => (target.to_string(), None),
        };
        if let Some(p) = out.iter().find(|p| walk::norm(&p.file) == walk::norm(&file) && p.at == at) {
            return Err(format!("{name}: line {n}: the same place is in line {} already", p.line));
        }
        out.push(Allow { line: n, file, at, reason: reason.to_string() });
    }
    if out.is_empty() {
        return Err(format!("{name}: no line is written"));
    }
    Ok(out)
}

struct Hit {
    kind: &'static str,
    line: usize,
    start: String,
    len: usize,
}

struct Shape {
    kind: &'static str,
    prefixes: &'static [&'static str],
    alpha: fn(u8) -> bool,
    min: usize,
    max: usize,
}

fn upper_digit(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit()
}
fn alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}
fn alnum_us(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}
fn alnum_dash(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}
fn alnum_dash_us(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

const SHAPES: [Shape; 6] = [
    Shape { kind: "AWS access key id", prefixes: &["AKIA", "ASIA"], alpha: upper_digit, min: 16, max: 16 },
    Shape { kind: "GitHub token", prefixes: &["ghp_", "gho_", "ghu_", "ghs_", "ghr_"], alpha: alnum, min: 36, max: 255 },
    Shape { kind: "GitHub fine-grained token", prefixes: &["github_pat_"], alpha: alnum_us, min: 40, max: 255 },
    Shape { kind: "Slack token", prefixes: &["xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-"], alpha: alnum_dash, min: 10, max: 255 },
    Shape { kind: "Google API key", prefixes: &["AIza"], alpha: alnum_dash_us, min: 35, max: 35 },
    Shape { kind: "Stripe live key", prefixes: &["sk_live_", "rk_live_"], alpha: alnum, min: 16, max: 255 },
];

/// The first 4 characters, and fewer of a short value: at most a quarter of it is shown.
fn first_of(s: &str, len: usize) -> String {
    s.chars().take((len / 4).clamp(1, 4)).collect()
}

/// The key shapes of a line: (kind, byte start, length).
fn shapes(line: &str) -> Vec<(&'static str, usize, usize)> {
    let b = line.as_bytes();
    let mut out = vec![];
    for sh in &SHAPES {
        for p in sh.prefixes {
            for (i, _) in line.match_indices(p) {
                if i > 0 && b[i - 1].is_ascii_alphanumeric() {
                    continue;
                }
                let run = b[i + p.len()..].iter().take_while(|c| (sh.alpha)(**c)).count();
                if run >= sh.min && run <= sh.max {
                    out.push((sh.kind, i, p.len() + run));
                }
            }
        }
    }
    // A JSON web token: eyJ... . ... . ...
    for (i, _) in line.match_indices("eyJ") {
        if i > 0 && b[i - 1].is_ascii_alphanumeric() {
            continue;
        }
        let b64 = |c: &u8| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_';
        let r1 = b[i..].iter().take_while(|c| b64(c)).count();
        let mut k = i + r1;
        let mut ok = r1 >= 10;
        for _ in 0..2 {
            if ok && b.get(k) == Some(&b'.') {
                let r = b[k + 1..].iter().take_while(|c| b64(c)).count();
                ok = r >= 8;
                k += 1 + r;
            } else {
                ok = false;
            }
        }
        if ok {
            out.push(("JSON web token", i, k - i));
        }
    }
    if let Some(i) = line.find("-----BEGIN ") {
        if line[i..].contains("PRIVATE KEY-----") {
            out.push(("private key block", i, "-----BEGIN ".len() + line[i + 11..].find("-----").map_or(0, |e| e + 5)));
        }
    }
    out
}

fn name_tokens(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let (mut out, mut cur): (Vec<String>, String) = (vec![], String::new());
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            if !cur.is_empty() {
                out.push(cur.to_lowercase());
                cur.clear();
            }
            continue;
        }
        if c.is_uppercase() && i > 0 && chars[i - 1].is_lowercase() && !cur.is_empty() {
            out.push(cur.to_lowercase());
            cur.clear();
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        out.push(cur.to_lowercase());
    }
    out
}

const HINTS: [&str; 14] = ["secret", "secrets", "token", "tokens", "password", "passwd", "pwd", "passphrase", "apikey", "key", "auth", "authorization", "credential", "credentials"];
const PLACEHOLDERS: [&str; 7] = ["example", "your", "changeme", "placeholder", "dummy", "xxxx", "replace"];

fn val_char(b: u8) -> bool {
    b.is_ascii_graphic() && !matches!(b, b'"' | b'\'' | b'`' | b'\\' | b'<' | b'>' | b'{' | b'}' | b'(' | b')' | b'[' | b']' | b',' | b';' | b':')
}

fn entropy(v: &[u8]) -> f64 {
    let mut c = [0usize; 256];
    for &b in v {
        c[b as usize] += 1;
    }
    let n = v.len() as f64;
    c.iter().filter(|k| **k > 0).map(|k| {
        let p = *k as f64 / n;
        -p * p.log2()
    }).sum()
}

/// A value that looks random enough to be a secret.
fn random_looking(v: &[u8]) -> bool {
    if v.len() < 20 || !v.iter().all(|b| val_char(*b)) {
        return false;
    }
    if !(v.iter().any(u8::is_ascii_alphabetic) && v.iter().any(u8::is_ascii_digit)) {
        return false;
    }
    if matches!(v[0], b'$' | b'%') {
        return false;
    }
    let low = String::from_utf8_lossy(v).to_lowercase();
    if PLACEHOLDERS.iter().any(|p| low.contains(p)) {
        return false;
    }
    // A value of hex digits only has at most 4 bits a character, so it is held to a lower mark.
    let hex = v.iter().all(u8::is_ascii_hexdigit);
    entropy(v) >= if hex { 3.0 } else { 3.5 }
}

fn take_value(b: &[u8], mut k: usize) -> Option<(usize, usize)> {
    if k >= b.len() {
        return None;
    }
    if matches!(b[k], b'"' | b'\'' | b'`') {
        let q = b[k];
        k += 1;
        let vs = k;
        while k < b.len() && b[k] != q {
            k += 1;
        }
        Some((vs, k - vs))
    } else {
        let vs = k;
        while k < b.len() && val_char(b[k]) {
            k += 1;
        }
        Some((vs, k - vs))
    }
}

const PASS_WORDS: [&str; 5] = ["password", "passwd", "pwd", "passphrase", "pass"];

fn names_a_password(name: &str) -> bool {
    name_tokens(name).last().is_some_and(|t| PASS_WORDS.contains(&t.as_str()))
}

/// A quoted value after a name that says password: short ones too, as people write them. (byte start, length).
fn short_password(b: &[u8], from: usize) -> Option<(usize, usize)> {
    let k = from + b.get(from..)?.iter().take_while(|c| matches!(c, b' ' | b'\t')).count();
    let q = *b.get(k).filter(|c| matches!(c, b'"' | b'\''))?;
    let (vs, vl) = take_value(b, k)?;
    let v = &b[vs..vs + vl];
    if vl < 4 || b.get(vs + vl) != Some(&q) || v.iter().any(|c| c.is_ascii_whitespace() || matches!(c, b'$' | b'%' | b'<' | b'{')) {
        return None;
    }
    let low = String::from_utf8_lossy(v).to_lowercase();
    let word = name_tokens(&low).iter().all(|t| HINTS.contains(&t.as_str()) || PASS_WORDS.contains(&t.as_str()));
    (!word && !PLACEHOLDERS.iter().any(|p| low.contains(p))).then_some((vs, vl))
}

/// The value that starts at `from` (after spaces), when it looks like a secret: (byte start, length).
fn candidate(b: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut k = from;
    while k < b.len() && (b[k] == b' ' || b[k] == b'\t') {
        k += 1;
    }
    let (mut vs, mut vl) = take_value(b, k)?;
    let word = &b[vs..vs + vl];
    if word.eq_ignore_ascii_case(b"bearer") || word.eq_ignore_ascii_case(b"basic") {
        let mut k2 = vs + vl;
        if matches!(b.get(k2).copied(), Some(b'"' | b'\'')) {
            k2 += 1;
        }
        while k2 < b.len() && (b[k2] == b' ' || b[k2] == b'\t') {
            k2 += 1;
        }
        if let Some(v2) = take_value(b, k2) {
            (vs, vl) = v2;
        }
    }
    random_looking(&b[vs..vs + vl]).then_some((vs, vl))
}

fn hint(name: &str) -> bool {
    !name.is_empty() && name_tokens(name).iter().any(|t| HINTS.contains(&t.as_str()))
}

/// The assignments of a line to a secret-looking name: (byte start of the value, length). A `#define NAME VALUE` is one.
fn assignments(line: &str) -> Vec<(usize, usize)> {
    let b = line.as_bytes();
    let mut out = vec![];
    if let Some(rest) = line.trim_start().strip_prefix('#').map(str::trim_start).and_then(|r| r.strip_prefix("define")).filter(|r| r.starts_with(char::is_whitespace)) {
        let rest = rest.trim_start();
        let n = rest.bytes().take_while(|c| c.is_ascii_alphanumeric() || *c == b'_').count();
        if hint(&rest[..n]) || names_a_password(&rest[..n]) {
            let at = line.len() - rest.len() + n;
            if let Some(v) = candidate(b, at).or_else(|| names_a_password(&rest[..n]).then(|| short_password(b, at)).flatten()) {
                out.push(v);
            }
        }
    }
    for i in 0..b.len() {
        let c = b[i];
        if c != b'=' && c != b':' {
            continue;
        }
        let prev = if i > 0 { b[i - 1] } else { b' ' };
        let next = b.get(i + 1).copied().unwrap_or(b' ');
        let mut vstart = i + 1;
        if c == b'=' {
            if next == b'=' || b"!<>+-*/%&|^=".contains(&prev) {
                continue;
            }
            if next == b'>' {
                vstart += 1;
            }
        } else {
            if next == b':' || prev == b':' {
                continue;
            }
            if next == b'=' {
                vstart += 1;
            }
        }
        let mut j = i;
        while j > 0 && (b[j - 1] == b' ' || b[j - 1] == b'\t') {
            j -= 1;
        }
        if j > 0 && (b[j - 1] == b'"' || b[j - 1] == b'\'') {
            j -= 1;
        }
        // `char password[33] = "..."`: the brackets stand between the name and the sign.
        if j > 0 && b[j - 1] == b']' {
            if let Some(o) = line[..j].rfind('[') {
                j = o;
            }
        }
        let end = j;
        while j > 0 && (b[j - 1].is_ascii_alphanumeric() || matches!(b[j - 1], b'_' | b'-' | b'.')) {
            j -= 1;
        }
        let name = &line[j..end];
        if !hint(name) && !names_a_password(name) {
            continue;
        }
        if let Some(v) = candidate(b, vstart).or_else(|| names_a_password(name).then(|| short_password(b, vstart)).flatten()) {
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

fn scan(text: &str, binary: bool) -> Vec<Hit> {
    let mut hits = vec![];
    for (i, line) in text.lines().enumerate() {
        let sh = shapes(line);
        for (kind, at, len) in &sh {
            hits.push(Hit { kind: *kind, line: i + 1, start: first_of(&line[*at..], *len), len: *len });
        }
        if !binary {
            for (vs, vl) in assignments(line) {
                if sh.iter().any(|(_, a, l)| vs >= *a && vs < a + l) {
                    continue;
                }
                hits.push(Hit { kind: if random_looking(&line.as_bytes()[vs..vs + vl]) { "long random-looking value assigned to a secret-looking name" } else { "password written in the text" }, line: i + 1, start: first_of(&line[vs..], vl), len: vl });
            }
        }
    }
    hits
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["allow", "skip"], &["json"], USAGE)?;
    if o.pos.is_empty() {
        return Err(format!("a file or a folder is needed\n\n{USAGE}"));
    }
    let allow = o.one("allow")?.map(read_allow).transpose()?.unwrap_or_default();
    let mut skip: Vec<String> = vec![".git".to_string()];
    for s in o.many("skip") {
        if s.is_empty() || s.contains('/') || s.contains('\\') {
            return Err(format!("--skip {s}: write the name of a folder, with no / in it"));
        }
        skip.push(s.to_string());
    }
    let skip_refs: Vec<&str> = skip.iter().map(String::as_str).collect();
    let w = walk::walk(&o.pos, &skip_refs, None)?;
    if w.files.is_empty() && w.problems.is_empty() && w.links.is_empty() {
        return Err("no file was found under the paths given".into());
    }
    let mut lines: Vec<Line> = vec![];
    for p in &w.problems {
        lines.push(Line::open("Folder", p.clone()));
    }
    for l in w.links.iter().take(10) {
        lines.push(Line::open(&format!("Link {l}"), "a link is not followed, so what it points to may not be scanned"));
    }
    if w.links.len() > 10 {
        lines.push(Line::open("Links", format!("and {} more links that are not followed", w.links.len() - 10)));
    }
    let mut used = vec![false; allow.len()];
    let mut rows = vec![];
    let (mut read, mut found, mut allowed) = (0usize, 0usize, 0usize);
    for f in &w.files {
        let shown = crate::place::shown(f);
        let meta = match std::fs::metadata(f) {
            Ok(m) => m,
            Err(e) => {
                lines.push(Line::open(&format!("File {shown}"), format!("cannot be read: {e}")));
                continue;
            }
        };
        if meta.len() > MAX_FILE {
            lines.push(Line::open(&format!("File {shown}"), "is larger than 16 MiB and is not scanned"));
            continue;
        }
        let bytes = match std::fs::read(f) {
            Ok(b) => b,
            Err(e) => {
                lines.push(Line::open(&format!("File {shown}"), format!("cannot be read: {e}")));
                continue;
            }
        };
        read += 1;
        let wide = |le: bool| String::from_utf16_lossy(&bytes[2..].chunks_exact(2).map(|p| if le { u16::from_le_bytes([p[0], p[1]]) } else { u16::from_be_bytes([p[0], p[1]]) }).collect::<Vec<_>>());
        let utf16 = match bytes.get(..2) {
            Some([0xFF, 0xFE]) => Some(wide(true)),
            Some([0xFE, 0xFF]) => Some(wide(false)),
            _ => None,
        };
        let binary = utf16.is_none() && bytes.iter().take(8192).any(|b| *b == 0);
        let text = utf16.map_or_else(|| String::from_utf8_lossy(&bytes), std::borrow::Cow::Owned);
        for h in scan(&text, binary) {
            let hit_allowed = allow.iter().enumerate().find(|(_, a)| same_path(&a.file, &shown) && a.at.is_none_or(|n| n == h.line)).map(|(i, a)| (i, a.reason.clone(), a.line));
            let what = format!("Secret at {shown}:{}", h.line);
            let found_text = format!("{}, starts {}... ({} characters)", h.kind, h.start, h.len);
            match hit_allowed {
                Some((i, reason, al)) => {
                    used[i] = true;
                    allowed += 1;
                    lines.push(Line::new(verdict(&what, None, found_text, None, None, "", answer(true)), format!("allowed in line {al} of the allow file: {reason}")));
                }
                None => {
                    found += 1;
                    lines.push(Line::new(verdict(&what, None, found_text, None, None, "", answer(false)), "a secret in the tree"));
                }
            }
            rows.push(json!({"file": shown, "line": h.line, "kind": h.kind, "start": h.start, "length": h.len, "allowed": hit_allowed_flag(&allow, &shown, h.line)}));
        }
    }
    if found == 0 && allowed == 0 && lines.iter().all(|l| l.v.answer.word() == "PASS") {
        lines.push(Line::new(verdict("Secrets", Some(0.0), format!("none found in {read} files by the rules below"), None, Some(0.0), "", answer(true)), ""));
    }
    let mut head = vec![];
    let mut stale = 0usize;
    for (i, a) in allow.iter().enumerate() {
        if !used[i] {
            stale += 1;
            head.push(format!("Old allow line {}: {}{} matches no finding. Take it out.", a.line, a.file, a.at.map_or(String::new(), |n| format!(":{n}"))));
        }
    }
    let mut facts = vec![("files read".to_string(), read.to_string()), ("found".to_string(), found.to_string()), ("allowed".to_string(), allowed.to_string())];
    if !w.skipped.is_empty() {
        facts.push(("folders left out".into(), w.skipped.join(", ")));
    }
    let mut out = Out {
        title: "Secrets in the tree".into(),
        head,
        facts,
        lines,
        notes: vec!["known key shapes, private key blocks, long random-looking values assigned to secret-looking names, and quoted passwords; a found secret is shown by at most its first 4 characters; nothing found is not a proof that nothing is there".into()],
        differs: false,
    };
    Ok(field::finish_told(&mut out, o.flag("json"), vec![("secrets", json!(rows))], stale > 0))
}

fn hit_allowed_flag(allow: &[Allow], shown: &str, line: usize) -> bool {
    allow.iter().any(|a| same_path(&a.file, shown) && a.at.is_none_or(|n| n == line))
}

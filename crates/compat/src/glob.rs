//! File name patterns, as `.editorconfig` and VS Code's `files.exclude` use them.
//!
//! A match walks the set of places in the path the pattern can have reached,
//! so the time is pattern length times path length whatever the pattern is.

#[derive(Debug, Clone)]
enum Tok {
    Lit(char),
    /// `?`: one character, never a slash.
    Any,
    /// `*`: any run without a slash.
    Star,
    /// `**`: any run at all.
    StarStar,
    /// `/**/`: one slash, or whole folders between two.
    Folders,
    Class {
        not: bool,
        ranges: Vec<(char, char)>,
    },
    /// `{a,b}`.
    Alt(Vec<Vec<Tok>>),
    /// `{1..9}`.
    Number(i64, i64),
}

const MAX_PATTERN: usize = 4096;
const MAX_DEPTH: usize = 20;

/// A compiled `files.exclude` style pattern, relative to the project folder.
#[derive(Debug, Clone)]
pub struct Glob(Vec<Tok>);

impl Glob {
    /// A VS Code pattern: `**/*.o`, `build`, `{out,dist}/**`.
    pub fn new(pattern: &str) -> Result<Glob, String> {
        let p = pattern.trim_start_matches("./").trim_start_matches('/');
        let p = p.strip_suffix("/**").unwrap_or(p).trim_end_matches('/');
        compile(&format!("/{p}"), true)
    }

    /// The section name of an `.editorconfig`, for paths below its folder.
    pub(crate) fn editorconfig(section: &str) -> Result<Glob, String> {
        match section.strip_prefix('/') {
            Some(p) => compile(&format!("/{p}"), false),
            None if section.contains('/') => compile(&format!("/{section}"), false),
            None => compile(&format!("/**/{section}"), false),
        }
    }

    /// True if the pattern covers this path or a folder the path is in.
    /// `path` is relative to the project folder and uses `/`.
    pub fn matches(&self, path: &str) -> bool {
        let path = path.trim_matches('/');
        let ends = path.match_indices('/').map(|(i, _)| i).chain([path.len()]);
        // One walk answers for every folder above the path at once.
        let text: Vec<char> = format!("/{path}").chars().collect();
        let reached = run(&self.0, &text, start(&text));
        ends.into_iter().any(|e| reached[path[..e].chars().count() + 1])
    }

    /// True if the pattern covers exactly this path.
    pub(crate) fn matches_file(&self, path: &str) -> bool {
        let text: Vec<char> = format!("/{path}").chars().collect();
        run(&self.0, &text, start(&text))[text.len()]
    }
}

fn start(text: &[char]) -> Vec<bool> {
    let mut v = vec![false; text.len() + 1];
    v[0] = true;
    v
}

fn run(toks: &[Tok], text: &[char], mut at: Vec<bool>) -> Vec<bool> {
    for t in toks {
        if !at.contains(&true) {
            break;
        }
        at = step(t, text, at);
    }
    at
}

fn step(t: &Tok, text: &[char], at: Vec<bool>) -> Vec<bool> {
    let n = text.len();
    let one = |ok: &dyn Fn(char) -> bool| {
        let mut out = vec![false; n + 1];
        for i in 0..n {
            out[i + 1] = at[i] && ok(text[i]);
        }
        out
    };
    let many = |ok: &dyn Fn(char) -> bool| {
        let mut out = at.clone();
        for i in 0..n {
            out[i + 1] = out[i + 1] || (out[i] && ok(text[i]));
        }
        out
    };
    match t {
        Tok::Lit(l) => one(&|c| c == *l),
        Tok::Any => one(&|c| c != '/'),
        Tok::Class { not, ranges } => one(&|c| c != '/' && ranges.iter().any(|(a, b)| (*a..=*b).contains(&c)) != *not),
        Tok::Star => many(&|c| c != '/'),
        Tok::StarStar => many(&|_| true),
        Tok::Folders => {
            let mut out = vec![false; n + 1];
            let mut inside = false;
            for i in 0..n {
                inside |= at[i] && text[i] == '/';
                out[i + 1] = inside && text[i] == '/';
            }
            out
        }
        Tok::Alt(branches) => {
            let mut out = vec![false; n + 1];
            for b in branches {
                for (o, r) in out.iter_mut().zip(run(b, text, at.clone())) {
                    *o |= r;
                }
            }
            out
        }
        Tok::Number(lo, hi) => {
            let mut out = vec![false; n + 1];
            for i in (0..n).filter(|i| at[*i]) {
                let digits = i + usize::from(matches!(text[i], '-' | '+'));
                let len = text[digits..].iter().take(18).take_while(|c| c.is_ascii_digit()).count();
                // A number written with leading zeros is not in the range.
                let len = if len > 1 && text[digits] == '0' { 1 } else { len };
                for end in digits + 1..=digits + len {
                    let v: i64 = text[i..end].iter().collect::<String>().parse().unwrap_or(i64::MAX);
                    out[end] |= (*lo..=*hi).contains(&v);
                }
            }
            out
        }
    }
}

fn compile(pattern: &str, group_of_one: bool) -> Result<Glob, String> {
    if pattern.len() > MAX_PATTERN {
        return Err(format!("the pattern is longer than {MAX_PATTERN} characters"));
    }
    let chars: Vec<char> = pattern.chars().collect();
    let mut p = Parser { c: &chars, i: 0, group_of_one };
    let mut toks = Vec::new();
    while p.i < chars.len() {
        toks.extend(p.seq(0)?);
        // A `,` or `}` outside braces is only a character.
        if let Some(c) = p.next() {
            toks.push(Tok::Lit(c));
        }
    }
    Ok(Glob(toks))
}

struct Parser<'a> {
    c: &'a [char],
    i: usize,
    /// VS Code takes `{a}` as `a`. `.editorconfig` takes it as written.
    group_of_one: bool,
}

impl Parser<'_> {
    fn next(&mut self) -> Option<char> {
        let c = self.c.get(self.i).copied();
        self.i += usize::from(c.is_some());
        c
    }

    /// Up to a `,` or `}`, which the caller takes.
    fn seq(&mut self, depth: usize) -> Result<Vec<Tok>, String> {
        let mut out = Vec::new();
        while let Some(&c) = self.c.get(self.i) {
            if matches!(c, ',' | '}') {
                break;
            }
            self.i += 1;
            match c {
                '/' if self.c[self.i..].starts_with(&['*', '*', '/']) => {
                    // `/**/**/` says no more than `/**/`.
                    while self.c[self.i..].starts_with(&['*', '*', '/']) {
                        self.i += 3;
                    }
                    out.push(Tok::Folders);
                }
                '*' => {
                    let more = self.c[self.i..].iter().take_while(|c| **c == '*').count();
                    self.i += more;
                    out.push(if more > 0 { Tok::StarStar } else { Tok::Star });
                }
                '?' => out.push(Tok::Any),
                '\\' => out.push(Tok::Lit(self.next().unwrap_or('\\'))),
                '[' => match self.class() {
                    Some(t) => out.push(t),
                    None => out.push(Tok::Lit('[')),
                },
                '{' => self.braces(depth + 1, &mut out)?,
                c => out.push(Tok::Lit(c)),
            }
        }
        Ok(out)
    }

    fn class(&mut self) -> Option<Tok> {
        let mut i = self.i;
        let not = matches!(self.c.get(i), Some('!' | '^'));
        i += usize::from(not);
        let mut ranges = Vec::new();
        loop {
            let mut c = *self.c.get(i)?;
            i += 1;
            match c {
                ']' if !ranges.is_empty() => break,
                // A slash cannot be in a set, so the bracket is only a character.
                '/' => return None,
                '\\' => {
                    c = *self.c.get(i)?;
                    i += 1;
                }
                _ => {}
            }
            match (self.c.get(i), self.c.get(i + 1)) {
                (Some('-'), Some(&to)) if to != ']' && to != '/' => {
                    ranges.push((c, to));
                    i += 2;
                }
                _ => ranges.push((c, c)),
            }
        }
        self.i = i;
        Some(Tok::Class { not, ranges })
    }

    fn braces(&mut self, depth: usize, out: &mut Vec<Tok>) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err(format!("the pattern has braces more than {MAX_DEPTH} deep"));
        }
        let from = self.i;
        let mut branches = vec![self.seq(depth)?];
        let closed = loop {
            match self.next() {
                Some(',') => branches.push(self.seq(depth)?),
                Some(_) => break true,
                None => break false,
            }
        };
        if closed && branches.len() == 1 {
            let inside: String = self.c[from..self.i - 1].iter().collect();
            if let Some((a, b)) = inside.split_once("..")
                && let (Ok(a), Ok(b)) = (a.parse::<i64>(), b.parse::<i64>())
            {
                out.push(Tok::Number(a.min(b), a.max(b)));
                return Ok(());
            }
        }
        if closed && (branches.len() > 1 || self.group_of_one) {
            out.push(Tok::Alt(branches));
            return Ok(());
        }
        // Not a list after all: the braces are only characters.
        out.push(Tok::Lit('{'));
        for (i, b) in branches.into_iter().enumerate() {
            if i > 0 {
                out.push(Tok::Lit(','));
            }
            out.extend(b);
        }
        if closed {
            out.push(Tok::Lit('}'));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ec(section: &str, yes: &[&str], no: &[&str]) {
        let g = Glob::editorconfig(section).unwrap();
        for y in yes {
            assert!(g.matches_file(y), "[{section}] should match {y}");
        }
        for n in no {
            assert!(!g.matches_file(n), "[{section}] should not match {n}");
        }
    }

    /// The rules written at spec.editorconfig.org, one line per rule.
    #[test]
    fn editorconfig_rules() {
        ec("*", &["a", "x/y/z.c", ".hidden"], &[]);
        ec("*.c", &["a.c", "deep/er/a.c", ".c"], &["a.cc", "a.c/b"]);
        ec("/*.c", &["a.c"], &["d/a.c"]);
        ec("lib/*.js", &["lib/a.js"], &["x/lib/a.js", "lib/b/a.js"]);
        ec("lib/**.js", &["lib/a.js", "lib/b/c/a.js"], &["a.js", "xlib/a.js"]);
        ec("a/**/z.c", &["a/z.c", "a/b/z.c", "a/b/c/z.c"], &["a/bz.c", "az.c"]);
        ec("a?.c", &["ab.c"], &["a.c", "abb.c"]);
        ec("d/a?c", &[], &["d/a/c"]);
        ec("[ab].c", &["a.c", "b.c"], &["c.c", "ab.c"]);
        ec("[!ab].c", &["c.c"], &["a.c"]);
        ec("[a-c].x", &["b.x"], &["d.x", "-.x"]);
        ec("[a-].x", &["-.x", "a.x"], &["b.x"]);
        ec("{a,b}.c", &["a.c", "b.c"], &["c.c", "{a,b}.c"]);
        ec("{*.py,Makefile}", &["x/a.py", "Makefile"], &["makefile"]);
        ec("{a,{b,c}d}.x", &["a.x", "bd.x", "cd.x"], &["b.x"]);
        ec("{,un}set", &["set", "unset"], &["{}set"]);
        ec("{package}.json", &["{package}.json"], &["package.json"]);
        ec("{3..120}", &["3", "15", "120", "d/60"], &["1", "121", "060", "a", "5a"]);
        ec("v{-2..2}.x", &["v-1.x", "v0.x", "v2.x"], &["v-3.x"]);
        ec(r"a\*.c", &["a*.c"], &["ab.c"]);
        ec("ab[e/]cd.i", &["ab[e/]cd.i"], &["abecd.i"]);
        ec("{a.c", &["{a.c"], &["a.c"]);
        ec("é?.c", &["éü.c"], &["é.c"]);
    }

    /// What the project's own JavaScript library, editorconfig 3.0.2, answers
    /// for the same sections and files. The first line lists the files.
    #[test]
    fn agrees_with_the_editorconfig_library() {
        let table = include_str!("../tests/data/editorconfig-js-3.0.2.tsv");
        let rows: Vec<(&str, Vec<&str>)> = table
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .map(|(s, f)| (s, f.split_whitespace().collect()))
            .collect();
        let mut wrong = Vec::new();
        for (section, want) in &rows[1..] {
            let g = Glob::editorconfig(section).unwrap();
            let got: Vec<&str> = rows[0].1.iter().copied().filter(|f| g.matches_file(f)).collect();
            if got != *want {
                wrong.push(format!("[{section}]\n  ours   {got:?}\n  theirs {want:?}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert_eq!(rows.len(), 43);
    }

    #[test]
    fn exclude_patterns_cover_what_is_inside() {
        let g = |p: &str| Glob::new(p).unwrap();
        assert!(g("**/node_modules").matches("node_modules"));
        assert!(g("**/node_modules").matches("a/node_modules/b/c.js"));
        assert!(!g("**/node_modules").matches("a/node_modules2"));
        assert!(g("build/**").matches("build"));
        assert!(g("build/**").matches("build/x/y"));
        assert!(!g("build").matches("src/build"));
        assert!(g("**/*.{o}").matches("x/a.o"));
        assert!(g("**/é.d").matches("a/é.d/ü"));
    }

    #[test]
    fn hostile_patterns_stay_cheap() {
        let bad = format!("{}b", "*a".repeat(2000));
        assert!(!Glob::editorconfig(&bad).unwrap().matches_file(&"a".repeat(200)));
        assert!(Glob::editorconfig(&"{a,".repeat(1000)).unwrap_err().contains("deep"));
        assert!(Glob::editorconfig(&"a".repeat(5000)).unwrap_err().contains("longer"));
        for p in ["[", "[]", "[!", "{", "}", ",", "\\", "{..}", "{1..99999999999999999999}", "[\\", "[a-"] {
            Glob::editorconfig(p).unwrap().matches_file("x/1");
        }
    }
}

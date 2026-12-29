use crate::buffer::{Edit, to_lf};
use crate::{Buffer, Pos};
use regex::{Captures, Regex, RegexBuilder};
use std::borrow::Cow;
use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FindQuery {
    pub text: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    /// `^` and `$` match at every line. In a replacement `$1` is the first group, and `\n` and `\t` work.
    pub regex: bool,
}

impl FindQuery {
    /// Plain text with any case.
    pub fn new(text: impl Into<String>) -> Self {
        FindQuery { text: text.into(), ..Default::default() }
    }

    fn compile(&self) -> Result<Regex, String> {
        let text = to_lf(&self.text);
        let mut pattern = if self.regex { text.into_owned() } else { regex::escape(&text) };
        if self.regex {
            // Checked alone first: wrapped in a group, `a)(b` would be accepted and an error would show the wrapping.
            Regex::new(&pattern).map_err(|e| e.to_string())?;
        }
        if self.whole_word {
            // An end that is not a word character needs no edge there, so `+x` is found in `a+x`.
            pattern = format!(r"(?:\b|\b{{start-half}})(?:{pattern})(?:\b|\b{{end-half}})");
        }
        RegexBuilder::new(&pattern)
            .case_insensitive(!self.case_sensitive)
            .multi_line(true)
            .build()
            .map_err(|e| e.to_string())
    }

    fn expand<'a>(&self, replacement: &'a str) -> Cow<'a, str> {
        if !self.regex || !replacement.contains('\\') {
            return Cow::Borrowed(replacement);
        }
        let mut out = String::new();
        let mut chars = replacement.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('\\') | None => out.push('\\'),
                Some(other) => out.extend(['\\', other]),
            }
        }
        Cow::Owned(out)
    }
}

impl Buffer {
    /// Every match, in order. No text finds nothing, and a bad pattern says what is wrong with it.
    pub fn find(&self, query: &FindQuery) -> Result<Vec<Range<Pos>>, String> {
        if query.text.is_empty() {
            return Ok(Vec::new());
        }
        let regex = query.compile()?;
        let text = self.text_lf();
        Ok(regex.find_iter(&text).map(|m| self.pos_at(m.start())..self.pos_at(m.end())).collect())
    }

    /// Replaces every match as one undo step and says how many there were.
    pub fn replace_all(&mut self, query: &FindQuery, replacement: &str) -> Result<usize, String> {
        self.replace_where(query, replacement, |_| true)
    }

    /// Replaces the match at exactly this range, for a Replace button. False when the query does not match there.
    pub fn replace_match(&mut self, query: &FindQuery, at: Range<Pos>, replacement: &str) -> Result<bool, String> {
        let range = self.offset(at.start)..self.offset(at.end);
        Ok(self.replace_where(query, replacement, |m| *m == range)? > 0)
    }

    fn replace_where(
        &mut self,
        query: &FindQuery,
        replacement: &str,
        wanted: impl Fn(&Range<usize>) -> bool,
    ) -> Result<usize, String> {
        if query.text.is_empty() {
            return Ok(0);
        }
        let regex = query.compile()?;
        let text = self.text_lf();
        let replacement = to_lf(replacement).into_owned();
        let replacement = query.expand(&replacement);
        let mut edits = Vec::new();
        for m in regex.captures_iter(&text) {
            let range = m.get(0).map(|m| m.range()).unwrap_or_default();
            if wanted(&range) {
                let mut new = String::new();
                if query.regex { fill(&regex, &m, &replacement, &mut new) } else { new.push_str(&replacement) }
                edits.push(Edit { range, text: new });
            }
        }
        let count = edits.len();
        if count > 0 {
            let marks = self.follow();
            self.commit(edits, marks, None);
        }
        Ok(count)
    }
}

/// Puts the groups into a replacement: `$1`, `${1}`, `$name`, `${name}`, and `$$` for a dollar. The number ends where the digits
/// end, so `$1_old` is group 1 and then `_old`. A group the pattern does not have stays as it was typed.
fn fill(regex: &Regex, m: &Captures, replacement: &str, out: &mut String) {
    let mut rest = replacement;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with("$$") {
            out.push('$');
            rest = &rest[2..];
            continue;
        }
        let named = |name: &str| regex.capture_names().flatten().any(|n| n == name);
        let word = &rest[1..];
        let word = &word[..word.find(|c: char| c != '_' && !c.is_alphanumeric()).unwrap_or(word.len())];
        let name = rest[1..].strip_prefix('{').and_then(|r| r.split_once('}')).map(|(name, _)| name);
        let found = if let Some(name) = name {
            let group = name.parse().ok().filter(|&n: &usize| n < m.len());
            let known = group.is_some() || named(name);
            known.then(|| (name.len() + 3, group.map_or_else(|| m.name(name), |n| m.get(n))))
        } else if named(word) {
            Some((word.len() + 1, m.name(word)))
        } else {
            let digits = rest[1..].bytes().take_while(u8::is_ascii_digit).count();
            // `$12` is group 12 when there is one, and else group 1 and a `2`.
            (1..=digits.min(3)).rev().find_map(|n| {
                let group: usize = rest[1..=n].parse().ok()?;
                (group < m.len()).then(|| (n + 1, m.get(group)))
            })
        };
        // A group that took no part in the match is empty.
        let (len, text) = found.map_or((1, "$"), |(len, g)| (len, g.map_or("", |g| g.as_str())));
        out.push_str(text);
        rest = &rest[len..];
    }
    out.push_str(rest);
}

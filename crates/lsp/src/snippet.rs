//! Reads the snippet text that completions carry, such as `printf(${1:format}, ${2:args})$0`.

use std::ops::Range;

/// Text to insert, and the places the Tab key visits in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snippet {
    pub text: String,
    /// In the order Tab visits them. `$0`, where the cursor ends up, is last. Empty means the
    /// cursor goes after the text.
    pub stops: Vec<TabStop>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabStop {
    /// The number in the snippet. 0 is the last one.
    pub index: u32,
    /// Bytes of [`Snippet::text`]. More than one place means they are typed together.
    pub ranges: Vec<Range<usize>>,
    /// The fixed choices of `${1|a,b|}`. The first one is in the text.
    pub choices: Vec<String>,
}

/// Deep enough for any real snippet, shallow enough for the stack.
const MAX_DEPTH: usize = 32;

/// Never fails: what is not valid snippet syntax stays as plain text.
pub fn parse_snippet(source: &str) -> Snippet {
    let mut parser = Parser { rest: source, out: Snippet::default() };
    parser.run(None, 0);
    let mut out = parser.out;
    // Stable, so stops keep their place; 0 goes last.
    out.stops.sort_by_key(|stop| stop.index.wrapping_sub(1));
    out
}

struct Parser<'a> {
    rest: &'a str,
    out: Snippet,
}

impl Parser<'_> {
    /// Reads up to and past `end`, or to the end of the text.
    fn run(&mut self, end: Option<char>, depth: usize) {
        while let Some(c) = self.next() {
            match c {
                '\\' => {
                    // Only these three can be escaped. Any other backslash is a backslash, as in "\n".
                    let next = self.rest.chars().next();
                    if matches!(next, Some('$' | '}' | '\\')) {
                        self.next();
                        self.out.text.extend(next);
                    } else {
                        self.out.text.push('\\');
                    }
                }
                '$' if depth < MAX_DEPTH => self.dollar(depth),
                c if Some(c) == end => return,
                c => self.out.text.push(c),
            }
        }
    }

    fn next(&mut self) -> Option<char> {
        let c = self.rest.chars().next()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    fn take_while(&mut self, keep: fn(&char) -> bool) -> String {
        let word: String = self.rest.chars().take_while(keep).collect();
        self.rest = &self.rest[word.len()..];
        word
    }

    fn dollar(&mut self, depth: usize) {
        let whole = self.rest;
        let braced = self.rest.starts_with('{');
        if braced {
            self.next();
        }
        let number = self.take_while(|c| c.is_ascii_digit());
        let name = if number.is_empty() {
            self.take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        } else {
            String::new()
        };
        let index = number.parse::<u32>().ok();
        if index.is_none() && name.is_empty() {
            // A lone dollar sign, such as in a shell script.
            self.rest = whole;
            self.out.text.push('$');
            return;
        }
        let start = self.out.text.len();
        let mut choices = Vec::new();
        // Hold the place now, so an outer stop comes before the ones inside it.
        let slot = index.map(|index| self.slot(index));
        // A bare `$1` after `${1:name}` shows the same text, because they are typed together.
        let bare = !braced || self.rest.starts_with('}');
        if let (true, Some(first)) = (bare, slot.and_then(|s| self.out.stops[s].ranges.first())) {
            let same = self.out.text[first.clone()].to_string();
            self.out.text.push_str(&same);
        }
        if braced {
            match self.next() {
                Some('}') | None => {}
                Some(':') => self.run(Some('}'), depth + 1),
                Some('|') => {
                    choices = self.choices();
                    let first = choices.first().cloned().unwrap_or_default();
                    self.out.text.push_str(&first);
                }
                // A transform, `${1/a/b/}`. We do not run them; step over to the closing brace.
                Some(_) => self.skip_to_brace(),
            }
        }
        if let Some(slot) = slot {
            let range = start..self.out.text.len();
            self.out.stops[slot].ranges.push(range);
            if !choices.is_empty() {
                self.out.stops[slot].choices = choices;
            }
        }
    }

    fn slot(&mut self, index: u32) -> usize {
        let stops = &mut self.out.stops;
        stops.iter().position(|stop| stop.index == index).unwrap_or_else(|| {
            stops.push(TabStop { index, ranges: Vec::new(), choices: Vec::new() });
            stops.len() - 1
        })
    }

    /// `a,b\,c|}`
    fn choices(&mut self) -> Vec<String> {
        let mut list = vec![String::new()];
        while let Some(c) = self.next() {
            match c {
                '\\' => {
                    let escaped = self.next();
                    list.last_mut().expect("starts with one").extend(escaped);
                }
                ',' => list.push(String::new()),
                '|' => {
                    self.skip_to_brace();
                    break;
                }
                c => list.last_mut().expect("starts with one").push(c),
            }
        }
        list
    }

    fn skip_to_brace(&mut self) {
        let mut open = 1;
        while let Some(c) = self.next() {
            match c {
                '\\' => drop(self.next()),
                '{' => open += 1,
                '}' => open -= 1,
                _ => {}
            }
            if open == 0 {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stops(snippet: &Snippet) -> Vec<(u32, Vec<&str>)> {
        snippet.stops.iter().map(|s| (s.index, s.ranges.iter().map(|r| &snippet.text[r.clone()]).collect())).collect()
    }

    #[test]
    fn a_c_call() {
        let s = parse_snippet("printf(${1:const char *restrict format, ...})$0");
        assert_eq!(s.text, "printf(const char *restrict format, ...)");
        assert_eq!(stops(&s), [(1, vec!["const char *restrict format, ..."]), (0, vec![""])]);
        assert_eq!(s.stops[1].ranges[0], 40..40);
    }

    #[test]
    fn nested_linked_and_chosen() {
        let s = parse_snippet("for (${1:int ${2:i}} = 0; $2 < ${3|10,n\\,m|}; ++$2) {\n\t$0\n}");
        assert_eq!(s.text, "for (int i = 0; i < 10; ++i) {\n\t\n}");
        assert_eq!(stops(&s), [(1, vec!["int i"]), (2, vec!["i", "i", "i"]), (3, vec!["10"]), (0, vec![""])]);
        assert_eq!(s.stops[2].choices, ["10", "n,m"]);
    }

    #[test]
    fn escapes_variables_and_broken_text() {
        assert_eq!(parse_snippet(r#"a\$b \} \\ "\n" $ 5$"#).text, "a$b } \\ \"\\n\" $ 5$");
        assert_eq!(parse_snippet("${TM_FILENAME:main.c} $NAME!").text, "main.c !");
        assert_eq!(parse_snippet("x${1/(.*)/${1:/upcase}/}y").text, "xy");
        for broken in ["${", "${1", "${1:", "${1:a", "${1|", "${1|a,", "\\", "$", "${}", "$99999999999999"] {
            parse_snippet(broken);
        }
        parse_snippet(&"${1:".repeat(100_000));
    }
}

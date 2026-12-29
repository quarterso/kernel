//! Shell lines. On Windows a line is for `cmd.exe /C`, elsewhere for `sh -c`.

use crate::Os;

/// One word, quoted so the shell passes it on as it is.
pub fn quote(os: Os, s: &str) -> String {
    let safe = |c: char| {
        c.is_alphanumeric()
            || "_-./:=@+,".contains(c)
            || (os == Os::Windows && c == '\\')
            || (os != Os::Windows && c == '%')
    };
    if !s.is_empty() && s.chars().all(safe) {
        return s.to_string();
    }
    if os != Os::Windows {
        return format!("'{}'", s.replace('\'', r"'\''"));
    }
    let word = windows_word(s);
    // `cmd.exe` does not know `\"`. A quote inside the word would end its quoting there, and a `&` after that would
    // start a second command. It also fills in `%NAME%` inside quotes. With a `^` before each sign it does neither.
    if s.contains('"') || s.matches('%').count() > 1 { caret(&word) } else { word }
}

/// A word for `cmd.exe` in which `%NAME%` still means the variable.
pub fn quote_with_variables(os: Os, s: &str) -> String {
    let word = quote(os, s);
    if os == Os::Windows && !s.contains('"') && word.starts_with('^') { windows_word(s) } else { word }
}

/// The text as `cmd.exe` hands it on, with no sign in it that means something to `cmd.exe` itself.
pub fn caret(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if "\"&|<>^()%".contains(c) {
            out.push('^');
        }
        out.push(c);
    }
    out
}

/// In double quotes, by the rules of the Microsoft C runtime: backslashes count only before a quote.
fn windows_word(s: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in s.chars() {
        if c == '"' {
            out.push_str(&"\\".repeat(slashes + 1));
        }
        slashes = if c == '\\' { slashes + 1 } else { 0 };
        out.push(c);
    }
    out.push_str(&"\\".repeat(slashes));
    out.push('"');
    out
}

/// The word that names the program. `cmd.exe` takes a `/` in it for an option,
/// so `build/amp.exe` has to be `build\amp.exe` there.
pub fn program(os: Os, s: &str) -> String {
    // In the name of a program a space after `^"` would end it. No Windows path holds a quote.
    if os == Os::Windows { quote_with_variables(os, &s.replace('/', "\\")) } else { quote(os, s) }
}

/// Words joined into one line. The first names the program.
pub fn line<S: AsRef<str>>(os: Os, words: &[S]) -> String {
    let word = |(i, w): (usize, &S)| if i == 0 { program(os, w.as_ref()) } else { quote(os, w.as_ref()) };
    words.iter().enumerate().map(word).collect::<Vec<_>>().join(" ")
}

/// A line someone wrote, with the same done to its first word. Only a word that
/// is surely a path is touched: `dir/b` is a command with an option.
pub fn fix_program(os: Os, line: &str) -> String {
    let mut quoted = false;
    let end = line.find(|c: char| {
        quoted ^= c == '"';
        c.is_whitespace() && !quoted
    });
    let (word, rest) = line.split_at(end.unwrap_or(line.len()));
    let bare = word.trim_start_matches('"');
    let drive = bare.len() > 1 && bare.as_bytes()[1] == b':';
    let lower = bare.trim_end_matches('"').to_lowercase();
    let path = drive
        || bare.starts_with("./")
        || bare.starts_with("../")
        || [".exe", ".bat", ".cmd"].iter().any(|e| lower.ends_with(e));
    if os == Os::Windows && path { word.replace('/', "\\") + rest } else { line.to_string() }
}

/// Splits a parameter string the way the JetBrains IDEs do: spaces split,
/// double quotes keep words together, a backslash before a quote keeps the quote.
pub fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'"') => {
                chars.next();
                word.get_or_insert_default().push('"');
            }
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            c if c.is_whitespace() && !quoted => out.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    out
}

/// Where in a shell line a piece of text is about to go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Not a shell line at all: a path, an argument or a variable's value.
    Raw,
    Bare,
    Single,
    Double,
    /// Between `^"` and `^"` in a line for `cmd.exe`.
    Caret,
}

/// `value` written so it stays one piece at that place of the line.
pub fn escape(os: Os, place: Place, value: &str) -> String {
    match place {
        Place::Raw => value.to_string(),
        Place::Bare => quote(os, value),
        Place::Caret => caret(&value.replace('"', "\\\"")),
        _ if os == Os::Windows => value.to_string(),
        Place::Single => value.replace('\'', r"'\''"),
        Place::Double => {
            let mut out = String::new();
            for c in value.chars() {
                if matches!(c, '\\' | '"' | '$' | '`') {
                    out.push('\\');
                }
                out.push(c);
            }
            out
        }
    }
}

/// No variable has a longer name. The limit keeps hostile text from costing a
/// search to the end of the file at every `${`.
const MAX_NAME: usize = 400;

/// Replaces each `${name}`. The callback hears the name and the place it stands
/// in, and answers with the text to put there or `None` to leave it alone.
/// `os` is `None` for text that is not a shell line. One pass only: what is put
/// in is never looked at again, so a value cannot pull in other values.
pub fn expand(text: &str, os: Option<Os>, f: &mut dyn FnMut(&str, Place) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut place = if os.is_some() { Place::Bare } else { Place::Raw };
    let posix = os.is_some_and(|o| o != Os::Windows);
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(inner) = rest.strip_prefix("${")
            && let Some(end) = inner.bytes().take(MAX_NAME).position(|b| b == b'}')
            && !inner[..end].contains("${")
        {
            match f(&inner[..end], place) {
                Some(v) => out.push_str(&v),
                None => out.push_str(&rest[..end + 3]),
            }
            rest = &inner[end + 1..];
            continue;
        }
        let mut take = c.len_utf8();
        match (place, c) {
            (Place::Bare, '"') => place = Place::Double,
            (Place::Double, '"') => place = Place::Bare,
            (Place::Bare, '\'') if posix => place = Place::Single,
            (Place::Single, '\'') => place = Place::Bare,
            (Place::Bare | Place::Caret, '^') if !posix && rest.starts_with("^\"") => {
                place = if place == Place::Bare { Place::Caret } else { Place::Bare };
                take = 2;
            }
            // `\^"` is a quote in the word, and `\\^"` a backslash and the end of it.
            (Place::Caret, '\\') if rest.starts_with("\\^\"") => take = 3,
            (Place::Caret, '\\') if rest.starts_with("\\\\") => take = 2,
            (Place::Bare | Place::Double, '\\') if posix => {
                // An escaped quote opens nothing. An escaped `$` is not a variable.
                take += rest[1..].chars().next().map_or(0, char::len_utf8);
            }
            _ => {}
        }
        out.push_str(&rest[..take]);
        rest = &rest[take..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        for (s, unix, windows) in [
            ("a.c", "a.c", "a.c"),
            ("", "''", "\"\""),
            ("my file", "'my file'", "\"my file\""),
            ("it's", r"'it'\''s'", "\"it's\""),
            ("$HOME", "'$HOME'", "\"$HOME\""),
            (r"C:\x", r"'C:\x'", r"C:\x"),
            (r"C:\my dir\", r"'C:\my dir\'", r#""C:\my dir\\""#),
            (r#"say "hi""#, r#"'say "hi"'"#, r#"^"say \^"hi\^"^""#),
            (r#"a "b & c\"#, r#"'a "b & c\'"#, r#"^"a \^"b ^& c\\^""#),
            ("50% %X%", "'50% %X%'", "^\"50^% ^%X^%^\""),
            ("*.c;rm", "'*.c;rm'", "\"*.c;rm\""),
        ] {
            assert_eq!(quote(Os::Linux, s), unix);
            assert_eq!(quote(Os::Windows, s), windows);
        }
    }

    #[test]
    fn cmd_wants_backslashes_in_a_program() {
        for (from, to) in [
            ("./build/amp.exe a/b", r".\build\amp.exe a/b"),
            ("\"C:\\my dir\"/amp -x", r#""C:\my dir"\amp -x"#),
            ("tools/x.bat", r"tools\x.bat"),
            ("dir/b src", "dir/b src"),
            ("make a/b.o", "make a/b.o"),
            ("", ""),
            ("é/x", "é/x"),
        ] {
            assert_eq!(fix_program(Os::Windows, from), to);
            assert_eq!(fix_program(Os::Linux, from), from);
        }
        assert_eq!(line(Os::Windows, &["C:/x y/a.exe", "b/c"]), r#""C:\x y\a.exe" b/c"#);
    }

    #[test]
    fn splitting() {
        assert_eq!(split_args(r#"  a "b c" d"e f"g \"h\" "" "#), ["a", "b c", "de fg", "\"h\"", ""]);
        assert_eq!(split_args("\"open quote"), ["open quote"]);
        assert!(split_args("  ").is_empty());
    }

    #[test]
    fn expand_knows_its_place() {
        let mut f = |n: &str, p: Place| (n == "f").then(|| escape(Os::Mac, p, "a 'b' $c"));
        assert_eq!(expand("x ${f}", Some(Os::Mac), &mut f), r"x 'a '\''b'\'' $c'");
        assert_eq!(expand("'${f}'", Some(Os::Mac), &mut f), r"'a '\''b'\'' $c'");
        assert_eq!(expand("\"${f}\"", Some(Os::Mac), &mut f), r#""a 'b' \$c""#);
        assert_eq!(expand("${f}", None, &mut f), "a 'b' $c");
        assert_eq!(expand(r"\${f} ${HOME} ${", Some(Os::Mac), &mut f), r"\${f} ${HOME} ${");
        assert_eq!(expand("${a${f}}é", None, &mut f), "${aa 'b' $c}é");
    }
}

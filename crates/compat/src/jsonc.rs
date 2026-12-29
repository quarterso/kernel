//! JSON with comments and trailing commas, as VS Code writes it.

use serde_json::Value;

/// Parses JSON with `//` and `/* */` comments, trailing commas and a byte order
/// mark. A file with nothing in it is `Null`, as VS Code takes it. Errors name
/// the line and column in the original text.
pub fn parse_jsonc(text: &str) -> Result<Value, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let plain = to_json(text)?;
    if plain.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&plain).map_err(|e| e.to_string())
}

/// Blanks comments and trailing commas with spaces, so places in an error
/// message still point at the original text.
fn to_json(text: &str) -> Result<String, String> {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    // The last byte that is not space or comment, and where it is.
    let mut last = (b' ', 0);
    let mut before_comma = b' ';
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                last = (b'"', 0);
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    out[i] = b' ';
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let start = i;
                let end = text[i + 2..].find("*/").map(|n| i + 2 + n + 2).ok_or_else(|| {
                    let line = text[..start].matches('\n').count() + 1;
                    format!("the comment that starts on line {line} never ends")
                })?;
                for c in &mut out[start..end] {
                    if *c != b'\n' {
                        *c = b' ';
                    }
                }
                i = end;
            }
            c => {
                if matches!(c, b'}' | b']')
                    && last.0 == b','
                    && !matches!(before_comma, b',' | b'[' | b'{' | b':' | b' ')
                {
                    out[last.1] = b' ';
                }
                if !c.is_ascii_whitespace() {
                    if c == b',' {
                        before_comma = last.0;
                    }
                    last = (c, i);
                }
                i += 1;
            }
        }
    }
    // Whole characters were replaced by spaces, so this is still UTF-8.
    String::from_utf8(out).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn comments_commas_and_bom() {
        let t = "\u{feff}{\n  // line\n  \"a\": 1, /* block é */\n  \"b\": [1, 2, /* x */ ],\n  \"url\": \"http://x/*y*/,}\", // end\n}\n";
        assert_eq!(parse_jsonc(t), Ok(json!({"a": 1, "b": [1, 2], "url": "http://x/*y*/,}"})));
    }

    #[test]
    fn escaped_quotes_do_not_end_a_string() {
        assert_eq!(parse_jsonc(r#"{"a": "x\"// not a comment\\"}"#), Ok(json!({"a": "x\"// not a comment\\"})));
    }

    #[test]
    fn empty_is_null() {
        assert_eq!(parse_jsonc(""), Ok(Value::Null));
        assert_eq!(parse_jsonc("// nothing here\n"), Ok(Value::Null));
    }

    #[test]
    fn errors_say_where() {
        assert_eq!(
            parse_jsonc("{\n \"a\": /* no */ 1\n \"b\": 2}").unwrap_err(),
            "expected `,` or `}` at line 3 column 2"
        );
        assert_eq!(parse_jsonc("{}\n\n/* open").unwrap_err(), "the comment that starts on line 3 never ends");
        // Only a comma after a value is a trailing comma.
        for bad in ["[,]", "{,}", "[1,,]", "{\"a\":,}", "\"open", "\"open\\", "{", "/", "[1 2]"] {
            assert!(parse_jsonc(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn deep_nesting_is_an_error_not_a_crash() {
        assert!(parse_jsonc(&"[".repeat(1_000_000)).unwrap_err().contains("recursion limit"));
    }
}

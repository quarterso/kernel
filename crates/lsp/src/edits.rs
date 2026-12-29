//! Turning positions into byte offsets and back, and applying edits.

use std::ops::Range;

use crate::types::{Encoding, LspPos, TextEdit};

/// The byte offset of `pos` in `text`. A column past the end of its line gives the end of the
/// line, and a line past the end gives the end of the text, as the protocol asks. Never splits a
/// character.
pub fn offset_at(text: &str, pos: LspPos, encoding: Encoding) -> usize {
    let mut start = 0;
    for _ in 0..pos.line {
        match text[start..].find('\n') {
            Some(at) => start += at + 1,
            None => return text.len(),
        }
    }
    let line = text[start..].split('\n').next().unwrap_or("");
    let line = line.strip_suffix('\r').unwrap_or(line);
    let mut units = 0;
    for (at, c) in line.char_indices() {
        units += width(c, encoding);
        if units > pos.character {
            return start + at;
        }
    }
    start + line.len()
}

/// The position of a byte offset. An offset inside a character counts as its start.
pub fn pos_at(text: &str, offset: usize, encoding: Encoding) -> LspPos {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = &text[..offset];
    let start = before.rfind('\n').map_or(0, |at| at + 1);
    LspPos {
        line: before.bytes().filter(|b| *b == b'\n').count() as u32,
        character: before[start..].chars().map(|c| width(c, encoding)).sum(),
    }
}

fn width(c: char, encoding: Encoding) -> u32 {
    match encoding {
        Encoding::Utf16 => c.len_utf16() as u32,
        Encoding::Utf8 => c.len_utf8() as u32,
    }
}

/// Applies edits that were all made against `text`, in any order. Edits that overlap are refused,
/// because there is no right answer for them.
pub fn apply_edits(text: &str, edits: &[TextEdit], encoding: Encoding) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (range, new) in ordered(text, edits, encoding)? {
        out.push_str(&text[at..range.start]);
        out.push_str(new);
        at = range.end;
    }
    out.push_str(&text[at..]);
    Ok(out)
}

/// The edits as byte ranges, first to last. Inserts at one place keep their order.
pub(crate) fn ordered<'a>(
    text: &str,
    edits: &'a [TextEdit],
    encoding: Encoding,
) -> Result<Vec<(Range<usize>, &'a str)>, String> {
    let mut list: Vec<_> = edits
        .iter()
        .map(|edit| {
            let start = offset_at(text, edit.range.start, encoding);
            (start..offset_at(text, edit.range.end, encoding), edit.text.as_str())
        })
        .collect();
    // An insert goes before a replacement that starts at the same place.
    list.sort_by_key(|(range, _)| (range.start, range.end));
    let mut at = 0;
    for (range, _) in &list {
        if range.start < at || range.end < range.start {
            return Err("the edits overlap, so none were applied".into());
        }
        at = range.end;
    }
    Ok(list)
}

/// The one edit that turns `old` into `new`: what is left after the common start and end.
pub(crate) fn difference(old: &str, new: &str) -> (Range<usize>, Range<usize>) {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let mut start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    // Servers do not agree on what a position between \r and \n means, so never use one.
    if start > 0 && a[start - 1] == b'\r' {
        start -= 1;
    }
    let most = a.len().min(b.len()) - start;
    let mut tail = a.iter().rev().zip(b.iter().rev()).take(most).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(a.len() - tail) || !new.is_char_boundary(b.len() - tail) {
        tail -= 1;
    }
    if tail > 0 && a[a.len() - tail] == b'\n' {
        tail -= 1;
    }
    (start..a.len() - tail, start..b.len() - tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(a: (u32, u32), b: (u32, u32), text: &str) -> TextEdit {
        TextEdit { range: LspPos::new(a.0, a.1)..LspPos::new(b.0, b.1), text: text.into() }
    }

    #[test]
    fn columns_count_in_the_agreed_unit() {
        let text = "a\u{1f600}b\r\n\u{e9}x";
        let b = text.find('b').unwrap();
        assert_eq!(pos_at(text, b, Encoding::Utf16), LspPos::new(0, 3));
        assert_eq!(pos_at(text, b, Encoding::Utf8), LspPos::new(0, 5));
        let x = text.find('x').unwrap();
        assert_eq!(pos_at(text, x, Encoding::Utf16), LspPos::new(1, 1));
        assert_eq!(offset_at(text, LspPos::new(0, 3), Encoding::Utf16), b);
        assert_eq!(offset_at(text, LspPos::new(0, 5), Encoding::Utf8), b);
        // The middle of the emoji, past the end of a line, past the end of the text.
        assert_eq!(offset_at(text, LspPos::new(0, 2), Encoding::Utf16), 1);
        assert_eq!(offset_at(text, LspPos::new(0, 99), Encoding::Utf16), b + 1);
        assert_eq!(offset_at(text, LspPos::new(9, 0), Encoding::Utf16), text.len());
    }

    #[test]
    fn edits_apply_together_and_overlaps_are_refused() {
        let text = "int a;\nint b;\n";
        let edits = [edit((1, 4), (1, 5), "bee"), edit((0, 0), (0, 0), "#x\n"), edit((0, 0), (0, 3), "long")];
        assert_eq!(apply_edits(text, &edits, Encoding::Utf16).unwrap(), "#x\nlong a;\nint bee;\n");
        let clash = [edit((0, 0), (0, 3), ""), edit((0, 2), (0, 4), "")];
        assert!(apply_edits(text, &clash, Encoding::Utf16).is_err());
        let backwards = [edit((1, 0), (0, 0), "")];
        assert!(apply_edits(text, &backwards, Encoding::Utf16).is_err());
    }

    #[test]
    fn the_difference_rebuilds_the_new_text() {
        let cases = [
            ("", ""), ("", "a"), ("aaa", "aa"), ("ab\r\ncd", "ab\r\n\r\ncd"), ("a\r\nb", "a\nb"),
            ("caf\u{e9}", "caf\u{ea}"), ("\u{1f600}", "\u{1f601}"), ("x = 1;\n", "x = 12;\n"),
        ];
        for (old, new) in cases {
            for (old, new) in [(old, new), (new, old)] {
                let (a, b) = difference(old, new);
                let mut out = old.to_string();
                out.replace_range(a, &new[b]);
                assert_eq!(out, new);
            }
        }
    }
}

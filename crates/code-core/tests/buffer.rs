mod common;
use common::{after, ed, show};
use quarter_code::{Buffer, FindQuery, Indent, Language, Motion, Pos, Selection};

fn p(line: usize, col: usize) -> Pos {
    Pos::new(line, col)
}

fn q(text: &str) -> FindQuery {
    FindQuery::new(text)
}

#[test]
fn text_comes_back_as_it_was() {
    for text in ["", "a", "a\n", "a\nb", "a\r\nb\r\n", "\r\n", "\u{feff}a\r\n", "a\rb", "\0\u{7f}", "é\u{2028}x\n"] {
        assert_eq!(Buffer::new(text).text(), text);
    }
    let b = Buffer::new("\u{feff}one\r\ntwo");
    assert!(b.is_crlf() && b.has_bom() && !b.ends_with_newline() && !b.had_mixed_line_ends());
    assert_eq!((b.line_count(), b.line(0), b.line(1), b.line(9)), (2, "one".into(), "two".into(), "".into()));
    assert_eq!(b.text_lf(), "one\ntwo");
    let b = Buffer::new("a\n");
    assert_eq!((b.line_count(), b.ends_with_newline()), (2, true));
}

#[test]
fn mixed_line_ends_take_the_common_one_and_say_so() {
    let mut b = Buffer::new("a\r\nb\r\nc\n");
    assert!(b.had_mixed_line_ends());
    assert_eq!(b.text(), "a\r\nb\r\nc\r\n");
    b.mark_saved();
    assert!(!b.had_mixed_line_ends());
    assert_eq!(Buffer::new("a\r\nb\nc\n").text(), "a\nb\nc\n");
}

#[test]
fn inserted_line_ends_follow_the_file() {
    let mut b = Buffer::new("a\r\n");
    b.insert("x\r\ny\n");
    assert_eq!(b.text(), "x\r\ny\r\na\r\n");
    b.set_crlf(false);
    assert_eq!(b.text(), "x\ny\na\n");
    b.mark_saved();
    assert!(!b.is_dirty());
    b.set_crlf(true);
    assert!(b.is_dirty());
}

#[test]
fn version_and_dirty() {
    let mut b = Buffer::new("a");
    let v = b.version();
    b.move_cursors(Motion::Right, false);
    assert_eq!(b.version(), v);
    b.insert("b");
    assert!(b.version() > v && b.is_dirty());
    b.mark_saved();
    assert!(!b.is_dirty());
    // Saving ends the undo step, so the saved text is a place that undo stops at.
    b.insert("c");
    assert!(b.is_dirty());
    let v = b.version();
    assert!(b.undo());
    assert!(b.version() != v && !b.is_dirty());
    assert!(b.undo());
    assert!(b.is_dirty());
    assert!(!b.undo());
    assert!(b.redo());
    assert!(!b.is_dirty());
    // An edit that changes nothing is no edit.
    let v = b.version();
    b.replace(p(0, 0)..p(0, 1), "a");
    b.insert("");
    assert_eq!((b.version(), b.is_dirty()), (v, false));
}

#[test]
fn indent_is_read_from_the_text() {
    let is = |text: &str| Indent::detect(text);
    assert_eq!(is("a\nb\n"), None);
    assert_eq!(is("a\n  b\n    c\n  d\n"), Some(Indent { tabs: false, width: 2 }));
    assert_eq!(is("a\n    b\n        c\n"), Some(Indent { tabs: false, width: 4 }));
    assert_eq!(is("a\n\tb\n\t\tc\n  d\n"), Some(Indent { tabs: true, width: 4 }));
    // The stars of a block comment are one space in, and that is not an indent.
    assert_eq!(is("/*\n * a\n * b\n */\nx\n    y\n"), Some(Indent { tabs: false, width: 4 }));
    let mut b = Buffer::new("all:\n");
    b.set_language(Language::Makefile);
    assert!(b.indent.tabs);
}

#[test]
fn places_that_do_not_exist_are_moved() {
    let mut b = Buffer::new("aé\nb");
    assert_eq!(b.clip_pos(p(0, 2)), p(0, 1));
    assert_eq!(b.clip_pos(p(0, 99)), p(0, 3));
    assert_eq!(b.clip_pos(p(9, 0)), p(1, 1));
    b.set_selection(Selection::new(p(7, 7), p(0, 2)));
    assert_eq!(show(&b), "a»é\nb«");
    b.replace(p(0, 2)..p(usize::MAX, usize::MAX), "");
    assert_eq!(b.text(), "a");
    assert_eq!(b.text_in(p(5, 5)..p(0, 0)), "a");
}

#[test]
fn arrows_move_by_grapheme() {
    // A letter with a combining accent, a flag (two code points) and a family (joined with U+200D).
    let text = "e\u{301}🇨🇿👨‍👩‍👧x";
    let mut b = Buffer::new(text);
    let mut cols = vec![];
    for _ in 0..4 {
        b.move_cursors(Motion::Right, false);
        cols.push(b.primary().head.col);
    }
    assert_eq!(cols, [3, 11, 29, 30]);
    for _ in 0..3 {
        b.move_cursors(Motion::Left, false);
    }
    assert_eq!(b.primary().head.col, 3);
    b.delete();
    assert_eq!(b.text(), "e\u{301}👨‍👩‍👧x");
    b.backspace();
    assert_eq!(b.text(), "👨‍👩‍👧x");
}

#[test]
fn motions() {
    let go = |marked: &str, motion, extend| after(marked, |b| b.move_cursors(motion, extend));
    assert_eq!(go("a|\nb", Motion::Right, false), "a\n|b");
    assert_eq!(go("a\n|b", Motion::Left, false), "a|\nb");
    assert_eq!(go("|a", Motion::Left, false), "|a");
    assert_eq!(go("a|", Motion::Right, false), "a|");
    assert_eq!(go("a«bc»d", Motion::Left, false), "a|bcd");
    assert_eq!(go("a»bc«d", Motion::Right, false), "abc|d");
    assert_eq!(go("a«bc»d", Motion::Right, true), "a«bcd»");
    assert_eq!(go("foo.bar_1 |", Motion::WordLeft, false), "foo.|bar_1 ");
    assert_eq!(go("|foo.bar", Motion::WordRight, false), "foo|.bar");
    assert_eq!(go("foo|  == b", Motion::WordRight, false), "foo  ==| b");
    assert_eq!(go("a|\n  b", Motion::WordRight, false), "a\n|  b");
    assert_eq!(go("|náš e\u{301}te\u{301}", Motion::WordRight, true), "«náš» e\u{301}te\u{301}");
    assert_eq!(go("    ab|c", Motion::LineStart, false), "    |abc");
    assert_eq!(go("    |abc", Motion::LineStart, false), "|    abc");
    assert_eq!(go("|    abc", Motion::LineStart, false), "    |abc");
    assert_eq!(go("a|bc\nd", Motion::LineEnd, true), "a«bc»\nd");
    assert_eq!(go("ab\nc|d", Motion::FileStart, true), "»ab\nc«d");
    assert_eq!(go("a|b\ncd", Motion::FileEnd, false), "ab\ncd|");
    assert_eq!(go("a\nb\nc\nd|", Motion::PageUp(2), false), "a\nb|\nc\nd");
    assert_eq!(go("|a\nb\nc\nd", Motion::PageDown(99), false), "a\nb\nc\n|d");
    assert_eq!(go("a|b\ncd", Motion::Up, false), "|ab\ncd");
    assert_eq!(go("ab\n|cd", Motion::Down, false), "ab\ncd|");
}

#[test]
fn up_and_down_keep_the_column() {
    let mut b = ed("abcdef|g\nab\n\tabcdef");
    b.move_cursors(Motion::Down, false);
    assert_eq!(show(&b), "abcdefg\nab|\n\tabcdef");
    b.move_cursors(Motion::Down, false);
    // A tab is four columns wide, so column 6 is two letters behind it.
    assert_eq!(show(&b), "abcdefg\nab\n\tab|cdef");
    b.move_cursors(Motion::Up, false);
    b.move_cursors(Motion::Up, false);
    assert_eq!(show(&b), "abcdef|g\nab\n\tabcdef");
}

#[test]
fn selections_sort_and_merge() {
    let mut b = Buffer::new("one two three");
    b.set_cursor(p(0, 8));
    b.add_cursor(p(0, 2));
    b.add_cursor(p(0, 2));
    assert_eq!(show(&b), "on|e two |three");
    assert_eq!((b.primary().head.col, b.newest().head.col), (8, 2));
    b.extend_to(p(0, 8));
    assert_eq!(show(&b), "on«e two »three");
    assert_eq!(b.selections().len(), 1);
    b.add_cursor(p(0, 12));
    b.clear_extra();
    assert_eq!(show(&b), "on«e two »three");
    assert_eq!(after("a|b|c", |b| b.move_cursors(Motion::LineEnd, true)), "a«bc»");
}

#[test]
fn selecting() {
    assert_eq!(after("a|b\nc", |b| b.select_all()), "«ab\nc»");
    assert_eq!(after("a\nb|b\nc", |b| b.select_line()), "a\n«bb\n»c");
    assert_eq!(after("a\nb\nc|", |b| (b.select_line(), b.select_line()).1), "a\nb\n«c»");
    let word = |text: &str, col| {
        let mut b = Buffer::new(text);
        b.select_word_at(p(0, col));
        show(&b)
    };
    assert_eq!(word("let foo_1 = 2;", 6), "let «foo_1» = 2;");
    assert_eq!(word("foo(bar)", 3), "«foo»(bar)");
    assert_eq!(word("foo(bar)", 4), "foo(«bar»)");
    assert_eq!(word("a == b", 2), "a «==» b");
    assert_eq!(word("", 0), "|");
}

#[test]
fn next_occurrence() {
    let mut b = ed("x foo\nfoobar f|oo\nfoo foo");
    b.add_next_occurrence();
    assert_eq!(show(&b), "x foo\nfoobar «foo»\nfoo foo");
    // It began with a word, so `foobar` does not count, and it goes on from the top.
    for _ in 0..9 {
        b.add_next_occurrence();
    }
    assert_eq!(show(&b), "x «foo»\nfoobar «foo»\n«foo» «foo»");
    b.insert("z");
    assert_eq!(b.text(), "x z\nfoobar z\nz z");

    // With text selected by hand it finds that text anywhere.
    let mut b = ed("«foo» foobar Foo");
    b.add_next_occurrence();
    b.add_next_occurrence();
    assert_eq!(show(&b), "«foo» «foo»bar Foo");
}

#[test]
fn finding() {
    let b = Buffer::new("Foo foo\nfoobar a+b\n");
    let cols = |q: &FindQuery| b.find(q).unwrap().iter().map(|r| (r.start.line, r.start.col, r.end.col)).collect::<Vec<_>>();
    assert_eq!(cols(&q("foo")), [(0, 0, 3), (0, 4, 7), (1, 0, 3)]);
    assert_eq!(cols(&FindQuery { case_sensitive: true, ..q("foo") }), [(0, 4, 7), (1, 0, 3)]);
    assert_eq!(cols(&FindQuery { whole_word: true, ..q("foo") }), [(0, 0, 3), (0, 4, 7)]);
    assert_eq!(cols(&q("a+b")), [(1, 7, 10)]);
    assert_eq!(cols(&FindQuery { whole_word: true, ..q("+b") }), [(1, 8, 10)]);
    assert_eq!(cols(&FindQuery { regex: true, ..q("^f\\w+") }), [(0, 0, 3), (1, 0, 6)]);
    assert_eq!(cols(&FindQuery { regex: true, whole_word: true, ..q("foob|foobar") }), [(1, 0, 6)]);
    assert_eq!(cols(&q("")), []);
    assert_eq!(b.find(&q("FOO\r\nfoo")).unwrap(), [p(0, 4)..p(1, 3)]);
}

#[test]
fn a_bad_pattern_says_why() {
    let b = Buffer::new("a");
    for pattern in ["(", "a)(b", "[z-a]", "(?P<n", "\\", "a{999999}{999999}"] {
        let query = FindQuery { regex: true, whole_word: true, ..q(pattern) };
        assert!(!b.find(&query).unwrap_err().is_empty(), "{pattern}");
    }
    let e = b.find(&FindQuery { regex: true, ..q("a)(b") }).unwrap_err();
    assert!(e.contains("unopened group"), "{e}");
}

#[test]
fn replacing() {
    let mut b = ed("a.b a.b c|");
    assert_eq!(b.replace_all(&q("a.b"), "$1\\n"), Ok(2));
    assert_eq!(show(&b), "$1\\n $1\\n c|");
    assert!(b.undo());
    assert_eq!(show(&b), "a.b a.b c|");

    let groups = FindQuery { regex: true, ..q(r"(\w)\.(\w)") };
    assert_eq!(b.replace_match(&groups, p(0, 4)..p(0, 7), r"${2}x$1\n\\"), Ok(true));
    assert_eq!(b.text(), "a.b bxa\n\\ c");
    assert_eq!(b.replace_match(&groups, p(0, 1)..p(0, 2), "z"), Ok(false));
    assert_eq!(b.replace_all(&FindQuery { regex: true, ..q("^") }, "- "), Ok(2));
    assert_eq!(b.text(), "- a.b bxa\n- \\ c");
}

#[test]
fn utf16() {
    // é is 2 bytes and 1 unit, 𝄞 is 4 bytes and 2 units.
    let b = Buffer::new("é𝄞a\r\nb𝄞");
    let pairs = [((0, 0), 0), ((0, 2), 1), ((0, 6), 3), ((0, 7), 4), ((1, 0), 5), ((1, 1), 6), ((1, 5), 8)];
    for ((line, col), units) in pairs {
        assert_eq!(b.pos_to_utf16(p(line, col)), units);
        assert_eq!(b.utf16_to_pos(units), p(line, col));
    }
    assert_eq!(b.utf16_to_pos(2), p(0, 2));
    assert_eq!(b.utf16_to_pos(999), p(1, 5));
    assert_eq!(b.pos_to_utf16_col(p(1, 5)), (1, 3));
    assert_eq!(b.utf16_col_to_pos(1, 3), p(1, 5));
    assert_eq!(b.utf16_col_to_pos(0, 999), p(0, 7));
    assert_eq!(b.utf16_col_to_pos(0, usize::MAX), p(0, 7));
    assert_eq!(b.utf16_col_to_pos(9, 0), p(1, 5));
}

#[test]
fn brackets() {
    let b = Buffer::new("f(a[0], (b))\n{ ) }");
    assert_eq!(b.matching_bracket(p(0, 1)), Some(p(0, 11)));
    assert_eq!(b.matching_bracket(p(0, 12)), Some(p(0, 1)));
    assert_eq!(b.matching_bracket(p(0, 3)), Some(p(0, 5)));
    assert_eq!(b.matching_bracket(p(1, 0)), Some(p(1, 4)));
    assert_eq!(b.matching_bracket(p(1, 2)), None);
    assert_eq!(b.matching_bracket(p(0, 0)), None);
    assert_eq!(Buffer::new("((").matching_bracket(p(0, 0)), None);
}

#[test]
fn reload_is_one_step_and_clean() {
    let mut b = ed("one\ntwo|\nthree\n");
    b.insert("x");
    b.reload("zero\r\none\r\ntwo\r\nthree\r\n");
    assert_eq!(show(&b), "zero\none\ntwo|\nthree\n");
    assert!(b.is_crlf() && !b.is_dirty());
    assert!(b.undo());
    assert_eq!(show(&b), "one\ntwox|\nthree\n");
    assert!(b.is_dirty());
}

#[test]
fn every_occurrence() {
    let mut b = ed("x foo\nfoobar f|oo\nfoo Foo");
    b.select_every_occurrence();
    assert_eq!(show(&b), "x «foo»\nfoobar «foo»\n«foo» Foo");
    b.insert("z");
    assert_eq!(b.text(), "x z\nfoobar z\nz Foo");
    // Text selected by hand counts anywhere, and at an empty place nothing happens.
    let mut b = ed("«foo» foobar");
    b.select_every_occurrence();
    assert_eq!(show(&b), "«foo» «foo»bar");
    let mut b = ed("a\n|\nb");
    b.select_every_occurrence();
    assert_eq!(show(&b), "a\n|\nb");
}

#[test]
fn a_new_line_below_or_above() {
    for (from, above, to) in [
        ("a|b\ncd\n", false, "ab\n|\ncd\n"),
        ("ab\nc|d\n", true, "ab\n|\ncd\n"),
        ("a|b\ncd\n", true, "|\nab\ncd\n"),
        ("  a|b", false, "  ab\n  |"),
        ("a|b\nc|d", false, "ab\n|\ncd\n|"),
        ("a|b\nc|d", true, "|\nab\n|\ncd"),
    ] {
        let mut b = ed(from);
        b.open_line(above);
        assert_eq!(show(&b), to, "{from:?} above: {above}");
        b.undo();
        assert_eq!(b.text(), from.replace('|', ""), "one undo takes it back");
    }
}

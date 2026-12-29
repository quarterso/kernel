mod common;
use common::{after, ed, show};
use quarter_code::{Buffer, CommentStyle, Indent, Language, Motion, Pos};

fn p(line: usize, col: usize) -> Pos {
    Pos::new(line, col)
}

#[test]
fn typing_at_every_cursor() {
    assert_eq!(after("a|b\nc|d", |b| b.insert("xy")), "axy|b\ncxy|d");
    assert_eq!(after("«ab» c »d«", |b| b.insert("x")), "x| c x|");
    assert_eq!(after("|", |b| b.insert("a\r\nb")), "a\nb|");
}

#[test]
fn undo_goes_back_by_words() {
    let mut b = Buffer::new("");
    for c in "ab cd".chars() {
        b.insert(&c.to_string());
    }
    b.undo();
    assert_eq!(show(&b), "ab |");
    b.undo();
    assert_eq!(show(&b), "|");
    b.redo();
    b.redo();
    assert_eq!(show(&b), "ab cd|");
    // Moving away ends the step.
    b.insert("e");
    b.move_cursors(Motion::Left, false);
    b.insert("f");
    b.undo();
    assert_eq!(show(&b), "ab cd|e");
    // A new edit drops what could be redone.
    b.insert("g");
    assert!(!b.redo());
    b.backspace();
    b.backspace();
    b.undo();
    assert_eq!(show(&b), "ab cdg|e");
}

#[test]
fn brackets_close_themselves() {
    let keys = |marked: &str, keys: &str| {
        after(marked, |b| keys.chars().for_each(|c| b.insert(c.encode_utf8(&mut [0; 4]))))
    };
    assert_eq!(keys("|", "f(x"), "f(x|)");
    assert_eq!(keys("|", "f(x)"), "f(x)|");
    assert_eq!(keys("|", "([{\"a"), "([{\"a|\"}])");
    assert_eq!(keys("|", "([])"), "([])|");
    // Not in front of a word, and a bracket the user typed is not typed over.
    assert_eq!(keys("|x", "("), "(|x");
    assert_eq!(keys("f(a|)", ")"), "f(a)|)");
    assert_eq!(keys("|", "it's"), "it's|");
    assert_eq!(keys("|", "\"\"\""), "\"\"\"|");
    assert_eq!(keys("|\n|", "(a)"), "(a)|\n(a)|");
    assert_eq!(keys("«ab» »c«", "("), "(«ab») (»c«)");
    assert_eq!(keys("«ab»", "("), "(«ab»)");
    assert_eq!(keys("«ab»", ")"), ")|");
    let mut b = ed("«ab»");
    b.auto_close = false;
    b.insert("(");
    assert_eq!(show(&b), "(|");
}

#[test]
fn typed_pairs_are_forgotten_when_the_cursor_leaves() {
    let mut b = Buffer::new("");
    b.insert("(");
    b.move_cursors(Motion::Right, false);
    b.move_cursors(Motion::Left, false);
    b.insert(")");
    assert_eq!(show(&b), "()|)");
    // Backspace takes both sides only while the pair is still its own.
    assert_eq!(after("|", |b| (b.insert("("), b.backspace()).1), "|");
    assert_eq!(after("(|)", |b| b.backspace()), "|)");
}

#[test]
fn quotes_follow_the_language() {
    let mut b = Buffer::new("");
    b.set_language(Language::Rust);
    b.insert("&");
    b.insert("'");
    assert_eq!(show(&b), "&'|");
    let mut b = Buffer::new("");
    b.set_language(Language::Python);
    b.insert("'");
    assert_eq!(show(&b), "'|'");
}

#[test]
fn enter() {
    assert_eq!(after("    ab|c", |b| b.newline()), "    ab\n    |c");
    assert_eq!(after("  f() {|}", |b| b.newline()), "  f() {\n      |\n  }");
    assert_eq!(after("if x { |", |b| b.newline()), "if x { \n    |");
    assert_eq!(after("(|]", |b| b.newline()), "(\n    |]");
    assert_eq!(after("  |  ab", |b| b.newline()), "  \n  |  ab");
    // The indent of an empty line is not left behind.
    assert_eq!(after("a\n    |", |b| b.newline()), "a\n\n    |");
    assert_eq!(after("a|b\nc«d\ne»f", |b| b.newline()), "a\n|b\nc\n|f");
    assert_eq!(after("\tif a {|}", |b| b.newline()), "\tif a {\n\t\t|\n\t}");
    let python = |marked| {
        after(marked, |b| {
            b.set_language(Language::Python);
            b.newline();
        })
    };
    assert_eq!(python("def f():|"), "def f():\n    |");
    let verilog = |marked| {
        after(marked, |b| {
            b.set_language(Language::Verilog);
            b.newline();
        })
    };
    assert_eq!(verilog("always @(*) begin|"), "always @(*) begin\n    |");
    assert_eq!(verilog("x = my_begin|"), "x = my_begin\n|");
}

#[test]
fn deleting() {
    assert_eq!(after("a|b|c", |b| b.backspace()), "|c");
    assert_eq!(after("a\n|b", |b| b.backspace()), "a|b");
    assert_eq!(after("|a", |b| b.backspace()), "|a");
    assert_eq!(after("a«bc»d|e", |b| b.backspace()), "a|e");
    assert_eq!(after("a|", |b| b.delete()), "a|");
    assert_eq!(after("a|\nb", |b| b.delete()), "a|b");
    // In the indent it goes back to the tab stop.
    assert_eq!(after("      |a", |b| b.backspace()), "    |a");
    assert_eq!(after("        |a", |b| b.backspace()), "    |a");
    assert_eq!(after("a    |", |b| b.backspace()), "a   |");
    assert_eq!(after("foo bar|", |b| b.delete_word_left()), "foo |");
    assert_eq!(after("fo|o ba|r", |b| b.delete_word_left()), "|o |r");
    assert_eq!(after("f|oo|x", |b| b.delete_word_left()), "|x");
    assert_eq!(after("|foo bar", |b| b.delete_word_right()), "| bar");
    assert_eq!(after("a|bc\nd", |b| b.delete_to_line_end()), "a|\nd");
    assert_eq!(after("a|\nd", |b| b.delete_to_line_end()), "a|d");
}

#[test]
fn indenting() {
    assert_eq!(after("ab|c", |b| b.indent()), "ab  |c");
    assert_eq!(after("«a\n\nb\n»c", |b| b.indent()), "«    a\n\n    b\n»c");
    assert_eq!(after("a«b»", |b| b.indent()), "    a«b»");
    assert_eq!(after("    a|\n  b|\n\tc|\nd|", |b| b.outdent()), "a|\nb|\nc|\nd|");
    assert_eq!(after("      |a", |b| b.outdent()), "  |a");
    let tabs = |marked| {
        after(marked, |b| {
            b.indent = Indent { tabs: true, width: 8 };
            b.indent();
        })
    };
    assert_eq!(tabs("a|"), "a\t|");
    assert_eq!(tabs("«a»"), "«\ta»");
    let mut b = ed("a|");
    b.indent.width = 0;
    b.indent();
    b.outdent();
    b.backspace();
    assert_eq!(show(&b), "a|");
}

#[test]
fn comments() {
    let c = |marked: &str, language: Language| after(marked, |b| b.toggle_comment(&language.comment_style()));
    assert_eq!(c("  a|", Language::Rust), "  // a|");
    assert_eq!(c("  // a|", Language::Rust), "  a|");
    assert_eq!(c("//a|", Language::Rust), "a|");
    // The marks line up at the smallest indent, empty lines stay empty, and one open line comments them all.
    assert_eq!(c("«  a\n\n    # b\n  c»", Language::Python), "«  # a\n\n  #   # b\n  # c»");
    assert_eq!(c("«# a\n#   b»", Language::Python), "«a\n  b»");
    assert_eq!(c("a\n|", Language::Python), "a\n# |");
    assert_eq!(c("  <p>|x</p> ", Language::Html), "  <!-- <p>|x</p> --> ");
    assert_eq!(c("  <!-- <p>|x</p> --> ", Language::Html), "  <p>|x</p> ");
    assert_eq!(c("«a\nb»", Language::Css), "/* «a\nb» */");
    assert_eq!(c("a|", Language::PlainText), "a|");
    assert_eq!(after("/**/|", |b| b.toggle_comment(&Language::Css.comment_style())), "|");
    assert_eq!(after("/*/|", |b| b.toggle_comment(&Language::Css.comment_style())), "/* /*/ */|");
    assert_eq!(after("a|", |b| b.toggle_comment(&CommentStyle { line: Some("%"), block: None })), "% a|");
}

#[test]
fn moving_lines() {
    assert_eq!(after("a\nb|b\nc", |b| b.move_lines(true)), "b|b\na\nc");
    assert_eq!(after("a\nb|b\nc", |b| b.move_lines(false)), "a\nc\nb|b");
    assert_eq!(after("a|\nb", |b| b.move_lines(true)), "a|\nb");
    // The line end at the end of the file stays there.
    assert_eq!(after("a\nb|\n", |b| b.move_lines(false)), "a\nb|\n");
    assert_eq!(after("a\nb\n|", |b| b.move_lines(true)), "a\nb\n|");
    assert_eq!(after("a\n«b\nc\n»d\ne", |b| b.move_lines(false)), "a\nd\n«b\nc\n»e");
    assert_eq!(after("a\n«b\nc\n»d", |b| b.move_lines(false)), "a\nd\n«b\nc»");
    assert_eq!(after("a\nb|\nc\nd|", |b| b.move_lines(true)), "b|\na\nd|\nc");
    assert_eq!(after("a\n»b\nc«", |b| b.move_lines(true)), "»b\nc«\na");
}

#[test]
fn whole_lines() {
    assert_eq!(after("a|b\nc", |b| b.duplicate_lines()), "ab\na|b\nc");
    assert_eq!(after("«a\nb»", |b| b.duplicate_lines()), "a\nb\n«a\nb»");
    assert_eq!(after("|a", |b| b.duplicate_lines()), "a\n|a");
    assert_eq!(after("ab|\nc", |b| b.duplicate_lines_up()), "ab|\nab\nc");
    assert_eq!(after("«a\nb»", |b| b.duplicate_lines_up()), "«a\nb»\na\nb");
    assert_eq!(after("ab|\nc", |b| b.indent_lines()), "    ab|\nc");
    assert_eq!(after("a\nbb|b\ncccc", |b| b.delete_lines()), "a\ncc|cc");
    assert_eq!(after("ab\ncd|", |b| b.delete_lines()), "ab|");
    assert_eq!(after("ab|", |b| b.delete_lines()), "|");
    assert_eq!(after("a|\nb|\nc\nd|", |b| b.delete_lines()), "c|");
    assert_eq!(after("", |b| b.delete_lines()), "|");
}

#[test]
fn clipboard() {
    let mut b = ed("one\nt|wo\nthree");
    assert_eq!(b.copy(), "two\n");
    b.set_cursor(p(2, 3));
    b.paste("two\n");
    assert_eq!(show(&b), "one\ntwo\ntwo\nthr|ee");
    assert_eq!(b.cut(), "three\n");
    assert_eq!(show(&b), "one\ntwo\ntwo|");
    // The same text from another program is just text.
    let clip = b.clip().cloned();
    let mut other = ed("a|b");
    other.paste("three\n");
    assert_eq!(show(&other), "athree\n|b");
    let mut other = ed("a|b");
    other.set_clip(clip);
    other.paste("three\r\n");
    assert_eq!(show(&other), "three\na|b");

    // One piece for each cursor, or all of it at each when the count is another.
    let mut b = ed("«a» «b»\n");
    assert_eq!(b.cut(), "a\nb");
    assert_eq!(show(&b), "| |\n");
    b.paste("a\nb");
    assert_eq!(show(&b), "a| b|\n");
    b.add_cursor(p(1, 0));
    b.paste("a\nb");
    assert_eq!(b.text(), "aa\nb ba\nb\na\nb");
    assert_eq!(after("|\n|", |b| b.paste("x\ny\n")), "x|\ny|");
}

#[test]
fn edits_from_a_language_server() {
    let edits = vec![(p(1, 0)..p(1, 1), "B".to_string()), (p(0, 0)..p(0, 0), "x".into()), (p(0, 0)..p(0, 0), "y".into())];
    assert_eq!(after("a|\nb\nc", |b| assert!(b.apply_edits(edits))), "xya|\nB\nc");
    let mut b = ed("abcd|");
    assert!(!b.apply_edits(vec![(p(0, 0)..p(0, 3), "".into()), (p(0, 2)..p(0, 4), "".into())]));
    assert_eq!((b.text().as_str(), b.is_dirty()), ("abcd", false));
    // A completion ends behind the new text, and a whole file that changed in one place moves nothing else.
    assert_eq!(after("pri|;", |b| b.replace(p(0, 0)..p(0, 3), "println")), "println|;");
    let format = "fn a() {}\n\nfn b() {}\n";
    assert_eq!(after("fn a(){}\n\nfn b|() {}\n", |b| b.replace(p(0, 0)..p(9, 9), format)), "fn a() {}\n\nfn b|() {}\n");
    // é and è share their first byte.
    assert_eq!(after("xé|", |b| b.replace(p(0, 0)..p(0, 3), "xè")), "xè|");
}

#[test]
fn before_a_save() {
    assert_eq!(after("a \t\n  \nb|  ", |b| b.trim_trailing_space()), "a\n\nb|");
    assert_eq!(after("a|", |b| b.ensure_final_newline()), "a|\n");
    assert_eq!(after("a\n|", |b| b.ensure_final_newline()), "a\n|");
    assert_eq!(after("|", |b| b.ensure_final_newline()), "|");
    let mut b = Buffer::new("a \r\nb\r\n");
    b.trim_trailing_space();
    assert_eq!(b.text(), "a\r\nb\r\n");
}

/// Every command in a random order on text with hard characters. After each one the cursors must be on real places,
/// and undoing all of it must give the first text back.
#[test]
fn random_commands_never_break_the_buffer() {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let texts = ["", "\n", "fn a() {\n    b(\"é\");\n\n}\n", "👨‍👩‍👧\te\u{301}\r\n  x\r\n\r\n", "((((\n))))\n\t\tq  "];
    let typed = ["(", ")", "\"", "{", "}", "a", " ", "é", "\n", "x\ny", "👍"];
    let motions = [
        Motion::Left, Motion::Right, Motion::Up, Motion::Down, Motion::WordLeft, Motion::WordRight, Motion::LineStart,
        Motion::LineEnd, Motion::FileStart, Motion::FileEnd, Motion::PageUp(2), Motion::PageDown(3),
    ];
    let styles = [Language::Rust.comment_style(), Language::Html.comment_style()];
    for round in 0..400 {
        let text = texts[round % texts.len()];
        let mut b = Buffer::new(text);
        for _ in 0..60 {
            let at = p(random(8), random(12));
            match random(30) {
                0..=5 => b.insert(typed[random(typed.len())]),
                6..=9 => b.move_cursors(motions[random(motions.len())], random(2) == 0),
                10 => b.set_cursor(at),
                11 | 12 => b.add_cursor(at),
                13 => b.extend_to(at),
                14 => b.newline(),
                15 => b.backspace(),
                16 => b.delete(),
                17 => b.delete_word_left(),
                18 => b.delete_word_right(),
                19 => b.indent(),
                20 => b.outdent(),
                21 => b.toggle_comment(&styles[random(2)]),
                22 => b.move_lines(random(2) == 0),
                23 => b.duplicate_lines(),
                24 => b.delete_lines(),
                25 => {
                    let text = if random(2) == 0 { b.copy() } else { b.cut() };
                    b.set_cursor(at);
                    b.paste(&text);
                }
                26 => b.add_next_occurrence(),
                27 => b.replace(at..p(random(8), random(12)), typed[random(typed.len())]),
                28 => drop(b.undo()),
                _ => drop(b.redo()),
            }
            assert!(!b.selections().is_empty());
            for s in b.selections() {
                assert_eq!((b.clip_pos(s.head), b.clip_pos(s.anchor)), (s.head, s.anchor));
            }
            assert!(b.selections().windows(2).all(|w| w[0].end() < w[1].start()));
        }
        while b.undo() {}
        assert_eq!(b.text(), Buffer::new(text).text());
        assert!(!b.is_dirty());
    }
}

#[test]
fn text_that_was_never_saved_comes_back_unsaved() {
    let mut b = Buffer::new("a\r\nb\r\n");
    b.bring_back("a\r\nnew\r\nb\r\n");
    assert!(b.is_dirty(), "or a person would think it is on disk");
    assert_eq!(b.text(), "a\r\nnew\r\nb\r\n");
    b.undo();
    assert!(!b.is_dirty());
    assert_eq!(b.text(), "a\r\nb\r\n");
    b.reload("c\n");
    assert!(!b.is_dirty());
}

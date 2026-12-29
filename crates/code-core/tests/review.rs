//! Random use, checked against undo and redo, and inputs that once went wrong.
use quarter_code::*;

struct Rng(u64);
impl Rng {
    fn n(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n.max(1)
    }
    fn pick<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.n(all.len())]
    }
}

const BITS: &[&str] = &[
    "a", "word", " ", "    ", "\t", "\n", "\n\n", "(", ")", "{", "}", "\"", "'", "é", "e\u{301}", "👩‍👩‍👧", "日本", "//", "/*", "*/", "x = 1;", ":",
    "#", "\u{feff}", "\r\n", "🇨🇦",
];

fn doc(r: &mut Rng, n: usize) -> String {
    (0..r.n(n)).map(|_| r.pick(BITS)).collect()
}

fn some_pos(r: &mut Rng, b: &Buffer) -> Pos {
    Pos::new(r.n(b.line_count() + 1), r.n(12))
}

fn check(b: &Buffer, what: &str) {
    let text = b.text_lf();
    let lines: Vec<&str> = text.split('\n').collect();
    assert_eq!(b.line_count(), lines.len(), "{what}");
    let mut last: Option<Pos> = None;
    for s in b.selections() {
        for p in [s.anchor, s.head] {
            assert!(p.line < lines.len() && lines[p.line].is_char_boundary(p.col), "{what}: {p:?} in {text:?}");
        }
        assert!(last.is_none_or(|l| l < s.start()), "{what}: {:?}", b.selections());
        last = Some(s.end());
    }
    let disk = b.text();
    let disk = disk.strip_prefix('\u{feff}').filter(|_| b.has_bom()).unwrap_or(&disk);
    if b.is_crlf() {
        assert_eq!(disk, text.replace('\n', "\r\n"), "{what}");
    } else {
        assert_eq!(disk, text, "{what}");
    }
}

#[test]
fn random_use_undoes_and_redoes_exactly() {
    for seed in 1..4000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let start = doc(&mut r, 40);
        let mut b = Buffer::new(&start);
        if r.n(2) == 0 {
            b.set_language(Language::ALL[r.n(24)]);
        }
        let first = b.text_lf();
        let mut log = vec![format!("{first:?}")];
        let mut seen = vec![first.clone()];
        for _ in 0..r.n(30) {
            let op = r.n(34);
            let before = b.text_lf();
            let sel = b.selections().to_vec();
            let typed = r.pick(BITS).to_string();
            match op {
                0..=4 => b.insert(&typed),
                5 => b.newline(),
                6 | 7 => b.backspace(),
                8 => b.delete(),
                9 => b.delete_word_left(),
                10 => b.delete_word_right(),
                11 => b.delete_to_line_end(),
                12 => b.indent(),
                13 => b.outdent(),
                14 => b.toggle_comment(&Language::ALL[r.n(24)].comment_style()),
                15 => b.move_lines(r.n(2) == 0),
                16 => b.duplicate_lines(),
                17 => b.delete_lines(),
                18 => {
                    b.cut();
                }
                19 => {
                    let t = b.copy();
                    let p = some_pos(&mut r, &b);
                    b.set_cursor(p);
                    b.paste(&t);
                }
                20 => b.paste(&doc(&mut r, 6)),
                21 => {
                    let (p, q) = (some_pos(&mut r, &b), some_pos(&mut r, &b));
                    b.replace(p..q, &typed);
                }
                22 => b.trim_trailing_space(),
                23 => b.ensure_final_newline(),
                24..=27 => {
                    let (p, q) = (some_pos(&mut r, &b), some_pos(&mut r, &b));
                    b.add_selection(Selection::new(p, if r.n(2) == 0 { p } else { q }));
                }
                28 => b.add_next_occurrence(),
                29 | 30 => {
                    let m = [Motion::Left, Motion::Right, Motion::Up, Motion::Down, Motion::WordLeft, Motion::WordRight, Motion::LineStart, Motion::LineEnd];
                    b.move_cursors(m[r.n(8)], r.n(2) == 0);
                }
                31 => {
                    b.undo();
                }
                32 => {
                    b.redo();
                }
                _ => {
                    b.replace_all(&FindQuery::new(typed.clone()), "zz").unwrap();
                }
            }
            log.push(format!("{op} {typed:?} sel {sel:?} -> {:?} {:?}", b.text_lf(), b.selections()));
            let what = format!("seed {seed}\n{}", log.join("\n"));
            check(&b, &what);
            if (12..=13).contains(&op) || op == 15 || op == 16 {
                let strip = |s: &str| {
                    let mut c: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
                    c.sort();
                    c
                };
                let (x, y) = (strip(&before), strip(&b.text_lf()));
                assert!(if op == 16 { y.len() >= x.len() } else { x == y }, "lost text, {what}");
            }
            seen.push(b.text_lf());
        }
        let what = format!("seed {seed}\n{}", log.join("\n"));
        while b.undo() {
            check(&b, &what);
            assert!(seen.contains(&b.text_lf()), "undo made a new text: {:?}\n{what}", b.text_lf());
        }
        assert_eq!(b.text_lf(), first, "{what}");
        assert!(!b.is_dirty());
        let mut n = 0;
        while b.redo() {
            check(&b, &what);
            n += 1;
        }
        let end = b.text_lf();
        for _ in 0..n {
            assert!(b.undo());
        }
        assert_eq!(b.text_lf(), first, "{what}");
        for _ in 0..n {
            assert!(b.redo());
        }
        assert_eq!(b.text_lf(), end, "{what}");
    }
}

#[test]
fn word_steps_always_move() {
    for text in ["cafe\u{301}", "cafe\u{301} x", "x cafe\u{301}", "नमस्ते दुनिया", "क्", "👍🏽👩‍👩‍👧 a", "a\u{200d}b", "ไทยที่", "\u{301}a"] {
        let mut b = Buffer::new(text);
        b.move_cursors(Motion::FileEnd, false);
        for _ in 0..40 {
            let at = b.newest().head;
            b.move_cursors(Motion::WordLeft, false);
            assert!(b.newest().head < at || at == Pos::default(), "left stuck at {at:?} in {text:?}");
        }
        for _ in 0..40 {
            let at = b.newest().head;
            b.move_cursors(Motion::WordRight, false);
            assert!(b.newest().head > at || at == b.end_pos(), "right stuck at {at:?} in {text:?}");
        }
        assert_eq!(b.newest().head, b.end_pos());
    }
    let mut b = Buffer::new("le cafe\u{301}");
    b.move_cursors(Motion::FileEnd, false);
    b.delete_word_left();
    assert_eq!(b.text(), "le ");
    let mut b = Buffer::new("le cafe\u{301} x");
    b.select_word_at(Pos::new(0, 4));
    assert_eq!(b.text_in(b.newest().range()), "cafe\u{301}");
}

#[test]
fn regex_replacements_keep_text_around_a_group() {
    let q = |t: &str| FindQuery { text: t.into(), regex: true, case_sensitive: true, ..Default::default() };
    for (text, find, with, want) in [
        ("size=3", r"(\w+)=", "$1_old=", "size_old=3"),
        ("size=3", r"(\w+)=", "$1px=", "sizepx=3"),
        ("a b", r"(\w) (\w)", "$2$1", "ba"),
        ("cost", "cost", "cost$price", "cost$price"),
        ("cost", "cost", "$5", "$5"),
        ("ab", "(?<first>a)b", "${first}c", "ac"),
        ("ab", "(?<first>a)b", "$first c $firstc", "a c $firstc"),
        ("ab", "ab", "$$x", "$x"),
        ("ab", "ab", "$0$0", "abab"),
        ("ab", "(a)b", "$10", "a0"),
    ] {
        let mut b = Buffer::new(text);
        b.replace_all(&q(find), with).unwrap();
        assert_eq!(b.text(), want, "{find} -> {with}");
    }
}

#[test]
fn colours_after_edits_equal_colours_from_fresh() {
    let samples: &[(Language, &str)] = &[
        (Language::Rust, "fn main() {\n    let s = \"é日\"; // c\n    if a < b { f::<u8>(1) }\n}\n"),
        (Language::Python, "def f(a):\n    '''doc'''\n    return f\"{a}\"\n\nclass A:\n    pass\n"),
        (Language::C, "#define M(x) (x + 1)\nint main(void) {\n  return M(2); /* é */\n}\n"),
        (Language::Markdown, "# Hi *there*\n\n```rust\nfn a() {}\n```\n\n> quote `code`\n> more\n"),
        (Language::Html, "<html><script>let a = `x${1}`;</script>\n<style>a { color: red }</style></html>\n"),
        (Language::JavaScript, "const a = <b>hi</b>;\nfunction f() { return /x/g }\n"),
        (Language::Makefile, "all: a.o\n\tcc -o $@ $^\n\nA := 1\n"),
        (Language::Yaml, "a: 1\nb:\n  - x\n  - |\n    text\n"),
        (Language::Spice, "title\nR1 a b 1k\n+ tc=1\n.control\nrun\n.endc\n"),
        (Language::Assembly, "main:\n  mov eax, 1 /* a\n b */\n  ret\n"),
        (Language::Bash, "a() {\n  cat <<E\nhi $x\nE\n}\n"),
        (Language::Toml, "[a]\nb = \"c\" # d\n"),
    ];
    let mut wrong = Vec::new();
    for (lang, sample) in samples {
        for seed in 1..60u64 {
            let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let mut text = sample.to_string();
            let mut h = Highlighter::new(*lang);
            h.update(&text);
            for _ in 0..6 {
                let mut a = r.n(text.len() + 1);
                let mut b = (a + r.n(8)).min(text.len());
                while !text.is_char_boundary(a) { a -= 1 }
                while !text.is_char_boundary(b) { b += 1 }
                let old = text.clone();
                text.replace_range(a..b, r.pick(BITS));
                let got = h.highlight(&text);
                let fresh = Highlighter::new(*lang).highlight(&text);
                for (n, (line, spans)) in text.split('\n').zip(&got).enumerate() {
                    let mut at = 0;
                    for s in spans {
                        assert!(s.range.start >= at && s.range.end <= line.len() && s.range.start < s.range.end);
                        assert!(line.is_char_boundary(s.range.start) && line.is_char_boundary(s.range.end), "{lang:?} {n} {text:?}");
                        at = s.range.end;
                    }
                }
                let _ = h.symbols(&text);
                if got != fresh {
                    wrong.push(format!("{lang:?} {old:?} -> {text:?}"));
                    break;
                }
            }
        }
    }
    for w in wrong.iter().take(12) { println!("{w}"); }
    println!("{} differ", wrong.len());
    assert!(wrong.is_empty());
}

#[test]
fn big_file_stays_quick() {
    let text = "    let value = compute(a, b); // 日本 comment\r\n".repeat(400_000);
    let t = std::time::Instant::now();
    let mut b = Buffer::new(&text);
    println!("open {:?}", t.elapsed());
    let t = std::time::Instant::now();
    for i in 0..1000 { b.add_cursor(Pos::new(i * 300, 4)); }
    println!("1000 cursors {:?}", t.elapsed());
    let t = std::time::Instant::now();
    for c in "let (x) = \"y\";".chars() { b.insert(&c.to_string()); }
    println!("type {:?}", t.elapsed());
    let t = std::time::Instant::now();
    while b.undo() {}
    println!("undo {:?}", t.elapsed());
    assert_eq!(b.text(), text);
    let one = format!("[{}]", "\"ab\",".repeat(2_000_000));
    let mut b = Buffer::new(&one);
    let t = std::time::Instant::now();
    b.set_cursor(Pos::new(0, 5_000_000));
    for _ in 0..20 { b.insert("a"); b.move_cursors(Motion::WordRight, false); b.move_cursors(Motion::WordLeft, false); }
    println!("one line of 10 MB, 20 keys {:?}", t.elapsed());
    let t = std::time::Instant::now();
    b.move_cursors(Motion::Down, false); b.move_cursors(Motion::Up, false); b.indent();
    println!("one line, up/down/tab {:?}", t.elapsed());
}

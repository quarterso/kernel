//! Text search and replacement on real files.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use quarter_search::*;
use tempfile::TempDir;

fn folder(files: &[(&str, &[u8])]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let full = dir.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }
    dir
}

fn plain(text: &str) -> TextQuery {
    TextQuery { text: text.into(), ..TextQuery::default() }
}
fn regex(text: &str) -> TextQuery {
    TextQuery { regex: true, ..plain(text) }
}

fn run(dir: &Path, query: &TextQuery) -> (Vec<TextHit>, SearchSummary) {
    let mut hits = Vec::new();
    let summary = search_text(dir, query, &AtomicBool::new(false), |h| hits.push(h)).unwrap();
    assert_eq!(hits.len(), summary.hits);
    (hits, summary)
}

/// Short form: path, line, column, and the matched texts.
fn short(hits: &[TextHit]) -> Vec<(String, u64, usize, Vec<&str>)> {
    hits.iter()
        .map(|h| (h.path.clone(), h.line, h.col, h.ranges.iter().map(|r| &h.line_text[r.clone()]).collect()))
        .collect()
}

#[test]
fn plain_text() {
    let dir = folder(&[
        ("b.txt", b"one\ntwo Two\r\nthree a.b\n"),
        ("a/x.txt", "größe two\naxb".as_bytes()),
        ("no.txt", b""),
    ]);
    let (hits, summary) = run(dir.path(), &plain("two"));
    assert_eq!(short(&hits), [("a/x.txt".into(), 1, 7, vec!["two"]), ("b.txt".into(), 2, 1, vec!["two", "Two"])]);
    assert_eq!(hits[1].line_text, "two Two", "without the Windows line end");
    let expected = SearchSummary { files_searched: 3, files_with_hits: 2, hits: 2, ..SearchSummary::default() };
    assert_eq!(summary, expected);

    let exact = TextQuery { case_sensitive: true, ..plain("Two") };
    assert_eq!(short(&run(dir.path(), &exact).0), [("b.txt".into(), 2, 5, vec!["Two"])]);
    // A dot is a dot.
    assert_eq!(short(&run(dir.path(), &plain("a.b")).0), [("b.txt".into(), 3, 7, vec!["a.b"])]);
    assert_eq!(run(dir.path(), &plain("GRÖSSE")).0, []);
    assert_eq!(run(dir.path(), &plain("GRÖß")).0.len(), 1);
    assert_eq!(run(dir.path(), &plain("")), (vec![], SearchSummary::default()));
}

#[test]
fn words_and_patterns() {
    let dir = folder(&[("a", b"int print\nprint int;\r\nx = -1\n\nend")]);
    let word = TextQuery { whole_word: true, ..plain("int") };
    assert_eq!(short(&run(dir.path(), &word).0), [("a".into(), 1, 1, vec!["int"]), ("a".into(), 2, 7, vec!["int"])]);
    assert_eq!(short(&run(dir.path(), &regex(r"^\w+ int;$")).0), [("a".into(), 2, 1, vec!["print int;"])]);
    assert_eq!(short(&run(dir.path(), &regex(r"[a-z]+(nt|nd)\b")).0).len(), 3);
    // Matches of nothing: an empty line is worth showing, the gaps between letters are not.
    assert_eq!(short(&run(dir.path(), &regex("^$")).0), [("a".into(), 4, 1, vec![""])]);
    assert_eq!(short(&run(dir.path(), &regex("1*")).0)[2], ("a".into(), 3, 1, vec!["1"]));
}

#[test]
fn which_files() {
    let dir = folder(&[
        (".gitignore", b"out/\n"), ("out/a.rs", b"hit"), ("src/a.rs", b"hit"), ("src/b.toml", b"hit"), ("src/deep/c.rs", b"hit"),
        (".hidden/d.rs", b"hit"), (".git/e.rs", b"hit"), ("f.md", b"hit"),
    ]);
    let paths = |include: &[&str], exclude: &[&str]| -> Vec<String> {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        let query = TextQuery { include: list(include), exclude: list(exclude), ..plain("hit") };
        run(dir.path(), &query).0.into_iter().map(|h| h.path).collect()
    };
    assert_eq!(paths(&[], &[]), [".hidden/d.rs", "f.md", "src/a.rs", "src/b.toml", "src/deep/c.rs"]);
    assert_eq!(paths(&["*.rs"], &[]), [".hidden/d.rs", "src/a.rs", "src/deep/c.rs"]);
    assert_eq!(paths(&["src"], &["deep/"]), ["src/a.rs", "src/b.toml"]);
    assert_eq!(paths(&["./src/**/*.rs"], &[]), ["src/a.rs", "src/deep/c.rs"]);
    assert_eq!(paths(&["*.{md,toml}"], &[]), ["f.md", "src/b.toml"]);
    assert_eq!(paths(&["*.rs", "!c.rs"], &["/.hidden"]), ["src/a.rs"]);
    assert_eq!(paths(&["out"], &[]), [""; 0]);
}

#[test]
fn files_that_are_not_text() {
    // The first zero byte is far past the part that is read first.
    let late = [&b"hit\n"[..], &b"none\n".repeat(50_000), b"\0"].concat();
    let dir = folder(&[
        ("early.bin", b"hit\0"),
        ("late.bin", &late),
        ("latin1.txt", b"caf\xe9 hit \xff\n"),
        // "hit" in UTF-16 with its mark, as Windows Notepad writes it.
        ("wide.txt", b"\xff\xfeh\0i\0t\0\n\0"),
        ("mark.txt", b"\xef\xbb\xbfhit"),
    ]);
    let (hits, summary) = run(dir.path(), &regex("^?hit"));
    assert_eq!(
        short(&hits),
        [("latin1.txt".into(), 1, 6, vec!["hit"]), ("mark.txt".into(), 1, 1, vec!["hit"]), ("wide.txt".into(), 1, 1, vec!["hit"])]
    );
    assert_eq!(hits[0].line_text, "caf\u{fffd} hit \u{fffd}");
    assert_eq!((summary.files_searched, summary.binary_files), (5, 2));
}

#[test]
fn long_lines_are_cut_around_the_match() {
    let line = format!("{}NEEDLE{}NEEDLE", "é".repeat(5000), "b".repeat(1_000_000));
    let dir = folder(&[("min.js", line.as_bytes()), ("start.js", format!("NEEDLE{}", "x".repeat(999)).as_bytes())]);
    let (hits, _) = run(dir.path(), &plain("needle"));
    assert_eq!(short(&hits), [("min.js".into(), 1, 5001, vec!["NEEDLE"]), ("start.js".into(), 1, 1, vec!["NEEDLE"])]);
    assert_eq!(hits[0].line_text, format!("{}NEEDLE{}", "é".repeat(40), "b".repeat(314)));
    assert_eq!((hits[0].cut_before, hits[0].cut_after), (true, true));
    assert_eq!((hits[1].cut_before, hits[1].cut_after, hits[1].line_text.len()), (false, true, 400));
    // A match longer than the view is cut as well.
    let (hits, _) = run(dir.path(), &regex("b+"));
    assert_eq!((hits[0].ranges.len(), hits[0].ranges[0].clone()), (1, 80..400));
}

#[test]
fn the_limit() {
    let dir = folder(&[("a", b"x\nx\nx\n"), ("b", b"x\nx\n")]);
    let limited = |limit| {
        let (hits, summary) = run(dir.path(), &TextQuery { limit, ..plain("x") });
        (hits.len(), hits.last().map(|h| (h.path.clone(), h.line)), summary.limit_reached)
    };
    assert_eq!(limited(2), (2, Some(("a".into(), 2)), true));
    assert_eq!(limited(3), (3, Some(("a".into(), 3)), true));
    assert_eq!(limited(4), (4, Some(("b".into(), 1)), true));
    assert_eq!(limited(5), (5, Some(("b".into(), 2)), false));
    assert_eq!(limited(0), (0, None, true));
}

/// More files than one batch: the order and the counts must not depend on the threads.
#[test]
fn many_files_in_order() {
    let names: Vec<String> = (0..1000).map(|n| format!("d{}/{n:04}", n % 7)).collect();
    let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"a\nhit\n"[..])).collect();
    let dir = folder(&files);
    let (hits, summary) = run(dir.path(), &plain("hit"));
    assert_eq!((summary.files_searched, hits.len()), (1000, 1000));
    assert!(hits.is_sorted_by(|a, b| a.path < b.path));
}

#[test]
fn cancelling() {
    let dir = folder(&[("a", b"x\n"), ("b", b"x\n")]);
    let cancel = AtomicBool::new(true);
    let summary = search_text(dir.path(), &plain("x"), &cancel, |_| panic!("no hit after a cancel")).unwrap();
    assert!(summary.cancelled);

    // In the middle: the hits of the files already read may still come, and no new ones are read.
    let files: Vec<(String, Vec<u8>)> = (0..600).map(|n| (format!("{n:04}"), b"x\n".to_vec())).collect();
    let files: Vec<(&str, &[u8])> = files.iter().map(|(n, t)| (n.as_str(), t.as_slice())).collect();
    let dir = folder(&files);
    let (cancel, mut seen) = (AtomicBool::new(false), 0);
    let summary = search_text(dir.path(), &plain("x"), &cancel, |_| {
        seen += 1;
        cancel.store(true, Ordering::Relaxed);
    });
    let summary = summary.unwrap();
    assert!(summary.cancelled);
    assert!((1..600).contains(&seen), "{seen}");
}

#[test]
fn mistakes_in_the_query() {
    let dir = folder(&[("a", b"x")]);
    let fail = |q: &TextQuery| search_text(dir.path(), q, &AtomicBool::new(false), |_| {}).unwrap_err();
    assert!(fail(&regex("(a")).starts_with("cannot use this pattern: "), "{}", fail(&regex("(a")));
    assert!(fail(&regex(r"a\nb")).starts_with("cannot use this pattern: "));
    assert!(fail(&plain("a\nb")).contains("more than one line"));
    let glob = TextQuery { include: vec!["[z-a]".into()], ..plain("x") };
    assert!(fail(&glob).starts_with("cannot read the pattern \"[z-a]\""));
    let gone = search_text("/no/such", &plain("x"), &AtomicBool::new(false), |_| {});
    assert_eq!(gone.unwrap_err(), "the folder /no/such does not exist");
}

#[test]
fn a_replacement_writes_nothing() {
    let files: [(&str, &[u8]); 5] = [
        ("a.py", "x = größe\r\nfoo(1, 2); foo(3, 4)\r\n".as_bytes()),
        ("b.py", b"\xef\xbb\xbffoo(5, 6)"),
        ("bin", b"foo(5, 6)\0"),
        ("latin1", b"\xe9 foo(5, 6)"),
        ("wide", b"\xff\xfeh\0i\0"),
    ];
    let dir = folder(&files);
    let query = regex(r"foo\((\d), (?P<b>\d)\)");
    let found = replacements(dir.path(), &query, "bar($b, $1, $$)", &AtomicBool::new(false)).unwrap();
    let edit = |range, line, old: &str, new: &str| Edit { range, line, old: old.into(), new: new.into() };
    assert_eq!(
        found.files,
        [
            FileEdits {
                path: "a.py".into(),
                // The first line is 11 characters and 13 bytes, as ö and ß take two each.
                edits: vec![
                    edit(13..22, 2, "foo(1, 2)", "bar(2, 1, $)"),
                    edit(24..33, 2, "foo(3, 4)", "bar(4, 3, $)"),
                ],
            },
            FileEdits { path: "b.py".into(), edits: vec![edit(3..12, 1, "foo(5, 6)", "bar(6, 5, $)")] },
        ]
    );
    assert_eq!((found.summary.hits, found.summary.binary_files), (3, 1));
    assert_eq!(found.summary.problems, ["latin1: left alone: it is not valid UTF-8"]);
    for (path, text) in files {
        assert_eq!(fs::read(dir.path().join(path)).unwrap(), text, "{path}");
    }
    let before = std::str::from_utf8(files[0].1).unwrap();
    let after = apply_edits(before, &found.files[0].edits).unwrap();
    assert_eq!(after, "x = größe\r\nbar(2, 1, $); bar(4, 3, $)\r\n");
    let error = "line 2 is not what it was when the replacement was worked out";
    assert_eq!(apply_edits(&before.replace('3', "9"), &found.files[0].edits).unwrap_err(), error);
    assert_eq!(apply_edits("é", &[edit(1..2, 2, "", "")]).unwrap_err(), error);
    assert_eq!(apply_edits("", &[edit(1..1, 2, "", "")]).unwrap_err(), error);
}

#[test]
fn replacing_plain_text_and_words() {
    let dir = folder(&[("a", b"int print int\nint"), ("wide", b"\xff\xfei\0n\0t\0")]);
    let replace = |query: &TextQuery, with: &str| replacements(dir.path(), query, with, &AtomicBool::new(false)).unwrap();
    let word = TextQuery { whole_word: true, ..plain("int") };
    // Without `regex` a dollar sign is only a dollar sign.
    let found = replace(&word, "$1");
    let ranges: Vec<_> = found.files[0].edits.iter().map(|e| (e.range.clone(), e.new.as_str())).collect();
    assert_eq!(ranges, [(0..3, "$1"), (10..13, "$1"), (14..17, "$1")]);
    assert_eq!(found.summary.problems, ["wide: left alone: it is UTF-16, and only UTF-8 can be changed"]);

    let found = replace(&TextQuery { limit: 2, ..word }, "x");
    assert_eq!((found.summary.hits, found.summary.limit_reached), (2, true));

    // A match of nothing puts text in.
    let found = replace(&TextQuery { include: vec!["a".into()], ..regex("^") }, "> ");
    assert_eq!(apply_edits("int print int\nint", &found.files[0].edits).unwrap(), "> int print int\n> int");
    assert_eq!(replace(&plain(""), "x"), Replacements::default());
}

#[test]
fn a_replacement_keeps_the_text_around_a_group() {
    let dir = folder(&[("a.txt", b"size=3\n")]);
    for (find, with, want) in [
        (r"(\w+)=", "$1_old=", "size_old="),
        (r"(\w+)=", "${1}_old=", "size_old="),
        (r"(?<n>\w+)=", "${n}x=", "sizex="),
        (r"(\w+)=", "$10=", "size0="),
        ("size", "cost$price $5 $$ ${x} $", "cost$price $5 $ ${x} $"),
    ] {
        let found = replacements(dir.path(), &regex(find), with, &AtomicBool::new(false)).unwrap();
        assert_eq!(found.files[0].edits[0].new, want, "{find} -> {with}");
    }
}

/// Every repository of a folder, as Kernel searches them: hits tagged by their root, one limit for all, and a
/// folder named twice searched once.
#[test]
fn many_roots_are_searched_one_after_the_other() {
    let a = folder(&[("src/cost.ts", b"const cap = 5;\n"), ("README.md", b"cap\n")]);
    let b = folder(&[("lib/cap.ts", b"export const cap = 1;\n")]);
    let roots = vec![a.path().to_path_buf(), b.path().to_path_buf(), a.path().join("src/..")];
    let mut got = vec![];
    let s = search_many(&roots, &plain("cap"), &AtomicBool::new(false), |i, h| got.push((i, h.path, h.line))).unwrap();
    assert_eq!(got, [(0, "README.md".to_string(), 1), (0, "src/cost.ts".into(), 1), (1, "lib/cap.ts".into(), 1)]);
    assert_eq!((s.hits, s.files_with_hits, s.limit_reached), (3, 3, false));
    // Three names, two places: two folders were searched.
    assert_eq!(s.roots_searched, 2);
    assert_eq!(s.roots_words(), "of 2 repositories");

    // The limit holds for all roots together.
    let mut few = 0;
    let s = search_many(&roots, &TextQuery { limit: 2, ..plain("cap") }, &AtomicBool::new(false), |_, _| few += 1).unwrap();
    assert_eq!((few, s.hits, s.limit_reached), (2, 2, true));
    // The first folder used the whole limit, so the second was never looked into, and the page must not say it was.
    assert_eq!(s.roots_searched, 1);
    assert_eq!(s.roots_words(), "searched 1 of 2 repositories, limit reached");

    // A cancel during the first root stops before the second.
    let cancel = AtomicBool::new(false);
    let mut roots_seen = std::collections::BTreeSet::new();
    let s = search_many(&roots, &plain("cap"), &cancel, |i, _| {
        roots_seen.insert(i);
        cancel.store(true, Ordering::Relaxed);
    })
    .unwrap();
    assert!(s.cancelled);
    assert!(!roots_seen.contains(&1), "{roots_seen:?}");
}

/// "Of 20 repositories" was said whatever the search got to. A search that ran out of limit says how far it got, and a
/// folder named twice is one folder, not two.
#[test]
fn a_search_that_ran_out_of_limit_says_how_far_it_got() {
    let dirs: Vec<_> = (0..20).map(|_| folder(&[("a.ts", b"cap
")])).collect();
    let roots: Vec<PathBuf> = dirs.iter().map(|d| d.path().to_path_buf()).collect();
    let s = search_many(&roots, &TextQuery { limit: 3, ..plain("cap") }, &AtomicBool::new(false), |_, _| {}).unwrap();
    assert_eq!((s.hits, s.roots_searched, s.roots_total, s.limit_reached), (3, 3, 20, true));
    assert_eq!(s.roots_words(), "searched 3 of 20 repositories, limit reached");
    // All twenty, with room to spare.
    let s = search_many(&roots, &plain("cap"), &AtomicBool::new(false), |_, _| {}).unwrap();
    assert_eq!((s.roots_searched, s.roots_total), (20, 20));
    assert_eq!(s.roots_words(), "of 20 repositories");
    // Two folders, one of them named twice: all that there are were searched, and there are two.
    let twice = vec![roots[0].clone(), roots[1].clone(), roots[0].join(".")];
    let s = search_many(&twice, &plain("cap"), &AtomicBool::new(false), |_, _| {}).unwrap();
    assert_eq!((s.roots_searched, s.roots_total, s.roots_words().as_str()), (2, 2, "of 2 repositories"));
    // A cancel before the first folder says that it stopped.
    let s = search_many(&roots, &plain("cap"), &AtomicBool::new(true), |_, _| {}).unwrap();
    assert_eq!(s.roots_words(), "searched 0 of 20 repositories, stopped");
}

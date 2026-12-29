//! The lines of a diff, drawn the same way everywhere: in their language's colours, with the words that changed
//! marked inside a changed line.

use std::ops::Range;
use std::path::Path;

use gpui::{Div, SharedString, StyledText, TextRun, div, font, prelude::*, px};
use kernel::threads::Hunk;
use quarter_code::syntax::{Highlighter, Language, Span};
use quarter_kit::c;
use quarter_shell::theme::Theme;

use crate::editor::token_color;

pub enum DiffRow {
    Gap(String),
    Line(Line),
}

#[derive(Default)]
pub struct Line {
    pub op: char,
    pub old: Option<u64>,
    pub new: Option<u64>,
    pub text: String,
    /// Colours of its language.
    ink: Vec<Span>,
    /// The words that differ from the line it stands against.
    hot: Vec<Range<usize>>,
}

/// The width of a line number beside a diff.
pub const NUMBER: f32 = 40.;
pub const CODE: f32 = 19.;

impl DiffRow {
    pub fn line(op: char, old: Option<u64>, new: Option<u64>, text: &str) -> DiffRow {
        DiffRow::Line(Line { op, old, new, text: text.trim_end_matches(['\r', '\n']).replace('\t', "    "), ..Line::default() })
    }
}

/// The parts of an edit as rows, with the numbers its lines had then.
pub fn rows_of(hunks: &[Hunk]) -> Vec<DiffRow> {
    let mut rows = vec![];
    for (i, h) in hunks.iter().enumerate() {
        if i > 0 {
            rows.push(DiffRow::Gap(format!("Line {}", h.new_start)));
        }
        let (mut a, mut b) = (h.old_start as u64, h.new_start as u64);
        for (op, text) in &h.lines {
            let (old, new) = ((*op != '+').then_some(a), (*op != '-').then_some(b));
            a += u64::from(*op != '+');
            b += u64::from(*op != '-');
            rows.push(DiffRow::line(*op, old, new, text));
        }
    }
    rows
}

/// Adds the colours and finds the changed words. It takes a moment, so it is done away from the window's thread.
pub fn dress(rows: &mut [DiffRow], path: &Path) {
    let language = Language::detect(path, "");
    for part in rows.split_mut(|r| matches!(r, DiffRow::Gap(_))) {
        let mut lines: Vec<&mut Line> = part.iter_mut().filter_map(|r| if let DiffRow::Line(l) = r { Some(l) } else { None }).collect();
        // Each side is a text of its own: a removed line has the colours it had before.
        for skip in ['-', '+'] {
            let text: String = lines.iter().filter(|l| l.op != skip).map(|l| format!("{}\n", l.text)).collect();
            let mut spans = Highlighter::new(language).highlight(&text).into_iter();
            for l in lines.iter_mut().filter(|l| l.op != skip) {
                let s = spans.next().unwrap_or_default();
                if l.op != ' ' || l.ink.is_empty() {
                    l.ink = s;
                }
            }
        }
        let mut i = 0;
        while i < lines.len() {
            let gone = lines[i..].iter().take_while(|l| l.op == '-').count();
            let came = lines[i + gone..].iter().take_while(|l| l.op == '+').count();
            for k in 0..gone.min(came) {
                let (a, b) = words(&lines[i + k].text, &lines[i + gone + k].text);
                lines[i + k].hot = a;
                lines[i + gone + k].hot = b;
            }
            i += (gone + came).max(1);
        }
    }
}

/// What differs between two lines, by words. Nothing when little is the same: then the whole line is what changed.
fn words(a: &str, b: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    if a.len() + b.len() > 4000 {
        return (vec![], vec![]);
    }
    let cut = |s: &str| -> Vec<Range<usize>> {
        let kind = |ch: char| if ch.is_alphanumeric() || ch == '_' { 0 } else if ch.is_whitespace() { 1 } else { 2 };
        let mut out: Vec<Range<usize>> = vec![];
        let mut last = 3;
        for (i, ch) in s.char_indices() {
            let (k, end) = (kind(ch), i + ch.len_utf8());
            match out.last_mut() {
                Some(r) if k == last && k != 2 => r.end = end,
                _ => out.push(i..end),
            }
            last = k;
        }
        out
    };
    let (wa, wb) = (cut(a), cut(b));
    let (ta, tb): (Vec<&str>, Vec<&str>) = (wa.iter().map(|r| &a[r.clone()]).collect(), wb.iter().map(|r| &b[r.clone()]).collect());
    let (mut ra, mut rb, mut same) = (vec![], vec![], 0);
    let add = |to: &mut Vec<Range<usize>>, words: &[Range<usize>]| {
        let (Some(f), Some(l)) = (words.first(), words.last()) else { return };
        match to.last_mut() {
            Some(r) if r.end == f.start => r.end = l.end,
            _ => to.push(f.start..l.end),
        }
    };
    for op in similar::capture_diff_slices(similar::Algorithm::Myers, &ta, &tb) {
        if op.tag() == similar::DiffTag::Equal {
            same += ta[op.old_range()].iter().map(|w| w.trim().len()).sum::<usize>();
        } else {
            add(&mut ra, &wa[op.old_range()]);
            add(&mut rb, &wb[op.new_range()]);
        }
    }
    let most = a.trim().len().max(b.trim().len());
    if same * 5 < most * 2 { (vec![], vec![]) } else { (ra, rb) }
}

/// A piece of a line with its colours, for text that is cut at the panel's edge.
fn piece(t: &Theme, l: &Line, part: &Range<usize>) -> StyledText {
    let mut cuts: Vec<usize> = vec![part.start, part.end];
    let edges = l.ink.iter().map(|s| &s.range).chain(&l.hot).flat_map(|r| [r.start, r.end]);
    cuts.extend(edges.filter(|e| *e > part.start && *e < part.end && l.text.is_char_boundary(*e)));
    cuts.sort_unstable();
    cuts.dedup();
    let mark = match l.op {
        '+' => c(t.added_edge).opacity(0.26),
        _ => c(t.removed_edge).opacity(0.24),
    };
    let runs = cuts
        .windows(2)
        .map(|w| TextRun {
            len: w[1] - w[0],
            font: font(t.font_mono),
            color: l.ink.iter().find(|s| s.range.start <= w[0] && s.range.end >= w[1]).map_or(c(t.ink), |s| token_color(t, s.kind)),
            background_color: l.hot.iter().any(|r| r.start <= w[0] && r.end >= w[1]).then_some(mark),
            underline: None,
            strikethrough: None,
        })
        .collect();
    StyledText::new(SharedString::from(l.text[part.clone()].to_string())).with_runs(runs)
}

fn code(t: &Theme) -> Div {
    div().flex().min_w_full().h(px(CODE)).flex_none().items_center().font_family(t.font_mono).text_size(px(12.5)).whitespace_nowrap()
}

pub fn diff_row(t: &Theme, r: &DiffRow, part: &Range<usize>) -> Div {
    match r {
        DiffRow::Gap(g) => code(t).px_4().bg(c(t.surface_sunken)).text_color(c(t.ink_3)).text_size(px(11.5)).child(g.clone()),
        DiffRow::Line(l) => {
            let (bg, ink) = match l.op {
                '+' => (Some(t.added_bg), t.added_ink),
                '-' => (Some(t.removed_bg), t.removed_ink),
                _ => (None, t.ink_3),
            };
            // The rest of a wrapped line has no number of its own.
            let first = part.start == 0;
            let num = |n: &Option<u64>| div().flex_none().w(px(NUMBER)).pr_2().text_right().text_color(c(t.ink_3)).child(n.filter(|_| first).map(|n| n.to_string()).unwrap_or_default());
            code(t)
                .when_some(bg, |d, b| d.bg(c(b)))
                .child(num(&l.old))
                .child(num(&l.new))
                .child(div().flex_none().w(px(18.)).text_center().text_color(c(ink)).child(if first { l.op.to_string() } else { String::new() }))
                .child(div().child(piece(t, l, part)))
        }
    }
}

/// The same for a short list that is not scrolled by itself: the first rows, and how many are left out.
pub fn short(t: &Theme, rows: &[DiffRow], most: usize) -> Div {
    let left = rows.len().saturating_sub(most);
    div().flex().flex_col().overflow_hidden()
        .children(rows.iter().take(most).map(|r| {
            let part = if let DiffRow::Line(l) = r { 0..l.text.len() } else { 0..0 };
            diff_row(t, r, &part)
        }))
        .when(left > 0, |d| d.child(div().px_4().py_1().text_size(px(11.5)).text_color(c(t.ink_3)).child(format!("{left} more lines"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_words_that_changed_are_marked() {
        let (a, b) = ("    int n = 0;", "    int n = 10;");
        let (ra, rb) = words(a, b);
        assert_eq!((&a[ra[0].clone()], &b[rb[0].clone()], ra.len(), rb.len()), ("0", "10", 1, 1));
        // Two lines with little in common are not compared word by word.
        assert_eq!(words("return last;", "for (int i = 0; i < count; i++) {"), (vec![], vec![]));
        assert_eq!(words("é = 1", "é = 2").1, [5..6]);
    }

    #[test]
    fn rows_keep_their_numbers_colours_and_pairs() {
        let h = Hunk { old_start: 4, new_start: 4, lines: vec![(' ', "int a;".into()), ('-', "\tint b = 1;".into()), ('+', "\tint b = 2;".into()), ('+', "int c;".into())] };
        let mut rows = rows_of(&[h]);
        dress(&mut rows, Path::new("a.c"));
        let l: Vec<&Line> = rows.iter().filter_map(|r| if let DiffRow::Line(l) = r { Some(l) } else { None }).collect();
        assert_eq!(l.iter().map(|l| (l.old, l.new)).collect::<Vec<_>>(), [(Some(4), Some(4)), (Some(5), None), (None, Some(5)), (None, Some(6))]);
        assert!(l.iter().all(|l| !l.ink.is_empty()));
        assert_eq!((&l[1].text[l[1].hot[0].clone()], &l[2].text[l[2].hot[0].clone()], l[3].hot.len()), ("1", "2", 0));
    }

    /// What a person reads of a diff, line by line: the numbers, the mark, the text, and the words marked inside it.
    fn read(rows: &[DiffRow]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                DiffRow::Gap(g) => format!("-- {g}"),
                DiffRow::Line(l) => {
                    let n = |n: Option<u64>| n.map_or("-".to_string(), |n| n.to_string());
                    let marked: Vec<&str> = l.hot.iter().map(|h| &l.text[h.clone()]).collect();
                    format!("{} {} {} {}{}", n(l.old), n(l.new), l.op, l.text, if marked.is_empty() { String::new() } else { format!(" [{}]", marked.join("|")) })
                }
            })
            .collect()
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", "-c", "diff.noprefix=false", "-c", "color.ui=never"])
            .args(args)
            .current_dir(dir)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Row 106, from the file to the screen: a real `git diff` of a real change in a temporary repository, cut into files
    /// and rows the way the pull request page and the thread page cut them, with the numbers worked by hand.
    /// sum.c has 30 lines `int vN = N;`. Line 3 becomes `int v3 = 30;` and line 25 becomes `int v25 = 26;`. Git's three lines of
    /// context give two parts: -1,6 +1,6 (lines 1 to 6) and -22,7 +22,7 (lines 22 to 28), so a gap that says "Line 22".
    #[test]
    fn a_real_git_diff_is_read_with_its_numbers_marks_and_changed_words() {
        let d = std::env::temp_dir().join(format!("kernel-ui-diff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        git(&d, &["init", "-q"]);
        let text = |a: &str, b: &str| (1..=30).map(|i| if i == 3 { format!("{a}\n") } else if i == 25 { format!("{b}\n") } else { format!("int v{i} = {i};\n") }).collect::<String>();
        std::fs::write(d.join("sum.c"), text("int v3 = 3;", "int v25 = 25;")).unwrap();
        git(&d, &["add", "-A"]);
        git(&d, &["commit", "-q", "-m", "one"]);
        std::fs::write(d.join("sum.c"), text("int v3 = 30;", "int v25 = 26;")).unwrap();
        let files = kernel::hosting::pr_files(&git(&d, &["diff"]));
        assert_eq!(files.len(), 1);
        assert_eq!((files[0].path.as_str(), files[0].hunks.len()), ("sum.c", 2));
        let mut rows = rows_of(&files[0].hunks);
        dress(&mut rows, Path::new(&files[0].path));
        assert_eq!(
            read(&rows),
            [
                "1 1   int v1 = 1;",
                "2 2   int v2 = 2;",
                "3 - - int v3 = 3; [3]",
                "- 3 + int v3 = 30; [30]",
                "4 4   int v4 = 4;",
                "5 5   int v5 = 5;",
                "6 6   int v6 = 6;",
                "-- Line 22",
                "22 22   int v22 = 22;",
                "23 23   int v23 = 23;",
                "24 24   int v24 = 24;",
                "25 - - int v25 = 25; [25]",
                "- 25 + int v25 = 26; [26]",
                "26 26   int v26 = 26;",
                "27 27   int v27 = 27;",
                "28 28   int v28 = 28;",
            ]
        );
        // Every line has its colours, the context of the second part as well.
        assert!(rows.iter().all(|r| match r { DiffRow::Line(l) => !l.ink.is_empty(), DiffRow::Gap(_) => true }));
        // A file that is new, one that is deleted, and a rename with a change: the numbers start where Git says.
        std::fs::write(d.join("new.c"), "a\nb\n").unwrap();
        git(&d, &["add", "-A"]);
        git(&d, &["mv", "sum.c", "total.c"]);
        let files = kernel::hosting::pr_files(&git(&d, &["diff", "--cached", "-M"]));
        let n = files.iter().find(|f| f.path == "new.c").unwrap();
        assert_eq!(read(&rows_of(&n.hunks)), ["- 1 + a", "- 2 + b"]);
        let t = files.iter().find(|f| f.path == "total.c").unwrap();
        assert_eq!(t.was.as_deref(), Some("sum.c"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The same page when the diff is empty, has no lines, is cut, or has odd text: it shows what is there and never more.
    #[test]
    fn an_empty_cut_or_odd_diff_shows_only_what_it_holds() {
        assert!(kernel::hosting::pr_files("").is_empty());
        assert!(rows_of(&[]).is_empty());
        let bin = kernel::hosting::pr_files("diff --git a/x.png b/x.png\nindex 1..2 100644\nBinary files a/x.png and b/x.png differ\n");
        assert_eq!((bin.len(), bin[0].binary, rows_of(&bin[0].hunks).len()), (1, true, 0));
        // Cut in the middle of a part: the two lines that came are shown, with their numbers, and no third is made up.
        let cut = kernel::hosting::pr_files("diff --git a/a.c b/a.c\n--- a/a.c\n+++ b/a.c\n@@ -1,3 +1,3 @@\n int a;\n-int b;\n");
        assert_eq!(read(&rows_of(&cut[0].hunks)), ["1 1   int a;", "2 - - int b;"]);
        // A number at the limit, a line that lost its space, a line of no line break at the end, a tab and a carriage return.
        let odd = kernel::hosting::pr_files("diff --git a/a.c b/a.c\n--- a/a.c\n+++ b/a.c\n@@ -4294967295,3 +4294967295,3 @@\n x\n\n-\told\r\n+\tnew\r\n\\ No newline at end of file\n");
        let r = read(&rows_of(&odd[0].hunks));
        assert_eq!(r, ["4294967295 4294967295   x", "4294967296 4294967296   ", "4294967297 - -     old", "- 4294967297 +     new"]);
    }
}

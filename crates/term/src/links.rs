//! Finding what can be opened in a line of output: web addresses, and files with a line number.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// Only http, https, ftp, file and mailto. The text is what the program printed: treat it as
    /// untrusted and open it only on a click.
    Url(String),
    /// Not checked against the disk. A relative path is from the folder the program ran in.
    File { path: String, line: Option<u32>, col: Option<u32> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The columns of the row to underline.
    pub range: Range<usize>,
    pub target: LinkTarget,
}

static URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(?:(?:https?|ftp|file)://|mailto:)[^\s<>"'`{}|\\^\x00-\x1f\x7f]+"#).expect("a fixed pattern")
});

/// Python's traceback: File "a b.py", line 12
static PYTHON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"File "([^"]+)", line (\d+)"#).expect("a fixed pattern"));

/// A path, then :12, :12:4, (12) or (12,4). Programs that ask Windows for a real path print it as \\?\C:\a.c.
static PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?P<path>(?P<root>(?:\\\\\?\\)?[A-Za-z]:[\\/]|~[\\/]|\.{1,2}[\\/]|[\\/])?[\w.@+~$#%-]+(?:[\\/]+[\w.@+~$#%-]+)*)",
        r"(?::(?P<l1>\d+)(?::(?P<c1>\d+))?|\((?P<l2>\d+)(?:, ?(?P<c2>\d+))?\))?",
    ))
    .expect("a fixed pattern")
});

const NO_ENDING: [&str; 6] = ["Makefile", "makefile", "GNUmakefile", "Dockerfile", "Justfile", "justfile"];

pub(crate) fn is_safe_url(url: &str) -> bool {
    URL.find(url).is_some_and(|m| m.range() == (0..url.len()))
}

/// Links in one line of text, by byte, in order and never overlapping.
pub(crate) fn find(text: &str) -> Vec<(Range<usize>, LinkTarget)> {
    let mut found: Vec<(Range<usize>, LinkTarget)> = Vec::new();
    for hit in URL.find_iter(text) {
        let url = trim_url(hit.as_str());
        // Nothing after "http://" is no address.
        if !url.ends_with(['/', ':']) || url.matches('/').count() > 2 {
            found.push((hit.start()..hit.start() + url.len(), LinkTarget::Url(url.to_string())));
        }
    }
    let free = |found: &[(Range<usize>, LinkTarget)], r: &Range<usize>| {
        found.iter().all(|(f, _)| f.end <= r.start || r.end <= f.start)
    };
    for hit in PYTHON.captures_iter(text) {
        let (path, line) = (hit.get(1).expect("in the pattern"), hit.get(2).expect("in the pattern"));
        let range = path.start()..line.end();
        // Python prints names such as <stdin> for code that is in no file.
        if free(&found, &range) && !path.as_str().starts_with('<') {
            let target = LinkTarget::File { path: path.as_str().into(), line: line.as_str().parse().ok(), col: None };
            found.push((range, target));
        }
    }
    for hit in PATH.captures_iter(text) {
        let whole = hit.get(0).expect("the match itself");
        let number = |a: &str, b: &str| hit.name(a).or(hit.name(b)).and_then(|m| m.as_str().parse::<u32>().ok());
        let (line, col) = (number("l1", "l2"), number("c1", "c2"));
        let mut path = &hit["path"];
        let mut range = whole.range();
        if range.len() == path.len() {
            // The dot that ends a sentence is not part of the name.
            path = path.trim_end_matches('.');
            range.end = range.start + path.len();
        }
        // The middle of a longer word, such as the end of `a:b/c.d`, is not a path of its own.
        let before = text[..range.start].chars().next_back();
        let starts_clean = before.is_none_or(|c| !c.is_alphanumeric() && !matches!(c, ':' | '/' | '\\') || c == ':' && line.is_some());
        if starts_clean && looks_like_file(path, hit.name("root").is_some(), line.is_some()) && free(&found, &range) {
            found.push((range, LinkTarget::File { path: path.to_string(), line, col }));
        }
    }
    found.sort_by_key(|(range, _)| range.start);
    found
}

/// The file a printed path means, when it is a file inside the project and only then. The text is what a program
/// printed, so it is not trusted: a path that goes out of the project (`..`, an absolute path, a link that points out)
/// and a path that is no file give None.
pub fn inside(root: &std::path::Path, printed: &str) -> Option<std::path::PathBuf> {
    let root = std::fs::canonicalize(root).ok()?;
    // Windows takes a \\?\ path letter by letter, so one with a / in it would not be found.
    let printed = printed.strip_prefix(r"\\?\").filter(|p| cfg!(windows) && p.as_bytes().get(1) == Some(&b':')).unwrap_or(printed);
    let full = std::fs::canonicalize(root.join(printed)).ok()?;
    (full.starts_with(&root) && full.is_file()).then_some(full)
}

/// Words, versions and times look a lot like paths. A wrong link is worse than a missing one.
fn looks_like_file(path: &str, has_root: bool, has_line: bool) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let folders = path.contains(['/', '\\']);
    let ending = name.rsplit_once('.').map_or("", |(_, e)| e);
    let has_ending = (1..=10).contains(&ending.len())
        && ending.starts_with(|c: char| c.is_ascii_alphabetic())
        && ending.chars().all(|c| c.is_ascii_alphanumeric());
    if NO_ENDING.contains(&name) {
        return has_line || folders;
    }
    if has_line {
        // `example.com:443` is a machine, not a file.
        let host = !folders && matches!(ending, "com" | "org" | "net" | "io" | "dev" | "local");
        return has_ending && !host || folders && has_root;
    }
    folders && (has_ending || has_root && path.trim_start_matches(['.', '~', '/', '\\']).contains(['/', '\\']))
}

/// Addresses in a sentence carry its punctuation, and a closing bracket only counts with its opening one.
fn trim_url(mut url: &str) -> &str {
    loop {
        let Some(last) = url.chars().next_back() else { return url };
        let extra = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '*' => true,
            ')' => url.matches(')').count() > url.matches('(').count(),
            ']' => url.matches(']').count() > url.matches('[').count(),
            _ => false,
        };
        if !extra {
            return url;
        }
        url = &url[..url.len() - last.len_utf8()];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> (&str, LinkTarget) {
        let mut all = find(text);
        assert_eq!(all.len(), 1, "{text:?} gave {all:?}");
        let (range, target) = all.remove(0);
        (&text[range], target)
    }
    fn file(path: &str, line: Option<u32>, col: Option<u32>) -> LinkTarget {
        LinkTarget::File { path: path.into(), line, col }
    }
    fn url(u: &str) -> LinkTarget {
        LinkTarget::Url(u.into())
    }

    #[test]
    fn compilers_and_tools() {
        for (text, shown, target) in [
            ("  --> src/main.rs:12:4", "src/main.rs:12:4", file("src/main.rs", Some(12), Some(4))),
            ("main.c:7: error: expected ';'", "main.c:7", file("main.c", Some(7), None)),
            ("adder.v:3: syntax error", "adder.v:3", file("adder.v", Some(3), None)),
            ("app.ts(12,5): error TS2322", "app.ts(12,5)", file("app.ts", Some(12), Some(5))),
            (r"C:\work\a.cpp(40): warning C4100", r"C:\work\a.cpp(40)", file(r"C:\work\a.cpp", Some(40), None)),
            (r"at D:\x\y.rs:1:2", r"D:\x\y.rs:1:2", file(r"D:\x\y.rs", Some(1), Some(2))),
            ("Makefile:12: *** missing separator.", "Makefile:12", file("Makefile", Some(12), None)),
            ("/home/m/x.py:9", "/home/m/x.py:9", file("/home/m/x.py", Some(9), None)),
            ("see ./docs/notes.md.", "./docs/notes.md", file("./docs/notes.md", None, None)),
            ("(src/lib.rs)", "src/lib.rs", file("src/lib.rs", None, None)),
            ("src/größe.rs:3", "src/größe.rs:3", file("src/größe.rs", Some(3), None)),
            ("  File \"/a b/c.py\", line 31, in f", "/a b/c.py\", line 31", file("/a b/c.py", Some(31), None)),
            ("error:src/a.rs:5", "src/a.rs:5", file("src/a.rs", Some(5), None)),
        ] {
            assert_eq!(one(text), (shown, target), "{text}");
        }
    }

    #[test]
    fn addresses() {
        assert_eq!(one("Local: http://localhost:5173/"), ("http://localhost:5173/", url("http://localhost:5173/")));
        assert_eq!(one("(see https://a.b/c_(d).)").1, url("https://a.b/c_(d)"));
        assert_eq!(one("https://a.b/src/main.rs:12").1, url("https://a.b/src/main.rs:12"));
        assert_eq!(one("<https://a.b/?q=1&r=2#x>,").1, url("https://a.b/?q=1&r=2#x"));
    }

    #[test]
    fn ordinary_words_are_not_links() {
        for text in [
            "and/or", "12:30:45", "version 1.2.3", "v1.2:3", "example.com:443", "127.0.0.1:8080", "localhost:3000",
            "http://", "javascript:alert(1)", "ok.", "e.g. this", "50/50", "/help", "...", "a=b", "", "File \"<stdin>\", line 1",
        ] {
            assert_eq!(find(text), vec![], "{text}");
        }
    }

    #[test]
    fn a_line_number_too_large_is_left_out() {
        assert_eq!(one("a/b.c:99999999999").1, file("a/b.c", None, None));
    }

    #[test]
    fn two_on_a_line() {
        let all = find("a.rs:1 https://x.y/z b.rs:2");
        let targets: Vec<_> = all.into_iter().map(|(_, t)| t).collect();
        assert_eq!(targets, [file("a.rs", Some(1), None), url("https://x.y/z"), file("b.rs", Some(2), None)]);
    }

    #[test]
    fn only_known_schemes_are_safe() {
        assert!(is_safe_url("https://a.b"));
        assert!(!is_safe_url("javascript:alert(1)"));
        assert!(!is_safe_url("ms-msdt:/id https://a.b"));
    }

    // ---- a compile and a link of broken C, as the GNU tools print them ----------------------------------------------
    //
    // build-errors.txt is real output, made on the test computer on 21 December 2026 by tools/check/kernel-build-errors-gen.sh
    // from the planted files in apps/kernel/crash-sample/build-errors. The test computer had no arm-none-eabi-gcc that day, so
    // the compiler was the host's gcc 15.2.0 (Ubuntu) and GNU ld 2.4x: the same message format as the ARM compiler's, but
    // NOT arm-none-eabi-gcc output. The second program for the line numbers is the source: bad.c line 5 holds
    // undeclared_thing, bad.h line 3 holds the missing semicolon, bad.c line 4 holds the unused variable.

    const LOG: &str = include_str!("../../../apps/kernel/crash-sample/build-errors.txt");
    const JSON_LOG: &str = include_str!("../../../apps/kernel/crash-sample/build-errors-json.txt");

    fn sample_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/kernel/crash-sample/build-errors")
    }

    /// What can be opened in the log: the links whose file exists under the project, as (path, line, column).
    fn openable(log: &str, root: &std::path::Path) -> Vec<(String, Option<u32>, Option<u32>)> {
        log.lines()
            .flat_map(|l| find(l).into_iter().map(|(_, t)| t))
            .filter_map(|t| match t {
                LinkTarget::File { path, line, col } if inside(root, &path).is_some() => Some((path, line, col)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn every_diagnostic_of_a_real_gcc_log_opens_its_file_at_its_line() {
        let want = [("bad.c", 1, None), ("bad.h", 3, Some(46)), ("bad.c", 5, Some(10)), ("bad.c", 5, Some(10)), ("bad.c", 4, Some(7))];
        let want: Vec<_> = want.iter().map(|(p, l, c)| (p.to_string(), Some(*l), *c)).collect();
        assert_eq!(openable(LOG, &sample_dir()), want);
        // The marked "In function" lines and the object file name say no line, so they are no links.
        assert_eq!(find("bad.h: In function \u{2018}twice\u{2019}:"), vec![]);
        assert_eq!(find("link.o: in function `main':"), vec![]);
    }

    #[test]
    fn a_linker_line_with_the_place_of_the_call_opens_its_file() {
        // The real line has the whole path, because the compiler wrote it into the debug information.
        let real = LOG.lines().find(|l| l.contains("undefined reference")).unwrap();
        let (printed, rest) = real.split_once(":3:").unwrap();
        assert!(printed.ends_with("/build-errors/link.c"), "{real}");
        // On the machine that built it, the path is inside the project: here it is put where this checkout has the file.
        let here = std::fs::canonicalize(sample_dir()).unwrap();
        let moved = format!("{}/link.c:3:{rest}", here.display());
        let all = find(&moved);
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].1, file(&format!("{}/link.c", here.display()), Some(3), None));
        assert_eq!(inside(&here, &format!("{}/link.c", here.display())), Some(here.join("link.c")));
        // The same line as the printed one is a link too, but its file is not in this project, so nothing opens.
        if !std::path::Path::new(printed).exists() {
            assert_eq!(openable(real, &here), vec![]);
        }
        // Older linkers, and a build with -ffile-prefix-map, print it in the form of a relative path.
        // Made by hand in the form the linker prints it, not taken from a log.
        assert_eq!(openable("link.c:3: undefined reference to `missing_function'", &here), [("link.c".to_string(), Some(3), None)]);
        assert_eq!(openable("link.c:(.text+0x6): undefined reference to `missing_function'", &here), vec![]);
    }

    #[test]
    fn what_is_no_path_in_a_link_error_is_no_link() {
        for text in [
            "region `FLASH' overflowed by 748 bytes",
            "ld: region `FLASH' overflowed by 0x2ec bytes",
            "arm-none-eabi-ld: section `.text' will not fit in region `FLASH'",
            "collect2: error: ld returned 1 exit status",
            "gcc (Ubuntu 15.2.0-16ubuntu1) 15.2.0",
            "    3 | static inline int twice(int x) { return x * 2 }",
            "      |                                              ^~",
            "bad.c:5:10: note: each undeclared identifier is reported only once",
        ] {
            let all = find(text);
            assert!(all.iter().all(|(r, _)| text[r.clone()].starts_with("bad.c:5:10")), "{text} gave {all:?}");
        }
        // The program that prints a link error is a path: it is a link, to a file that is not in the project.
        assert!(openable(LOG, &sample_dir()).iter().all(|(p, ..)| p.starts_with("bad.")), "only the project's files open");
        // The same holds for a line of a map file: it is a link to a file only when the file is there.
        let map = ".text 0x0000000008000000 0x24 build/main.o";
        assert_eq!(find(map).len(), 1);
        assert_eq!(openable(map, &sample_dir()), vec![]);
    }

    #[test]
    fn windows_paths_of_a_cross_compiler_are_links() {
        // Made by hand in the form MinGW gcc and the Arm GNU toolchain for Windows print them, not taken from a log.
        for (text, want) in [
            ("C:/work/fw/src/bad.c:5:10: error: expected ';'", file("C:/work/fw/src/bad.c", Some(5), Some(10))),
            (r"C:\work\fw\src\bad.c:5:10: error: expected ';'", file(r"C:\work\fw\src\bad.c", Some(5), Some(10))),
            (r"In file included from C:\work\fw\main.c:2:", file(r"C:\work\fw\main.c", Some(2), None)),
        ] {
            assert_eq!(one(text).1, want, "{text}");
        }
    }

    #[test]
    fn the_json_form_of_the_diagnostics_is_not_linked() {
        // -fdiagnostics-format=json keeps the file and the line in two fields. Nothing in the real output is a file:line, so
        // nothing is linked. Said here so that it is a known gap and not a surprise.
        assert!(JSON_LOG.contains("\"file\": \"bad.h\""));
        assert_eq!(openable(JSON_LOG, &sample_dir()), vec![]);
    }

    #[test]
    fn a_printed_path_opens_only_inside_the_project() {
        let top = std::env::temp_dir().join(format!("term-inside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let root = top.join("proj");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.c"), "int a;\n").unwrap();
        std::fs::write(top.join("secret.c"), "int s;\n").unwrap();
        let canon = std::fs::canonicalize(&root).unwrap();
        assert_eq!(inside(&root, "src/a.c"), Some(canon.join("src/a.c")));
        assert_eq!(inside(&root, "./src/../src/a.c"), Some(canon.join("src/a.c")));
        // Out of the project: with .., by an absolute path, through a link, and a folder, and a file that is not there.
        assert_eq!(inside(&root, "../secret.c"), None);
        assert_eq!(inside(&root, top.join("secret.c").to_str().unwrap()), None);
        assert_eq!(inside(&root, "src"), None);
        assert_eq!(inside(&root, "src/none.c"), None);
        assert_eq!(inside(&root, "src/../../proj/../secret.c"), None);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(top.join("secret.c"), root.join("src/out.c")).unwrap();
            assert_eq!(inside(&root, "src/out.c"), None);
        }
        assert_eq!(inside(&top.join("no-such-project"), "src/a.c"), None);
        let _ = std::fs::remove_dir_all(&top);
    }

    #[test]
    fn a_line_too_large_for_a_number_is_no_link_for_a_bare_name() {
        // A line that does not fit is not made into a smaller one, and a bare name with no line is not taken for a file.
        assert_eq!(find("bad.c:4294967296:3: error: x"), vec![]);
        assert_eq!(one("src/bad.c:4294967296:3: error: x").1, file("src/bad.c", None, Some(3)));
        assert_eq!(one("bad.c:4294967295: error: x").1, file("bad.c", Some(u32::MAX), None));
    }
}

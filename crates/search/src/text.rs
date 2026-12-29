//! Finding text in the files of a project, and working out a replacement without writing it.

use std::fs::File;
use std::io::{self, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use grep_matcher::{Captures, LineTerminator, Matcher};
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::sinks::Bytes;
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkFinish, SinkMatch};

use crate::walk::{Patterns, walk};

/// A longer line is cut around its first match. Minified files have lines of a megabyte.
const MAX_LINE: usize = 400;
/// How much of a cut line comes before the match.
const BEFORE: usize = 80;
/// One line may take this much memory. A file with a longer one is reported, not searched.
const MAX_LINE_MEMORY: usize = 64 * 1024 * 1024;
/// A file larger than this is not something a person replaces text in.
const MAX_REPLACE_FILE: u64 = 64 * 1024 * 1024;
/// Files that are searched side by side before their hits are given out in order.
const BATCH: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextQuery {
    pub text: String,
    /// `text` is a regular expression, in the syntax of the Rust `regex` crate.
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    /// Patterns as in .gitignore, such as `*.rs` or `src/`. Empty means every file. They never
    /// bring back a file that git ignores.
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    /// The most hits to give. For `replacements` the most edits.
    pub limit: usize,
}

impl Default for TextQuery {
    fn default() -> TextQuery {
        TextQuery {
            text: String::new(),
            regex: false,
            case_sensitive: false,
            whole_word: false,
            include: vec![],
            exclude: vec![],
            limit: 10_000,
        }
    }
}

/// One line with at least one match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextHit {
    /// From the root, with forward slashes.
    pub path: String,
    /// From 1.
    pub line: u64,
    /// The first match in the whole line, in characters, from 1.
    pub col: usize,
    /// The line without its end, or the part of it around the first match.
    pub line_text: String,
    /// The matches in `line_text`, in bytes.
    pub ranges: Vec<Range<usize>>,
    /// The line goes on to the left or the right of `line_text`.
    pub cut_before: bool,
    pub cut_after: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchSummary {
    pub files_searched: usize,
    pub files_with_hits: usize,
    pub hits: usize,
    pub binary_files: usize,
    /// For a search of several folders: how many were searched, a folder named twice once. A folder after the
    /// one where the limit ran out, or the search was cancelled, is not counted.
    pub roots_searched: usize,
    /// For a search of several folders: how many there are, a folder named twice once.
    pub roots_total: usize,
    /// There may be more hits than were given.
    pub limit_reached: bool,
    pub cancelled: bool,
    /// Files and folders that could not be read, in words.
    pub problems: Vec<String>,
}

impl SearchSummary {
    /// What a search of several folders says about how many it searched: "of 20 repositories" when all, and when the
    /// limit ran out or it was cancelled, how many it got to. A folder named twice is one.
    pub fn roots_words(&self) -> String {
        if self.roots_searched >= self.roots_total {
            format!("of {} repositories", self.roots_total)
        } else {
            let why = if self.cancelled { "stopped" } else { "limit reached" };
            format!("searched {} of {} repositories, {why}", self.roots_searched, self.roots_total)
        }
    }
}

/// One piece of text to change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    /// In bytes of the file as it is on disk.
    pub range: Range<usize>,
    /// From 1.
    pub line: u64,
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdits {
    pub path: String,
    /// In order, never overlapping.
    pub edits: Vec<Edit>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Replacements {
    pub files: Vec<FileEdits>,
    /// `hits` counts edits here.
    pub summary: SearchSummary,
}

fn matcher(query: &TextQuery) -> Result<RegexMatcher, String> {
    if query.text.contains(['\n', '\r']) {
        return Err("the search text goes over more than one line, and the search looks at one line at a time".into());
    }
    RegexMatcherBuilder::new()
        .fixed_strings(!query.regex)
        .case_insensitive(!query.case_sensitive)
        .word(query.whole_word)
        // `^` and `$` are the ends of each line, not of the file.
        .multi_line(true)
        // `$` also matches before the line end of a Windows file.
        .crlf(true)
        .build(&query.text)
        .map_err(|e| format!("cannot use this pattern: {e}"))
}

fn searcher() -> Searcher {
    SearcherBuilder::new()
        .line_terminator(LineTerminator::crlf())
        .binary_detection(BinaryDetection::quit(0))
        .heap_limit(Some(MAX_LINE_MEMORY))
        .build()
}

/// What one file gave. `T` is a hit or an edit.
struct Found<T> {
    path: String,
    hits: Vec<T>,
    binary: bool,
    /// More hits than fit.
    full: bool,
    problem: Option<String>,
}

/// Runs `search` over the files on a few threads and gives the results out in the order of the
/// files, so that two searches give the same list.
fn over_files<T: Send>(
    root: &Path,
    query: &TextQuery,
    cancel: &AtomicBool,
    search: impl Fn(&Path, String) -> Found<T> + Sync,
    mut give: impl FnMut(String, Vec<T>),
) -> Result<SearchSummary, String> {
    if !root.is_dir() {
        return Err(format!("the folder {} does not exist", root.display()));
    }
    let mut summary = SearchSummary::default();
    let mut wrong = Vec::new();
    let include = Patterns::new(&query.include, &mut wrong);
    let exclude = Patterns::new(&query.exclude, &mut wrong);
    if !wrong.is_empty() {
        return Err(wrong.join("\n"));
    }
    let stopped = || cancel.load(Ordering::Relaxed);
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    walk(root, exclude, |_, _| true, &mut summary.problems, |path, entry| {
        if include.is_empty() || include.has(&path, false) {
            files.push((path, entry.into_path()));
        }
        !stopped()
    });
    files.sort_unstable();
    let workers = thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    for batch in files.chunks(BATCH) {
        let next = AtomicUsize::new(0);
        let work = || {
            let mut done = Vec::new();
            while let Some((path, full)) = batch.get(next.fetch_add(1, Ordering::Relaxed)).filter(|_| !stopped()) {
                done.push(search(full, path.clone()));
            }
            done
        };
        let mut found: Vec<Found<T>> = thread::scope(|s| {
            let others: Vec<_> = (1..workers.min(batch.len())).map(|_| s.spawn(work)).collect();
            let mut all = work();
            for other in others {
                match other.join() {
                    Ok(more) => all.extend(more),
                    // A bug, not a broken file. Hiding it would look like "no hits".
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            }
            all
        });
        if stopped() {
            break;
        }
        found.sort_by(|a, b| a.path.cmp(&b.path));
        for mut file in found {
            summary.files_searched += 1;
            summary.binary_files += usize::from(file.binary);
            summary.problems.extend(file.problem);
            let room = query.limit - summary.hits;
            summary.limit_reached |= file.full || file.hits.len() > room;
            file.hits.truncate(room);
            if !file.hits.is_empty() {
                summary.files_with_hits += 1;
                summary.hits += file.hits.len();
                give(file.path, file.hits);
            }
            if summary.limit_reached {
                return Ok(summary);
            }
        }
    }
    summary.cancelled = stopped();
    Ok(summary)
}

/// Looks through the files of a folder, the same files that `FileIndex` lists. Hits come in the
/// order of the paths and then of the lines. Nothing typed finds nothing.
pub fn search_text(
    root: impl AsRef<Path>,
    query: &TextQuery,
    cancel: &AtomicBool,
    mut on_hit: impl FnMut(TextHit),
) -> Result<SearchSummary, String> {
    if query.text.is_empty() {
        return Ok(SearchSummary::default());
    }
    let matcher = matcher(query)?;
    let search = |full: &Path, path: String| {
        let hits = Vec::new();
        let mut sink = Hits { matcher: &matcher, cancel, limit: query.limit, path: &path, hits, binary: false, full: false };
        let read = File::open(full)
            .and_then(|file| searcher().search_reader(&matcher, Cancellable { file, cancel }, &mut sink));
        let Hits { mut hits, binary, full, .. } = sink;
        // The start of a binary file may look like text. Its hits are noise.
        if binary {
            hits.clear();
        }
        let problem = read.err().filter(|_| !cancel.load(Ordering::Relaxed)).map(|e| format!("{path}: {e}"));
        Found { path, hits, binary, full: full && !binary, problem }
    };
    over_files(root.as_ref(), query, cancel, search, |_, hits| hits.into_iter().for_each(&mut on_hit))
}

/// The same search in several folders, one after the other, such as every repository of a folder. Each hit comes
/// with the index of its root in `roots`. A folder named twice, also by another path to the same place, is searched
/// once. The limit holds for all of them together, and a cancel stops before the next folder.
pub fn search_many(
    roots: &[PathBuf],
    query: &TextQuery,
    cancel: &AtomicBool,
    mut on_hit: impl FnMut(usize, TextHit),
) -> Result<SearchSummary, String> {
    let mut all = SearchSummary::default();
    let same = |root: &PathBuf| std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
    all.roots_total = roots.iter().map(same).collect::<std::collections::HashSet<_>>().len();
    let mut seen = std::collections::HashSet::new();
    for (i, root) in roots.iter().enumerate() {
        if !seen.insert(same(root)) {
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            all.cancelled = true;
            break;
        }
        let room = query.limit.saturating_sub(all.hits);
        if room == 0 {
            all.limit_reached = true;
            break;
        }
        let q = TextQuery { limit: room, ..query.clone() };
        let s = search_text(root, &q, cancel, |h| on_hit(i, h))?;
        all.roots_searched += 1;
        all.files_searched += s.files_searched;
        all.files_with_hits += s.files_with_hits;
        all.hits += s.hits;
        all.binary_files += s.binary_files;
        all.limit_reached |= s.limit_reached;
        all.cancelled |= s.cancelled;
        all.problems.extend(s.problems);
        if all.limit_reached || all.cancelled {
            break;
        }
    }
    Ok(all)
}

/// Lets a cancel get through in the middle of a very large file.
struct Cancellable<'a> {
    file: File,
    cancel: &'a AtomicBool,
}

impl Read for Cancellable<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("cancelled"));
        }
        self.file.read(buf)
    }
}

struct Hits<'a> {
    matcher: &'a RegexMatcher,
    cancel: &'a AtomicBool,
    limit: usize,
    path: &'a str,
    hits: Vec<TextHit>,
    binary: bool,
    full: bool,
}

impl Sink for Hits<'_> {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, found: &SinkMatch<'_>) -> io::Result<bool> {
        if self.hits.len() >= self.limit {
            self.full = true;
            return Ok(false);
        }
        self.hits.extend(hit(self.matcher, without_end(found.bytes()), self.path, found.line_number().unwrap_or(0)));
        Ok(!self.cancel.load(Ordering::Relaxed))
    }

    fn binary_data(&mut self, _: &Searcher, _: u64) -> io::Result<bool> {
        self.binary = true;
        Ok(false)
    }

    fn finish(&mut self, _: &Searcher, end: &SinkFinish) -> io::Result<()> {
        self.binary |= end.binary_byte_offset().is_some();
        Ok(())
    }
}

fn without_end(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

fn starts_char(byte: u8) -> bool {
    byte & 0xC0 != 0x80
}

/// The nearest place at or after `at` where a character begins.
fn char_edge(line: &[u8], at: usize) -> usize {
    (at..line.len()).find(|i| starts_char(line[*i])).unwrap_or(line.len())
}

fn hit(matcher: &RegexMatcher, line: &[u8], path: &str, number: u64) -> Option<TextHit> {
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut view = 0..line.len();
    // This matcher cannot fail.
    let _ = matcher.find_iter(line, |m| {
        if found.is_empty() && line.len() > MAX_LINE {
            let start = if m.start() > BEFORE { char_edge(line, m.start() - BEFORE) } else { 0 };
            view = start..char_edge(line, start + MAX_LINE);
        }
        if !found.is_empty() && m.start() >= view.end {
            return false;
        }
        found.push(m.start()..m.end().min(view.end));
        true
    });
    let first = found.first()?.start;
    // `x*` matches nothing between all letters. Show those only when there is nothing else.
    if found.iter().any(|r| !r.is_empty()) {
        found.retain(|r| !r.is_empty());
    } else {
        found.truncate(1);
    }
    // Broken UTF-8 becomes a longer replacement mark, so the places are counted in the new text.
    let mut text = String::new();
    let mut ranges = Vec::new();
    let mut done = view.start;
    for r in found {
        text.push_str(&String::from_utf8_lossy(&line[done..r.start]));
        let start = text.len();
        text.push_str(&String::from_utf8_lossy(&line[r.clone()]));
        ranges.push(start..text.len());
        done = r.end;
    }
    text.push_str(&String::from_utf8_lossy(&line[done..view.end]));
    Some(TextHit {
        path: path.to_string(),
        line: number,
        col: line[..first].iter().filter(|b| starts_char(**b)).count() + 1,
        line_text: text,
        ranges,
        cut_before: view.start > 0,
        cut_after: view.end < line.len(),
    })
}

/// The replacement with every group written as `${1}`. Without that, `$1_old` asks for a group named `1_old`, and a
/// group that does not exist takes its text away. Here the number ends where the digits end, and what names no group
/// stays as it was typed.
fn exact(with: &str, matcher: &RegexMatcher) -> String {
    let groups = matcher.capture_count();
    let mut out = String::new();
    let mut rest = with;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let named = rest[1..].strip_prefix('{').and_then(|r| r.split_once('}')).map(|(name, _)| name);
        let known = |name: &&str| name.parse::<usize>().is_ok_and(|n| n < groups) || matcher.capture_index(name).is_some();
        let digits = rest[1..].bytes().take_while(u8::is_ascii_digit).count();
        let word = &rest[1..];
        let word = &word[..word.find(|c: char| c != '_' && !c.is_alphanumeric()).unwrap_or(word.len())];
        let (len, text) = if rest.starts_with("$$") {
            (2, "$$".to_string())
        } else if let Some(name) = named.filter(known) {
            (name.len() + 3, format!("${{{name}}}"))
        } else if let Some(n) = (1..=digits.min(3)).rev().find(|&n| known(&&rest[1..=n])) {
            (n + 1, format!("${{{}}}", &rest[1..=n]))
        } else if known(&word) {
            (word.len() + 1, format!("${{{word}}}"))
        } else {
            (1, "$$".to_string())
        };
        out.push_str(&text);
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

/// Works out every change and writes nothing. With `regex` on, `$1` and `${name}` in `with` stand
/// for groups and `$$` for a dollar sign. A group that does not exist stays as typed. With it off, `with` is used as it is. `limit` counts edits.
/// Files that have the text but are very large or not UTF-8 are left alone and named in the problems.
pub fn replacements(
    root: impl AsRef<Path>,
    query: &TextQuery,
    with: &str,
    cancel: &AtomicBool,
) -> Result<Replacements, String> {
    let mut result = Replacements::default();
    if query.text.is_empty() {
        return Ok(result);
    }
    let matcher = matcher(query)?;
    let with = &if query.regex { exact(with, &matcher) } else { with.to_string() };
    let search = |full: &Path, path: String| {
        let mut found = Found { path, hits: vec![], binary: false, full: false, problem: None };
        match file_edits(full, &matcher, query, with) {
            Ok((edits, full)) => (found.hits, found.full) = (edits, full),
            Err(Skip::Binary) => found.binary = true,
            Err(Skip::Problem(e)) => found.problem = Some(format!("{}: {e}", found.path)),
        }
        found
    };
    let files = &mut result.files;
    result.summary = over_files(root.as_ref(), query, cancel, search, |path, edits| files.push(FileEdits { path, edits }))?;
    Ok(result)
}

enum Skip {
    Binary,
    Problem(String),
}

impl From<io::Error> for Skip {
    fn from(e: io::Error) -> Skip {
        Skip::Problem(e.to_string())
    }
}

fn file_edits(full: &Path, matcher: &RegexMatcher, query: &TextQuery, with: &str) -> Result<(Vec<Edit>, bool), Skip> {
    let mut file = File::open(full)?;
    let mut start = Vec::new();
    file.by_ref().take(2).read_to_end(&mut start)?;
    let utf16 = start == [0xFF, 0xFE] || start == [0xFE, 0xFF];
    if utf16 || file.metadata()?.len() > MAX_REPLACE_FILE {
        let why = if utf16 { "it is UTF-16, and only UTF-8 can be changed" } else { "it is too large" };
        return if has_match(full, matcher)? { Err(Skip::Problem(format!("left alone: {why}"))) } else { Ok((vec![], false)) };
    }
    let mut bytes = start;
    file.take(MAX_REPLACE_FILE).read_to_end(&mut bytes)?;
    if bytes.contains(&0) {
        return Err(Skip::Binary);
    }
    // The mark that some Windows programs put at the start is not part of the first line.
    let mark = if bytes.starts_with(b"\xEF\xBB\xBF") { 3 } else { 0 };
    let mut sink = Edits { matcher, query, with, base: mark, edits: vec![], full: false };
    let mut searcher = SearcherBuilder::new().line_terminator(LineTerminator::crlf()).bom_sniffing(false).build();
    searcher.search_slice(matcher, &bytes[mark..], &mut sink)?;
    if !sink.edits.is_empty() && std::str::from_utf8(&bytes).is_err() {
        return Err(Skip::Problem("left alone: it is not valid UTF-8".into()));
    }
    Ok((sink.edits, sink.full))
}

fn has_match(full: &Path, matcher: &RegexMatcher) -> io::Result<bool> {
    let mut found = false;
    let mut searcher = searcher();
    searcher.search_path(matcher, full, Bytes(|_, _| {
        found = true;
        Ok(false)
    }))?;
    Ok(found)
}

struct Edits<'a> {
    matcher: &'a RegexMatcher,
    query: &'a TextQuery,
    with: &'a str,
    base: usize,
    edits: Vec<Edit>,
    full: bool,
}

impl Sink for Edits<'_> {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, found: &SinkMatch<'_>) -> io::Result<bool> {
        let line = without_end(found.bytes());
        let at = self.base + found.absolute_byte_offset() as usize;
        let mut groups = self.matcher.new_captures()?;
        self.matcher.captures_iter(line, &mut groups, |groups| {
            if self.edits.len() >= self.query.limit {
                self.full = true;
                return false;
            }
            let Some(all) = groups.get(0) else { return true };
            let mut new = Vec::new();
            if self.query.regex {
                groups.interpolate(|name| self.matcher.capture_index(name), line, self.with.as_bytes(), &mut new);
            } else {
                new.extend_from_slice(self.with.as_bytes());
            }
            let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
            self.edits.push(Edit {
                range: at + all.start()..at + all.end(),
                line: found.line_number().unwrap_or(0),
                old: text(&line[all.start()..all.end()]),
                new: text(&new),
            });
            true
        })?;
        Ok(!self.full)
    }
}

/// The text of a file with the edits made. An error when the text is no longer what the edits were
/// worked out from: then nothing may be written.
pub fn apply_edits(text: &str, edits: &[Edit]) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for edit in edits {
        let fits = edit.range.start >= done && text.get(edit.range.clone()) == Some(edit.old.as_str());
        if !fits {
            return Err(format!("line {} is not what it was when the replacement was worked out", edit.line));
        }
        out.push_str(&text[done..edit.range.start]);
        out.push_str(&edit.new);
        done = edit.range.end;
    }
    out.push_str(&text[done..]);
    Ok(out)
}

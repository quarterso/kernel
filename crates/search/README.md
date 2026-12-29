# quarter-search

Finding things in a project folder: files by name, and text inside files. It also works out a
replacement across files without writing it. Walking, globs and matching come from the crates behind
ripgrep (`ignore`, `grep-searcher`, `grep-regex`; MIT or Unlicense).

```rust,no_run
use std::sync::atomic::AtomicBool;
use quarter_search::{FileIndex, TextQuery, apply_edits, replacements, search_text};

let mut index = FileIndex::scan("/home/me/project", &["node_modules/".into()]);
for hit in index.rank("main:12", 20) {
    println!("{} line {:?}, mark the bytes {:?}", hit.path, hit.line, hit.positions);
}
index.update("src/new.rs"); // after a file was made, renamed or removed

let query = TextQuery { text: "todo".into(), include: vec!["*.rs".into()], ..TextQuery::default() };
let cancel = AtomicBool::new(false); // set it from another thread to stop
let summary = search_text("/home/me/project", &query, &cancel, |hit| {
    println!("{}:{}:{}: {}", hit.path, hit.line, hit.col, hit.line_text);
})?;
println!("{} lines in {} files", summary.hits, summary.files_with_hits);

let query = TextQuery { text: r"foo\((\w+)\)".into(), regex: true, ..TextQuery::default() };
for file in replacements("/home/me/project", &query, "bar($1)", &cancel)?.files {
    println!("{}: {} changes", file.path, file.edits.len());
    // When the person agrees, make the new text and save it with your own code:
    // let new_text = apply_edits(&old_text, &file.edits)?;
}
# Ok::<(), String>(())
```

## What to know

- **Which files**: what git ignores is left out, also in a folder that is not a repository. Hidden
  files are kept and `.git` is not. Links are not followed. A .gitignore above the folder counts when
  the folder is in a repository, unless it would hide the folder itself.
- **Paths** are from the root and always have forward slashes.
- **Patterns** (`extra_excludes`, `include`, `exclude`) are written as in .gitignore: `*.rs`, `src/`,
  `/top.txt`, `*.{c,h}`, `!keep.rs`. An include never brings back an ignored file.
- **The cap**: the index stops at 200,000 files and `is_capped` says so. `problems` names what could
  not be read.
- **Ranking**: letters in order, gaps allowed. File names, word starts, runs and whole names count
  more. Words may come in any order. `main.rs:12:4` gives the line and column back.
- **Text search** looks at one line at a time and gives one hit per line. `ranges` are bytes in
  `line_text`. Lines over 400 bytes are cut around the first match. A file with a zero byte is
  binary and skipped. UTF-16 files with a byte order mark are read. Hits come in the order of the
  paths, so two searches give the same list. Call it on a background thread: it returns when it is done.
- **Replacing** gives edits in bytes of the file on disk and writes nothing. `apply_edits` refuses
  when the text has changed since.

## What it does not do yet

- A search or a replacement over more than one line.
- Text in editors that is not saved: it reads the disk.
- A change to a .gitignore needs a new scan; `update` covers the one path it is given.
- Replacing in files that are not UTF-8, or are over 64 MB. They are named in the problems.
- A single line over 64 MB is reported, not searched.
- A binary file where the first zero byte comes after the hit limit was reached counts as text.

## Tests

`cargo test -p quarter-search`. The ranking table is checked against trying every placement.
`cargo run --release -p quarter-search --example timing -- FOLDER QUERY` times it on a real folder.

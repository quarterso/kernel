//! The file list and its ranking, on real folders.

use std::fs;
use std::path::Path;

use quarter_search::{FileHit, FileIndex};
use tempfile::TempDir;

fn put(root: &Path, path: &str, text: impl AsRef<[u8]>) {
    let full = root.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, text).unwrap();
}

fn folder(files: &[&str]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    files.iter().for_each(|f| put(dir.path(), f, ""));
    dir
}

#[test]
fn what_is_listed() {
    let dir = folder(&[
        "src/main.rs", "src/gen/out.rs", "src/gen/keep.rs", "target/debug/app", ".env", ".github/ci.yml",
        ".git/config", "sub/.git", "sub/a.log", "b.log", "größe.txt", "notes/old/x.md",
    ]);
    put(dir.path(), ".gitignore", "target/\n*.log\n");
    put(dir.path(), "src/gen/.gitignore", "*\n!keep.rs\n");
    let index = FileIndex::scan(dir.path(), &["notes/old".into()]);
    assert_eq!(index.files(), [".env", ".github/ci.yml", ".gitignore", "größe.txt", "src/gen/keep.rs", "src/main.rs"]);
    assert!(!index.is_capped());
    assert_eq!(index.problems(), [""; 0]);
}

#[test]
fn the_cap_says_so() {
    let dir = folder(&["a/1", "a/2", "b", "c"]);
    let index = FileIndex::scan_up_to(dir.path(), &[], 3);
    assert_eq!((index.files().len(), index.is_capped()), (3, true));
    assert_eq!(index.files(), ["a/1", "a/2", "b"]);
    let index = FileIndex::scan_up_to(dir.path(), &[], 4);
    assert_eq!((index.files().len(), index.is_capped()), (4, false));
}

#[test]
fn mistakes_are_reported() {
    let index = FileIndex::scan("/no/such/folder", &[]);
    assert!(index.files().is_empty());
    assert_eq!(index.problems().len(), 1);
    assert!(index.problems()[0].contains("/no/such/folder"), "{:?}", index.problems());

    let dir = folder(&["a", "b"]);
    let index = FileIndex::scan(dir.path(), &["[z-a]".into(), "b".into()]);
    assert_eq!(index.files(), ["a"]);
    assert!(index.problems()[0].starts_with("cannot read the pattern \"[z-a]\""), "{:?}", index.problems());
}

#[test]
fn a_gitignore_above_the_folder() {
    // A project inside a repository follows the rules at the top of the repository.
    let dir = folder(&[".git/config", "app/a.o", "app/a.c"]);
    put(dir.path(), ".gitignore", "*.o\n");
    assert_eq!(FileIndex::scan(dir.path().join("app"), &[]).files(), ["a.c"]);
    // A home folder kept in git ignores everything. A project in it must still show its files.
    put(dir.path(), ".gitignore", "*\n");
    assert_eq!(FileIndex::scan(dir.path().join("app"), &[]).files(), ["a.c", "a.o"]);
}

#[cfg(unix)]
#[test]
fn links_and_odd_names() {
    use std::os::unix::ffi::OsStrExt;
    let dir = folder(&["d/a"]);
    std::os::unix::fs::symlink(dir.path(), dir.path().join("d/loop")).unwrap();
    put(dir.path(), "odd \"\n' name", "");
    // A Mac refuses a name that is not valid text, so nobody there has such a file.
    let bad = fs::write(dir.path().join(std::ffi::OsStr::from_bytes(b"bad\xff")), "");
    assert!(bad.is_ok() || cfg!(target_os = "macos"), "{bad:?}");
    let index = FileIndex::scan(dir.path(), &[]);
    assert_eq!(index.files(), ["d/a", "odd \"\n' name"]);
    assert_eq!(index.problems().len(), usize::from(bad.is_ok()), "{:?}", index.problems());
    assert!(index.problems().iter().all(|p| p.ends_with("its name is not valid text")));
}

#[test]
fn updating_one_place_gives_what_a_scan_gives() {
    let dir = folder(&["a/b/x", "a/b.c", "a-b", "z"]);
    let root = dir.path();
    put(root, "a/.gitignore", "*.log\n");
    let mut index = FileIndex::scan(root, &["skip".into()]);
    let same = |index: &FileIndex| assert_eq!(index.files(), FileIndex::scan(root, &["skip".into()]).files());

    put(root, "a/b/new.rs", "");
    assert!(index.update("a/b/new.rs"));
    assert!(index.files().contains(&"a/b/new.rs".to_string()));
    same(&index);
    assert!(!index.update(root.join("a/b/new.rs")), "nothing changed");

    put(root, "a/b/x.log", "");
    assert!(!index.update("a/b/x.log"), "ignored by git");
    put(root, "skip/me", "");
    assert!(!index.update("skip/me"), "excluded");
    same(&index);

    fs::remove_file(root.join("z")).unwrap();
    assert!(index.update("z"));
    same(&index);

    // A whole folder that moves.
    fs::rename(root.join("a"), root.join("q")).unwrap();
    assert!(index.update("a"));
    assert!(index.update("q/"));
    assert_eq!(index.files(), ["a-b", "q/.gitignore", "q/b.c", "q/b/new.rs", "q/b/x"]);
    same(&index);

    for outside in ["", ".", "..", "../x", "/", "/etc/passwd", "q/../a-b"] {
        assert!(!index.update(outside), "{outside}");
    }
    same(&index);
}

fn ranked(files: &[&str], query: &str) -> Vec<String> {
    let dir = folder(files);
    FileIndex::scan(dir.path(), &[]).rank(query, 10).into_iter().map(|h| h.path).collect()
}

#[test]
fn the_best_file_comes_first() {
    for (query, files) in [
        // The file name is worth more than its folder.
        ("main", &["src/main.rs", "main/src.rs"][..]),
        // The whole name is worth more than a part.
        ("lib.rs", &["a/very/deep/lib.rs", "mylib.rs"]),
        ("mod", &["zz/zz/mod.rs", "model.rs"]),
        // The starts of words are worth more than letters in the middle.
        ("fb", &["foo_bar.c", "afab.c"]),
        ("fb", &["fooBar.c", "afoba.c"]),
        // Letters side by side are worth more than spread ones.
        ("test", &["atest.c", "toeosot.c"]),
        // Equal scores: the shorter path.
        ("util", &["a/util.c", "a/b/util.c"]),
        // Folder letters help to choose.
        ("ap/mo", &["app/models.py", "api/x/to.py"]),
    ] {
        assert_eq!(ranked(files, query)[0], files[0], "{query}");
    }
    assert_eq!(ranked(&["src/main.rs", "src/lib.rs"], "xyz"), [""; 0]);
    assert_eq!(ranked(&["src/main.rs", "test/main.rs"], "main test"), ["test/main.rs"]);
    assert_eq!(ranked(&["src/main.rs"], r"src\main"), ["src/main.rs"]);
}

#[test]
fn a_hit_says_where() {
    let dir = folder(&["größe/main.rs", "b.txt"]);
    let index = FileIndex::scan(dir.path(), &[]);
    let hits = index.rank("ömr:12:4", 10);
    // Bytes, not letters: ö is two bytes, and so is ß.
    let hit = |h: &FileHit| (h.path.clone(), h.positions.clone(), h.line, h.col);
    assert_eq!(hits.iter().map(hit).collect::<Vec<_>>(), [("größe/main.rs".into(), vec![2, 8, 13], Some(12), Some(4))]);
    // Nothing typed yet: the first files.
    assert_eq!(index.rank("", 1).iter().map(hit).collect::<Vec<_>>(), [("b.txt".into(), vec![], None, None)]);
    assert_eq!(index.rank(":7", 1).iter().map(hit).collect::<Vec<_>>(), [("b.txt".into(), vec![], Some(7), None)]);
    assert!(index.rank("m", 0).is_empty());
    assert!(index.rank(&"m".repeat(100_000), 5).is_empty());
}

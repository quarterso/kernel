//! A file that changed on disk, and text that comes back after a crash. What is expected here is the bytes that
//! were given, or what std makes of them. Nothing is read off the buffer first.
use quarter_code::*;

struct Rng(u64);
impl Rng {
    fn n(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n.max(1)
    }
}

const BITS: &[&str] = &["a", "ab", " ", "\t", "\n", "\r\n", "\r", "é", "e\u{301}", "日本", "🇨🇦", "x", "\\", "."];

fn doc(r: &mut Rng, n: usize) -> String {
    (0..r.n(n)).map(|_| BITS[r.n(BITS.len())]).collect()
}

/// A file that a tool turned to Windows line ends twice has CR CR LF. Opening it keeps every byte, and so must
/// taking it over when it changes on disk: the buffer says it is saved, so its text has to be the file.
#[test]
fn a_reload_keeps_a_cr_that_stands_before_a_line_end() {
    for disk in ["a\r\r\nb\r\n", "\r\r\n", "a\r\nb\r\n", "a\nb\n", "\u{feff}a\r\n", "a\rb\r\n"] {
        assert_eq!(Buffer::new(disk).text(), disk, "opened {disk:?}");
        let mut b = Buffer::new("old\n");
        b.reload(disk);
        assert_eq!(b.text(), disk, "reloaded {disk:?}");
        assert!(!b.is_dirty());
    }
}

/// With one kind of line end in the file, what a reload leaves is the file, byte for byte.
#[test]
fn a_reload_is_the_file_for_any_text() {
    for seed in 1..3000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let first = doc(&mut r, 20);
        // Every LF gets a CR, so there is one kind of line end and CR CR LF where a CR stood before it.
        let second = doc(&mut r, 20).replace("\r\n", "\n").replace('\n', "\r\n");
        let mut b = Buffer::new(&first);
        b.reload(&second);
        assert_eq!(b.text(), second, "seed {seed}: {first:?} then {second:?}");
        assert!(!b.is_dirty());
    }
}

/// The file changed on disk from Unix to Windows line ends with a mark in front. Undo goes back to the text the
/// editor had, and a save then has to write that text the way it was: the old bytes, not the old words in the
/// new file's line ends.
#[test]
fn undo_of_a_reload_gives_back_the_old_bytes() {
    let mut b = Buffer::new("a\nb\n");
    b.reload("\u{feff}c\r\nd\r\n");
    assert_eq!(b.text(), "\u{feff}c\r\nd\r\n");
    assert!(b.undo());
    assert_eq!(b.text(), "a\nb\n");
    assert!(b.is_dirty(), "the disk has the new file");
    assert!(b.redo());
    assert_eq!(b.text(), "\u{feff}c\r\nd\r\n");
    assert!(!b.is_dirty());
    // And the other way, with edits made after the reload.
    let mut b = Buffer::new("\u{feff}a\r\nb\r\n");
    b.reload("c\nd\n");
    b.set_cursor(Pos::new(0, 1));
    b.insert("x");
    assert_eq!(b.text(), "cx\nd\n");
    assert!(b.undo());
    assert!(b.undo());
    assert_eq!(b.text(), "\u{feff}a\r\nb\r\n");
    assert!(b.redo());
    assert!(b.redo());
    assert_eq!(b.text(), "cx\nd\n");
}

/// The draft that is kept beside the settings is what `Buffer::text` gave. When the person had turned the file
/// to Windows line ends and typed on, that is what comes back, and it is not saved.
#[test]
fn a_draft_comes_back_with_its_own_line_ends() {
    let mut b = Buffer::new("a\nb\n");
    b.bring_back("a\r\nb\r\nc\r\n");
    assert_eq!(b.text(), "a\r\nb\r\nc\r\n");
    assert!(b.is_dirty());
    // The line ends were all that had changed.
    let mut b = Buffer::new("a\r\nb\r\n");
    b.bring_back("a\nb\n");
    assert_eq!(b.text(), "a\nb\n");
    assert!(b.is_dirty());
    // A draft of one line says nothing about line ends, so the file's stay.
    let mut b = Buffer::new("a\r\nb\r\n");
    b.bring_back("ab");
    assert_eq!(b.text(), "ab");
    b.set_cursor(Pos::new(0, 1));
    b.newline();
    assert_eq!(b.text(), "a\r\nb");
}

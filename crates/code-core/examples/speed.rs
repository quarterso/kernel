//! How long each step takes on a big Rust file: `cargo run --release --example speed`.

use quarter_code::{Buffer, FindQuery, Highlighter, Language, Motion, Pos};
use std::time::Instant;

fn time<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let began = Instant::now();
    let out = f();
    println!("{what:32} {:9.3} ms", began.elapsed().as_secs_f64() * 1000.0);
    out
}

fn main() {
    let part = "/// Adds.\nfn add(a: u32, b: u32) -> u32 {\n    let sum = a + b; // both\n    println!(\"{sum}\");\n    sum\n}\n\n";
    let text = part.repeat(10_000_000 / part.len());
    println!("{} bytes, {} lines", text.len(), text.lines().count());
    let mut b = time("open", || Buffer::new(&text));
    let middle = b.line_count() / 2;
    b.set_cursor(Pos::new(middle, 4));
    time("type one character", || b.insert("x"));
    time("type 100 more", || (0..100).for_each(|_| b.insert("y")));
    time("undo", || b.undo());
    time("page down", || b.move_cursors(Motion::PageDown(50), false));
    time("find", || b.find(&FindQuery::new("SUM")).map_or(0, |f| f.len()));
    time("replace all", || b.replace_all(&FindQuery::new("sum"), "total").unwrap_or(0));
    time("undo replace all", || b.undo());
    time("text", || b.text());
    time("matching bracket", || b.matching_bracket(Pos::new(1, 6)));

    for lines in [1_000, 10_000] {
        let text = part.repeat(lines / 7);
        let mut h = Highlighter::new(Language::Rust);
        println!("{} lines", text.lines().count());
        time("parse it all", || h.update(&text));
        let text = text.replacen("sum", "sums", 1);
        time("parse after one character", || h.update(&text));
        time("colour it all", || h.spans(0..lines));
    }
    println!("the big file again");
    let mut h = Highlighter::new(Language::Rust);
    time("parse it all", || h.update(&text));
    time("colour 60 lines", || h.spans(middle..middle + 60));
    b.insert("z");
    let text = b.text_lf();
    time("parse after one character", || h.update(&text));
    time("colour 60 lines", || h.spans(middle..middle + 60));
    b.insert("z");
    let text = b.text_lf();
    time("parse after one more", || h.update(&text));
    time("colour it all", || h.highlight(&text));
    time("outline", || h.symbols(&text).len());
    let line = format!("[{}]", "1,".repeat(5_000_000));
    let mut b = time("open 10 MB on one line", || Buffer::new(&line));
    b.set_cursor(Pos::new(0, 5_000_000));
    time("type in it", || b.insert("2"));
    time("move in it", || b.move_cursors(Motion::WordLeft, false));
}

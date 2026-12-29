//! How long the index, the ranking and the text search take on a folder of yours.

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use quarter_search::{FileIndex, TextQuery, search_text};

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(root), Some(query)) = (args.next(), args.next()) else {
        eprintln!("usage: timing FOLDER QUERY");
        std::process::exit(2);
    };
    let begun = Instant::now();
    let index = FileIndex::scan(&root, &[]);
    println!("scan: {} files in {:?}", index.files().len(), begun.elapsed());
    let begun = Instant::now();
    let hits = index.rank(&query, 5);
    println!("rank: {:?}", begun.elapsed());
    hits.iter().for_each(|h| println!("  {} {}", h.score, h.path));
    let begun = Instant::now();
    let text = TextQuery { text: query, ..TextQuery::default() };
    match search_text(&root, &text, &AtomicBool::new(false), |_| {}) {
        Ok(s) => println!("text: {} lines in {} of {} files in {:?}", s.hits, s.files_with_hits, s.files_searched, begun.elapsed()),
        Err(e) => println!("text: {e}"),
    }
}

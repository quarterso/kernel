//! A line too long to hold is handed over in pieces. No piece may end in the middle of a letter.

mod common;

use common::GO_ON;
use quarter_cdev::build::{BuildRequest, run};

/// 60 000 euro signs with no line end are 180 000 bytes of UTF-8 (the sign is 3 bytes: E2 82 AC, Unicode table 3-6).
/// Whatever the pieces are, together they are those 60 000 signs and nothing else.
#[cfg(unix)]
#[test]
fn a_long_line_of_letters_beyond_ascii_comes_through_whole() {
    let request = BuildRequest {
        command: "i=0; while [ $i -lt 600 ]; do printf '€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€€'; i=$((i+1)); done".into(),
        cwd: "/".into(),
        env: vec![],
    };
    let mut all = String::new();
    let result = run(&request, &GO_ON, |piece| all.push_str(piece));
    assert!(result.ok, "{}", result.code);
    assert_eq!(all.chars().filter(|c| *c == '€').count(), 60_000);
    assert_eq!(all.chars().filter(|c| *c != '€').count(), 0, "letters were broken");
}

//! Saved CAN traffic with the signals of a DBC file: `log` reads what candump and other tools wrote, `dbc` the names, places
//! and units of the signals, and `signals` is the command that puts them together and holds them against limits.

pub mod dbc;
pub mod log;
pub mod signals;

use std::io::{BufRead, Read};

/// What could not be read in a file. Only the first hundred are kept with their words.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Problems {
    /// The line, counted from 1, and what is wrong there.
    pub first: Vec<(u64, String)>,
    pub count: u64,
}

impl Problems {
    fn add(&mut self, line: u64, what: impl Into<String>) {
        self.count += 1;
        if self.first.len() < 100 {
            self.first.push((line, what.into()));
        }
    }
}

/// The longest line of a log. A real one, with a CAN FD frame and all that candump can add, has some 300 letters.
const LINE: usize = 1 << 16;

/// Each line of a text with its number from 1, without keeping the text. One that is too long is passed over.
fn each_line(mut from: impl BufRead, problems: &mut Problems, mut each: impl FnMut(u64, &str, &mut Problems)) -> Result<(), String> {
    let (mut line, mut no) = (vec![], 0);
    let mut next = |line: &mut Vec<u8>| {
        line.clear();
        (&mut from).take(LINE as u64).read_until(b'\n', line).map_err(|e| e.to_string())
    };
    while next(&mut line)? > 0 {
        no += 1;
        if line.len() == LINE && !line.ends_with(b"\n") {
            problems.add(no, "the line is too long");
            while next(&mut line)? > 0 && !line.ends_with(b"\n") {}
            continue;
        }
        each(no, String::from_utf8_lossy(&line).trim(), problems);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_have_a_limit() {
        let text = [b"a\n".to_vec(), vec![b'x'; LINE * 3], b"\nb\n".to_vec(), vec![b'y'; LINE - 1], b"\nc".to_vec()].concat();
        let (mut p, mut got) = (Problems::default(), vec![]);
        each_line(&text[..], &mut p, |n, l, _| got.push((n, l.len(), l.chars().next()))).unwrap();
        assert_eq!(got, [(1, 1, Some('a')), (3, 1, Some('b')), (4, LINE - 1, Some('y')), (5, 1, Some('c'))]);
        assert_eq!(p.first, [(2, "the line is too long".to_string())]);
    }
}

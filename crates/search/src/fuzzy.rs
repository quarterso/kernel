//! Scoring a path against typed letters.
//!
//! Every letter of a word must be in the path in order. Among the ways to place them, the best one
//! counts: letters in the file name, at the start of a word, and next to each other are worth more.

const MATCH: i32 = 16;
const NEXT_TO_LAST: i32 = 12;
const WORD_START: i32 = 10;
const NAME_START: i32 = 8;
const IN_NAME: i32 = 4;
const SAME_CASE: i32 = 1;
const GAP: i32 = 1;
const WHOLE_NAME: i32 = 60;
const WHOLE_STEM: i32 = 40;
/// No way to reach this place.
const NEVER: i32 = i32::MIN / 2;
/// The table grows with both lengths. Nobody types a longer name, and a pasted page must not hang.
const MAX_WORD: usize = 128;

/// Takes `:12` or `:12:4` off the end, also when it is only half typed.
pub(crate) fn split_place(query: &str) -> (&str, Option<u32>, Option<u32>) {
    fn number(text: &str) -> Option<(&str, Option<u32>)> {
        let (rest, digits) = text.rsplit_once(':')?;
        let is_number = digits.bytes().all(|b| b.is_ascii_digit());
        is_number.then(|| (rest, digits.parse().ok()))
    }
    let query = query.trim();
    let Some((rest, last)) = number(query) else { return (query, None, None) };
    match number(rest) {
        Some((name, line)) if line.is_some() => (name, line, last),
        _ => (rest, last, None),
    }
}

pub(crate) struct Word {
    typed: Vec<char>,
    lower: Vec<char>,
}

pub(crate) fn words(query: &str) -> Vec<Word> {
    let query = query.replace('\\', "/");
    let word = |w: &str| {
        let typed: Vec<char> = w.chars().take(MAX_WORD).collect();
        Word { lower: typed.iter().map(|c| lower(*c)).collect(), typed }
    };
    query.split_whitespace().map(word).collect()
}

fn lower(c: char) -> char {
    if c.is_ascii() { c.to_ascii_lowercase() } else { c.to_lowercase().next().unwrap_or(c) }
}

/// Keeps its tables between paths, because a project has many.
#[derive(Default)]
pub(crate) struct Scorer {
    path: Vec<char>,
    lower: Vec<char>,
    /// What a letter at this place is worth by itself.
    worth: Vec<i32>,
    name_at: usize,
    /// For each letter of the word and each place: the best score when that letter is there.
    at: Vec<i32>,
    /// The same when it is there or earlier, less the gap since.
    upto: Vec<i32>,
}

impl Scorer {
    /// None when the path does not have all the letters. 0 when nothing was typed.
    pub fn score(&mut self, path: &str, words: &[Word]) -> Option<i32> {
        if words.is_empty() {
            return Some(0);
        }
        self.load(path);
        let mut total = 0;
        for word in words {
            if !self.has(word) {
                return None;
            }
            total += self.place(word).1;
        }
        Some(total)
    }

    pub fn positions(&mut self, path: &str, words: &[Word]) -> Vec<usize> {
        self.load(path);
        let mut places = Vec::new();
        for word in words.iter().filter(|w| !w.lower.is_empty()) {
            if self.has(word) {
                let end = self.place(word).0;
                self.trace(word.lower.len(), end, &mut places);
            }
        }
        places.sort_unstable();
        places.dedup();
        let starts: Vec<usize> = path.char_indices().map(|(i, _)| i).collect();
        places.into_iter().map(|p| starts[p]).collect()
    }

    fn load(&mut self, path: &str) {
        self.path.clear();
        self.path.extend(path.chars());
        self.lower.clear();
        self.lower.extend(self.path.iter().map(|c| lower(*c)));
        self.name_at = self.path.iter().rposition(|c| *c == '/').map_or(0, |i| i + 1);
        self.worth.clear();
        for (i, c) in self.path.iter().enumerate() {
            let starts = match i.checked_sub(1).map(|p| self.path[p]) {
                None => true,
                Some(before) => {
                    matches!(before, '/' | '_' | '-' | '.' | ' ')
                        || c.is_uppercase() && before.is_lowercase()
                        || c.is_ascii_digit() && !before.is_ascii_digit()
                }
            };
            let mut worth = MATCH;
            worth += if starts { WORD_START } else { 0 };
            worth += if i == self.name_at { NAME_START } else { 0 };
            worth += if i >= self.name_at { IN_NAME } else { 0 };
            self.worth.push(worth);
        }
    }

    fn has(&self, word: &Word) -> bool {
        let mut path = self.lower.iter();
        word.lower.iter().all(|c| path.any(|p| p == c))
    }

    /// The place of the last letter and the score, for the best way to place the word. The path
    /// must have the letters.
    fn place(&mut self, word: &Word) -> (usize, i32) {
        let width = self.path.len();
        self.at.clear();
        self.at.resize(width * word.lower.len(), NEVER);
        self.upto.clear();
        self.upto.resize(width * word.lower.len(), NEVER);
        for (i, want) in word.lower.iter().enumerate() {
            let mut best = NEVER;
            for j in i..width {
                let here = i * width + j;
                if self.lower[j] == *want {
                    let before = match (i, j) {
                        (0, _) => 0,
                        (_, 0) => NEVER,
                        _ => self.upto[here - width - 1].max(self.at[here - width - 1] + NEXT_TO_LAST),
                    };
                    if before > NEVER / 2 {
                        let case = if self.path[j] == word.typed[i] { SAME_CASE } else { 0 };
                        self.at[here] = before + self.worth[j] + case;
                    }
                }
                best = (best - GAP).max(self.at[here]).max(NEVER);
                self.upto[here] = best;
            }
        }
        let last = &self.at[width * (word.lower.len() - 1)..];
        // The first of equals.
        let (end, score) = last.iter().enumerate().rev().max_by_key(|(_, s)| **s).map_or((0, 0), |(i, s)| (i, *s));
        let name = &self.lower[self.name_at..];
        let stem = name.iter().rposition(|c| *c == '.').filter(|i| *i > 0).map_or(name, |i| &name[..i]);
        let whole = if word.lower == name {
            WHOLE_NAME
        } else if word.lower == stem {
            WHOLE_STEM
        } else {
            0
        };
        (end, score + whole)
    }

    /// Walks back through the table that `place` left.
    fn trace(&self, letters: usize, end: usize, places: &mut Vec<usize>) {
        let width = self.path.len();
        let mut j = end;
        places.push(j);
        for i in (0..letters - 1).rev() {
            let row = &self.at[i * width..(i + 1) * width];
            let joined = row[j - 1] + NEXT_TO_LAST;
            let apart = (0..j).rev().map(|k| (row[k] - GAP * (j - 1 - k) as i32, k)).max_by_key(|(s, _)| *s);
            j = match apart {
                Some((score, k)) if score > joined => k,
                _ => j - 1,
            };
            places.push(j);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_in_the_query() {
        for (query, parts) in [
            ("main.rs", ("main.rs", None, None)),
            ("main.rs:12", ("main.rs", Some(12), None)),
            ("main.rs:12:4", ("main.rs", Some(12), Some(4))),
            ("main.rs:", ("main.rs", None, None)),
            ("main.rs:12:", ("main.rs", Some(12), None)),
            (":12", ("", Some(12), None)),
            ("a:b", ("a:b", None, None)),
            ("main.rs:99999999999", ("main.rs", None, None)),
            ("", ("", None, None)),
        ] {
            assert_eq!(split_place(query), parts, "{query}");
        }
    }

    /// Worked out by hand from the weights above. In `a/mb.c` the name starts at 2.
    #[test]
    fn a_score_by_hand() {
        let score = |path: &str, query: &str| Scorer::default().score(path, &words(query));
        // m: 16, word start 10, name start 8, in name 4, same case 1.
        assert_eq!(score("a/mb.c", "m"), Some(39));
        // b next to it: 16, in name 4, same case 1, next to last 12. And `mb` is the whole stem: 40.
        assert_eq!(score("a/mb.c", "mb"), Some(39 + 33 + 40));
        // c: 16, word start 10, in name 4, case 1, and a gap of two from m.
        assert_eq!(score("a/mb.c", "mc"), Some(39 + 31 - 2));
        assert_eq!(score("a/mb.c", "M"), Some(38));
        assert_eq!(score("a/mb.c", "bm"), None);
        assert_eq!(score("a/mb.c", "bm c"), None);
        assert_eq!(score("", "a"), None);
        assert_eq!(score("x", ""), Some(0));
    }

    /// Tries every way to place the letters, the slow and certain way.
    fn brute(path: &str, word: &str) -> Option<i32> {
        fn go(s: &Scorer, w: &Word, i: usize, from: usize, last: Option<usize>) -> Option<i32> {
            let Some(want) = w.lower.get(i) else { return Some(0) };
            let options = (from..s.path.len()).filter(|j| s.lower[*j] == *want);
            options
                .filter_map(|j| {
                    let mut score = s.worth[j] + i32::from(s.path[j] == w.typed[i]) * SAME_CASE;
                    if let Some(last) = last {
                        score += if j == last + 1 { NEXT_TO_LAST } else { -GAP * (j - last - 1) as i32 };
                    }
                    Some(score + go(s, w, i + 1, j + 1, Some(j))?)
                })
                .max()
        }
        let mut s = Scorer::default();
        s.load(path);
        go(&s, &words(word)[0], 0, 0, None)
    }

    #[test]
    fn the_table_finds_the_best_placement() {
        // A fixed sequence of small paths and words over few letters, so that there are many ways.
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        let mut found = 0;
        for _ in 0..3000 {
            let path: String = (0..3 + next(9)).map(|_| ['a', 'b', 'A', '/', '_'][next(5) as usize]).collect();
            let word: String = (0..1 + next(4)).map(|_| ['a', 'b', 'B'][next(3) as usize]).collect();
            let word_list = words(&word);
            let mut scorer = Scorer::default();
            scorer.load(&path);
            let best = brute(&path, &word);
            assert_eq!(scorer.has(&word_list[0]), best.is_some(), "{path} {word}");
            let Some(best) = best else { continue };
            found += 1;
            let name = path.rsplit('/').next().unwrap().to_lowercase();
            let whole = if name == word.to_lowercase() { WHOLE_NAME } else { 0 };
            assert_eq!(scorer.place(&word_list[0]).1, best + whole, "{path} {word}");
            // The places given back must be one way to get that score.
            let places = scorer.positions(&path, &word_list);
            let letters: String = places.iter().map(|p| path[*p..].chars().next().unwrap()).collect();
            assert_eq!(letters.to_lowercase(), word.to_lowercase());
            let mut score = 0;
            for (i, at) in places.iter().enumerate() {
                let typed = word.chars().nth(i).unwrap();
                score += scorer.worth[*at] + i32::from(path[*at..].starts_with(typed));
                if i > 0 {
                    let gap = (at - places[i - 1] - 1) as i32;
                    score += if gap == 0 { NEXT_TO_LAST } else { -gap };
                }
            }
            assert_eq!(score, best, "{path} {word} {places:?}");
        }
        assert!(found > 500, "{found}");
    }
}

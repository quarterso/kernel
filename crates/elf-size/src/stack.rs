//! The stack that each function takes, as the compiler wrote it down. GCC and clang write a `.su` file next to each
//! compiled file with `-fstack-usage`: https://gcc.gnu.org/onlinedocs/gcc/Developer-Options.html#index-fstack-usage

use std::collections::BTreeSet;
use std::path::Path;

const MAX_FILE: u64 = 16 << 20;
const MAX_ALL: u64 = 256 << 20;
const MAX_FRAMES: usize = 500_000;
const MAX_DEPTH: usize = 32;
const MAX_LOOKED_AT: usize = 500_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Growth {
    /// `static`: always this much.
    Fixed,
    /// `dynamic,bounded`: it changes while the function runs, and this is the most.
    Bounded,
    /// `dynamic`: it can take more than this, for example for an array whose length is a variable.
    Unbounded,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Frame {
    /// As the compiler was given it. Empty for a function that the compiler made itself.
    pub path: String,
    pub line: Option<u32>,
    pub function: String,
    /// Of this function alone, without those that it calls.
    pub bytes: u64,
    pub growth: Growth,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stacks {
    /// The largest first. A function that many files got from one header is here once.
    pub frames: Vec<Frame>,
    /// How many `.su` files were read.
    pub files: usize,
    pub notes: Vec<String>,
}

/// "src/main.c:12:5:start" and "C:\src\main.c:12:start": path, line, and the name with all its colons.
fn location(s: &str) -> (&str, Option<u32>, &str) {
    for (i, _) in s.match_indices(':') {
        let rest = &s[i + 1..];
        let Some((line, name)) = rest.split_once(':') else { break };
        if i > 0 && let Ok(line) = line.parse::<u32>() {
            let name = match name.split_once(':') {
                Some((column, name)) if column.parse::<u32>().is_ok() => name,
                _ => name,
            };
            return (&s[..i], Some(line), name);
        }
    }
    ("", None, s)
}

fn frame(line: &str) -> Option<Frame> {
    let mut parts = line.rsplitn(3, '\t');
    let growth = match parts.next()?.trim() {
        "static" => Growth::Fixed,
        "dynamic,bounded" | "bounded" => Growth::Bounded,
        "dynamic" => Growth::Unbounded,
        _ => return None,
    };
    let bytes = parts.next()?.trim().parse().ok()?;
    let (path, line, function) = location(parts.next()?.trim());
    (!function.is_empty()).then(|| Frame { path: path.into(), line, function: function.into(), bytes, growth })
}

#[derive(Default)]
struct Gathered {
    frames: BTreeSet<Frame>,
    files: usize,
    bad: usize,
    more: bool,
    notes: Vec<String>,
}

impl Gathered {
    fn add(&mut self, text: &str) {
        self.files += 1;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match frame(line) {
                Some(f) if self.frames.len() < MAX_FRAMES => _ = self.frames.insert(f),
                Some(f) => self.more |= !self.frames.contains(&f),
                None => self.bad += 1,
            }
        }
    }
    fn end(mut self) -> Stacks {
        if self.bad > 0 {
            self.notes.push(format!("{} lines were not understood and left out.", self.bad));
        }
        if self.more {
            self.notes.push(format!("There are more than {MAX_FRAMES} functions, and the others were left out."));
        }
        let mut frames: Vec<Frame> = self.frames.into_iter().collect();
        frames.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.cmp(b)));
        Stacks { frames, files: self.files, notes: self.notes }
    }
}

impl Stacks {
    /// The text of one `.su` file.
    pub fn read(text: &str) -> Stacks {
        let mut g = Gathered::default();
        g.add(text);
        g.end()
    }

    /// All `.su` files in a folder and those in it. Links are not followed, so it stays in there.
    pub fn folder(path: &Path) -> Result<Stacks, String> {
        let list = |p: &Path| std::fs::read_dir(p).map_err(|e| format!("{} does not open: {e}", p.display()));
        let mut open = vec![(list(path)?, 0)];
        let mut g = Gathered::default();
        let (mut looked_at, mut left) = (0, MAX_ALL);
        while let Some((entries, depth)) = open.last_mut() {
            let depth = *depth;
            let Some(entry) = entries.next() else {
                open.pop();
                continue;
            };
            looked_at += 1;
            if looked_at > MAX_LOOKED_AT {
                g.notes.push(format!("The folder has more than {MAX_LOOKED_AT} files, so not all of it was looked at."));
                break;
            }
            let Ok(entry) = entry else { continue };
            let (Ok(kind), path) = (entry.file_type(), entry.path()) else { continue };
            if kind.is_dir() {
                if depth == MAX_DEPTH {
                    g.notes.push(format!("{} lies too deep and was left out.", path.display()));
                } else {
                    match list(&path) {
                        Ok(inner) => open.push((inner, depth + 1)),
                        Err(e) => g.notes.push(e),
                    }
                }
            } else if kind.is_file() && path.extension().is_some_and(|e| e == "su") {
                match crate::bytes_of(&path, MAX_FILE) {
                    Ok(b) if b.len() as u64 > left => {
                        g.notes.push(format!("The .su files are larger than {} MiB together, so not all were read.", MAX_ALL >> 20));
                        break;
                    }
                    Ok(b) => {
                        left -= b.len() as u64;
                        g.add(&String::from_utf8_lossy(&b));
                    }
                    Err(e) => g.notes.push(e),
                }
            }
        }
        if g.files == 0 {
            return Err(format!("There are no .su files in {}. Compile with -fstack-usage to get them.", path.display()));
        }
        Ok(g.end())
    }
}

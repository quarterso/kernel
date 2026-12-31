//! What a project is, at a glance: its README, what was worked on lately, the notes left in the code, and the files
//! that another Quarter app knows.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::UNIX_EPOCH;

use quarter_link::Kind;
use quarter_search::{TextQuery, search_text};

/// A README in pieces a window can draw. Marks inside a line are taken off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// 1 is the largest.
    Title(u8, String),
    Text(String),
    /// The sign before it: a dot or a number.
    Item(String, String),
    Code(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub path: String,
    pub line: u64,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overview {
    /// The README's path from the top folder, and what it says.
    pub readme: Option<(String, Vec<Block>)>,
    /// Files by when they were last saved, the newest first, with that time in milliseconds.
    pub lately: Vec<(String, u64)>,
    pub notes: Vec<Note>,
    pub known: Vec<(String, Kind)>,
    pub files: usize,
    /// The projects of STM32CubeMX in it: their pins and clocks have a page of their own.
    pub iocs: Vec<String>,
}

pub fn read(root: &Path, files: &[String]) -> Overview {
    let readme = files
        .iter()
        .filter(|f| !f.contains('/') && f.to_lowercase().starts_with("readme"))
        .min_by_key(|f| !f.to_lowercase().ends_with(".md"))
        .and_then(|f| Some((f.clone(), blocks(&text_of(&root.join(f))?))));
    let mut lately: Vec<(String, u64)> = files.iter().take(20_000).filter_map(|f| Some((f.clone(), root.join(f).metadata().ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64))).collect();
    lately.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    lately.truncate(12);
    // Reading how a table begins is cheap, but not for thousands of them.
    let known = files
        .iter()
        .filter(|f| Path::new(f).extension().and_then(|e| e.to_str()).is_some_and(|e| !matches!(e, "c" | "h" | "rs" | "py" | "js" | "ts" | "md")))
        .filter_map(|f| if tabular(f) { Some(f) } else { quarter_link::kind_of(Path::new(f), b"").map(|_| f) })
        .take(400)
        .filter_map(|f| Some((f.clone(), crate::told::known(&root.join(f))?)))
        .take(40)
        .collect();
    Overview { readme, lately, notes: notes(root), known, files: files.len(), iocs: files.iter().filter(|f| f.to_lowercase().ends_with(".ioc")).cloned().collect() }
}

fn tabular(f: &str) -> bool {
    let f = f.to_lowercase();
    f.ends_with(".csv") || f.ends_with(".tsv") || f.ends_with(".asc")
}

fn text_of(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut bytes = vec![];
    std::fs::File::open(path).ok()?.take(64 * 1024).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// What people wrote to themselves: TODO, FIXME, HACK and XXX, with who and colon left out.
fn notes(root: &Path) -> Vec<Note> {
    let q = TextQuery { text: r"\b(TODO|FIXME|HACK|XXX)\b(\([^)]*\))?:".into(), regex: true, case_sensitive: true, limit: 40, ..TextQuery::default() };
    let mut out = vec![];
    let _ = search_text(root, &q, &AtomicBool::new(false), |h| {
        let from = h.ranges.first().map_or(0, |r| r.end);
        let text = h.line_text.get(from..).unwrap_or_default().trim().trim_end_matches("*/").trim_end_matches("-->").trim();
        if !text.is_empty() {
            out.push(Note { path: h.path, line: h.line, text: text.chars().take(160).collect() });
        }
    });
    out
}

/// Reads Markdown as far as a page of text needs it. Tables, pictures and HTML are left out.
pub fn blocks(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = vec![];
    let mut code: Option<String> = None;
    // Whether the next plain line goes on with the block before it.
    let mut on = false;
    for raw in text.lines() {
        let l = raw.trim();
        if l.starts_with("```") || l.starts_with("~~~") {
            match code.take() {
                Some(c) => out.push(Block::Code(c.trim_end().to_string())),
                None => code = Some(String::new()),
            }
            on = false;
            continue;
        }
        if let Some(c) = &mut code {
            c.push_str(raw);
            c.push('\n');
            continue;
        }
        let level = l.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&level) && l[level..].starts_with(' ') {
            out.push(Block::Title(level as u8, plain(l[level..].trim().trim_end_matches('#').trim())));
            on = false;
        } else if l.is_empty() || l.starts_with('|') || l.starts_with('<') || l.starts_with("![") || l.starts_with("[![") || (l.len() > 2 && l.chars().all(|c| "-=*_ ".contains(c))) {
            on = false;
        } else if let Some((sign, rest)) = item(l) {
            out.push(Block::Item(sign, plain(rest)));
            on = true;
        } else {
            match out.last_mut() {
                Some(Block::Text(t) | Block::Item(_, t)) if on => {
                    t.push(' ');
                    t.push_str(&plain(l));
                }
                _ => out.push(Block::Text(plain(l.trim_start_matches("> ")))),
            }
            on = true;
        }
    }
    if let Some(c) = code {
        out.push(Block::Code(c.trim_end().to_string()));
    }
    out
}

fn item(l: &str) -> Option<(String, &str)> {
    for s in ["- ", "* ", "+ "] {
        if let Some(r) = l.strip_prefix(s) {
            return Some(("•".into(), r.trim_start_matches("[ ] ").trim_start_matches("[x] ")));
        }
    }
    let n = l.chars().take_while(char::is_ascii_digit).count();
    ((1..=3).contains(&n) && l[n..].starts_with(". ")).then(|| (l[..=n].to_string(), &l[n + 2..]))
}

/// A line without its Markdown marks: `[text](address)` is its text.
fn plain(l: &str) -> String {
    let (mut out, mut rest) = (String::new(), l);
    while let Some(at) = rest.find('[') {
        let link = rest[at..].find("](").map(|m| at + m).and_then(|m| Some((m, m + rest[m..].find(')')?)));
        match link {
            Some((m, end)) => {
                out += &rest[..at];
                out += &rest[at + 1..m];
                rest = &rest[end + 1..];
            }
            None => {
                out += &rest[..=at];
                rest = &rest[at + 1..];
            }
        }
    }
    (out + rest).replace("**", "").replace('`', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_readme_is_read_into_pieces() {
        let b = blocks("# Words\n\nCounts **each**\nword in `a.txt`.\n\n![pic](x.png)\n\n- one\n  more\n2. See [the docs](https://x.y)\n\n```bash\nmake  test\n```\n---\n| a | b |\n");
        assert_eq!(b, vec![
            Block::Title(1, "Words".into()),
            Block::Text("Counts each word in a.txt.".into()),
            Block::Item("•".into(), "one more".into()),
            Block::Item("2.".into(), "See the docs".into()),
            Block::Code("make  test".into()),
        ]);
        assert_eq!(blocks("a [x] b"), vec![Block::Text("a [x] b".into())], "a box that is no link stays");
        assert_eq!(blocks("```\nunfinished"), vec![Block::Code("unfinished".into())]);
    }

    #[test]
    fn a_project_is_summed_up() {
        let root = std::env::temp_dir().join(format!("kernel-overview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("hw")).unwrap();
        std::fs::write(root.join("README.md"), "# It\n").unwrap();
        std::fs::write(root.join("a.c"), "int a; // TODO(me): free the table */\nint todo;\n// TODO nothing to say\n").unwrap();
        std::fs::write(root.join("hw/bom.csv"), "Reference,Value\nR1,1k\n").unwrap();
        std::fs::write(root.join("people.csv"), "first,last\na,b\n").unwrap();
        let files: Vec<String> = ["README.md", "a.c", "hw/bom.csv", "people.csv"].map(String::from).to_vec();
        let o = read(&root, &files);
        assert_eq!(o.readme, Some(("README.md".into(), vec![Block::Title(1, "It".into())])));
        assert_eq!(o.notes, vec![Note { path: "a.c".into(), line: 1, text: "free the table".into() }]);
        assert_eq!(o.known, vec![("hw/bom.csv".into(), Kind::CircuitParts)]);
        assert_eq!((o.lately.len(), o.files), (4, 4));
        std::fs::remove_dir_all(root).unwrap();
    }
}

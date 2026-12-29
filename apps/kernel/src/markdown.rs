//! Markdown as the preview beside the editor draws it. Reading a text touches nothing else: no picture is loaded, no
//! address is asked, no file is looked at and nothing is run. HTML stays text. A link is only words until a person
//! presses it, and [`target`] then says where it may go.

use std::ops::Range;
use std::path::{Path, PathBuf};

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};

/// How much of a text is read. The preview says that the rest is not shown.
pub const MAX_BYTES: usize = 256 * 1024;
/// The most pieces a preview has.
pub const MAX_BLOCKS: usize = 3000;
/// Marks of lists and quotes at the start of one line. More than this is no text that a person wrote, and takes a
/// parser a very long time.
pub const MAX_DEPTH: usize = 32;
/// The most columns of a table.
pub const MAX_COLUMNS: usize = 12;
/// A longer paragraph or line of code goes on in the next piece.
const MAX_TEXT: usize = 4000;
/// A long block of code is several pieces, so only what is on the screen is drawn.
pub const CODE_LINES: usize = 40;
const MAX_ADDRESS: usize = 2000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub faint: bool,
}

/// Words with their looks and links. Both lists are in order and never overlap.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rich {
    pub text: String,
    pub styles: Vec<(Range<usize>, Style)>,
    /// The words of a link and the address as it was written.
    pub links: Vec<(Range<usize>, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// 1 is the largest.
    Heading(u8, Rich),
    Text(Rich),
    /// The sign before it: a dot, a number or a box.
    Item(String, Rich),
    Code(String),
    /// HTML, as the text it is.
    Html(String),
    Row { cells: Vec<Rich>, head: bool },
    Rule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// The line of the source where it starts, from 0.
    pub line: usize,
    /// How many lists it is in.
    pub depth: usize,
    /// How many quotes it is in.
    pub quote: usize,
    pub kind: Kind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Doc {
    pub blocks: Vec<Block>,
    /// Said when the end of the text is not shown.
    pub cut: Option<String>,
}

pub fn is_markdown(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

fn floor(s: &str, mut at: usize) -> usize {
    at = at.min(s.len());
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Whether a line opens more lists and quotes than [`MAX_DEPTH`].
fn deep(line: &str) -> bool {
    let mut rest = line.as_bytes();
    let mut marks = 0;
    while marks <= MAX_DEPTH {
        match rest {
            [b' ' | b'\t', r @ ..] => rest = r,
            [b'>', r @ ..] => (marks, rest) = (marks + 1, r),
            [b'-' | b'*' | b'+', b' ' | b'\t', r @ ..] => (marks, rest) = (marks + 1, r),
            [b'0'..=b'9', ..] => {
                let n = rest.iter().take_while(|b| b.is_ascii_digit()).count();
                match &rest[n..] {
                    [b'.' | b')', b' ' | b'\t', r @ ..] => (marks, rest) = (marks + 1, r),
                    _ => return false,
                }
            }
            _ => return false,
        }
    }
    true
}

/// The part of a text that is safe to read, and why the rest is left.
fn readable(text: &str) -> (&str, Option<String>) {
    let mut at = 0;
    for (n, line) in text.split_inclusive('\n').enumerate() {
        // The parser ends a line at a lone CR too, so each of those pieces is looked at.
        if line.split('\r').any(deep) {
            return (&text[..at], Some(format!("The preview stops before line {}: lists or quotes are nested too deeply there.", n + 1)));
        }
        if at + line.len() > MAX_BYTES {
            // One line that is longer than all of the limit is shown as far as the limit.
            let end = if n == 0 { floor(text, MAX_BYTES) } else { at };
            let from = if n == 0 { "partway through line 1".to_string() } else { format!("before line {}", n + 1) };
            return (&text[..end], Some(format!("The preview stops {from}: the file is too large to show whole.")));
        }
        at += line.len();
    }
    (text, None)
}

#[derive(Default)]
struct Reader {
    blocks: Vec<Block>,
    rich: Rich,
    line: usize,
    bold: u32,
    italic: u32,
    strike: u32,
    lists: Vec<Option<u64>>,
    quote: usize,
    /// The sign of an item whose words have not come yet, with its line.
    mark: Option<(String, usize)>,
    heading: Option<u8>,
    /// Where the open link starts in `rich`, and its address.
    link: Option<(usize, String)>,
    /// The words and the address of the picture that is open.
    image: Option<(String, String)>,
    /// The lines of the open block of code or HTML, with the first line's number.
    raw: Option<(String, usize)>,
    cells: Option<Vec<Rich>>,
}

impl Reader {
    fn push(&mut self, kind: Kind, line: usize) {
        let depth = self.lists.len() - usize::from(matches!(kind, Kind::Item(..)) && !self.lists.is_empty());
        self.blocks.push(Block { line, depth, quote: self.quote, kind });
    }

    /// Ends the words that are open, as one piece.
    fn flush(&mut self) {
        if self.cells.is_some() || self.rich.text.trim().is_empty() {
            if self.cells.is_none() {
                self.rich = Rich::default();
                // An open link starts where the words start again, not where they were.
                if let Some(l) = &mut self.link {
                    l.0 = 0;
                }
            }
            return;
        }
        self.close_link();
        let rich = std::mem::take(&mut self.rich);
        let line = self.line;
        match (self.heading, self.mark.take()) {
            (Some(level), _) => self.push(Kind::Heading(level, rich), line),
            (None, Some((mark, at))) => self.push(Kind::Item(mark, rich), at),
            (None, None) => self.push(Kind::Text(rich), line),
        }
        // A link that goes on starts again in the next piece.
        if let Some(l) = &mut self.link {
            l.0 = 0;
        }
    }

    /// An item with no words of its own still has its sign.
    fn close_mark(&mut self) {
        if let Some((mark, at)) = self.mark.take() {
            self.push(Kind::Item(mark, Rich::default()), at);
        }
    }

    fn close_link(&mut self) {
        match &self.link {
            Some((from, address)) if self.rich.text.len() > *from => self.rich.links.push((*from..self.rich.text.len(), address.clone())),
            _ => {}
        }
    }

    fn words(&mut self, mut s: &str, extra: Style, line: usize) {
        if let Some((alt, _)) = &mut self.image {
            if alt.len() < 200 {
                alt.push_str(&s[..floor(s, 200)]);
            }
            return;
        }
        if let Some((raw, _)) = &mut self.raw {
            raw.push_str(s);
            return;
        }
        let style = Style {
            bold: self.bold > 0 || extra.bold,
            italic: self.italic > 0 || extra.italic,
            strike: self.strike > 0 || extra.strike,
            code: extra.code,
            faint: extra.faint,
        };
        while !s.is_empty() {
            if self.rich.text.is_empty() {
                self.line = line;
            }
            let room = MAX_TEXT.saturating_sub(self.rich.text.len());
            let end = floor(s, room);
            if end > 0 {
                let from = self.rich.text.len();
                self.rich.text.push_str(&s[..end]);
                let to = self.rich.text.len();
                if style != Style::default() {
                    match self.rich.styles.last_mut() {
                        Some((r, was)) if r.end == from && *was == style => r.end = to,
                        _ => self.rich.styles.push((from..to, style)),
                    }
                }
                s = &s[end..];
            }
            if !s.is_empty() {
                // A cell of a table is cut. A paragraph goes on in the next piece.
                if self.cells.is_some() || self.rich.text.is_empty() {
                    return;
                }
                // Ends the piece; where only spaces were there, they are dropped.
                self.flush();
            }
        }
    }

    /// The open block of code or HTML, as pieces of a few lines.
    fn end_raw(&mut self, html: bool) {
        let Some((mut text, first)) = self.raw.take() else { return };
        if html {
            while let Some(from) = text.find("<!--") {
                let to = text[from..].find("-->").map_or(text.len(), |n| from + n + 3);
                text.replace_range(from..to, "");
            }
            if text.trim().is_empty() {
                return;
            }
        }
        let mut lines: Vec<String> = vec![];
        for l in text.trim_end_matches('\n').split('\n') {
            // The window has no tab stops, and one endless line must not be shaped whole.
            let l = l.trim_end_matches('\r').replace('\t', "    ");
            let mut rest = l.as_str();
            loop {
                let end = floor(rest, MAX_TEXT);
                lines.push(rest[..end].to_string());
                rest = &rest[end..];
                if rest.is_empty() || lines.len() > MAX_BLOCKS * CODE_LINES {
                    break;
                }
            }
        }
        for (i, part) in lines.chunks(CODE_LINES).enumerate().take(MAX_BLOCKS + 1) {
            let text = part.join("\n");
            self.push(if html { Kind::Html(text) } else { Kind::Code(text) }, first + i * CODE_LINES);
        }
    }
}

/// Reads Markdown, as far as the limits above.
pub fn read(text: &str) -> Doc {
    let (text, mut cut) = readable(text);
    let breaks: Vec<usize> = text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i).collect();
    let line_of = |at: usize| breaks.partition_point(|b| *b < at);
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut r = Reader::default();
    for (event, at) in Parser::new_ext(text, options).into_offset_iter() {
        if r.blocks.len() > MAX_BLOCKS {
            break;
        }
        let line = line_of(at.start);
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => r.flush(),
                Tag::Heading { level, .. } => {
                    r.flush();
                    r.close_mark();
                    r.heading = Some(level as u8);
                }
                Tag::BlockQuote(_) => {
                    r.flush();
                    r.close_mark();
                    r.quote += 1;
                }
                Tag::CodeBlock(kind) => {
                    r.flush();
                    r.close_mark();
                    // The line of the fence is not part of the code.
                    r.raw = Some((String::new(), line + usize::from(matches!(kind, pulldown_cmark::CodeBlockKind::Fenced(_)))));
                }
                Tag::HtmlBlock | Tag::MetadataBlock(_) => {
                    r.flush();
                    r.close_mark();
                    r.raw = Some((String::new(), line));
                }
                Tag::List(first) => {
                    r.flush();
                    r.close_mark();
                    r.lists.push(first);
                }
                Tag::Item => {
                    r.flush();
                    let mark = match r.lists.last_mut() {
                        Some(Some(n)) => {
                            *n = n.saturating_add(1);
                            format!("{}.", *n - 1)
                        }
                        _ => "•".to_string(),
                    };
                    r.mark = Some((mark, line));
                }
                Tag::Table(_) => {
                    r.flush();
                    r.close_mark();
                }
                Tag::TableHead | Tag::TableRow => {
                    r.cells = Some(vec![]);
                    r.line = line;
                }
                Tag::TableCell => r.rich = Rich::default(),
                Tag::Emphasis => r.italic += 1,
                Tag::Strong => r.bold += 1,
                Tag::Strikethrough => r.strike += 1,
                Tag::Link { link_type, dest_url, .. } if r.link.is_none() && r.image.is_none() => {
                    let mail = if link_type == LinkType::Email { "mailto:" } else { "" };
                    let address = format!("{mail}{}", &dest_url[..floor(&dest_url, MAX_ADDRESS + 1)]);
                    r.link = Some((r.rich.text.len(), address));
                }
                Tag::Image { dest_url, .. } if r.image.is_none() => r.image = Some((String::new(), dest_url[..floor(&dest_url, MAX_ADDRESS + 1)].to_string())),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => r.flush(),
                TagEnd::Heading(_) => {
                    r.flush();
                    r.heading = None;
                }
                TagEnd::BlockQuote(_) => {
                    r.flush();
                    r.quote = r.quote.saturating_sub(1);
                }
                TagEnd::CodeBlock | TagEnd::MetadataBlock(_) => r.end_raw(false),
                TagEnd::HtmlBlock => r.end_raw(true),
                TagEnd::List(_) => {
                    r.flush();
                    r.lists.pop();
                }
                TagEnd::Item => {
                    r.flush();
                    r.close_mark();
                }
                TagEnd::TableCell => {
                    r.close_link();
                    let cell = std::mem::take(&mut r.rich);
                    if let Some(c) = r.cells.as_mut().filter(|c| c.len() < MAX_COLUMNS) {
                        c.push(cell);
                    }
                }
                TagEnd::TableHead | TagEnd::TableRow => {
                    if let Some(cells) = r.cells.take() {
                        let at = r.line;
                        r.push(Kind::Row { cells, head: matches!(tag, TagEnd::TableHead) }, at);
                    }
                }
                TagEnd::Emphasis => r.italic = r.italic.saturating_sub(1),
                TagEnd::Strong => r.bold = r.bold.saturating_sub(1),
                TagEnd::Strikethrough => r.strike = r.strike.saturating_sub(1),
                TagEnd::Link if r.image.is_none() => {
                    r.close_link();
                    r.link = None;
                }
                // A picture is never loaded: it is its words and its address, which a person may press.
                TagEnd::Image => {
                    if let Some((alt, address)) = r.image.take() {
                        let shown = &address[..floor(&address, 200)];
                        let words = if alt.is_empty() { format!("[Picture: {shown}]") } else { format!("[Picture: {alt}] ({shown})") };
                        let own = r.link.is_none();
                        if own {
                            r.link = Some((r.rich.text.len(), address));
                        }
                        r.words(&words, Style { faint: true, ..Style::default() }, line);
                        if own {
                            r.close_link();
                            r.link = None;
                        }
                    }
                }
                _ => {}
            },
            Event::Text(t) => r.words(&t, Style::default(), line),
            Event::Code(t) => r.words(&t, Style { code: true, ..Style::default() }, line),
            Event::Html(t) => r.words(&t, Style::default(), line),
            Event::InlineHtml(t) => {
                if t.to_ascii_lowercase().starts_with("<br") {
                    r.words("\n", Style::default(), line);
                } else if !t.starts_with("<!--") {
                    r.words(&t, Style { code: true, faint: true, ..Style::default() }, line);
                }
            }
            Event::SoftBreak => r.words(" ", Style::default(), line),
            Event::HardBreak => r.words("\n", Style::default(), line),
            Event::Rule => {
                r.flush();
                r.close_mark();
                r.push(Kind::Rule, line);
            }
            Event::TaskListMarker(done) => {
                if let Some(m) = &mut r.mark {
                    m.0 = if done { "[x]" } else { "[ ]" }.to_string();
                }
            }
            _ => {}
        }
    }
    r.flush();
    if r.blocks.len() > MAX_BLOCKS {
        let line = r.blocks[MAX_BLOCKS].line;
        r.blocks.truncate(MAX_BLOCKS);
        cut = Some(format!("The preview stops before line {}: the file is too long to show whole.", line + 1));
    }
    Doc { blocks: r.blocks, cut }
}

/// Where a link may go when a person presses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// For the system's browser or mail program.
    Web(String),
    /// A file inside the project, to open in Kernel.
    File(PathBuf),
    /// A heading of the same page, as [`slug`] gives it.
    Heading(String),
    Refused(&'static str),
}

const OTHER_KIND: &str = "A preview opens web addresses, mail addresses and files of this project, and nothing else.";
const NOT_HERE: &str = "It names no file inside this project.";

/// The name a link uses for a heading: small letters, digits, dashes and underscores, and a dash for each space.
pub fn slug(heading: &str) -> String {
    heading.to_lowercase().chars().filter_map(|c| if c == ' ' { Some('-') } else { (c.is_alphanumeric() || c == '-' || c == '_').then_some(c) }).collect()
}

fn decoded(s: &str) -> Option<String> {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    let hex = |at: usize| b.get(at).and_then(|c| (*c as char).to_digit(16));
    while i < b.len() {
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(x), Some(y)) => {
                out.push((x * 16 + y) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// `address` as written in the file `from` of the project `root`. Only this looks at the disk, and only for a path
/// inside the project.
pub fn target(root: &Path, from: &Path, address: &str) -> Target {
    let address = address.trim();
    if address.is_empty() || address.len() > MAX_ADDRESS || address.chars().any(char::is_control) {
        return Target::Refused(OTHER_KIND);
    }
    if let Some(name) = address.strip_prefix('#') {
        return Target::Heading(decoded(name).unwrap_or_default().to_lowercase());
    }
    let lower = address.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") {
        // Some mail programs attach a file of this computer when an address asks for it.
        let attaches = lower.starts_with("mailto:") && decoded(&lower).is_none_or(|a| a.to_ascii_lowercase().contains("attach"));
        return if attaches || address.contains(|c: char| c.is_whitespace() || c == '"' || c == '\\') { Target::Refused(OTHER_KIND) } else { Target::Web(address.to_string()) };
    }
    let path = address.split(['#', '?']).next().unwrap_or_default();
    let Some(path) = decoded(path) else { return Target::Refused(NOT_HERE) };
    // A colon is another kind of address or a drive; a backslash or two slashes can be another computer. None of these
    // may come near the disk: on Windows, only looking at a network path already signs in there.
    if path.is_empty() || path.starts_with("//") || path.contains([':', '\\']) || path.chars().any(char::is_control) {
        return Target::Refused(OTHER_KIND);
    }
    let Ok(here) = from.strip_prefix(root) else { return Target::Refused(NOT_HERE) };
    let mut parts: Vec<String> = match path.starts_with('/') {
        true => vec![],
        false => here.parent().into_iter().flat_map(Path::components).map(|c| c.as_os_str().to_string_lossy().into_owned()).collect(),
    };
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Target::Refused(NOT_HERE);
                }
            }
            p => parts.push(p.to_string()),
        }
    }
    let full = parts.iter().fold(root.to_path_buf(), |p, x| p.join(x));
    // Links on the disk are followed before the answer: one that leads out of the project is refused.
    match (crate::place::real(&full), crate::place::real(root)) {
        (Ok(real), Ok(top)) if real.starts_with(&top) && real.is_file() => Target::File(full),
        _ => Target::Refused(NOT_HERE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(k: &Kind) -> &str {
        match k {
            Kind::Heading(_, r) | Kind::Text(r) | Kind::Item(_, r) => &r.text,
            Kind::Code(s) | Kind::Html(s) => s,
            _ => "",
        }
    }

    #[test]
    fn a_page_is_read_into_pieces_with_their_lines() {
        let d = read("# Title\n\nSome **bold** and `code`\nwith [a link](https://x.y).\n\n- one\n  1. [x] deep\n> said\n\n```\nlet a;\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n---\n");
        let got: Vec<(usize, &str)> = d.blocks.iter().map(|b| (b.line, words(&b.kind))).collect();
        assert_eq!(got, [(0, "Title"), (2, "Some bold and code with a link."), (5, "one"), (6, "deep"), (7, "said"), (10, "let a;"), (13, ""), (15, ""), (17, "")], "{:?}", d.blocks);
        assert!(matches!(&d.blocks[0].kind, Kind::Heading(1, _)));
        let Kind::Text(r) = &d.blocks[1].kind else { panic!() };
        assert_eq!(r.links, [(24..30, "https://x.y".to_string())]);
        assert_eq!(r.styles.iter().map(|(x, s)| (&r.text[x.clone()], s.bold, s.code)).collect::<Vec<_>>(), [("bold", true, false), ("code", false, true)]);
        assert!(matches!(&d.blocks[3].kind, Kind::Item(m, _) if m == "[x]") && d.blocks[3].depth == 1);
        assert_eq!(d.blocks[4].quote, 1);
        assert!(matches!(&d.blocks[6].kind, Kind::Row { head: true, cells } if cells.len() == 2));
        assert_eq!(d.blocks[8].kind, Kind::Rule);
        assert_eq!(d.cut, None);
    }

    #[test]
    fn html_and_pictures_are_only_text() {
        let d = read("<script>fetch('https://bad.example/x')</script>\n\n<!-- hidden -->\n\n![a cat](https://bad.example/cat.png) <b>x</b> <!-- no -->\n\n[![badge](b.svg)](https://ci.example)\n");
        assert!(matches!(&d.blocks[0].kind, Kind::Html(s) if s.contains("<script>")));
        let Kind::Text(r) = &d.blocks[1].kind else { panic!("{:?}", d.blocks) };
        assert_eq!(r.text.trim_end(), "[Picture: a cat] (https://bad.example/cat.png) <b>x</b>");
        assert_eq!(r.links[0].1, "https://bad.example/cat.png");
        let Kind::Text(b) = &d.blocks[2].kind else { panic!() };
        assert_eq!((b.text.as_str(), b.links.len(), b.links[0].1.as_str()), ("[Picture: badge] (b.svg)", 1, "https://ci.example"));
        assert_eq!(d.blocks.len(), 3, "a comment is not shown: {:?}", d.blocks);
    }

    #[test]
    fn large_and_hostile_texts_are_cut_and_said() {
        let many = read(&"line\n\n".repeat(50_000));
        assert_eq!(many.blocks.len(), MAX_BLOCKS);
        assert!(many.cut.unwrap().contains("before line 6001"), "too many pieces");
        let long = read(&"word word\n".repeat(100_000));
        assert!(long.cut.unwrap().contains("too large"));
        assert!(long.blocks.iter().all(|b| words(&b.kind).len() <= MAX_TEXT));
        let one = read(&"é".repeat(MAX_BYTES));
        assert!(one.cut.is_some() && !one.blocks.is_empty());
        for nest in [">".repeat(100_000), "- ".repeat(100_000), "1. ".repeat(100_000), "> - ".repeat(50_000)] {
            let d = read(&format!("top\n\n{nest}x\n{}", "\n".repeat(1000)));
            assert_eq!(words(&d.blocks[0].kind), "top");
            assert!(d.cut.unwrap().contains("before line 3"), "{}", &nest[..8]);
        }
        // None of these may take long or end the program.
        for odd in ["[".repeat(100_000), "*a_ ".repeat(50_000), "`".repeat(100_000), "[a]: /u\n".to_string() + &"[a]".repeat(50_000), "|x".repeat(2000) + "\n" + &"|-".repeat(2000) + "\n" + &"|y\n".repeat(2000), "```\n".to_string() + &"a\n".repeat(120_000), "<div>\n".repeat(30_000)] {
            let d = read(&odd);
            assert!(d.blocks.len() <= MAX_BLOCKS);
        }
        let code = read(&format!("```\n{}```\n", "x\n".repeat(100)));
        assert_eq!(code.blocks.iter().map(|b| b.line).collect::<Vec<_>>(), [1, 41, 81]);
    }

    #[test]
    fn deep_quotes_after_a_lone_cr_are_not_parsed() {
        let text = format!("x\r{}", ">".repeat(100_000));
        let (read, why) = super::readable(&text);
        assert!(read.is_empty() && why.is_some_and(|w| w.contains("nested too deeply")), "{}", read.len());
    }

    #[test]
    fn a_link_goes_only_to_the_web_or_to_a_file_of_the_project() {
        let base = std::env::temp_dir().join(format!("kernel-md-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("p");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        for f in ["p/README.md", "p/docs/a b.md", "p/docs/more.md", "secret.txt"] {
            std::fs::write(base.join(f), "x").unwrap();
        }
        let from = root.join("docs/more.md");
        let go = |a: &str| target(&root, &from, a);
        assert_eq!(go("https://x.y/a?b=1#c"), Target::Web("https://x.y/a?b=1#c".into()));
        assert_eq!(go("HTTP://x.y"), Target::Web("HTTP://x.y".into()));
        assert_eq!(go("mailto:a@b.c"), Target::Web("mailto:a@b.c".into()));
        assert_eq!(go("a%20b.md#part"), Target::File(root.join("docs").join("a b.md")));
        assert_eq!(go("../README.md"), Target::File(root.join("README.md")));
        assert_eq!(go("/README.md"), Target::File(root.join("README.md")));
        assert_eq!(go("#My-Part"), Target::Heading("my-part".into()));
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "data:text/html,x", "vscode://x", "../../secret.txt", "%2e%2e/%2e%2e/secret.txt", "..%2f..%2fsecret.txt", "//server/share/x", "\\\\server\\share", "%5c%5cserver%5cx", "C:/x", "missing.md", ".", "", "mailto:a@b.c?attach=/etc/passwd", "mailto:a@b.c?%61ttach=x", "mailto:a@b.c?attachment=/etc/passwd", "https://x.y/a b"] {
            assert!(matches!(go(bad), Target::Refused(_)), "{bad}: {:?}", go(bad));
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("secret.txt"), root.join("docs/out")).unwrap();
            std::os::unix::fs::symlink(&base, root.join("docs/up")).unwrap();
            assert!(matches!(go("out"), Target::Refused(_)), "a link on the disk that leads out");
            assert!(matches!(go("up/secret.txt"), Target::Refused(_)));
        }
        assert_eq!(slug("What is `it`? v2.0"), "what-is-it-v20");
        std::fs::remove_dir_all(base).unwrap();
    }
}

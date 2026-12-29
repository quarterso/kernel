use super::grammar::{self, Action, Grammar, Id};
use super::{Language, Span, TokenKind, assembly, line_starts, more, simple, spice};
use std::collections::HashMap;
use std::ops::{ControlFlow, Range};
use std::time::{Duration, Instant};
use tree_sitter::{InputEdit, Node, ParseOptions, Parser, Point, QueryCursor, StreamingIterator, Tree};

/// A line longer than this gets no colours. Such lines are packed data, and colouring one costs as much as a file.
pub(super) const LONG_LINE: usize = 20_000;

/// Colours for one open file. It keeps the parsed tree, so after an edit only the changed part is parsed again.
///
/// [`Highlighter::highlight`] does a whole text at once. For a big file call [`Highlighter::update`] after each edit
/// and [`Highlighter::spans`] for the lines on screen.
pub struct Highlighter {
    language: Language,
    /// Parsing stops after this long, and the text then has no colours until the next edit.
    pub time_limit: Duration,
    pub(super) text: String,
    pub(super) lines: Vec<usize>,
    pub(super) tree: Option<Tree>,
    parser: Parser,
    ready: bool,
    /// Trees of the parts in another language, such as the script of an HTML page, for the text as it is now.
    inner: HashMap<(Id, usize, usize), Option<Tree>>,
}

impl Highlighter {
    pub fn new(language: Language) -> Self {
        Highlighter {
            language,
            time_limit: Duration::from_secs(5),
            text: String::new(),
            lines: vec![0],
            tree: None,
            parser: Parser::new(),
            ready: false,
            inner: HashMap::new(),
        }
    }

    pub fn language(&self) -> Language {
        self.language
    }

    /// The colours of every line. There is one entry per line, counted as [`crate::Buffer::line_count`] does.
    pub fn highlight(&mut self, text: &str) -> Vec<Vec<Span>> {
        self.update(text);
        self.spans(0..self.lines.len())
    }

    /// Takes the text as it is now. The line ends may be LF or CRLF.
    pub fn update(&mut self, text: &str) {
        if self.ready && self.text == text {
            return;
        }
        let lines = line_starts(text);
        let old = self.tree.take().map(|mut tree| {
            tree.edit(&self.edit_to(text, &lines));
            tree
        });
        if let Some(grammar) = grammar::get(Id::Of(self.language)) {
            self.tree = parse(&mut self.parser, grammar, text, old.as_ref(), &[], self.time_limit);
        }
        self.inner.clear();
        self.text = text.to_string();
        self.lines = lines;
        self.ready = true;
    }

    /// The smallest single edit between the old text and the new one.
    fn edit_to(&self, text: &str, lines: &[usize]) -> InputEdit {
        let (old, new) = (self.text.as_bytes(), text.as_bytes());
        let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let tail = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
        let point = |lines: &[usize], at: usize| {
            let row = lines.partition_point(|&l| l <= at) - 1;
            Point::new(row, at - lines[row])
        };
        let (old_end, new_end) = (old.len() - tail, new.len() - tail);
        InputEdit {
            start_byte: start,
            old_end_byte: old_end,
            new_end_byte: new_end,
            start_position: point(lines, start),
            old_end_position: point(&self.lines, old_end),
            new_end_position: point(lines, new_end),
        }
    }

    /// The colours of some lines of the text that [`Highlighter::update`] took last. Lines past the end are left out.
    pub fn spans(&mut self, lines: Range<usize>) -> Vec<Vec<Span>> {
        let end = lines.end.min(self.lines.len());
        let lines = lines.start.min(end)..end;
        let mut out = vec![Vec::new(); lines.len()];
        match self.language {
            Language::Spice => spice::highlight(&self.text, &self.lines, lines, &mut out),
            Language::Assembly => assembly::highlight(&self.text, &self.lines, lines, &mut out),
            l if more::of(l).is_some_and(|i| i.words.is_some()) => {
                if let Some((i, w)) = more::of(l).and_then(|i| Some((i, i.words.as_ref()?))) {
                    simple::highlight(i, w, &self.text, &self.lines, lines, &mut out);
                }
            }
            _ => {
                let mut from = lines.start;
                while from < lines.end {
                    // Long lines split the range, so that no query has to read them.
                    if self.line_range(from).len() > LONG_LINE {
                        from += 1;
                        continue;
                    }
                    let to = (from..lines.end).find(|&l| self.line_range(l).len() > LONG_LINE).unwrap_or(lines.end);
                    self.paint(from..to, &mut out[from - lines.start..to - lines.start]);
                    from = to;
                }
            }
        }
        out
    }

    /// A line without its line end.
    pub(super) fn line_range(&self, line: usize) -> Range<usize> {
        line_range(&self.text, &self.lines, line)
    }

    fn paint(&mut self, lines: Range<usize>, out: &mut [Vec<Span>]) {
        let Some(tree) = &self.tree else { return };
        let range = self.line_range(lines.start).start..self.line_range(lines.end - 1).end;
        let mut work = Collect {
            text: &self.text,
            range: range.clone(),
            time_limit: self.time_limit,
            inner: &mut self.inner,
            parts: Vec::new(),
        };
        work.tree(Id::Of(self.language), tree, 0);
        let parts = flatten(work.parts, range);
        let mut line = lines.start;
        let mut here = line_range(&self.text, &self.lines, line);
        for (mut part, kind) in parts {
            // A part that spans lines is cut at each line end.
            while part.start < part.end && line < lines.end {
                if part.start >= here.end {
                    line += 1;
                    if line < lines.end {
                        here = line_range(&self.text, &self.lines, line);
                        part.start = part.start.max(here.start);
                    }
                    continue;
                }
                let end = part.end.min(here.end);
                out[line - lines.start].push(Span { range: part.start - here.start..end - here.start, kind });
                part.start = end;
            }
        }
    }
}

pub(super) fn line_range(text: &str, lines: &[usize], line: usize) -> Range<usize> {
    let start = lines[line];
    // The last line may end in a CR whose LF is not typed yet.
    let end = lines.get(line + 1).map_or(text.len(), |next| next - 1);
    start..end - (end > start && text.as_bytes()[end - 1] == b'\r') as usize
}

pub(super) fn parse(
    parser: &mut Parser,
    grammar: &Grammar,
    text: &str,
    old: Option<&Tree>,
    ranges: &[tree_sitter::Range],
    limit: Duration,
) -> Option<Tree> {
    parser.set_language(&grammar.language).ok()?;
    parser.set_included_ranges(ranges).ok()?;
    let began = Instant::now();
    let mut stop = |_: &_| if began.elapsed() > limit { ControlFlow::Break(()) } else { ControlFlow::Continue(()) };
    let options = ParseOptions::new().progress_callback(&mut stop);
    let bytes = text.as_bytes();
    let tree = parser.parse_with_options(&mut |at, _| bytes.get(at..).unwrap_or_default(), old, Some(options));
    if tree.is_none() {
        // Otherwise the next call would go on with this text.
        parser.reset();
    }
    tree
}

/// One thing that wants a colour, before it is settled which one is on top.
struct Part {
    range: Range<usize>,
    /// How deep the languages are nested. The inner one is on top.
    depth: usize,
    /// The place of the rule in the query, where a later rule wins. 0 is a token without a rule.
    rule: usize,
    kind: TokenKind,
}

struct Collect<'a> {
    text: &'a str,
    range: Range<usize>,
    time_limit: Duration,
    inner: &'a mut HashMap<(Id, usize, usize), Option<Tree>>,
    parts: Vec<Part>,
}

impl Collect<'_> {
    fn tree(&mut self, id: Id, tree: &Tree, depth: usize) {
        let Some(grammar) = grammar::get(id) else { return };
        self.tokens(grammar, tree.root_node(), depth);
        let mut injections = Vec::new();
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(self.range.clone());
        let mut matches = cursor.matches(&grammar.highlights, tree.root_node(), self.text.as_bytes());
        while let Some(m) = matches.next() {
            let (mut name, mut content) = (None, None);
            for c in m.captures() {
                match grammar.actions[c.index as usize] {
                    Action::Paint(kind) => self.parts.push(Part {
                        range: c.node.byte_range(),
                        depth,
                        // Borrowed rules call every name a variable and say more in another rule, before or after.
                        rule: if grammar.borrowed && kind == TokenKind::Variable { 1 } else { m.pattern_index + 2 },
                        kind,
                    }),
                    Action::Inject(id) => injections.push((id, c.node)),
                    Action::InjectName => name = grammar::by_fence(&self.text[c.node.byte_range()]),
                    Action::InjectContent => content = Some(c.node),
                    Action::Nothing => {}
                }
            }
            if let (Some(language), Some(node)) = (name, content) {
                injections.push((Id::Of(language), node));
            }
        }
        // A page in a page in a page: three languages deep is as far as real files go.
        if depth < 3 {
            for (id, node) in injections {
                self.inject(id, node, depth + 1);
            }
        }
    }

    fn inject(&mut self, id: Id, node: Node, depth: usize) {
        if node.start_byte() >= self.range.end || node.end_byte() <= self.range.start {
            return;
        }
        let key = (id, node.start_byte(), node.end_byte());
        let tree = match self.inner.remove(&key) {
            Some(tree) => tree,
            None => {
                let Some(grammar) = grammar::get(id) else { return };
                let ranges = own_ranges(node);
                parse(&mut Parser::new(), grammar, self.text, None, &ranges, self.time_limit)
            }
        };
        if let Some(tree) = &tree {
            self.tree(id, tree, depth);
        }
        self.inner.insert(key, tree);
    }

    /// The keywords, operators and brackets of the range, which are the leaves that a grammar does not name.
    fn tokens(&mut self, grammar: &Grammar, root: Node, depth: usize) {
        let mut cursor = root.walk();
        loop {
            let node = cursor.node();
            if node.start_byte() >= self.range.end {
                return;
            }
            let mut down = false;
            if node.end_byte() > self.range.start {
                match grammar.tokens.get(node.kind_id() as usize).copied().flatten() {
                    Some(kind) => self.parts.push(Part { range: node.byte_range(), depth, rule: 0, kind }),
                    None if self.range.start > node.start_byte() => {
                        down = cursor.goto_first_child_for_byte(self.range.start).is_some();
                    }
                    None => down = cursor.goto_first_child(),
                }
            }
            while !down && !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return;
                }
            }
        }
    }
}

/// A node without the children that have a name. The `> ` at the start of each line in a quote is such a child, and it
/// is not part of the code or text that the quote holds.
fn own_ranges(node: Node) -> Vec<tree_sitter::Range> {
    let mut ranges = Vec::new();
    let mut rest = node.range();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let gap = tree_sitter::Range {
            end_byte: child.start_byte(),
            end_point: child.start_position(),
            ..rest
        };
        if gap.end_byte > gap.start_byte {
            ranges.push(gap);
        }
        rest.start_byte = child.end_byte();
        rest.start_point = child.end_position();
    }
    if rest.end_byte > rest.start_byte {
        ranges.push(rest);
    }
    ranges
}

/// Settles the colours: a smaller part is on top of the one around it. The result is in order and never overlaps.
fn flatten(mut parts: Vec<Part>, range: Range<usize>) -> Vec<(Range<usize>, TokenKind)> {
    parts.retain(|p| p.range.start < p.range.end && p.range.start < range.end && p.range.end > range.start);
    parts.sort_by_key(|p| (p.range.start, std::cmp::Reverse(p.range.end), p.depth, p.rule));
    let mut out: Vec<(Range<usize>, TokenKind)> = Vec::new();
    let mut emit = |from: usize, to: usize, kind: TokenKind| {
        let (from, to) = (from.max(range.start), to.min(range.end));
        match out.last_mut() {
            _ if from >= to || kind == TokenKind::Plain => {}
            Some((last, k)) if last.end == from && *k == kind => last.end = to,
            _ => out.push((from..to, kind)),
        }
    };
    let mut stack: Vec<(Range<usize>, TokenKind, usize)> = Vec::new();
    let mut at = 0;
    for p in parts {
        while let Some((top, kind, _)) = stack.last().filter(|s| s.0.end <= p.range.start).cloned() {
            emit(at, top.end, kind);
            at = at.max(top.end);
            stack.pop();
        }
        let mut end = p.range.end;
        if let Some((top, kind, depth)) = stack.last_mut() {
            // The marks inside a string or a comment are part of it.
            if p.rule == 0 && *depth == p.depth && *kind != TokenKind::Plain {
                continue;
            }
            end = end.min(top.end);
            if *top == (p.range.start..end) {
                (*kind, *depth) = (p.kind, p.depth);
                continue;
            }
            emit(at, p.range.start, *kind);
        }
        at = at.max(p.range.start);
        stack.push((p.range.start..end, p.kind, p.depth));
    }
    while let Some((top, kind, _)) = stack.pop() {
        emit(at, top.end, kind);
        at = at.max(top.end);
    }
    out
}

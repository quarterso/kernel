use crate::buffer::{Clip, Edit, Group, Mark, Pair, floor_char, to_lf};
use crate::cursors::is_word;
use crate::{Buffer, CommentStyle, Pos, Selection};
use std::ops::Range;

/// An opened pair also closes in front of these, and in front of white space. Not in front of a word.
const CLOSES_BEFORE: &str = ";:.,=}])>";

impl Buffer {
    /// Types text at every cursor, over what is selected. One single character also closes its bracket or quote,
    /// steps over a closing one that was added that way, or goes around a selection.
    pub fn insert(&mut self, text: &str) {
        let text = to_lf(text);
        let mut chars = text.chars();
        let one = chars.next().filter(|&c| chars.next().is_none() && c != '\n');
        let pair = one.filter(|_| self.auto_close);
        let (mut edits, mut marks, mut opened) = (Vec::new(), Vec::new(), Vec::new());
        for s in &self.selections {
            let (a, b) = (self.offset(s.start()), self.offset(s.end()));
            let i = edits.len();
            let mut plain = |edits: &mut Vec<Edit>| {
                edits.push(Edit { range: a..b, text: text.to_string() });
                marks.push((Mark::In(i, text.len()), Mark::In(i, text.len())));
            };
            let Some(c) = pair else {
                plain(&mut edits);
                continue;
            };
            let opens = self.auto_pairs.iter().copied().find(|p| p.0 == c);
            if a == b && self.pairs.iter().any(|p| p.close == a) && self.char_after(a) == Some(c) {
                marks.push((Mark::At(a + c.len_utf8(), false), Mark::At(a + c.len_utf8(), false)));
            } else if let Some((open, close)) = opens.filter(|_| a != b) {
                edits.push(Edit { range: a..a, text: open.into() });
                edits.push(Edit { range: b..b, text: close.into() });
                let (start, end) = (Mark::At(a, true), Mark::At(b, false));
                marks.push(if s.head < s.anchor { (end, start) } else { (start, end) });
            } else if let Some((open, close)) = opens.filter(|&p| self.may_close(a, p)) {
                edits.push(Edit { range: a..a, text: [open, close].iter().collect() });
                marks.push((Mark::In(i, open.len_utf8()), Mark::In(i, open.len_utf8())));
                opened.push((marks.len() - 1, (open, close)));
            } else {
                plain(&mut edits);
            }
        }
        let group = one.map(|c| Group::Typing { space: c.is_whitespace() });
        self.commit(edits, marks, group);
        for (i, (open, close)) in opened {
            let Some(at) = self.selections.get(i).map(|s| self.offset(s.head)) else { continue };
            // Checked against the text, because cursors that merged would have moved the others down.
            if self.char_before(at) == Some(open) && self.char_after(at) == Some(close) {
                self.pairs.push(Pair { open: at - open.len_utf8(), close: at });
            }
        }
    }

    fn may_close(&self, at: usize, (open, close): (char, char)) -> bool {
        let next_ok = self.char_after(at).is_none_or(|c| c.is_whitespace() || CLOSES_BEFORE.contains(c));
        // A quote after a word is an apostrophe or the end of a string, and the third quote of """ stands alone.
        let before_ok = open != close || !self.char_before(at).is_some_and(|c| is_word(c) || c == open || c == '\\');
        next_ok && before_ok
    }

    /// Enter: a new line with the same indent. After an open bracket it goes one deeper, and a closing bracket right
    /// behind the cursor moves to a line of its own.
    pub fn newline(&mut self) {
        let unit = self.indent.unit();
        let (mut edits, mut marks) = (Vec::<Edit>::new(), Vec::new());
        for s in &self.selections {
            let (start, end) = (s.start(), s.end());
            let line = self.line(start.line);
            let before = &line[..start.col];
            let lead = &before[..self.lead(start.line).min(start.col)];
            let last = before.trim_end().chars().next_back();
            let closer = last.and_then(|c| "([{".find(c)).and_then(|i| ")]}".chars().nth(i));
            let deeper = closer.is_some() || self.indent_after.iter().any(|w| ends_with_word(before.trim_end(), w));
            let mut text = format!("\n{lead}");
            if deeper {
                text.push_str(&unit);
            }
            let to = text.len();
            let next = self.offset(end);
            if closer.is_some() && self.char_after(next) == closer {
                text.push('\n');
                text.push_str(lead);
            }
            // A line with nothing but indent does not keep it: that would leave trailing space in the file.
            let mut from = self.offset(start);
            if lead.len() == start.col && start.col == line.len() && start.line == end.line {
                from = self.line_start(start.line).max(edits.last().map_or(0, |e| e.range.end));
            }
            marks.push((Mark::In(edits.len(), to), Mark::In(edits.len(), to)));
            edits.push(Edit { range: from..next, text });
        }
        self.commit(edits, marks, None);
    }

    /// A new line below the line of each cursor, or above it, wherever in the line the cursor is. The line itself stays whole.
    pub fn open_line(&mut self, above: bool) {
        let mut at: Vec<usize> = self.selections.iter().map(|s| s.head.line).collect();
        at.dedup();
        let first = above && at[0] == 0;
        let to = |line: usize| match (above, line) {
            (true, 0) => Pos::new(0, 0),
            (true, l) => Pos::new(l - 1, self.line_len(l - 1)),
            (false, l) => Pos::new(l, self.line_len(l)),
        };
        let mut all: Vec<_> = at.into_iter().map(|l| Selection::cursor(to(l))).collect();
        self.set_selections(&all);
        self.newline();
        // Above the first line the text went down, and the cursor belongs in the new line.
        if first {
            all = self.selections.clone();
            all[0] = Selection::cursor(Pos::new(0, 0));
            self.set_selections(&all);
        }
    }

    /// Deletes what is selected, or the character before each cursor. In the indent it goes back one level, and in an
    /// empty pair that was closed by itself it takes both sides.
    pub fn backspace(&mut self) {
        self.delete_each(Some(Group::Backspace), |b, at| {
            let start = b.offset(b.grapheme_before(at));
            let here = b.offset(at);
            if let Some(p) = b.pairs.iter().find(|p| p.close == here)
                && p.open == start
            {
                return start..b.offset(b.grapheme_after(at));
            }
            let line = b.line_start(at.line);
            if at.col > 0 && !b.indent.tabs && at.col <= b.lead(at.line) && b.slice(line..here).bytes().all(|c| c == b' ') {
                return line + (at.col - 1) / b.indent.width() * b.indent.width()..here;
            }
            start..here
        });
    }

    /// Deletes what is selected, or the character after each cursor.
    pub fn delete(&mut self) {
        self.delete_each(Some(Group::Delete), |b, at| b.offset(at)..b.offset(b.grapheme_after(at)));
    }

    pub fn delete_word_left(&mut self) {
        self.delete_each(None, |b, at| b.offset(b.word_before(at))..b.offset(at));
    }

    pub fn delete_word_right(&mut self) {
        self.delete_each(None, |b, at| b.offset(at)..b.offset(b.word_after(at)));
    }

    /// From each cursor to the end of its line, or the line end itself when it is there already.
    pub fn delete_to_line_end(&mut self) {
        self.delete_each(None, |b, at| {
            let end = Pos::new(at.line, b.line_len(at.line));
            b.offset(at)..b.offset(if at == end { b.grapheme_after(at) } else { end })
        });
    }

    fn delete_each(&mut self, group: Option<Group>, span: impl Fn(&Buffer, Pos) -> Range<usize>) {
        let spans = self
            .selections
            .iter()
            .map(|s| if s.is_empty() { span(self, s.head) } else { self.offset(s.start())..self.offset(s.end()) })
            .collect();
        let marks = self.follow();
        self.delete_spans(spans, marks, group);
    }

    /// The spans may overlap, as they do with two cursors in one word.
    fn delete_spans(&mut self, mut spans: Vec<Range<usize>>, marks: Vec<(Mark, Mark)>, group: Option<Group>) {
        spans.sort_by_key(|s| (s.start, s.end));
        let mut edits: Vec<Edit> = Vec::new();
        for s in spans.into_iter().filter(|s| !s.is_empty()) {
            match edits.last_mut() {
                Some(last) if s.start < last.range.end => last.range.end = last.range.end.max(s.end),
                _ => edits.push(Edit { range: s, text: String::new() }),
            }
        }
        self.commit(edits, marks, group);
    }

    /// Cursors that stay with the text around them, and behind text that appears right at them.
    pub(crate) fn follow(&self) -> Vec<(Mark, Mark)> {
        let mark = |s: &Selection| {
            let (a, h) = (self.offset(s.anchor), self.offset(s.head));
            // A selection keeps its own text and does not grow over what is put at its edges.
            (Mark::At(a, a <= h), Mark::At(h, h <= a))
        };
        self.selections.iter().map(mark).collect()
    }

    /// Tab: with only cursors it types up to the next tab stop. With anything selected it indents those lines.
    pub fn indent(&mut self) {
        if self.selections.iter().all(Selection::is_empty) {
            let (mut edits, mut marks) = (Vec::new(), Vec::new());
            for s in &self.selections {
                let width = self.indent.width();
                let text =
                    if self.indent.tabs { "\t".into() } else { " ".repeat(width - self.visual_col(s.head) % width) };
                let at = self.offset(s.head);
                marks.push((Mark::In(edits.len(), text.len()), Mark::In(edits.len(), text.len())));
                edits.push(Edit { range: at..at, text });
            }
            return self.commit(edits, marks, None);
        }
        self.indent_lines();
    }

    /// Puts one level of indent before every line with a cursor or a selection, wherever in the line the cursor is.
    pub fn indent_lines(&mut self) {
        let unit = self.indent.unit();
        let mut edits = Vec::new();
        for line in self.selected_lines() {
            if self.line_len(line) > 0 {
                let at = self.line_start(line);
                edits.push(Edit { range: at..at, text: unit.clone() });
            }
        }
        // A selection that starts at column 0 keeps its start there, so the whole lines stay selected.
        let marks = self.selections.iter().map(|s| {
            let (a, h) = (self.offset(s.anchor), self.offset(s.head));
            (Mark::At(a, a >= h), Mark::At(h, h >= a))
        });
        let marks = marks.collect();
        self.commit(edits, marks, None);
    }

    /// Takes one level of indent off every line with a cursor or a selection.
    pub fn outdent(&mut self) {
        let mut edits = Vec::new();
        for line in self.selected_lines() {
            let text = self.line(line);
            let spaces = text.len() - text.trim_start_matches(' ').len();
            let n = if text.starts_with('\t') { 1 } else { spaces.min(self.indent.width()) };
            let at = self.line_start(line);
            if n > 0 {
                edits.push(Edit { range: at..at + n, text: String::new() });
            }
        }
        let marks = self.follow();
        self.commit(edits, marks, None);
    }

    /// Comments the lines with a cursor, or takes the comments off when all of them have one. Uses line comments when
    /// the language has them, else one block comment around each group of lines.
    pub fn toggle_comment(&mut self, style: &CommentStyle) {
        let mut edits = Vec::new();
        for (first, last) in self.line_blocks() {
            match (style.line, style.block) {
                (Some(token), _) => self.toggle_lines(first, last, token, &mut edits),
                (None, Some((open, close))) => self.toggle_block(first, last, open, close, &mut edits),
                (None, None) => {}
            }
        }
        let marks = self.follow();
        self.commit(edits, marks, None);
    }

    fn toggle_lines(&self, first: usize, last: usize, token: &str, edits: &mut Vec<Edit>) {
        let full: Vec<usize> = (first..=last).filter(|&l| !self.line(l).trim().is_empty()).collect();
        let lines = if full.is_empty() { (first..=last).collect() } else { full };
        let commented = lines.iter().all(|&l| self.line(l)[self.lead(l)..].starts_with(token));
        let col = lines.iter().map(|&l| self.lead(l)).min().unwrap_or(0);
        for l in lines {
            if commented {
                let at = self.line_start(l) + self.lead(l);
                let space = self.line(l)[self.lead(l) + token.len()..].starts_with(' ');
                edits.push(Edit { range: at..at + token.len() + space as usize, text: String::new() });
            } else {
                let at = self.line_start(l) + col;
                edits.push(Edit { range: at..at, text: format!("{token} ") });
            }
        }
    }

    fn toggle_block(&self, first: usize, last: usize, open: &str, close: &str, edits: &mut Vec<Edit>) {
        let from = self.line_start(first) + self.lead(first);
        let to = self.line_start(last) + self.line(last).trim_end().len();
        if to < from {
            return;
        }
        let text = self.slice(from..to);
        let inside = text.strip_prefix(open).and_then(|t| t.strip_suffix(close));
        if let Some(inside) = inside {
            let a = open.len() + inside.starts_with(' ') as usize;
            let b = close.len() + (inside.len() > 1 && inside.ends_with(' ')) as usize;
            edits.push(Edit { range: from..from + a, text: String::new() });
            edits.push(Edit { range: to - b..to, text: String::new() });
        } else {
            edits.push(Edit { range: from..from, text: format!("{open} ") });
            edits.push(Edit { range: to..to, text: format!(" {close}") });
        }
    }

    /// Swaps the lines with a cursor with the line above or below. At the edge of the file nothing happens.
    pub fn move_lines(&mut self, up: bool) {
        let blocks = self.line_blocks();
        // The empty line after the last line end is not a real line, and swapping with it would eat the line end.
        let lines = self.line_count() - self.ends_with_newline() as usize;
        let mut edits = Vec::new();
        // For each block its edit and how far the block moved inside the new text.
        let mut went = Vec::new();
        for &(first, last) in &blocks {
            if last >= lines || if up { first == 0 } else { last + 1 >= lines } {
                went.push(None);
                continue;
            }
            let block = self.lines_text(first, last);
            let text = if up {
                went.push(Some((edits.len(), 0)));
                format!("{block}\n{}", self.line(first - 1))
            } else {
                let next = self.line(last + 1);
                went.push(Some((edits.len(), next.len() + 1)));
                format!("{next}\n{block}")
            };
            let (a, b) = if up { (first - 1, last) } else { (first, last + 1) };
            edits.push(Edit { range: self.line_start(a)..self.line_start(b) + self.line_len(b), text });
        }
        let mark = |s: &Selection, p: Pos| {
            // The block of the selection, also when it ends at the start of the line below the block.
            let i = blocks.partition_point(|b| b.1 < s.start().line);
            let at = self.offset(p);
            match went.get(i).copied().flatten() {
                Some((edit, by)) => Mark::In(edit, at - self.line_start(blocks[i].0) + by),
                None => Mark::At(at, false),
            }
        };
        let marks = self.selections.iter().map(|s| (mark(s, s.anchor), mark(s, s.head))).collect();
        self.commit(edits, marks, None);
    }

    /// Copies the lines with a cursor below themselves, and the cursors stay in the upper ones.
    pub fn duplicate_lines_up(&mut self) {
        let mut edits = Vec::new();
        for (first, last) in self.line_blocks() {
            let at = self.line_start(last) + self.line(last).len();
            edits.push(Edit { range: at..at, text: "\n".to_string() + &self.lines_text(first, last) });
        }
        let marks = self.selections.iter().map(|s| (Mark::At(self.offset(s.anchor), false), Mark::At(self.offset(s.head), false))).collect();
        self.commit(edits, marks, None);
    }

    /// Copies the lines with a cursor below themselves. The cursors go to the copy.
    pub fn duplicate_lines(&mut self) {
        let mut edits = Vec::new();
        for (first, last) in self.line_blocks() {
            let at = self.line_start(first);
            edits.push(Edit { range: at..at, text: self.lines_text(first, last) + "\n" });
        }
        let marks = self
            .selections
            .iter()
            .map(|s| (Mark::At(self.offset(s.anchor), true), Mark::At(self.offset(s.head), true)))
            .collect();
        self.commit(edits, marks, None);
    }

    /// Deletes the lines with a cursor. The cursor keeps its column on the line that comes up.
    pub fn delete_lines(&mut self) {
        let (spans, marks) = self.whole_lines();
        self.delete_spans(spans, marks, None);
    }

    fn whole_lines(&self) -> (Vec<Range<usize>>, Vec<(Mark, Mark)>) {
        let blocks = self.line_blocks();
        let span = |&(first, last): &(usize, usize)| {
            if last + 1 < self.line_count() {
                return self.line_start(first)..self.line_start(last + 1);
            }
            // The last line has no line end of its own, so the one before it goes.
            self.line_start(first).saturating_sub(1)..self.rope.len_bytes()
        };
        let marks = self.selections.iter().map(|s| {
            let i = blocks.partition_point(|b| b.1 < s.start().line);
            let (first, last) = blocks.get(i).copied().unwrap_or_default();
            let to = if last + 1 < self.line_count() { last + 1 } else { first.saturating_sub(1) };
            let mark = Mark::At(self.offset(Pos::new(to, s.head.col)), false);
            (mark, mark)
        });
        (blocks.iter().map(span).collect(), marks.collect())
    }

    /// Deletes what it returns. With nothing selected that is the whole line.
    pub fn cut(&mut self) -> String {
        let text = self.copy();
        if self.selections.iter().all(Selection::is_empty) {
            self.delete_lines();
        } else {
            let marks = self.follow();
            let spans = self.selections.iter().map(|s| self.offset(s.start())..self.offset(s.end())).collect();
            self.delete_spans(spans, marks, None);
        }
        text
    }

    /// The selected text, one line per selection. With nothing selected it is the whole line of each cursor.
    pub fn copy(&mut self) -> String {
        let whole_line = self.selections.iter().all(Selection::is_empty);
        let pieces: Vec<String> = if whole_line {
            self.line_blocks().iter().flat_map(|&(a, b)| a..=b).map(|l| self.line(l).into_owned() + "\n").collect()
        } else {
            self.selections.iter().filter(|s| !s.is_empty()).map(|s| self.text_in(s.range())).collect()
        };
        let text = pieces.join(if whole_line { "" } else { "\n" });
        self.clip = Some(Clip { text: text.clone(), pieces, whole_line });
        text
    }

    /// What the last copy or cut in this buffer took.
    pub fn clip(&self) -> Option<&Clip> {
        self.clip.as_ref()
    }

    /// Takes over a copy made in another buffer, so that [`Buffer::paste`] knows how it was made.
    pub fn set_clip(&mut self, clip: Option<Clip>) {
        self.clip = clip;
    }

    /// Pastes over what is selected. Text that was copied as a whole line goes in above the line of the cursor. When
    /// there is one piece or one line for each cursor, each cursor gets its own.
    pub fn paste(&mut self, text: &str) {
        let text = to_lf(text);
        let clip = self.clip.as_ref().filter(|c| c.text == text);
        let n = self.selections.len();
        let pieces: Option<Vec<String>> = match clip {
            Some(c) if c.pieces.len() == n => Some(c.pieces.clone()),
            Some(_) => None,
            None if n > 1 => {
                let lines: Vec<_> = text.strip_suffix('\n').unwrap_or(&text).split('\n').map(str::to_string).collect();
                (lines.len() == n).then_some(lines)
            }
            None => None,
        };
        let whole_line = clip.is_some_and(|c| c.whole_line) && self.selections.iter().all(Selection::is_empty);
        let (mut edits, mut marks) = (Vec::new(), Vec::new());
        for (i, s) in self.selections.iter().enumerate() {
            let text = pieces.as_ref().map_or_else(|| text.to_string(), |p| p[i].clone());
            let (a, b) = (self.offset(s.start()), self.offset(s.end()));
            if whole_line {
                let at = self.line_start(s.head.line);
                marks.push((Mark::At(a, true), Mark::At(a, true)));
                edits.push(Edit { range: at..at, text });
            } else {
                let end = Mark::In(edits.len(), text.len());
                marks.push((end, end));
                edits.push(Edit { range: a..b, text });
            }
        }
        self.commit(edits, marks, None);
    }

    /// Puts text in the place of a range. The cursors stay with the text around them.
    pub fn replace(&mut self, range: Range<Pos>, text: &str) {
        self.apply_edits(vec![(range, text.to_string())]);
    }

    /// Applies edits that all speak about the text as it is now, such as those of a language server, as one undo step.
    /// False when two of them overlap, and then nothing changes.
    pub fn apply_edits(&mut self, edits: Vec<(Range<Pos>, String)>) -> bool {
        let mut edits: Vec<Edit> = edits
            .into_iter()
            .map(|(r, text)| {
                let (a, b) = (self.offset(r.start), self.offset(r.end));
                Edit { range: a.min(b)..a.max(b), text: to_lf(&text).into_owned() }
            })
            .collect();
        // The order is stable, so two inserts at one place keep the order they came in.
        edits.sort_by_key(|e| (e.range.start, e.range.end));
        if edits.windows(2).any(|w| w[1].range.start < w[0].range.end) {
            return false;
        }
        for e in &mut edits {
            self.trim_edit(e);
        }
        let marks = self.follow();
        self.commit(edits, marks, None);
        true
    }

    /// Leaves out the text that stays the same at both ends. A formatter that sends the whole file back then moves
    /// no cursor outside the part it changed.
    fn trim_edit(&self, e: &mut Edit) {
        let old = self.slice(e.range.clone());
        let same = old.bytes().zip(e.text.bytes()).take_while(|(a, b)| a == b).count();
        let head = floor_char(&old, floor_char(&e.text, same));
        let (old, new) = (&old[head..], &e.text[head..]);
        let mut tail = old.bytes().rev().zip(new.bytes().rev()).take_while(|(a, b)| a == b).count();
        while !old.is_char_boundary(old.len() - tail) || !new.is_char_boundary(new.len() - tail) {
            tail -= 1;
        }
        let new = new[..new.len() - tail].to_string();
        e.range = e.range.start + head..e.range.end - tail;
        e.text = new;
    }

    /// The file changed on disk: takes the new text as one undo step and counts it as saved.
    pub fn reload(&mut self, text: &str) {
        let fresh = Buffer::new(text);
        let stepped = self.put(&fresh);
        self.take_format(&fresh, stepped);
        self.mark_saved();
    }

    /// Text that was typed and never saved: one undo step, and still not saved.
    pub fn bring_back(&mut self, text: &str) {
        let fresh = Buffer::new(text);
        self.put(&fresh);
        // The line ends of the draft are the ones the person had. A draft of one line has none to go by.
        if fresh.line_count() > 1 {
            self.set_crlf(fresh.is_crlf());
        }
    }

    /// Takes the text of another buffer. True when that changed anything, which made one undo step.
    fn put(&mut self, fresh: &Buffer) -> bool {
        // Not through `replace`: it would take CR LF for a line end a second time, and a CR that stands before a
        // line end in the file would be gone.
        let mut edit = Edit { range: 0..self.rope.len_bytes(), text: fresh.text_lf() };
        self.trim_edit(&mut edit);
        let marks = self.follow();
        let version = self.version();
        self.commit(vec![edit], marks, None);
        self.version() != version
    }

    /// Removes spaces and tabs at the ends of lines. For use before a save. In Markdown two of them mean a line break.
    pub fn trim_trailing_space(&mut self) {
        let mut edits = Vec::new();
        let mut start = 0;
        for line in self.text_lf().split('\n') {
            let kept = line.trim_end_matches([' ', '\t']).len();
            if kept < line.len() {
                edits.push(Edit { range: start + kept..start + line.len(), text: String::new() });
            }
            start += line.len() + 1;
        }
        if !edits.is_empty() {
            let marks = self.follow();
            self.commit(edits, marks, None);
        }
    }

    /// Adds a line end at the end of the file when it has none. An empty file stays empty.
    pub fn ensure_final_newline(&mut self) {
        let end = self.rope.len_bytes();
        if end == 0 || self.ends_with_newline() {
            return;
        }
        // A cursor at the very end stays on its line.
        let marks = self
            .selections
            .iter()
            .map(|s| (Mark::At(self.offset(s.anchor), false), Mark::At(self.offset(s.head), false)))
            .collect();
        self.commit(vec![Edit { range: end..end, text: "\n".into() }], marks, None);
    }

    fn lines_text(&self, first: usize, last: usize) -> String {
        self.slice(self.line_start(first)..self.line_start(last) + self.line_len(last)).into_owned()
    }

    /// The groups of lines that have a cursor or a selection, first and last line. A selection that ends at the very
    /// start of a line does not count that line.
    fn line_blocks(&self) -> Vec<(usize, usize)> {
        let mut blocks: Vec<(usize, usize)> = Vec::new();
        for s in &self.selections {
            let (a, b) = (s.start(), s.end());
            let last = if b.col == 0 && b.line > a.line { b.line - 1 } else { b.line };
            match blocks.last_mut() {
                Some(block) if a.line <= block.1 + 1 => block.1 = block.1.max(last),
                _ => blocks.push((a.line, last)),
            }
        }
        blocks
    }

    fn selected_lines(&self) -> impl Iterator<Item = usize> {
        self.line_blocks().into_iter().flat_map(|(a, b)| a..=b)
    }
}

/// Whether a line ends with a symbol, or with a word that is not just the end of a longer one.
fn ends_with_word(line: &str, word: &str) -> bool {
    line.strip_suffix(word).is_some_and(|rest| {
        !word.starts_with(is_word) || !rest.ends_with(is_word)
    })
}

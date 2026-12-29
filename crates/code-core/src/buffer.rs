use crate::{Indent, Language, Pos, Selection};
use ropey::Rope;
use std::borrow::Cow;
use std::ops::Range;

/// One open file: its text, its cursors and its history.
///
/// Inside, every line ends with LF and there is no byte order mark. [`Buffer::text`] puts back what the file had.
/// Every function that takes a [`Pos`] first moves it to the nearest real place, so a stale one cannot panic.
pub struct Buffer {
    pub(crate) rope: Rope,
    pub indent: Indent,
    /// Closes brackets and quotes as they are typed.
    pub auto_close: bool,
    /// The pairs `auto_close` uses. [`Buffer::set_language`] sets them.
    pub auto_pairs: Vec<(char, char)>,
    /// A line that ends with one of these gets one more indent after Enter, such as `:` in Python.
    pub indent_after: Vec<String>,
    crlf: bool,
    mixed: bool,
    bom: bool,
    version: u64,
    pub(crate) selections: Vec<Selection>,
    /// The column that up and down aim for, one per selection.
    pub(crate) goals: Vec<Option<usize>>,
    pub(crate) primary: usize,
    pub(crate) newest: usize,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Names the text as it is now. Undo goes back to an older name, so undoing to the saved text is clean again.
    state: u64,
    saved: u64,
    last_state: u64,
    group: Option<Group>,
    /// Closing characters this buffer typed itself. Only these are typed over or removed with their opener.
    pub(crate) pairs: Vec<Pair>,
    pub(crate) clip: Option<Clip>,
    /// The word [`Buffer::add_next_occurrence`] picked itself, so it looks for whole words only.
    pub(crate) picked_word: Option<String>,
}

/// What was copied, with more than the system clipboard keeps. Hand it to another buffer with
/// [`Buffer::set_clip`] so that a line copied in one file still pastes as a line in another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    pub text: String,
    /// One per cursor.
    pub pieces: Vec<String>,
    pub whole_line: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Pair {
    pub open: usize,
    pub close: usize,
}

/// Which edits join the one before them in a single undo step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    Typing { space: bool },
    Backspace,
    Delete,
}

impl Group {
    /// Typing starts a new step at each word, so undo takes back a word and not a whole paragraph.
    fn joins(self, before: Group) -> bool {
        match (before, self) {
            (Group::Typing { space: was }, Group::Typing { space }) => space || !was,
            (a, b) => a == b,
        }
    }
}

struct Step {
    /// In the order they were made. Byte offsets in the text at that moment.
    changes: Vec<Change>,
    before: Cursors,
    after: Cursors,
    from: u64,
    to: u64,
    /// Line ends and byte order mark before and after, for the step that took over a file from disk.
    format: Option<[(bool, bool); 2]>,
}

struct Change {
    at: usize,
    old: String,
    new: String,
}

#[derive(Clone)]
struct Cursors {
    selections: Vec<Selection>,
    primary: usize,
    newest: usize,
}

#[derive(Debug)]
pub(crate) struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

/// Where a cursor goes after an edit.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Mark {
    /// This far into the new text of edit number `.0`.
    In(usize, usize),
    /// Follows this old offset. When text is inserted right there, `after` says to go behind it.
    At(usize, bool),
}

/// Edits sorted by place that do not overlap, with how far each one moves the text behind it.
struct Plan {
    edits: Vec<Edit>,
    starts: Vec<usize>,
    /// New length minus old length, summed over the edits before this one. One longer than `edits`.
    shift: Vec<isize>,
}

impl Plan {
    fn new(edits: Vec<Edit>) -> Self {
        let (mut sum, mut starts, mut shift) = (0isize, Vec::with_capacity(edits.len()), vec![0]);
        for e in &edits {
            starts.push(e.range.start.wrapping_add_signed(sum));
            sum += e.text.len() as isize - e.range.len() as isize;
            shift.push(sum);
        }
        Plan { edits, starts, shift }
    }

    fn resolve(&self, mark: Mark) -> usize {
        let (off, after) = match mark {
            Mark::In(i, n) => return self.starts[i] + n,
            Mark::At(off, after) => (off, after),
        };
        let mut i = self.edits.partition_point(|e| e.range.end < off);
        let mut out = off.wrapping_add_signed(self.shift[i]);
        while let Some(e) = self.edits.get(i).filter(|e| e.range.start <= off) {
            let start = self.starts[i];
            if e.range.is_empty() {
                if !after {
                    return start;
                }
                out = start + e.text.len();
            } else if off == e.range.start {
                return start;
            } else if off == e.range.end {
                out = start + e.text.len();
            } else {
                return start + floor_char(&e.text, off - e.range.start);
            }
            i += 1;
        }
        out
    }
}

pub(crate) fn floor_char(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The line ends of this crate, whatever the text came with.
pub(crate) fn to_lf(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") { Cow::Owned(text.replace("\r\n", "\n")) } else { Cow::Borrowed(text) }
}

const PAIRS: [(char, char); 6] = [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('\'', '\''), ('`', '`')];

impl Default for Buffer {
    fn default() -> Self {
        Buffer::new("")
    }
}

impl Buffer {
    pub fn new(text: &str) -> Self {
        let (bom, text) = match text.strip_prefix('\u{feff}') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let pairs = text.matches("\r\n").count();
        let alone = text.bytes().filter(|&b| b == b'\n').count() - pairs;
        Buffer {
            rope: Rope::from_str(&to_lf(text)),
            indent: Indent::detect(text).unwrap_or_default(),
            auto_close: true,
            auto_pairs: PAIRS.to_vec(),
            indent_after: Vec::new(),
            crlf: pairs > alone,
            mixed: pairs > 0 && alone > 0,
            bom,
            version: 0,
            selections: vec![Selection::default()],
            goals: vec![None],
            primary: 0,
            newest: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            state: 0,
            saved: 0,
            last_state: 0,
            group: None,
            pairs: Vec::new(),
            clip: None,
            picked_word: None,
        }
    }

    /// Takes the bracket pairs and indent words of a language. Go and Makefile also get tabs, unless the text
    /// already shows another indent.
    pub fn set_language(&mut self, language: Language) {
        self.auto_pairs = language.auto_pairs().to_vec();
        self.indent_after = language.indent_after().iter().map(|s| s.to_string()).collect();
        if language.wants_tabs() && Indent::detect(&self.text_lf()).is_none() {
            self.indent.tabs = true;
        }
    }

    /// The text to write to disk: with the file's own line ends and byte order mark.
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.rope.len_bytes() + if self.crlf { self.line_count() } else { 0 } + 3);
        if self.bom {
            out.push('\u{feff}');
        }
        for chunk in self.rope.chunks() {
            if self.crlf { out.push_str(&chunk.replace('\n', "\r\n")) } else { out.push_str(chunk) }
        }
        out
    }

    /// The text as the buffer holds it, with LF line ends. Use it for highlighting and for language servers.
    pub fn text_lf(&self) -> String {
        self.rope.to_string()
    }

    /// Lines as an editor counts them: `"a\n"` has two, the second one empty.
    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    /// A line without its line end. Empty when there is no such line.
    pub fn line(&self, ix: usize) -> Cow<'_, str> {
        if ix >= self.line_count() {
            return Cow::Borrowed("");
        }
        let start = self.line_start(ix);
        self.slice(start..start + self.line_len(ix))
    }

    /// The length of a line in bytes, without its line end.
    pub fn line_len(&self, ix: usize) -> usize {
        if ix >= self.line_count() {
            return 0;
        }
        self.line_start(ix + 1) - self.line_start(ix) - (ix + 1 < self.line_count()) as usize
    }

    /// Text between two places, with LF line ends.
    pub fn text_in(&self, range: Range<Pos>) -> String {
        let (a, b) = (self.offset(range.start), self.offset(range.end));
        self.slice(a.min(b)..a.max(b)).into_owned()
    }

    /// A number that changes on each edit, undo and redo.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Whether the text differs from the saved one. Undoing back to the saved text makes it clean again.
    pub fn is_dirty(&self) -> bool {
        self.state != self.saved
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.state;
        self.mixed = false;
        self.group = None;
    }

    pub fn is_crlf(&self) -> bool {
        self.crlf
    }

    /// Changes the line ends that [`Buffer::text`] writes. It counts as an edit, but undo does not take it back.
    pub fn set_crlf(&mut self, crlf: bool) {
        if self.crlf != crlf {
            self.crlf = crlf;
            self.version += 1;
            self.group = None;
            // No state in the history has this text on disk any more.
            self.saved = u64::MAX;
        }
    }

    /// `stepped` says that the last undo step brought the text of `from`. Undo of that step then also brings back
    /// how the old file was written.
    pub(crate) fn take_format(&mut self, from: &Buffer, stepped: bool) {
        let (was, now) = ((self.crlf, self.bom), (from.crlf, from.bom));
        (self.crlf, self.mixed, self.bom) = (from.crlf, from.mixed, from.bom);
        if let Some(step) = self.undo.last_mut().filter(|_| stepped && was != now) {
            step.format = Some([was, now]);
        }
    }

    /// Whether the file had both LF and CRLF. Saving it writes the more common one everywhere, so tell the user.
    pub fn had_mixed_line_ends(&self) -> bool {
        self.mixed
    }

    pub fn has_bom(&self) -> bool {
        self.bom
    }

    pub fn ends_with_newline(&self) -> bool {
        self.rope.len_bytes() > 0 && self.rope.byte(self.rope.len_bytes() - 1) == b'\n'
    }

    /// The nearest real place: an existing line, a column inside it and on a char boundary.
    pub fn clip_pos(&self, pos: Pos) -> Pos {
        if pos.line >= self.line_count() {
            return self.end_pos();
        }
        let start = self.line_start(pos.line);
        let col = pos.col.min(self.line_len(pos.line));
        Pos::new(pos.line, self.floor(start + col) - start)
    }

    pub fn end_pos(&self) -> Pos {
        let line = self.line_count() - 1;
        Pos::new(line, self.line_len(line))
    }

    // Offsets for input methods and language servers.

    /// UTF-16 units from the start of the text. A line end counts as one, also in a CRLF file.
    pub fn pos_to_utf16(&self, pos: Pos) -> usize {
        self.rope.char_to_utf16_cu(self.rope.byte_to_char(self.offset(pos)))
    }

    /// The way back. Past the end gives the end, and the middle of a pair gives the char it belongs to.
    pub fn utf16_to_pos(&self, offset: usize) -> Pos {
        let ch = self.rope.utf16_cu_to_char(offset.min(self.rope.len_utf16_cu()));
        self.pos_at(self.rope.char_to_byte(ch))
    }

    /// Line and column in UTF-16 units, as language servers count them.
    pub fn pos_to_utf16_col(&self, pos: Pos) -> (usize, usize) {
        let pos = self.clip_pos(pos);
        (pos.line, self.pos_to_utf16(pos) - self.pos_to_utf16(Pos::new(pos.line, 0)))
    }

    /// The way back. A column past the end of the line gives the end of that line.
    pub fn utf16_col_to_pos(&self, line: usize, col: usize) -> Pos {
        if line >= self.line_count() {
            return self.end_pos();
        }
        let end = Pos::new(line, self.line_len(line));
        self.utf16_to_pos(self.pos_to_utf16(Pos::new(line, 0)).saturating_add(col)).min(end)
    }

    /// The bracket that pairs with the one at `pos`, or else with the one just before it.
    /// It counts brackets of the same kind only, and it also counts those in strings and comments.
    pub fn matching_bracket(&self, pos: Pos) -> Option<Pos> {
        let at = self.offset(pos);
        self.match_at(at).or_else(|| self.match_at(at.checked_sub(1)?)).map(|off| self.pos_at(off))
    }

    fn match_at(&self, at: usize) -> Option<usize> {
        let byte = self.rope.get_byte(at)?;
        let (other, forward) = match byte {
            b'(' => (b')', true),
            b'[' => (b']', true),
            b'{' => (b'}', true),
            b')' => (b'(', false),
            b']' => (b'[', false),
            b'}' => (b'{', false),
            _ => return None,
        };
        let bytes = self.rope.bytes_at(if forward { at } else { at + 1 });
        let bytes: &mut dyn Iterator<Item = u8> = &mut if forward { bytes } else { bytes.reversed() };
        let mut depth = 0usize;
        for (n, b) in bytes.enumerate() {
            if b == byte {
                depth += 1;
            } else if b == other {
                depth -= 1;
                if depth == 0 {
                    return Some(if forward { at + n } else { at - n });
                }
            }
        }
        None
    }

    // Byte offsets. All of these take places that exist.

    pub(crate) fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_byte(line.min(self.rope.len_lines()))
    }

    pub(crate) fn offset(&self, pos: Pos) -> usize {
        let pos = self.clip_pos(pos);
        self.line_start(pos.line) + pos.col
    }

    pub(crate) fn pos_at(&self, offset: usize) -> Pos {
        let offset = self.floor(offset.min(self.rope.len_bytes()));
        let line = self.rope.byte_to_line(offset);
        Pos::new(line, offset - self.line_start(line))
    }

    pub(crate) fn floor(&self, offset: usize) -> usize {
        self.rope.char_to_byte(self.rope.byte_to_char(offset))
    }

    pub(crate) fn slice(&self, range: Range<usize>) -> Cow<'_, str> {
        self.rope.byte_slice(range).into()
    }

    pub(crate) fn char_after(&self, offset: usize) -> Option<char> {
        self.rope.get_char(self.rope.byte_to_char(offset))
    }

    pub(crate) fn char_before(&self, offset: usize) -> Option<char> {
        self.rope.get_char(self.rope.byte_to_char(offset).checked_sub(1)?)
    }

    // Edits and history.

    /// Makes all edits at once, as one undo step or as part of the last one. `edits` are sorted and do not overlap.
    /// `marks` has the new anchor and head for every selection.
    pub(crate) fn commit(&mut self, edits: Vec<Edit>, marks: Vec<(Mark, Mark)>, group: Option<Group>) {
        debug_assert!(edits.windows(2).all(|w| w[0].range.end <= w[1].range.start));
        let before = self.cursors();
        let plan = Plan::new(edits);
        let pairs = std::mem::take(&mut self.pairs);
        let mut changes = Vec::new();
        // From the last to the first, so that the places of the others stay right.
        for e in plan.edits.iter().rev() {
            let old = self.slice(e.range.clone()).into_owned();
            if old != e.text {
                self.splice(e.range.start, old.len(), &e.text);
                changes.push(Change { at: e.range.start, old, new: e.text.clone() });
            }
        }
        let gone = |off: usize| {
            let i = plan.edits.partition_point(|e| e.range.end <= off);
            plan.edits.get(i).is_some_and(|e| e.range.start <= off && !e.range.is_empty())
        };
        self.pairs = pairs
            .into_iter()
            .filter(|p| !gone(p.open) && !gone(p.close))
            .map(|p| Pair {
                open: plan.resolve(Mark::At(p.open, true)),
                close: plan.resolve(Mark::At(p.close, true)),
            })
            .collect();
        let selections = marks
            .iter()
            .map(|&(a, h)| Selection::new(self.pos_at(plan.resolve(a)), self.pos_at(plan.resolve(h))))
            .collect();
        let goals = vec![None; marks.len()];
        self.place(selections, goals, self.primary, self.newest);
        let joins = matches!((self.group, group), (Some(a), Some(b)) if b.joins(a));
        if changes.is_empty() {
            // Stepping over a typed bracket changes no text, but redo must still end behind it.
            let after = self.cursors();
            if let Some(step) = self.undo.last_mut().filter(|_| joins) {
                step.after = after;
            }
            return;
        }

        let from = self.state;
        self.last_state += 1;
        self.state = self.last_state;
        self.version += 1;
        self.redo.clear();
        self.group = group;
        let after = self.cursors();
        match self.undo.last_mut().filter(|_| joins) {
            Some(step) => {
                step.changes.append(&mut changes);
                step.after = after;
                step.to = self.state;
            }
            None => self.undo.push(Step { changes, before, after, from, to: self.state, format: None }),
        }
    }

    fn splice(&mut self, at: usize, old_len: usize, new: &str) {
        let start = self.rope.byte_to_char(at);
        let end = self.rope.byte_to_char(at + old_len);
        if start != end {
            self.rope.remove(start..end);
        }
        if !new.is_empty() {
            self.rope.insert(start, new);
        }
    }

    fn cursors(&self) -> Cursors {
        Cursors { selections: self.selections.clone(), primary: self.primary, newest: self.newest }
    }

    /// Takes back the last step. False when there is nothing to take back.
    pub fn undo(&mut self) -> bool {
        let Some(step) = self.undo.pop() else { return false };
        for c in step.changes.iter().rev() {
            self.splice(c.at, c.new.len(), &c.old);
        }
        if let Some([was, _]) = step.format {
            (self.crlf, self.bom) = was;
        }
        self.travel(step.before.clone(), step.from);
        self.redo.push(step);
        true
    }

    /// Makes the last undone step again. False when there is none.
    pub fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else { return false };
        for c in &step.changes {
            self.splice(c.at, c.old.len(), &c.new);
        }
        if let Some([_, now]) = step.format {
            (self.crlf, self.bom) = now;
        }
        self.travel(step.after.clone(), step.to);
        self.undo.push(step);
        true
    }

    fn travel(&mut self, cursors: Cursors, state: u64) {
        self.goals = vec![None; cursors.selections.len()];
        self.selections = cursors.selections;
        self.primary = cursors.primary;
        self.newest = cursors.newest;
        self.state = state;
        self.version += 1;
        self.group = None;
        self.pairs.clear();
    }

    /// Ends the current undo step, so that the next typed character starts a new one.
    pub(crate) fn end_group(&mut self) {
        self.group = None;
    }
}

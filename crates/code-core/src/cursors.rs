use crate::{Buffer, Pos, Selection};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    /// The first character that is not a space, and from there column 0.
    LineStart,
    LineEnd,
    FileStart,
    FileEnd,
    /// Up by this many lines.
    PageUp(usize),
    PageDown(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Other,
}

pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if is_word(c) {
        Class::Word
    } else {
        Class::Other
    }
}

/// An accent, a joiner or another mark that is drawn as part of the character before it, so it is part of its word.
fn is_mark(c: char) -> bool {
    !c.is_ascii() && !is_word(c) && !c.is_whitespace() && ['a', c].iter().collect::<String>().graphemes(true).nth(1).is_none()
}

/// How far to look around a place for the edges of a grapheme. Longer clusters are cut, which no real text has,
/// and a line of 10 MB stays quick.
const WINDOW: usize = 256;

impl Buffer {
    /// Sorted by place, and they never touch. There is always at least one.
    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }

    /// The first cursor the user placed, which [`Buffer::clear_extra`] keeps.
    pub fn primary(&self) -> Selection {
        self.selections[self.primary]
    }

    /// The cursor added last. Scroll to this one.
    pub fn newest(&self) -> Selection {
        self.selections[self.newest]
    }

    pub fn set_cursor(&mut self, pos: Pos) {
        self.set_selection(Selection::cursor(pos));
    }

    /// Drops all other cursors.
    pub fn set_selection(&mut self, selection: Selection) {
        self.picked_word = None;
        let one = self.clip_selection(selection);
        self.moved(vec![one], vec![None], 0, 0);
    }

    /// For dragging a window over many places, or for restoring saved cursors. The last one is the newest.
    pub fn set_selections(&mut self, selections: &[Selection]) {
        if selections.is_empty() {
            return;
        }
        self.picked_word = None;
        let all: Vec<_> = selections.iter().map(|&s| self.clip_selection(s)).collect();
        let n = all.len();
        self.moved(all, vec![None; n], 0, n - 1);
    }

    /// Moves the head of the newest selection, as shift-click and dragging do.
    pub fn extend_to(&mut self, pos: Pos) {
        let head = self.clip_pos(pos);
        let (mut all, mut goals) = (self.selections.clone(), self.goals.clone());
        all[self.newest].head = head;
        goals[self.newest] = None;
        self.moved(all, goals, self.primary, self.newest);
    }

    pub fn add_cursor(&mut self, pos: Pos) {
        self.add_selection(Selection::cursor(pos));
    }

    pub fn add_selection(&mut self, selection: Selection) {
        let one = self.clip_selection(selection);
        let (mut all, mut goals) = (self.selections.clone(), self.goals.clone());
        all.push(one);
        goals.push(None);
        let newest = all.len() - 1;
        self.moved(all, goals, self.primary, newest);
    }

    /// Back to one cursor: the first one.
    pub fn clear_extra(&mut self) {
        let one = self.primary();
        self.moved(vec![one], vec![None], 0, 0);
    }

    pub fn select_all(&mut self) {
        self.set_selection(Selection::new(Pos::default(), self.end_pos()));
    }

    /// Grows every selection to whole lines. Again, and it takes the next line too.
    pub fn select_line(&mut self) {
        let all: Vec<_> = self
            .selections
            .iter()
            .map(|s| {
                let next = s.end().line + 1;
                let end = if next < self.line_count() { Pos::new(next, 0) } else { self.end_pos() };
                Selection::new(Pos::new(s.start().line, 0), end)
            })
            .collect();
        self.moved_all(all);
    }

    /// The word at a place, as double-click selects it. A run of spaces or of symbols counts as one too.
    pub fn select_word_at(&mut self, pos: Pos) {
        let word = self.word_at(pos);
        self.set_selection(word);
    }

    fn word_at(&self, pos: Pos) -> Selection {
        let at = self.offset(self.on_grapheme(self.clip_pos(pos)));
        let base = self.rope.chars_at(self.rope.byte_to_char(at)).reversed().find(|&c| !is_mark(c));
        let near = [self.char_after(at), base].map(|c| c.filter(|&c| c != '\n'));
        // Between a word and something else the word wins, on either side.
        let Some(kind) = near
            .iter()
            .flatten()
            .map(|&c| class(c))
            .max_by_key(|&c| (c == Class::Word) as u8 * 2 + (Some(c) == near[0].map(class)) as u8)
        else {
            return Selection::cursor(self.clip_pos(pos));
        };
        let same = |c: &char| *c != '\n' && (class(*c) == kind || is_mark(*c));
        let ch = self.rope.byte_to_char(at);
        let after: usize = self.rope.chars_at(ch).take_while(same).map(char::len_utf8).sum();
        let before: usize = self.rope.chars_at(ch).reversed().take_while(same).map(char::len_utf8).sum();
        Selection::new(self.pos_at(at - before), self.pos_at(at + after))
    }

    /// Selects the word under the cursor, and after that adds the next place with the same text, around the end of
    /// the file too. It does nothing once every one is selected.
    pub fn add_next_occurrence(&mut self) {
        if self.selections.iter().any(Selection::is_empty) {
            let all: Vec<_> =
                self.selections.iter().map(|s| if s.is_empty() { self.word_at(s.head) } else { *s }).collect();
            self.moved_all(all);
            self.picked_word = Some(self.text_in(self.newest().range())).filter(|w| !w.is_empty());
            return;
        }
        let needle = self.text_in(self.newest().range());
        let whole = self.picked_word.as_ref() == Some(&needle);
        let text = self.text_lf();
        let from = self.offset(self.newest().end());
        let taken: Vec<_> =
            self.selections.iter().map(|s| (self.offset(s.start()), self.offset(s.end()))).collect();
        let free = |&at: &usize| {
            let end = at + needle.len();
            let i = taken.partition_point(|t| t.1 <= at);
            let clear = taken.get(i).is_none_or(|t| t.0 >= end);
            let edge = |c: Option<char>| !whole || !c.is_some_and(is_word);
            clear && edge(text[..at].chars().next_back()) && edge(text[end..].chars().next())
        };
        let behind = text[from..].match_indices(&needle).map(|m| from + m.0);
        let around = text.match_indices(&needle).map(|m| m.0).take_while(|&at| at < from);
        if let Some(at) = behind.chain(around).find(free) {
            self.add_selection(Selection::new(self.pos_at(at), self.pos_at(at + needle.len())));
        }
    }

    /// Selects every place with the text that is selected, or with the word under the cursor. A word counts only as a whole one.
    pub fn select_every_occurrence(&mut self) {
        let one = self.newest();
        let (one, whole) = if one.is_empty() { (self.word_at(one.head), true) } else { (one, false) };
        let needle = self.text_in(one.range());
        if needle.is_empty() {
            return;
        }
        let whole = whole || self.picked_word.as_ref() == Some(&needle);
        let text = self.text_lf();
        let edge = |c: Option<char>| !whole || !c.is_some_and(is_word);
        let all: Vec<_> = text
            .match_indices(&needle)
            .map(|m| (m.0, m.0 + needle.len()))
            .filter(|&(a, b)| edge(text[..a].chars().next_back()) && edge(text[b..].chars().next()))
            .map(|(a, b)| Selection::new(self.pos_at(a), self.pos_at(b)))
            .collect();
        self.set_selections(&all);
    }

    pub fn move_cursors(&mut self, motion: Motion, extend: bool) {
        let (mut all, mut goals) = (Vec::new(), Vec::new());
        for (s, goal) in self.selections.iter().zip(&self.goals) {
            let (head, goal) = self.moved_head(*s, *goal, motion, extend);
            all.push(Selection { anchor: if extend { s.anchor } else { head }, head });
            goals.push(goal);
        }
        self.moved(all, goals, self.primary, self.newest);
    }

    fn moved_head(&self, s: Selection, goal: Option<usize>, motion: Motion, extend: bool) -> (Pos, Option<usize>) {
        // Without shift, an arrow key first drops the selection to one of its ends.
        let leaves = !extend && !s.is_empty();
        let up = |n: usize| {
            let from = if leaves { s.start() } else { s.head };
            let goal = goal.unwrap_or_else(|| self.visual_col(from));
            let to = if from.line == 0 { Pos::default() } else { self.at_visual(from.line.saturating_sub(n), goal) };
            (to, Some(goal))
        };
        let down = |n: usize| {
            let from = if leaves { s.end() } else { s.head };
            let goal = goal.unwrap_or_else(|| self.visual_col(from));
            let last = self.line_count() - 1;
            let to = if from.line == last { self.end_pos() } else { self.at_visual(from.line.saturating_add(n).min(last), goal) };
            (to, Some(goal))
        };
        let to = match motion {
            Motion::Up => return up(1),
            Motion::Down => return down(1),
            Motion::PageUp(n) => return up(n.max(1)),
            Motion::PageDown(n) => return down(n.max(1)),
            Motion::Left if leaves => s.start(),
            Motion::Right if leaves => s.end(),
            Motion::Left => self.grapheme_before(s.head),
            Motion::Right => self.grapheme_after(s.head),
            Motion::WordLeft => self.word_before(s.head),
            Motion::WordRight => self.word_after(s.head),
            Motion::LineStart => {
                let first = self.lead(s.head.line);
                Pos::new(s.head.line, if s.head.col == first { 0 } else { first })
            }
            Motion::LineEnd => Pos::new(s.head.line, self.line_len(s.head.line)),
            Motion::FileStart => Pos::default(),
            Motion::FileEnd => self.end_pos(),
        };
        (to, None)
    }

    /// How many bytes of spaces and tabs a line starts with.
    pub(crate) fn lead(&self, line: usize) -> usize {
        let start = self.rope.line_to_char(line.min(self.line_count()));
        self.rope.chars_at(start).take_while(|&c| c == ' ' || c == '\t').count()
    }

    pub(crate) fn grapheme_after(&self, p: Pos) -> Pos {
        let len = self.line_len(p.line);
        if p.col >= len {
            return if p.line + 1 < self.line_count() { Pos::new(p.line + 1, 0) } else { p };
        }
        let start = self.line_start(p.line);
        let lo = self.floor(start + p.col.saturating_sub(WINDOW)) - start;
        let hi = if p.col + WINDOW >= len { len } else { self.floor(start + p.col + WINDOW) - start };
        let text = self.slice(start + lo..start + hi);
        let next = GraphemeCursor::new(p.col - lo, text.len(), true).next_boundary(&text, 0);
        Pos::new(p.line, lo + next.ok().flatten().unwrap_or(text.len()))
    }

    pub(crate) fn grapheme_before(&self, p: Pos) -> Pos {
        if p.col == 0 {
            return match p.line.checked_sub(1) {
                Some(line) => Pos::new(line, self.line_len(line)),
                None => p,
            };
        }
        let start = self.line_start(p.line);
        let lo = self.floor(start + p.col.saturating_sub(WINDOW)) - start;
        let text = self.slice(start + lo..start + p.col);
        let before = GraphemeCursor::new(text.len(), text.len(), true).prev_boundary(&text, 0);
        Pos::new(p.line, lo + before.ok().flatten().unwrap_or(0))
    }

    /// The end of the word to the right. At the end of a line it only goes to the next line.
    pub(crate) fn word_after(&self, p: Pos) -> Pos {
        let mut left = self.line_len(p.line).saturating_sub(p.col);
        if left == 0 {
            return self.grapheme_after(p);
        }
        let at = self.offset(p);
        let mut chars = self.rope.chars_at(self.rope.byte_to_char(at)).take_while(|&c| c != '\n').peekable();
        let mut to = at;
        while let Some(c) = chars.next_if(|&c| class(c) == Class::Space) {
            to += c.len_utf8();
            left -= c.len_utf8();
        }
        if left > 0
            && let Some(kind) = chars.peek().map(|&c| class(c))
        {
            to += chars.take_while(|&c| class(c) == kind || is_mark(c)).map(char::len_utf8).sum::<usize>();
        }
        self.on_grapheme(self.pos_at(to))
    }

    /// The start of the word to the left. At the start of a line it only goes to the line before.
    pub(crate) fn word_before(&self, p: Pos) -> Pos {
        if p.col == 0 {
            return self.grapheme_before(p);
        }
        let at = self.offset(p);
        let mut chars =
            self.rope.chars_at(self.rope.byte_to_char(at)).reversed().take_while(|&c| c != '\n').peekable();
        let mut to = at;
        while let Some(c) = chars.next_if(|&c| class(c) == Class::Space) {
            to -= c.len_utf8();
        }
        while let Some(c) = chars.next_if(|&c| is_mark(c)) {
            to -= c.len_utf8();
        }
        if let Some(kind) = chars.peek().map(|&c| class(c)) {
            to -= chars.take_while(|&c| class(c) == kind || is_mark(c)).map(char::len_utf8).sum::<usize>();
        }
        // A step back and forth lands on the edge of the grapheme that holds this place.
        self.on_grapheme(self.pos_at(to))
    }

    /// A word can end inside a grapheme, such as a letter with a combining accent. Go to the end of it.
    fn on_grapheme(&self, p: Pos) -> Pos {
        if p.col == 0 || p.col >= self.line_len(p.line) {
            return p;
        }
        self.grapheme_after(self.grapheme_before(p)).max(p)
    }

    /// The column as drawn: a grapheme is one wide and a tab goes to the next stop.
    pub fn visual_col(&self, pos: Pos) -> usize {
        let pos = self.clip_pos(pos);
        let start = self.line_start(pos.line);
        let text = self.slice(start..start + pos.col);
        let tab = self.indent.width();
        if text.is_ascii() {
            return text.bytes().fold(0, |col, b| if b == b'\t' { col + tab - col % tab } else { col + 1 });
        }
        text.graphemes(true).fold(0, |col, g| if g == "\t" { col + tab - col % tab } else { col + 1 })
    }

    /// The place in a line that is drawn at this column, or the end of a shorter line.
    pub fn at_visual(&self, line: usize, goal: usize) -> Pos {
        let line = line.min(self.line_count() - 1);
        let tab = self.indent.width();
        let text = self.line(line);
        let mut col = 0;
        for (at, g) in text.grapheme_indices(true) {
            col += if g == "\t" { tab - col % tab } else { 1 };
            if col > goal {
                return Pos::new(line, at);
            }
        }
        Pos::new(line, text.len())
    }

    fn clip_selection(&self, s: Selection) -> Selection {
        Selection::new(self.clip_pos(s.anchor), self.clip_pos(s.head))
    }

    fn moved_all(&mut self, selections: Vec<Selection>) {
        let goals = vec![None; selections.len()];
        self.moved(selections, goals, self.primary, self.newest);
    }

    /// The user moved the cursors, so the next typed character starts a new undo step.
    fn moved(&mut self, selections: Vec<Selection>, goals: Vec<Option<usize>>, primary: usize, newest: usize) {
        self.end_group();
        self.place(selections, goals, primary, newest);
    }

    /// Sorts the selections, merges those that touch, and forgets typed pairs that no cursor is inside of.
    pub(crate) fn place(
        &mut self,
        selections: Vec<Selection>,
        goals: Vec<Option<usize>>,
        primary: usize,
        newest: usize,
    ) {
        let mut order: Vec<usize> = (0..selections.len()).collect();
        order.sort_by_key(|&i| (selections[i].start(), selections[i].end()));
        self.selections.clear();
        self.goals.clear();
        let mut went = vec![0; selections.len()];
        for i in order {
            let s = selections[i];
            match self.selections.last_mut() {
                Some(last) if s.start() <= last.end() => {
                    let lead = if last.is_empty() { s } else { *last };
                    let (start, end) = (last.start().min(s.start()), last.end().max(s.end()));
                    let backward = lead.head < lead.anchor;
                    *last = if backward { Selection::new(end, start) } else { Selection::new(start, end) };
                }
                _ => {
                    self.selections.push(s);
                    self.goals.push(goals[i]);
                }
            }
            went[i] = self.selections.len() - 1;
        }
        self.primary = went.get(primary).copied().unwrap_or(0);
        self.newest = went.get(newest).copied().unwrap_or(0);
        if !self.pairs.is_empty() {
            let heads: Vec<_> = self.selections.iter().map(|s| self.offset(s.head)).collect();
            self.pairs.retain(|p| {
                let i = heads.partition_point(|&h| h <= p.open);
                heads.get(i).is_some_and(|&h| h <= p.close)
            });
        }
    }
}

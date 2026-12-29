//! The code editor: draws a [`Buffer`] and turns keys and the mouse into its commands. The text rules
//! (cursors, undo, brackets, indents) live in `quarter-code`; colours are found off the main thread.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point,
    ScrollEvent, ShapedLine, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, div, fill, font,
    point, prelude::*, px, relative, size,
};
use quarter_lsp::{CompletionKind, Severity};
use quarter_code::syntax::{Highlighter, Language, Span, Symbol, TokenKind};
use quarter_code::{Buffer, FindQuery, Motion, Pos, Selection};
use quarter_shell::theme::Theme;

use quarter_kit::input::{Input, InputEvent};
use quarter_kit::{code_line, code_size};
use quarter_kit::{BarMark, BarState, Scrolls, c, icon_button, scrollbar};

/// The width of the small picture of the whole file, and the height of a line in it.
const MAP: f32 = 92.;
const MAP_LINE: f32 = 2.5;

pub enum EditorEvent {
    /// The text or the dirty mark changed.
    Changed,
    Moved,
    Said(String, bool),
    /// A character was typed: the language server may have something to offer.
    Typed(char),
    Complete,
    /// The pointer rests on a name.
    Rest(Pos),
    Define(Pos),
    /// Where is the name here used?
    References(Pos),
    /// The room beside the number of a line was pressed, where a breakpoint stands.
    Break(usize),
    /// A right click at this place of the window: whoever knows the keys fills the menu, see [`Editor::show_menu`].
    Menu(Point<Pixels>),
    /// A command was chosen from that menu.
    Run(&'static str),
}

/// A row of the menu: the command, its words and its key.
pub type MenuRow = (&'static str, &'static str, String);

/// The menu of a right click.
struct Menu {
    at: Point<Pixels>,
    parts: Vec<Vec<MenuRow>>,
    /// The row that the arrow keys are at, over all parts.
    on: Option<usize>,
}

/// How often a selection goes on while it is held past the edge.
const PULL: Duration = Duration::from_millis(40);

/// A problem, drawn under its text.
pub struct Squiggle {
    pub range: Range<Pos>,
    pub severity: Severity,
    pub text: String,
}

/// One thing the completion list offers.
pub struct Offer {
    pub label: String,
    pub detail: String,
    pub kind: CompletionKind,
    pub text: String,
    /// The first place to fill in, as bytes of `text`.
    pub cursor: Option<Range<usize>>,
    pub replace: Option<Range<Pos>>,
    pub sort: String,
    pub filter: String,
    pub extra: Vec<(Range<Pos>, String)>,
}

struct Offers {
    all: Vec<Offer>,
    /// Indexes into `all` that fit what is typed, best first.
    fit: Vec<usize>,
    at: usize,
    /// Where the word being completed starts.
    from: Pos,
}

/// What a line has next to it in the margin, against the last commit or checkpoint.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Added,
    Changed,
    RemovedBelow,
}

struct Drawn {
    bounds: Bounds<Pixels>,
    text_left: Pixels,
    first: usize,
    lines: Vec<ShapedLine>,
}

struct FindBar {
    query: Entity<Input>,
    replace: Option<Entity<Input>>,
    hits: Vec<Range<Pos>>,
    at: usize,
    case: bool,
    word: bool,
    regex: bool,
    error: Option<String>,
}

impl FindBar {
    /// What is asked for: the words of the box and the three switches.
    fn asked(&self, cx: &App) -> FindQuery {
        FindQuery { text: self.query.read(cx).text().to_string(), case_sensitive: self.case, whole_word: self.word, regex: self.regex }
    }
}

/// A breakpoint, as it is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dot {
    On,
    /// Turned off, or at a line with no code to stop at.
    Hollow,
    /// Writes a line and goes on.
    Writes,
}

/// The room for breakpoints, left of the numbers.
const DOTS: f32 = 18.;

pub struct Editor {
    pub focus: FocusHandle,
    pub buffer: Buffer,
    pub path: PathBuf,
    pub language: Language,
    pub read_only: bool,
    /// How the file spells its letters on disk. It is written back the same way.
    pub encoding: crate::workspace::Encoding,
    pub theme: Theme,
    pub symbols: Vec<Symbol>,
    pub marks: Vec<(usize, Mark)>,
    pub dots: Vec<(usize, Dot)>,
    /// Where the program under the debugger stands, and the values that belong to this line.
    pub halt: Option<(usize, String)>,
    over_dot: Option<usize>,
    /// The text's version at the last change and its lines as numbers, so breakpoints can move along with theirs.
    counted: (u64, Vec<u64>),
    /// Trim and end-of-file rules from the project, applied on save.
    pub trim: bool,
    pub final_newline: bool,
    spans: Vec<Vec<Span>>,
    colored: Option<u64>,
    coloring: bool,
    seen: Option<SystemTime>,
    /// The text of the file as it was read or saved last. None when the text here was made from an older one.
    disk: Option<String>,
    /// The outside change that a press of Save was told about: the time of the file then, or None inside for a file
    /// that was gone. Only a second press of Save writes over that change, and only while the file is still that way.
    /// A save by itself never does.
    told: Option<Option<SystemTime>>,
    /// Scroll in pixels from the top left. Never below zero.
    scroll: (f32, f32),
    /// The first line that was drawn last, to tell those who go along, such as a preview.
    drawn_top: usize,
    view: (f32, f32),
    widest: f32,
    follow: bool,
    drawn: Option<Drawn>,
    selecting: bool,
    /// Where the pointer is past the edge while it selects.
    pull: Option<Point<Pixels>>,
    pulling: bool,
    menu: Option<Menu>,
    /// What was looked for last, for the next match when the box is closed.
    sought: String,
    marked: Option<Range<Pos>>,
    find: Option<FindBar>,
    pub squiggles: Vec<Squiggle>,
    /// Who last changed each line. It fits the text only while nothing is edited.
    pub blame: Vec<Option<kernel::git::Author>>,
    /// The request that each line came from, if an agent wrote it. Holds while nothing is edited, like `blame`.
    pub origin: Vec<Option<SharedString>>,
    offers: Option<Offers>,
    card: Option<(Pos, String)>,
    rest: usize,
    blink_on: bool,
    blink_id: usize,
    bar: Entity<BarState>,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Each line of the text as a number. The indent is left out, so a line that was only set in or out is the same line.
fn line_marks(buffer: &Buffer) -> Vec<u64> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mark = |line: &str| {
        let mut h = DefaultHasher::new();
        line.trim().hash(&mut h);
        h.finish()
    };
    buffer.text_lf().split('\n').map(mark).collect()
}

/// Whether a text has both kinds of line end. A save writes one kind everywhere.
fn mixed(text: &str) -> bool {
    let pairs = text.matches("\r\n").count();
    pairs > 0 && text.matches('\n').count() > pairs
}

pub(crate) fn modified(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// What a save does when the file on disk may have been changed by someone else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Over {
    /// Nobody else changed it, or the person said to write over it.
    Write,
    /// Changed outside: say so, and keep the outside change. A press of Save may write over it the next time.
    Refuse,
}

/// `seen` is the time of the file as read or saved last, `now` its time on disk, `told` the outside change that a press
/// of Save already told about. A save by itself (`by_hand` false: after a pause, on leaving the window, before a build)
/// never writes over an outside change, however often it runs. A file that was deleted is such a change too.
pub(crate) fn over(seen: Option<SystemTime>, now: Option<SystemTime>, told: Option<Option<SystemTime>>, force: bool, by_hand: bool) -> Over {
    if force || seen.is_none() || now == seen || (by_hand && told == Some(now)) { Over::Write } else { Over::Refuse }
}

/// Token colours for light and dark, close to the suite's blues and greens and easy to tell apart.
pub fn token_color(t: &Theme, k: TokenKind) -> Hsla {
    use quarter_kit::palette::{Code, code};
    match k {
        TokenKind::Keyword | TokenKind::Preprocessor => code(t, Code::Keyword),
        TokenKind::Function => code(t, Code::Function),
        TokenKind::Type | TokenKind::Tag => code(t, Code::Type),
        TokenKind::String | TokenKind::Link => code(t, Code::Text),
        TokenKind::Number | TokenKind::Constant | TokenKind::Escape => code(t, Code::Number),
        TokenKind::Comment => code(t, Code::Comment),
        TokenKind::Property | TokenKind::Attribute => code(t, Code::Property),
        TokenKind::Heading => code(t, Code::Heading),
        TokenKind::Operator | TokenKind::Punctuation => code(t, Code::Operator),
        _ => c(t.ink),
    }
}

impl Editor {
    /// `seen` is the time of the file, taken before it was read. Taken afterwards, a change in between was never seen, and the next
    /// save wrote over it.
    pub fn open(path: &Path, seen: Option<SystemTime>, text: &str, theme: Theme, cx: &mut Context<Self>) -> Self {
        let buffer = Buffer::new(text);
        let first = buffer.line(0).into_owned();
        let language = Language::detect(path, &first);
        let mut buffer = buffer;
        buffer.set_language(language);
        let mut this = Editor {
            focus: cx.focus_handle(),
            language,
            buffer,
            path: path.to_path_buf(),
            read_only: false,
            encoding: Default::default(),
            theme,
            symbols: vec![],
            marks: vec![],
            dots: vec![],
            halt: None,
            over_dot: None,
            counted: (0, vec![]),
            trim: false,
            final_newline: false,
            spans: vec![],
            colored: None,
            coloring: false,
            seen,
            disk: Some(text.to_string()),
            told: None,
            scroll: (0., 0.),
            drawn_top: 0,
            view: (0., 0.),
            widest: 0.,
            follow: false,
            drawn: None,
            selecting: false,
            pull: None,
            pulling: false,
            menu: None,
            sought: String::new(),
            marked: None,
            find: None,
            squiggles: vec![],
            blame: vec![],
            origin: vec![],
            offers: None,
            card: None,
            rest: 0,
            blink_on: true,
            blink_id: 0,
            bar: BarState::new(cx),
        };
        this.counted = (this.buffer.version(), line_marks(&this.buffer));
        this.color(cx);
        this
    }

    /// The lines at the last call and now, when the text changed between them.
    pub fn lines_changed(&mut self) -> Option<(Vec<u64>, Vec<u64>)> {
        if self.counted.0 == self.buffer.version() {
            return None;
        }
        let now = line_marks(&self.buffer);
        let before = std::mem::replace(&mut self.counted, (self.buffer.version(), now.clone())).1;
        (before != now).then_some((before, now))
    }

    /// Brings back text that was typed and not saved, as one step that undo takes away again.
    pub fn bring_back(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer.bring_back(text);
        // Breakpoints were kept beside this text already, so it is not a change for them.
        self.counted = (self.buffer.version(), line_marks(&self.buffer));
        self.buffer.set_cursor(Pos::default());
        self.color(cx);
        cx.notify();
    }

    pub fn is_dirty(&self) -> bool {
        self.buffer.is_dirty()
    }

    /// A line as the window draws it: each piece of text with its colour. For tests that read what a person sees.
    #[cfg(test)]
    pub fn drawn_runs(&self, line: usize) -> Vec<(String, Hsla)> {
        let text = self.buffer.line(line).into_owned();
        let none = vec![];
        let (shown, rs) = runs(&self.theme, &text, self.spans.get(line).unwrap_or(&none), None);
        let mut at = 0;
        rs.iter().map(|r| {
            let piece = shown[at..at + r.len].to_string();
            at += r.len;
            (piece, r.color)
        }).collect()
    }

    /// Whether the colours are those of the newest text.
    #[cfg(test)]
    pub fn colored_now(&self) -> bool {
        self.colored == Some(self.buffer.version())
    }

    /// The first line on the screen, from 0.
    pub fn top_line(&self) -> usize {
        (self.scroll.1 / code_line()) as usize
    }

    /// Scrolls so that a line is at the top, as far as the text goes, and leaves the cursor. Gives the line that is
    /// at the top then.
    pub fn show_top(&mut self, line: usize, cx: &mut Context<Self>) -> usize {
        self.follow = false;
        self.scroll = self.clamp((self.scroll.0, line as f32 * code_line()));
        cx.notify();
        self.top_line()
    }

    pub fn cursor(&self) -> Pos {
        self.buffer.selections().last().map(|s| s.head).unwrap_or_default()
    }

    /// Finds colours and the outline for the newest text. One run at a time; a newer edit runs again after it.
    fn color(&mut self, cx: &mut Context<Self>) {
        let version = self.buffer.version();
        if self.coloring || self.colored == Some(version) {
            return;
        }
        self.coloring = true;
        let (text, language) = (self.buffer.text(), self.language);
        cx.spawn(async move |this, cx| {
            let (spans, symbols) = cx
                .background_spawn(async move { (Highlighter::new(language).highlight(&text), quarter_code::syntax::symbols(language, &text)) })
                .await;
            this.update(cx, |e, cx| {
                e.coloring = false;
                e.colored = Some(version);
                e.spans = spans;
                e.symbols = symbols;
                e.color(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Changes that a tool made, as one step back. False when two of them lie over each other, and then nothing changes.
    pub fn change(&mut self, edits: Vec<(Range<Pos>, String)>, cx: &mut Context<Self>) -> bool {
        let at = self.cursor();
        if self.read_only || !self.buffer.apply_edits(edits) {
            return false;
        }
        let at = self.buffer.clip_pos(at);
        self.buffer.set_cursor(at);
        self.edited(None, cx);
        true
    }

    /// Takes the last change back, for a change in many files of which one did not work.
    pub fn take_back(&mut self, cx: &mut Context<Self>) {
        if self.buffer.undo() {
            self.edited(None, cx);
        }
    }

    fn edited(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.card = None;
        self.narrow();
        self.color(cx);
        self.look_again(cx);
        if let Some(w) = window {
            w.notify_text_input_changed(&self.focus);
        }
        cx.emit(EditorEvent::Changed);
        self.moved(cx);
    }

    fn moved(&mut self, cx: &mut Context<Self>) {
        self.follow = true;
        self.blink(cx);
        cx.emit(EditorEvent::Moved);
        cx.notify();
    }

    /// The cursor stays on while typing and blinks when still.
    fn blink(&mut self, cx: &mut Context<Self>) {
        self.blink_on = true;
        self.blink_id += 1;
        let id = self.blink_id;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(530)).await;
                let go = this.update(cx, |e, cx| {
                    if e.blink_id == id {
                        e.blink_on = !e.blink_on;
                        cx.notify();
                    }
                    e.blink_id == id
                });
                if !matches!(go, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Line, column and scroll, as they are kept for next time.
    pub fn place(&self) -> (usize, usize, f32, f32) {
        let at = self.cursor();
        (at.line, at.col, self.scroll.0, self.scroll.1)
    }

    /// Back to a kept place. The file may have changed since, so it is held inside the text.
    pub fn put_back_place(&mut self, (line, col, x, y): (usize, usize, f32, f32), cx: &mut Context<Self>) {
        self.go_to(line, col, cx);
        // The view stays as it was left, also where the cursor was outside it.
        self.follow = false;
        self.scroll = (x.max(0.), y.clamp(0., self.buffer.line_count() as f32 * code_line()));
    }

    pub fn go_to(&mut self, line: usize, col: usize, cx: &mut Context<Self>) {
        let line = line.min(self.buffer.line_count().saturating_sub(1));
        let text = self.buffer.line(line);
        let mut col = col.min(text.len());
        while !text.is_char_boundary(col) {
            col -= 1;
        }
        drop(text);
        self.buffer.set_cursor(Pos { line, col });
        self.scroll.1 = (line as f32 * code_line() - self.view.1 / 3.).max(0.);
        self.moved(cx);
    }

    pub fn select(&mut self, r: Range<Pos>, cx: &mut Context<Self>) {
        self.buffer.set_selection(Selection { anchor: r.start, head: r.end });
        self.moved(cx);
    }

    // ---------- the file on disk

    /// The text in the editor is older than the file on disk, as a draft that came back after the file moved on (audit
    /// M24). Then no save by itself writes it, and a press of Save is told first, as after any outside change.
    pub fn behind_disk(&mut self) {
        self.seen = Some(SystemTime::UNIX_EPOCH);
        self.disk = None;
        self.told = None;
    }

    /// What the text here was made from, for the copy that is kept of it: the file as it was read or saved last, never as it
    /// is on disk now. After [`Self::behind_disk`] it is a text that no file in an editor has.
    pub fn made_from(&self) -> String {
        self.disk.clone().unwrap_or_else(|| "\0".into())
    }

    /// Whether the file on disk was changed by someone else since it was read or saved here.
    pub fn changed_outside(&self) -> bool {
        self.seen.is_some() && modified(&self.path) != self.seen
    }

    /// Writes the file. When something else changed it since it was read, nothing is written unless `force`, or unless
    /// this is the second press of Save (`by_hand`) after being told. A save by itself never writes over such a change.
    pub fn save(&mut self, force: bool, by_hand: bool, cx: &mut Context<Self>) -> bool {
        if self.read_only {
            return false;
        }
        let now = modified(&self.path);
        if over(self.seen, now, self.told, force, by_hand) == Over::Refuse {
            // Said once for each outside change, so a save each second does not repeat it.
            if self.told != Some(now) {
                let (what, how) = match now {
                    Some(_) => ("changed on disk", "Press Save to write over it, or close the file without saving to keep the other version."),
                    None => ("was deleted or moved", "Press Save to make it again with your text, or close the file without saving."),
                };
                cx.emit(EditorEvent::Said(format!("{} {what} since you opened it, and was not saved. {how}", self.path.display()), false));
            }
            // Only a press of Save arms the next one. `seen` stays, so every later save by itself refuses too.
            if by_hand || self.told.is_none() {
                self.told = Some(now);
            }
            return false;
        }
        if self.trim {
            self.buffer.trim_trailing_space();
        }
        if self.final_newline {
            self.buffer.ensure_final_newline();
        }
        // What the trim took away must not stay marked as a match: a mark past the end of its line stops the drawing.
        self.look_again(cx);
        let bytes = match crate::workspace::file_bytes(&self.buffer.text(), self.encoding) {
            Ok(b) => b,
            Err(c) => {
                cx.emit(EditorEvent::Said(format!("{} was not saved: it is {}, which has no letter {c}. Take that letter out and save. To keep it, change the file to UTF-8 in another program after that, and type the letter again here.", self.path.display(), self.encoding.name()), false));
                return false;
            }
        };
        // The folder of a deleted file may be gone with it, as after a change of branch.
        if let Some(folder) = self.path.parent().filter(|_| now.is_none()) {
            let _ = std::fs::create_dir_all(folder);
        }
        match quarter_link::whole(&self.path, &bytes) {
            Ok(()) => {
                self.buffer.mark_saved();
                self.seen = modified(&self.path);
                self.disk = Some(crate::workspace::decoded(&bytes).0);
                self.told = None;
                cx.emit(EditorEvent::Changed);
                self.color(cx);
                cx.notify();
                true
            }
            Err(e) => {
                cx.emit(EditorEvent::Said(format!("{} was not saved: {e}", self.path.display()), false));
                false
            }
        }
    }

    /// Takes over a change made outside, such as by an agent, when there are no edits of your own to lose.
    pub fn look_at_disk(&mut self, cx: &mut Context<Self>) {
        let now = modified(&self.path);
        if now.is_none() || now == self.seen || self.is_dirty() {
            return;
        }
        if let Ok(bytes) = std::fs::read(&self.path) {
            // In the spelling it has now: a file that is not UTF-8 is taken over too.
            let (text, encoding) = crate::workspace::decoded(&bytes);
            self.encoding = encoding;
            let at = self.cursor();
            self.seen = now;
            let was_mixed = self.disk.replace(text.clone()).is_some_and(|t| mixed(&t));
            self.told = None;
            if text != self.buffer.text() {
                // One undo step, so the outside change can be taken back here too.
                self.buffer.reload(&text);
                self.buffer.mark_saved();
                let at = self.buffer.clip_pos(at);
                self.buffer.set_cursor(at);
                // Marks of matches, offers and cards are about the old text: past the end of a line they stop the drawing.
                (self.offers, self.card) = (None, None);
                // So are the notes of who changed a line and the marks in the margin. The window reads them again.
                (self.blame, self.origin, self.marks) = (vec![], vec![], vec![]);
                self.look_again(cx);
                self.color(cx);
                if mixed(&text) && !was_mixed {
                    let end = if self.buffer.is_crlf() { "CRLF" } else { "LF" };
                    cx.emit(EditorEvent::Said(format!("{} was changed by another program and has both LF and CRLF line ends now. A save here writes {end} at the end of every line.", self.path.display()), true));
                }
                cx.emit(EditorEvent::Changed);
                cx.notify();
            }
        }
    }

    // ---------- commands

    /// Runs an `edit.*` command. False when it is not one of the editor's.
    pub fn run(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.menu = None;
        let edits = !matches!(
            id,
            "edit.copy" | "edit.select-all" | "edit.find" | "edit.next-occurrence" | "edit.find-next" | "edit.find-previous" | "edit.select-line" | "edit.select-every" | "edit.matching-bracket" | "edit.go-to-definition" | "edit.find-references"
        );
        if self.read_only && edits && id.starts_with("edit.") {
            return true;
        }
        let style = self.language.comment_style();
        match id {
            "edit.undo" => _ = self.buffer.undo(),
            "edit.redo" => _ = self.buffer.redo(),
            "edit.cut" => cx.write_to_clipboard(ClipboardItem::new_string(self.buffer.cut())),
            "edit.copy" => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.buffer.copy()));
                return true;
            }
            "edit.paste" => {
                if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    self.buffer.paste(&t);
                }
            }
            "edit.select-all" => self.buffer.select_all(),
            "edit.comment" => self.buffer.toggle_comment(&style),
            "edit.move-line-up" => self.buffer.move_lines(true),
            "edit.move-line-down" => self.buffer.move_lines(false),
            "edit.duplicate-line" => self.buffer.duplicate_lines(),
            "edit.duplicate-line-up" => self.buffer.duplicate_lines_up(),
            "edit.indent" => self.buffer.indent_lines(),
            "edit.outdent" => self.buffer.outdent(),
            "edit.delete-line" => self.buffer.delete_lines(),
            "edit.next-occurrence" => self.buffer.add_next_occurrence(),
            "edit.line-below" => self.buffer.open_line(false),
            "edit.line-above" => self.buffer.open_line(true),
            "edit.select-line" | "edit.select-every" | "edit.matching-bracket" => {
                match id {
                    "edit.select-line" => self.buffer.select_line(),
                    "edit.select-every" => self.buffer.select_every_occurrence(),
                    _ => {
                        if let Some(p) = self.buffer.matching_bracket(self.cursor()) {
                            self.buffer.set_cursor(p);
                        }
                    }
                }
                window.notify_text_selection_changed(&self.focus);
                self.moved(cx);
                return true;
            }
            "edit.find-next" | "edit.find-previous" => {
                if self.find.is_none() {
                    let sought = self.sought.clone();
                    self.open_find(false, window, cx);
                    if let Some(f) = self.find.as_ref().filter(|f| f.query.read(cx).text().is_empty() && !sought.is_empty()) {
                        f.query.clone().update(cx, |i, cx| i.set(&sought, cx));
                        self.look_again(cx);
                    }
                }
                self.next_hit(if id == "edit.find-next" { 1 } else { -1 }, cx);
                return true;
            }
            "edit.complete" => {
                cx.emit(EditorEvent::Complete);
                return true;
            }
            "edit.go-to-definition" => {
                cx.emit(EditorEvent::Define(self.cursor()));
                return true;
            }
            "edit.find-references" => {
                cx.emit(EditorEvent::References(self.cursor()));
                return true;
            }
            "edit.find" => {
                self.open_find(false, window, cx);
                return true;
            }
            "edit.replace" => {
                self.open_find(true, window, cx);
                return true;
            }
            _ => return false,
        }
        self.edited(Some(window), cx);
        true
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        let mac = cfg!(target_os = "macos");
        let word = if mac { m.alt } else { m.control };
        let page = ((self.view.1 / code_line()) as usize).saturating_sub(2).max(1);
        self.card = None;
        if let Some(menu) = &mut self.menu {
            let rows: Vec<&'static str> = menu.parts.iter().flatten().map(|r| r.0).collect();
            let n = rows.len();
            match e.keystroke.key.as_str() {
                "down" => menu.on = Some(menu.on.map_or(0, |i| (i + 1) % n)),
                "up" => menu.on = Some(menu.on.map_or(n - 1, |i| (i + n - 1) % n)),
                key => {
                    let chosen = menu.on.filter(|_| key == "enter").map(|i| rows[i]);
                    self.menu = None;
                    if let Some(id) = chosen {
                        cx.emit(EditorEvent::Run(id));
                    }
                }
            }
            cx.notify();
            if matches!(e.keystroke.key.as_str(), "up" | "down" | "enter" | "escape") {
                return cx.stop_propagation();
            }
        }
        // The menu of a right click, at the cursor.
        if self.focus.is_focused(window) && quarter_kit::hands::menu_asked(&e.keystroke) {
            let at = self.drawn_at(self.buffer.primary().head).zip(self.drawn.as_ref().map(|d| d.bounds.origin));
            if let Some(((x, y), from)) = at {
                self.offers = None;
                cx.emit(EditorEvent::Menu(gpui::point(from.x + px(x), from.y + px(y + code_line()))));
                cx.stop_propagation();
                return cx.notify();
            }
        }
        if let Some(o) = &mut self.offers {
            let n = o.fit.len();
            match e.keystroke.key.as_str() {
                "up" => o.at = o.at.checked_sub(1).unwrap_or(n - 1),
                "down" => o.at = (o.at + 1) % n,
                "enter" | "tab" => self.accept(window, cx),
                "escape" => self.offers = None,
                _ => {
                    if matches!(e.keystroke.key.as_str(), "left" | "right" | "home" | "end" | "pageup" | "pagedown") {
                        self.offers = None;
                    }
                }
            }
            if matches!(e.keystroke.key.as_str(), "up" | "down" | "enter" | "tab" | "escape") {
                cx.stop_propagation();
                return cx.notify();
            }
        }
        // The box or a button of Find has the keyboard: Tab goes on from it, and Enter on a button is no new line in the file.
        if !self.focus.is_focused(window) && !matches!(e.keystroke.key.as_str(), "escape" | "pageup" | "pagedown") {
            return;
        }
        let motion = match e.keystroke.key.as_str() {
            "left" if mac && m.platform => Motion::LineStart,
            "right" if mac && m.platform => Motion::LineEnd,
            "up" if mac && m.platform => Motion::FileStart,
            "down" if mac && m.platform => Motion::FileEnd,
            "up" | "down" if m.control && !mac => {
                let by = if e.keystroke.key == "up" { -code_line() } else { code_line() };
                self.scroll.1 = (self.scroll.1 + by).max(0.);
                cx.stop_propagation();
                return cx.notify();
            }
            "left" if word => Motion::WordLeft,
            "right" if word => Motion::WordRight,
            "left" => Motion::Left,
            "right" => Motion::Right,
            "up" => Motion::Up,
            "down" => Motion::Down,
            "home" if word => Motion::FileStart,
            "end" if word => Motion::FileEnd,
            "home" => Motion::LineStart,
            "end" => Motion::LineEnd,
            "pageup" => Motion::PageUp(page),
            "pagedown" => Motion::PageDown(page),
            "escape" => {
                if self.find.take().is_some() {
                    window.focus(&self.focus, cx);
                } else if self.buffer.selections().len() > 1 {
                    self.buffer.clear_extra();
                } else {
                    let at = self.cursor();
                    if self.buffer.selections().iter().all(Selection::is_empty) {
                        return;
                    }
                    self.buffer.set_cursor(at);
                }
                cx.stop_propagation();
                return cx.notify();
            }
            key @ ("enter" | "backspace" | "delete" | "tab") if !self.read_only => {
                match key {
                    "enter" if m.control || m.platform || m.alt => return,
                    "enter" => self.buffer.newline(),
                    "backspace" if word => self.buffer.delete_word_left(),
                    "backspace" => self.buffer.backspace(),
                    "delete" if word => self.buffer.delete_word_right(),
                    "delete" => self.buffer.delete(),
                    _ if m.control || m.platform || m.alt => return,
                    _ if m.shift => self.buffer.outdent(),
                    _ if self.buffer.selections().iter().any(|s| s.start().line != s.end().line) => self.buffer.indent(),
                    _ => self.tab(),
                }
                cx.stop_propagation();
                return self.edited(Some(window), cx);
            }
            _ => return,
        };
        self.buffer.move_cursors(motion, m.shift);
        window.notify_text_selection_changed(&self.focus);
        cx.stop_propagation();
        self.moved(cx);
    }

    /// A tab in the middle of a line goes to the next tab stop.
    fn tab(&mut self) {
        let text = if self.buffer.indent.tabs {
            "\t".to_string()
        } else {
            let at = self.cursor();
            let col = self.buffer.line(at.line)[..at.col].chars().count();
            let w = self.buffer.indent.width.max(1);
            " ".repeat(w - col % w)
        };
        self.buffer.insert(&text);
    }

    // ---------- what the language server says

    /// The start of the word that ends at `at`.
    fn word_start(&self, at: Pos) -> Pos {
        let line = self.buffer.line(at.line);
        let n: usize = line[..at.col].chars().rev().take_while(|ch| ch.is_alphanumeric() || *ch == '_').map(char::len_utf8).sum();
        Pos { col: at.col - n, ..at }
    }

    /// Shows a list that was asked for at `asked`. When the cursor is in another word by now it is dropped.
    pub fn offer(&mut self, all: Vec<Offer>, asked: Pos, cx: &mut Context<Self>) {
        let from = self.word_start(asked);
        if all.is_empty() || self.word_start(self.cursor()) != from {
            return;
        }
        self.offers = Some(Offers { all, fit: vec![], at: 0, from });
        self.narrow();
        cx.notify();
    }

    /// Keeps the offers that fit what is typed by now.
    fn narrow(&mut self) {
        let at = self.cursor();
        let start = self.word_start(at);
        let Some(o) = &mut self.offers else { return };
        if start != o.from {
            self.offers = None;
            return;
        }
        let typed = self.buffer.line(at.line)[start.col..at.col].to_lowercase();
        let mut fit: Vec<(u8, usize)> = o
            .all
            .iter()
            .enumerate()
            .filter_map(|(i, x)| {
                let f = x.filter.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '_').to_lowercase();
                let rank = if f.starts_with(&typed) { 0 } else if f.contains(&typed) { 1 } else { return None };
                Some((rank, i))
            })
            .collect();
        fit.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| o.all[a.1].sort.cmp(&o.all[b.1].sort)).then_with(|| o.all[a.1].label.cmp(&o.all[b.1].label)));
        fit.truncate(200);
        // The only offer is the word itself: there is nothing to add.
        let done = fit.len() == 1 && o.all[fit[0].1].text.to_lowercase() == typed;
        o.fit = fit.into_iter().map(|(_, i)| i).collect();
        o.at = 0;
        if o.fit.is_empty() || done {
            self.offers = None;
        }
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.cursor();
        let Some(mut o) = self.offers.take() else { return };
        let Some(ix) = o.fit.get(o.at).copied() else { return };
        let x = o.all.swap_remove(ix);
        // The server's range ends where the cursor was when it answered. More may be typed since.
        let from = x.replace.map(|r| r.start).filter(|p| p.line == at.line && *p <= at).unwrap_or(o.from);
        let added: usize = x.extra.iter().map(|(_, t)| t.matches('\n').count()).sum();
        let removed: usize = x.extra.iter().map(|(r, _)| r.end.line - r.start.line).sum();
        let above = x.extra.iter().all(|(r, _)| r.end.line < from.line);
        self.buffer.apply_edits(std::iter::once((from..at, x.text.clone())).chain(x.extra).collect());
        let shift = if above { added as isize - removed as isize } else { 0 };
        let line = from.line.saturating_add_signed(shift);
        // `n` bytes into the new text is this place in the file.
        let place = |n: usize| {
            let t = &x.text[..n.min(x.text.len())];
            match t.rsplit_once('\n') {
                Some((_, last)) => Pos { line: line + t.matches('\n').count(), col: last.len() },
                None => Pos { line, col: from.col + t.len() },
            }
        };
        match x.cursor {
            Some(r) => self.buffer.set_selection(Selection { anchor: self.buffer.clip_pos(place(r.start)), head: self.buffer.clip_pos(place(r.end)) }),
            None => self.buffer.set_cursor(self.buffer.clip_pos(place(x.text.len()))),
        }
        self.edited(Some(window), cx);
        self.offers = None;
    }

    pub fn show_card(&mut self, at: Pos, text: String, cx: &mut Context<Self>) {
        let mut all: Vec<String> = self.problems_at(at);
        if !text.is_empty() {
            all.push(text);
        }
        self.card = (!all.is_empty()).then(|| (at, all.join("\n\n")));
        cx.notify();
    }

    /// Takes the card away. The value in it is of a stop that is over.
    pub fn forget_card(&mut self) {
        self.card = None;
    }

    #[cfg(test)]
    pub fn card_text(&self) -> Option<&str> {
        self.card.as_ref().map(|c| c.1.as_str())
    }

    fn problems_at(&self, at: Pos) -> Vec<String> {
        self.squiggles.iter().filter(|s| s.range.start <= at && at <= s.range.end).map(|s| s.text.clone()).collect()
    }

    /// Where a place in the text is drawn, from the top left of the editor.
    fn drawn_at(&self, p: Pos) -> Option<(f32, f32)> {
        let d = self.drawn.as_ref()?;
        let l = d.lines.get(p.line.checked_sub(d.first)?)?;
        let line = self.buffer.line(p.line);
        let x = d.text_left - d.bounds.left() + l.x_for_index(tabbed(&line, p.col.min(line.len())));
        Some((f32::from(x), p.line as f32 * code_line() - self.scroll.1 + 4.))
    }

    fn offers_view(&self, cx: &Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        const ROWS: usize = 9;
        let t = &self.theme;
        let o = self.offers.as_ref()?;
        let (x, y) = self.drawn_at(o.from)?;
        let h = o.fit.len().min(ROWS) as f32 * 26. + 10.;
        let below = y + code_line() + h < self.view.1;
        let skip = o.at.saturating_sub(ROWS - 1);
        Some(
            div().id("offers").absolute().left(px((x - 30.).max(4.))).top(px(if below { y + code_line() + 2. } else { (y - h - 2.).max(0.) })).w(px(430.)).p_1().rounded_lg().shadow_lg().bg(c(t.surface_overlay)).border_1().border_color(gpui::transparent_black()).occlude().children(o.fit.iter().enumerate().skip(skip).take(ROWS).map(|(i, ix)| {
                let x = &o.all[*ix];
                let on = i == o.at;
                let (letter, kind) = match x.kind {
                    CompletionKind::Function | CompletionKind::Method | CompletionKind::Constructor => ("f", TokenKind::Function),
                    CompletionKind::Class | CompletionKind::Struct | CompletionKind::Interface | CompletionKind::Enum | CompletionKind::TypeParameter => ("T", TokenKind::Type),
                    CompletionKind::Field | CompletionKind::Property => ("p", TokenKind::Property),
                    CompletionKind::Keyword => ("k", TokenKind::Keyword),
                    CompletionKind::Constant | CompletionKind::EnumMember => ("c", TokenKind::Constant),
                    CompletionKind::Snippet => ("s", TokenKind::String),
                    _ => ("v", TokenKind::Variable),
                };
                div().id(("offer", i)).flex().items_center().gap_2().h(px(26.)).px_1p5().rounded_md().cursor_pointer().when(on, |d| d.bg(c(t.surface_selected)))
                    .child(div().flex().flex_none().items_center().justify_center().size(px(18.)).rounded(px(4.)).bg(token_color(t, kind).opacity(0.14)).text_color(token_color(t, kind)).font_family(t.font_mono).text_size(px(11.)).child(letter))
                    .child(div().flex_none().max_w(px(250.)).truncate().font_family(t.font_mono).text_size(px(12.5)).child(x.label.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_right().text_size(px(11.5)).text_color(c(t.ink_3)).child(x.detail.lines().next().unwrap_or_default().to_string()))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |e, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(o) = &mut e.offers {
                            o.at = i;
                        }
                        e.accept(window, cx);
                    }))
            })),
        )
    }

    fn card_view(&self) -> Option<gpui::Stateful<gpui::Div>> {
        let t = &self.theme;
        let (at, text) = self.card.as_ref().filter(|_| self.offers.is_none())?;
        let (x, y) = self.drawn_at(*at)?;
        let lines = text.lines().count().min(14) as f32;
        let up = y > lines * 19. + 20.;
        Some(
            div().id("card").absolute().left(px(x.clamp(4., (self.view.0 - 380.).max(4.)))).when(up, |d| d.bottom(px(self.view.1 - y + 6.))).when(!up, |d| d.top(px(y + code_line() + 4.))).max_w(px(560.)).max_h(px(290.)).overflow_y_scroll().px_3().py_2().rounded_lg().shadow_lg().bg(c(t.surface_overlay)).border_1().border_color(gpui::transparent_black()).font_family(t.font_mono).text_size(px(12.)).line_height(px(19.)).occlude()
                .children(text.lines().take(60).map(|l| div().min_h(px(8.)).child(SharedString::from(l.to_string())))),
        )
    }

    // ---------- find and replace

    /// The selected text when it is within one line: what Find and Search begin with.
    pub fn picked_text(&self) -> Option<String> {
        let s = self.buffer.primary();
        (!s.is_empty() && s.start().line == s.end().line).then(|| self.buffer.text_in(s.range()))
    }

    fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self.picked_text();
        if self.find.is_none() {
            let query = cx.new(|cx| Input::new("Find", self.theme.clone(), cx));
            cx.subscribe_in(&query, window, |e, _, ev, window, cx| match ev {
                InputEvent::Changed => {
                    e.look_again(cx);
                    e.next_hit(0, cx);
                }
                InputEvent::Enter { shift } => e.next_hit(if *shift { -1 } else { 1 }, cx),
                InputEvent::Up => e.next_hit(-1, cx),
                InputEvent::Down => e.next_hit(1, cx),
                InputEvent::Escape => {
                    e.find = None;
                    window.focus(&e.focus, cx);
                    cx.notify();
                }
            })
            .detach();
            self.find = Some(FindBar { query, replace: None, hits: vec![], at: 0, case: false, word: false, regex: false, error: None });
        }
        let Some(f) = &mut self.find else { return };
        if replace && f.replace.is_none() && !self.read_only {
            let r = cx.new(|cx| Input::new("Replace with", self.theme.clone(), cx));
            cx.subscribe_in(&r, window, |e, _, ev, window, cx| match ev {
                InputEvent::Enter { .. } => e.replace_one(window, cx),
                InputEvent::Escape => {
                    e.find = None;
                    window.focus(&e.focus, cx);
                    cx.notify();
                }
                _ => {}
            })
            .detach();
            f.replace = Some(r);
        }
        let q = f.query.clone();
        if let Some(t) = picked {
            q.update(cx, |i, cx| i.set(&t, cx));
        }
        window.focus(&q.read(cx).focus.clone(), cx);
        self.look_again(cx);
        self.next_hit(0, cx);
        cx.notify();
    }

    fn look_again(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &mut self.find else { return };
        let text = f.query.read(cx).text().to_string();
        if !text.is_empty() {
            self.sought = text.clone();
        }
        f.error = None;
        f.hits = if text.is_empty() {
            vec![]
        } else {
            match self.buffer.find(&f.asked(cx)) {
                Ok(h) => h,
                Err(e) => {
                    f.error = Some(e);
                    vec![]
                }
            }
        };
        // "5 of 3" after text was taken out.
        f.at = f.at.min(f.hits.len().saturating_sub(1));
    }

    /// 0 goes to the hit at or after the cursor, 1 to the next one, -1 to the one before.
    fn next_hit(&mut self, step: i32, cx: &mut Context<Self>) {
        let from = self.buffer.selections().last().map(|s| s.start()).unwrap_or_default();
        let Some(f) = &mut self.find else { return };
        if f.hits.is_empty() {
            return cx.notify();
        }
        let n = f.hits.len();
        f.at = match step {
            0 => f.hits.iter().position(|h| h.start >= from).unwrap_or(0),
            1 => f.hits.iter().position(|h| h.start > from).unwrap_or(0),
            _ => f.hits.iter().rposition(|h| h.start < from).unwrap_or(n - 1),
        };
        let h = f.hits[f.at].clone();
        self.select(h, cx);
    }

    fn replace_one(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &self.find else { return };
        let (Some(h), Some(r)) = (f.hits.get(f.at).cloned(), &f.replace) else { return };
        let new = r.read(cx).text().to_string();
        // With a pattern, `$1`, `\n` and `\t` mean here what they mean in Replace all.
        let query = f.asked(cx);
        match self.buffer.replace_match(&query, h, &new) {
            Ok(true) => self.edited(Some(window), cx),
            Ok(false) => {}
            Err(e) => return cx.emit(EditorEvent::Said(e, false)),
        }
        self.next_hit(0, cx);
    }

    fn replace_every(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &self.find else { return };
        let Some(r) = &f.replace else { return };
        let (new, n) = (r.read(cx).text().to_string(), f.hits.len());
        let query = f.asked(cx);
        if let Err(e) = self.buffer.replace_all(&query, &new) {
            return cx.emit(EditorEvent::Said(e, false));
        }
        self.edited(Some(window), cx);
        cx.emit(EditorEvent::Said(format!("Replaced {n} in this file."), true));
    }

    fn find_bar(&self, cx: &Context<Self>) -> Option<gpui::Div> {
        let t = &self.theme;
        let f = self.find.as_ref()?;
        let field = |i: &Entity<Input>| div().flex().items_center().w(px(230.)).h(px(28.)).px_2().rounded_md().bg(c(t.field)).border_1().border_color(gpui::transparent_black()).child(i.clone());
        let flag = |id: &'static str, text: &'static str, tip: &'static str, on: bool, set: fn(&mut FindBar)| {
            quarter_kit::reach(t, div()
                .id(id))
                .aria_label(tip)
                .flex()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded_md()
                .cursor_pointer()
                .text_size(px(12.))
                .font_family(t.font_mono)
                .text_color(c(if on { t.action } else { t.ink_3 }))
                .when(on, |d| d.bg(c(t.surface_selected)))
                .hover(|h| h.bg(c(t.surface_hover)))
                .child(text)
                .on_click(cx.listener(move |e, _, _, cx| {
                    if let Some(f) = &mut e.find {
                        set(f);
                    }
                    e.look_again(cx);
                    e.next_hit(0, cx);
                }))
        };
        let count = match &f.error {
            Some(_) => "Not a pattern".to_string(),
            None if f.hits.is_empty() => "No results".into(),
            None => format!("{} of {}", f.at + 1, f.hits.len()),
        };
        Some(
            div().absolute().top(px(8.)).right(px(20.)).p_2().flex().flex_col().gap_1p5().rounded_xl().shadow_lg().bg(c(t.surface_overlay)).border_1().border_color(gpui::transparent_black()).occlude()
                .child(
                    div().flex().items_center().gap_1().child(field(&f.query))
                        .child(flag("find-case", "Aa", "Match case", f.case, |f| f.case = !f.case))
                        .child(flag("find-word", "W", "Whole word", f.word, |f| f.word = !f.word))
                        .child(flag("find-regex", ".*", "Pattern", f.regex, |f| f.regex = !f.regex))
                        .child(div().w(px(86.)).text_size(px(12.)).text_color(c(if f.error.is_some() { t.removed_ink } else { t.ink_3 })).child(count))
                        .child(icon_button(t, "find-close", "x", "Close  Esc", false, cx.listener(|e, _, window, cx| {
                            e.find = None;
                            window.focus(&e.focus, cx);
                            cx.notify();
                        }))),
                )
                .when_some(f.replace.as_ref(), |d, r| {
                    let small = |id: &'static str, label: &'static str| quarter_kit::reach(t, div().id(id)).px_2().h(px(28.)).flex().items_center().rounded_md().cursor_pointer().border_1().border_color(gpui::transparent_black()).hover(|h| h.bg(c(t.surface_hover))).text_size(px(12.5)).child(label);
                    d.child(
                        div().flex().items_center().gap_1().child(field(r))
                            .child(small("replace-one", "Replace").on_click(cx.listener(|e, _, w, cx| e.replace_one(w, cx))))
                            .child(small("replace-all", "Replace all").on_click(cx.listener(|e, _, w, cx| e.replace_every(w, cx)))),
                    )
                }),
        )
    }

    // ---------- the menu of a right click

    /// Fills the menu and shows it at a place of the window.
    pub fn show_menu(&mut self, at: Point<Pixels>, parts: Vec<Vec<MenuRow>>, cx: &mut Context<Self>) {
        self.menu = Some(Menu { at, parts, on: None });
        cx.notify();
    }

    fn right(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        (self.offers, self.card) = (None, None);
        let at = self.at(e.position);
        // What is marked stays marked under the pointer. Elsewhere the cursor goes there, so the menu is about that place.
        if !self.buffer.selections().iter().any(|s| !s.is_empty() && s.start() <= at && at <= s.end()) {
            self.buffer.set_cursor(at);
            window.notify_text_selection_changed(&self.focus);
            cx.emit(EditorEvent::Moved);
        }
        cx.emit(EditorEvent::Menu(e.position));
        cx.stop_propagation();
        cx.notify();
    }

    fn menu_view(&self, cx: &Context<Self>) -> Option<gpui::Deferred> {
        let t = &self.theme;
        let menu = self.menu.as_ref()?;
        let mut n = 0;
        let mut list = div().id("editor-menu").role(gpui::Role::Menu).aria_label("What to do here").occlude().w(px(290.)).p_1().rounded_lg().shadow_lg().bg(c(t.surface_overlay)).font_family(t.font_ui).text_size(px(13.)).text_color(c(t.ink))
            .on_mouse_down_out(cx.listener(|e, _, _, cx| {
                e.menu = None;
                cx.notify();
            }));
        for (i, part) in menu.parts.iter().enumerate() {
            if i > 0 {
                list = list.child(div().h(px(1.)).my_1().mx_2().bg(c(t.surface_hover)));
            }
            for (id, title, key) in part {
                let (id, on) = (*id, menu.on == Some(n));
                n += 1;
                list = list.child(
                    div().id(id).debug_selector(move || format!("editor menu {id}")).role(gpui::Role::MenuItem).aria_label(*title).flex().items_center().h(px(26.)).px_2().rounded_md().cursor_pointer()
                        .when(on, |d| d.bg(c(t.surface_selected))).when(!on, |d| d.hover(|h| h.bg(c(t.surface_hover))))
                        .child(div().flex_1().child(*title))
                        .child(div().flex_none().text_size(px(12.)).text_color(c(t.ink_3)).child(key.clone()))
                        .on_click(cx.listener(move |e, _, window, cx| {
                            e.menu = None;
                            window.focus(&e.focus, cx);
                            cx.emit(EditorEvent::Run(id));
                            cx.notify();
                        })),
                );
            }
        }
        Some(gpui::deferred(gpui::anchored().position(menu.at).snap_to_window_with_margin(px(8.)).child(list)))
    }

    // ---------- mouse

    /// The pointer moved, anywhere in the window: a selection goes on when it is pulled out of the text.
    fn drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        // The button came up where nobody saw it, such as over another window.
        if e.pressed_button != Some(MouseButton::Left) {
            return self.let_go();
        }
        self.buffer.extend_to(self.at(e.position));
        self.moved(cx);
        let past = self.drawn.as_ref().is_some_and(|d| e.position.y < d.bounds.top() || e.position.y > d.bounds.bottom());
        self.pull = past.then_some(e.position);
        if past && !self.pulling {
            self.pulling = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(PULL).await;
                    if !this.update(cx, |e, cx| e.pulled(cx)).unwrap_or(false) {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// One step of a selection that is held past the edge: to the line that is there now, and the text follows the cursor. So it
    /// goes faster the farther away the hand is. False when it is over.
    fn pulled(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.pull else {
            self.pulling = false;
            return false;
        };
        self.buffer.extend_to(self.at(p));
        self.moved(cx);
        true
    }

    fn let_go(&mut self) {
        (self.selecting, self.pull) = (false, None);
    }

    fn at(&self, p: Point<Pixels>) -> Pos {
        let Some(d) = &self.drawn else { return Pos::default() };
        let y = f32::from(p.y - d.bounds.top()) + self.scroll.1;
        let line = ((y / code_line()).floor().max(0.) as usize).min(self.buffer.line_count() - 1);
        let col = line.checked_sub(d.first).and_then(|i| d.lines.get(i)).map(|l| l.closest_index_for_x(p.x - d.text_left)).unwrap_or(0);
        Pos { line, col: untab(&self.buffer.line(line), col) }
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let at = self.at(e.position);
        (self.offers, self.card) = (None, None);
        // A press on the small picture goes there.
        if let Some(d) = self.drawn.as_ref().filter(|d| e.position.x > d.bounds.right() - px(MAP) && self.view.0 + MAP < f32::from(d.bounds.size.width)) {
            let (rows, total) = (self.view.1 / MAP_LINE, self.buffer.line_count() as f32);
            let from = if total > rows { (self.scroll.1 / code_line()) / (total - self.view.1 / code_line()).max(1.) * (total - rows) } else { 0. };
            let line = from + f32::from(e.position.y - d.bounds.top()) / MAP_LINE;
            self.scroll = self.clamp((self.scroll.0, line * code_line() - self.view.1 / 2.));
            self.follow = false;
            return cx.notify();
        }
        if self.drawn.as_ref().is_some_and(|d| e.position.x < d.bounds.left() + px(DOTS)) && at.line < self.buffer.line_count() {
            return cx.emit(EditorEvent::Break(at.line));
        }
        let gutter = self.drawn.as_ref().is_some_and(|d| e.position.x < d.text_left - px(8.));
        self.selecting = true;
        if gutter || e.click_count == 3 {
            self.buffer.set_cursor(at);
            self.buffer.select_line();
        } else if e.click_count == 2 {
            self.buffer.select_word_at(at);
        } else if e.modifiers.control || e.modifiers.platform {
            self.selecting = false;
            self.buffer.set_cursor(at);
            cx.emit(EditorEvent::Define(at));
        } else if e.modifiers.alt {
            self.buffer.add_cursor(at);
        } else if e.modifiers.shift {
            self.buffer.extend_to(at);
        } else {
            self.buffer.set_cursor(at);
        }
        self.blink(cx);
        window.notify_text_selection_changed(&self.focus);
        cx.emit(EditorEvent::Moved);
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        // See `drag`, which hears of the whole window.
        if self.selecting {
            return;
        }
        // The pointer has to rest for a moment before a name is explained.
        self.rest += 1;
        let (id, at) = (self.rest, self.at(e.position));
        let dot = self.drawn.as_ref().filter(|d| e.position.x < d.bounds.left() + px(DOTS)).map(|_| at.line);
        if dot != self.over_dot {
            self.over_dot = dot;
            cx.notify();
        }
        if dot.is_some() {
            return;
        }
        if self.card.as_ref().is_some_and(|(p, _)| p.line != at.line || p.col.abs_diff(at.col) > 12) {
            self.card = None;
            cx.notify();
        }
        if at.col >= self.buffer.line(at.line).len() {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(420)).await;
            this.update(cx, |e, cx| {
                if e.rest == id && e.offers.is_none() && e.card.is_none() {
                    e.show_card(at, String::new(), cx);
                    cx.emit(EditorEvent::Rest(at));
                }
            })
            .ok();
        })
        .detach();
    }

    fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(px(code_line() * 1.5));
        self.follow = false;
        self.menu = None;
        (self.card, self.offers) = (None, None);
        self.rest += 1;
        self.scroll = self.clamp((self.scroll.0 - f32::from(d.x), self.scroll.1 - f32::from(d.y)));
        cx.stop_propagation();
        cx.notify();
    }

    /// Changed lines and find results, on the scrollbar.
    fn bar_marks(&self) -> Vec<BarMark> {
        let (t, n) = (&self.theme, self.buffer.line_count().max(1) as f32);
        let changed = self.marks.iter().map(|(l, m)| (*l, if *m == Mark::Added { t.added_edge } else { t.action }));
        let found = self.find.iter().flat_map(|f| f.hits.iter().map(|h| (h.start.line, t.changed_edge)));
        let wrong = self.squiggles.iter().filter_map(|q| match q.severity {
            Severity::Error => Some((q.range.start.line, t.removed_edge)),
            Severity::Warning => Some((q.range.start.line, t.changed_edge)),
            _ => None,
        });
        changed.chain(found).chain(wrong).take(600).map(|(l, hex)| BarMark { at: l as f32 / n, color: c(hex) }).collect()
    }

    fn clamp(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let high = (self.buffer.line_count() as f32 * code_line() - code_line() * 3.).max(0.);
        (x.clamp(0., (self.widest + 60. - self.view.0).max(0.)), y.clamp(0., high))
    }
}

const TAB: &str = "    ";

/// The renderer has no tab stops, so a tab is drawn as four spaces. These two move between a column of
/// the text and one of the drawn line.
fn tabbed(line: &str, col: usize) -> usize {
    col + line[..col].matches('\t').count() * (TAB.len() - 1)
}

fn untab(line: &str, drawn: usize) -> usize {
    let mut at = 0;
    for (i, ch) in line.char_indices() {
        let w = if ch == '\t' { TAB.len() } else { ch.len_utf8() };
        if at + w > drawn {
            return if ch == '\t' && drawn - at > TAB.len() / 2 { i + 1 } else { i };
        }
        at += w;
    }
    line.len()
}

impl EntityInputHandler for Editor {
    fn text_for_range(&mut self, r: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let (a, z) = (self.buffer.utf16_to_pos(r.start), self.buffer.utf16_to_pos(r.end));
        actual.replace(self.buffer.pos_to_utf16(a)..self.buffer.pos_to_utf16(z));
        Some(self.buffer.text_in(a..z))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let s = *self.buffer.selections().last()?;
        Some(UTF16Selection { range: self.buffer.pos_to_utf16(s.start())..self.buffer.pos_to_utf16(s.end()), reversed: s.head < s.anchor })
    }

    fn set_selected_text_range(&mut self, r: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        let (a, z) = (self.buffer.utf16_to_pos(r.start), self.buffer.utf16_to_pos(r.end));
        self.buffer.set_selection(Selection { anchor: a, head: z });
        self.moved(cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let last = self.buffer.line_count() - 1;
        Some(self.buffer.pos_to_utf16(Pos { line: last, col: self.buffer.line(last).len() }))
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.buffer.pos_to_utf16(r.start)..self.buffer.pos_to_utf16(r.end))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, r: Option<Range<usize>>, new: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let range = r.map(|r| self.buffer.utf16_to_pos(r.start)..self.buffer.utf16_to_pos(r.end)).or(self.marked.take());
        match range {
            Some(r) => self.buffer.replace(r, new),
            None => self.buffer.insert(new),
        }
        self.marked = None;
        self.edited(Some(window), cx);
        if self.offers.is_none() && let Some(ch) = new.chars().next_back() {
            cx.emit(EditorEvent::Typed(ch));
        }
    }

    fn replace_and_mark_text_in_range(&mut self, r: Option<Range<usize>>, new: &str, _: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let range = r
            .map(|r| self.buffer.utf16_to_pos(r.start)..self.buffer.utf16_to_pos(r.end))
            .or(self.marked.clone())
            .or_else(|| self.buffer.selections().last().map(|s| s.start()..s.end()))
            .unwrap_or_default();
        let start = range.start;
        self.buffer.replace(range, new);
        let from = self.buffer.pos_to_utf16(start);
        let end = self.buffer.utf16_to_pos(from + new.encode_utf16().count());
        self.marked = (!new.is_empty()).then_some(start..end);
        self.edited(Some(window), cx);
    }

    fn bounds_for_range(&mut self, r: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let d = self.drawn.as_ref()?;
        let p = self.buffer.utf16_to_pos(r.start);
        let l = d.lines.get(p.line.checked_sub(d.first)?)?;
        let x = d.text_left + l.x_for_index(tabbed(&self.buffer.line(p.line), p.col));
        let y = d.bounds.top() + px(p.line as f32 * code_line() - self.scroll.1);
        Some(Bounds::new(point(x, y), size(px(2.), px(code_line()))))
    }

    fn selection_bounds_for_range(&mut self, r: Range<usize>, b: Bounds<Pixels>, w: &mut Window, cx: &mut Context<Self>) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(r, b, w, cx).into_iter().collect()
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let at = self.at(p);
        Some(self.buffer.pos_to_utf16(at))
    }
}

/// The editor as its scrollbar sees it.
struct Whole(Entity<Editor>);

impl Scrolls for Whole {
    fn top(&self, cx: &App) -> f32 {
        self.0.read(cx).scroll.1
    }
    fn view(&self, cx: &App) -> f32 {
        self.0.read(cx).view.1
    }
    fn total(&self, cx: &App) -> f32 {
        let e = self.0.read(cx);
        (e.buffer.line_count() as f32 * code_line() - code_line() * 3.).max(0.) + e.view.1
    }
    fn set(&self, top: f32, cx: &mut App) {
        self.0.update(cx, |e, cx| {
            e.follow = false;
            e.scroll.1 = top;
            cx.notify();
        });
    }
}

struct Text(Entity<Editor>);

struct Frame {
    first: usize,
    lines: Vec<ShapedLine>,
    numbers: Vec<ShapedLine>,
    /// Who changed the current line, after its end.
    note: Option<(usize, ShapedLine)>,
    text_left: Pixels,
    scroll: (f32, f32),
}

fn mono(t: &Theme) -> Font {
    font(t.font_mono)
}

/// The drawn text of a line and its colour runs.
fn runs(t: &Theme, line: &str, spans: &[Span], marked: Option<Range<usize>>) -> (SharedString, Vec<TextRun>) {
    let text = line.replace('\t', TAB);
    let base = TextRun { len: 0, font: mono(t), color: c(t.ink), background_color: None, underline: None, strikethrough: None };
    let mut out: Vec<TextRun> = vec![];
    let mut at = 0;
    let mut push = |from: usize, to: usize, kind: Option<TokenKind>| {
        if to > from {
            let mut r = TextRun { len: to - from, ..base.clone() };
            if let Some(k) = kind {
                r.color = token_color(t, k);
                if k == TokenKind::Heading {
                    r.font.weight = FontWeight::MEDIUM;
                }
            }
            out.push(r);
        }
    };
    for s in spans {
        // Colours may be one edit behind the text: anything that does not fit is drawn plain.
        let (a, z) = (s.range.start, s.range.end);
        if z > line.len() || !line.is_char_boundary(a) || !line.is_char_boundary(z) || a < at {
            continue;
        }
        push(tabbed(line, at), tabbed(line, a), None);
        push(tabbed(line, a), tabbed(line, z), Some(s.kind));
        at = z;
    }
    push(tabbed(line, at), text.len(), None);
    if let Some(m) = marked {
        let (a, z) = (tabbed(line, m.start.min(line.len())), tabbed(line, m.end.min(line.len())));
        let plain = |len: usize, under: bool| TextRun { len, underline: under.then(|| UnderlineStyle { thickness: px(1.), color: Some(c(t.ink)), wavy: false }), ..base.clone() };
        out = vec![plain(a, false), plain(z - a, true), plain(text.len() - z, false)].into_iter().filter(|r| r.len > 0).collect();
    }
    (text.into(), out)
}

impl Element for Text {
    type RequestLayoutState = ();
    type PrepaintState = Frame;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, b: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Frame {
        let (show_map, show_blame) = (quarter_kit::prefs(cx).on("editor.map"), quarter_kit::prefs(cx).on("editor.blame"));
        self.0.update(cx, |e, cx| {
            let t = e.theme.clone();
            let ts = window.text_system().clone();
            let digits = e.buffer.line_count().to_string().len().max(3);
            let one = |text: String, color: Hsla| {
                let run = TextRun { len: text.len(), font: mono(&t), color, background_color: None, underline: None, strikethrough: None };
                ts.shape_line(text.into(), px(code_size()), &[run], None)
            };
            let cell = f32::from(one("0".into(), c(t.ink)).width);
            let gutter = 22. + cell * digits as f32 + 18.;
            let map = if f32::from(b.size.width) > 420. && show_map { MAP } else { 0. };
            let was_high = e.view.1;
            e.view = (f32::from(b.size.width) - gutter - map, f32::from(b.size.height));
            let head = e.cursor();
            // A shorter editor (a notice took its own row under it) keeps the cursor's line on the screen if it was on it.
            let foot = (head.line + 1) as f32 * code_line() - e.scroll.1;
            if foot > e.view.1 && foot <= was_high {
                e.scroll.1 += foot - e.view.1;
            }
            if std::mem::take(&mut e.follow) {
                let y = head.line as f32 * code_line();
                let x = tabbed(&e.buffer.line(head.line), head.col) as f32 * cell;
                if y < e.scroll.1 + code_line() {
                    e.scroll.1 = y - code_line();
                } else if y + code_line() * 2. > e.scroll.1 + e.view.1 {
                    e.scroll.1 = y + code_line() * 2. - e.view.1;
                }
                if x < e.scroll.0 {
                    e.scroll.0 = x - 40.;
                } else if x + 40. > e.scroll.0 + e.view.0 {
                    e.scroll.0 = x + 40. - e.view.0;
                    e.widest = e.widest.max(x + 40.);
                }
            }
            e.scroll = e.clamp(e.scroll);
            let first = (e.scroll.1 / code_line()) as usize;
            if first != e.drawn_top {
                e.drawn_top = first;
                // Following the cursor moves the text while it is drawn, and a notice from inside a drawing is lost.
                cx.spawn(async move |e, cx| _ = e.update(cx, |_, cx| cx.notify())).detach();
            }
            let last = (first + (e.view.1 / code_line()) as usize + 2).min(e.buffer.line_count());
            let none = vec![];
            let mut lines = vec![];
            let mut numbers = vec![];
            for ix in first..last {
                let text = e.buffer.line(ix);
                // A very long line is cut on screen, so one minified file cannot stop the window.
                let mut end = text.len().min(20_000);
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                let marked = e.marked.as_ref().filter(|m| m.start.line == ix && m.end.line == ix).map(|m| m.start.col..m.end.col);
                let (text, runs) = runs(&t, &text[..end], e.spans.get(ix).unwrap_or(&none), marked);
                let shaped = ts.shape_line(text, px(code_size()), &runs, None);
                e.widest = e.widest.max(f32::from(shaped.width));
                lines.push(shaped);
                let here = e.buffer.selections().iter().any(|s| s.head.line == ix);
                numbers.push(one((ix + 1).to_string(), c(if here { t.ink_2 } else { t.ink_3 }).opacity(if here { 1. } else { 0.75 })));
            }
            let here = e.cursor().line;
            let halt = e.halt.as_ref().filter(|h| (first..last).contains(&h.0) && !h.1.is_empty()).map(|h| (h.0, one(h.1.clone(), c(t.changed_ink))));
            let note = halt.or_else(|| (show_blame && !e.is_dirty() && (first..last).contains(&here)).then(|| e.origin.get(here).cloned().flatten().map(String::from).or_else(|| e.blame.get(here)?.as_ref().map(|a| format!("{}, {}  ·  {}", a.name, crate::when::ago_ms(a.when.max(0) as u64 * 1000), a.subject)))).flatten().map(|words| (here, one(words, c(t.ink_3).opacity(0.7)))));
            Frame { first, lines, numbers, note, text_left: b.left() + px(gutter - e.scroll.0), scroll: e.scroll }
        })
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, b: Bounds<Pixels>, _: &mut (), f: &mut Frame, window: &mut Window, cx: &mut App) {
        // Of the whole window, and not of this element: a hand that selects goes past the edge.
        let me = self.0.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase.capture() {
                me.update(cx, |v, cx| v.drag(e, cx));
            }
        });
        let e = self.0.read(cx);
        let t = e.theme.clone();
        let focused = e.focus.is_focused(window);
        let focus = e.focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(b, self.0.clone()), cx);
        let e = self.0.read(cx);
        let top = |line: usize| b.top() + px(line as f32 * code_line() - f.scroll.1);
        let gutter_right = f.text_left + px(f.scroll.0) - px(14.);
        let end = f.first + f.lines.len();
        let x = |line: usize, col: usize| f.text_left + f.lines[line - f.first].x_for_index(tabbed(&e.buffer.line(line), col));
        // Everything is measured first, because drawing text needs the app to itself.
        let mut under: Vec<(Bounds<Pixels>, Hsla)> = vec![];
        let mut band = |r: &Range<Pos>, color: Hsla| {
            for line in r.start.line.max(f.first)..=r.end.line {
                if line >= end {
                    break;
                }
                let left = if line == r.start.line { x(line, r.start.col) } else { f.text_left };
                let right = if line == r.end.line { x(line, r.end.col) } else { f.text_left + f.lines[line - f.first].width + px(8.) };
                if right > left {
                    under.push((Bounds::from_corners(point(left, top(line)), point(right, top(line) + px(code_line()))), color));
                }
            }
        };
        let cursors = e.buffer.selections();
        let seen = |l: usize| (f.first..end).contains(&l);
        for h in e.find.iter().flat_map(|f| &f.hits).filter(|h| h.end.line >= f.first && h.start.line < end) {
            band(h, c(t.changed_edge).opacity(0.28));
        }
        for s in cursors.iter().filter(|s| !s.is_empty()) {
            band(&s.range(), c(t.action).opacity(if focused { 0.22 } else { 0.12 }));
        }
        if focused && let Some(p) = e.buffer.matching_bracket(e.cursor()).filter(|p| seen(p.line)) {
            under.push((Bounds::new(point(x(p.line, p.col), top(p.line)), size(px(8.), px(code_line()))), c(t.action).opacity(0.18)));
        }
        let current: Vec<usize> = if focused && cursors.iter().all(Selection::is_empty) { cursors.iter().map(|s| s.head.line).filter(|l| seen(*l)).collect() } else { vec![] };
        let carets: Vec<Point<Pixels>> = if focused && e.blink_on && !e.read_only { cursors.iter().filter(|s| seen(s.head.line)).map(|s| point(x(s.head.line, s.head.col), top(s.head.line))).collect() } else { vec![] };
        let margin: Vec<(Bounds<Pixels>, Hsla)> = e
            .marks
            .iter()
            .filter(|(l, _)| seen(*l))
            .map(|(line, m)| {
                let (color, y, h) = match m {
                    Mark::Added => (t.added_edge, top(*line), code_line()),
                    Mark::Changed => (t.action, top(*line), code_line()),
                    Mark::RemovedBelow => (t.removed_edge, top(*line) + px(code_line() - 3.), 5.),
                };
                (Bounds::new(point(gutter_right + px(4.), y), size(px(3.), px(h))), c(color))
            })
            .collect();
        let mut dots: Vec<(usize, Hsla, bool)> = e.dots.iter().filter(|d| seen(d.0)).map(|(l, d)| (*l, c(if *d == Dot::Writes { t.action } else { t.removed_edge }), *d == Dot::Hollow)).collect();
        if let Some(l) = e.over_dot.filter(|l| seen(*l) && !e.dots.iter().any(|d| d.0 == *l)) {
            dots.push((l, c(t.removed_edge).opacity(0.35), false));
        }
        let halt = e.halt.as_ref().map(|h| h.0).filter(|l| seen(*l));
        let mut waves: Vec<(Point<Pixels>, Pixels, Hsla)> = vec![];
        for q in e.squiggles.iter().filter(|q| q.severity != Severity::Hint) {
            let color = c(match q.severity {
                Severity::Error => t.removed_edge,
                Severity::Warning => t.changed_edge,
                _ => t.action,
            });
            let (a, z) = (e.buffer.clip_pos(q.range.start), e.buffer.clip_pos(q.range.end));
            for line in (a.line.max(f.first)..=z.line).filter(|l| *l < end) {
                let left = if line == a.line { x(line, a.col) } else { f.text_left };
                let right = if line == z.line { x(line, z.col) } else { f.text_left + f.lines[line - f.first].width };
                // A problem at one point, such as a missing semicolon, still needs something to see.
                waves.push((point(left, top(line) + px(code_line() - 4.)), (right - left).max(px(8.)), color));
            }
        }
        // Indent guides: a thin line at each step a line is indented by. An empty line takes its neighbour's.
        let step = e.buffer.indent.width.max(1);
        let cell = f.lines.iter().find(|l| !l.text.is_empty()).map(|l| f32::from(l.width) / l.text.chars().count() as f32).unwrap_or(7.8);
        let (mut guides, mut before) = (vec![], 0);
        for (i, l) in f.lines.iter().enumerate() {
            let depth = if l.text.trim().is_empty() { before } else { (l.text.len() - l.text.trim_start_matches(' ').len()) / step };
            before = depth;
            for d in 0..depth {
                guides.push(Bounds::new(point(f.text_left + px(d as f32 * step as f32 * cell), top(f.first + i)), size(px(1.), px(code_line()))));
            }
        }
        // The small picture of the file: each coloured word is a dash.
        let map = (e.view.0 + f32::from(gutter_right - b.left()) + MAP < f32::from(b.size.width) + 20.).then(|| {
            let total = e.buffer.line_count();
            let rows = (f32::from(b.size.height) / MAP_LINE) as usize;
            let room = (total as f32 - (e.view.1 / code_line())).max(1.);
            let from = if total > rows { ((f.scroll.1 / code_line()) / room * (total - rows) as f32) as usize } else { 0 };
            let left = b.right() - px(MAP);
            let mut dashes = vec![];
            for line in from..(from + rows).min(total) {
                let y = b.top() + px((line - from) as f32 * MAP_LINE);
                for s in e.spans.get(line).into_iter().flatten().take(40) {
                    let (a, z) = (s.range.start.min(100) as f32, s.range.end.min(100) as f32);
                    if z > a {
                        dashes.push((Bounds::new(point(left + px(6. + a * 0.8), y), size(px((z - a) * 0.8), px(1.6))), token_color(&t, s.kind).opacity(0.55)));
                    }
                }
            }
            let y = b.top() + px((f.scroll.1 / code_line() - from as f32) * MAP_LINE);
            let seen = Bounds::new(point(left, y), size(px(MAP), px(e.view.1 / code_line() * MAP_LINE)));
            (left, seen, dashes)
        });
        window.with_content_mask(Some(ContentMask { bounds: b, ..Default::default() }), |window| {
            for l in current {
                window.paint_quad(fill(Bounds::from_corners(point(b.left(), top(l)), point(b.right(), top(l) + px(code_line()))), c(t.surface_hover).opacity(0.55)));
            }
            if let Some(l) = halt {
                window.paint_quad(fill(Bounds::from_corners(point(b.left(), top(l)), point(b.right(), top(l) + px(code_line()))), c(t.changed_bg)));
            }
            let text_area = Bounds::from_corners(point(gutter_right + px(6.), b.top()), b.bottom_right());
            window.with_content_mask(Some(ContentMask { bounds: text_area, ..Default::default() }), |window| {
                for (r, color) in under {
                    window.paint_quad(fill(r, color).corner_radii(px(2.)));
                }
                for r in guides {
                    window.paint_quad(fill(r, c(t.line)));
                }
                if let Some((line, words)) = &f.note {
                    let at = f.text_left + f.lines[line - f.first].width + px(28.);
                    words.paint(point(at, top(*line)), px(code_line()), gpui::TextAlign::Left, None, window, cx).ok();
                }
                for (i, l) in f.lines.iter().enumerate() {
                    l.paint(point(f.text_left, top(f.first + i)), px(code_line()), gpui::TextAlign::Left, None, window, cx).ok();
                }
                for (at, width, color) in waves {
                    window.paint_underline(at, width, &UnderlineStyle { thickness: px(1.), color: Some(color), wavy: true });
                }
                for p in carets {
                    window.paint_quad(fill(Bounds::new(point(p.x, p.y + px(1.)), size(px(2.), px(code_line() - 2.))), c(t.action)));
                }
            });
            for (i, n) in f.numbers.iter().enumerate() {
                n.paint(point(gutter_right - n.width, top(f.first + i)), px(code_line()), gpui::TextAlign::Left, None, window, cx).ok();
            }
            for (r, color) in margin {
                window.paint_quad(fill(r, color));
            }
            for (l, color, hollow) in dots {
                let dot = Bounds::new(point(b.left() + px(5.), top(l) + px(code_line() / 2. - 5.)), size(px(10.), px(10.)));
                window.paint_quad(if hollow { gpui::outline(dot, color, gpui::BorderStyle::Solid).corner_radii(px(5.)) } else { fill(dot, color).corner_radii(px(5.)) });
            }
            if let Some(l) = halt {
                // An arrow over the breakpoint, if there is one.
                let (x, y) = (b.left() + px(5.), top(l) + px(code_line() / 2.));
                let mut p = gpui::PathBuilder::fill();
                p.move_to(point(x, y - px(5.)));
                p.line_to(point(x + px(10.), y));
                p.line_to(point(x, y + px(5.)));
                p.close();
                if let Ok(p) = p.build() {
                    window.paint_path(p, c(t.changed_edge));
                }
            }
            if let Some((left, seen, dashes)) = map {
                window.paint_quad(fill(Bounds::from_corners(point(left, b.top()), b.bottom_right()), c(t.surface)));
                window.paint_quad(fill(seen, c(t.ink_3).opacity(0.13)));
                for (r, color) in dashes {
                    window.paint_quad(fill(r, color));
                }
            }
        });
        let drawn = Drawn { bounds: b, text_left: f.text_left, first: f.first, lines: std::mem::take(&mut f.lines) };
        self.0.update(cx, |e, _| e.drawn = Some(drawn));
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .flex_1()
            .size_full()
            .min_h_0()
            .key_context("editor")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(
                div()
                    .size_full()
                    .pt_1()
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_move(cx.listener(Self::mouse_move))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::right))
                    .on_mouse_up(MouseButton::Left, cx.listener(|e, _, _, _| e.let_go()))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|e, _, _, _| e.let_go()))
                    .on_scroll(cx.listener(Self::wheel))
                    .child(Text(cx.entity())),
            )
            .child(scrollbar(&self.theme, &self.bar, Whole(cx.entity())).marks(self.bar_marks()))
            .children(self.card_view())
            .children(self.offers_view(cx))
            .children(self.find_bar(cx))
            .children(self.menu_view(cx))
    }
}

#[cfg(test)]
mod tests {

    /// B1: an agent writes the file while it has edits here. Autosave runs again and again: it never writes over that
    /// change. Only a second press of Save does, and only while the file still is the one it told about.
    #[test]
    fn a_save_by_itself_never_writes_over_a_change_made_outside() {
        use std::time::{Duration, UNIX_EPOCH};
        let (read, outside, later) = (Some(UNIX_EPOCH + Duration::from_secs(1)), Some(UNIX_EPOCH + Duration::from_secs(2)), Some(UNIX_EPOCH + Duration::from_secs(3)));
        assert_eq!(super::over(read, read, None, false, false), super::Over::Write);
        // The first autosave refuses and remembers the change it told about; the second still refuses.
        assert_eq!(super::over(read, outside, None, false, false), super::Over::Refuse);
        assert_eq!(super::over(read, outside, Some(outside), false, false), super::Over::Refuse);
        // Save pressed after being told writes; pressed after yet another outside change, it asks again.
        assert_eq!(super::over(read, outside, Some(outside), false, true), super::Over::Write);
        assert_eq!(super::over(read, later, Some(outside), false, true), super::Over::Refuse);
        // A deleted file: refused and told, and the press after that makes it again.
        assert_eq!(super::over(read, None, None, false, true), super::Over::Refuse);
        assert_eq!(super::over(read, None, Some(None), false, false), super::Over::Refuse);
        assert_eq!(super::over(read, None, Some(None), false, true), super::Over::Write);
        assert_eq!(super::over(read, None, Some(outside), false, true), super::Over::Refuse);
        assert_eq!(super::over(read, later, None, true, false), super::Over::Write);
    }
    use super::*;

    #[test]
    fn tabs_map_both_ways() {
        let l = "\té\tx";
        assert_eq!(tabbed(l, 0), 0);
        assert_eq!(tabbed(l, 1), 4);
        assert_eq!(tabbed(l, l.len()), 4 + 2 + 4 + 1);
        for col in [0, 1, 3, 4, 5] {
            assert_eq!(untab(l, tabbed(l, col)), col);
        }
        assert_eq!(untab(l, 1), 0);
        assert_eq!(untab(l, 3), 1);
        assert_eq!(untab(l, 99), l.len());
    }

    #[test]
    fn saving_keeps_a_link_a_link() {
        let d = std::env::temp_dir().join(format!("kernel-save-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a"), "1").unwrap();
        quarter_link::whole(&d.join("a"), b"2").unwrap();
        assert_eq!(std::fs::read_to_string(d.join("a")).unwrap(), "2");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.join("a"), d.join("l")).unwrap();
            quarter_link::whole(&d.join("l"), b"3").unwrap();
            assert!(std::fs::symlink_metadata(d.join("l")).unwrap().is_symlink());
            assert_eq!(std::fs::read_to_string(d.join("a")).unwrap(), "3");
        }
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), if cfg!(unix) { 2 } else { 1 });
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// The keys and the mouse of the editor, pressed in a window. See the table in the notes of 22 December 2026: these are in VS Code
/// and in the JetBrains editors, and Kernel had none of them.
#[cfg(all(test, target_os = "linux"))]
mod hand_tests {
    use super::*;
    use crate::filejobs::hands::*;
    use crate::state::Kernel;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    fn start<'a>(cx: &'a mut TestAppContext, tag: &str, text: &str) -> (PathBuf, Entity<Kernel>, Entity<Editor>, &'a mut VisualTestContext) {
        let dir = project(tag);
        std::fs::write(dir.join("notes.txt"), text).unwrap();
        let (k, cx) = open(cx, &dir);
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        k.update_in(cx, |k, w, cx| k.open_file(&dir.join("notes.txt"), w, cx));
        cx.run_until_parked();
        let e = k.read_with(cx, |k, _| k.editor().cloned()).expect("notes.txt is open");
        k.update_in(cx, |_, w, cx| w.focus(&e.read(cx).focus.clone(), cx));
        cx.run_until_parked();
        (dir, k, e, cx)
    }

    fn put(e: &Entity<Editor>, cx: &mut VisualTestContext, line: usize, col: usize) {
        e.update(cx, |e, cx| e.go_to(line, col, cx));
        cx.run_until_parked();
    }

    fn cursor(e: &Entity<Editor>, cx: &mut VisualTestContext) -> (usize, usize) {
        e.read_with(cx, |e, _| (e.cursor().line, e.cursor().col))
    }

    fn marked(e: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<String> {
        e.read_with(cx, |e, _| e.buffer.selections().iter().map(|s| e.buffer.text_in(s.range())).collect())
    }

    fn text(e: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
        e.read_with(cx, |e, _| e.buffer.text())
    }

    /// The place of a character, in the window.
    fn place(e: &Entity<Editor>, cx: &mut VisualTestContext, line: usize, col: usize) -> Point<Pixels> {
        e.read_with(cx, |e, _| {
            let (x, y) = e.drawn_at(Pos { line, col }).expect("the line is on the screen");
            let b = e.drawn.as_ref().unwrap().bounds;
            point(b.left() + px(x + 1.), b.top() + px(y - 4. + code_line() / 2.))
        })
    }

    /// A notice has its own row: no line that a person reads or types on is under it, in a window of the usual size and in a
    /// narrow one, and the line being typed on stays on the screen.
    #[gpui::test]
    fn a_notice_covers_no_line_of_the_editor(cx: &mut TestAppContext) {
        let text: String = (0..200).map(|i| format!("line {i}\n")).collect();
        let (dir, k, e, cx) = start(cx, "ed-notice", &text);
        for (wide, high) in [(1280., 800.), (760., 520.)] {
            cx.simulate_resize(gpui::size(px(wide), px(high)));
            k.update(cx, |k, cx| {
                k.notice = None;
                cx.notify();
            });
            cx.run_until_parked();
            // The person types on the last line that is whole on the screen.
            let line = e.read_with(cx, |e, _| ((e.scroll.1 + e.view.1) / code_line()) as usize - 1);
            e.update(cx, |e, cx| {
                e.buffer.set_cursor(Pos { line, col: 0 });
                cx.notify();
            });
            cx.run_until_parked();
            for (words, more) in [
                (kernel::trust::ASK, "Its Git hooks, tools, tests and agents wait until you trust it. Reading, search and history work now."),
                ("make: all did not build.", "A semicolon is missing."),
            ] {
                k.update(cx, |k, cx| {
                    k.note(words, Some(more.into()), false, None);
                    cx.notify();
                });
                cx.run_until_parked();
                let notice = cx.debug_bounds("toast").expect("the notice is drawn");
                let (code, view) = e.read_with(cx, |e, _| (e.drawn.as_ref().unwrap().bounds, e.view.1));
                assert!(code.size.width > px(100.) && code.size.height > px(3. * code_line()), "{wide} wide: no room for the code, {code:?}");
                assert!(!notice.intersects(&code), "{wide} wide: the notice {notice:?} is over the code {code:?}");
                let (_, y) = e.read_with(cx, |e, _| e.drawn_at(e.cursor())).expect("the line being typed on is drawn");
                assert!(y - 4. >= 0. && y - 4. + code_line() <= view + 0.5, "{wide} wide: line {line} is off the screen, at {y} of {view}");
            }
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[gpui::test]
    fn keys_for_lines_and_brackets(cx: &mut TestAppContext) {
        let (dir, _k, e, cx) = start(cx, "ed-lines", "one\n  two (a, b)\nthree\n");
        put(&e, cx, 1, 4);
        cx.simulate_keystrokes("ctrl-enter");
        cx.simulate_input("x");
        assert_eq!(text(&e, cx), "one\n  two (a, b)\n  x\nthree\n", "Ctrl+Enter opens a line below, and the line stays whole");
        put(&e, cx, 0, 2);
        cx.simulate_keystrokes("ctrl-shift-enter");
        cx.simulate_input("y");
        assert_eq!(text(&e, cx), "y\none\n  two (a, b)\n  x\nthree\n", "Ctrl+Shift+Enter opens one above, also above the first");
        put(&e, cx, 1, 1);
        cx.simulate_keystrokes("ctrl-l");
        assert_eq!(marked(&e, cx), ["one\n"]);
        cx.simulate_keystrokes("ctrl-l");
        assert_eq!(marked(&e, cx), ["one\n  two (a, b)\n"], "again takes the next line too");
        put(&e, cx, 2, 6);
        cx.simulate_keystrokes("ctrl-|");
        assert_eq!(cursor(&e, cx), (2, 11), "Ctrl+Shift+\\ goes to the other bracket");
        cx.simulate_keystrokes("ctrl-|");
        assert_eq!(cursor(&e, cx), (2, 6));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn keys_for_indent_copies_and_problems(cx: &mut TestAppContext) {
        use quarter_lsp::{Diagnostic, LspPos, Severity};
        let (dir, k, e, cx) = start(cx, "ed-more", "one\ntwo é x\nthree\n");
        put(&e, cx, 0, 2);
        cx.simulate_keystrokes("ctrl-]");
        let deep = text(&e, cx);
        assert!(deep.starts_with(' ') && deep.trim_start().starts_with("one\n"), "the whole line moves: {deep:?}");
        cx.simulate_keystrokes("ctrl-[");
        assert_eq!(text(&e, cx), "one\ntwo é x\nthree\n");
        cx.simulate_keystrokes("alt-shift-up");
        assert_eq!((text(&e, cx).as_str(), cursor(&e, cx).0), ("one\none\ntwo é x\nthree\n", 0));
        cx.simulate_keystrokes("ctrl-z");
        // Two problems here and a hint, which is none. The second is after a letter of two bytes.
        k.update(cx, |k, _| {
            let d = |l, c, severity, m: &str| Diagnostic { range: LspPos::new(l, c)..LspPos::new(l, c + 1), severity, message: m.into(), code: None, source: None, related: vec![], fixes_known: false };
            let all = vec![d(2, 0, Severity::Warning, "a"), d(1, 6, Severity::Error, "b"), d(0, 0, Severity::Hint, "c")];
            k.project.as_mut().unwrap().servers.problems.insert(dir.join("notes.txt"), all);
        });
        put(&e, cx, 0, 0);
        let mut seen = vec![];
        for key in ["f8", "f8", "f8", "shift-f8", "shift-f8"] {
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            seen.push(cursor(&e, cx));
        }
        assert_eq!(seen, [(1, 7), (2, 0), (1, 7), (2, 0), (1, 7)]);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Each set of keys has the habits of its own program, and no key means two things at one place.
    #[test]
    fn a_set_of_keys_has_no_key_twice() {
        use quarter_compat::keymap::Preset;
        for set in [Preset::Kernel, Preset::VsCode, Preset::JetBrains] {
            let all = crate::keys_of(set);
            for (i, a) in all.iter().enumerate() {
                assert!(!all[i + 1..].iter().any(|b| b.keys == a.keys && b.when == a.when), "{} twice in {set:?}", a.keys);
            }
            let key = |c: &str| all.iter().find(|b| b.command == c).map(|b| b.keys.clone()).unwrap_or_default();
            if cfg!(not(target_os = "macos")) {
                let want = if set == Preset::JetBrains { ["ctrl-b", "shift-f6", "f8", "f2"] } else { ["f12", "f2", "f10", "f8"] };
                assert_eq!(["edit.go-to-definition", "edit.rename", "debug.over", "edit.next-problem"].map(key), want, "{set:?}");
                assert_eq!(["view.text-larger", "view.text-smaller", "view.text-normal"].map(key), ["ctrl-=", "ctrl--", "ctrl-0"]);
            }
        }
        use crate::workspace::text_size;
        assert_eq!((text_size(13, 1), text_size(28, 1), text_size(9, -1), text_size(20, 0)), (14, 28, 9, 13));
    }

    #[gpui::test]
    fn keys_for_matches(cx: &mut TestAppContext) {
        let (dir, _k, e, cx) = start(cx, "ed-matches", "red\nblue\nred reds\nred\n");
        put(&e, cx, 0, 1);
        cx.simulate_keystrokes("ctrl-shift-l");
        assert_eq!(marked(&e, cx), ["red", "red", "red"], "every whole word, and not the start of reds");
        put(&e, cx, 1, 0);
        cx.simulate_keystrokes("ctrl-f");
        cx.simulate_input("red");
        cx.run_until_parked();
        assert_eq!((cursor(&e, cx), marked(&e, cx)), ((2, 3), vec!["red".to_string()]));
        cx.simulate_keystrokes("f3");
        assert_eq!(cursor(&e, cx), (2, 7), "F3 goes on while the box has the keyboard");
        // Closed, the last search still counts.
        cx.simulate_keystrokes("escape");
        assert!(e.read_with(cx, |e, _| e.find.is_none()));
        cx.simulate_keystrokes("f3");
        cx.run_until_parked();
        assert_eq!(cursor(&e, cx), (3, 3));
        cx.simulate_keystrokes("shift-f3 shift-f3");
        cx.run_until_parked();
        assert_eq!(cursor(&e, cx), (2, 3), "Shift+F3 goes the other way");
        // Enter with Shift is the box's own, and changes no text.
        cx.simulate_keystrokes("shift-enter ctrl-enter");
        assert_eq!(text(&e, cx), "red\nblue\nred reds\nred\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[gpui::test]
    fn back_and_forward_over_two_files(cx: &mut TestAppContext) {
        let lines: String = (0..60).map(|i| format!("line {i}\n")).collect();
        let (dir, k, e, cx) = start(cx, "ed-trail", &lines);
        put(&e, cx, 3, 2);
        k.update_in(cx, |k, w, cx| k.open_file_at(&dir.join("notes.txt"), Some(41), 1, w, cx));
        k.update_in(cx, |k, w, cx| k.open_file(&dir.join("src/main.c"), w, cx));
        cx.run_until_parked();
        let at = |cx: &mut VisualTestContext| k.read_with(cx, |k, cx| { let e = k.editor().unwrap().read(cx); (e.path.file_name().unwrap().to_string_lossy().into_owned(), e.cursor().line) });
        assert_eq!(at(cx), ("main.c".to_string(), 0));
        for (key, name, line) in [("alt-left", "notes.txt", 40), ("alt-left", "notes.txt", 3), ("alt-left", "notes.txt", 3), ("alt-right", "notes.txt", 40), ("alt-right", "main.c", 0), ("alt-right", "main.c", 0)] {
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            assert_eq!(at(cx), (name.to_string(), line), "{key}");
        }
        // A new jump ends the way forward, and a file that is gone is left out.
        cx.simulate_keystrokes("alt-left");
        k.update_in(cx, |k, w, cx| k.open_file_at(&dir.join("notes.txt"), Some(11), 1, w, cx));
        cx.simulate_keystrokes("alt-right");
        assert_eq!(at(cx), ("notes.txt".to_string(), 10));
        cx.simulate_keystrokes("alt-left");
        assert_eq!(at(cx), ("notes.txt".to_string(), 40));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[gpui::test]
    fn a_right_click_has_a_menu_that_works(cx: &mut TestAppContext) {
        let (dir, _k, e, cx) = start(cx, "ed-menu", "alpha beta\ngamma\n");
        // On marked text: it stays marked, and Copy copies it.
        put(&e, cx, 0, 0);
        cx.simulate_keystrokes("ctrl-shift-right");
        let had = marked(&e, cx);
        let p = place(&e, cx, 0, 2);
        cx.simulate_mouse_down(p, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(p, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(marked(&e, cx), had, "a right click on marked text keeps it");
        click(cx, "editor menu edit.copy");
        assert_eq!(cx.update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text())).as_deref(), Some(had[0].as_str()));
        assert!(!drawn(cx, "editor menu edit.copy"), "the menu closes");
        // Elsewhere: the cursor goes there, and Paste puts it there.
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("NEW".into())));
        let p = place(&e, cx, 1, 5);
        cx.simulate_mouse_down(p, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        click(cx, "editor menu edit.paste");
        assert_eq!(text(&e, cx), "alpha beta\ngammaNEW\n");
        // By the keyboard: the third row is Paste. Escape closes it and changes nothing.
        cx.simulate_mouse_down(p, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_keystrokes("down down down enter");
        cx.run_until_parked();
        assert_eq!(text(&e, cx), "alpha beta\ngammaNEWNEW\n");
        cx.simulate_mouse_down(p, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        assert!(!drawn(cx, "editor menu edit.paste"));
        // Without a mouse: Shift+F10 opens it at the cursor.
        #[cfg(not(target_os = "macos"))]
        {
            cx.simulate_keystrokes("shift-f10");
            cx.run_until_parked();
            assert!(drawn(cx, "editor menu edit.paste"), "Shift+F10 opens the menu");
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
        }
        // A file that cannot be changed offers nothing that changes it.
        e.update(cx, |e, _| e.read_only = true);
        cx.simulate_mouse_down(p, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        assert!(drawn(cx, "editor menu edit.copy") && !drawn(cx, "editor menu edit.paste") && !drawn(cx, "editor menu edit.rename"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[gpui::test]
    fn a_selection_pulled_past_the_edge_goes_on(cx: &mut TestAppContext) {
        let lines: String = (0..400).map(|i| format!("line {i}\n")).collect();
        let (dir, _k, e, cx) = start(cx, "ed-pull", &lines);
        put(&e, cx, 200, 0);
        let from = place(&e, cx, 200, 0);
        let (b, shown) = e.read_with(cx, |e, _| (e.drawn.as_ref().unwrap().bounds, (e.view.1 / code_line()) as usize));
        let wait = |cx: &mut VisualTestContext, n: usize| for _ in 0..n {
            cx.executor().advance_clock(PULL);
            cx.run_until_parked();
        };
        for (y, down) in [(b.bottom() + px(6.), true), (b.top() - px(6.), false)] {
            put(&e, cx, 200, 0);
            cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_move(point(from.x, y), MouseButton::Left, Modifiers::none());
            // The hand is still from here on.
            wait(cx, shown + 20);
            let (line, _) = cursor(&e, cx);
            assert!(if down { line > 200 + shown } else { line < 200 - shown }, "with {shown} lines on the screen it came to {line}");
            assert_eq!(e.read_with(cx, |e, _| e.buffer.newest().anchor.line), 200);
            cx.simulate_mouse_up(point(from.x, y), MouseButton::Left, Modifiers::none());
            let (line, _) = cursor(&e, cx);
            wait(cx, 10);
            assert_eq!(cursor(&e, cx).0, line, "it stops when the button is let go");
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(all(test, unix))]
mod hunt_window {
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use quarter_code::Pos;

    use super::Editor;
    use crate::filejobs::hands::*;
    use crate::state::Kernel;

    const TYPED: &str = "typed, not saved\n";

    fn front(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Entity<Editor> {
        k.read_with(cx, |k, _| k.editor().cloned().expect("a file is open in front"))
    }

    fn save(k: &Entity<Kernel>, cx: &mut VisualTestContext) {
        k.update(cx, |k, cx| k.save(cx));
        cx.run_until_parked();
    }

    /// The open file is moved away with its folder, as `git switch` does, while it has edits. The first press of Save says
    /// so and writes nothing, a save by itself writes nothing, and the second press writes the file with the text.
    #[gpui::test]
    fn hunt_a_file_deleted_outside_is_told_and_the_second_save_writes_it(cx: &mut TestAppContext) {
        let dir = project("hunt-gone");
        let file = dir.join("src/main.c");
        let (k, cx) = open(cx, &dir);
        k.update_in(cx, |k, w, cx| k.open_file(&file, w, cx));
        cx.run_until_parked();
        let e = front(&k, cx);
        e.update(cx, |e, cx| e.change(vec![(Pos { line: 0, col: 0 }..Pos { line: 0, col: 0 }, TYPED.to_string())], cx));
        cx.run_until_parked();
        std::fs::remove_dir_all(dir.join("src")).unwrap();

        k.update(cx, |k, _| k.notice = None);
        save(&k, cx);
        let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone()).unwrap_or_default());
        assert!(said.contains("deleted or moved"), "the first press of Save said: {said:?}");
        assert!(!file.exists(), "the first press wrote the file");
        k.update(cx, |k, cx| k.save_all(cx));
        cx.run_until_parked();
        assert!(!file.exists(), "a save by itself wrote the file again");

        save(&k, cx);
        assert_eq!(std::fs::read_to_string(&file).ok(), Some(format!("{TYPED}int main(void) {{ return 0; }}\n")), "the second press writes it");
        assert!(!e.read_with(cx, |e, _| e.is_dirty()));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The single Replace button with a pattern on: `delay\((\d+)\)` to `delay_ms($1)` on `delay(100);` gives
    /// `delay_ms(100);`, as Replace all does.
    #[gpui::test]
    fn hunt_replace_one_puts_the_groups_in(cx: &mut TestAppContext) {
        let dir = project("hunt-replace");
        std::fs::write(dir.join("t.c"), "delay(100);\n").unwrap();
        let (k, cx) = open(cx, &dir);
        click(cx, "file t.c");
        let e = front(&k, cx);
        e.update_in(cx, |e, w, cx| e.run("edit.replace", w, cx));
        e.update(cx, |e, cx| {
            let f = e.find.as_mut().expect("the find bar is open");
            f.regex = true;
            let (query, replace) = (f.query.clone(), f.replace.clone().expect("the replace box"));
            query.update(cx, |i, cx| i.set_by_automation(r"delay\((\d+)\)", cx));
            replace.update(cx, |i, cx| i.set_by_automation("delay_ms($1)", cx));
        });
        cx.run_until_parked();
        e.update_in(cx, |e, w, cx| e.replace_one(w, cx));
        cx.run_until_parked();
        assert_eq!(e.read_with(cx, |e, _| e.buffer.text()), "delay_ms(100);\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(test)]
mod outside_change_tests {
    use crate::filejobs::hands::*;

    /// A file is changed outside while Find marks places in it: the marks are of the new text, and a file that is not
    /// UTF-8 is taken over too.
    #[gpui::test]
    fn a_change_outside_moves_the_find_marks_and_reads_latin_1(cx: &mut gpui::TestAppContext) {
        let dir = project("editor-outside");
        let file = dir.join("a.c");
        std::fs::write(&file, "int count; // count\n").unwrap();
        let (k, cx) = open(cx, &dir);
        click(cx, "file a.c");
        let e = k.read_with(cx, |k, _| k.editor().cloned().expect("a.c is open"));
        k.update_in(cx, |k, w, cx| k.run_command("edit.find", w, cx));
        e.update(cx, |e, cx| {
            let q = e.find.as_ref().expect("Find is open").query.clone();
            q.update(cx, |i, cx| i.set("count", cx));
            e.look_again(cx);
        });
        std::fs::write(&file, b"\xb0C\n").unwrap();
        e.update(cx, |e, cx| {
            e.seen = Some(std::time::SystemTime::UNIX_EPOCH);
            e.look_at_disk(cx);
        });
        cx.run_until_parked();
        e.read_with(cx, |e, _| {
            assert_eq!(e.buffer.text(), "\u{b0}C\n");
            assert!(e.find.as_ref().is_some_and(|f| f.hits.is_empty()), "the marks of the old text stayed");
        });
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Another program adds a line at the top of a committed file that is open: the author of the old line 1 does not stand
    /// beside the new line 1, and only that one is marked. The degree sign is one byte, as in older headers: the line that has
    /// it did not change.
    #[gpui::test]
    fn a_change_outside_takes_the_notes_of_the_lines_along(cx: &mut gpui::TestAppContext) {
        use crate::editor::Mark;
        let dir = repo("editor-outside-notes");
        let file = dir.join("t.h");
        std::fs::write(&file, b"/* \xb0C */\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "second"]);
        let (k, cx) = open(cx, &dir);
        click(cx, "file t.h");
        let e = k.read_with(cx, |k, _| k.editor().cloned().expect("t.h is open"));
        assert!(crate::rows4::wait(cx, |cx| e.read_with(cx, |e, _| e.blame.len() == 1 && e.blame[0].is_some())), "who changed line 1 was not read");
        // A later time on the file than the read before.
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(&file, b"int x;\n/* \xb0C */\n").unwrap();
        k.update(cx, |k, cx| {
            k.refresh(cx);
            assert_eq!(e.read(cx).buffer.line(0), "int x;");
            assert!(e.read(cx).blame.is_empty(), "the author of the old line 1 stands beside the new one");
        });
        assert!(crate::rows4::wait(cx, |cx| e.read_with(cx, |e, _| e.blame.len() == 2 && !e.marks.is_empty())), "they were not read again");
        e.read_with(cx, |e, _| assert!(e.blame[0].is_none() && e.blame[1].is_some() && e.marks == [(0, Mark::Added)]));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A Greek mu does not fit in a Windows-1252 file. The refusal names steps that work in Kernel, and they are done here.
    #[gpui::test]
    fn a_letter_that_does_not_fit_is_refused_with_a_way_that_works(cx: &mut gpui::TestAppContext) {
        use quarter_code::Pos;
        let dir = project("editor-letter");
        let file = dir.join("u.txt");
        std::fs::write(&file, b"\xb0C\n").unwrap();
        let (k, cx) = open(cx, &dir);
        click(cx, "file u.txt");
        let e = k.read_with(cx, |k, _| k.editor().cloned().expect("u.txt is open"));
        let mu = || vec![(Pos { line: 0, col: 0 }..Pos { line: 0, col: 0 }, "\u{3bc}".to_string())];
        e.update(cx, |e, cx| e.change(mu(), cx));
        k.update(cx, |k, cx| k.save(cx));
        cx.run_until_parked();
        let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone()).unwrap_or_default());
        assert!(said.contains("Take that letter out and save.") && said.contains("change the file to UTF-8 in another program after that"), "{said}");
        assert_eq!(std::fs::read(&file).unwrap(), b"\xb0C\n");
        e.update(cx, |e, cx| e.take_back(cx));
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(&file, "\u{b0}C\n").unwrap();
        k.update(cx, |k, cx| k.refresh(cx));
        e.update(cx, |e, cx| e.change(mu(), cx));
        k.update(cx, |k, cx| k.save(cx));
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "\u{3bc}\u{b0}C\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Three lines, one of them with the line end of Windows. It is said when the file opens, and when another program makes one so.
    #[gpui::test]
    fn a_file_with_two_kinds_of_line_end_says_what_a_save_does(cx: &mut gpui::TestAppContext) {
        let dir = project("editor-mixed");
        let (file, later) = (dir.join("m.txt"), dir.join("n.txt"));
        std::fs::write(&file, "a\nb\nc\r\n").unwrap();
        std::fs::write(&later, "a\r\nb\r\n").unwrap();
        let (k, cx) = open(cx, &dir);
        let said = |k: &gpui::Entity<crate::state::Kernel>, cx: &mut gpui::VisualTestContext| {
            let n = k.update(cx, |k, _| k.notice.take());
            n.map(|n| format!("{} {}", n.text, n.detail.unwrap_or_default())).unwrap_or_default()
        };
        click(cx, "file m.txt");
        let words = said(&k, cx);
        assert!(words.contains("m.txt has both LF and CRLF line ends.") && words.contains("A save writes LF"), "{words}");
        click(cx, "file n.txt");
        let words = said(&k, cx);
        assert!(!words.contains("line end"), "{words}");
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(&later, "a\r\nb\r\nc\n").unwrap();
        k.update(cx, |k, cx| k.refresh(cx));
        cx.run_until_parked();
        let words = said(&k, cx);
        assert!(words.contains("n.txt") && words.contains("A save here writes CRLF"), "{words}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The file changed between the moment it was read and the moment its page was made: that is a change, a save by itself does
    /// not write over it, and the new text is taken over.
    #[gpui::test]
    fn a_change_while_the_file_was_opened_is_seen(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        let dir = project("editor-opening");
        let file = dir.join("a.c");
        std::fs::write(&file, "new text\n").unwrap();
        let (k, cx) = open(cx, &dir);
        let theme = k.read_with(cx, |k, _| k.theme.clone());
        let e = cx.update(|_, cx| cx.new(|cx| crate::editor::Editor::open(&file, Some(std::time::SystemTime::UNIX_EPOCH), "old text\n", theme, cx)));
        e.update(cx, |e, cx| {
            assert!(e.changed_outside() && !e.save(false, false, cx));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "new text\n");
            e.look_at_disk(cx);
            assert!(e.buffer.text() == "new text\n" && !e.changed_outside());
        });
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

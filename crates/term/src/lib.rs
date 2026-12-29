#![doc = include_str!("../README.md")]

mod events;
mod input;
mod links;
mod pty;
mod screen;
mod text;

pub use events::{TermColors, TermEvent};
pub use input::{Key, KeyPress, MouseAction, MouseButton, MouseEvent};
pub use links::{Link, LinkTarget, inside};
pub use screen::{Cell, Color, Cursor, CursorShape, Screen};
pub use text::{MAX_MATCHES, Match};

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term, TermMode};

use events::{Proxy, Shared, lock};

/// The grid and the system both fail on sizes outside these. No screen is larger.
const MAX_SIDE: u16 = 2_000;
/// Each line of history costs up to 24 bytes a column, so this is about half a gigabyte at 200 columns.
pub const MAX_SCROLLBACK: usize = 100_000;
/// How long a selection whose line was cleared waits for the same text to be drawn there again.
const REDRAWN_WITHIN: Duration = Duration::from_secs(2);
/// The longest selection, in lines, whose text is remembered for that. A longer one would cost each frame.
const REMEMBERED_LINES: i32 = 2_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermConfig {
    /// None is the person's shell. On Windows that is pwsh, then powershell, then cmd.
    pub program: Option<String>,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Added to this process's own environment, and last, so it wins over TERM and the rest.
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    /// Lines kept above the screen, at most `MAX_SCROLLBACK`.
    pub scrollback: usize,
}

impl Default for TermConfig {
    fn default() -> TermConfig {
        TermConfig { program: None, args: vec![], cwd: None, env: vec![], cols: 80, rows: 24, scrollback: 10_000 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    Simple,
    /// Whole words, for a double click.
    Word,
    /// Whole lines, wrapped rows included, for a triple click.
    Line,
    /// A rectangle.
    Block,
}

/// What the person marked, kept beside the selection of alacritty. That one is dropped as soon as a line of it is cleared,
/// also to draw the same text there again. The console of Windows does that on its own, and so do programs that draw their
/// screen again and again. The copy key then had nothing.
struct Marked {
    kind: SelectionType,
    /// Where the press was.
    anchor: Point,
    backwards: bool,
    /// What was last seen marked, and its text.
    seen: Option<(SelectionRange, String)>,
    /// On the screen of a full-screen program.
    alt: bool,
    lost: Option<Instant>,
}

impl Marked {
    /// Notes what is marked now. When the program took it, marks it again once the same text stands in the same place.
    fn keep(&mut self, term: &mut Term<Proxy>) {
        if let Some(selection) = &term.selection {
            if let Some(range) = selection.to_range(term) {
                self.anchor = if self.backwards { range.end } else { range.start };
                let short = range.end.line.0 - range.start.line.0 < REMEMBERED_LINES;
                self.seen = short.then(|| (range, text::selected_text(term.grid(), &range)));
                self.lost = None;
            }
            return;
        }
        if self.lost.get_or_insert_with(Instant::now).elapsed() > REDRAWN_WITHIN {
            self.seen = None;
        }
        let Some((range, was)) = &self.seen else { return };
        let same_screen = self.alt == term.mode().contains(TermMode::ALT_SCREEN);
        if same_screen && !was.trim().is_empty() && inside_grid(term, range.start) && inside_grid(term, range.end) && text::selected_text(term.grid(), range) == *was {
            let kind = if range.is_block { SelectionType::Block } else { SelectionType::Simple };
            let mut selection = Selection::new(kind, range.start, Side::Left);
            selection.update(range.end, Side::Right);
            term.selection = Some(selection);
            self.lost = None;
        }
    }
}

fn inside_grid(term: &Term<Proxy>, at: Point) -> bool {
    let top = -(term.grid().history_size() as i32);
    (top..term.screen_lines() as i32).contains(&at.line.0) && at.column.0 < term.columns()
}

/// A running program and its screen. Every function may be called from any thread, also from
/// inside the event function.
pub struct Terminal {
    term: Arc<FairMutex<Term<Proxy>>>,
    shared: Arc<Shared>,
    to_child: EventLoopSender,
    pid: Option<u32>,
    /// Says when the child is gone and its thread is done.
    finished: Mutex<Receiver<()>>,
    /// The thread that runs the owner's event function.
    events: ThreadId,
    last_mouse: Mutex<Option<MouseEvent>>,
    /// Always locked after `term`.
    marked: Mutex<Option<Marked>>,
}

struct Size(WindowSize);

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }
    fn screen_lines(&self) -> usize {
        self.0.num_lines.into()
    }
    fn columns(&self) -> usize {
        self.0.num_cols.into()
    }
}

/// Two columns at least, because a wide character needs them. The cell size is held down because
/// the system is told the whole window in pixels, in 16 bits.
fn window_size(cols: u16, rows: u16, cell_width: u16, cell_height: u16) -> WindowSize {
    let (num_cols, num_lines) = (cols.clamp(2, MAX_SIDE), rows.clamp(1, MAX_SIDE));
    WindowSize {
        num_cols,
        num_lines,
        cell_width: cell_width.min(u16::MAX / num_cols),
        cell_height: cell_height.min(u16::MAX / num_lines),
    }
}

impl Terminal {
    /// Starts the program. `on_event` runs on a thread of its own, one call at a time.
    pub fn spawn(config: TermConfig, on_event: impl Fn(TermEvent) + Send + Sync + 'static) -> Result<Terminal, String> {
        let size = window_size(config.cols, config.rows, 0, 0);
        let child = pty::spawn(&config, size)?;
        let pid = child.pid();
        let shared = Arc::new(Shared::new(size));
        let proxy = Proxy(shared.clone());
        let options = Config { scrolling_history: config.scrollback.min(MAX_SCROLLBACK), ..Config::default() };
        let term = Arc::new(FairMutex::new(Term::new(options, &Size(size), proxy.clone())));
        let reader = EventLoop::new(term.clone(), proxy, child, true, false)
            .map_err(|e| format!("could not watch the terminal: {e}"))?;
        let to_child = reader.channel();
        let _ = shared.to_child.set(to_child.clone());

        let failed = |e: std::io::Error| format!("could not start a thread for the terminal: {e}");
        let teller = shared.clone();
        let events = thread::Builder::new().name("terminal events".into()).spawn(move || teller.deliver(on_event));
        let events = events.map_err(failed)?.thread().id();

        let (done, finished) = channel();
        let ended = shared.clone();
        let supervisor = thread::Builder::new().name("terminal end".into()).spawn(move || {
            // The reader hands back the child when it ends. Letting go of it ends the child, if it
            // still runs, and closes the terminal.
            drop(reader.spawn().join());
            ended.exited();
            let _ = done.send(());
        });
        if let Err(e) = supervisor {
            shared.stop();
            return Err(failed(e));
        }
        let (finished, last_mouse) = (Mutex::new(finished), Mutex::new(None));
        Ok(Terminal { term, shared, to_child, pid, finished, events, last_mouse, marked: Mutex::new(None) })
    }

    /// Sends bytes to the program as they are.
    pub fn write(&self, bytes: &[u8]) {
        self.shared.send(bytes.to_vec());
    }

    /// Sends text as a paste: line ends become Enter, control characters are left out, and it is
    /// marked as a paste when the program asked for that.
    pub fn paste(&self, text: &str) {
        let mode = self.mode();
        self.scroll_to_bottom();
        self.shared.send(input::encode_paste(text, mode));
    }

    /// Sends a key as xterm would. False when it means nothing to a terminal: let the app have it.
    pub fn key(&self, press: &KeyPress) -> bool {
        let Some(bytes) = input::encode_key(press, self.mode()) else {
            return false;
        };
        self.scroll_to_bottom();
        self.shared.send(bytes);
        true
    }

    /// Sends a mouse event if the program asked for it. False means the mouse is the app's, to
    /// select and scroll with. By custom shift also gives it to the app: then do not call this.
    pub fn mouse(&self, event: &MouseEvent) -> bool {
        let Some(bytes) = input::encode_mouse(event, self.mode()) else {
            return false;
        };
        // A program hears about a move once per cell, not once per pixel.
        let repeated = lock(&self.last_mouse).replace(*event) == Some(*event);
        if !(repeated && event.action == MouseAction::Move) {
            self.shared.send(bytes);
        }
        true
    }

    /// Tells the program that the window got or lost the keyboard, if it asked.
    pub fn focus(&self, focused: bool) {
        if self.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.write(if focused { b"\x1b[I" } else { b"\x1b[O" });
        }
    }

    /// The colours to answer with when a program asks. Until this is called it gets no answer.
    pub fn set_colors(&self, colors: TermColors) {
        *lock(&self.shared.colors) = Some(colors);
    }

    /// The cell size is in pixels and is only passed on to programs that draw pictures.
    pub fn resize(&self, cols: u16, rows: u16, cell_width: u16, cell_height: u16) {
        let size = window_size(cols, rows, cell_width, cell_height);
        let same = |a: &WindowSize| {
            let parts = |s: &WindowSize| (s.num_cols, s.num_lines, s.cell_width, s.cell_height);
            parts(a) == parts(&size)
        };
        let mut term = self.term.lock();
        {
            let mut current = lock(&self.shared.size);
            if same(&current) {
                return;
            }
            *current = size;
        }
        term.resize(Size(size));
        // Sent with the lock held, so that two resizes reach the child in the same order.
        let _ = self.to_child.send(Msg::Resize(size));
        drop(term);
        self.shared.changed();
    }

    /// Up into the history for a positive number, down for a negative one. A full-screen program
    /// has no history, so there it sends arrow keys, as xterm does for the wheel.
    pub fn scroll(&self, lines: i32) {
        let mut term = self.term.lock();
        let mode = *term.mode();
        if mode.contains(TermMode::ALT_SCREEN) {
            drop(term);
            if mode.contains(TermMode::ALTERNATE_SCROLL) {
                let press = KeyPress::new(if lines > 0 { Key::Up } else { Key::Down });
                let one = input::encode_key(&press, mode).unwrap_or_default();
                self.shared.send(one.repeat(lines.unsigned_abs().min(100) as usize));
            }
            return;
        }
        // Held to the size of the history: alacritty adds without checking.
        let limit = i32::try_from(term.grid().history_size()).unwrap_or(i32::MAX);
        term.scroll_display(Scroll::Delta(lines.clamp(-limit, limit)));
        drop(term);
        self.shared.changed();
    }

    /// Up into the history for a positive number, and never a key for the program: for a selection that is pulled past the edge.
    /// A full-screen program has no history, so there nothing moves.
    pub fn scroll_history(&self, lines: i32) {
        if !self.mode().contains(TermMode::ALT_SCREEN) {
            self.scroll(lines);
        }
    }

    pub fn scroll_to_bottom(&self) {
        let mut term = self.term.lock();
        if term.grid().display_offset() != 0 {
            term.scroll_display(Scroll::Bottom);
            drop(term);
            self.shared.changed();
        }
    }

    /// Brings a line into view, in the middle if it has to move. Lines count as in `Match`.
    pub fn scroll_to_line(&self, line: i32) {
        let mut term = self.term.lock();
        let (rows, offset) = (term.screen_lines() as i64, term.grid().display_offset() as i64);
        if (0..rows).contains(&(i64::from(line) + offset)) {
            return;
        }
        let wanted = (rows / 2 - i64::from(line)).clamp(0, term.grid().history_size() as i64);
        term.scroll_display(Scroll::Delta((wanted - offset) as i32));
        drop(term);
        self.shared.changed();
    }

    pub fn snapshot(&self) -> Screen {
        let title = lock(&self.shared.title).clone();
        let mut term = self.term.lock();
        self.restore(&mut term);
        screen::snapshot(&term, title)
    }

    /// Begins at a cell of the view. A simple or block selection is empty until the first update.
    pub fn selection_start(&self, row: usize, col: usize, kind: SelectionKind) {
        let kind = match kind {
            SelectionKind::Simple => SelectionType::Simple,
            SelectionKind::Word => SelectionType::Semantic,
            SelectionKind::Line => SelectionType::Lines,
            SelectionKind::Block => SelectionType::Block,
        };
        let mut term = self.term.lock();
        let at = point(&term, row, col);
        term.selection = Some(Selection::new(kind, at, Side::Left));
        self.mark(&mut term, kind, at);
        drop(term);
        self.shared.changed();
    }

    /// Moves the end to a cell of the view. Both the first and the last cell are selected.
    pub fn selection_update(&self, row: usize, col: usize) {
        let mut term = self.term.lock();
        self.restore(&mut term);
        let at = point(&term, row, col);
        let mut marked = lock(&self.marked);
        if let Some(m) = marked.as_mut() {
            // The hand still holds it: a program that clears the line under it does not end the drag.
            if term.selection.is_none() && m.alt == term.mode().contains(TermMode::ALT_SCREEN) && inside_grid(&term, m.anchor) {
                term.selection = Some(Selection::new(m.kind, m.anchor, Side::Left));
            }
            m.backwards = at < m.anchor;
        }
        if let Some(selection) = &mut term.selection {
            selection.update(at, Side::Right);
            selection.include_all();
            if let Some(m) = marked.as_mut() {
                m.keep(&mut term);
            }
            drop((term, marked));
            self.shared.changed();
        }
    }

    /// Selects what a search found and brings it into view.
    pub fn select_match(&self, m: &Match) {
        self.scroll_to_line(m.start_line);
        let mut term = self.term.lock();
        // Output that came after the search can have moved the lines out of the history.
        let (top, bottom, last) = (-(term.grid().history_size() as i32), term.screen_lines() as i32 - 1, term.columns() - 1);
        if m.start_line < top || m.end_line > bottom || m.end_col == 0 {
            return;
        }
        let mut selection = Selection::new(SelectionType::Simple, Point::new(Line(m.start_line), Column(m.start_col.min(last))), Side::Left);
        selection.update(Point::new(Line(m.end_line), Column((m.end_col - 1).min(last))), Side::Right);
        term.selection = Some(selection);
        self.mark(&mut term, SelectionType::Simple, Point::new(Line(m.start_line), Column(m.start_col.min(last))));
        drop(term);
        self.shared.changed();
    }

    pub fn selection_clear(&self) {
        let mut term = self.term.lock();
        *lock(&self.marked) = None;
        if term.selection.take().is_some() {
            drop(term);
            self.shared.changed();
        }
    }

    /// Remembers a selection that was just made.
    fn mark(&self, term: &mut Term<Proxy>, kind: SelectionType, anchor: Point) {
        let alt = term.mode().contains(TermMode::ALT_SCREEN);
        let mut marked = Marked { kind, anchor, backwards: false, seen: None, alt, lost: None };
        marked.keep(term);
        *lock(&self.marked) = Some(marked);
    }

    /// Puts back what the person marked, when the program only drew it again. Every look at the selection asks first.
    fn restore(&self, term: &mut Term<Proxy>) {
        if let Some(m) = lock(&self.marked).as_mut() {
            m.keep(term);
        }
    }

    /// None when nothing is selected. Wrapped rows come out as one line.
    pub fn selected_text(&self) -> Option<String> {
        let mut term = self.term.lock();
        self.restore(&mut term);
        let range = term.selection.as_ref()?.to_range(&term)?;
        Some(text::selected_text(term.grid(), &range))
    }

    /// Finds plain text in the history and the screen, oldest first, at most `MAX_MATCHES`. Capital
    /// letters matter only if the query has one. New output moves lines, so search again on `Changed`.
    pub fn search(&self, query: &str) -> Vec<Match> {
        text::search(self.term.lock().grid(), query)
    }

    /// What can be opened on a row of the view. An address that wraps is found whole from each of its rows.
    pub fn links(&self, row: usize) -> Vec<Link> {
        /// How many rows one address or path may take.
        const REACH: usize = 20;
        let term = self.term.lock();
        let grid = term.grid();
        if row >= grid.screen_lines() {
            return vec![];
        }
        let line = point(&term, row, 0).line.0;
        let cols = grid.columns();
        // Links the program marked itself (OSC 8) come first: they say what they mean.
        let mut found: Vec<Link> = Vec::new();
        for col in 0..cols {
            let uri = grid[Line(line)][Column(col)].hyperlink().map(|h| h.uri().to_string());
            let Some(uri) = uri.filter(|u| links::is_safe_url(u)) else { continue };
            let target = LinkTarget::Url(uri);
            match found.last_mut().filter(|l| l.range.end == col && l.target == target) {
                Some(link) => link.range.end = col + 1,
                None => found.push(Link { range: col..col + 1, target }),
            }
        }
        let whole = text::line_around(grid, line, REACH);
        for (bytes, target) in links::find(&whole.text) {
            let Some(at) = whole.locate(bytes) else { continue };
            if !(at.start_line..=at.end_line).contains(&line) {
                continue;
            }
            let start = if at.start_line == line { at.start_col } else { 0 };
            let end = if at.end_line == line { at.end_col } else { cols };
            if found.iter().all(|l| l.range.end <= start || end <= l.range.start) {
                found.push(Link { range: start..end, target });
            }
        }
        found.sort_by_key(|l| l.range.start);
        found
    }

    /// Empties the history and moves the line with the cursor to the top. Does nothing to a full-screen program.
    pub fn clear(&self) {
        let mut term = self.term.lock();
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        term.selection = None;
        *lock(&self.marked) = None;
        // The console host on Windows keeps a screen of its own, and moving ours would put the two
        // out of step. There the shell is asked to clear instead.
        if !cfg!(windows) {
            let (cursor, rows) = (term.grid().cursor.point.line, term.screen_lines() as i32);
            if cursor.0 > 0 {
                let grid = term.grid_mut();
                grid.scroll_up(&(Line(0)..Line(rows)), cursor.0 as usize);
                grid.cursor.point.line = Line(0);
            }
        }
        term.grid_mut().clear_history();
        drop(term);
        if cfg!(windows) {
            self.write(b"\x0c");
        }
        self.shared.changed();
    }

    /// Ends the program: first politely, then by force after a quarter of a second. `Exited` follows.
    pub fn kill(&self) {
        let _ = self.to_child.send(Msg::Shutdown);
    }

    pub fn is_running(&self) -> bool {
        self.shared.running.load(Ordering::Acquire)
    }

    pub fn process_id(&self) -> Option<u32> {
        self.pid.filter(|_| self.is_running())
    }

    /// The folder the shell is in now. Linux and macOS only; None on Windows.
    pub fn working_folder(&self) -> Option<PathBuf> {
        pty::working_folder(self.process_id()?)
    }

    /// True when the program wants clicks itself.
    pub fn wants_mouse(&self) -> bool {
        self.mode().intersects(TermMode::MOUSE_MODE)
    }

    fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }
}

/// A cell of the view as a place in the grid, held inside it.
fn point(term: &Term<Proxy>, row: usize, col: usize) -> Point {
    let grid = term.grid();
    let row = row.min(grid.screen_lines() - 1) as i32;
    Point::new(Line(row - grid.display_offset() as i32), Column(col.min(grid.columns() - 1)))
}

impl Drop for Terminal {
    /// Ends the child and waits until it is gone. That takes a few milliseconds, and never more
    /// than a second, whatever the child does.
    fn drop(&mut self) {
        self.shared.stop();
        self.kill();
        // Dropped from inside the event function: that thread must not wait for anything.
        if thread::current().id() != self.events {
            let _ = lock(&self.finished).recv_timeout(Duration::from_secs(1));
        }
    }
}

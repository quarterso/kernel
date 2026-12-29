//! The screen read as text: whole lines put back together from wrapped rows, search, and copying.

use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::selection::SelectionRange;
use alacritty_terminal::term::cell::{Cell, Flags, LineLength};
use regex::RegexBuilder;

/// Enough to step through. Past this a search for one letter would only cost memory.
pub const MAX_MATCHES: usize = 10_000;

/// A found piece of text. Lines count from the top of the live screen: 0 is its first row and
/// history is negative. Add `Screen::display_offset` to get the row in view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub start_line: i32,
    pub start_col: usize,
    /// Not the same as `start_line` when the text wraps.
    pub end_line: i32,
    /// The column after the last one.
    pub end_col: usize,
}

/// One line as the program wrote it, with the cell each byte came from.
pub(crate) struct WholeLine {
    pub text: String,
    /// For each cell: where its text begins, its line, its column, and its width.
    cells: Vec<(usize, i32, usize, usize)>,
}

impl WholeLine {
    fn cell_at(&self, byte: usize) -> Option<(i32, usize, usize)> {
        let after = self.cells.partition_point(|c| c.0 <= byte);
        let (_, line, col, width) = *self.cells.get(after.checked_sub(1)?)?;
        Some((line, col, width))
    }

    /// Where a piece of `text` is on the grid.
    pub fn locate(&self, range: std::ops::Range<usize>) -> Option<Match> {
        let (start_line, start_col, _) = self.cell_at(range.start)?;
        let (end_line, end_col, width) = self.cell_at(range.end.checked_sub(1)?.max(range.start))?;
        Some(Match { start_line, start_col, end_line, end_col: end_col + width })
    }
}

fn wraps(grid: &Grid<Cell>, line: i32) -> bool {
    grid[Line(line)][grid.last_column()].flags.contains(Flags::WRAPLINE)
}

/// Reads from `line` to the end of the wrapped line, at most `max_rows` rows. Also gives the next line.
fn read_line(grid: &Grid<Cell>, mut line: i32, max_rows: usize) -> (WholeLine, i32) {
    let mut whole = WholeLine { text: String::new(), cells: Vec::new() };
    let last = grid.bottommost_line().0;
    for _ in 0..max_rows {
        for col in 0..grid.columns() {
            let cell = &grid[Line(line)][Column(col)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            whole.cells.push((whole.text.len(), line, col, width));
            whole.text.push(if cell.c.is_control() { ' ' } else { cell.c });
            whole.text.extend(cell.zerowidth().unwrap_or_default());
        }
        let more = wraps(grid, line) && line < last;
        line += 1;
        if !more {
            break;
        }
    }
    whole.text.truncate(whole.text.trim_end().len());
    (whole, line)
}

/// The whole line that this row is a part of, looking at most `reach` rows each way.
pub(crate) fn line_around(grid: &Grid<Cell>, line: i32, reach: usize) -> WholeLine {
    let top = grid.topmost_line().0.max(line.saturating_sub(reach as i32));
    let mut first = line;
    while first > top && wraps(grid, first - 1) {
        first -= 1;
    }
    read_line(grid, first, (line - first) as usize + 1 + reach).0
}

/// Plain text, from the oldest line to the newest. Capital letters matter only if the query has one.
pub(crate) fn search(grid: &Grid<Cell>, query: &str) -> Vec<Match> {
    let mut found = Vec::new();
    let any_case = !query.chars().any(char::is_uppercase);
    // Only a query of many megabytes fails to build, and no screen holds one.
    let built = RegexBuilder::new(&regex::escape(query)).case_insensitive(any_case).build();
    let Some(regex) = built.ok().filter(|_| !query.is_empty()) else {
        return found;
    };
    let (mut line, last) = (grid.topmost_line().0, grid.bottommost_line().0);
    while line <= last {
        let (whole, next) = read_line(grid, line, usize::MAX);
        for hit in regex.find_iter(&whole.text) {
            found.extend(whole.locate(hit.range()));
            if found.len() >= MAX_MATCHES {
                return found;
            }
        }
        line = next;
    }
    found
}

/// What a person expects from copying: wrapped rows joined, no spaces at the line ends, tabs kept.
pub(crate) fn selected_text(grid: &Grid<Cell>, range: &SelectionRange) -> String {
    let mut out = String::new();
    let last_col = grid.last_column().0;
    for line in range.start.line.0..=range.end.line.0 {
        let first = if range.is_block || line == range.start.line.0 { range.start.column.0 } else { 0 };
        let end = if range.is_block || line == range.end.line.0 { range.end.column.0 } else { last_col };
        let row = &grid[Line(line)];
        let begin = out.len();
        let mut in_tab = false;
        for col in first..=end.min(last_col) {
            let cell = &row[Column(col)];
            // A tab fills the cells up to its stop with spaces. They are the tab.
            in_tab = in_tab && col % 8 != 0 && cell.c == ' ';
            if in_tab || cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                // Only the second half was selected: the person still means the character.
                if col != first || col == 0 {
                    continue;
                }
                let whole = &row[Column(col - 1)];
                out.push(whole.c);
                out.extend(whole.zerowidth().unwrap_or_default());
                continue;
            }
            in_tab = cell.c == '\t';
            out.push(cell.c);
            out.extend(cell.zerowidth().unwrap_or_default());
        }
        let joined = !range.is_block && wraps(grid, line);
        if !joined && (range.is_block || end + 1 >= row.line_length().0) {
            out.truncate(begin + out[begin..].trim_end().len());
        }
        if !joined && line != range.end.line.0 {
            out.push('\n');
        }
    }
    // Empty rows below the text would each press Enter when pasted.
    out.truncate(out.trim_end_matches('\n').len());
    out
}

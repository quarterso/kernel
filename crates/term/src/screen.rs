//! The picture of the terminal that a window draws.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell as GridCell, Flags};
use alacritty_terminal::term::{Term, TermMode, color::Colors};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, CursorShape as AnsiShape, NamedColor};

/// Accents on one character. Real text needs a few; a hostile file can pile up thousands.
const MAX_COMBINING: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Color {
    /// The theme's own foreground or background.
    #[default]
    Default,
    /// 0 to 15 are the theme's colours, the rest are the fixed xterm ones.
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// A space when the cell is empty.
    pub text: char,
    /// Accents and joiners that belong on `text`.
    pub combining: String,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub dim: bool,
    /// Draw with the foreground and background swapped. The colours above are not swapped yet.
    pub inverse: bool,
    /// Draw the background only.
    pub hidden: bool,
    /// This character takes this cell and the next one, which is a `wide_spacer`.
    pub wide: bool,
    pub wide_spacer: bool,
    pub selected: bool,
}

impl Default for Cell {
    fn default() -> Cell {
        Cell {
            text: ' ',
            combining: String::new(),
            fg: Color::Default,
            bg: Color::Default,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            dim: false,
            inverse: false,
            hidden: false,
            wide: false,
            wide_spacer: false,
            selected: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Underline,
    Beam,
    HollowBlock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    pub shape: CursorShape,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    pub cols: usize,
    pub rows: usize,
    /// `rows` rows of `cols` cells, from the top of what is shown.
    pub cells: Vec<Vec<Cell>>,
    /// None when the program hid it or it is scrolled out of view.
    pub cursor: Option<Cursor>,
    /// How many lines up from the bottom the view is.
    pub display_offset: usize,
    /// How many lines there are above the live screen.
    pub history: usize,
    pub alt_screen: bool,
    pub title: String,
}

impl Screen {
    /// One row as text, without the empty end.
    pub fn row_text(&self, row: usize) -> String {
        let mut text = String::new();
        for cell in self.cells.get(row).into_iter().flatten().filter(|c| !c.wide_spacer) {
            text.push(cell.text);
            text.push_str(&cell.combining);
        }
        text.truncate(text.trim_end().len());
        text
    }

    /// The whole view as text, one line per row, without the empty rows at the end.
    pub fn text(&self) -> String {
        let rows: Vec<String> = (0..self.rows).map(|r| self.row_text(r)).collect();
        rows.join("\n").trim_end_matches('\n').to_string()
    }
}

fn color(color: AnsiColor, changed: &Colors) -> Color {
    let (index, plain) = match color {
        AnsiColor::Spec(rgb) => return Color::Rgb(rgb.r, rgb.g, rgb.b),
        AnsiColor::Indexed(n) => (usize::from(n), Color::Indexed(n)),
        AnsiColor::Named(name) => {
            let n = name as usize;
            const DIM: usize = NamedColor::DimBlack as usize;
            match n {
                0..=15 => (n, Color::Indexed(n as u8)),
                // The cell is marked dim as well, so the plain colour is enough.
                DIM..=266 => (n - DIM, Color::Indexed((n - DIM) as u8)),
                _ => (n, Color::Default),
            }
        }
    };
    // A program can change what a colour number means (OSC 4, 10, 11).
    changed[index].map_or(plain, |rgb| Color::Rgb(rgb.r, rgb.g, rgb.b))
}

fn cell(from: &GridCell, colors: &Colors, selected: bool) -> Cell {
    let has = |flag| from.flags.intersects(flag);
    Cell {
        // A tab stays in the grid so that copying can give it back. It looks like a space.
        text: if from.c.is_control() { ' ' } else { from.c },
        combining: from.zerowidth().unwrap_or_default().iter().take(MAX_COMBINING).collect(),
        fg: color(from.fg, colors),
        bg: color(from.bg, colors),
        bold: has(Flags::BOLD),
        italic: has(Flags::ITALIC),
        underline: has(Flags::ALL_UNDERLINES),
        strike: has(Flags::STRIKEOUT),
        dim: has(Flags::DIM),
        inverse: has(Flags::INVERSE),
        hidden: has(Flags::HIDDEN),
        wide: has(Flags::WIDE_CHAR),
        wide_spacer: has(Flags::WIDE_CHAR_SPACER),
        selected,
    }
}

pub(crate) fn snapshot<T>(term: &Term<T>, title: String) -> Screen {
    let grid = term.grid();
    let (cols, rows, offset) = (grid.columns(), grid.screen_lines(), grid.display_offset());
    let selection = term.selection.as_ref().and_then(|s| s.to_range(term));
    let cells = (0..rows)
        .map(|row| {
            let line = Line(row as i32 - offset as i32);
            (0..cols)
                .map(|col| {
                    let point = Point::new(line, Column(col));
                    cell(&grid[point], term.colors(), selection.is_some_and(|s| s.contains(point)))
                })
                .collect()
        })
        .collect();
    let shape = match term.cursor_style().shape {
        AnsiShape::Block => Some(CursorShape::Block),
        AnsiShape::Underline => Some(CursorShape::Underline),
        AnsiShape::Beam => Some(CursorShape::Beam),
        AnsiShape::HollowBlock => Some(CursorShape::HollowBlock),
        AnsiShape::Hidden => None,
    };
    let at = grid.cursor.point;
    let row = at.line.0.max(0) as usize + offset;
    let shown = term.mode().contains(TermMode::SHOW_CURSOR) && row < rows;
    Screen {
        cols,
        rows,
        cells,
        cursor: shape.filter(|_| shown).map(|shape| Cursor { row, col: at.column.0.min(cols - 1), shape }),
        display_offset: offset,
        history: grid.history_size(),
        alt_screen: term.mode().contains(TermMode::ALT_SCREEN),
        title,
    }
}

//! What the commands of jobs 76, 78, 80, 115, 120, 131, 139, 141, 143 share: a strict table with quoted cells, and writing
//! a new file. A column that the command does not know is refused (a typo must not leave a column unread), and nothing is
//! ever written over a file that is there, or through a link.

use std::io::Write;
use std::path::Path;

use crate::field;

pub struct Sheet {
    pub name: String,
    head: Vec<String>,
    pub rows: Vec<Row>,
}

pub struct Row {
    pub line: usize,
    cells: Vec<String>,
}

pub fn read(path: &str, need: &[&str], may: &[&str]) -> Result<Sheet, String> {
    let name = field::name_of(path);
    parse(&field::read_text(path)?, &name, need, may)
}

pub fn parse(text: &str, name: &str, need: &[&str], may: &[&str]) -> Result<Sheet, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if !text.ends_with('\n') {
        return Err(format!("{name}: the last line has no line end. The file may be cut off: add a line end if it is whole"));
    }
    if !text.matches('"').count().is_multiple_of(2) {
        return Err(format!("{name}: a quote is not closed"));
    }
    let mut r = csv::ReaderBuilder::new().has_headers(true).flexible(true).trim(csv::Trim::All).comment(Some(b'#')).from_reader(text.as_bytes());
    let head: Vec<String> = r.headers().map_err(|e| format!("{name}: {e}"))?.iter().map(str::to_lowercase).collect();
    for (i, h) in head.iter().enumerate() {
        if !need.contains(&h.as_str()) && !may.contains(&h.as_str()) {
            return Err(format!("{name}: the column \"{h}\" is not one this command reads ({})", need.iter().chain(may).copied().collect::<Vec<_>>().join(", ")));
        }
        if head[..i].contains(h) {
            return Err(format!("{name}: the column {h} is there twice"));
        }
    }
    if let Some(n) = need.iter().find(|n| !head.iter().any(|h| h == *n)) {
        return Err(format!("{name}: the column {n} is missing"));
    }
    let mut rows = vec![];
    for rec in r.records() {
        let rec = rec.map_err(|e| format!("{name}: {e}"))?;
        let line = rec.position().map_or(0, |p| p.line() as usize);
        if rec.len() != head.len() {
            return Err(format!("{name}: line {line}: {} cells, the heading has {}", rec.len(), head.len()));
        }
        rows.push(Row { line, cells: rec.iter().map(str::to_string).collect() });
    }
    if rows.is_empty() {
        return Err(format!("{name}: a heading and no rows"));
    }
    Ok(Sheet { name: name.to_string(), head, rows })
}

impl Sheet {
    /// The cell of a row, empty when the column is not in the file.
    pub fn get<'a>(&self, row: &'a Row, column: &str) -> &'a str {
        self.head.iter().position(|h| h == column).map_or("", |i| row.cells[i].as_str())
    }
    pub fn has(&self, column: &str) -> bool {
        self.head.iter().any(|h| h == column)
    }
}

/// Writes a file that is not there yet. A file or a link of that name is left alone.
pub fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| format!("{} is not written: {e}. A file that is there is never written over", path.display()))?;
    f.write_all(bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Writes a file whole and puts it in its place. The half that is written first is always a new file: a link of its name that a
/// project brings would lead the text into any file of the person. A link in the place itself is replaced, not followed.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut name = path.file_name().ok_or_else(|| format!("{} is not the name of a file", path.display()))?.to_os_string();
    name.push(format!(".{}.part", std::process::id()));
    let part = path.with_file_name(name);
    // Takes a link away, and never what it points at.
    let _ = std::fs::remove_file(&part);
    write_new(&part, bytes).and_then(|()| std::fs::rename(&part, path).map_err(|e| format!("{}: {e}", path.display()))).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}

/// Text for a cell of a Markdown table: one line, and a bar does not end the cell.
pub fn md(s: &str) -> String {
    s.replace(['\n', '\r'], " ").replace('|', "\\|")
}

/// The items of a cell, between semicolons.
pub fn items(s: &str) -> Vec<&str> {
    s.split(';').map(str::trim).filter(|x| !x.is_empty()).collect()
}

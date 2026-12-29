//! Tables in files: SQLite databases, CSV and TSV. Only read, a page at a time, so a big file opens at once.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub rows: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    pub columns: Vec<String>,
    /// `None` is SQL's NULL.
    pub rows: Vec<Vec<Option<String>>>,
    /// Is a column mostly numbers? Then it is drawn to the right.
    pub numeric: Vec<bool>,
    /// There are more rows after these.
    pub more: bool,
}

/// One cell is never longer than this on screen.
const CELL: usize = 300;

pub fn is_sqlite(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0; 16];
    File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == b"SQLite format 3\0"
}

fn open(path: &Path) -> Result<Connection, String> {
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(|e| e.to_string())?;
    c.busy_timeout(std::time::Duration::from_secs(2)).map_err(|e| e.to_string())?;
    Ok(c)
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub fn tables(path: &Path) -> Result<Vec<Table>, String> {
    let c = open(path)?;
    let mut q = c.prepare("select name from sqlite_schema where type in ('table', 'view') and name not like 'sqlite_%' order by name").map_err(|e| e.to_string())?;
    let names: Vec<String> = q.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?.filter_map(Result::ok).collect();
    Ok(names.into_iter().map(|name| Table { rows: c.query_row(&format!("select count(*) from {}", quoted(&name)), [], |r| r.get::<_, i64>(0)).map_or(0, |n| u64::try_from(n).unwrap_or(0)), name }).collect())
}

pub fn table_page(path: &Path, table: &str, from: usize, limit: usize) -> Result<Page, String> {
    let c = open(path)?;
    let mut q = c.prepare(&format!("select * from {} limit ?1 offset ?2", quoted(table))).map_err(|e| e.to_string())?;
    let columns: Vec<String> = q.column_names().into_iter().map(String::from).collect();
    let n = columns.len();
    let mut rows = vec![];
    let mut got = q.query([limit as i64 + 1, from as i64]).map_err(|e| e.to_string())?;
    while let Some(r) = got.next().map_err(|e| e.to_string())? {
        rows.push((0..n).map(|i| r.get_ref(i).map(cell).unwrap_or(None)).collect());
    }
    Ok(finish(columns, rows, limit))
}

fn cell(v: ValueRef) -> Option<String> {
    Some(match v {
        ValueRef::Null => return None,
        ValueRef::Integer(i) => i.to_string(),
        ValueRef::Real(f) => f.to_string(),
        ValueRef::Text(t) => short(&String::from_utf8_lossy(t)),
        ValueRef::Blob(b) => format!("{} bytes", b.len()),
    })
}

fn short(t: &str) -> String {
    let one = t.replace(['\n', '\r', '\t'], " ");
    if one.chars().count() > CELL { one.chars().take(CELL).collect::<String>() + "…" } else { one }
}

fn finish(columns: Vec<String>, mut rows: Vec<Vec<Option<String>>>, limit: usize) -> Page {
    let more = rows.len() > limit;
    rows.truncate(limit);
    let numeric = (0..columns.len())
        .map(|i| {
            let seen: Vec<&String> = rows.iter().take(200).filter_map(|r| r.get(i)?.as_ref()).filter(|v| !v.is_empty()).collect();
            !seen.is_empty() && seen.iter().filter(|v| v.parse::<f64>().is_ok()).count() * 10 >= seen.len() * 9
        })
        .collect();
    Page { columns, rows, numeric, more }
}

/// The first rows of a CSV or TSV file. The first row names the columns when it holds no numbers.
pub fn csv_page(path: &Path, limit: usize) -> Result<Page, String> {
    let mut first = String::new();
    BufReader::new(File::open(path).map_err(|e| e.to_string())?).read_line(&mut first).map_err(|e| e.to_string())?;
    // The sign that splits the first line most often is the one this file uses.
    let sign = [b',', b';', b'\t', b'|'].into_iter().max_by_key(|s| first.bytes().filter(|b| b == s).count()).unwrap_or(b',');
    let mut r = csv::ReaderBuilder::new().delimiter(sign).has_headers(false).flexible(true).from_path(path).map_err(|e| e.to_string())?;
    let mut rows: Vec<Vec<Option<String>>> = vec![];
    for rec in r.byte_records().take(limit + 2) {
        let rec = rec.map_err(|e| e.to_string())?;
        rows.push(rec.iter().map(|f| Some(short(String::from_utf8_lossy(f).trim_start_matches('\u{feff}')))).collect());
    }
    let wide = rows.iter().map(Vec::len).max().unwrap_or(0);
    let named = rows.first().is_some_and(|r| r.iter().flatten().all(|v| v.parse::<f64>().is_err()));
    let mut columns: Vec<String> = if named { rows.remove(0).into_iter().map(Option::unwrap_or_default).collect() } else { vec![] };
    for i in columns.len()..wide {
        columns.push(format!("Column {}", i + 1));
    }
    Ok(finish(columns, rows, limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("kernel-data-{}-{name}", std::process::id()))
    }

    #[test]
    fn a_database_is_read_by_page_and_never_written() {
        let p = file("a.db");
        let _ = std::fs::remove_file(&p);
        let c = Connection::open(&p).unwrap();
        c.execute_batch("create table \"odd \"\" name\"(id integer, note text, raw blob); create view v as select 1 as one;").unwrap();
        for i in 0..5 {
            c.execute("insert into \"odd \"\" name\" values (?1, ?2, x'0102')", rusqlite::params![i, if i == 2 { None } else { Some("a\nb") }]).unwrap();
        }
        drop(c);
        assert!(is_sqlite(&p));
        let t = tables(&p).unwrap();
        assert_eq!(t, [Table { name: "odd \" name".into(), rows: 5 }, Table { name: "v".into(), rows: 1 }]);
        let g = table_page(&p, &t[0].name, 1, 2).unwrap();
        assert_eq!((g.columns.join(","), g.more, g.numeric.clone()), ("id,note,raw".into(), true, vec![true, false, false]));
        assert_eq!(g.rows[0], [Some("1".into()), Some("a b".into()), Some("2 bytes".into())]);
        assert_eq!(g.rows[1][1], None);
        assert!(open(&p).unwrap().execute("delete from v", []).is_err());
        assert!(table_page(&p, "none; drop table v", 0, 1).is_err());
        std::fs::remove_file(p).unwrap();
    }

    // RUSTSEC-2026-0459 (CVE-2026-119375): SQLite before 3.54.0 can return memory it never set, with a -wal file.
    // Kernel opens databases that other people made, so the SQLite built into it must be 3.54.0 or newer.
    #[test]
    fn the_sqlite_inside_is_3_54_or_newer() {
        let said: String = Connection::open_in_memory().unwrap().query_row("select sqlite_version()", [], |r| r.get(0)).unwrap();
        let n: Vec<u32> = said.split('.').map(|p| p.parse().unwrap()).collect();
        assert!(n.len() >= 2 && (n[0], n[1]) >= (3, 54), "SQLite {said} is older than 3.54.0");
        assert!(rusqlite::version_number() >= 3_054_000, "SQLite {} is older than 3.54.0", rusqlite::version());
    }

    #[test]
    fn the_sign_and_the_names_of_a_csv_are_found() {
        let p = file("b.csv");
        std::fs::write(&p, "\u{feff}time;volts\n0;1.5\n1;\"2;5\"\n2\n").unwrap();
        let g = csv_page(&p, 10).unwrap();
        assert_eq!((g.columns.join(","), g.rows.len(), g.rows[1][1].clone(), g.more), ("time,volts".into(), 3, Some("2;5".into()), false));
        std::fs::write(&p, "1,2\n3,4\n").unwrap();
        assert_eq!(csv_page(&p, 1).unwrap().columns, ["Column 1", "Column 2"]);
        assert!(csv_page(&p, 1).unwrap().more);
        std::fs::write(&p, "").unwrap();
        assert!(csv_page(&p, 1).unwrap().rows.is_empty());
        std::fs::remove_file(p).unwrap();
    }
}

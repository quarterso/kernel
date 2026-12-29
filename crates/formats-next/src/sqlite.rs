//! A small read-only SQLite 3 file reader: header, schema, row counts and
//! row values. Follows the public file format (sqlite.org/fileformat.html).
//! No WAL replay: if the file is in WAL mode, committed rows still in the
//! `-wal` file are not seen, and the summary says so.

use std::collections::HashSet;

use crate::util::{get, u16be, u32be};
use crate::{bad, ReadError};

pub const MAGIC: &[u8] = b"SQLite format 3\0";

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(usize),
}

#[derive(Debug, Clone)]
pub struct SchemaEntry {
    pub kind: String,
    pub name: String,
    pub table: String,
    pub root: u32,
}

pub struct Db<'a> {
    b: &'a [u8],
    pub page_size: usize,
    usable: usize,
    pub page_count: u32,
    pub wal: bool,
    pub text_encoding: u32,
    pub user_version: u32,
    pub application_id: u32,
    pub sqlite_version: u32,
}

impl<'a> Db<'a> {
    pub fn open(b: &'a [u8]) -> Result<Self, ReadError> {
        if !b.starts_with(MAGIC) {
            return Err(bad("no SQLite magic"));
        }
        let ps = u16be(b, 16)? as usize;
        let page_size = if ps == 1 { 65536 } else { ps };
        if !(512..=65536).contains(&page_size) || !page_size.is_power_of_two() {
            return Err(bad(format!("bad page size {page_size}")));
        }
        let reserved = get(b, 20, 1)?[0] as usize;
        let header_pages = u32be(b, 28)?;
        let file_pages = (b.len() / page_size) as u32;
        let page_count = if header_pages == 0 { file_pages } else { header_pages.min(file_pages) };
        Ok(Db {
            b,
            page_size,
            usable: page_size - reserved,
            page_count,
            wal: get(b, 18, 1)?[0] == 2,
            text_encoding: u32be(b, 56)?,
            user_version: u32be(b, 60)?,
            application_id: u32be(b, 68)?,
            sqlite_version: u32be(b, 96)?,
        })
    }

    fn page(&self, n: u32) -> Result<&'a [u8], ReadError> {
        if n == 0 || n > self.page_count {
            return Err(bad(format!("page {n} out of range")));
        }
        get(self.b, (n as usize - 1) * self.page_size, self.page_size)
    }

    /// Walk a b-tree from `root`, calling `leaf` with each cell's payload
    /// (for table trees) or record (for index trees).
    fn walk(&self, root: u32, f: &mut dyn FnMut(Vec<u8>) -> Result<(), ReadError>) -> Result<(), ReadError> {
        let mut stack = vec![root];
        let mut seen = HashSet::new();
        while let Some(pn) = stack.pop() {
            if !seen.insert(pn) {
                return Err(bad("b-tree loop"));
            }
            let page = self.page(pn)?;
            let h = if pn == 1 { 100 } else { 0 };
            let kind = get(page, h, 1)?[0];
            let ncells = u16be(page, h + 3)? as usize;
            let interior = kind == 0x02 || kind == 0x05;
            let ptrs = h + if interior { 12 } else { 8 };
            if interior {
                stack.push(u32be(page, h + 8)?);
            }
            for i in 0..ncells {
                let off = u16be(page, ptrs + 2 * i)? as usize;
                match kind {
                    0x0D => {
                        let (plen, a) = varint(page, off)?;
                        let (_rowid, b2) = varint(page, off + a)?;
                        f(self.payload(page, off + a + b2, plen as usize, true)?)?;
                    }
                    0x05 => stack.push(u32be(page, off)?),
                    0x0A => {
                        let (plen, a) = varint(page, off)?;
                        f(self.payload(page, off + a, plen as usize, false)?)?;
                    }
                    0x02 => {
                        stack.push(u32be(page, off)?);
                        let (plen, a) = varint(page, off + 4)?;
                        f(self.payload(page, off + 4 + a, plen as usize, false)?)?;
                    }
                    k => return Err(bad(format!("unknown b-tree page type {k:#x} on page {pn}"))),
                }
            }
        }
        Ok(())
    }

    /// A cell's full payload, following overflow pages.
    fn payload(&self, page: &[u8], at: usize, p: usize, table: bool) -> Result<Vec<u8>, ReadError> {
        let u = self.usable;
        let x = if table { u - 35 } else { ((u - 12) * 64 / 255) - 23 };
        if p <= x {
            return Ok(get(page, at, p)?.to_vec());
        }
        let m = ((u - 12) * 32 / 255) - 23;
        let k = m + ((p - m) % (u - 4));
        let local = if k <= x { k } else { m };
        let mut out = get(page, at, local)?.to_vec();
        let mut next = u32be(page, at + local)?;
        let mut guard = 0;
        while out.len() < p {
            guard += 1;
            if next == 0 || guard > self.page_count {
                return Err(bad("overflow chain cut short"));
            }
            let op = self.page(next)?;
            next = u32be(op, 0)?;
            let take = (p - out.len()).min(u - 4);
            out.extend_from_slice(get(op, 4, take)?);
        }
        Ok(out)
    }

    pub fn schema(&self) -> Result<Vec<SchemaEntry>, ReadError> {
        let mut out = Vec::new();
        self.walk(1, &mut |rec| {
            let v = record(&rec)?;
            let text = |i: usize| match v.get(i) {
                Some(Value::Text(t)) => t.clone(),
                _ => String::new(),
            };
            let root = match v.get(3) {
                Some(Value::Int(r)) => *r as u32,
                _ => 0,
            };
            out.push(SchemaEntry { kind: text(0), name: text(1), table: text(2), root });
            Ok(())
        })?;
        Ok(out)
    }

    /// Rows in a table (or entries in a WITHOUT ROWID table's index tree).
    pub fn count(&self, root: u32) -> Result<u64, ReadError> {
        let mut n = 0u64;
        self.walk(root, &mut |_| {
            n += 1;
            Ok(())
        })?;
        Ok(n)
    }

    /// Up to `limit` rows of a table, decoded. Order is b-tree order.
    pub fn rows(&self, root: u32, limit: usize) -> Result<Vec<Vec<Value>>, ReadError> {
        let mut out = Vec::new();
        self.walk(root, &mut |rec| {
            if out.len() < limit {
                out.push(record(&rec)?);
            }
            Ok(())
        })?;
        Ok(out)
    }
}

/// SQLite varint: 1 to 9 bytes, big-endian, 7 bits each except the ninth.
pub fn varint(b: &[u8], at: usize) -> Result<(u64, usize), ReadError> {
    let mut v = 0u64;
    for i in 0..9 {
        let c = *b.get(at + i).ok_or_else(|| bad("varint cut short"))? as u64;
        if i == 8 {
            return Ok(((v << 8) | c, 9));
        }
        v = (v << 7) | (c & 0x7F);
        if c & 0x80 == 0 {
            return Ok((v, i + 1));
        }
    }
    unreachable!()
}

pub fn record(rec: &[u8]) -> Result<Vec<Value>, ReadError> {
    let (hlen, n) = varint(rec, 0)?;
    let hlen = hlen as usize;
    let mut types = Vec::new();
    let mut at = n;
    while at < hlen {
        let (t, k) = varint(rec, at)?;
        types.push(t);
        at += k;
    }
    let mut body = hlen;
    let mut out = Vec::with_capacity(types.len());
    for t in types {
        let int = |len: usize, body: usize| -> Result<i64, ReadError> {
            let s = get(rec, body, len)?;
            let mut v: i64 = if s[0] & 0x80 != 0 { -1 } else { 0 };
            for x in s {
                v = (v << 8) | *x as i64;
            }
            Ok(v)
        };
        let (val, len) = match t {
            0 => (Value::Null, 0),
            1 => (Value::Int(int(1, body)?), 1),
            2 => (Value::Int(int(2, body)?), 2),
            3 => (Value::Int(int(3, body)?), 3),
            4 => (Value::Int(int(4, body)?), 4),
            5 => (Value::Int(int(6, body)?), 6),
            6 => (Value::Int(int(8, body)?), 8),
            7 => (Value::Real(f64::from_bits(int(8, body)? as u64)), 8),
            8 => (Value::Int(0), 0),
            9 => (Value::Int(1), 0),
            t if t >= 12 && t % 2 == 0 => {
                let l = ((t - 12) / 2) as usize;
                get(rec, body, l)?;
                (Value::Blob(l), l)
            }
            t if t >= 13 => {
                let l = ((t - 13) / 2) as usize;
                (Value::Text(String::from_utf8_lossy(get(rec, body, l)?).into_owned()), l)
            }
            t => return Err(bad(format!("reserved serial type {t}"))),
        };
        body += len;
        out.push(val);
    }
    Ok(out)
}

//! Just enough FlatBuffers reading for Arrow IPC metadata.

use crate::util::{get, i32le, u16le, u32le};
use crate::{bad, ReadError};

#[derive(Clone, Copy)]
pub struct Table<'a> {
    pub b: &'a [u8],
    pub pos: usize,
}

impl<'a> Table<'a> {
    pub fn root(b: &'a [u8]) -> Result<Self, ReadError> {
        let off = u32le(b, 0)? as usize;
        Ok(Table { b, pos: off })
    }

    fn field_off(&self, i: usize) -> Result<Option<usize>, ReadError> {
        let vt = (self.pos as i64 - i32le(self.b, self.pos)? as i64) as usize;
        let vt_len = u16le(self.b, vt)? as usize;
        let slot = 4 + 2 * i;
        if slot + 2 > vt_len {
            return Ok(None);
        }
        let o = u16le(self.b, vt + slot)? as usize;
        Ok(if o == 0 { None } else { Some(self.pos + o) })
    }

    pub fn u8(&self, i: usize, default: u8) -> Result<u8, ReadError> {
        Ok(match self.field_off(i)? {
            Some(p) => get(self.b, p, 1)?[0],
            None => default,
        })
    }

    pub fn i16(&self, i: usize, default: i16) -> Result<i16, ReadError> {
        Ok(match self.field_off(i)? {
            Some(p) => u16le(self.b, p)? as i16,
            None => default,
        })
    }

    pub fn i64(&self, i: usize, default: i64) -> Result<i64, ReadError> {
        Ok(match self.field_off(i)? {
            Some(p) => crate::util::i64le(self.b, p)?,
            None => default,
        })
    }

    fn deref(&self, p: usize) -> Result<usize, ReadError> {
        p.checked_add(u32le(self.b, p)? as usize).ok_or_else(|| bad("flatbuffer offset overflow"))
    }

    pub fn table(&self, i: usize) -> Result<Option<Table<'a>>, ReadError> {
        match self.field_off(i)? {
            Some(p) => Ok(Some(Table { b: self.b, pos: self.deref(p)? })),
            None => Ok(None),
        }
    }

    pub fn string(&self, i: usize) -> Result<Option<String>, ReadError> {
        match self.field_off(i)? {
            Some(p) => {
                let s = self.deref(p)?;
                let n = u32le(self.b, s)? as usize;
                Ok(Some(String::from_utf8_lossy(get(self.b, s + 4, n)?).into_owned()))
            }
            None => Ok(None),
        }
    }

    /// (start of elements, count) of a vector field.
    pub fn vector(&self, i: usize) -> Result<Option<(usize, usize)>, ReadError> {
        match self.field_off(i)? {
            Some(p) => {
                let v = self.deref(p)?;
                Ok(Some((v + 4, u32le(self.b, v)? as usize)))
            }
            None => Ok(None),
        }
    }

    pub fn tables(&self, i: usize) -> Result<Vec<Table<'a>>, ReadError> {
        let Some((start, n)) = self.vector(i)? else { return Ok(vec![]) };
        (0..n).map(|k| Ok(Table { b: self.b, pos: self.deref(start + 4 * k)? })).collect()
    }
}

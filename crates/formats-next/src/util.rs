//! Small helpers shared by the readers.

use crate::{bad, ReadError};

/// Lossy UTF-8 of the sniffed head, cut at a char boundary.
pub fn head_text(head: &[u8]) -> String {
    String::from_utf8_lossy(head).into_owned()
}

pub fn text(bytes: &[u8]) -> String {
    let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
    String::from_utf8_lossy(b).into_owned()
}

pub fn u16le(b: &[u8], at: usize) -> Result<u16, ReadError> {
    get(b, at, 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}
pub fn u32le(b: &[u8], at: usize) -> Result<u32, ReadError> {
    get(b, at, 4).map(|s| u32::from_le_bytes(s.try_into().unwrap()))
}
pub fn i32le(b: &[u8], at: usize) -> Result<i32, ReadError> {
    get(b, at, 4).map(|s| i32::from_le_bytes(s.try_into().unwrap()))
}
pub fn u64le(b: &[u8], at: usize) -> Result<u64, ReadError> {
    get(b, at, 8).map(|s| u64::from_le_bytes(s.try_into().unwrap()))
}
pub fn i64le(b: &[u8], at: usize) -> Result<i64, ReadError> {
    get(b, at, 8).map(|s| i64::from_le_bytes(s.try_into().unwrap()))
}
pub fn f32le(b: &[u8], at: usize) -> Result<f32, ReadError> {
    get(b, at, 4).map(|s| f32::from_le_bytes(s.try_into().unwrap()))
}
pub fn u16be(b: &[u8], at: usize) -> Result<u16, ReadError> {
    get(b, at, 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}
pub fn u32be(b: &[u8], at: usize) -> Result<u32, ReadError> {
    get(b, at, 4).map(|s| u32::from_be_bytes(s.try_into().unwrap()))
}
pub fn u64be(b: &[u8], at: usize) -> Result<u64, ReadError> {
    get(b, at, 8).map(|s| u64::from_be_bytes(s.try_into().unwrap()))
}

/// Little-endian unsigned of 1, 2, 4 or 8 bytes (HDF5 offsets and lengths).
pub fn uint_le(b: &[u8], at: usize, size: usize) -> Result<u64, ReadError> {
    let s = get(b, at, size)?;
    let mut v = 0u64;
    for (i, x) in s.iter().enumerate() {
        v |= (*x as u64) << (8 * i);
    }
    Ok(v)
}

pub fn get(b: &[u8], at: usize, len: usize) -> Result<&[u8], ReadError> {
    at.checked_add(len)
        .and_then(|end| b.get(at..end))
        .ok_or_else(|| bad(format!("cut short: wanted {len} bytes at {at}, file is {}", b.len())))
}

/// A NUL-padded fixed string.
pub fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().to_string()
}

/// Strip a trailing `#` or `;` comment and whitespace from an INI-like line.
pub fn strip_comment(line: &str) -> &str {
    let cut = line.find([';', '#']).unwrap_or(line.len());
    line[..cut].trim()
}

/// Strip surrounding quotes from a YAML scalar.
pub fn unquote(s: &str) -> String {
    let s = s.trim();
    let s = s.split(" #").next().unwrap_or(s).trim();
    if s.len() >= 2 && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\''))) {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

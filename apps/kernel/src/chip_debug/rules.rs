//! What a breakpoint asks before it stops the chip in the window: `count == 3`, `p->state != ON && n > 0x10`. The chip knows
//! nothing of it: it stands at the line each time, Kernel reads the values and works it out, and lets it go on when it does not
//! hold. So a line that is passed very often runs much slower with one.
//!
//! A side is a number as C writes it, a name of an enum, or a value as the fields of the window take one.

use std::cmp::Ordering;

use super::{Core, Frame};
use crate::debug_info::{Info, Type};
use crate::values;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Number {
    Whole(i128),
    Real(f64),
}

impl Number {
    fn real(self) -> f64 {
        match self {
            Number::Whole(v) => v as f64,
            Number::Real(v) => v,
        }
    }
}

const SIGNS: [&str; 6] = ["==", "!=", "<=", ">=", "<", ">"];

/// What stands before and behind the first sign that compares, and that sign. The arrow of `a->b` is none.
fn sides(text: &str) -> Option<(&str, &'static str, &str)> {
    let mut i = 0;
    while let Some(rest) = text.get(i..) {
        if rest.starts_with("->") {
            i += 2;
            continue;
        }
        if let Some(sign) = SIGNS.iter().find(|s| rest.starts_with(**s)) {
            return Some((text[..i].trim(), *sign, rest[sign.len()..].trim()));
        }
        i += rest.chars().next()?.len_utf8();
    }
    None
}

/// A number of a type out of its bytes. None when the type is no number, no pointer and no enum. The value of an enum has no
/// sign here, since the compiler gives it one or not as it likes.
fn number(info: &Info, ty: Option<usize>, b: &[u8]) -> Option<Number> {
    let raw = values::number(b);
    let bits = 8 * b.len() as u32;
    if !(8..=64).contains(&bits) {
        return None;
    }
    Some(match info.plain(ty)? {
        Type::Base { kind: 4, .. } if bits == 32 => Number::Real(f64::from(f32::from_bits(raw as u32))),
        Type::Base { kind: 4, .. } if bits == 64 => Number::Real(f64::from_bits(raw as u64)),
        Type::Base { kind: 5 | 6, .. } => Number::Whole(i128::from(raw << (64 - bits) >> (64 - bits))),
        Type::Base { kind: 2 | 7 | 8 | 16, .. } | Type::Pointer(_) | Type::Enum { .. } => Number::Whole(i128::from(raw as u64)),
        _ => return None,
    })
}

/// How many bits a number below 0 has beside a value of this type: C makes `reg == -1` a comparison with 0xffffffff when reg is
/// a uint32_t. None: the value keeps its sign, or is smaller than an int and is made one.
fn turns(info: &Info, ty: Option<usize>) -> Option<u32> {
    let n = info.size(ty).filter(|n| (1..=8).contains(n))?;
    match info.plain(ty)? {
        Type::Base { kind: 7 | 8 | 16, .. } if n >= 4 => Some(8 * n as u32),
        Type::Pointer(_) | Type::Enum { .. } => Some(8 * n as u32),
        _ => None,
    }
}

/// A number as C writes it.
fn literal(text: &str) -> Option<Number> {
    match text {
        "true" => return Some(Number::Whole(1)),
        "false" => return Some(Number::Whole(0)),
        _ => {}
    }
    let (minus, digits) = text.strip_prefix('-').map_or((false, text), |d| (true, d.trim_start()));
    let whole = if let Some(c) = digits.strip_prefix('\'').and_then(|d| d.strip_suffix('\'')) {
        let mut all = c.chars();
        all.next().filter(|c| c.is_ascii() && all.next().is_none()).map(|c| i128::from(u32::from(c)))
    } else if let Some(h) = digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
        u64::from_str_radix(h.trim_end_matches(['u', 'U', 'l', 'L']), 16).ok().map(i128::from)
    } else {
        let d = digits.trim_end_matches(['u', 'U', 'l', 'L']);
        // 010 is 8 in C.
        let base = if d.len() > 1 && d.starts_with('0') { 8 } else { 10 };
        u64::from_str_radix(d, base).ok().map(i128::from)
    };
    if let Some(v) = whole {
        return Some(Number::Whole(if minus { -v } else { v }));
    }
    // "inf" and "nan" are names here.
    let real = digits.trim_end_matches(['f', 'F']);
    real.starts_with(|c: char| c.is_ascii_digit() || c == '.').then(|| real.parse::<f64>().ok()).flatten().map(|v| Number::Real(if minus { -v } else { v }))
}

fn compared(a: Number, sign: &str, b: Number) -> bool {
    let order = match (a, b) {
        (Number::Whole(a), Number::Whole(b)) => Some(a.cmp(&b)),
        _ => a.real().partial_cmp(&b.real()),
    };
    match sign {
        "==" => order == Some(Ordering::Equal),
        "!=" => order != Some(Ordering::Equal),
        "<" => order == Some(Ordering::Less),
        ">" => order == Some(Ordering::Greater),
        "<=" => matches!(order, Some(Ordering::Less | Ordering::Equal)),
        _ => matches!(order, Some(Ordering::Greater | Ordering::Equal)),
    }
}

/// Whether a condition can be understood, before the chip is asked for anything.
pub fn understood(text: &str) -> Result<(), String> {
    if text.contains("||") {
        return Err("|| is not understood on a chip: only && between comparisons".into());
    }
    for part in text.split("&&") {
        let whole = match sides(part) {
            Some((a, _, b)) => !a.is_empty() && !b.is_empty() && sides(b).is_none(),
            None => !part.trim().is_empty() && !part.contains('='),
        };
        if !whole {
            return Err(format!("\"{}\" is not understood: write a comparison such as i == 3", part.trim()));
        }
    }
    Ok(())
}

impl Core {
    /// Whether the condition holds in this call.
    pub(super) fn holds(&mut self, text: &str, f: &Frame) -> Result<bool, String> {
        understood(text)?;
        for part in text.split("&&") {
            let yes = match sides(part) {
                Some((a, sign, b)) => {
                    // The name of an enum's value means something only beside a value of that enum.
                    let (left, right) = (self.side(a, b, f)?, self.side(b, a, f)?);
                    compared(left, sign, right)
                }
                None => {
                    let part = part.trim();
                    let (not, name) = part.strip_prefix('!').map_or((false, part), |p| (true, p.trim()));
                    not == (self.side(name, "", f)?.real() == 0.)
                }
            };
            if !yes {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn side(&mut self, text: &str, other: &str, f: &Frame) -> Result<Number, String> {
        match literal(text) {
            Some(Number::Whole(v)) if v < 0 && !other.is_empty() && literal(other).is_none() => {
                let ty = self.find(other, f)?.1;
                return Ok(Number::Whole(turns(&self.info, ty).map_or(v, |bits| v & ((1i128 << bits) - 1))));
            }
            Some(v) => return Ok(v),
            None => {}
        }
        let plain = text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if plain && !other.is_empty() && literal(other).is_none() && values::variable(&self.info, text, f.look).is_err() {
            let ty = self.find(other, f)?.1;
            if let Some(Type::Enum { values, .. }) = self.info.plain(ty) {
                let mask = self.info.size(ty).filter(|n| *n < 8).map_or(-1i64, |n| (1i64 << (8 * n)) - 1);
                if let Some(v) = values.iter().find(|v| v.0 == text) {
                    return Ok(Number::Whole(i128::from(v.1 & mask)));
                }
            }
        }
        let (place, ty, _) = self.find(text, f)?;
        let n = self.info.size(ty).filter(|n| (1..=8).contains(n)).ok_or_else(|| format!("{text} is no number"))?;
        let b = self.fetch(place, n, f)?;
        number(&self.info, ty, &b).ok_or_else(|| format!("{text} is no number, no pointer and no enum"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comparison_is_split_at_its_sign_and_not_at_an_arrow() {
        assert_eq!(sides("i == 3"), Some(("i", "==", "3")));
        assert_eq!(sides("p->n>=0x10"), Some(("p->n", ">=", "0x10")));
        assert_eq!(sides("p->n > q->n"), Some(("p->n", ">", "q->n")));
        assert_eq!(sides("p->ready"), None);
        for good in ["i == 3", "a && b != 0", "!done", "p->n < 4 && x >= 1.5"] {
            assert_eq!(understood(good), Ok(()), "{good}");
        }
        for bad in ["", "i = 3", "i ==", "a && ", "a < b < c", "a == 1 || b == 2"] {
            assert!(understood(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn numbers_are_those_of_c() {
        let whole = |t: &str| match literal(t) { Some(Number::Whole(v)) => Some(v), _ => None };
        assert_eq!(["3", "-3", "0x10", "10UL", "'A'", "true"].map(whole), [Some(3), Some(-3), Some(16), Some(10), Some(65), Some(1)]);
        assert_eq!((literal("1.5"), literal("-2.5f"), literal("inf"), literal("count")), (Some(Number::Real(1.5)), Some(Number::Real(-2.5)), None, None));
        // Octal, as in C, and signs that are no number.
        assert_eq!(["0", "010", "0x", "''", "'ab'", "-'A'"].map(whole), [Some(0), Some(8), None, None, None, Some(-65)]);
        // Whole numbers are compared as they are, and with a real one as real ones.
        assert!(compared(Number::Whole(u64::MAX.into()), ">", Number::Whole(-1)) && compared(Number::Whole(2), "<", Number::Real(2.5)));
        assert!(!compared(Number::Real(f64::NAN), "==", Number::Real(f64::NAN)) && compared(Number::Real(f64::NAN), "!=", Number::Whole(0)));
    }

    /// The bytes as they lie in the memory of the chip, the lowest first. The numbers of the kinds are those of DWARF: 2 bool,
    /// 4 float, 5 signed, 6 signed char, 7 unsigned.
    #[test]
    fn a_value_is_read_by_its_type() {
        let mut info = Info::default();
        for (key, size, kind) in [(1, 2, 5), (2, 4, 7), (3, 4, 4), (4, 8, 4), (5, 1, 6), (6, 1, 7), (7, 1, 2)] {
            info.types.insert(key, Type::Base { size, kind });
        }
        info.types.insert(8, Type::Pointer(Some(1)));
        info.types.insert(9, Type::Enum { size: 1, values: vec![("BAD".into(), -1), ("OK".into(), 0)] });
        info.types.insert(10, Type::Struct { size: 4, fields: vec![] });
        info.types.insert(11, Type::Same(Some(2)));
        let of = |ty: usize, b: &[u8]| number(&info, Some(ty), b);
        assert_eq!((of(1, &[0xfe, 0xff]), of(2, &[0xfe, 0xff, 0xff, 0xff])), (Some(Number::Whole(-2)), Some(Number::Whole(0xffff_fffe))));
        // 1.5 is 0x3fc00000 as a float and 0x3ff8000000000000 as a double.
        assert_eq!((of(3, &[0, 0, 0xc0, 0x3f]), of(4, &[0, 0, 0, 0, 0, 0, 0xf8, 0x3f])), (Some(Number::Real(1.5)), Some(Number::Real(1.5))));
        assert_eq!((of(5, &[0x80]), of(6, &[0x80]), of(7, &[1])), (Some(Number::Whole(-128)), Some(Number::Whole(128)), Some(Number::Whole(1))));
        assert_eq!((of(8, &[0, 0, 0, 0x20]), of(9, &[0xff]), of(10, &[0; 4]), of(2, &[])), (Some(Number::Whole(0x2000_0000)), Some(Number::Whole(255)), None, None));
        // -1 beside a uint32_t, a typedef of it, a pointer and an enum of one byte. An int keeps its sign, and a uint8_t becomes one.
        assert_eq!([2, 11, 8, 9, 1, 6, 10].map(|ty| turns(&info, Some(ty))), [Some(32), Some(32), Some(32), Some(8), None, None, None]);
    }
}

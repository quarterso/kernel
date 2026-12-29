//! Variables by the debug information of the ELF: which one a name means at a place in the code, where it lies, and its
//! value as a person writes it in C. The live debugger (`chip_debug`) reads the memory from the chip, the crash dump
//! (`crash::vars`) from the dump. What is not there is never put in place of a value: [`No`] says which of four things it is.

use crate::debug_info::{Info, Loc, Type, Var};

/// Reads so many bytes at an address, or says why it cannot.
pub(crate) type Memory<'a> = dyn FnMut(u32, usize) -> Result<Vec<u8>, String> + 'a;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The compiler kept nothing of it here.
    Gone,
    /// It is in a register whose value there is not known.
    Register,
    /// It is in memory that cannot be read.
    Memory,
    /// Kernel does not read it, or there is no such thing.
    Other,
}

/// Why there is no value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct No {
    pub(crate) kind: Kind,
    pub(crate) why: String,
}

impl No {
    fn new(kind: Kind, why: String) -> No {
        No { kind, why }
    }
}

impl From<String> for No {
    fn from(why: String) -> No {
        No::new(Kind::Other, why)
    }
}

impl From<&str> for No {
    fn from(why: &str) -> No {
        No::new(Kind::Other, why.into())
    }
}

impl From<No> for String {
    fn from(n: No) -> String {
        n.why
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Place {
    Memory(u32),
    Register(usize),
    /// It lies nowhere, and this is its value.
    Value(i64),
}

/// One function on the stack, as its variables need it.
pub(crate) struct View {
    /// An address in the function: for a call it lies in the instruction that made it.
    pub(crate) look: u32,
    /// r0 to r15 as they were there. None: not known.
    pub(crate) regs: [Option<u32>; 16],
    /// The stack pointer that the caller had. None: the ELF does not say it.
    pub(crate) cfa: Option<u32>,
}

/// The most bytes of one value.
const MOST: u64 = 4096;

pub(crate) fn base(kind: u8, b: &[u8]) -> String {
    let raw = b.iter().rev().fold(0u64, |a, x| a << 8 | u64::from(*x));
    let bits = 8 * b.len() as u32;
    match (kind, b.len()) {
        (2, _) => (if raw == 0 { "false" } else { "true" }).to_string(),
        (4, 4) => format!("{}", f32::from_bits(raw as u32)),
        (4, 8) => format!("{}", f64::from_bits(raw)),
        (5 | 6, 1..=8) => {
            let v = (raw << (64 - bits)) as i64 >> (64 - bits);
            if kind == 6 && (32..127).contains(&v) { format!("{v} '{}'", b[0] as char) } else { v.to_string() }
        }
        (8, 1) if (32..127).contains(&b[0]) => format!("{raw} '{}'", b[0] as char),
        (7 | 8 | 16, 1..=8) => raw.to_string(),
        _ => bytes(b),
    }
}

pub(crate) fn bytes(b: &[u8]) -> String {
    format!("bytes {}", b.iter().take(32).map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" "))
}

/// Up to eight bytes as a number without a sign.
pub(crate) fn number(b: &[u8]) -> i64 {
    b.iter().take(8).rev().fold(0u64, |a, x| a << 8 | u64::from(*x)) as i64
}

/// The text in an array of char, up to its 0. None when it holds something else than plain text.
pub(crate) fn text(b: &[u8]) -> Option<String> {
    let end = b.iter().position(|x| *x == 0);
    let said = &b[..end.unwrap_or(b.len())];
    let plain = said.iter().all(|x| matches!(x, b' '..=b'~' | b'\n' | b'\r' | b'\t'));
    let written = said.iter().map(|x| match x { b'"' => "\\\"".to_string(), b'\\' => "\\\\".into(), b'\n' => "\\n".into(), b'\r' => "\\r".into(), b'\t' => "\\t".into(), x => (*x as char).to_string() }).collect::<String>();
    plain.then(|| format!("\"{written}\"{}", if end.is_none() { " without an end" } else { "" }))
}

/// A value as a person writes it in C.
pub(crate) fn shown(info: &Info, ty: Option<usize>, b: &[u8], depth: u8) -> String {
    put(info, ty, b, depth, &mut true)
}

/// The same, and whether every part of it was read. A bit field is not.
pub(crate) fn shown_whole(info: &Info, ty: Option<usize>, b: &[u8]) -> (String, bool) {
    let mut whole = true;
    let text = put(info, ty, b, 0, &mut whole);
    (text, whole)
}

fn put(info: &Info, ty: Option<usize>, b: &[u8], depth: u8, whole: &mut bool) -> String {
    let Some(t) = info.plain(ty).filter(|_| depth < 4) else { return bytes(b) };
    match t {
        Type::Base { kind, .. } => base(*kind, b),
        Type::Pointer(_) => format!("0x{}", b.iter().rev().map(|x| format!("{x:02x}")).collect::<String>()),
        Type::Enum { values, .. } => {
            // A small enum is one byte on Arm: -1 is 0xff there.
            let v = number(b);
            let mask = if b.len() >= 8 { -1 } else { (1i64 << (8 * b.len())) - 1 };
            values.iter().find(|x| x.1 & mask == v).map_or_else(|| v.to_string(), |x| format!("{} ({v})", x.0))
        }
        Type::Struct { fields, .. } => {
            let parts: Vec<String> = fields.iter().map(|(name, at, ty, bits)| {
                let part = info.size(*ty).and_then(|n| b.get(usize::try_from(*at).ok()?..usize::try_from(at.checked_add(n)?).ok()?)).filter(|_| !bits);
                let value = match part {
                    Some(p) => put(info, *ty, p, depth + 1, whole),
                    None => {
                        *whole = false;
                        "(not read)".into()
                    }
                };
                // A struct or union without a name in another one.
                if name.is_empty() { value } else { format!("{name} = {value}") }
            }).collect();
            format!("{{{}}}", parts.join(", "))
        }
        Type::Array { of, .. } => {
            if let Some(t) = text(b).filter(|_| !b.is_empty() && info.is_char(*of)) {
                return t;
            }
            let Some(n) = info.size(*of).filter(|n| *n > 0) else { return bytes(b) };
            let mut parts: Vec<String> = b.chunks_exact(n as usize).take(16).map(|p| put(info, *of, p, depth + 1, whole)).collect();
            if b.len() as u64 / n > 16 {
                parts.push("...".into());
            }
            format!("[{}]", parts.join(", "))
        }
        Type::Same(_) => bytes(b),
    }
}

/// The variable that a name means at a place: the innermost one there, else the one of the whole program.
pub(crate) fn variable<'a>(info: &'a Info, name: &str, look: u32) -> Result<&'a Var, String> {
    let inside = |v: &&Var| v.scope.as_ref().and_then(|s| s.iter().find(|r| (r.0..r.1).contains(&look))).map(|r| r.1 - r.0);
    let named = || info.vars.iter().filter(move |v| v.name == name);
    if let Some(v) = named().filter(|v| inside(v).is_some()).min_by_key(|v| (inside(v), std::cmp::Reverse(v.level))) {
        return Ok(v);
    }
    let all: Vec<&Var> = named().filter(|v| v.scope.is_none() && v.places.iter().any(|p| p.1 != Loc::Gone)).collect();
    let Some(first) = all.first().copied() else { return Err(format!("there is no variable {name} here")) };
    if all.iter().any(|v| v.places != first.places) {
        return Err(format!("{} files have a variable {name} of their own, and which one is meant is not known", all.len()));
    }
    Ok(first)
}

/// Where a variable is at the place of a view.
pub(crate) fn locate(info: &Info, v: &Var, f: &View) -> Result<Place, No> {
    let gone = || No::new(Kind::Gone, format!("{} has no place here: the compiler has optimized it away", v.name));
    let odd = || No::from(format!("{} is kept in pieces or in a way that is not read", v.name));
    let loc = v.places.iter().find(|p| p.0.is_none_or(|r| (r.0..r.1).contains(&f.look))).map(|p| p.1).ok_or_else(gone)?;
    let reg = |n: u16| match f.regs.get(usize::from(n)) {
        Some(Some(v)) => Ok(*v),
        Some(None) => Err(No::new(Kind::Register, format!("{} was in {}, and what that register held in this function is not known", v.name, register(n)))),
        None => Err(No::new(Kind::Register, format!("{} is in a register that is not one of r0 to pc, and those are not read", v.name))),
    };
    let plus = |a: u32, n: i64| i64::from(a).wrapping_add(n) as u32;
    let cfa = || f.cfa.ok_or_else(|| No::new(Kind::Register, format!("{} lies in the frame of its function, and where that is is not known", v.name)));
    let frame = |off: i64| -> Result<u32, No> {
        let from = match info.func(f.look).map(|x| x.base) {
            Some(Loc::Cfa(n)) => plus(cfa()?, n),
            Some(Loc::Register(n)) => reg(n)?,
            Some(Loc::Base(n, more)) => plus(reg(n)?, more),
            _ => return Err(odd()),
        };
        Ok(plus(from, off))
    };
    Ok(match loc {
        Loc::At(at) => Place::Memory(at),
        Loc::Register(n) => {
            reg(n)?;
            Place::Register(usize::from(n))
        }
        Loc::Base(n, off) => Place::Memory(plus(reg(n)?, off)),
        Loc::Cfa(off) => Place::Memory(plus(cfa()?, off)),
        Loc::Frame(off) => Place::Memory(frame(off)?),
        Loc::Value(n) => Place::Value(n),
        Loc::Sum(n, off) => Place::Value(i64::from(plus(reg(n)?, off))),
        Loc::FrameSum(off) => Place::Value(i64::from(frame(off)?)),
        Loc::Gone => return Err(gone()),
        Loc::Odd => return Err(odd()),
    })
}

fn register(n: u16) -> String {
    match n {
        13 => "sp".into(),
        14 => "lr".into(),
        15 => "pc".into(),
        n => format!("r{n}"),
    }
}

/// The bytes of a value of `n` bytes.
pub(crate) fn fetch(p: Place, n: u64, f: &View, mem: &mut Memory<'_>) -> Result<Vec<u8>, No> {
    match p {
        Place::Memory(at) if n <= MOST => mem(at, n as usize).map_err(|why| No::new(Kind::Memory, why)),
        Place::Memory(_) => Err(format!("{n} bytes are too many to show").into()),
        Place::Register(r) if n <= 4 => {
            let v = f.regs.get(r).copied().flatten().ok_or_else(|| No::new(Kind::Register, format!("what r{r} held is not known")))?;
            Ok(v.to_le_bytes()[..n as usize].to_vec())
        }
        Place::Register(_) => Err("it lies in more than one register".into()),
        // A number below 0 has 32 bits in the debug information, and what stands above them is not said.
        Place::Value(v) if n <= 4 || n <= 8 && v >= 0 => Ok(v.to_le_bytes()[..n as usize].to_vec()),
        Place::Value(_) => Err("its value has more bytes than the debug information gives".into()),
    }
}

/// A field of a struct: how far in it lies, its type, and whether it is not read. A struct or union without a name is looked
/// through, and the base of a class.
pub(crate) fn field(info: &Info, ty: Option<usize>, name: &str, depth: u8) -> Option<(u64, Option<usize>, bool)> {
    let Some(Type::Struct { fields, .. }) = info.plain(ty) else { return None };
    if let Some(f) = fields.iter().find(|f| f.0 == name) {
        return Some((f.1, f.2, f.3));
    }
    let inner = |f: &&(String, u64, Option<usize>, bool)| depth < 3 && !f.3 && (f.0.is_empty() || f.0 == "(base)");
    fields.iter().filter(inner).find_map(|f| field(info, f.2, name, depth + 1).map(|x| (x.0.saturating_add(f.1), x.1, x.2)))
}

/// `x`, `x.y`, `x->y`, `x[2]`, `*x` and what they make together. Gives the place, the type, and whether the place stays the
/// same when the program runs.
pub(crate) fn find(info: &Info, text: &str, f: &View, mem: &mut Memory<'_>) -> Result<(Place, Option<usize>, bool), No> {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix('*') {
        let (p, ty, _) = find(info, rest, f, mem)?;
        return behind(info, rest, p, ty, f, mem);
    }
    let end = t.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(t.len());
    let (name, mut rest) = t.split_at(end);
    if name.is_empty() {
        return Err(format!("\"{t}\" is not the name of a variable").into());
    }
    let v = variable(info, name, f.look)?;
    let mut place = locate(info, v, f)?;
    let mut ty = v.ty;
    let mut fixed = matches!(v.places[..], [(None, Loc::At(_))]);
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('[') {
            let (i, after) = r.split_once(']').ok_or_else(|| format!("\"{t}\" has a [ without its ]"))?;
            let i: u32 = i.trim().parse().map_err(|_| format!("[{i}] is not a number"))?;
            let of = match info.plain(ty) {
                Some(Type::Array { of, counts }) if counts.len() == 1 => {
                    if u64::from(i) >= counts[0] {
                        return Err(format!("{t}: it has only {} elements", counts[0]).into());
                    }
                    *of
                }
                Some(Type::Pointer(_)) => {
                    let (p, of, _) = behind(info, name, place, ty, f, mem)?;
                    (place, fixed) = (p, false);
                    of
                }
                _ => return Err(format!("{t}: that is no array of one row").into()),
            };
            let n = info.size(of).ok_or("the ELF does not say how large an element is")? as u32;
            let Place::Memory(at) = place else { return Err("an array in a register is not read".into()) };
            (place, ty, rest) = (Place::Memory(at.wrapping_add(i.wrapping_mul(n))), of, after);
            continue;
        }
        let r = if let Some(r) = rest.strip_prefix("->") {
            let (p, of, _) = behind(info, name, place, ty, f, mem)?;
            (place, ty, fixed) = (p, of, false);
            r
        } else {
            rest.strip_prefix('.').ok_or_else(|| format!("\"{rest}\" is not understood: write x.y, x->y or x[2]"))?
        };
        let end = r.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(r.len());
        if !matches!(info.plain(ty), Some(Type::Struct { .. })) {
            return Err(format!("{t}: that is no struct").into());
        }
        let (at, of, bits) = field(info, ty, &r[..end], 0).ok_or_else(|| format!("{t}: there is no field {}", &r[..end]))?;
        if bits {
            return Err(format!("{}: a bit field, or a field without a fixed place, is not read", &r[..end]).into());
        }
        let Place::Memory(from) = place else { return Err("a struct in a register is not read".into()) };
        (place, ty, rest) = (Place::Memory(from.wrapping_add(at as u32)), of, &r[end..]);
    }
    Ok((place, ty, fixed))
}

/// What a pointer points at.
fn behind(info: &Info, name: &str, p: Place, ty: Option<usize>, f: &View, mem: &mut Memory<'_>) -> Result<(Place, Option<usize>, bool), No> {
    let Some(Type::Pointer(of)) = info.plain(ty) else { return Err(format!("{} is no pointer", name.trim()).into()) };
    let at = number(&fetch(p, 4, f, mem)?) as u32;
    if at == 0 {
        return Err(format!("{} is a null pointer", name.trim()).into());
    }
    Ok((Place::Memory(at), *of, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crash::program::Program;

    // The values themselves are held against numbers in chip_debug and in crash::vars.

    fn sample() -> Program {
        Program::read("a.elf", include_bytes!("../crash-sample/thermometer.elf").to_vec()).unwrap()
    }

    fn view(look: u32, regs: &[(usize, u32)]) -> View {
        let mut v = View { look, regs: [None; 16], cfa: None };
        regs.iter().for_each(|r| v.regs[r.0] = Some(r.1));
        v
    }

    /// The places are those that `dwarfdump` prints for this ELF: `which` of temperature is in r0 up to 0x08000050 and gone from
    /// there on, `s` is in r0 at 0x08000050, `count` of show_all is in r4 from 0x0800006c on, and `i` is the constant 0 from
    /// 0x08000060 and in r5 from 0x0800006e on, in a block that begins at 0x08000068.
    #[test]
    fn the_place_of_a_variable_goes_with_the_code() {
        let p = sample();
        let info = p.info().unwrap();
        let none = &mut |_: u32, _: usize| Err::<Vec<u8>, String>("no memory".into());
        let mut at = |name: &str, look: u32, regs: &[(usize, u32)]| find(info, name, &view(look, regs), none).map(|x| x.0).map_err(|e| e.kind);
        assert_eq!(at("which", 0x0800_0048, &[(0, 4)]), Ok(Place::Register(0)));
        assert_eq!(at("which", 0x0800_0050, &[(0, 4)]), Err(Kind::Gone));
        assert_eq!(at("s", 0x0800_0050, &[(0, 0x0800_00dc)]), Ok(Place::Register(0)));
        assert_eq!(at("s", 0x0800_0050, &[]), Err(Kind::Register));
        assert_eq!(at("count", 0x0800_0075, &[(4, 5)]), Ok(Place::Register(4)));
        assert_eq!(at("i", 0x0800_006a, &[]), Ok(Place::Value(0)));
        assert_eq!(at("i", 0x0800_0075, &[(5, 4)]), Ok(Place::Register(5)));
        assert_eq!(at("shown", 0x0800_0050, &[]), Ok(Place::Memory(0x2000_0000)));
        assert_eq!(at("nothing", 0x0800_0050, &[]), Err(Kind::Other));
        // What lies in memory that nobody has is not read as 0.
        assert_eq!(at("s->scale", 0x0800_0050, &[(0, 0x0800_00dc)]), Ok(Place::Memory(0x0800_00e0)));
        assert_eq!(at("s->data->x", 0x0800_0050, &[(0, 0x0800_00dc)]), Err(Kind::Memory));
    }

    #[test]
    fn types_are_named_as_in_c() {
        let p = sample();
        let info = p.info().unwrap();
        let name = |v: &str, look: u32| info.type_name(variable(info, v, look).unwrap().ty);
        assert_eq!(name("shown", 0), "volatile uint32_t[8]");
        assert!(name("s", 0x0800_0050).starts_with("const ") && name("s", 0x0800_0050).ends_with('*'), "{}", name("s", 0x0800_0050));
    }

    /// `struct { unsigned ready:1; unsigned count; }`, alone, in a struct and in an array. By hand: 01 00 00 00 is the word with the
    /// bit field, and 2a 00 00 00 is 42.
    #[test]
    fn a_value_with_a_bit_field_is_not_whole() {
        let mut info = Info::default();
        info.types.insert(1, Type::Base { size: 4, kind: 7 });
        info.types.insert(2, Type::Struct { size: 8, fields: vec![("ready".into(), 0, Some(1), true), ("count".into(), 4, Some(1), false)] });
        info.types.insert(3, Type::Struct { size: 8, fields: vec![("in".into(), 0, Some(2), false)] });
        info.types.insert(4, Type::Array { of: Some(3), counts: vec![2] });
        info.types.insert(5, Type::Struct { size: 4, fields: vec![("count".into(), 0, Some(1), false)] });
        let b = [1, 0, 0, 0, 42, 0, 0, 0];
        assert_eq!(shown_whole(&info, Some(2), &b), ("{ready = (not read), count = 42}".into(), false));
        assert_eq!(shown_whole(&info, Some(3), &b), ("{in = {ready = (not read), count = 42}}".into(), false));
        assert!(!shown_whole(&info, Some(4), &[b, b].concat()).1);
        assert_eq!(shown_whole(&info, Some(5), &b[4..]), ("{count = 42}".into(), true));
    }

    #[test]
    fn an_array_of_char_is_a_text_when_it_holds_one() {
        assert_eq!(text(b"temp mC\0"), Some("\"temp mC\"".into()));
        assert_eq!(text(b"ab\0\xff\xff"), Some("\"ab\"".into()));
        assert_eq!(text(b"abc"), Some("\"abc\" without an end".into()));
        assert_eq!(text(b"a\x01b\0"), None);
        assert_eq!(text(b"say \"x\"\n\0"), Some("\"say \\\"x\\\"\\n\"".into()));
    }
}

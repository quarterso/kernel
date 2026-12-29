//! What the debug information of a 32-bit ELF says, as `chip_debug` and the crash dump need it: the lines and where they
//! begin, functions, variables with the place that they have at an address, types, and how a call is undone (`.debug_frame`).
//! It is read once into plain lists, through `gimli`. Nothing in the file is run.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use addr2line::gimli::{self, AttributeValue, CfaRule, EndianSlice, LittleEndian, Operation, RegisterRule, UnwindSection};
use object::{Object, ObjectSection};

type Slice<'a> = EndianSlice<'a, LittleEndian>;

/// One row of the line table: from this address on it is this line. `end`: here a piece of code ends.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Row {
    pub(crate) at: u32,
    pub(crate) file: usize,
    pub(crate) line: u32,
    stmt: bool,
    end: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Func {
    pub(crate) name: String,
    pub(crate) low: u32,
    pub(crate) high: u32,
    /// What the places of its variables count from.
    pub(crate) base: Loc,
}

/// Where a variable is, or what it is (DWARF 5, sections 2.5 and 2.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Loc {
    /// So far from the base of the function.
    Frame(i64),
    /// So far from the stack pointer that the caller had (the CFA).
    Cfa(i64),
    At(u32),
    Register(u16),
    /// So far from what a register holds.
    Base(u16, i64),
    /// It lies nowhere, and this is its value.
    Value(i64),
    /// It lies nowhere: its value is what a register holds, and so much more.
    Sum(u16, i64),
    /// It lies nowhere: its value is the address so far from the base of the function.
    FrameSum(i64),
    /// The compiler kept nothing of it here.
    Gone,
    /// In pieces, or worked out in a way that is not read.
    Odd,
}

#[derive(Debug, Clone)]
pub(crate) struct Var {
    pub(crate) name: String,
    pub(crate) ty: Option<usize>,
    /// The code in which the name means this variable. None: everywhere.
    pub(crate) scope: Option<Vec<(u32, u32)>>,
    /// The places, each for a range of code or for all of it.
    pub(crate) places: Vec<(Option<(u32, u32)>, Loc)>,
    /// An argument, and not a local.
    pub(crate) arg: bool,
    /// The function that it belongs to, in `owners`: the one that was inlined, not the one that took it in.
    owner: usize,
    /// How deep the block that has it lies.
    pub(crate) level: usize,
}

#[derive(Debug, Clone)]
pub(crate) enum Type {
    Base { size: u64, kind: u8 },
    /// A typedef, const or volatile of another.
    Same(Option<usize>),
    Pointer(Option<usize>),
    Enum { size: u64, values: Vec<(String, i64)> },
    /// Fields: name, offset, type, and whether it is not read: a bit field, or one without a fixed place.
    Struct { size: u64, fields: Vec<(String, u64, Option<usize>, bool)> },
    Array { of: Option<usize>, counts: Vec<u64> },
}

#[derive(Debug, Default)]
pub(crate) struct Info {
    rows: Vec<Row>,
    /// The files of the lines, with the folder that the compiler ran in before a name that is not a whole path. Two folders can
    /// each have a `src/init.c`, so only the whole of it says which file it is.
    pub(crate) full: Vec<String>,
    /// Those of them that more than one part of the program was compiled from. A path that was made shorter for the ELF
    /// (`-fdebug-prefix-map`) can stand for several files.
    twice: Vec<usize>,
    /// Those below a folder that a source which is there twice shares with its compile folder, each with the name of that folder.
    /// It can stand for several folders, each with files of its own.
    beside: HashMap<usize, String>,
    funcs: Vec<Func>,
    pub(crate) vars: Vec<Var>,
    pub(crate) types: HashMap<usize, Type>,
    /// How the types are written.
    called: HashMap<usize, Called>,
    /// The functions that have variables, those that were inlined too.
    owners: Vec<String>,
    frame: Vec<u8>,
}

/// How a type is written.
#[derive(Debug, Clone)]
enum Called {
    Name(String),
    /// This word, and then the type behind it.
    Word(&'static str),
}

/// What the entries below one belong to.
enum Inside {
    /// Its code, and its function in `owners`.
    Scope(Vec<(u32, u32)>, usize),
    Type(usize),
}

/// Where a run of code or a list of places that the linker threw out was moved to (`crash::program`).
const NOWHERE: u64 = 0xf000_0000;

/// What another entry can point at.
#[derive(Clone, Default)]
struct Known {
    name: String,
    ty: Option<usize>,
    /// Its places, when they are the same for all code.
    places: Vec<(Option<(u32, u32)>, Loc)>,
}

fn simple(x: gimli::Expression<Slice<'_>>, dwarf: &gimli::Dwarf<Slice<'_>>, unit: &gimli::Unit<Slice<'_>>) -> Loc {
    let mut ops = x.operations(unit.encoding());
    let mut all = vec![];
    loop {
        match ops.next() {
            Ok(Some(op)) if all.len() < 4 => all.push(op),
            Ok(None) => break,
            _ => return Loc::Odd,
        }
    }
    let address = |i| dwarf.address(unit, i).ok();
    // The linker threw this variable out: at 0 a Cortex-M has its vector table.
    let at = |a: Option<u64>| match a {
        Some(0) => Loc::Gone,
        Some(a) => Loc::At(a as u32),
        None => Loc::Odd,
    };
    let small = |b: &[u8]| (1..=8).contains(&b.len()).then(|| b.iter().rev().fold(0u64, |a, x| a << 8 | u64::from(*x)) as i64);
    match &all[..] {
        [] => Loc::Gone,
        [Operation::FrameOffset { offset }] => Loc::Frame(*offset),
        [Operation::FrameOffset { offset }, Operation::StackValue] => Loc::FrameSum(*offset),
        [Operation::CallFrameCFA] => Loc::Cfa(0),
        [Operation::CallFrameCFA, Operation::PlusConstant { value }] => Loc::Cfa(*value as i64),
        [Operation::Address { address }] => at(Some(*address)),
        [Operation::AddressIndex { index }] => at(address(*index)),
        [Operation::Register { register }] => Loc::Register(register.0),
        // With a type of its own it is a value of that type, and not an address.
        [Operation::RegisterOffset { register, offset, base_type }] if base_type.0 == 0 => Loc::Base(register.0, *offset),
        [Operation::RegisterOffset { register, offset, base_type }, Operation::StackValue] if base_type.0 == 0 => Loc::Sum(register.0, *offset),
        [Operation::UnsignedConstant { value }, Operation::StackValue] => Loc::Value(*value as i64),
        [Operation::SignedConstant { value }, Operation::StackValue] => Loc::Value(*value),
        [Operation::ImplicitValue { data }] => small(data.slice()).map_or(Loc::Odd, Loc::Value),
        // What it was when the function began, which only the caller could know.
        [Operation::EntryValue { .. }, Operation::StackValue] => Loc::Gone,
        _ => Loc::Odd,
    }
}

fn places(dwarf: &gimli::Dwarf<Slice<'_>>, unit: &gimli::Unit<Slice<'_>>, v: Option<AttributeValue<Slice<'_>>>) -> Result<Vec<(Option<(u32, u32)>, Loc)>, gimli::Error> {
    Ok(match v {
        None => vec![],
        Some(AttributeValue::Exprloc(x)) => vec![(None, simple(x, dwarf, unit))],
        // The block of DWARF 2 and 3.
        Some(AttributeValue::Block(b)) => vec![(None, simple(gimli::Expression(b), dwarf, unit))],
        Some(v) => {
            let mut out = vec![];
            if let Some(mut list) = dwarf.attr_locations(unit, v)? {
                while let Some(e) = list.next()? {
                    out.push((Some((e.range.begin as u32, e.range.end as u32)), simple(e.data, dwarf, unit)));
                }
            }
            out
        }
    })
}

/// A constant that stands in the place of a variable. A number in a form without a sign is read as one without a sign, as GDB
/// does it.
fn constant(v: AttributeValue<Slice<'_>>) -> Loc {
    match v {
        AttributeValue::Block(b) if (1..=8).contains(&b.slice().len()) => Loc::Value(b.slice().iter().rev().fold(0u64, |a, x| a << 8 | u64::from(*x)) as i64),
        v => v.udata_value().map(|u| u as i64).or_else(|| v.sdata_value()).map_or(Loc::Odd, Loc::Value),
    }
}

/// A source with the folder that the compiler ran in before it, when its name is not a whole path.
fn joined(from: Option<Slice<'_>>, name: String) -> String {
    let whole = name.starts_with(['/', '\\']) || name.as_bytes().get(1) == Some(&b':');
    match from {
        Some(d) if !whole => format!("{}/{name}", d.to_string_lossy()),
        _ => name,
    }
}

/// The parts of a path that another system may have written. A `..` takes away the part before it, and never the beginning.
/// Behind a link that would be another folder, so this is not for finding a file that is on this computer.
pub(crate) fn tidy(full: &str) -> Vec<String> {
    let full = full.replace('\\', "/");
    let mut out: Vec<String> = vec![];
    for p in full.split('/').filter(|p| !p.is_empty() && *p != ".") {
        let last = out.last().map(String::as_str);
        // The root, or the drive of a path of Windows.
        let top = last.map_or(full.starts_with('/'), |l| l.ends_with(':'));
        let open = last.is_none_or(|l| l == "..");
        if p != ".." || open && !top {
            out.push(p.into());
        } else if !top {
            out.pop();
        }
    }
    out
}

/// The same, with what the path begins at as its first part: nothing for the root, a drive, or `.` for a folder that is not known.
fn rooted(full: &str) -> Vec<String> {
    let mut parts = tidy(full);
    if full.starts_with(['/', '\\']) {
        parts.insert(0, String::new());
    } else if full.as_bytes().get(1) != Some(&b':') {
        parts.insert(0, ".".into());
    }
    parts
}

/// The folder that a source and its compile folder share. None when that is only the root or a drive, unless the source was
/// compiled right there.
fn common(folder: &str, source: &str) -> Option<Vec<String>> {
    // An empty name is the root, as `joined` puts it before a source.
    let own = rooted(&format!("{folder}/"));
    let both: Vec<String> = own.iter().zip(rooted(source)).take_while(|(a, b)| *a == b).map(|x| x.1).collect();
    (both.len() > 1 || both.len() == own.len()).then_some(both)
}

/// Whether a path of the ELF is a file on this computer. One without a beginning could be in any folder.
pub(crate) fn there(full: &str) -> bool {
    let p = Path::new(full);
    p.has_root() && p.is_file()
}

/// What two paths have in common when they are one file.
fn known(full: &str) -> Vec<String> {
    let real = Path::new(full).canonicalize().ok().filter(|_| there(full));
    real.map_or_else(|| tidy(full), |r| tidy(&r.to_string_lossy()))
}

/// The name of a file without its folders.
fn last(full: &str) -> &str {
    full.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// The name of an ELF file, and its sections with debug information, each without `.debug_` in front.
fn sections(path: &Path) -> Result<(String, HashMap<String, Vec<u8>>), String> {
    let name = crate::field::name_of(&path.to_string_lossy());
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file = object::File::parse(&*bytes).map_err(|e| format!("{name}: not an ELF file ({e})"))?;
    let mut sections: HashMap<String, Vec<u8>> = HashMap::new();
    for s in file.sections() {
        if let (Ok(n), Ok(data)) = (s.name(), s.uncompressed_data()) {
            if let Some(n) = n.strip_prefix(".debug_") {
                sections.insert(n.to_string(), data.into_owned());
            }
        }
    }
    if sections.get("info").is_none_or(|b| b.is_empty()) {
        return Err(format!("{name} has no debug information: build it with -g"));
    }
    Ok((name, sections))
}

fn load(sections: &HashMap<String, Vec<u8>>) -> Result<gimli::Dwarf<Slice<'_>>, gimli::Error> {
    gimli::Dwarf::load(|id: gimli::SectionId| Ok::<_, gimli::Error>(EndianSlice::new(sections.get(id.name().trim_start_matches(".debug_")).map_or(&[][..], Vec::as_slice), LittleEndian)))
}

pub(crate) fn read(path: &str) -> Result<Info, String> {
    let (name, mut sections) = sections(Path::new(path))?;
    let mut info = Info { frame: sections.remove("frame").unwrap_or_default(), ..Info::default() };
    let damaged = |e: gimli::Error| format!("{name}: its debug information is damaged ({e})");
    let dwarf = load(&sections).map_err(damaged)?;
    info.fill(&dwarf).map_err(damaged)?;
    Ok(info)
}

/// What a program was compiled from: the folder that the compiler ran in, and the source as it was named there.
pub(crate) fn sources(path: &Path) -> Result<Vec<(String, String)>, String> {
    let (name, sections) = sections(path)?;
    let damaged = |e: gimli::Error| format!("{name}: its debug information is damaged ({e})");
    let dwarf = load(&sections).map_err(damaged)?;
    let text = |s: Slice<'_>| s.to_string_lossy().into_owned();
    let mut out = vec![];
    let mut units = dwarf.units();
    while let Some(h) = units.next().map_err(damaged)? {
        let unit = dwarf.unit(h).map_err(damaged)?;
        if let (Some(from), Some(file)) = (unit.comp_dir, unit.name) {
            out.push((text(from), text(file)));
        }
    }
    Ok(out)
}

impl Info {
    /// The same from a program that is open already.
    pub(crate) fn of(p: &crate::crash::program::Program) -> Result<Info, String> {
        if p.section("info").is_empty() {
            return Err("the ELF has no debug information: build it with -g".into());
        }
        let damaged = |e: gimli::Error| format!("the debug information of the ELF is damaged ({e})");
        let mut info = Info { frame: p.frame_info().to_vec(), ..Info::default() };
        info.fill(&p.dwarf().map_err(damaged)?).map_err(damaged)?;
        Ok(info)
    }

    fn fill(&mut self, dwarf: &gimli::Dwarf<Slice<'_>>) -> Result<(), gimli::Error> {
        let mut known: HashMap<usize, Known> = HashMap::new();
        // An entry without a name, and the one that it is the same as.
        let mut same: HashMap<usize, usize> = HashMap::new();
        // The place in `owners`, and the entry that has its name.
        let mut owners: Vec<(usize, usize)> = vec![];
        // Entries without a name of their own, and where it stands: the place in `funcs` or `vars`.
        let (mut funcs, mut vars): (Vec<(usize, usize)>, Vec<(usize, usize)>) = (vec![], vec![]);
        // How many parts of the program have each source, and what it shares with the folders that it was compiled in.
        let mut sources: HashMap<Vec<String>, (usize, Vec<Vec<String>>)> = HashMap::new();
        let mut units = dwarf.units();
        while let Some(h) = units.next()? {
            let from = h.debug_info_offset().map_or(0, |o| o.0);
            let unit = dwarf.unit(h)?;
            let before = self.rows.len();
            self.lines(dwarf, &unit)?;
            // The parts of a program that was optimized as a whole (-flto) are all named <artificial>, and that is no source.
            if let Some(name) = unit.name.filter(|n| self.rows.len() > before && !n.slice().starts_with(b"<")) {
                let source = joined(unit.comp_dir, name.to_string_lossy().into_owned());
                let s = sources.entry(tidy(&source)).or_default();
                s.0 += 1;
                s.1.extend(unit.comp_dir.and_then(|d| common(&d.to_string_lossy(), &source)));
            }
            let mut stack: Vec<(isize, Inside)> = vec![];
            let mut cursor = unit.entries();
            while let Some(e) = cursor.next_dfs()? {
                let (depth, at) = (e.depth(), from + e.offset().0);
                while stack.last().is_some_and(|s| s.0 >= depth) {
                    stack.pop();
                }
                let text = |a: gimli::DwAt| e.attr_value(a).and_then(|v| dwarf.attr_string(&unit, v).ok()).map(|s| s.to_string_lossy().into_owned());
                let number = |a: gimli::DwAt| e.attr_value(a).and_then(|v| v.udata_value());
                let refer = |a: gimli::DwAt| match e.attr_value(a) {
                    Some(AttributeValue::UnitRef(o)) => Some(from + o.0),
                    Some(AttributeValue::DebugInfoRef(o)) => Some(o.0),
                    _ => None,
                };
                let origin = refer(gimli::DW_AT_abstract_origin).or_else(|| refer(gimli::DW_AT_specification));
                let of = refer(gimli::DW_AT_type);
                let size = number(gimli::DW_AT_byte_size).unwrap_or(0);
                if let (Some(o), false) = (origin, e.has_attr(gimli::DW_AT_name)) {
                    same.insert(at, o);
                }
                match e.tag() {
                    gimli::DW_TAG_subprogram | gimli::DW_TAG_lexical_block | gimli::DW_TAG_inlined_subroutine => {
                        let mut ranges = vec![];
                        let mut r = dwarf.die_ranges(&unit, e)?;
                        while let Some(x) = r.next()? {
                            // Code that the linker threw out stands at 0, where a Cortex-M has its vector table.
                            if x.begin != 0 && x.begin < x.end && x.begin < NOWHERE {
                                ranges.push((x.begin as u32, x.end as u32));
                            }
                        }
                        let mut owner = stack.iter().rev().find_map(|s| if let Inside::Scope(_, o) = &s.1 { Some(*o) } else { None }).unwrap_or(0);
                        if e.tag() != gimli::DW_TAG_lexical_block {
                            owner = self.owners.len();
                            self.owners.push(text(gimli::DW_AT_name).unwrap_or_default());
                            if let Some(o) = origin {
                                owners.push((owner, o));
                            }
                        }
                        if e.tag() == gimli::DW_TAG_subprogram {
                            let name = text(gimli::DW_AT_name);
                            if let Some(n) = &name {
                                known.insert(at, Known { name: n.clone(), ..Known::default() });
                            }
                            // One that changes within the function is not read.
                            let base = match places(dwarf, &unit, e.attr_value(gimli::DW_AT_frame_base))?[..] {
                                [(None, l)] => l,
                                _ => Loc::Odd,
                            };
                            for (low, high) in &ranges {
                                if let (None, Some(o)) = (&name, origin) {
                                    funcs.push((self.funcs.len(), o));
                                }
                                self.funcs.push(Func { name: name.clone().unwrap_or_default(), low: *low, high: *high, base });
                            }
                        } else if ranges.is_empty() {
                            // A block without code of its own has that of what is around it.
                            ranges = stack.iter().rev().find_map(|s| if let Inside::Scope(r, _) = &s.1 { Some(r.clone()) } else { None }).unwrap_or_default();
                        }
                        stack.push((depth, Inside::Scope(ranges, owner)));
                    }
                    gimli::DW_TAG_variable | gimli::DW_TAG_formal_parameter => {
                        let name = text(gimli::DW_AT_name);
                        let scope = stack.iter().rev().find_map(|s| if let Inside::Scope(r, o) = &s.1 { Some((r.clone(), *o)) } else { None });
                        let (scope, owner) = scope.map_or((None, 0), |s| (Some(s.0), s.1));
                        let mut places = places(dwarf, &unit, e.attr_value(gimli::DW_AT_location))?;
                        if let Some(v) = e.attr_value(gimli::DW_AT_const_value).filter(|_| places.is_empty()) {
                            places = vec![(None, constant(v))];
                        }
                        if let Some(n) = &name {
                            let fixed = matches!(places[..], [(None, Loc::At(_) | Loc::Value(_))]);
                            known.insert(at, Known { name: n.clone(), ty: of, places: if fixed { places.clone() } else { vec![] } });
                        }
                        // A declaration, or the pattern of a function that is only built into others.
                        if e.has_attr(gimli::DW_AT_declaration) || scope.as_ref().map_or(places.is_empty(), Vec::is_empty) {
                            continue;
                        }
                        if let Some(o) = origin.filter(|_| name.is_none()) {
                            vars.push((self.vars.len(), o));
                        }
                        self.vars.push(Var { name: name.unwrap_or_default(), ty: of, scope, places, arg: e.tag() == gimli::DW_TAG_formal_parameter, owner, level: stack.len() });
                    }
                    gimli::DW_TAG_base_type => {
                        let kind = match e.attr_value(gimli::DW_AT_encoding) {
                            Some(AttributeValue::Encoding(k)) => k.0,
                            _ => 0,
                        };
                        self.types.insert(at, Type::Base { size, kind });
                        self.called.extend(text(gimli::DW_AT_name).map(|n| (at, Called::Name(n))));
                    }
                    gimli::DW_TAG_typedef | gimli::DW_TAG_const_type | gimli::DW_TAG_volatile_type | gimli::DW_TAG_restrict_type | gimli::DW_TAG_atomic_type => {
                        self.types.insert(at, Type::Same(of));
                        let word = match e.tag() {
                            gimli::DW_TAG_const_type => Called::Word("const"),
                            gimli::DW_TAG_volatile_type => Called::Word("volatile"),
                            gimli::DW_TAG_typedef => Called::Name(text(gimli::DW_AT_name).unwrap_or_default()),
                            _ => Called::Word(""),
                        };
                        self.called.insert(at, word);
                    }
                    // A reference of C++ is a pointer that the code does not show.
                    gimli::DW_TAG_pointer_type | gimli::DW_TAG_reference_type | gimli::DW_TAG_rvalue_reference_type => {
                        self.types.insert(at, Type::Pointer(of));
                    }
                    gimli::DW_TAG_structure_type | gimli::DW_TAG_union_type | gimli::DW_TAG_class_type => {
                        self.types.insert(at, Type::Struct { size, fields: vec![] });
                        self.called.extend(text(gimli::DW_AT_name).map(|n| (at, Called::Name(n))));
                        stack.push((depth, Inside::Type(at)));
                    }
                    gimli::DW_TAG_enumeration_type => {
                        self.types.insert(at, Type::Enum { size, values: vec![] });
                        self.called.extend(text(gimli::DW_AT_name).map(|n| (at, Called::Name(n))));
                        stack.push((depth, Inside::Type(at)));
                    }
                    gimli::DW_TAG_array_type => {
                        self.types.insert(at, Type::Array { of, counts: vec![] });
                        stack.push((depth, Inside::Type(at)));
                    }
                    tag @ (gimli::DW_TAG_member | gimli::DW_TAG_inheritance | gimli::DW_TAG_enumerator | gimli::DW_TAG_subrange_type) => {
                        // A static member lies elsewhere, and its definition points here.
                        if tag == gimli::DW_TAG_member && e.has_attr(gimli::DW_AT_declaration) {
                            known.extend(text(gimli::DW_AT_name).map(|n| (at, Known { name: n, ty: of, places: vec![] })));
                            continue;
                        }
                        let Some((_, Inside::Type(parent))) = stack.last() else { continue };
                        match (self.types.get_mut(parent), tag) {
                            (Some(Type::Struct { fields, .. }), gimli::DW_TAG_member | gimli::DW_TAG_inheritance) => {
                                // Without a place it is the first one. DWARF 2 and 3 have it as an expression.
                                let place = match e.attr_value(gimli::DW_AT_data_member_location) {
                                    None => Some(0),
                                    Some(v) => v.udata_value().or_else(|| {
                                        let mut ops = v.exprloc_value()?.operations(unit.encoding());
                                        match (ops.next(), ops.next()) {
                                            (Ok(Some(Operation::PlusConstant { value })), Ok(None)) => Some(value),
                                            _ => None,
                                        }
                                    }),
                                };
                                let not_read = e.has_attr(gimli::DW_AT_bit_size) || place.is_none();
                                let name = if tag == gimli::DW_TAG_member { text(gimli::DW_AT_name).unwrap_or_default() } else { "(base)".into() };
                                fields.push((name, place.unwrap_or(0), of, not_read));
                            }
                            (Some(Type::Enum { values, .. }), gimli::DW_TAG_enumerator) => {
                                let value = e.attr_value(gimli::DW_AT_const_value).and_then(|v| v.udata_value().map(|u| u as i64).or_else(|| v.sdata_value()));
                                if let (Some(n), Some(v)) = (text(gimli::DW_AT_name), value) {
                                    values.push((n, v));
                                }
                            }
                            (Some(Type::Array { counts, .. }), gimli::DW_TAG_subrange_type) => {
                                counts.push(number(gimli::DW_AT_count).or_else(|| number(gimli::DW_AT_upper_bound).and_then(|n| n.checked_add(1))).unwrap_or(0));
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
        // An inlined method of C++ points at its pattern, and that at its declaration in the class.
        let named = |mut o: usize| {
            for _ in 0..8 {
                match known.get(&o) {
                    Some(k) => return Some(k),
                    None => o = *same.get(&o)?,
                }
            }
            None
        };
        for (i, o) in funcs {
            if let Some(k) = named(o) {
                self.funcs[i].name.clone_from(&k.name);
            }
        }
        for (i, o) in owners {
            if let Some(k) = named(o).filter(|_| self.owners[i].is_empty()) {
                self.owners[i].clone_from(&k.name);
            }
        }
        for (i, o) in vars {
            if let Some(k) = named(o) {
                let v = &mut self.vars[i];
                v.name.clone_from(&k.name);
                v.ty = v.ty.or(k.ty);
                if v.places.is_empty() {
                    v.places.clone_from(&k.places);
                }
            }
        }
        self.twice = (0..self.full.len()).filter(|i| sources.get(&tidy(&self.full[*i])).is_some_and(|s| s.0 > 1)).collect();
        let shared: HashSet<&Vec<String>> = sources.values().filter(|s| s.0 > 1).flat_map(|s| &s.1).collect();
        self.beside = (0..self.full.len())
            .filter_map(|i| {
                let parts = rooted(&self.full[i]);
                // The outermost one, so that all files in it have the same words.
                let folder = shared.iter().filter(|d| parts.starts_with(d)).min_by_key(|d| d.len())?.join("/");
                Some((i, if folder.is_empty() { "/".into() } else { folder }))
            })
            .collect();
        self.rows.sort_by_key(|r| (r.at, !r.end));
        self.funcs.sort_by_key(|f| f.low);
        Ok(())
    }

    fn lines(&mut self, dwarf: &gimli::Dwarf<Slice<'_>>, unit: &gimli::Unit<Slice<'_>>) -> Result<(), gimli::Error> {
        let Some(program) = unit.line_program.clone() else { return Ok(()) };
        let mut rows = program.rows();
        let mut run: Vec<Row> = vec![];
        let mut seen: HashMap<u64, usize> = HashMap::new();
        while let Some((header, row)) = rows.next_row()? {
            let file = match seen.get(&row.file_index()) {
                Some(f) => *f,
                None => {
                    let mut name = String::new();
                    // The first folder of the list is the one that the compiler ran in, so it is not put before the name again.
                    let mut from = unit.comp_dir;
                    if let Some(f) = row.file(header) {
                        from = from.filter(|_| f.directory_index() != 0);
                        name = dwarf.attr_string(unit, f.path_name())?.to_string_lossy().into_owned();
                        if let Some(d) = f.directory(header).filter(|_| !name.starts_with('/')) {
                            name = format!("{}/{name}", dwarf.attr_string(unit, d)?.to_string_lossy());
                        }
                    }
                    let name = joined(from, name);
                    let i = self.full.iter().position(|f| *f == name).unwrap_or(self.full.len());
                    if i == self.full.len() {
                        self.full.push(name);
                    }
                    seen.insert(row.file_index(), i);
                    i
                }
            };
            run.push(Row { at: row.address() as u32, file, line: row.line().map_or(0, |l| l.get() as u32), stmt: row.is_stmt(), end: row.end_sequence() });
            if row.end_sequence() {
                // As above: what begins at 0 is not in the program.
                if run[0].at != 0 {
                    self.rows.append(&mut run);
                }
                run.clear();
            }
        }
        Ok(())
    }

    /// The row that an address belongs to. A line 0 is code that no line stands for.
    pub(crate) fn row(&self, at: u32) -> Option<Row> {
        self.rows[..self.rows.partition_point(|r| r.at <= at)].last().filter(|r| !r.end && r.line > 0).copied()
    }

    pub(crate) fn func(&self, at: u32) -> Option<&Func> {
        self.funcs.iter().find(|f| (f.low..f.high).contains(&at))
    }

    /// Where up to `most` functions begin, spread over the program. Those in the RAM are left out: they are copied there later.
    pub(crate) fn starts(&self, most: usize) -> Vec<u32> {
        let all: Vec<u32> = self.funcs.iter().map(|f| f.low).filter(|at| *at < 0x2000_0000).collect();
        all.iter().step_by(all.len().div_ceil(most).max(1)).copied().collect()
    }

    /// `main, main.c:12`, or what of it is known.
    pub(crate) fn place(&self, at: u32) -> String {
        let func = self.func(at).map(|f| f.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "code without a name".into());
        match self.row(at) {
            Some(r) => format!("{func}, {}:{}", self.short(r.file), r.line),
            None => func,
        }
    }

    /// A file as a person tells it from the others: its name, with as many folders before it as another file of that name asks for.
    fn short(&self, file: usize) -> String {
        let name = last(&self.full[file]);
        let own = known(&self.full[file]);
        let others: Vec<Vec<String>> = self.full.iter().filter(|f| last(f) == name).map(|f| known(f)).filter(|o| *o != own).collect();
        if others.is_empty() {
            return name.into();
        }
        let from = (0..own.len()).rev().find(|from| !others.iter().any(|o| o.ends_with(&own[*from..]))).unwrap_or(0);
        own[from..].join("/")
    }

    /// The files whose name another one has too, each as [`Info::short`] names it.
    pub(crate) fn alike(&self) -> Vec<(usize, String)> {
        let mut names: HashMap<&str, usize> = HashMap::new();
        for f in &self.full {
            *names.entry(last(f)).or_default() += 1;
        }
        (0..self.full.len()).filter(|i| names[last(&self.full[*i])] > 1).map(|i| (i, self.short(i))).filter(|(i, n)| n != last(&self.full[*i])).collect()
    }

    /// Why it is not sure which file a line is of. None: it is sure, as far as the ELF can say it. The ELF gives no sign when
    /// two folders have one name and no source in common. When they have one, files outside of what that source and its compile
    /// folder share are taken as sure.
    pub(crate) fn unsure(&self, file: usize) -> Option<String> {
        let full = &self.full[file];
        let why = if self.twice.contains(&file) {
            format!("More than one part of the program was compiled from {full}. The ELF does not say whether that is one file or several with this name, so a line that is shown for it can be one of another file")
        } else {
            // No name of a file: who hears it for one file of the folder has heard it for all.
            format!("The folder \"{}\" in the ELF can stand for several folders, since more than one part of the program was compiled from the same source in it. The ELF does not say whether that is so, and then a line that is shown for a file in it can be one of another file", self.beside.get(&file)?)
        };
        (!there(full)).then_some(why)
    }

    /// Where the body of a function begins: at the second address of its lines, behind the instructions that make room for
    /// its variables. GDB does the same.
    pub(crate) fn body(&self, f: &Func) -> u32 {
        self.rows.iter().filter(|r| !r.end && r.line > 0).map(|r| r.at).find(|at| *at > f.low && *at < f.high).unwrap_or(f.low)
    }

    /// Whether a variable has no value yet where the core stands: in the first instructions of a function, which make room for its
    /// variables and put the arguments there. A place that the ELF gives for a range of code is right there, and so is a fixed
    /// address.
    pub(crate) fn unmade(&self, v: &Var, at: u32, regs: &[u32; 16]) -> bool {
        let (Some(f), [(None, loc)]) = (self.func(at), &v.places[..]) else { return false };
        let made = match (*loc, f.base) {
            // Not one of r0 to pc. `locate` says that it is not read, which is so after a step too.
            (Loc::Register(n) | Loc::Sum(n, _) | Loc::Base(n, _), _) if n > 15 => true,
            // The first arguments come in r0 to r3. All other registers still have what the caller kept in them.
            (Loc::Register(n) | Loc::Sum(n, _), _) => v.arg && n < 4,
            // From the CFA on it is the stack of the caller, who has put the other arguments there.
            (Loc::Cfa(off), _) => off >= 0,
            (Loc::Frame(off), Loc::Cfa(from)) => from.saturating_add(off) >= 0,
            (Loc::FrameSum(_), Loc::Cfa(_)) => true,
            (Loc::Base(..) | Loc::Frame(_) | Loc::FrameSum(_), _) => false,
            (Loc::At(_) | Loc::Value(_) | Loc::Gone | Loc::Odd, _) => true,
        };
        if made || at != f.low && at >= self.body(f) {
            return false;
        }
        // The compiler can put a part of a function elsewhere. Where such a part begins, the stack has room for the variables
        // already, so the CFA is not the stack pointer.
        !self.caller(f.low, regs, &mut |_| Ok(0)).is_ok_and(|x| x.0 != regs[13])
    }

    /// The addresses of `FUNCTION` or `FILE:LINE`. A line without code stands for the next one that has some.
    pub(crate) fn find(&self, place: &str) -> Result<Vec<u32>, String> {
        let Some((file, line)) = place.rsplit_once(':') else {
            let all: Vec<u32> = self.funcs.iter().filter(|f| f.name == place).map(|f| self.body(f)).collect();
            return if all.is_empty() { Err(format!("the program has no function {place}")) } else { Ok(all) };
        };
        let line: u32 = line.parse().ok().filter(|l| *l > 0).ok_or_else(|| format!("{place}: write FILE:LINE or the name of a function"))?;
        let ends = format!("/{file}");
        // As the ELF writes it, or as Kernel does.
        let is = |full: &String| full == file || full.ends_with(&ends) || format!("/{}", known(full).join("/")).ends_with(&ends);
        let files: Vec<usize> = (0..self.full.len()).filter(|i| is(&self.full[*i])).collect();
        if files.is_empty() {
            return Err(format!("no code of the program is from a file {file}"));
        }
        // A file whose code the linker threw out is in nobody's way, and two paths can lead to one file.
        let coded: Vec<usize> = files.iter().copied().filter(|i| self.rows.iter().any(|r| r.file == *i)).collect();
        if let Some(two) = coded.iter().find(|i| known(&self.full[**i]) != known(&self.full[coded[0]])) {
            return Err(format!("{file} is {} and {}: write more of the path", self.full[coded[0]], self.full[*two]));
        }
        let here = |r: &&Row| files.contains(&r.file) && r.stmt && !r.end;
        let next = self.rows.iter().filter(here).map(|r| r.line).filter(|l| *l >= line).min().ok_or_else(|| format!("{file} has no code at line {line} or behind it"))?;
        Ok(self.at_line(&files, next))
    }

    /// Where just this line of these files begins: the first address in each function that has it. Empty: it has no code.
    pub(crate) fn at_line(&self, files: &[usize], line: u32) -> Vec<u32> {
        let mut out: Vec<(Option<u32>, u32)> = vec![];
        for r in self.rows.iter().filter(|r| files.contains(&r.file) && r.stmt && !r.end && r.line == line) {
            let f = self.func(r.at).map(|f| f.low);
            if !out.iter().any(|o| o.0 == f) {
                out.push((f, r.at));
            }
        }
        out.into_iter().map(|o| o.1).collect()
    }

    /// The function that a variable belongs to.
    pub(crate) fn owner(&self, v: &Var) -> &str {
        self.owners.get(v.owner).map_or("", String::as_str)
    }

    /// The arguments and locals that an address can see. Those of the innermost block come first, and an argument before a local.
    pub(crate) fn around(&self, at: u32) -> Vec<&Var> {
        let mut out: Vec<&Var> = self.vars.iter().filter(|v| !v.name.is_empty() && v.scope.as_ref().is_some_and(|s| s.iter().any(|r| (r.0..r.1).contains(&at)))).collect();
        // Functions that were inlined later have a higher number. An outer block of the same function comes after its inner one.
        out.sort_by_key(|v| (std::cmp::Reverse(v.owner), !v.arg, std::cmp::Reverse(v.level)));
        out
    }

    /// The entry of the type behind typedef, const and volatile.
    fn key(&self, ty: Option<usize>) -> Option<usize> {
        let mut key = ty?;
        for _ in 0..32 {
            let Type::Same(of) = self.types.get(&key)? else { return Some(key) };
            key = (*of)?;
        }
        None
    }

    /// The type behind typedef, const and volatile.
    pub(crate) fn plain(&self, ty: Option<usize>) -> Option<&Type> {
        self.types.get(&self.key(ty)?)
    }

    /// Whether it is char, of which texts are made. uint8_t is a number.
    pub(crate) fn is_char(&self, ty: Option<usize>) -> bool {
        self.key(ty).and_then(|k| self.called.get(&k)).is_some_and(|c| matches!(c, Called::Name(n) if n == "char"))
    }

    /// The struct of this name. Every file that uses it has one of its own, and they are the same.
    pub(crate) fn structure(&self, name: &str) -> Option<usize> {
        let is = |k: &usize| matches!(self.called.get(k), Some(Called::Name(n)) if n == name);
        self.types.iter().filter(|(k, t)| matches!(t, Type::Struct { fields, .. } if !fields.is_empty()) && is(k)).map(|x| *x.0).min()
    }

    /// The type as it is written in C.
    pub(crate) fn type_name(&self, ty: Option<usize>) -> String {
        self.name_in(ty, 0)
    }

    fn name_in(&self, ty: Option<usize>, depth: u8) -> String {
        // A type that is not there is void.
        let Some(key) = ty else { return "void".into() };
        if depth > 16 {
            return "...".into();
        }
        match (self.called.get(&key), self.types.get(&key)) {
            (Some(Called::Name(n)), _) if !n.is_empty() => n.clone(),
            (Some(Called::Word(w)), Some(Type::Same(of))) if !w.is_empty() => {
                // The word stands behind the star when the pointer itself is const.
                let inner = self.name_in(*of, depth + 1);
                if inner.ends_with('*') { format!("{inner} {w}") } else { format!("{w} {inner}") }
            }
            (_, Some(Type::Same(of))) => self.name_in(*of, depth + 1),
            (_, Some(Type::Pointer(of))) => {
                let inner = self.name_in(*of, depth + 1);
                if inner.ends_with('*') { format!("{inner}*") } else { format!("{inner} *") }
            }
            (_, Some(Type::Array { of, counts })) => format!("{}{}", self.name_in(*of, depth + 1), counts.iter().map(|n| format!("[{n}]")).collect::<String>()),
            (_, Some(Type::Struct { .. })) => "struct".into(),
            (_, Some(Type::Enum { .. })) => "enum".into(),
            _ => "a type that is not read".into(),
        }
    }

    pub(crate) fn size(&self, ty: Option<usize>) -> Option<u64> {
        self.size_in(ty, 0)
    }

    /// An array in a damaged file can be one of itself, which has no size and no end.
    fn size_in(&self, ty: Option<usize>, depth: u8) -> Option<u64> {
        if depth > 32 {
            return None;
        }
        Some(match self.plain(ty)? {
            Type::Base { size, .. } | Type::Enum { size, .. } | Type::Struct { size, .. } => *size,
            Type::Pointer(_) => 4,
            Type::Array { of, counts } => counts.iter().try_fold(self.size_in(*of, depth + 1)?, |a, n| a.checked_mul(*n))?,
            Type::Same(_) => return None,
        })
    }

    /// Undoes one call: the address that the function's frame is counted from (its CFA), and the registers of the caller.
    /// `at` is an address in the function; `word` reads the stack.
    pub(crate) fn caller(&self, at: u32, regs: &[u32; 16], word: &mut dyn FnMut(u32) -> Result<u32, String>) -> Result<(u32, [u32; 16]), String> {
        let mut frame = gimli::DebugFrame::new(&self.frame, LittleEndian);
        frame.set_address_size(4);
        let bases = gimli::BaseAddresses::default();
        let mut ctx = gimli::UnwindContext::new();
        let row = frame.unwind_info_for_address(&bases, &mut ctx, u64::from(at), gimli::DebugFrame::cie_from_offset).map_err(|_| format!("the ELF does not say how the code at {at:#010x} keeps its return address"))?;
        let odd = || format!("the frame of the code at {at:#010x} is of a kind that is not read");
        let cfa = match row.cfa() {
            CfaRule::RegisterAndOffset { register, offset } => regs.get(usize::from(register.0)).map(|r| i64::from(*r).wrapping_add(*offset) as u32).ok_or_else(odd)?,
            CfaRule::Expression(_) => return Err(odd()),
        };
        let mut out = *regs;
        for n in (0..13u16).chain([14]) {
            let v = &mut out[usize::from(n)];
            match row.register(gimli::Register(n)) {
                None | Some(RegisterRule::Undefined | RegisterRule::SameValue) => {}
                Some(RegisterRule::Offset(o)) => *v = word(i64::from(cfa).wrapping_add(o) as u32)?,
                Some(RegisterRule::ValOffset(o)) => *v = i64::from(cfa).wrapping_add(o) as u32,
                Some(RegisterRule::Register(r)) => *v = *regs.get(usize::from(r.0)).ok_or_else(odd)?,
                Some(_) => return Err(odd()),
            }
        }
        out[13] = cfa;
        out[15] = out[14] & !1;
        Ok((cfa, out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::values::{Kind, Place, View, locate};

    fn var(name: &str, places: Vec<(Option<(u32, u32)>, Loc)>) -> Var {
        Var { name: name.into(), ty: None, scope: Some(vec![(0x100, 0x140)]), places, arg: false, owner: 0, level: 1 }
    }

    /// Worked out by hand: `f` begins at 0x100 with `push {r4, r7, lr}` and `sub sp, #12`, and its body at 0x104. There the stack
    /// pointer of the caller is 24 above that of `f`.
    #[test]
    fn a_variable_has_no_value_before_its_function_has_made_room() {
        let row = |at, line| Row { at, file: 0, line, stmt: true, end: false };
        let func = |base| Info { rows: vec![row(0x100, 1), row(0x104, 2)], funcs: vec![Func { name: "f".into(), low: 0x100, high: 0x140, base }], ..Info::default() };
        let mut regs = [0u32; 16];
        regs[13] = 0x2000_4fe8;
        let of = |base, v: &Var| [0x100, 0x102, 0x104].map(|at| func(base).unmade(v, at, &regs));
        let (early, never) = ([true, true, false], [false; 3]);
        let whole = |l| var("x", vec![(None, l)]);
        let arg = |l| Var { arg: true, ..whole(l) };
        for l in [Loc::Frame(-8), Loc::Cfa(-8), Loc::Base(13, 4), Loc::Register(5), Loc::Register(0), Loc::Sum(4, 1)] {
            assert_eq!(of(Loc::Cfa(0), &whole(l)), early, "{l:?}");
        }
        assert_eq!((of(Loc::Cfa(0), &arg(Loc::Register(4))), of(Loc::Register(7), &whole(Loc::Frame(8))), of(Loc::Register(7), &whole(Loc::FrameSum(-8)))), (early, early, early));
        // The fifth argument lies on the stack of the caller, and the first one is in r0. A constant is what it is.
        assert_eq!((of(Loc::Cfa(0), &arg(Loc::Frame(0))), of(Loc::Cfa(0), &arg(Loc::Register(0)))), (never, never));
        // Register 64 is s0 of the FPU, which is not read: `locate` says so, and a step would not change it.
        for l in [Loc::At(0x2000_0000), Loc::Value(3), Loc::FrameSum(-8), Loc::Gone, Loc::Register(64), Loc::Sum(64, 1), Loc::Base(64, 4)] {
            assert_eq!(of(Loc::Cfa(0), &whole(l)), never, "{l:?}");
        }
        assert_eq!(of(Loc::Cfa(0), &var("x", vec![(Some((0x100, 0x140)), Loc::Register(5))])), never);
        // Lines that name no body: only the first instruction is known to be before it.
        let bare = Info { rows: vec![row(0x100, 1)], ..func(Loc::Cfa(0)) };
        assert_eq!([0x100, 0x102].map(|at| bare.unmade(&whole(Loc::Frame(-8)), at, &regs)), [true, false]);
        // The entries of `.debug_frame`, by hand: a function begins with the CFA at sp, and a part that the compiler moved with it
        // 24 above.
        let framed = |off: u8| {
            let mut b = vec![12, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 1, 0, 2, 0x7c, 14, 0x0c, 13, 0];
            b.extend_from_slice(&[16, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0x40, 0, 0, 0, 0x0e, off, 0, 0]);
            let info = Info { frame: b, ..func(Loc::Cfa(0)) };
            assert_eq!(info.caller(0x100, &regs, &mut |_| Ok(0)).map(|x| x.0), Ok(0x2000_4fe8 + u32::from(off)));
            [0x100, 0x102, 0x104].map(|at| info.unmade(&whole(Loc::Frame(-8)), at, &regs))
        };
        assert_eq!((framed(0), framed(24)), (early, never));
    }

    /// Worked out by hand: GCC counts a local from the stack pointer of the caller (DW_OP_call_frame_cfa), clang without
    /// optimization from r7 (DW_OP_reg7). A local at -20 of a CFA of 0x20005000 lies at 0x20004fec.
    #[test]
    fn a_local_on_the_stack_is_counted_from_the_base_of_its_function() {
        let func = |base| Info { funcs: vec![Func { name: "f".into(), low: 0x100, high: 0x140, base }], ..Info::default() };
        let mut regs = [None; 16];
        regs[7] = Some(0x2000_4ff0);
        let view = View { look: 0x110, regs, cfa: Some(0x2000_5000) };
        let at = |base, l| locate(&func(base), &var("x", vec![(None, l)]), &view).map_err(|e| e.kind);
        assert_eq!(at(Loc::Cfa(0), Loc::Frame(-20)), Ok(Place::Memory(0x2000_4fec)));
        assert_eq!(at(Loc::Register(7), Loc::Frame(-4)), Ok(Place::Memory(0x2000_4fec)));
        assert_eq!(at(Loc::Register(7), Loc::Cfa(-20)), Ok(Place::Memory(0x2000_4fec)));
        // The address of a local, which is a value and lies nowhere.
        assert_eq!(at(Loc::Cfa(0), Loc::FrameSum(-20)), Ok(Place::Value(0x2000_4fec)));
        // What must not pass: a base that changes in the function, and a register that was not saved.
        assert_eq!(at(Loc::Odd, Loc::Frame(-4)), Err(Kind::Other));
        assert_eq!(at(Loc::Register(6), Loc::Frame(-4)), Err(Kind::Register));
        assert_eq!(locate(&func(Loc::Cfa(0)), &var("x", vec![(None, Loc::Frame(-20))]), &View { look: 0x110, regs, cfa: None }).unwrap_err().kind, Kind::Register);
        // Another range of the code has a place, and this one does not.
        assert_eq!(locate(&func(Loc::Cfa(0)), &var("x", vec![(Some((0x120, 0x130)), Loc::Register(0))]), &view).unwrap_err().kind, Kind::Gone);
    }

    /// A program of two parts, written by hand after version 4 of the DWARF standard. Each part was compiled from `src/init.c` in a
    /// folder of its own. Line 10 of the first is at 0x100 in the function `one`, and line 10 of the second at 0x200 in `two`.
    fn two_parts(folders: [&str; 2]) -> Info {
        two_parts_and(folders, None)
    }

    /// The same, where each part has line 20 of a `cfg.h` out of this folder too, 2 bytes behind its line 10.
    fn two_parts_and(folders: [&str; 2], header: Option<&str>) -> Info {
        two_parts_of(folders, "src", header.map(|h| [h; 2]))
    }

    /// The same with the folder of `init.c` as the compiler was given it, and with a folder for the `cfg.h` of each part.
    fn two_parts_of(folders: [&str; 2], source: &str, headers: Option<[&str; 2]>) -> Info {
        two_parts_named(&format!("{source}/init.c"), folders, source, headers)
    }

    /// The same with the name that each part has itself. The lines are still of `init.c`.
    fn two_parts_named(name: &str, folders: [&str; 2], source: &str, headers: Option<[&str; 2]>) -> Info {
        let (mut units, mut lines): (Vec<u8>, Vec<u8>) = (vec![], vec![]);
        for (n, (folder, at)) in folders.into_iter().zip([0x100u32, 0x200]).enumerate() {
            let header = headers.map(|h| h[n]);
            // Version, abbreviations, size of an address, and then the entry: name, folder, place of the lines.
            let mut unit: Vec<u8> = vec![4, 0, 0, 0, 0, 0, 4, 1];
            unit.extend_from_slice(name.as_bytes());
            unit.push(0);
            unit.extend_from_slice(folder.as_bytes());
            unit.push(0);
            unit.extend_from_slice(&(lines.len() as u32).to_le_bytes());
            units.extend_from_slice(&(unit.len() as u32).to_le_bytes());
            units.extend(unit);
            // How the lines are packed, the folder of the source and that of the header, and the files in them.
            let mut head: Vec<u8> = vec![1, 1, 1, 0xfb, 14, 13, 0, 1, 1, 1, 1, 0, 0, 0, 1, 0, 0, 1];
            head.extend_from_slice(source.as_bytes());
            head.push(0);
            if let Some(h) = header {
                head.extend_from_slice(h.as_bytes());
                head.push(0);
            }
            head.extend_from_slice(b"\0init.c\0\x01\0\0");
            if header.is_some() {
                head.extend_from_slice(b"cfg.h\0\x02\0\0");
            }
            head.push(0);
            let mut part: Vec<u8> = vec![4, 0];
            part.extend_from_slice(&(head.len() as u32).to_le_bytes());
            part.extend(head);
            // The address, 9 lines on, a row, 4 bytes on, the end. With a header, half way: file 2, 10 lines on, a row.
            part.extend_from_slice(&[0, 5, 2]);
            part.extend_from_slice(&at.to_le_bytes());
            part.extend_from_slice(if header.is_some() { &[3, 9, 1, 2, 2, 4, 2, 3, 10, 1, 2, 2, 0, 1, 1] } else { &[3, 9, 1, 2, 4, 0, 1, 1] });
            lines.extend_from_slice(&(part.len() as u32).to_le_bytes());
            lines.extend(part);
        }
        let entry = vec![1, 0x11, 0, 0x03, 0x08, 0x1b, 0x08, 0x10, 0x17, 0, 0, 0];
        let sections = HashMap::from([("info".to_string(), units), ("abbrev".to_string(), entry), ("line".to_string(), lines)]);
        let func = |name: &str, low: u32| Func { name: name.into(), low, high: low + 4, base: Loc::Odd };
        let mut info = Info { funcs: vec![func("one", 0x100), func("two", 0x200)], ..Info::default() };
        info.fill(&load(&sections).unwrap()).unwrap();
        info
    }

    /// `make` runs in boot and in app, and each compiles its own `src/init.c`: a line of the one is no line of the other.
    #[test]
    fn two_files_with_one_relative_name_stay_two() {
        let info = two_parts(["/w/boot", "/w/app"]);
        assert_eq!(info.full, ["/w/boot/src/init.c", "/w/app/src/init.c"]);
        assert_eq!((info.at_line(&[0], 10), info.at_line(&[1], 10)), (vec![0x100], vec![0x200]));
        assert_eq!((info.find("boot/src/init.c:10"), info.find("app/src/init.c:10")), (Ok(vec![0x100]), Ok(vec![0x200])));
        // The name that both have is no answer, and the person sees what to write.
        let both = info.find("init.c:10").unwrap_err();
        assert!(both.contains("/w/boot/src/init.c and /w/app/src/init.c"), "{both}");
        assert_eq!((info.place(0x100), info.place(0x200)), ("one, boot/src/init.c:10".into(), "two, app/src/init.c:10".into()));
    }

    /// The paths of a header go through two folders and end in one file. It has the lines of both parts, and a short name.
    #[test]
    fn one_file_that_two_folders_name_is_one() {
        let info = two_parts(["/w/boot/..", "/w/app/.."]);
        assert_eq!(info.find("init.c:10"), Ok(vec![0x100, 0x200]));
        assert_eq!((info.place(0x100), info.place(0x200)), ("one, init.c:10".into(), "two, init.c:10".into()));
    }

    /// Both folders were cut off for the ELF (`-fdebug-prefix-map=$PWD=.`), so nobody can say which of two files a line is of.
    #[test]
    fn a_file_that_two_parts_name_alike_is_not_sure() {
        let info = two_parts([".", "."]);
        assert_eq!(info.full, ["./src/init.c"]);
        assert!(info.unsure(0).is_some_and(|t| t.contains("./src/init.c")));
        let two = two_parts(["/w/boot", "/w/app"]);
        assert_eq!((two.unsure(0), two.unsure(1)), (None, None));
        assert_eq!(two.alike(), [(0, "boot/src/init.c".to_string()), (1, "app/src/init.c".into())]);
    }

    /// Each part has an `inc/cfg.h` with code in it, and no part is compiled from a header. The folder that both were compiled in
    /// has one name for two, so its headers are as doubtful as its sources.
    #[test]
    fn a_header_below_a_folder_that_stands_for_two_is_not_sure() {
        let info = two_parts_and([".", "."], Some("inc"));
        assert_eq!(info.full, ["./src/init.c", "./inc/cfg.h"]);
        assert_eq!(info.at_line(&[1], 20), [0x102, 0x202]);
        assert!(info.unsure(1).is_some_and(|t| t.contains("\".\"") && !t.contains("cfg.h")), "{:?}", info.unsure(1));
        // A header of the compiler is not below that folder. Folders that have names of their own are told apart.
        assert_eq!(two_parts_and([".", "."], Some("/usr/include")).unsure(1), None);
        let two = two_parts_and(["/w/boot", "/w/app"], Some("inc"));
        assert_eq!(two.full, ["/w/boot/src/init.c", "/w/boot/inc/cfg.h", "/w/app/src/init.c", "/w/app/inc/cfg.h"]);
        assert!((0..4).all(|i| two.unsure(i).is_none()));
    }

    /// CMake compiles in `build`, beside the sources. Two projects that were both cut off to `/src` have their headers in
    /// `/src/inc`: outside the compile folder, and still one name for two files.
    #[test]
    fn a_header_beside_a_build_folder_that_stands_for_two_is_not_sure() {
        let of = |folders, source, header| two_parts_of(folders, source, Some([header; 2]));
        assert_eq!(of(["/src/build"; 2], "/src/src", "/src/inc").full, ["/src/src/init.c", "/src/inc/cfg.h"]);
        for (folders, source, header) in [
            (["/src/build"; 2], "/src/src", "/src/inc"),
            (["/src/build"; 2], "../src", "../inc"),
            (["/src/build-boot", "/src/build-app"], "/src/src", "/src/inc"),
            (["C:\\src\\build"; 2], "C:/src/src", "C:/src/inc"),
        ] {
            let info = of(folders, source, header);
            let last = info.full.len() - 1;
            assert!(info.unsure(last).is_some_and(|t| t.contains("/src\"")), "{folders:?} {:?} {:?}", info.full, info.unsure(last));
        }
        // Another folder whose name only begins alike, and one of the compiler.
        for header in ["/src2/inc", "/usr/include"] {
            assert_eq!(of(["/src/build"; 2], "/src/src", header).unsure(1), None, "{header}");
        }
        // Only the root is above both: the source is not sure, and nothing is known of the rest.
        let apart = of(["/build"; 2], "/src", "/src/inc");
        assert!(apart.unsure(0).is_some() && apart.unsure(1).is_none(), "{:?}", apart.unsure(1));
    }

    /// The doubt names the folder and no file, so all files in it have one text, which a person is told once. That holds too when
    /// one folder that stands for two lies in another one.
    #[test]
    fn the_files_of_a_folder_that_stands_for_two_have_one_doubt() {
        for (folders, headers) in [(["/src/build"; 2], ["/src/inc", "/src/lib/gen"]), (["/src/build", "/src/src"], ["/src/inc", "/src/src/inc"])] {
            let info = two_parts_of(folders, "/src/src", Some(headers));
            assert_eq!(info.full.len(), 3, "{:?}", info.full);
            let why = info.unsure(1).expect("a doubt");
            assert!(why.contains("\"/src\"") && !why.contains("cfg.h"), "{why}");
            assert_eq!(info.unsure(2), Some(why));
        }
    }

    /// GCC with -flto cuts a large program into parts that are all named <artificial>. No source was compiled twice there.
    #[test]
    fn the_parts_of_an_optimized_program_are_no_source_that_was_compiled_twice() {
        let of = |name| two_parts_named(name, ["/ci/fw"; 2], "src", Some(["drivers", "tasks"]));
        let info = of("<artificial>");
        assert_eq!(info.full, ["/ci/fw/src/init.c", "/ci/fw/drivers/cfg.h", "/ci/fw/tasks/cfg.h"]);
        assert_eq!([info.unsure(0), info.unsure(1), info.unsure(2)], [None, None, None]);
        // The same lines out of two parts that name one source are still in doubt.
        assert!((0..3).all(|i| of("src/init.c").unsure(i).is_some()));
    }

    #[test]
    fn a_folder_above_takes_one_part_away_and_never_the_beginning() {
        for (full, parts) in [("/a/b/../c.c", "a c.c"), ("/../a/./c.c", "a c.c"), ("../../a/../c.c", ".. .. c.c"), ("C:\\..\\a\\..\\c.c", "C: c.c"), ("a/../../c.c", ".. c.c")] {
            assert_eq!(tidy(full).join(" "), parts, "{full}");
        }
    }

    /// Clang writes the address of a global by its number in `.debug_addr`, GCC as it is. By `dwarfdump`, `reading` of the second
    /// ELF is at 0x08010024.
    #[test]
    fn globals_of_both_compilers_have_their_address() {
        use crate::crash::program::Program;
        let of = |b: &[u8], name: &str| {
            let p = Program::read("a.elf", b.to_vec()).unwrap();
            let v = p.info().unwrap().vars.iter().find(|v| v.name == name).unwrap().places.clone();
            v
        };
        assert_eq!(of(include_bytes!("../crash-sample/thermometer.elf"), "shown"), [(None, Loc::At(0x2000_0000))]);
        assert_eq!(of(include_bytes!("../crash-sample/gcc-thermometer.elf"), "reading"), [(None, Loc::At(0x0801_0024))]);
    }
}

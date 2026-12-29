//! The variables at a crash: the arguments and locals of each confirmed function, and the ones that a person names, read from
//! the dump with the places and types of the ELF's debug information (`values`, which the live debugger uses too).
//!
//! A value that the dump does not hold is said to be missing, and why: the compiler kept nothing of it there, its register was
//! not saved, or its memory is not in the dump. Nothing is put in its place. A constant in the flash is read from the ELF, which
//! holds the bytes that were written there, and it is said to come from there.

use std::cell::Cell;

use super::calls::{How, Step};
use super::flash::Differs;
use super::program::Program;
use super::read::Crash;
use super::tasks::{self, Tasks};
use super::{Answer, Build};
use crate::debug_info::{Info, Type};
use crate::values::{self, Kind, No, Place, View, shown, shown_whole};

/// Variables that are listed for one function on the stack.
const MOST: usize = 200;
/// Characters of a text behind a pointer.
const TEXT: u32 = 64;
/// The largest struct that is shown behind a pointer.
const LARGEST: u64 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// From the dump.
    Read,
    /// It cannot change while the program runs, and its bytes are those in the ELF.
    FromElf,
    /// The compiler kept nothing of it at this place.
    OptimizedAway,
    /// It was in a register, or counted from one, that was not saved.
    NotKnown,
    NotInDump,
    /// It was read from a file with memory that may be of another moment or address (`Crash::loose`), or the memory and the ELF have
    /// different bytes there (`Answer::differs`).
    NotProven,
    /// It is kept in a way that is not read, or there is no such variable.
    NotRead,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Read => "read from the dump",
            State::FromElf => "read from the ELF",
            State::OptimizedAway => "optimized away",
            State::NotKnown => "not known",
            State::NotInDump => "not in the dump",
            State::NotProven => "not proven",
            State::NotRead => "not read",
        }
    }
}

/// One variable at the crash.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Or what the person wrote, such as `s->scale`.
    pub name: String,
    /// The function that it belongs to: one that was inlined has its own. Empty for one that was named by a person.
    pub function: String,
    /// As C writes it. Empty when it is not known.
    pub ty: String,
    pub argument: bool,
    pub state: State,
    /// The value, or why there is none.
    pub text: String,
}

impl Item {
    pub fn known(&self) -> bool {
        matches!(self.state, State::Read | State::FromElf)
    }

    /// The value, or in short why there is none.
    pub fn value(&self) -> String {
        match self.state {
            State::Read => self.text.clone(),
            State::FromElf => format!("{} (from the ELF)", self.text),
            State::OptimizedAway => self.state.word().into(),
            s => format!("{}: {}", s.word(), self.text),
        }
    }
}

/// Reads a value at the place of one function.
struct Reader<'a> {
    c: &'a Crash,
    p: &'a Program,
    info: &'a Info,
    /// Whether something of the value came from the ELF.
    elf: Cell<bool>,
    /// The memory that nothing ties to the crash, and whether something of the value came from there.
    loose: &'a [(u32, u64)],
    unsure: Cell<bool>,
    /// Where the memory and the ELF have different bytes, and the first such address that something of the value came from.
    differs: &'a Differs,
    other: Cell<Option<u32>>,
    /// Whether a part of the value itself is not read, such as a bit field. What a pointer points at is not a part of it.
    part: Cell<bool>,
}

impl Reader<'_> {
    fn memory(&self, at: u32, n: usize) -> Result<Vec<u8>, String> {
        let from = u64::from(at);
        // A constant that is the same in the ELF needs no file at all.
        let same = || self.p.constant(at, n).is_some_and(|b| self.c.bytes(at, n).is_ok_and(|x| x == b));
        if self.loose.iter().any(|(start, long)| u64::from(*start) < from + n as u64 && from < u64::from(*start) + long) && !same() {
            self.unsure.set(true);
        }
        if let Some(first) = self.differs.within(at, n) {
            self.other.set(self.other.get().or(Some(first)));
        }
        self.c.bytes(at, n).or_else(|why| {
            let b = self.p.constant(at, n).ok_or(why)?;
            self.elf.set(true);
            Ok(b.to_vec())
        })
    }

    /// The value at a place, with what a pointer points at.
    fn value(&self, place: Place, ty: Option<usize>, view: &View) -> Result<String, No> {
        let n = self.info.size(ty).filter(|n| *n > 0).ok_or("the ELF does not say how large it is")?;
        let b = values::fetch(place, n, view, &mut |at, n| self.memory(at, n))?;
        let (text, whole) = shown_whole(self.info, ty, &b);
        self.part.set(!whole);
        let target = match (self.info.plain(ty), <[u8; 4]>::try_from(&b[..])) {
            (Some(Type::Pointer(of)), Ok(b)) => self.target(u32::from_le_bytes(b), *of),
            _ => String::new(),
        };
        Ok(text + &target)
    }

    /// What lies at the address in a pointer. It is said when the dump does not hold it.
    fn target(&self, at: u32, of: Option<usize>) -> String {
        if at == 0 {
            return " (null)".into();
        }
        let size = self.info.size(of).filter(|n| *n > 0);
        if size.is_none() {
            // void, or a function.
            let f = self.p.function_at(at & !1).filter(|f| at & 1 == 1 && f.at == at & !1);
            return f.map_or(String::new(), |f| format!(" <{}>", f.name));
        }
        // The pointer can be from the dump and what it points at from the ELF.
        let before = self.elf.replace(false);
        let said = if self.info.is_char(of) { self.text(at) } else {
            size.filter(|n| *n <= LARGEST).map(|n| self.memory(at, n as usize).map(|b| shown(self.info, of, &b, 0)))
        };
        let from = if self.elf.replace(before) { " (from the ELF)" } else { "" };
        let name = self.p.object(at).map(|(n, o)| if o == 0 { format!(" <{n}>") } else { format!(" <{n} + {o}>") }).unwrap_or_default();
        match said {
            Some(Ok(t)) => format!("{name} -> {t}{from}"),
            Some(Err(_)) => format!("{name} -> not in the dump"),
            None => name,
        }
    }

    /// The text behind a char pointer. None when there are other bytes than those of a text.
    fn text(&self, at: u32) -> Option<Result<String, String>> {
        let mut b = vec![];
        for i in 0..TEXT {
            match self.memory(at.wrapping_add(i), 1) {
                Ok(x) => b.extend(x),
                Err(why) => return Some(Err(why)),
            }
            if b.last() == Some(&0) {
                return values::text(&b).map(Ok);
            }
        }
        b.push(0);
        values::text(&b).map(|t| Ok(format!("{t}...")))
    }

    fn item(&self, name: String, function: &str, argument: bool, ty: Option<usize>, value: impl FnOnce() -> Result<(String, Option<usize>), No>) -> Item {
        self.elf.set(false);
        self.unsure.set(false);
        self.other.set(None);
        self.part.set(false);
        let (state, text, ty) = match value() {
            Ok((t, ty)) if self.part.get() => (State::NotRead, format!("a part of it, such as a bit field, in {t}"), ty),
            Ok((t, ty)) if self.unsure.get() => (State::NotProven, format!("{t}, by a memory file that nothing ties to this crash"), ty),
            Ok((t, ty)) if self.other.get().is_some() => (State::NotProven, format!("{t}, but at {:#010x} the memory that was read out is not the same as the ELF", self.other.get().unwrap_or_default()), ty),
            Ok((t, ty)) => (if self.elf.get() { State::FromElf } else { State::Read }, t, ty),
            Err(No { kind, why }) => (match kind {
                Kind::Gone => State::OptimizedAway,
                Kind::Register => State::NotKnown,
                Kind::Memory => State::NotInDump,
                Kind::Other => State::NotRead,
            }, why, ty),
        };
        let ty = if ty.is_some() { self.info.type_name(ty) } else { String::new() };
        Item { name, function: function.into(), ty, argument, state, text }
    }
}

/// A function on the stack as its variables need it. The place of a call is looked up in the instruction that made it: behind it
/// another range can begin.
fn view(s: &Step) -> View {
    View { look: if s.how == How::Called { s.pc.wrapping_sub(1) } else { s.pc }, regs: s.regs, cfa: s.cfa }
}

/// The memory whose values are not proven. The lists of an RTOS have their own addresses in them. When they are whole, and the crash
/// was on the stack of the task that they call the running one, they tie the files that they lie in to the crash.
pub(crate) fn unproven(c: &Crash, p: &Program, t: Option<&Tasks>) -> Vec<(u32, u64)> {
    let whole = t.filter(|t| t.whole);
    c.loose.iter().copied().filter(|part| !whole.is_some_and(|t| tasks::lie_in(p, &t.all, *part))).collect()
}

/// The arguments and locals of one function on the stack, those of the innermost inlined function first.
pub(crate) fn of(c: &Crash, p: &Program, s: &Step, loose: &[(u32, u64)], differs: &Differs) -> Vec<Item> {
    let Ok(info) = p.info() else { return vec![] };
    let r = Reader { c, p, info, elf: Cell::new(false), loose, unsure: Cell::new(false), differs, other: Cell::new(None), part: Cell::new(false) };
    let view = view(s);
    let mut out: Vec<Item> = vec![];
    for v in info.around(view.look).into_iter().take(MOST) {
        let function = info.owner(v);
        // Two blocks of one function can each have a variable of this name. The inner one comes first, and it is the one that counts.
        let hidden = out.iter().any(|i| i.function == function && i.name == v.name);
        let name = if hidden { format!("{} (of an outer block)", v.name) } else { v.name.clone() };
        out.push(r.item(name, function, v.arg, v.ty, || Ok((r.value(values::locate(info, v, &view)?, v.ty, &view)?, v.ty))));
    }
    out
}

/// Why a name has no value: it is a local or an argument where the program stopped, and no call is confirmed there, for example after
/// a stack overflow. Without this a variable of the whole program with the same name would be shown for it.
fn held_back(info: &Info, a: &Answer, asked: &str) -> Option<No> {
    let pc = a.pc.as_ref().filter(|_| a.calls.all.is_empty())?.value & !1;
    let name = asked.trim_start_matches(|c: char| c == '*' || c.is_whitespace()).split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next()?;
    let local = info.around(pc).iter().any(|v| v.name == name);
    local.then(|| No { kind: Kind::Register, why: format!("{name} is a local variable or an argument there. {}", a.calls.end.trim_end_matches('.')) })
}

/// Variables that a person names, as `x`, `x.y`, `x->y`, `x[2]` or `*x`: those that the function which crashed can see, else
/// those of the whole program.
pub fn show(c: &Crash, p: Option<&Program>, a: &mut Answer, names: &[String]) {
    let why = match (p, a.build) {
        (None, _) => Err("no ELF was selected".to_string()),
        (_, Build::Other) => Err("this ELF is another build".into()),
        (_, Build::Doubtful) => Err("something in the crash does not fit this ELF".into()),
        (Some(p), _) => p.info().map(|i| (p, i)).map_err(String::from),
    };
    let loose = p.map_or(vec![], |p| unproven(c, p, a.tasks.as_ref()));
    a.shown = names.iter().map(|n| match &why {
        Err(why) => Item { name: n.clone(), function: String::new(), ty: String::new(), argument: false, state: State::NotRead, text: why.clone() },
        Ok((p, info)) => {
            let r = Reader { c, p, info, elf: Cell::new(false), loose: &loose, unsure: Cell::new(false), differs: &a.differs, other: Cell::new(None), part: Cell::new(false) };
            let view = a.calls.all.first().map_or(View { look: 0, regs: [None; 16], cfa: None }, view);
            r.item(n.clone(), "", false, None, || {
                if let Some(no) = held_back(info, &*a, n) {
                    return Err(no);
                }
                let (place, ty, _) = values::find(info, n, &view, &mut |at, n| r.memory(at, n))?;
                Ok((r.value(place, ty, &view)?, ty))
            })
        }
    }).collect();
}

#[cfg(test)]
mod tests {
    use super::super::look;
    use super::super::read::read;
    use super::*;

    const TEXT: &str = include_str!("../../crash-sample/crash.txt");

    fn sample() -> Program {
        Program::read("a.elf", include_bytes!("../../crash-sample/thermometer.elf").to_vec()).unwrap()
    }

    fn rows(v: &[Item]) -> Vec<(&str, &str, bool, String)> {
        v.iter().map(|i| (i.function.as_str(), i.name.as_str(), i.argument, if i.known() { i.value() } else { i.state.word().into() })).collect()
    }

    /// Worked out by hand. r0 is 0x080000dc, where the ELF has the text "temp mC": 74 65 6d 70 20 6d 43 00. Read as a sensor,
    /// data is 0x706d6574 and scale 0x00436d20 = 4418848. The places are those that `dwarfdump` prints for pc 0x08000050.
    #[test]
    fn the_variables_of_the_sample_are_those_of_its_registers() {
        let a = look(&read(TEXT), Some(&sample()), None, &[]);
        assert_eq!(a.vars.len(), 3);
        let s = "0x080000dc <BOARD + 32> -> {data = 0x706d6574, scale = 4418848} (from the ELF)".to_string();
        assert_eq!(rows(&a.vars[0]), [
            ("read_sensor", "s", true, s.clone()),
            ("read_sensor", "raw", false, "optimized away".into()),
            ("temperature", "which", true, "optimized away".into()),
            ("temperature", "s", false, s),
            ("temperature", "first", false, "optimized away".into()),
        ]);
        // The text gives no r4 and r5: they are not known, and not 0.
        assert_eq!(rows(&a.vars[1]), [("show_all", "count", true, "not known".into()), ("show_all", "i", false, "not known".into())]);
        assert!(a.vars[1][0].text.contains("r4"), "{:?}", a.vars[1]);
        assert!(a.vars[2].is_empty());
    }

    /// The same crash with r4 and r5 saved, as a debugger prints them: show_all(5) at its last round, i = 4.
    #[test]
    fn a_caller_has_its_values_from_the_registers_that_were_kept() {
        let mut c = read(TEXT);
        c.kept = true;
        (4..12u8).for_each(|n| _ = c.regs.insert(super::super::read::Reg::R(n), u32::from(9 - n.min(9))));
        let a = look(&c, Some(&sample()), None, &[]);
        assert_eq!(rows(&a.vars[1]), [("show_all", "count", true, "5".into()), ("show_all", "i", false, "4".into())]);
    }

    /// The RAM of `shown` is in no paste. With a part of it one element can be read, and the whole cannot.
    #[test]
    fn a_global_is_read_from_the_memory_of_the_dump_or_is_missing() {
        let p = sample();
        let mut c = read(TEXT);
        let names: Vec<String> = ["shown[1]", "shown", "BOARD.unit", "BOARD.sensors[2].scale", "s->scale", "*s", "nobody", "shown[8]"].map(String::from).to_vec();
        let mut a = look(&c, Some(&p), None, &[]);
        show(&c, Some(&p), &mut a, &names);
        assert_eq!((a.shown[0].state, a.shown[1].state), (State::NotInDump, State::NotInDump));
        c.memory = vec![(0x2000_0004, vec![0x2a, 0, 0, 0])];
        show(&c, Some(&p), &mut a, &names);
        let got: Vec<(State, &str)> = a.shown.iter().map(|i| (i.state, i.text.as_str())).collect();
        assert_eq!(got[0], (State::Read, "42"));
        assert_eq!(got[1], (State::NotInDump, "the dump holds only 4 of the 32 bytes at 0x20000000"));
        assert_eq!(got[2], (State::FromElf, "\"temp mC\""));
        assert_eq!(got[3], (State::FromElf, "12"));
        assert_eq!(got[4], (State::FromElf, "4418848"));
        assert_eq!(got[5], (State::FromElf, "{data = 0x706d6574, scale = 4418848}"));
        assert_eq!((got[6].0, got[7].0), (State::NotRead, State::NotRead));
        assert!(got[6].1.contains("there is no variable nobody") && got[7].1.contains("only 8 elements"), "{got:?}");
        // Two values for one byte: neither is taken.
        c.memory.push((0x2000_0004, vec![7]));
        show(&c, Some(&p), &mut a, &names[..1]);
        assert_eq!((a.shown[0].state, a.shown[0].text.contains("two values")), (State::NotInDump, true));
    }

    /// In the abbreviations of this ELF one kind of entry is a field of a struct: 3b 0b 38 0b are its line in the source and its
    /// offset. With 0d for 3b that line is the size of a bit field, so every field of the program is one.
    #[test]
    fn a_struct_with_bit_fields_is_not_read_and_a_pointer_to_it_is() {
        let mut elf = include_bytes!("../../crash-sample/thermometer.elf").to_vec();
        let at: Vec<usize> = (0..elf.len() - 4).filter(|i| elf[*i..*i + 4] == [0x3b, 0x0b, 0x38, 0x0b]).collect();
        assert_eq!(at.len(), 1);
        let c = read(TEXT);
        let names = ["BOARD".to_string(), "*s".into(), "s".into()];
        let of = |b: &[u8]| {
            let p = Program::read("a.elf", b.to_vec()).unwrap();
            let mut a = look(&c, Some(&p), None, &[]);
            show(&c, Some(&p), &mut a, &names);
            a.shown.iter().map(|i| (i.state, i.known())).collect::<Vec<_>>()
        };
        // s itself is r0, from the dump. What it points at is in the ELF.
        assert_eq!(of(&elf), [(State::FromElf, true), (State::FromElf, true), (State::Read, true)]);
        elf[at[0]] = 0x0d;
        assert_eq!(of(&elf), [(State::NotRead, false), (State::NotRead, false), (State::Read, true)]);
    }

    /// What must not happen: values by the places of another build.
    #[test]
    fn another_build_gives_no_values() {
        let p = Program::read("b.elf", include_bytes!("../../crash-sample/release-debug.elf").to_vec()).unwrap();
        let c = read(TEXT);
        let mut a = look(&c, Some(&p), None, &[]);
        show(&c, Some(&p), &mut a, &["reading".into()]);
        assert!(a.vars.is_empty());
        assert_eq!((a.shown[0].state, a.shown[0].text.as_str()), (State::NotRead, "this ELF is another build"));
    }
}

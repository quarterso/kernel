//! The debugger's window: breakpoints beside the code, the calls, the values as a tree, what the program writes, a
//! picture of its memory, and its machine code. The debugger itself lives in `quarter-cdev`. All questions to it wait for
//! an answer, so they are asked away from the window's own time.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{AnyElement, App, Bounds, Context, Div, Entity, FontWeight, PathBuilder, Pixels, Role, ScrollHandle, SharedString, Stateful, Window, canvas, div, point, prelude::*, px, relative};
use quarter_cdev::build::{self, BuildRequest};
use quarter_cdev::debug::{Breakpoint, DebugEvent, DebugRequest, Debugger, Disassembly, Memory, StackFrame};
use quarter_cdev::look::{self, Look};
use quarter_cdev::picture::{self, Area, MemPicture, Node, Pointer};
use quarter_cdev::program;
use quarter_code::Pos;
use quarter_kit::FollowsFocus;
use quarter_kit::input::{Input, InputEvent};
use quarter_kit::{Kind, button, c, icon, icon_button, small_title};

use crate::cwork::Work;
use crate::editor::{Dot, Editor};
use crate::state::{Kernel, Project};
use crate::workspace::Below;

mod chip;
mod periph;
mod rtt;
pub(crate) use chip::keep_words;

/// What a person set at a line. The line is counted from 1.
#[derive(Clone, Default, PartialEq)]
struct Point {
    line: usize,
    off: bool,
    when: String,
    write: String,
    /// The debugger found no code there, or the chip did not take it.
    nowhere: bool,
    /// Why, when a chip is debugged. Empty: there is no code.
    why: String,
}

/// What debugs the program.
enum Engine {
    /// The debugger of this computer.
    Here(Arc<Debugger>),
    /// Kernel itself, on a chip behind the GDB server of its probe.
    Chip(Box<chip::Chip>),
}

struct Live {
    engine: Engine,
    program: String,
    /// Why it stands still, and where. None while it runs.
    stop: Option<(String, PathBuf, usize)>,
    look: Option<Look>,
    picture: Option<MemPicture>,
    /// Which call's machine code is shown, counted from the innermost. None after a stop, which is the innermost: there the
    /// next instruction runs.
    machine_frame: Option<usize>,
    /// The last step was one instruction.
    one_instruction: bool,
    /// Counts the stops, so that an answer to an earlier one is known for what it is, also when that stop was on the same line.
    stops: u64,
}

impl Live {
    /// The debugger of this computer. None on a chip.
    fn debugger(&self) -> Option<Arc<Debugger>> {
        match &self.engine {
            Engine::Here(d) => Some(d.clone()),
            Engine::Chip(_) => None,
        }
    }

    fn chip(&self) -> Option<&chip::Chip> {
        match &self.engine {
            Engine::Chip(c) => Some(c),
            Engine::Here(_) => None,
        }
    }

    fn chip_mut(&mut self) -> Option<&mut chip::Chip> {
        match &mut self.engine {
            Engine::Chip(c) => Some(c),
            Engine::Here(_) => None,
        }
    }

    fn steps_instructions(&self) -> bool {
        matches!(&self.engine, Engine::Here(d) if d.can().step_instruction)
    }
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
enum Side {
    #[default]
    Output,
    Memory,
    Registers,
    Raw,
    Machine,
    /// The registers of the chip's peripherals by name.
    Peripherals,
    /// The tasks of the RTOS on the chip.
    Tasks,
}

/// How many instructions the tab Machine code shows before the one where the program stands, and from it on.
const BEFORE: usize = 40;
const AFTER: usize = 40;

/// What the tab Machine code says while it has nothing to show.
const MACHINE_HINT: &str = "While the program stands still, the machine code around the place where it stands is shown here: address, bytes, instruction and function. Step over and Step into then go one instruction.";

/// What the tab says once when the debugger cannot step one instruction.
const LINES_ONLY: &str = "This debugger steps whole lines only, so Step over and Step into go one line here too.";

/// What the tab Machine code shows: the instructions around the place where the program stands, or why there are none.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Machine {
    /// The instruction that is marked: the one that runs next, or where a call goes on.
    pc: u64,
    got: Result<Disassembly, String>,
    /// The words above the rows, such as that the code has no source.
    note: Option<&'static str>,
    /// The text of each line of source that the instructions name, where its file could be read.
    source: HashMap<(PathBuf, u32), String>,
    /// The debugger cannot step one instruction, so Step over and Step into go a line here too.
    lines_only: bool,
}

impl Machine {
    /// With what the tab needs from the disk: the words above the rows, and the text of each line. Not in the window's time.
    fn new(pc: u64, got: Result<Disassembly, String>) -> Machine {
        let note = got.as_ref().ok().and_then(Disassembly::note);
        let mut source = HashMap::new();
        if let Ok(d) = &got {
            let mut files: HashMap<&Path, Option<Vec<String>>> = HashMap::new();
            for i in d.instructions.iter().filter(|i| i.line > 0) {
                // A file of many megabytes is made by a program, and nobody reads it line by line.
                let read = || std::fs::metadata(&i.path).ok().filter(|m| m.len() < 4 << 20).and_then(|_| std::fs::read_to_string(&i.path).ok()).map(|t| t.lines().map(str::to_string).collect());
                let lines = files.entry(i.path.as_path()).or_insert_with(read);
                if let Some(text) = lines.as_ref().and_then(|l| l.get(i.line as usize - 1)) {
                    source.insert((i.path.clone(), i.line), text.trim().to_string());
                }
            }
        }
        Machine { pc, got, note, source, lines_only: false }
    }
}

/// One row of the tab Machine code.
#[derive(Clone, Debug, PartialEq)]
enum MachineRow {
    /// Words above the rows.
    Note(String),
    /// A line of source, above the instructions that were made from it.
    Line { file: String, line: u32, text: String },
    Instruction { address: u64, bytes: String, text: String, function: String, here: bool },
}

/// Where line `at`, counted from 0, of the text before stands in the text now. The lines are numbers, equal when the
/// lines are. A line that is gone gives the one that took its place.
fn moved_line(before: &[u64], now: &[u64], at: usize) -> usize {
    use similar::{Algorithm, DiffTag, capture_diff_slices};
    let head = before.iter().zip(now).take_while(|(a, b)| a == b).count();
    if at < head || at >= before.len() {
        return at;
    }
    let most = before.len().min(now.len()) - head;
    let tail = before.iter().rev().zip(now.iter().rev()).take(most).take_while(|(a, b)| a == b).count();
    if at >= before.len() - tail {
        return at + now.len() - before.len();
    }
    // Only what lies between the two ends that did not change is compared.
    let i = at - head;
    let ops = capture_diff_slices(Algorithm::Patience, &before[head..before.len() - tail], &now[head..now.len() - tail]);
    let to = ops.iter().map(|op| op.as_tag_tuple()).find(|(_, old, _)| old.contains(&i)).map_or(0, |(tag, old, new)| match tag {
        DiffTag::Equal => new.start + (i - old.start),
        DiffTag::Replace => new.start + (i - old.start).min(new.len() - 1),
        DiffTag::Delete | DiffTag::Insert => new.start,
    });
    (head + to).min(now.len().saturating_sub(1))
}

/// The rows of the tab, from what was read. What is copied as text is made of the same rows.
fn machine_rows(m: &Machine) -> Vec<MachineRow> {
    let lines_only = m.lines_only.then(|| MachineRow::Note(LINES_ONLY.into()));
    let d = match &m.got {
        Err(e) => return [MachineRow::Note(e.clone())].into_iter().chain(lines_only).collect(),
        Ok(d) if d.instructions.is_empty() => return [MachineRow::Note("The debugger gave no instructions for this place.".into())].into_iter().chain(lines_only).collect(),
        Ok(d) => d,
    };
    let mut out: Vec<MachineRow> = m.note.iter().chain(&d.no_before).map(|n| MachineRow::Note(n.to_string())).chain(lines_only).collect();
    // Code without any source needs no heading: the words above say it.
    let mut last: Option<(&PathBuf, u32)> = None;
    for i in &d.instructions {
        let place = (i.line > 0).then_some((&i.path, i.line));
        if place != last {
            out.push(match place {
                Some((path, line)) => {
                    let file = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
                    MachineRow::Line { file, line, text: m.source.get(&(path.clone(), line)).cloned().unwrap_or_default() }
                }
                // After lines of source, what has none is not one of them.
                None => MachineRow::Line { file: String::new(), line: 0, text: "No line of source".into() },
            });
        }
        last = place;
        let bytes = i.bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
        let text = if i.unreadable { "cannot be read".to_string() } else { i.text.clone() };
        out.push(MachineRow::Instruction { address: i.address, bytes, text, function: i.symbol.clone(), here: i.address == m.pc });
    }
    out
}

/// The tab as text, the way it is drawn. The instruction where the program stands has => in front, as in gdb.
fn machine_text(rows: &[MachineRow]) -> String {
    let (mut bytes_wide, mut text_wide) = (0, 0);
    for r in rows {
        if let MachineRow::Instruction { bytes, text, .. } = r {
            (bytes_wide, text_wide) = (bytes_wide.max(bytes.chars().count()), text_wide.max(text.chars().count()));
        }
    }
    let text_wide = text_wide.min(48);
    let mut out = String::new();
    for r in rows {
        let line = match r {
            MachineRow::Note(words) => words.clone(),
            MachineRow::Line { line: 0, text, .. } => text.clone(),
            MachineRow::Line { file, line, text } => format!("{file}:{line}  {text}"),
            MachineRow::Instruction { address, bytes, text, function, here } => format!("{} {address:#x}  {bytes:bytes_wide$}  {text:text_wide$}  {function}", if *here { "=>" } else { "  " }),
        };
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// What the tab Registers says while it has nothing to show.
const REGISTERS_HINT: &str = "While the program stands still, the registers of the processor are shown here: the general ones, with the program counter, the stack pointer and the flags. A * marks a value that changed since the last stop.";

/// What the tab Raw memory says while it has nothing to show.
const RAW_HINT: &str = "While the program stands still, the bytes at an address are shown here, 16 to a row, as hex and as characters. Type an address or an expression above, such as &buf, $sp or 0x7ffd1000, and press Enter. They are read again at each stop.";

/// How many bytes the tab Raw memory reads when the person gave no length.
const RAW_LENGTH: usize = 256;

/// What the tab Registers shows: the registers of one call, or why there are none.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Regs {
    /// The function of the call.
    of: String,
    /// It is the innermost call, where the processor stands. Else these are the values as they were when it made its call.
    innermost: bool,
    got: Result<quarter_cdev::debug::Registers, String>,
}

/// One row of the tab Registers.
#[derive(Clone, Debug, PartialEq)]
enum RegRow {
    Note(String),
    Register { name: String, hex: String, value: String, role: &'static str, changed: bool },
}

/// What a value says beyond its number: `<main+4>` of `0x1139 <main+4>`, `28` of 28, `[ ZF ]` of the flags. Empty when it
/// says nothing more.
fn beyond(value: &str, hex: &str) -> String {
    let rest = if value.starts_with("0x") { value.split_once(' ').map_or("", |(_, r)| r) } else { value };
    if rest.trim() == hex { String::new() } else { rest.trim().to_string() }
}

/// The rows of the tab, from what was read. What is copied as text is made of the same rows.
fn register_rows(r: &Regs) -> Vec<RegRow> {
    let regs = match &r.got {
        Err(e) => return vec![RegRow::Note(e.clone())],
        Ok(regs) => regs,
    };
    // A call keeps only some registers for the one that called it, so a call further out shows the others as they are now.
    let whose = if r.innermost {
        format!("The registers of {}, the innermost call, where the program stands.", r.of)
    } else {
        format!("The registers of {0}, a call further out. The program counter, the stack pointer and the registers that each call must keep are as they were when {0} made its call. The others may still hold what the calls inside it put there.", r.of)
    };
    // Without a reading at the stop before, no mark would read as no change.
    let marks = if regs.held { "A * marks a value that changed since the last stop." } else { "Nothing is marked: these registers were not read at the stop before, so what changed is not known." };
    let mut out = vec![RegRow::Note(format!("{whose} {marks}"))];
    let (pc, sp, flags) = (regs.pc().map(|r| r.name.clone()), regs.sp().map(|r| r.name.clone()), regs.flags().map(|r| r.name.clone()));
    for g in &regs.list {
        let hex = g.number.map(|n| format!("{n:#x}")).unwrap_or_default();
        let role = match Some(&g.name) {
            n if n == pc.as_ref() => "program counter",
            n if n == sp.as_ref() => "stack pointer",
            n if n == flags.as_ref() => "flags",
            _ => "",
        };
        out.push(RegRow::Register { name: g.name.clone(), value: beyond(&g.value, &hex), hex, role, changed: g.changed });
    }
    out
}

/// The tab as text, the way it is drawn. A changed value has * in front.
fn register_text(rows: &[RegRow]) -> String {
    let wide = |f: fn(&RegRow) -> usize| rows.iter().map(f).max().unwrap_or(0);
    let name_wide = wide(|r| if let RegRow::Register { name, .. } = r { name.chars().count() } else { 0 });
    let hex_wide = wide(|r| if let RegRow::Register { hex, .. } = r { hex.chars().count() } else { 0 });
    let value_wide = wide(|r| if let RegRow::Register { value, .. } = r { value.chars().count() } else { 0 }).min(32);
    let mut out = String::new();
    for r in rows {
        let line = match r {
            RegRow::Note(words) => words.clone(),
            RegRow::Register { name, hex, value, role, changed } => format!("{} {name:name_wide$}  {hex:hex_wide$}  {value:value_wide$}  {role}", if *changed { "*" } else { " " }),
        };
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// What the tab Raw memory shows: the bytes read at this stop, and which of them changed since the last one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Raw {
    got: Result<quarter_cdev::debug::Memory, String>,
    /// For each byte: it can be read now and at the last stop, and is not the same.
    changed: Vec<bool>,
    /// The stop just before was read, so a byte that is not marked did not change.
    held: bool,
}

/// What the tab Raw memory says when the stop before was not read, so that no mark does not read as no change.
const RAW_NOT_HELD: &str = "These bytes were not read at the stop before, so no byte is marked as changed.";

/// One row of the tab Raw memory.
#[derive(Clone, Debug, PartialEq)]
enum RawRow {
    Note(String),
    /// Up to 16 bytes from an address on. None cannot be read.
    Bytes { address: u64, cells: Vec<Option<u8>>, changed: Vec<bool> },
}

/// Which bytes of `now` are not what `old` had at the same address. A byte that cannot be read in one of them is not marked.
fn changed_bytes(old: &quarter_cdev::debug::Memory, now: &quarter_cdev::debug::Memory) -> Vec<bool> {
    (0..now.bytes.len())
        .map(|i| {
            let was = now.address.checked_add(i as u64).and_then(|a| a.checked_sub(old.address)).and_then(|k| usize::try_from(k).ok()).and_then(|k| old.bytes.get(k)).copied().flatten();
            matches!((was, now.bytes[i]), (Some(a), Some(b)) if a != b)
        })
        .collect()
}

/// How many bytes the person asked for. Empty is [`RAW_LENGTH`]. A number too large for this computer is the most there is,
/// which the debugger cuts to what it reads at once.
fn length_of(text: &str) -> Result<usize, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(RAW_LENGTH);
    }
    let (digits, radix) = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(h) => (h, 16),
        None => (t, 10),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return Err(format!("{t} is not a number of bytes. Give one such as 256 or 0x100."));
    }
    match usize::from_str_radix(digits, radix).unwrap_or(usize::MAX) {
        0 => Err("A length of 0 shows no bytes. Give one such as 256.".into()),
        n => Ok(n),
    }
}

/// The rows of the tab, 16 bytes to a row from the address on, under the words about them. Copied as text they are 16 to a
/// row, as Kernel's hex viewer writes them.
fn raw_rows(r: &Raw) -> Vec<RawRow> {
    raw_rows_of(r, 16)
}

/// The same, `per` bytes to a row: fewer where the tab is narrow.
fn raw_rows_of(r: &Raw, per: usize) -> Vec<RawRow> {
    let m = match &r.got {
        Err(e) => return vec![RawRow::Note(e.clone())],
        Ok(m) => m,
    };
    let per = per.max(1);
    let mut out: Vec<RawRow> = m.notes().into_iter().map(RawRow::Note).collect();
    for (k, cells) in m.bytes.chunks(per).enumerate() {
        let changed = (0..cells.len()).map(|i| r.changed.get(k * per + i).copied().unwrap_or(false)).collect();
        out.push(RawRow::Bytes { address: m.address.wrapping_add((k * per) as u64), cells: cells.to_vec(), changed });
    }
    out
}

/// How wide a row of Raw memory is drawn: the address, each byte, and the characters.
const RAW_ADDRESS: f32 = 104.;
const RAW_CELL: f32 = 18.;
const RAW_GAP: f32 = 2.;
/// A character of the code font at 12 px is about 7.2 px wide.
const RAW_CHAR: f32 = 7.4;
/// The tab's padding on each side.
const RAW_PAD: f32 = 8.;

/// How wide the parts of a row of the tab Registers are drawn: the mark, the name, and the number in hex, which has at
/// most 18 characters, such as 0xfffffffffffffdfc. Then what the value says and the role, each as wide as its text.
const REG_MARK: f32 = 10.;
const REG_NAME: f32 = 64.;
const REG_HEX: f32 = RAW_CHAR * 18. + 2.;
const REG_GAP: f32 = 8.;
const REG_HEAD: f32 = REG_MARK + REG_NAME + REG_HEX + 2. * REG_GAP;

/// How wide a text is in the code font at 12 px. Other fonts of the same size are narrower.
fn text_wide(text: &str) -> f32 {
    RAW_CHAR * text.chars().count() as f32
}

/// The width of a row of `n` bytes, as it is drawn.
fn raw_row_wide(n: usize) -> f32 {
    RAW_ADDRESS + n as f32 * (RAW_CELL + RAW_GAP) + 8. + RAW_CHAR * (n as f32 + 2.)
}

/// How many bytes go in a row of a tab this wide: 16 when they fit, else 8, else 4. Below that the tab scrolls sideways.
fn raw_per_row(wide: f32) -> usize {
    [16, 8].into_iter().find(|n| raw_row_wide(*n) + 2. * RAW_PAD <= wide).unwrap_or(4)
}

/// A byte as a character: itself when it can be printed, else a dot. One that cannot be read is a space.
fn char_of(b: Option<u8>) -> char {
    b.map_or(' ', |b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' })
}

/// The tab as text, as Kernel's hex viewer writes its rows. ?? cannot be read. A row with a byte that changed since the last
/// stop ends in *, and the last line names those bytes.
fn raw_text(rows: &[RawRow]) -> String {
    let mut out = String::new();
    let mut changed: Vec<u64> = vec![];
    for r in rows {
        let line = match r {
            RawRow::Note(words) => words.clone(),
            RawRow::Bytes { address, cells, changed: c } => {
                let hex: Vec<String> = cells.iter().map(|b| b.map_or("??".to_string(), |b| format!("{b:02x}"))).collect();
                let text: String = cells.iter().map(|b| char_of(*b)).collect();
                changed.extend(c.iter().enumerate().filter(|x| *x.1).map(|(i, _)| address.wrapping_add(i as u64)));
                format!("0x{address:012x}: {:<47} |{text}|{}", hex.join(" "), if c.contains(&true) { " *" } else { "" })
            }
        };
        out.push_str(line.trim_end());
        out.push('\n');
    }
    if !changed.is_empty() {
        let named: Vec<String> = changed.iter().take(32).map(|a| format!("{a:#x}")).collect();
        let more = if changed.len() > 32 { format!(" and {} more", changed.len() - 32) } else { String::new() };
        out.push_str(&format!("Changed since the last stop: {}{more}.\n", named.join(", ")));
    }
    out
}

/// What a step asks for. With the tab Machine code in front a step is one instruction, as in the disassembly views of VS
/// Code and CLion.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Over,
    Into,
    Out,
    OverInstruction,
    IntoInstruction,
}

/// Whether Step over and Step into go one instruction: only while the tab Machine code can be seen, and with a debugger that
/// can do it. Else they step a line, as without the tab.
fn by_instruction(side: Side, below: Option<Below>, can: bool) -> bool {
    side == Side::Machine && below == Some(Below::Debug) && can
}

fn step_for(id: &str, by_instruction: bool) -> Option<Step> {
    Some(match id {
        "debug.over" if by_instruction => Step::OverInstruction,
        "debug.into" if by_instruction => Step::IntoInstruction,
        "debug.over" => Step::Over,
        "debug.into" => Step::Into,
        "debug.out" => Step::Out,
        "debug.over-instruction" => Step::OverInstruction,
        "debug.into-instruction" => Step::IntoInstruction,
        _ => return None,
    })
}

impl Step {
    fn one_instruction(self) -> bool {
        matches!(self, Step::OverInstruction | Step::IntoInstruction)
    }

    fn run(self, d: &Debugger) -> Result<(), String> {
        match self {
            Step::Over => d.step_over(),
            Step::Into => d.step_in(),
            Step::Out => d.step_out(),
            Step::OverInstruction => d.step_over_instruction(),
            Step::IntoInstruction => d.step_in_instruction(),
        }
    }
}

/// The words of a step button.
fn step_tip(id: &str, by_instruction: bool) -> &'static str {
    match step_for(id, by_instruction) {
        Some(Step::OverInstruction) => "Step over one instruction",
        Some(Step::IntoInstruction) => "Step into one instruction",
        Some(Step::Over) => "Step over",
        Some(Step::Into) => "Step into",
        Some(Step::Out) | None => "Step out",
    }
}

/// The machine code around where a call stands. It waits for the debugger, so it is asked away from the window's time.
fn machine_of(d: &Debugger, frame: Option<&StackFrame>) -> Machine {
    let m = match frame.and_then(|f| f.instruction_pointer) {
        Some(pc) => Machine::new(pc, d.disassemble(pc, BEFORE, AFTER)),
        None => Machine::new(0, Err("The debugger did not say at which address the program stands, so its machine code cannot be shown.".into())),
    };
    Machine { lines_only: !d.can().step_instruction, ..m }
}

/// What is read at a stop, away from the window's time.
pub(crate) struct Seen {
    look: Look,
    picture: Option<MemPicture>,
    machine: Option<Machine>,
    /// None when their tab is not open: then they are not read.
    registers: Option<Regs>,
    raw: Option<Result<Memory, String>>,
    /// The function of the call in which the bytes were read.
    raw_call: Option<String>,
}

/// What is said where the debugger gave no calls at all.
const NO_CALLS: &str = "The debugger gave no calls here, so nothing of them can be read.";

/// The registers of a call. They wait for the debugger, so they are asked away from the window's time.
fn registers_of(d: &Debugger, frame: Option<&StackFrame>, innermost: bool) -> Regs {
    match frame {
        Some(f) => Regs { of: f.function.clone(), innermost, got: d.registers(f.id) },
        None => Regs { of: String::new(), innermost, got: Err(NO_CALLS.into()) },
    }
}

/// What tells one stop from another, so that an answer to an earlier one is not taken for this one. Two steps of one
/// instruction stop for the same reason on the same line, so the place is not enough: each stop has its own number.
type StopMark = u64;

/// None while the program runs.
fn mark_of(l: &Live) -> Option<StopMark> {
    l.stop.as_ref().map(|_| l.stops)
}

/// What is being typed in place.
#[derive(Clone, PartialEq)]
enum Edit {
    Value { of: i64, name: String, key: String },
    When(PathBuf, usize),
    Write(PathBuf, usize),
}

#[derive(Default)]
pub struct Debugging {
    /// Set to end the reading of the RTT log. None while none is read.
    rtt: Option<Arc<AtomicBool>>,
    /// Keeps the newest line of the RTT log in sight.
    output_scroll: ScrollHandle,
    /// The maker's file that names the registers of the chip's peripherals, the names in it, the one that is picked and
    /// what was read of it at this stop.
    svd: Option<PathBuf>,
    peripherals: Vec<String>,
    peripheral: Option<String>,
    peripheral_read: Option<Result<String, String>>,
    points: BTreeMap<PathBuf, Vec<Point>>,
    watches: Vec<String>,
    /// Those of the values whose change stops the chip.
    guards: Vec<String>,
    /// The tasks of the RTOS as they were read at this stop, or why they were not.
    tasks: Option<Result<String, String>>,
    live: Option<Live>,
    /// What goes on before the program runs.
    starting: Option<&'static str>,
    /// What the start waits for, when that is an answer of the person.
    asked: Option<String>,
    /// How the last one ended, or why it did not begin.
    said: Option<(String, bool)>,
    output: VecDeque<(bool, String)>,
    turned: HashSet<String>,
    side: Side,
    /// Those of this computer, and behind them those for a chip.
    programs: Vec<PathBuf>,
    /// Which of them are for a chip. They are never started here.
    chips: Vec<PathBuf>,
    program: Option<PathBuf>,
    /// Where the GDB server of the probe is, and the chip as that server calls it.
    server: Option<Entity<Input>>,
    target: Option<Entity<Input>>,
    /// The server that Kernel started. It stays for the next session on the same chip, and ends with the project.
    probe: Option<chip::Probe>,
    /// Where a server of Kernel listened that was ended for an upload. F5 with this address starts it again.
    again: Option<String>,
    args: Option<Entity<Input>>,
    typed: Option<Entity<Input>>,
    ask: Option<Entity<Input>>,
    edit: Option<(Edit, Entity<Input>)>,
    /// It stood still at least once, so breakpoints have found their places.
    stood: bool,
    /// Counts what was asked, so an answer that comes late is not taken for a new one.
    ticket: u64,
    /// The ticket of the last session on a chip whose end the person did not wait for.
    given_up: Option<u64>,
    stop: Arc<AtomicBool>,
    /// The machine code of this stop, for its tab. None until it was read, and again once the program goes on.
    machine: Option<Machine>,
    /// Keeps the instruction where the program stands in sight.
    machine_scroll: ScrollHandle,
    /// The registers of this stop, for their tab. None until they were read, and again once the program goes on.
    registers: Option<Regs>,
    /// The bytes of this stop, for the tab Raw memory. None until they were read, and again once the program goes on.
    raw: Option<Raw>,
    /// Where the tab Raw memory reads, as the person gave it last. Empty reads nothing.
    raw_at: String,
    /// How many bytes it reads. 0 is [`RAW_LENGTH`].
    raw_len: usize,
    raw_where: Option<Entity<Input>>,
    raw_length: Option<Entity<Input>>,
    /// What is wrong with the length that was typed, in words.
    raw_said: Option<String>,
    /// The bytes read at this stop, and those of an earlier stop, to mark what changed.
    raw_seen: Option<(StopMark, Memory)>,
    raw_before: Option<(StopMark, Memory)>,
    /// The function of the call in which the tab Raw memory reads names.
    raw_call: Option<String>,
    /// How many bytes a row of the tab holds, as wide as it was drawn last. 0 until then, which is 16.
    raw_per: std::rc::Rc<std::cell::Cell<usize>>,
    /// The tab Raw memory scrolls sideways when it is too narrow for its rows.
    raw_scroll: ScrollHandle,
}

impl Debugging {
    /// Whether a program is being debugged, or is on its way to it.
    pub fn at_work(&self) -> bool {
        self.live.is_some() || self.starting.is_some()
    }

    /// Whether the program that is picked is one for a chip.
    fn for_a_chip(&self) -> bool {
        self.program.as_ref().is_some_and(|p| self.chips.contains(p))
    }

    /// A source as the panel names it: its file name, with as many folders before it as another file of that name asks for.
    fn named(&self, f: &Path) -> String {
        if let Some(n) = self.live.as_ref().and_then(Live::chip).and_then(|c| c.named(f)) {
            return n.clone();
        }
        let parts: Vec<_> = f.components().collect();
        let end = |n: usize| parts[parts.len() - n..].iter().collect::<PathBuf>();
        let n = (1..=parts.len()).find(|n| !self.points.keys().any(|o| o.ends_with(end(*n)) && !same(o, f))).unwrap_or(1);
        end(n.min(parts.len())).to_string_lossy().into_owned()
    }

    /// Shows machine code, with the instruction where the program stands in sight and a few rows above it. The same place
    /// read again, as after a value was opened, leaves the list where the person put it.
    fn show_machine(&mut self, m: Machine) {
        let moved = self.machine.as_ref().is_none_or(|old| old.pc != m.pc);
        if let Some(at) = machine_rows(&m).iter().position(|r| matches!(r, MachineRow::Instruction { here: true, .. })).filter(|_| moved) {
            self.machine_scroll.scroll_to_top_of_item(at.saturating_sub(3));
        }
        self.machine = Some(m);
    }

    /// How many bytes the tab Raw memory reads.
    fn length(&self) -> usize {
        if self.raw_len == 0 { RAW_LENGTH } else { self.raw_len }
    }

    /// Takes the bytes read at a stop. They are held against the reading of the stop just before, and against no older one:
    /// not when the stop before read nothing, as when a name was out of reach there, and not when its answer never came.
    /// Read again at the same stop they are still held against the stop before.
    fn take_raw(&mut self, mark: StopMark, got: Result<Memory, String>) {
        if let Some((m, old)) = self.raw_seen.take() {
            if m == mark {
                self.raw_seen = Some((m, old));
            } else {
                self.raw_before = Some((m, old));
            }
        }
        // Stops are counted one by one, so the stop just before is the one with the number before.
        let before = self.raw_before.as_ref().filter(|(m, _)| m.wrapping_add(1) == mark).map(|(_, old)| old);
        let held = before.is_some();
        let changed = match (&got, before) {
            (Ok(now), Some(old)) => changed_bytes(old, now),
            (Ok(now), None) => vec![false; now.bytes.len()],
            (Err(_), _) => vec![],
        };
        if let Ok(now) = &got {
            self.raw_seen = Some((mark, now.clone()));
        }
        self.raw = Some(Raw { got, changed, held });
    }

    /// The words of the tab Raw memory, and its rows, 16 bytes to a row.
    fn raw_shown(&self) -> Vec<RawRow> {
        self.raw_shown_of(16)
    }

    /// The same, `per` bytes to a row. Above the rows it says in which call names are read: the call that is shown in the
    /// editor, the values and Calls. Where the tab Registers shows another call, it says so, since `$sp` differs there. It
    /// also says when nothing is marked because the stop before was not read.
    fn raw_shown_of(&self, per: usize) -> Vec<RawRow> {
        let of = self.raw_call.as_deref().filter(|f| !f.is_empty() && self.raw.is_some());
        let other = self.registers.as_ref().map(|r| r.of.as_str()).filter(|r| !r.is_empty() && Some(*r) != of);
        let call = of.map(|f| {
            let also = other.map(|r| format!(" The tab Registers shows those of {r}.")).unwrap_or_default();
            RawRow::Note(format!("Names such as &buf and $sp are read in {f}, the call that is shown.{also}"))
        });
        let unknown = self.raw.as_ref().filter(|r| r.got.is_ok() && !r.held).map(|_| RawRow::Note(RAW_NOT_HELD.into()));
        self.raw_said.iter().map(|s| RawRow::Note(s.clone())).chain(call).chain(unknown).chain(self.raw.iter().flat_map(|r| raw_rows_of(r, per))).collect()
    }

    /// What the right side shows, as text: what the program wrote, what the picture of memory says, the registers, raw
    /// memory, or the machine code.
    fn shown_text(&self) -> Option<String> {
        let text: String = match self.side {
            Side::Registers => register_text(&register_rows(self.registers.as_ref()?)),
            Side::Raw => raw_text(&self.raw_shown()),
            Side::Machine => machine_text(&machine_rows(self.machine.as_ref()?)),
            Side::Output => self.output.iter().map(|(_, l)| l.as_str()).collect(),
            Side::Memory => self.live.as_ref()?.picture.as_ref()?.notes.iter().map(|n| format!("{}\n", n.replace('`', ""))).collect(),
            Side::Peripherals => self.peripheral_read.clone()?.ok()?,
            Side::Tasks => self.tasks.clone()?.ok()?,
        };
        (!text.trim().is_empty()).then_some(text)
    }
}

#[cfg(test)]
impl Debugging {
    /// A line that the program wrote, in the tab that shows it, for a test of what is copied.
    pub(crate) fn program_wrote(&mut self, line: &str) {
        self.side = Side::Output;
        self.output.push_back((false, line.into()));
    }
}

impl Drop for Debugging {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(s) = &self.rtt {
            s.store(true, Ordering::Relaxed);
        }
        // Ending a program may take a moment, and the window has none to spare.
        let (live, probe) = (self.live.take(), self.probe.take());
        if live.is_some() || probe.is_some() {
            std::thread::spawn(move || {
                // The chip first: without its server nobody can let it go.
                if let Some(c) = live.as_ref().and_then(Live::chip) {
                    c.let_go();
                }
                drop((live, probe));
            });
        }
    }
}

/// Languages whose programs these debuggers understand.
fn can_stop(f: &Path) -> bool {
    f.extension().and_then(|e| e.to_str()).is_some_and(|e| ["c", "h", "cc", "cpp", "cxx", "hpp", "hh", "rs", "s", "S", "zig", "f90", "ino"].contains(&e))
}

fn same(a: &Path, b: &Path) -> bool {
    a == b || a.file_name() == b.file_name() && matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// "breakpoint" as a person says it.
fn why(reason: &str) -> String {
    match reason {
        "breakpoint" => "at a breakpoint".into(),
        "step" => "after a step".into(),
        "pause" => "paused".into(),
        "entry" => "at the beginning".into(),
        "SIGSEGV" => "it crashed: it used memory that is not its own (SIGSEGV)".into(),
        "SIGABRT" => "it gave up by itself (SIGABRT), often after an assert or a broken free".into(),
        "SIGFPE" => "it crashed: a sum that cannot be done, such as a division by zero (SIGFPE)".into(),
        r if r.starts_with("SIG") => format!("stopped by the signal {r}"),
        r => r.into(),
    }
}

/// The words of a line, where "two words" in quotes is one.
fn words(s: &str) -> Vec<String> {
    let (mut out, mut now, mut quote): (Vec<String>, Option<String>, Option<char>) = (vec![], None, None);
    for ch in s.chars() {
        match (ch, quote) {
            (q, Some(x)) if q == x => quote = None,
            ('"' | '\'', None) => { quote = Some(ch); now.get_or_insert_default(); }
            (ch, None) if ch.is_whitespace() => out.extend(now.take()),
            _ => now.get_or_insert_default().push(ch),
        }
    }
    out.extend(now);
    out
}

impl Kernel {
    // ---------- breakpoints

    fn file_of_debug() -> Option<PathBuf> {
        Some(crate::state::config_dir()?.join("debug.json"))
    }

    /// Brings back what was set in this project before.
    pub fn remember_debug(&mut self, cx: &mut Context<Self>) {
        let theme = self.theme.clone();
        let Some(p) = &mut self.project else { return };
        let all: serde_json::Value = Self::file_of_debug().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let v = &all[p.root.to_string_lossy().as_ref()];
        let text = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
        let input = |hint: &str, was: String, cx: &mut Context<Self>| cx.new(|cx| { let mut i = Input::new(hint, theme.clone(), cx); if !was.is_empty() { i.set(&was, cx) } i });
        let d = &mut p.debug;
        d.watches = v["watches"].as_array().into_iter().flatten().map(text).collect();
        d.guards = v["guards"].as_array().into_iter().flatten().map(text).filter(|g| d.watches.contains(g)).collect();
        d.program = v["program"].as_str().map(PathBuf::from);
        d.svd = v["svd"].as_str().map(PathBuf::from);
        d.peripheral = v["peripheral"].as_str().map(str::to_string);
        d.peripherals = d.svd.as_deref().and_then(|f| kernel::svd::names(f).ok()).unwrap_or_default();
        if v["chip"] == true {
            d.chips = d.program.iter().cloned().collect();
        }
        let server = input("HOST:PORT, such as 127.0.0.1:3333", text(&v["server"]), cx);
        // Enter in it is F5, which needs the window.
        cx.subscribe(&server, |_, _, e, cx| if matches!(e, InputEvent::Enter { .. }) {
            let Some(main) = cx.windows().into_iter().find_map(|w| w.downcast::<Kernel>()) else { return };
            cx.defer(move |cx| _ = main.update(cx, |k, w, cx| k.debug_command("debug.start", w, cx)));
        }).detach();
        d.server = Some(server);
        d.target = Some(input("Such as stm32f4x, or STM32F407VG for a J-Link", text(&v["target"]), cx));
        for q in v["points"].as_array().into_iter().flatten() {
            let f = p.root.join(text(&q["file"]));
            d.points.entry(f).or_default().push(Point { line: q["line"].as_u64().unwrap_or(1) as usize, off: q["off"] == true, when: text(&q["when"]), write: text(&q["write"]), nowhere: false, why: String::new() });
        }
        d.args = Some(input("Arguments, as you would type them behind its name", text(&v["args"]), cx));
        d.typed = Some(input("What it reads, when it asks for something", text(&v["typed"]), cx));
        let ask = input("A value to watch, such as head->value. Or set one: i = 3", String::new(), cx);
        cx.subscribe(&ask, |k, i, e, cx| if matches!(e, InputEvent::Enter { .. }) {
            let text = i.read(cx).text().trim().to_string();
            // What was not taken stays in the field.
            if k.watch(text, cx) {
                i.update(cx, |i, cx| i.set("", cx));
            }
        }).detach();
        d.ask = Some(ask);
        // Where the tab Raw memory reads, and how many bytes. Enter in either reads them.
        d.raw_at = text(&v["memory"]).trim().to_string();
        d.raw_len = v["length"].as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
        let length = if d.raw_len == 0 { String::new() } else { d.raw_len.to_string() };
        let fields = [input("An address or an expression, such as &buf, $sp or 0x7ffd1000", d.raw_at.clone(), cx), input("Bytes, such as 256", length, cx)];
        for f in &fields {
            cx.subscribe(f, |k, _, e, cx| if matches!(e, InputEvent::Enter { .. }) { k.read_raw(cx) }).detach();
        }
        let [at, length] = fields;
        (d.raw_where, d.raw_length) = (Some(at), Some(length));
    }

    /// Reads the place and the length that the person gave in the tab Raw memory, now and at each stop from here on. A length
    /// that is no number of bytes is said in words, and nothing is read.
    pub(crate) fn read_raw(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        let text = |i: &Option<Entity<Input>>| i.as_ref().map(|i| i.read(cx).text().trim().to_string()).unwrap_or_default();
        let (at, length) = (text(&d.raw_where), text(&d.raw_length));
        match length_of(&length) {
            Err(words) => {
                d.raw_said = Some(words);
                return cx.notify();
            }
            Ok(n) => (d.raw_said, d.raw_len) = (None, n),
        }
        d.raw_at = at;
        if d.raw_at.is_empty() {
            d.raw = None;
        }
        self.keep_debug(cx);
        self.look_again(cx);
    }

    pub(crate) fn keep_debug(&self, cx: &App) {
        let (Some(p), Some(f)) = (&self.project, Self::file_of_debug()) else { return };
        let d = &p.debug;
        let points: Vec<_> = d.points.iter().flat_map(|(f, v)| v.iter().map(move |q| serde_json::json!({ "file": p.relative(f).unwrap_or_else(|| f.to_string_lossy().into_owned()), "line": q.line, "off": q.off, "when": q.when, "write": q.write }))).collect();
        let text = |i: &Option<Entity<Input>>| i.as_ref().map(|i| i.read(cx).text().to_string()).unwrap_or_default();
        let now = serde_json::json!({ "points": points, "watches": d.watches, "guards": d.guards, "args": text(&d.args), "typed": text(&d.typed), "program": d.program, "chip": d.for_a_chip(), "server": text(&d.server), "target": text(&d.target), "memory": d.raw_at, "length": d.raw_len, "svd": d.svd, "peripheral": d.peripheral });
        crate::state::change_list(&f, |all| {
            all.insert(p.root.to_string_lossy().into_owned(), now);
        });
    }

    /// Puts the breakpoints of its file, and the line where the program stands, beside the text of an editor.
    pub fn show_dots(&self, editor: &Entity<Editor>, cx: &mut App) {
        let Some(d) = self.project.as_ref().map(|p| &p.debug) else { return };
        let path = editor.read(cx).path.clone();
        let dots: Vec<(usize, Dot)> = d.points.get(&path).into_iter().flatten().map(|q| (q.line.saturating_sub(1), if q.off || q.nowhere { Dot::Hollow } else if !q.write.is_empty() { Dot::Writes } else { Dot::On })).collect();
        let halt = d.live.as_ref().and_then(|l| {
            let f = l.look.as_ref().and_then(|k| k.frames.get(k.frame)).map(|f| (f.path.clone(), f.line as usize)).or(l.stop.as_ref().map(|s| (s.1.clone(), s.2)))?;
            l.stop.as_ref()?;
            (f.1 > 0 && same(&f.0, &path)).then_some(f.1 - 1)
        });
        let plain = d.live.as_ref().and_then(|l| l.look.as_ref()).map(|k| &k.plain);
        // The value under the pointer is one of a stop. A key moves the program on, and the pointer rests where it was.
        let over = d.live.as_ref().is_none_or(|l| l.stop.is_none());
        editor.update(cx, |e, cx| {
            if over { e.forget_card() }
            let words = halt.filter(|l| *l < e.buffer.line_count()).zip(plain).map(|(l, p)| look::beside(&e.buffer.line(l), p)).unwrap_or_default();
            (e.dots, e.halt) = (dots, halt.map(|l| (l, words)));
            cx.notify();
        });
    }

    fn show_all_dots(&self, cx: &mut App) {
        let all: Vec<Entity<Editor>> = self.project.iter().flat_map(|p| p.tabs.iter().filter_map(|t| t.editor.clone())).collect();
        all.iter().for_each(|e| self.show_dots(e, cx));
    }

    /// Lines came or went above a breakpoint, so it moves with its own. Where is read from the two texts and not from the
    /// cursor: a reload, Format or a rename changes lines far from it.
    pub fn move_dots(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some((before, now)) = editor.update(cx, |e, _| e.lines_changed()) else { return };
        let path = editor.read(cx).path.clone();
        let Some(points) = self.project.as_mut().and_then(|p| p.debug.points.get_mut(&path)) else { return };
        let moved: Vec<usize> = points.iter().map(|q| moved_line(&before, &now, q.line.saturating_sub(1)) + 1).collect();
        if points.iter().map(|q| q.line).eq(moved.iter().copied()) {
            return;
        }
        points.iter_mut().zip(moved).for_each(|(q, line)| q.line = line);
        points.sort_by_key(|q| q.line);
        points.dedup_by_key(|q| q.line);
        self.show_dots(editor, cx);
        self.keep_debug(cx);
    }

    /// Sets a breakpoint at a line, counted from 0, or takes it away.
    pub fn turn_dot(&mut self, editor: &Entity<Editor>, line: usize, cx: &mut Context<Self>) {
        let path = editor.read(cx).path.clone();
        if !can_stop(&path) {
            self.note("A breakpoint can stand in C, C++ and Rust so far.", None, false, None);
            return cx.notify();
        }
        let Some(p) = &mut self.project else { return };
        let v = p.debug.points.entry(path.clone()).or_default();
        match v.iter().position(|q| q.line == line + 1) {
            Some(i) => _ = v.remove(i),
            None => {
                v.push(Point { line: line + 1, ..Point::default() });
                v.sort_by_key(|q| q.line);
            }
        }
        self.points_changed(&path, cx);
    }

    /// Tells the debugger, the editor and the disk.
    fn points_changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        let d = &mut p.debug;
        if d.points.get(path).is_some_and(Vec::is_empty) {
            d.points.remove(path);
        }
        let on_chip = d.live.as_ref().is_some_and(|l| l.chip().is_some());
        if let Some(debugger) = d.live.as_ref().and_then(Live::debugger) {
            let (f, v) = (path.to_path_buf(), asked(path, d.points.get(path).map_or(&[][..], Vec::as_slice)));
            let work = cx.background_spawn(async move { (debugger.set_breakpoints(&f, &v), f) });
            cx.spawn(async move |this, cx| {
                let (placed, f) = work.await;
                this.update(cx, |k, cx| k.placed(&[(f, placed)], cx)).ok();
            })
            .detach();
        }
        if on_chip {
            self.chip_points();
        }
        self.show_all_dots(cx);
        self.keep_debug(cx);
        cx.notify();
    }

    /// A debugger finds the lines when the program is loaded, which is after it took the breakpoints.
    fn where_placed(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.project.as_ref().map(|p| &p.debug) else { return };
        let Some(debugger) = d.live.as_ref().and_then(Live::debugger) else { return };
        let all: Vec<(PathBuf, Vec<bool>)> = d.points.keys().map(|f| (f.clone(), debugger.breakpoints_placed(f))).collect();
        self.placed(&all, cx);
    }

    /// Which breakpoints found a line of code, in the order in which they were given.
    fn placed(&mut self, all: &[(PathBuf, Vec<bool>)], cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        for (f, ok) in all {
            if let Some(v) = p.debug.points.get_mut(f) {
                v.iter_mut().filter(|q| !q.off).zip(ok).for_each(|(q, ok)| q.nowhere = !ok);
            }
        }
        self.show_all_dots(cx);
        cx.notify();
    }

    // ---------- running

    pub fn debug_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.editor().cloned().map(|e| { let r = e.read(cx); (r.path.clone(), r.cursor().line, e.clone()) });
        if id == "debug.breakpoint" {
            if let Some((_, line, e)) = here { self.turn_dot(&e, line, cx) }
            return;
        }
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        let stands = d.live.as_ref().is_some_and(|l| l.stop.is_some());
        let can = d.live.as_ref().is_some_and(Live::steps_instructions);
        let on_chip = d.live.as_ref().is_some_and(|l| l.chip().is_some());
        let step = step_for(id, by_instruction(d.side, self.below, can));
        match id {
            "debug.start" if d.live.is_none() && d.again.is_some() && d.again == d.server.as_ref().map(|i| i.read(cx).text().trim().to_string()) => self.start_probe(window, cx),
            "debug.start" if d.live.is_none() => self.start_debug(window, cx),
            "debug.stop" => self.end_debug(cx),
            "debug.rtt" => self.turn_rtt(cx),
            _ if d.live.is_none() => {
                self.note("No program is being debugged.", Some("F5 starts it.".into()), false, None);
                cx.notify();
            }
            _ if on_chip => self.chip_command(id, here.map(|(f, line, _)| (f, line)), cx),
            "debug.pause" => self.order(|d| d.pause(), cx),
            _ if !stands => {}
            "debug.start" => {
                self.by_lines();
                self.order(|d| d.go(), cx);
            }
            "debug.to-line" => if let Some((f, line, _)) = here {
                self.by_lines();
                self.order(move |d| d.run_to(&f, line as u32 + 1), cx);
            },
            _ => if let Some(step) = step { self.debug_step(step, cx) },
        }
    }

    /// A step of a line, or of one instruction. One instruction is seen in the tab Machine code, so that comes in sight, also
    /// when it was picked behind another panel.
    fn debug_step(&mut self, step: Step, cx: &mut Context<Self>) {
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        if step.one_instruction() {
            d.side = Side::Machine;
        }
        if let Some(l) = &mut d.live {
            l.one_instruction = step.one_instruction();
        }
        if step.one_instruction() {
            self.below = Some(Below::Debug);
        }
        self.order(move |d| step.run(d), cx);
    }

    /// The next stop comes after more than one instruction.
    fn by_lines(&mut self) {
        if let Some(l) = self.project.as_mut().and_then(|p| p.debug.live.as_mut()) {
            l.one_instruction = false;
        }
    }

    /// Ctrl+Shift+C: what the debugger shows on its right, as text. What the program wrote, what the picture of memory says,
    /// the registers, raw memory, or the machine code. Without the debugger, the whole report of the page in front, as in
    /// the other apps: the one that Save report saves, of a hard fault or of a review of changes. The page of a fault covers
    /// the debugger, so its report is copied there. Below a review the debugger is in sight, and it wins.
    pub fn copy_result(&mut self, cx: &mut Context<Self>) {
        let shown = self.project.as_ref().filter(|_| !self.at_crash && self.below == Some(Below::Debug)).and_then(|p| p.debug.shown_text());
        match shown {
            Some(text) => self.copy(text, cx),
            None if self.at_crash || self.review_in_front().is_some() => self.save_report(quarter_kit::report::As::Whole, cx),
            None => {
                let words = format!("{} copies the report of a hard fault or of a review of changes, or what the debugger shows on its right: what the program wrote, what the picture of memory says, its registers, raw memory, or its machine code.", self.key_for("file.copy-result"));
                self.tell("There is nothing here to copy as text.", Some(words));
                cx.notify();
            }
        }
    }

    /// One order to the debugger. What it refuses is said.
    fn order(&mut self, order: impl FnOnce(&Debugger) -> Result<(), String> + Send + 'static, cx: &mut Context<Self>) {
        let Some(d) = self.project.as_ref().and_then(|p| p.debug.live.as_ref()).and_then(Live::debugger) else { return };
        let work = cx.background_spawn(async move { order(&d) });
        cx.spawn(async move |this, cx| {
            if let Err(e) = work.await {
                this.update(cx, |k, cx| {
                    k.note(e, None, false, None);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn end_debug(&mut self, cx: &mut Context<Self>) {
        // Its last event says whether the chip runs on, and ends the session here.
        if self.leave_chip() {
            self.show_all_dots(cx);
            return cx.notify();
        }
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        d.stop.store(true, Ordering::Relaxed);
        (d.starting, d.asked, d.machine, d.registers, d.raw, d.raw_seen, d.raw_before) = (None, None, None, None, None, None, None);
        let ticket = d.ticket;
        d.ticket += 1;
        if let Some(l) = d.live.take() {
            d.said = Some(if l.chip().is_some() {
                d.given_up = Some(ticket);
                d.points.values_mut().flatten().for_each(|q| (q.nowhere, q.why) = (false, String::new()));
                (chip::DOUBT.into(), false)
            } else {
                (format!("{} was stopped.", l.program), true)
            });
            cx.background_spawn(async move { drop(l) }).detach();
        }
        self.show_all_dots(cx);
        cx.notify();
    }

    /// Builds, finds the program, and starts it under the debugger.
    fn start_debug(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A debug session builds and runs the project's program (A37): it waits for the folder to be trusted.
        if self.ask_trust() {
            return cx.notify();
        }
        if self.project.as_ref().is_none_or(|p| p.debug.starting.is_some()) {
            return;
        }
        self.save_for_run(cx);
        self.keep_debug(cx);
        self.below = Some(Below::Debug);
        // PlatformIO builds by itself, and into a folder for each environment. Without its program the last build is taken.
        let env = self.pio_env();
        let pio = (kernel::upload::tool(self.tasks()) == Some(kernel::upload::Tool::PlatformIo) && kernel::tools::which("pio").is_some())
            .then(|| env.as_ref().and_then(|e| kernel::upload::in_env("pio: build", e)).unwrap_or_else(|| "pio run".into()));
        let Some(p) = &mut self.project else { return };
        let root = p.root.clone();
        let of_env = env.map(|e| root.join(".pio/build").join(e).join("firmware.elf"));
        let d = &mut p.debug;
        (d.starting, d.asked, d.said, d.stop, d.machine) = (Some("Building"), None, None, Arc::default(), None);
        (d.registers, d.raw, d.raw_seen, d.raw_before) = (None, None, None, None);
        d.output.clear();
        d.ticket += 1;
        let (ticket, stop, wanted) = (d.ticket, d.stop.clone(), d.program.clone());
        let text = |i: &Option<Entity<Input>>| i.as_ref().map(|i| i.read(cx).text().to_string()).unwrap_or_default();
        let (args, typed) = (words(&text(&d.args)), text(&d.typed));
        let points: Vec<(PathBuf, Vec<Breakpoint>)> = d.points.iter().map(|(f, v)| (f.clone(), asked(f, v))).collect();
        let (send, events) = async_channel::unbounded();
        // A question comes while the start still waits, so it has a way of its own.
        let (ask, questions) = async_channel::unbounded();
        let same_root = root.clone();
        let work = cx.background_spawn(async move {
            if let Some(h) = crate::linux::look(&root) {
                return Err(Trouble::Help(h));
            }
            let way = program::way(&root);
            if let Some(line) = pio.as_ref().or(way.build.as_ref()) {
                let r = build::run(&BuildRequest { command: line.clone(), cwd: root.clone(), env: vec![] }, &stop, |_| {});
                if !r.ok {
                    return Err(Trouble::Build(line.clone(), Box::new(r)));
                }
            }
            let way = program::built(&root, way);
            let mut programs = program::programs(&root, &way);
            let mut chips = program::chips(&root, &way);
            chips.retain(|c| !programs.contains(c));
            programs.extend(chips.iter().cloned());
            let Some(path) = of_env.filter(|e| programs.contains(e)).or(wanted.filter(|w| programs.contains(w))).or(programs.first().cloned()) else {
                return Err(Trouble::Words(match way.build { Some(l) => format!("\"{l}\" left no program that can be started."), None => "There is no Makefile, Cargo.toml or CMake build here, and no program in this folder.".into() }));
            };
            // It is for another processor: it is read here, and never started.
            if chips.contains(&path) {
                return Ok((None, path, programs, chips));
            }
            let all: Vec<Breakpoint> = points.iter().flat_map(|(_, v)| v.clone()).collect();
            let request = DebugRequest { program: path.clone(), args, stdin: if typed.is_empty() { typed } else { typed + "\n" }, cwd: root.clone(), env: vec![], stop_at_entry: all.iter().all(|b| b.log.is_some()) };
            let d = Debugger::launch(&request, &all, move |e| _ = match e { DebugEvent::Asked(words) => ask.send_blocking(words).is_ok(), e => send.send_blocking(e).is_ok() }).map_err(Trouble::Words)?;
            Ok((Some(d), path, programs, chips))
        });
        cx.spawn(async move |this, cx| {
            while let Ok(words) = questions.recv().await {
                this.update(cx, |k, cx| {
                    let Some(d) = k.project.as_mut().map(|p| &mut p.debug).filter(|d| d.ticket == ticket && d.starting.is_some()) else { return };
                    d.asked = Some(words.clone());
                    k.say(words, false);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let begun = work.await;
            let goes_on = this.update_in(cx, |k, w, cx| {
                let Some(p) = k.project.as_mut().filter(|p| p.root == same_root && p.debug.ticket == ticket) else { return false };
                (p.debug.starting, p.debug.asked) = (None, None);
                cx.notify();
                match begun {
                    Ok((debugger, path, programs, chips)) => {
                        (p.debug.programs, p.debug.chips, p.debug.program, p.debug.stood) = (programs, chips, Some(path.clone()), false);
                        p.debug.points.values_mut().flatten().for_each(|q| (q.nowhere, q.why) = (false, String::new()));
                        let Some(debugger) = debugger else {
                            k.keep_debug(cx);
                            k.debug_chip(path, w, cx);
                            return false;
                        };
                        let program = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        p.debug.live = Some(Live { engine: Engine::Here(Arc::new(debugger)), program, stop: None, look: None, picture: None, machine_frame: None, one_instruction: false, stops: 0 });
                        k.keep_debug(cx);
                        true
                    }
                    Err(Trouble::Help(h)) => { (p.c.help, k.below) = (Some(h), Some(Below::Build)); false }
                    Err(Trouble::Build(name, r)) => {
                        if !r.cancelled {
                            p.c.show(Some(Work::Built { name, result: Arc::new(*r), seconds: 0. }), None);
                            k.below = Some(Below::Build);
                        }
                        false
                    }
                    Err(Trouble::Words(w)) => { p.debug.said = Some((w, false)); false }
                }
            });
            if !matches!(goes_on, Ok(true)) {
                return;
            }
            while let Ok(first) = events.recv().await {
                // A program that prints a lot sends much at once.
                let mut all = vec![first];
                while let Ok(e) = events.try_recv() {
                    all.push(e);
                }
                let go_on = this.update_in(cx, |k, w, cx| {
                    if k.project.as_ref().is_none_or(|p| p.root != same_root || p.debug.ticket != ticket) { return false }
                    all.into_iter().for_each(|e| k.debug_event(e, w, cx));
                    cx.notify();
                    true
                });
                if !matches!(go_on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn debug_event(&mut self, e: DebugEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        match e {
            // It was shown while the start waited.
            DebugEvent::Asked(_) => {}
            DebugEvent::Stopped { reason, path, line, .. } => {
                if let Some(l) = &mut d.live {
                    (l.stop, l.machine_frame) = (Some((reason, path, line as usize)), None);
                    l.stops += 1;
                }
                d.stood = true;
                self.where_placed(cx);
                self.look(None, Some(window), cx);
            }
            DebugEvent::Continued => {
                if let Some(l) = &mut d.live {
                    (l.stop, d.edit) = (None, None);
                }
                (d.machine, d.registers, d.raw) = (None, None, None);
                self.show_all_dots(cx);
            }
            DebugEvent::Output { category, text } => {
                // What gdb says to itself while it looks for lines is of no use to anyone.
                let stood = d.stood;
                let own = |l: &str| !stood && (l.contains("(-source ") && l.contains(" pending.") || l.contains("No source file named ")) || category == "console" && l.trim().is_empty();
                for l in text.split_inclusive('\n').filter(|l| !own(l)) {
                    match d.output.back_mut().filter(|b| !b.1.ends_with('\n') && b.0 == (category == "console")) {
                        Some(b) => b.1.push_str(l),
                        None => d.output.push_back((category == "console", l.into())),
                    }
                }
                let many = d.output.len().saturating_sub(4000);
                d.output.drain(..many);
            }
            DebugEvent::Exited(code) => {
                // Without this, a program built without "-g" would run past every breakpoint and say nothing.
                let set: Vec<&PathBuf> = d.points.iter().filter(|x| x.1.iter().any(|q| !q.off)).map(|x| x.0).collect();
                let none = !d.stood && !set.is_empty() && d.live.as_ref().and_then(Live::debugger).is_some_and(|x| set.iter().all(|f| x.breakpoints_placed(f).iter().all(|ok| !ok)));
                if none {
                    self.note("No breakpoint found code to stop at.", Some("Is the program built with -g? Without it, a debugger does not know its lines.".into()), false, None);
                }
                let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
                let name = d.live.as_ref().map(|l| l.program.clone()).unwrap_or_default();
                d.said = Some((if code == 0 { format!("{name} ended with 0, so it says that all went well.") } else { format!("{name} ended with {code}.") }, code == 0));
            }
            DebugEvent::Ended => {
                if let Some(l) = d.live.take() {
                    d.said.get_or_insert_with(|| (format!("{} ended.", l.program), true));
                    cx.background_spawn(async move { drop(l) }).detach();
                }
                (d.edit, d.machine, d.registers, d.raw, d.raw_seen, d.raw_before) = (None, None, None, None, None, None);
                self.show_all_dots(cx);
            }
        }
    }

    /// Asks for the calls and values again. With a window it also opens the line where the program stands.
    fn look(&mut self, frame: Option<usize>, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        // A chip reads all of it by itself at each stop. This is for the same stop, or for the next one while it runs.
        if let Some(c) = d.live.as_ref().and_then(Live::chip) {
            return c.order(kernel::chip_debug::Order::Look { call: frame, watches: d.watches.clone() });
        }
        // While the tab Registers is open, the debugger reads them at each stop itself, so that steps faster than this window
        // still mark what changed. Closed, it costs nothing.
        let registers = d.side == Side::Registers;
        let Some(debugger) = d.live.as_ref().and_then(Live::debugger) else { return };
        debugger.keep_registers(registers);
        let Some(l) = d.live.as_ref().filter(|l| l.stop.is_some()) else { return };
        let (turned, watches, draws) = (d.turned.clone(), d.watches.clone(), d.side == Side::Memory);
        // The machine code of the innermost call, where the next instruction runs, unless the person chose another.
        let call = l.machine_frame.unwrap_or(0);
        let machine = (d.side == Side::Machine).then_some(call);
        // The bytes are read at every stop, so that what changed since the last one is known.
        let raw = (!d.raw_at.is_empty()).then(|| (d.raw_at.clone(), d.length()));
        let Some(mark) = mark_of(l) else { return };
        let work = cx.background_spawn(async move {
            // The registers of the call whose machine code is shown, so that their program counter is the instruction it
            // marks. Only with their tab open. They are asked before the values: lldb-dap keeps one set of locals, for the
            // call whose scopes were asked last, and that must be the call whose values are shown.
            let r = registers.then(|| {
                let frames = debugger.stack();
                registers_of(&debugger, frames.get(call), call == 0)
            });
            let k = look::look(&debugger, frame, &turned, &watches);
            let p = k.frames.get(k.frame).filter(|_| draws).map(|f| picture::draw(&debugger, f.id));
            let m = machine.map(|at| machine_of(&debugger, k.frames.get(at)));
            // Names are read in the call that the editor, the values and Calls show, the person's own call after a stop.
            let shown = k.frames.get(k.frame);
            let b = raw.map(|(at, n)| match shown {
                Some(f) => debugger.memory(&at, n, f.id),
                None => Err(NO_CALLS.into()),
            });
            let raw_call = shown.map(|f| f.function.clone());
            Seen { look: k, picture: p, machine: m, registers: r, raw: b, raw_call }
        });
        match window {
            Some(w) => cx.spawn_in(w, async move |this, cx| {
                let out = work.await;
                this.update_in(cx, |k, w, cx| if let Some((f, line)) = k.took(mark, out, cx).filter(|x| x.0.is_file()) {
                    k.open_file_at(&f, Some(line), 1, w, cx);
                    k.show_all_dots(cx);
                })
                .ok();
            })
            .detach(),
            None => cx.spawn(async move |this, cx| {
                let out = work.await;
                this.update(cx, |k, cx| _ = k.took(mark, out, cx)).ok();
            })
            .detach(),
        }
    }

    /// The stop where the program stands now, as [`Kernel::took`] tells stops apart.
    #[cfg(test)]
    fn stop_mark(&self) -> Option<StopMark> {
        mark_of(self.project.as_ref()?.debug.live.as_ref()?)
    }

    /// Takes what was asked at a stop, while the program still stands at that stop. An answer that comes after the program went
    /// on holds the values of a moment that is over, and is dropped. Gives the place to open.
    fn took(&mut self, mark: StopMark, seen: Seen, cx: &mut Context<Self>) -> Option<(PathBuf, usize)> {
        let d = &mut self.project.as_mut()?.debug;
        let l = d.live.as_mut().filter(|l| mark_of(l) == Some(mark))?;
        let at = seen.look.frames.get(seen.look.frame).map(|f| (f.path.clone(), f.line as usize));
        (l.look, l.picture) = (Some(seen.look), seen.picture);
        if let Some(m) = seen.machine {
            d.show_machine(m);
        }
        if let Some(r) = seen.registers {
            d.registers = Some(r);
        }
        if let Some(b) = seen.raw {
            d.raw_call = seen.raw_call;
            d.take_raw(mark, b);
        }
        self.show_all_dots(cx);
        cx.notify();
        at
    }

    fn look_again(&mut self, cx: &mut Context<Self>) {
        let frame = self.project.as_ref().and_then(|p| p.debug.live.as_ref()?.look.as_ref()).map(|k| k.frame);
        self.look(frame, None, cx);
        cx.notify();
    }

    // ---------- values

    /// Takes what was typed in the field of the values. False: nothing was done with it, and the window says why.
    fn watch(&mut self, text: String, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return false };
        // "i = 3" sets it. Everything else is a value to watch.
        let sets = { let t = text.replace("==", "  ").replace("!=", "  ").replace("<=", "  ").replace(">=", "  "); t.contains('=') };
        if sets {
            if d.live.as_ref().is_some_and(|l| l.chip().is_some() && l.look.is_some()) {
                if let Some((name, value)) = text.split_once('=') {
                    self.set_in_chip(name.trim().into(), value.trim().into(), cx);
                }
                return true;
            }
            // While a program here runs, the values of the stop before are still kept, and none of them can be set.
            let Some((debugger, frame)) = d.live.as_ref().filter(|l| l.stop.is_some()).and_then(|l| Some((l.debugger()?, l.look.as_ref()?.frames.get(l.look.as_ref()?.frame)?.id))) else {
                self.note("Nothing was set: a value can be set while the program stands still and its values are shown.", None, false, None);
                cx.notify();
                return false;
            };
            let work = cx.background_spawn(async move { debugger.evaluate(&text, frame) });
            cx.spawn(async move |this, cx| {
                let out = work.await;
                this.update(cx, |k, cx| {
                    if let Err(e) = out { k.note(e, None, false, None) }
                    k.look_again(cx);
                })
                .ok();
            })
            .detach();
            return true;
        }
        if !text.is_empty() && !d.watches.contains(&text) {
            d.watches.push(text);
        }
        self.keep_debug(cx);
        self.look_again(cx);
        true
    }

    /// The value of the name under the pointer, while the program stands. False when there is none to show.
    pub fn value_at(&mut self, editor: &Entity<Editor>, at: Pos, cx: &mut Context<Self>) -> bool {
        let Some(l) = self.project.as_ref().and_then(|p| p.debug.live.as_ref()).filter(|l| l.stop.is_some()) else { return false };
        let Some(frame) = l.look.as_ref().and_then(|k| k.frames.get(k.frame)).map(|f| f.id) else { return false };
        let e = editor.read(cx);
        if !can_stop(&e.path) { return false }
        let Some(name) = look::name_at(&e.buffer.line(at.line), at.col) else { return false };
        let Some(debugger) = l.debugger() else {
            self.value_in_chip(editor, at, name, cx);
            return true;
        };
        let ask = name.clone();
        let work = cx.background_spawn(async move { debugger.evaluate(&ask, frame) });
        let editor = editor.clone();
        cx.spawn(async move |this, cx| {
            let out = work.await;
            this.update(cx, |k, cx| match out {
                Ok(v) => editor.update(cx, |e, cx| e.show_card(at, format!("{name} = {}\n{}", if v.value.is_empty() { "{…}" } else { &v.value }, v.type_name), cx)),
                // It is no variable here, so the language may know what it is.
                Err(_) if quarter_kit::prefs(cx).on("editor.hover") => k.explain(&editor, at, cx),
                Err(_) => {}
            })
            .ok();
        })
        .detach();
        true
    }

    /// Opens a small field in place, with what stands there now.
    fn edit_here(&mut self, what: Edit, now: &str, window: &mut Window, cx: &mut Context<Self>) {
        let theme = self.theme.clone();
        let hint = match &what { Edit::Value { .. } => "A new value", Edit::When(..) => "Stop only when this is true, such as i == 3", Edit::Write(..) => "Write this and go on, such as i is {i}" };
        let input = cx.new(|cx| { let mut i = Input::new(hint, theme, cx); i.set(now, cx); i });
        cx.subscribe(&input, |k, i, e, cx| match e {
            InputEvent::Enter { .. } => { let t = i.read(cx).text().trim().to_string(); k.edited(t, cx) }
            InputEvent::Escape => {
                if let Some(p) = &mut k.project { p.debug.edit = None }
                cx.notify();
            }
            _ => {}
        })
        .detach();
        let focus = input.read(cx).focus.clone();
        window.focus(&focus, cx);
        if let Some(p) = &mut self.project {
            p.debug.edit = Some((what, input));
        }
        cx.notify();
    }

    fn edited(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        match d.edit.take().map(|e| e.0) {
            Some(Edit::Value { of, name, .. }) => {
                let Some(l) = &d.live else { return };
                let Some(debugger) = l.debugger() else {
                    self.set_in_chip(name, text, cx);
                    return cx.notify();
                };
                let work = cx.background_spawn(async move { debugger.set_variable(of, &name, &text) });
                cx.spawn(async move |this, cx| {
                    let out = work.await;
                    this.update(cx, |k, cx| {
                        if let Err(e) = out { k.note(e, None, false, None) }
                        k.look_again(cx);
                    })
                    .ok();
                })
                .detach();
            }
            Some(Edit::When(f, line)) => self.change_point(&f, line, |q| q.when = text, cx),
            Some(Edit::Write(f, line)) => self.change_point(&f, line, |q| q.write = text, cx),
            None => {}
        }
        cx.notify();
    }

    fn change_point(&mut self, f: &Path, line: usize, change: impl FnOnce(&mut Point), cx: &mut Context<Self>) {
        if let Some(q) = self.project.as_mut().and_then(|p| p.debug.points.get_mut(f)?.iter_mut().find(|q| q.line == line)) {
            change(q);
        }
        self.points_changed(f, cx);
    }

    // ---------- the panel

    pub fn debug_panel(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let d = &p.debug;
        let live = d.live.as_ref();
        let stands = live.is_some_and(|l| l.stop.is_some());
        let one = by_instruction(d.side, self.below, live.is_some_and(Live::steps_instructions));
        let on_chip = live.and_then(Live::chip);
        let of_chip = live.and_then(chip::says);
        let go = |id: &'static str, name: &'static str, text: &str, can: bool| icon_button(t, id, name, format!("{text}   {}", self.key_for(id)), false, cx.listener(move |k, _, w, cx| k.run_command(id, w, cx))).when(!can, |b| b.opacity(0.35)).debug_selector(|| format!("{id}: {text}"));
        let (say, ink) = match (d.starting, live) {
            (Some(_), _) if d.asked.is_some() => ("Waiting for your answer".to_string(), t.action),
            (Some(s), _) => (s.to_string(), t.action),
            _ if of_chip.is_some() => (of_chip.unwrap_or_default(), if stands { t.ink } else { t.action }),
            (_, Some(l)) => match &l.stop {
                Some((r, f, n)) => {
                    let why = if r == "step" && l.one_instruction { "after one instruction".to_string() } else { why(r) };
                    (format!("{} stands at {}, line {n}: {why}", l.program, d.named(f)), if r.starts_with("SIG") { t.removed_ink } else { t.ink })
                }
                None => (format!("{} runs", l.program), t.action),
            },
            _ => d.said.clone().map_or(("A press left of a line number sets a breakpoint.".to_string(), t.ink_3), |(s, good)| (s, if good { t.ink_2 } else { t.removed_ink })),
        };
        let seen = format!("debug says: {say}");
        let head = div().flex().flex_none().items_center().gap_1().px_2().py_1()
            .child(match (live.is_some(), d.starting.is_some()) {
                (_, true) => div().child(quarter_kit::busy_mark("kernel", 18., c(t.action), cx)).into_any_element(),
                (false, _) => button(t, "debug-start", "Debug", Some("bug"), Kind::Primary, cx.listener(|k, _, w, cx| k.run_command("debug.start", w, cx))).into_any_element(),
                (true, _) if stands => go("debug.start", "play", "Go on", true).into_any_element(),
                (true, _) => go("debug.pause", "pause", "Pause", true).into_any_element(),
            })
            .when(live.is_some(), |h| h.child(go("debug.over", "redo-dot", step_tip("debug.over", one), stands)).child(go("debug.into", "arrow-down-to-dot", step_tip("debug.into", one), stands)).child(go("debug.out", "arrow-up-from-dot", step_tip("debug.out", one), stands)))
            .when(live.is_some() || d.starting.is_some(), |h| h.child(go("debug.stop", "square", "Stop", true)))
            .when(on_chip.is_some_and(chip::Chip::is_there), |h| h.child(icon_button(t, "chip-reset", "rotate-ccw", "Reset the chip, and stand at its first instruction".to_string(), false, cx.listener(|k, _, _, cx| k.reset_chip(cx))).debug_selector(|| "chip reset".into())))
            .child(div().pl_2().flex_1().min_w_0().truncate().text_color(c(ink)).debug_selector(move || seen).child(say));

        let left = div().id("debug-left").flex().flex_col().flex_none().w(px(270.)).min_h_0().overflow_y_scroll().follows_focus().px_1p5().pb_2().children(self.calls(p, cx)).children(self.point_rows(p, cx));
        let middle = div().id("debug-values").flex().flex_col().flex_1().min_w_0().min_h_0().overflow_y_scroll().follows_focus().px_2().pb_2().children(if live.is_some() { self.values(p, cx) } else { self.before_start(p, cx) });
        let tab = |side: Side, name: &'static str| {
            let on = d.side == side;
            quarter_kit::reach(t, div().id(name)).debug_selector(move || format!("debug tab {name}")).role(Role::Tab).aria_label(name).aria_selected(on).px_2().h(px(24.)).flex().items_center().rounded_md().cursor_pointer().text_size(px(12.)).when(on, |d| d.bg(c(t.surface_selected)).text_color(c(t.action_soft_ink)).font_weight(FontWeight::MEDIUM)).when(!on, |d| d.text_color(c(t.ink_2)).hover(|h| h.bg(c(t.surface_hover)))).child(name)
                .on_click(cx.listener(move |k, _, _, cx| {
                    if let Some(p) = &mut k.project { p.debug.side = side }
                    k.look_again(cx);
                    if side == Side::Peripherals {
                        k.find_svd(cx);
                        k.read_peripheral(cx);
                    }
                }))
        };
        let tabs = div().flex().flex_none().flex_wrap().gap_1().px_2().pb_1().child(tab(Side::Output, "What it writes")).child(tab(Side::Memory, "Picture of memory")).child(tab(Side::Registers, "Registers")).child(tab(Side::Raw, "Raw memory")).child(tab(Side::Machine, "Machine code")).child(tab(Side::Peripherals, "Peripherals")).child(tab(Side::Tasks, "Tasks"));
        let right = div().flex().flex_col().flex_1().min_w_0().min_h_0().child(tabs).child(match d.side {
            Side::Output => div().id("debug-output").track_scroll(&d.output_scroll).flex().flex_col().flex_1().min_h_0().overflow_y_scroll().px_3().pb_2().font_family(t.font_mono).text_size(px(12.)).line_height(px(17.))
                .children(self.rtt_button(d, cx))
                .when(d.output.is_empty(), |x| x.font_family(t.font_ui).text_color(c(t.ink_3)).child(if on_chip.is_some() { "What the server of the probe says stands here, and what breakpoints write. What the program on the chip writes itself is in the serial monitor, or in the RTT log." } else { "What the program writes stands here." }))
                .children(d.output.iter().rev().take(1200).collect::<Vec<_>>().into_iter().rev().map(|(own, l)| div().flex_none().min_h(px(17.)).text_color(c(if *own { t.ink_3 } else { t.ink })).child(l.trim_end_matches(['\n', '\r']).to_string()))).into_any_element(),
            Side::Memory | Side::Raw | Side::Machine if on_chip.is_some() => div().px_3().text_color(c(t.ink_3)).line_height(relative(1.5)).debug_selector(|| "chip: no such tab".into()).child("This is not there for a chip yet. The registers are, and the values in the middle.").into_any_element(),
            Side::Peripherals => self.peripherals_view(d, on_chip.is_some(), cx),
            Side::Tasks => self.tasks_view(d, cx),
            Side::Memory => self.memory_picture(live.filter(|l| l.stop.is_some()).and_then(|l| l.picture.as_ref()), cx),
            Side::Registers => self.registers_view(d, stands),
            Side::Raw => self.raw_view(d, stands, cx),
            Side::Machine => self.machine_code(d, stands),
        });
        div().flex().flex_col().flex_1().min_h_0().child(head).children(self.chip_bar(p, cx)).child(div().flex().flex_1().min_h_0().child(left).child(middle).child(right)).into_any_element()
    }

    fn calls(&self, p: &Project, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = &self.theme;
        let Some(k) = p.debug.live.as_ref().filter(|l| l.stop.is_some()).and_then(|l| l.look.as_ref()) else { return vec![] };
        let mut out = vec![div().py_1().child(small_title(t, "Calls")).into_any_element()];
        out.extend(k.frames.iter().take(200).enumerate().map(|(i, f)| {
            let on = i == k.frame;
            let (path, line) = (f.path.clone(), f.line as usize);
            quarter_kit::reach(t, div().id(("call", i))).role(Role::ListItem).aria_label(SharedString::from(f.function.clone())).aria_selected(on).flex().flex_none().items_center().gap_2().h(px(23.)).px_1p5().rounded_md().cursor_pointer().when(on, |d| d.bg(c(t.surface_selected))).when(!on, |d| d.hover(|h| h.bg(c(t.surface_hover))))
                .child(div().flex_1().min_w_0().truncate().font_family(t.font_mono).text_size(px(12.)).text_color(c(if f.yours { t.ink } else { t.ink_3 })).child(f.function.clone()))
                .when(line > 0, |d| d.child(div().flex_none().text_size(px(11.)).text_color(c(t.ink_3)).child(format!("{}:{line}", p.debug.named(&f.path)))))
                .on_click(cx.listener(move |k, _, w, cx| {
                    // The tab Machine code shows where this call stands.
                    if let Some(l) = k.project.as_mut().and_then(|p| p.debug.live.as_mut()) { l.machine_frame = Some(i) }
                    k.look(Some(i), None, cx);
                    if path.is_file() { k.open_file_at(&path, Some(line), 1, w, cx) }
                })).into_any_element()
        }));
        if let Some(why) = p.debug.live.as_ref().and_then(Live::chip).and_then(chip::Chip::end) {
            let seen = format!("calls end: {why}");
            out.push(div().flex_none().px_1p5().py_0p5().text_size(px(12.)).text_color(c(t.ink_3)).line_height(relative(1.45)).debug_selector(move || seen).child(format!("What called this is not known: {}.", why.trim_end_matches('.'))).into_any_element());
        }
        out
    }

    fn point_rows(&self, p: &Project, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = &self.theme;
        let d = &p.debug;
        let mut out = vec![div().pt_2().pb_1().child(small_title(t, "Breakpoints")).into_any_element()];
        if d.points.is_empty() {
            out.push(div().px_1p5().text_size(px(12.)).text_color(c(t.ink_3)).line_height(relative(1.45)).child(if d.for_a_chip() { "None yet. A press left of a line number sets one." } else { "None yet. Without one, the program stops at its first line." }).into_any_element());
        }
        for (n, (f, q)) in d.points.iter().flat_map(|(f, v)| v.iter().map(move |q| (f, q))).enumerate() {
            let (open, off) = ((f.clone(), q.line), (f.clone(), q.line));
            let (gone, when, write) = (off.clone(), off.clone(), off.clone());
            let name = d.named(f);
            let (was_when, was_write) = (q.when.clone(), q.write.clone());
            let small = |id: &'static str, name: &'static str, tip: &'static str, on: bool| quarter_kit::reach(t, div().id((id, n))).role(Role::Button).aria_label(tip).tooltip({ let theme = t.clone(); move |_, cx| cx.new(|_| quarter_kit::Tip { text: tip.into(), theme: theme.clone() }).into() }).flex_none().p_0p5().rounded_sm().cursor_pointer().hover(|h| h.bg(c(t.surface_hover))).child(icon(name, 12., c(if on { t.action } else { t.ink_3 })));
            out.push(quarter_kit::reach(t, div().id(("point", n))).role(Role::ListItem).aria_label(SharedString::from(format!("{name}, line {}", q.line))).flex().flex_none().items_center().gap_1p5().h(px(24.)).px_1p5().rounded_md().cursor_pointer().hover(|h| h.bg(c(t.surface_hover)))
                .child(quarter_kit::reach(t, div().id(("point-on", n))).role(Role::CheckBox).aria_label("On").flex_none().size(px(11.)).rounded_full().bg(c(if q.write.is_empty() { t.removed_edge } else { t.action }).opacity(0.28)).when(!q.off && !q.nowhere, |x| x.bg(c(if q.write.is_empty() { t.removed_edge } else { t.action }))).on_click(cx.listener(move |k, _, _, cx| { cx.stop_propagation(); k.change_point(&off.0, off.1, |q| q.off = !q.off, cx) })))
                .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(c(if q.off { t.ink_3 } else { t.ink })).child(format!("{name}:{}", q.line)))
                .when(q.nowhere, |x| x.child(div().flex_none().text_size(px(11.)).text_color(c(t.changed_ink)).child(if q.why.is_empty() { "no code here" } else if q.why == kernel::chip_debug::UNSEEN { "not sure" } else { "not set" })))
                .child(small("point-when", "split", "Stop only when…", !q.when.is_empty()).on_click(cx.listener(move |k, _, w, cx| { cx.stop_propagation(); k.edit_here(Edit::When(when.0.clone(), when.1), &was_when, w, cx) })))
                .child(small("point-write", "message-square", "Write a line and go on…", !q.write.is_empty()).on_click(cx.listener(move |k, _, w, cx| { cx.stop_propagation(); k.edit_here(Edit::Write(write.0.clone(), write.1), &was_write, w, cx) })))
                .child(small("point-gone", "x", "Take it away", false).on_click(cx.listener(move |k, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(v) = k.project.as_mut().and_then(|p| p.debug.points.get_mut(&gone.0)) { v.retain(|q| q.line != gone.1) }
                    k.points_changed(&gone.0, cx);
                })))
                .on_click(cx.listener(move |k, _, w, cx| k.open_file_at(&open.0, Some(open.1), 1, w, cx))).into_any_element());
            let typing = d.edit.as_ref().filter(|e| matches!(&e.0, Edit::When(g, l) | Edit::Write(g, l) if g == f && *l == q.line));
            for (words, text) in [("when ", &q.when), ("writes ", &q.write)].into_iter().filter(|x| !x.1.is_empty() && typing.is_none()) {
                out.push(div().pl(px(25.)).pb_0p5().truncate().text_size(px(11.5)).font_family(t.font_mono).text_color(c(t.ink_3)).child(format!("{words}{text}")).into_any_element());
            }
            if q.nowhere && !q.why.is_empty() {
                let seen = format!("point why {name}:{}: {}", q.line, q.why);
                out.push(div().pl(px(25.)).pb_0p5().text_size(px(11.5)).line_height(relative(1.4)).text_color(c(t.changed_ink)).debug_selector(move || seen).child(q.why.clone()).into_any_element());
            }
            if let Some((_, i)) = typing {
                out.push(self.small_field(i).into_any_element());
            }
        }
        out
    }

    fn small_field(&self, i: &Entity<Input>) -> Div {
        let t = &self.theme;
        div().flex().flex_none().items_center().my_0p5().h(px(26.)).px_2().rounded_md().bg(c(t.action_soft)).child(i.clone())
    }

    fn values(&self, p: &Project, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = &self.theme;
        let d = &p.debug;
        let Some(l) = &d.live else { return vec![] };
        let field = |i: &Entity<Input>| div().flex().flex_none().items_center().h(px(28.)).px_2().rounded_md().bg(crate::view::soft(t)).child(i.clone());
        let mut out: Vec<AnyElement> = d.ask.iter().map(|i| div().pb_1().child(field(i)).into_any_element()).collect();
        if l.chip().is_some_and(|c| !c.is_there()) {
            out.push(div().text_color(c(t.ink_3)).child("The chip is not in reach now, so nothing of it is shown.").into_any_element());
            return out;
        }
        if l.stop.is_none() {
            out.push(div().text_color(c(t.ink_3)).child("It runs. Values can be seen when it stands still: pause it, or let it come to a breakpoint.").into_any_element());
            return out;
        }
        let Some(k) = &l.look else { return out };
        for (i, (text, v)) in k.watches.iter().enumerate() {
            let gone = text.clone();
            let (value, ink) = match v { Ok(v) if v.value.is_empty() => (v.type_name.clone(), t.ink_3), Ok(v) => (v.value.clone(), if v.changed { t.changed_ink } else { t.ink }), Err(why) if l.chip().is_some() => (why.clone(), t.ink_3), Err(_) => ("not known here".into(), t.ink_3) };
            let seen = format!("watch {text}: {value}");
            // On a chip its comparators can stop the program when a value changes.
            let guard = l.chip().map(|_| {
                let (on, name) = (d.guards.contains(text), text.clone());
                let tip = if on { "The chip stops when this changes. Press to end that" } else { "Stop the chip when this changes" };
                quarter_kit::reach(t, div().id(("guard", i))).debug_selector({ let s = format!("guard {text}: {}", if on { "on" } else { "off" }); move || s }).role(Role::CheckBox).aria_label(tip).aria_selected(on).tooltip({ let theme = t.clone(); move |_, cx| cx.new(|_| quarter_kit::Tip { text: tip.into(), theme: theme.clone() }).into() }).flex_none().p_0p5().rounded_sm().cursor_pointer().hover(|h| h.bg(c(t.surface_hover))).child(icon("pause", 12., c(if on { t.action } else { t.ink_3 }))).on_click(cx.listener(move |k, _, _, cx| k.turn_guard(&name, cx)))
            });
            out.push(div().id(("watch", i)).debug_selector(move || seen).role(Role::ListItem).flex().flex_none().items_center().gap_2().h(px(22.)).px_1().rounded_md().hover(|h| h.bg(c(t.surface_hover))).font_family(t.font_mono).text_size(px(12.))
                .child(icon("eye", 12., c(t.ink_3))).child(div().flex_none().text_color(c(t.action_soft_ink)).child(text.clone())).child(div().flex_1().min_w_0().truncate().text_color(c(ink)).child(value))
                .children(guard)
                .child(quarter_kit::reach(t, div().id(("unwatch", i))).role(Role::Button).aria_label("Stop watching").flex_none().p_0p5().rounded_sm().cursor_pointer().hover(|h| h.bg(c(t.surface_hover))).child(icon("x", 12., c(t.ink_3))).on_click(cx.listener(move |k, _, _, cx| {
                    if let Some(p) = &mut k.project { p.debug.watches.retain(|w| *w != gone) }
                    if k.project.as_ref().is_some_and(|p| p.debug.guards.contains(&gone)) { k.turn_guard(&gone, cx) }
                    k.keep_debug(cx);
                    k.look_again(cx);
                }))).into_any_element());
        }
        for (i, r) in k.rows.iter().enumerate() {
            let turn = r.key.clone();
            let head = r.depth == 0;
            if let Some((_, input)) = d.edit.as_ref().filter(|e| matches!(&e.0, Edit::Value { key, .. } if *key == r.key)) {
                out.push(div().pl(px(r.depth as f32 * 14.)).child(self.small_field(input)).into_any_element());
                continue;
            }
            let set = (!head && r.of > 0 && !r.value.is_empty()).then(|| (Edit::Value { of: r.of, name: r.name.clone(), key: r.key.clone() }, r.value.clone()));
            let seen = format!("value {}: {}", r.name, if r.value.is_empty() { &r.kind } else { &r.value });
            let row: Stateful<Div> = div().id(("value", i)).debug_selector(move || seen).role(Role::TreeItem).aria_label(SharedString::from(format!("{} {}", r.name, r.value))).flex().flex_none().items_center().gap_1p5().h(px(22.)).pl(px(r.depth as f32 * 14.)).pr_1().rounded_md().hover(|h| h.bg(c(t.surface_hover)))
                .child(if r.parts { icon(if r.open { "chevron-down" } else { "chevron-right" }, 12., c(t.ink_3)).into_any_element() } else { div().w(px(12.)).into_any_element() })
                .child(if head { div().pt_0p5().child(small_title(t, r.name.clone())) } else { div().flex_none().max_w(px(180.)).truncate().font_family(t.font_mono).text_size(px(12.)).text_color(c(t.action_soft_ink)).child(r.name.clone()) })
                .when(!head, |x| x.child(div().id(("value-set", i)).flex_1().min_w_0().truncate().font_family(t.font_mono).text_size(px(12.)).text_color(c(if r.value.is_empty() { t.ink_3 } else if r.changed { t.changed_ink } else { t.ink })).when(r.changed, |x| x.font_weight(FontWeight::SEMIBOLD)).child(if r.value.is_empty() { r.kind.clone() } else { r.value.clone() })
                    .when_some(set, |x, (e, now)| x.cursor_pointer().on_click(cx.listener(move |k, ev: &gpui::ClickEvent, w, cx| if ev.click_count() > 1 { cx.stop_propagation(); k.edit_here(e.clone(), &now, w, cx) })))))
                .when(!head && !r.value.is_empty(), |x| x.child(div().flex_none().max_w(px(130.)).truncate().text_size(px(11.)).text_color(c(t.ink_3)).child(r.kind.clone())));
            out.push(if r.parts { row.cursor_pointer().on_click(cx.listener(move |k, _, _, cx| {
                if let Some(d) = k.project.as_mut().map(|p| &mut p.debug) && !d.turned.remove(&turn) { d.turned.insert(turn.clone()); }
                k.look_again(cx);
            })).into_any_element() } else { row.into_any_element() });
        }
        out
    }

    /// Which program, with what: shown while none runs.
    fn before_start(&self, p: &Project, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = &self.theme;
        let d = &p.debug;
        let field = |name: &'static str, i: &Entity<Input>| div().flex().flex_none().flex_col().gap_1().pt_2().child(small_title(t, name)).child(div().flex().items_center().h(px(28.)).px_2().rounded_md().bg(crate::view::soft(t)).child(i.clone())).into_any_element();
        let mut out = vec![];
        // The line at the top is cut when the window is small. These words have to be read whole.
        if let Some(words) = d.asked.as_ref().or(d.said.as_ref().filter(|s| !s.1).map(|s| &s.0)) {
            out.push(div().flex_none().pt_2().text_color(c(t.ink)).child(words.clone()).into_any_element());
        }
        if d.programs.len() > 1 {
            out.push(div().pt_1().child(small_title(t, "Program")).into_any_element());
            out.push(div().flex().flex_wrap().gap_1p5().pt_1().children(d.programs.iter().take(12).enumerate().map(|(i, f)| {
                let (on, pick) = (d.program.as_ref() == Some(f), f.clone());
                quarter_kit::reach(t, div().id(("program", i))).role(Role::RadioButton).aria_selected(on).px_2().py_0p5().rounded_full().when(on, |d| d.bg(c(t.action_soft)).text_color(c(t.action_soft_ink))).cursor_pointer().text_size(px(12.)).font_family(t.font_mono).child(p.relative(f).unwrap_or_else(|| f.display().to_string())).on_click(cx.listener(move |k, _, _, cx| {
                    if let Some(p) = &mut k.project { p.debug.program = Some(pick.clone()) }
                    k.keep_debug(cx);
                    cx.notify();
                }))
            })).into_any_element());
        }
        if d.for_a_chip() {
            out.extend(self.chip_fields(d, cx));
            return out;
        }
        out.extend(d.args.iter().map(|i| field("Arguments", i)));
        out.extend(d.typed.iter().map(|i| field("Input", i)));
        out.push(div().pt_3().text_size(px(12.)).text_color(c(t.ink_3)).line_height(relative(1.5)).child("It builds first: with make, cargo, or in a folder that CMake made. Then it runs under gdb or lldb until a breakpoint. While it stands still, the values stand beside the line, and the pointer on a name shows what it holds.").into_any_element());
        out
    }

    /// The boxes and arrows of memory, as one would draw them on paper.
    fn memory_picture(&self, m: Option<&MemPicture>, _: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let Some(m) = m.filter(|m| !m.nodes.is_empty()) else {
            return div().px_3().text_color(c(t.ink_3)).line_height(relative(1.5)).child("While the program stands still, its variables are drawn here as boxes, with an arrow for each pointer.").into_any_element();
        };
        let (places, wide, high) = layout(&m.nodes);
        let arrows: Vec<((f32, f32), (f32, f32), bool)> = m.nodes.iter().flat_map(|n| n.fields.iter().enumerate().filter_map(move |(i, f)| Some((n, i, f, f.points_to?)))).filter_map(|(n, i, f, to)| {
            let (a, b) = (places.get(n.id)?, places.get(to)?);
            let into = f.points_to_field.map_or(11., |k| TITLE + (k as f32 + 0.5) * ROW);
            Some(((a.0 + WIDE - 8., a.1 + TITLE + (i as f32 + 0.5) * ROW), (b.0, b.1 + into), f.changed))
        }).collect();
        let (ink, hot) = (c(t.action), c(t.changed_edge));
        let lines = canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, window, _| {
            for ((x1, y1), (x2, y2), changed) in arrows {
                let color = if changed { hot } else { ink };
                let (s, e) = (point(b.left() + px(x1), b.top() + px(y1)), point(b.left() + px(x2 - 5.), b.top() + px(y2)));
                let bend = px(((x2 - x1).abs() * 0.5).clamp(26., 90.));
                let mut p = PathBuilder::stroke(px(1.4));
                p.move_to(s);
                p.cubic_bezier_to(e, point(s.x + bend, s.y), point(e.x - bend, e.y));
                if let Ok(p) = p.build() { window.paint_path(p, color) }
                let mut head = PathBuilder::fill();
                head.move_to(point(e.x + px(5.), e.y));
                head.line_to(point(e.x - px(3.), e.y - px(4.)));
                head.line_to(point(e.x - px(3.), e.y + px(4.)));
                head.close();
                if let Ok(p) = head.build() { window.paint_path(p, color) }
                window.paint_quad(gpui::fill(Bounds::new(point(s.x - px(2.5), s.y - px(2.5)), gpui::size(px(5.), px(5.))), color).corner_radii(px(3.)));
            }
        }).absolute().size_full();
        let boxes = m.nodes.iter().map(|n| {
            let (x, y) = places[n.id];
            let (edge, place) = match n.place { Area::Stack => (t.action, "stack"), Area::Heap => (t.added_edge, "heap"), Area::Static => (t.ink_3, "static") };
            div().absolute().left(px(x)).top(px(y)).w(px(WIDE)).rounded_md().overflow_hidden().bg(c(t.surface_hover)).text_size(px(11.5)).font_family(t.font_mono)
                .child(div().flex().items_center().gap_1p5().h(px(TITLE - 1.)).px_1p5().rounded_md().bg(c(t.surface_sunken)).child(div().flex_none().size(px(6.)).rounded_full().bg(c(edge))).child(div().flex_1().min_w_0().truncate().child(n.title.clone())).child(div().flex_none().text_size(px(9.5)).text_color(c(t.ink_3)).child(place)))
                .children(n.fields.iter().map(|f| div().flex().items_center().gap_1().h(px(ROW)).px_1p5().when(f.spare, |d| d.opacity(0.5))
                    .when(!f.name.is_empty(), |d| d.child(div().flex_none().max_w(px(70.)).truncate().text_color(c(t.ink_3)).child(f.name.clone())))
                    .child(div().flex_1().min_w_0().truncate().when(f.name.is_empty(), |d| d.text_left()).text_color(c(match f.pointer { Pointer::Dangling => t.removed_ink, Pointer::Null => t.ink_3, _ if f.changed => t.changed_ink, _ => t.ink })).child(match f.pointer { Pointer::Null => "NULL".to_string(), Pointer::Good => String::new(), Pointer::Dangling => "leads nowhere".into(), Pointer::No => f.value.clone() }))))
        });
        div().id("memory").flex_1().min_h_0().overflow_scroll().child(div().relative().w(px(wide)).h(px(high)).child(lines).children(boxes)).child(div().flex().flex_col().gap_1().px_3().py_2().text_size(px(12.)).text_color(c(t.ink_2)).children(m.notes.iter().map(|n| div().child(n.replace('`', ""))))).into_any_element()
    }

    /// The general registers of the call whose machine code is shown: name, value in hex, what the value says beyond that,
    /// and which one is the program counter, the stack pointer and the flags. A value that changed since the last stop is
    /// marked with * and in color. Each part is as wide as its text, so none is cut off. What the value says and its role go
    /// below the number where they do not fit beside it, and a tab too narrow for even that scrolls sideways.
    fn registers_view(&self, d: &Debugging, stands: bool) -> AnyElement {
        let t = &self.theme;
        let words = |text: &str, seen: &'static str| div().px_3().text_color(c(t.ink_3)).line_height(relative(1.5)).debug_selector(|| seen.to_string()).child(text.to_string()).into_any_element();
        let Some(r) = &d.registers else {
            return if stands { words("Reading the registers…", "registers reading") } else { words(REGISTERS_HINT, "registers hint") };
        };
        let rows = register_rows(r).into_iter().enumerate().map(|(n, row)| match row {
            RegRow::Note(text) => {
                let seen = format!("registers note: {text}");
                div().flex_none().pb_1p5().font_family(t.font_ui).text_color(c(t.ink_2)).line_height(relative(1.45)).debug_selector(move || seen).child(text).into_any_element()
            }
            RegRow::Register { name, hex, value, role, changed } => {
                let seen = format!("register {}{name}", if changed { "changed " } else { "" });
                let ink = if changed { t.changed_ink } else { t.ink };
                let part = |what: &str| format!("register {what} {name}");
                let (hex_seen, value_seen, role_seen) = (part("hex"), part("value"), part("role"));
                let (value_wide, role_wide) = (text_wide(&value), text_wide(role));
                let tail = value_wide + role_wide + if value.is_empty() || role.is_empty() { 0. } else { REG_GAP };
                // As wide as the wider of its two lines, so that the tab scrolls sideways to all of it.
                let least = REG_HEAD.max(tail) + 8.;
                let head = div().flex().flex_none().items_center().gap(px(REG_GAP)).h(px(18.))
                    .child(div().flex_none().w(px(REG_MARK)).text_color(c(t.changed_ink)).child(if changed { "*" } else { "" }))
                    .child(div().flex_none().w(px(REG_NAME)).text_color(c(t.action_soft_ink)).child(name.clone()))
                    .child(div().flex_none().w(px(REG_HEX)).text_color(c(ink)).when(changed, |x| x.font_weight(FontWeight::SEMIBOLD)).debug_selector(move || hex_seen).child(hex.clone()));
                let rest = div().flex().flex_none().items_center().gap(px(REG_GAP)).h(px(18.))
                    .when(!value.is_empty(), |x| x.child(div().flex_none().w(px(value_wide)).text_color(c(if changed { t.changed_ink } else { t.ink_2 })).debug_selector(move || value_seen).child(value.clone())))
                    .when(!role.is_empty(), |x| x.child(div().flex_none().w(px(role_wide)).text_color(c(t.ink_3)).font_family(t.font_ui).debug_selector(move || role_seen).child(role)));
                div().id(("register", n)).debug_selector(move || seen).role(Role::ListItem).aria_label(SharedString::from(format!("{name} {hex} {value}"))).flex().flex_wrap().flex_none().items_center().gap_x(px(REG_GAP)).min_h(px(18.)).min_w(px(least)).px_1()
                    .child(head)
                    .when(tail > 0., |x| x.child(rest))
                    .into_any_element()
            }
        });
        div().id("debug-registers").debug_selector(|| "debug-registers".into()).flex().flex_col().flex_1().min_w_0().min_h_0().overflow_scroll().px_3().pb_2().font_family(t.font_mono).text_size(px(12.)).children(rows).into_any_element()
    }

    /// Raw bytes at an address or where an expression points: the fields for where and how many, then the bytes, 16 to a row
    /// where the tab is wide enough, else 8 or 4, as hex and as characters. ?? cannot be read. A byte that changed since the
    /// last stop is in color. Where even 4 do not fit, the tab scrolls sideways.
    fn raw_view(&self, d: &Debugging, stands: bool, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        // The where field gives way first, down to 140 px, and the length goes below it when even that does not fit.
        let field = |i: &Entity<Input>, seen: &'static str| div().flex().items_center().h(px(26.)).px_2().rounded_md().bg(crate::view::soft(t)).debug_selector(|| seen.to_string()).child(i.clone());
        let fields = div().flex().flex_none().flex_wrap().gap_1p5().pb_1p5()
            .children(d.raw_where.iter().map(|i| field(i, "raw where").flex_1().min_w(px(140.)).max_w(px(300.))))
            .children(d.raw_length.iter().map(|i| field(i, "raw length").flex_none().w(px(110.))));
        let words = |text: &str, seen: &'static str| div().text_color(c(t.ink_3)).font_family(t.font_ui).line_height(relative(1.5)).debug_selector(|| seen.to_string()).child(text.to_string()).into_any_element();
        let per = match d.raw_per.get() {
            0 => 16,
            n => n,
        };
        // Measures the tab as it is drawn, so the next frame puts as many bytes in a row as fit.
        let (known, me) = (d.raw_per.clone(), cx.entity().downgrade());
        let measure = canvas(
            move |b, window, cx| {
                let fit = raw_per_row(f32::from(b.size.width));
                if known.replace(fit) != fit {
                    let me = me.clone();
                    window.defer(cx, move |_, cx| {
                        me.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let shown = d.raw_shown_of(per);
        let body: Vec<AnyElement> = if shown.is_empty() {
            vec![if stands && !d.raw_at.is_empty() { words("Reading the bytes…", "raw reading") } else { words(RAW_HINT, "raw hint") }]
        } else {
            shown.into_iter().enumerate().map(|(n, row)| match row {
                RawRow::Note(text) => {
                    let seen = format!("raw note: {text}");
                    div().flex_none().pb_1p5().font_family(t.font_ui).text_color(c(t.ink_2)).line_height(relative(1.45)).debug_selector(move || seen).child(text).into_any_element()
                }
                RawRow::Bytes { address, cells, changed } => {
                    let seen = format!("raw row {address:#x}");
                    let text: String = cells.iter().map(|b| char_of(*b)).collect();
                    let cell = |(i, b): (usize, &Option<u8>)| {
                        let hot = changed.get(i).copied().unwrap_or(false);
                        let at = address.wrapping_add(i as u64);
                        let seen = format!("raw {} {at:#x}", if hot { "changed" } else if b.is_none() { "unreadable" } else { "byte" });
                        div().flex_none().w(px(RAW_CELL)).debug_selector(move || seen).text_color(c(if hot { t.changed_ink } else if b.is_none() { t.ink_3 } else { t.ink })).when(hot, |x| x.font_weight(FontWeight::SEMIBOLD)).child(b.map_or("??".to_string(), |b| format!("{b:02x}")))
                    };
                    let chars = format!("raw chars {address:#x}");
                    // As wide as its parts, so that a tab too narrow for it scrolls sideways to all of them.
                    div().id(("raw-row", n)).debug_selector(move || seen).role(Role::ListItem).aria_label(SharedString::from(format!("{address:#x}"))).flex().flex_none().items_center().gap(px(RAW_GAP)).h(px(18.)).w(px(raw_row_wide(per)))
                        .child(div().flex_none().w(px(RAW_ADDRESS)).text_color(c(t.ink_3)).child(format!("0x{address:012x}")))
                        .children(cells.iter().enumerate().map(cell))
                        .child(div().flex_none().pl(px(6.)).w(px(6. + RAW_CHAR * (per as f32 + 2.))).text_color(c(t.ink_2)).debug_selector(move || chars).child(format!("|{text}|")))
                        .into_any_element()
                }
            }).collect()
        };
        div().id("debug-raw").debug_selector(|| "debug-raw".into()).track_scroll(&d.raw_scroll).relative().flex().flex_col().flex_1().min_w_0().min_h_0().overflow_scroll().px(px(RAW_PAD)).pb_2().font_family(t.font_mono).text_size(px(12.)).child(measure).child(fields).children(body).into_any_element()
    }

    /// The machine code around the place where the program stands, under the lines of source it was made from: address,
    /// bytes, instruction and function. The instruction where it stands is marked and kept in sight.
    fn machine_code(&self, d: &Debugging, stands: bool) -> AnyElement {
        let t = &self.theme;
        let words = |text: &str, seen: &'static str| div().px_3().text_color(c(t.ink_3)).line_height(relative(1.5)).debug_selector(|| seen.to_string()).child(text.to_string()).into_any_element();
        let Some(m) = &d.machine else {
            return if stands { words("Reading the machine code…", "machine reading") } else { words(MACHINE_HINT, "machine hint") };
        };
        let rows = machine_rows(m).into_iter().enumerate().map(|(n, r)| match r {
            MachineRow::Note(text) => {
                let seen = format!("machine note: {text}");
                div().flex_none().pb_1p5().font_family(t.font_ui).text_color(c(t.ink_2)).line_height(relative(1.45)).debug_selector(move || seen).child(text).into_any_element()
            }
            MachineRow::Line { file, line, text } => {
                let seen = format!("machine line {file}:{line}");
                div().flex().flex_none().items_center().gap_2().h(px(22.)).pt_1().debug_selector(move || seen)
                    .when(line > 0, |x| x.child(div().flex_none().text_color(c(t.action_soft_ink)).child(format!("{file}:{line}"))))
                    .child(div().flex_1().min_w_0().truncate().text_color(c(if line > 0 { t.ink_2 } else { t.ink_3 })).child(text))
                    .into_any_element()
            }
            MachineRow::Instruction { address, bytes, text, function, here } => {
                let seen = format!("machine {} {address:#x}", if here { "pc" } else { "row" });
                div().id(("machine-row", n)).debug_selector(move || seen).role(Role::ListItem).aria_label(SharedString::from(format!("{address:#x} {text}"))).aria_selected(here)
                    .flex().flex_none().items_center().gap_2().h(px(18.)).px_1().rounded_sm().when(here, |x| x.bg(c(t.surface_selected)))
                    .child(div().flex_none().w(px(12.)).when(here, |x| x.child(icon("arrow-right", 12., c(t.action)))))
                    .child(div().flex_none().w(px(106.)).text_color(c(if here { t.ink } else { t.ink_3 })).child(format!("{address:#x}")))
                    // Most instructions have four bytes or fewer. The rest are cut here, and copied whole.
                    .child(div().flex_none().w(px(86.)).truncate().text_color(c(t.ink_3)).child(bytes))
                    // The instruction counts most, so it keeps room when the panel is narrow.
                    .child(div().flex_1().min_w(px(140.)).truncate().text_color(c(t.ink)).when(here, |x| x.font_weight(FontWeight::SEMIBOLD)).child(text))
                    .child(div().flex_none().max_w(px(130.)).truncate().text_color(c(t.ink_3)).child(function))
                    .into_any_element()
            }
        });
        div().id("debug-machine").debug_selector(|| "debug-machine".into()).track_scroll(&d.machine_scroll).flex().flex_col().flex_1().min_h_0().overflow_y_scroll().px_3().pb_2().font_family(t.font_mono).text_size(px(12.)).children(rows).into_any_element()
    }
}

/// Why it did not begin.
enum Trouble {
    Help(crate::linux::Help),
    Build(String, Box<quarter_cdev::build::BuildResult>),
    Words(String),
}

fn asked(f: &Path, v: &[Point]) -> Vec<Breakpoint> {
    let some = |s: &String| (!s.is_empty()).then(|| s.clone());
    v.iter().filter(|q| !q.off).map(|q| Breakpoint { path: f.into(), line: q.line as u32, condition: some(&q.when), log: some(&q.write) }).collect()
}

const WIDE: f32 = 178.;
const TITLE: f32 = 23.;
const ROW: f32 = 19.;

/// Where each box stands: variables in the first column, and what is pointed to one column further right each time.
/// With it the width and the height of the whole.
fn layout(nodes: &[Node]) -> (Vec<(f32, f32)>, f32, f32) {
    let mut col: Vec<usize> = nodes.iter().map(|n| usize::from(n.place == Area::Heap)).collect();
    // A list goes on to the right. Twelve steps are more than fit, and end a ring.
    for _ in 0..12 {
        for n in nodes {
            for to in n.fields.iter().filter_map(|f| f.points_to).filter(|to| *to != n.id) {
                // Only forward, so a pointer back does not push its own box away.
                if nodes.get(to).is_some_and(|x| x.place == Area::Heap) && to > n.id && col[to] <= col[n.id] {
                    col[to] = (col[n.id] + 1).min(12);
                }
            }
        }
    }
    let mut next = [12f32; 13];
    let mut out = vec![(0., 0.); nodes.len()];
    for n in nodes {
        let k = col[n.id];
        out[n.id] = (12. + k as f32 * (WIDE + 58.), next[k]);
        next[k] += TITLE + n.fields.len() as f32 * ROW + 16.;
    }
    (out, 24. + (col.iter().max().copied().unwrap_or(0) + 1) as f32 * (WIDE + 58.), next.iter().copied().fold(0., f32::max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_words() {
        assert_eq!(words("a \"two words\" 'it is' b\"c d\"e  "), ["a", "two words", "it is", "bc de"]);
        assert_eq!((words(""), words("\"\"")), (vec![], vec![String::new()]));
    }

    #[test]
    fn boxes_never_lie_on_each_other_and_lists_go_right() {
        let field = |to: Option<usize>| quarter_cdev::picture::Field { name: String::new(), value: String::new(), points_to: to, points_to_field: None, pointer: Pointer::Good, changed: false, spare: false };
        let node = |id, place, to: &[Option<usize>]| Node { id, title: String::new(), fields: to.iter().map(|t| field(*t)).collect(), place, address: None };
        // head -> 1 -> 2 -> back to 1, and a block that nothing leads to.
        let v = [node(0, Area::Stack, &[Some(1)]), node(1, Area::Heap, &[None, Some(2)]), node(2, Area::Heap, &[None, Some(1)]), node(3, Area::Heap, &[None]), node(4, Area::Stack, &[None, None])];
        let (at, wide, high) = layout(&v);
        assert!(at[0].0 < at[1].0 && at[1].0 < at[2].0 && at[4].0 == at[0].0 && at[4].1 > at[0].1);
        for a in &v {
            for b in v.iter().filter(|b| b.id > a.id) {
                let tall = |n: &Node| TITLE + n.fields.len() as f32 * ROW;
                let apart = (at[a.id].0 - at[b.id].0).abs() >= WIDE || at[a.id].1 + tall(a) <= at[b.id].1 || at[b.id].1 + tall(b) <= at[a.id].1;
                assert!(apart, "{} and {}", a.id, b.id);
            }
            assert!(at[a.id].0 + WIDE <= wide && at[a.id].1 < high);
        }
    }

    /// F10 goes to the menus and back while nothing is being debugged. From the start of a program on it is the debugger's.
    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn f10_goes_to_the_menus_until_a_program_is_debugged(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::{open, project};
        let dir = project("f10-menus");
        let (k, cx) = open(cx, &dir);
        let f10 = |cx: &mut gpui::VisualTestContext| {
            cx.simulate_keystrokes("f10");
            cx.run_until_parked();
            cx.update(|w, cx| k.read(cx).menus.read(cx).has_keyboard(w))
        };
        assert!(f10(cx), "to the menus");
        assert!(!f10(cx), "and back");
        k.update(cx, |k, cx| {
            k.project.as_mut().expect("a project").debug.starting = Some("Building");
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!f10(cx), "the debugger has it now");
        k.update(cx, |k, _| k.project.as_mut().expect("a project").debug.starting = None);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Rows 39, 41 and 43, driven in the window on a program that is a program of THIS computer, not on a chip: a small C program
    /// made and built here with gcc and make, and the real debugger (gdb 14 or newer, or lldb-dap) that Kernel finds. When any of
    /// them is missing the test says SKIPPED aloud and passes, and the rows are then NOT proven.
    /// The program, by hand (the numbers are lines of prog.c, counted from 1):
    ///   3 `int y = x * 2;`  4 `return y;`  8 `int b = twice(a);`  9 `int c = b + 1;`
    /// a is 5, so twice(5) makes y 10. Breakpoint on 8 stops there with a = 5. Step into stops on 3 in twice (x = 5) with two calls,
    /// twice above main. Step over stops on 4 with y = 10. A watch on y reads 10; "y = 99" makes it 99. Choosing the call main
    /// shows a = 5 and its line 8. Step out comes back to main on 8, and step over goes to 9 with b = 99, the value that was set.
    #[gpui::test]
    fn breakpoints_stepping_watches_and_calls_on_a_program_built_here(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let have = |p: &str| kernel::tools::which(p).is_some();
        if !(have("gcc") && have("make") && (have("gdb") || have("lldb-dap"))) {
            crate::rows4::aloud(&format!("SKIPPED: rows 39, 41 and 43 are NOT proven here: gcc {}, make {}, gdb {}, lldb-dap {}", have("gcc"), have("make"), have("gdb"), have("lldb-dap")));
            return;
        }
        let dir = project("debug-rows");
        std::fs::write(dir.join("prog.c"), "#include <stdio.h>\nint twice(int x) {\n    int y = x * 2;\n    return y;\n}\nint main(void) {\n    int a = 5;\n    int b = twice(a);\n    int c = b + 1;\n    printf(\"%d\\n\", c);\n    return 0;\n}\n").unwrap();
        std::fs::write(dir.join("Makefile"), "prog: prog.c\n\tgcc -g -O0 -o prog prog.c\n").unwrap();
        let (k, cx) = open(cx, &dir);
        click(cx, "file prog.c");
        let e = k.read_with(cx, |k, _| k.editor().cloned().expect("prog.c is open"));
        let wait = |cx: &mut gpui::VisualTestContext, what: &str, until: &dyn Fn(&Kernel) -> bool| {
            cx.executor().allow_parking();
            for _ in 0..600 {
                cx.run_until_parked();
                if k.read_with(cx, |k, _| until(k)) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let said = k.read_with(cx, |k, _| (k.notice.as_ref().map(|n| n.text.clone()), k.project.as_ref().and_then(|p| p.debug.said.clone())));
            panic!("never came: {what}; the window said {said:?}");
        };
        let stood = |k: &Kernel, line: usize, function: &str| k.project.as_ref().and_then(|p| p.debug.live.as_ref()).is_some_and(|l| l.stop.as_ref().is_some_and(|s| s.2 == line) && l.look.as_ref().is_some_and(|x| x.frames.first().is_some_and(|f| f.function == function && f.line as usize == line)));
        let value = |k: &Kernel, name: &str| k.project.as_ref().and_then(|p| p.debug.live.as_ref()?.look.as_ref()?.plain.get(name).cloned());
        let order = |k: &gpui::Entity<Kernel>, cx: &mut gpui::VisualTestContext, id: &str| {
            k.update_in(cx, |k, w, cx| k.debug_command(id, w, cx));
            cx.run_until_parked();
        };

        // Row 39: a breakpoint on line 8, then the program runs to it.
        k.update(cx, |k, cx| k.turn_dot(&e, 7, cx));
        order(&k, cx, "debug.start");
        wait(cx, "a stop on line 8", &|k| stood(k, 8, "main") && value(k, "a").as_deref() == Some("5"));
        // Into: line 3, in twice, with x = 5, and the call of main below it.
        order(&k, cx, "debug.into");
        wait(cx, "a stop on line 3 in twice", &|k| stood(k, 3, "twice") && value(k, "x").as_deref() == Some("5"));
        let calls = k.read_with(cx, |k, _| k.project.as_ref().and_then(|p| p.debug.live.as_ref()?.look.as_ref()).map(|x| x.frames.iter().map(|f| f.function.clone()).collect::<Vec<_>>()).unwrap_or_default());
        assert_eq!(&calls[..2], ["twice", "main"], "row 43: the calls");
        // Over: line 4, where y is 10.
        order(&k, cx, "debug.over");
        wait(cx, "a stop on line 4", &|k| stood(k, 4, "twice") && value(k, "y").as_deref() == Some("10"));
        // Row 41: a watch on y, then y set to 99 while the program stands.
        k.update(cx, |k, cx| k.watch("y".into(), cx));
        wait(cx, "the watch of y", &|k| k.project.as_ref().and_then(|p| p.debug.live.as_ref()?.look.as_ref()).is_some_and(|x| x.watches.iter().any(|w| w.0 == "y" && w.1.as_ref().is_ok_and(|v| v.value == "10"))));
        k.update(cx, |k, cx| k.watch("y = 99".into(), cx));
        wait(cx, "y set to 99", &|k| k.project.as_ref().and_then(|p| p.debug.live.as_ref()?.look.as_ref()).is_some_and(|x| x.watches.iter().any(|w| w.0 == "y" && w.1.as_ref().is_ok_and(|v| v.value == "99"))) && value(k, "y").as_deref() == Some("99"));
        // Row 43: choose the call main: its own values (a = 5) and its line (8, where it called twice), the file open at it.
        k.update_in(cx, |k, w, cx| {
            k.look(Some(1), None, cx);
            k.open_file_at(&dir.join("prog.c"), Some(8), 1, w, cx);
        });
        wait(cx, "the call main chosen", &|k| k.project.as_ref().and_then(|p| p.debug.live.as_ref()?.look.as_ref()).is_some_and(|x| x.frame == 1 && x.frames[1].function == "main" && x.frames[1].line == 8 && x.plain.get("a").map(String::as_str) == Some("5")));
        assert_eq!(e.read_with(cx, |e, _| e.cursor().line), 7, "the cursor is on line 8");
        k.update(cx, |k, cx| k.look(Some(0), None, cx));
        // Out: back in main on line 8. Over: line 9, with b = 99.
        order(&k, cx, "debug.out");
        wait(cx, "back in main", &|k| stood(k, 8, "main"));
        order(&k, cx, "debug.over");
        wait(cx, "a stop on line 9 with b = 99", &|k| stood(k, 9, "main") && value(k, "b").as_deref() == Some("99"));
        order(&k, cx, "debug.stop");
        crate::rows4::aloud("RAN rows 39, 41 and 43 with a real debugger on a program of this computer (not a chip)");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    const COPY: &str = if cfg!(target_os = "macos") { "cmd-shift-c" } else { "ctrl-shift-c" };

    /// Job 47, in the window, from instructions made here, so no debugger is needed: the tab Machine code draws a row for each
    /// instruction under a heading for each line of source, with its text. It marks the instruction where the program stands
    /// and keeps it in sight, says so in words when the code has no source and when the debugger cannot read machine code, and
    /// Ctrl+Shift+C copies what it shows. With the tab in front a step is one instruction, and the buttons say so.
    #[gpui::test]
    fn the_machine_code_tab_draws_marks_and_copies_what_it_shows(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        use quarter_cdev::debug::{Instruction, NO_SOURCE};
        let dir = project("debug-machine-rows");
        let src = dir.join("prog.c");
        std::fs::write(&src, "int main(void) {\n    int a = 5;\n    int b = a * 3 + 1;\n    return b;\n}\n").unwrap();
        let (k, cx) = open(cx, &dir);
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        let one = |address: u64, bytes: &[u8], text: &str, line: u32| Instruction { address, bytes: bytes.to_vec(), text: text.into(), symbol: format!("main+{}", address - 0x1000), path: src.clone(), line, unreadable: false };
        // Line 2 is long, so that the instruction where it stands, the second one of line 3, is far below the top.
        let mut list: Vec<Instruction> = (0..30).map(|n| one(0x1000 + 7 * n, &[0xc7, 0x45, 0xfc, 0x05, 0, 0, 0], "movl   $0x5,-0x4(%rbp)", 2)).collect();
        list.extend([one(0x10d2, &[0x8b, 0x45, 0xfc], "mov    -0x4(%rbp),%eax", 3), one(0x10d5, &[0x6b, 0xc0, 0x03], "imul   $0x3,%eax,%eax", 3), one(0x10d8, &[0x83, 0xc0, 0x01], "add    $0x1,%eax", 3), one(0x10db, &[0x5d], "pop    %rbp", 4), one(0x10dc, &[0xc3], "ret", 4)]);
        let show = |cx: &mut gpui::VisualTestContext, m: Option<Machine>| {
            k.update(cx, |k, cx| {
                let p = k.project.as_mut().expect("a project");
                p.debug.side = Side::Machine;
                match m {
                    Some(m) => p.debug.show_machine(m),
                    None => p.debug.machine = None,
                }
                k.below = Some(Below::Debug);
                cx.notify();
            });
            cx.run_until_parked();
        };
        let copied = |cx: &mut gpui::VisualTestContext| {
            cx.simulate_keystrokes(COPY);
            cx.run_until_parked();
            cx.read_from_clipboard().and_then(|i| i.text())
        };
        let m = Machine::new(0x10d5, Ok(Disassembly { instructions: list.clone(), at: Some(31), no_before: None }));
        show(cx, Some(m.clone()));
        assert!(drawn(cx, "debug tab Machine code"));
        for i in &list {
            let name = format!("machine {} {:#x}", if i.address == 0x10d5 { "pc" } else { "row" }, i.address);
            assert!(drawn(cx, &name), "{name} is not drawn");
        }
        for line in 2..=4 {
            assert!(drawn(cx, &format!("machine line prog.c:{line}")), "the heading of line {line}");
        }
        let rows = machine_rows(&m);
        assert_eq!(rows.iter().filter(|r| matches!(r, MachineRow::Line { .. })).count(), 3, "a heading for each line, not for each instruction");
        assert!(rows.contains(&MachineRow::Line { file: "prog.c".into(), line: 3, text: "int b = a * 3 + 1;".into() }), "{rows:#?}");
        // In sight: inside the list, which was moved so far that its first rows are above it.
        let (all, pc) = (cx.debug_bounds("debug-machine").expect("the list"), cx.debug_bounds("machine pc 0x10d5").expect("the row"));
        assert!(pc.top() >= all.top() && pc.bottom() <= all.bottom(), "{pc:?} is not inside {all:?}");
        assert!(cx.debug_bounds("machine row 0x1000").is_some_and(|b| b.bottom() <= all.top()), "the list did not move");
        // As text, what is drawn.
        let text = machine_text(&rows);
        assert!(text.lines().any(|l| l == "prog.c:3  int b = a * 3 + 1;"), "{text}");
        let marked: Vec<&str> = text.lines().filter(|l| l.starts_with("=> ")).collect();
        assert!(marked.len() == 1 && marked[0].starts_with("=> 0x10d5  6b c0 03") && marked[0].contains("imul   $0x3,%eax,%eax") && marked[0].ends_with("main+213"), "{text}");
        assert_eq!(copied(cx).as_deref(), Some(text.as_str()), "Ctrl+Shift+C copies what the tab shows");
        // Code without source shows its instructions alone, and says why.
        let bare = Instruction { address: 0x7000, bytes: vec![0x90], text: "nop".into(), ..Instruction::default() };
        show(cx, Some(Machine::new(0x7000, Ok(Disassembly { instructions: vec![bare], at: Some(0), no_before: None }))));
        assert!(drawn(cx, &format!("machine note: {NO_SOURCE}")) && drawn(cx, "machine pc 0x7000") && !drawn(cx, "machine line prog.c:3"));
        // A debugger that cannot read machine code, and an address where nothing can be read, are said in words.
        for why in ["This debugger cannot read machine code.", "Nothing can be read at 0x0, so there is no machine code to show."] {
            show(cx, Some(Machine::new(0, Err(why.into()))));
            assert!(drawn(cx, &format!("machine note: {why}")), "{why}");
            assert_eq!(copied(cx), Some(format!("{why}\n")));
        }
        show(cx, None);
        assert!(drawn(cx, "machine hint"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Job 47, review points 1 and 5: Step over and Step into go one instruction only while the tab Machine code is in sight and
    /// the debugger can do it. Otherwise they step a line, and their buttons say so. Out stays out. The commands for one
    /// instruction always ask for one, and a debugger that cannot do it refuses in words.
    #[test]
    fn steps_go_one_instruction_only_with_the_tab_in_sight_and_a_debugger_that_can() {
        assert!(by_instruction(Side::Machine, Some(Below::Debug), true));
        for (side, below, can) in [(Side::Machine, Some(Below::Problems), true), (Side::Machine, Some(Below::Term(0)), true), (Side::Machine, None, true), (Side::Machine, Some(Below::Debug), false), (Side::Output, Some(Below::Debug), true), (Side::Memory, Some(Below::Debug), true)] {
            assert!(!by_instruction(side, below, can), "{side:?} {below:?} {can}");
        }
        assert_eq!([step_for("debug.over", true), step_for("debug.into", true), step_for("debug.out", true)], [Some(Step::OverInstruction), Some(Step::IntoInstruction), Some(Step::Out)]);
        assert_eq!([step_for("debug.over", false), step_for("debug.into", false), step_for("debug.out", false)], [Some(Step::Over), Some(Step::Into), Some(Step::Out)]);
        assert_eq!([step_for("debug.over-instruction", false), step_for("debug.into-instruction", false)], [Some(Step::OverInstruction), Some(Step::IntoInstruction)]);
        assert_eq!([step_tip("debug.over", true), step_tip("debug.into", true), step_tip("debug.over", false), step_tip("debug.into", false)], ["Step over one instruction", "Step into one instruction", "Step over", "Step into"]);
    }

    /// Job 47, review points 3 and 5, in the window, from instructions made here: the tab says in words when the instructions
    /// before the program counter are not shown, and, once, when the debugger steps whole lines only.
    #[gpui::test]
    fn the_tab_says_when_steps_are_whole_lines_and_when_the_code_before_is_not_shown(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        use quarter_cdev::debug::{BEFORE_UNKNOWN, Instruction};
        let dir = project("debug-machine-words");
        let (k, cx) = open(cx, &dir);
        let bare = Instruction { address: 0x7000, bytes: vec![0x90], text: "nop".into(), ..Instruction::default() };
        let got = Disassembly { instructions: vec![bare.clone(), Instruction { address: 0x7001, ..bare }], at: Some(0), no_before: Some(BEFORE_UNKNOWN) };
        let m = Machine { lines_only: true, ..Machine::new(0x7000, Ok(got)) };
        k.update(cx, |k, cx| {
            let p = k.project.as_mut().expect("a project");
            p.debug.side = Side::Machine;
            p.debug.show_machine(m.clone());
            k.below = Some(Below::Debug);
            cx.notify();
        });
        cx.run_until_parked();
        for words in [BEFORE_UNKNOWN, LINES_ONLY] {
            assert!(drawn(cx, &format!("machine note: {words}")), "{words}");
        }
        assert_eq!(machine_rows(&m).iter().filter(|r| **r == MachineRow::Note(LINES_ONLY.into())).count(), 1, "said once");
        // Also where the debugger cannot read machine code at all, since F10 steps a line there too.
        let cannot = Machine { lines_only: true, ..Machine::new(0, Err("This debugger cannot read machine code.".into())) };
        assert!(machine_rows(&cannot).contains(&MachineRow::Note(LINES_ONLY.into())));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The program of the tests in the window that run gdb: line 8 calls twice.
    const PROG: &str = "#include <stdio.h>\nint twice(int x) {\n    int y = x * 2;\n    return y;\n}\nint main(void) {\n    int a = 5;\n    int b = twice(a);\n    int c = b + 1;\n    printf(\"%d\\n\", c);\n    return 0;\n}\n";

    fn wait_for(k: &Entity<Kernel>, cx: &mut gpui::VisualTestContext, what: &str, until: &dyn Fn(&Kernel) -> bool) {
        cx.executor().allow_parking();
        for _ in 0..600 {
            cx.run_until_parked();
            if k.read_with(cx, |k, _| until(k)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let said = k.read_with(cx, |k, _| (k.notice.as_ref().map(|n| n.text.clone()), k.project.as_ref().map(|p| (p.debug.said.clone(), p.debug.machine.clone()))));
        panic!("never came: {what}; the window said {said:?}");
    }

    fn stands(k: &Kernel) -> bool {
        k.project.as_ref().and_then(|p| p.debug.live.as_ref()).is_some_and(|l| l.stop.is_some())
    }

    /// The innermost call, as the window last read it.
    fn top(k: &Kernel) -> Option<StackFrame> {
        k.project.as_ref().and_then(|p| p.debug.live.as_ref()?.look.as_ref()?.frames.first().cloned())
    }

    /// The instruction that the tab Machine code marks.
    fn here(k: &Kernel) -> Option<quarter_cdev::debug::Instruction> {
        let m = k.project.as_ref()?.debug.machine.as_ref()?;
        m.got.as_ref().ok()?.instructions.iter().find(|i| i.address == m.pc).cloned()
    }

    fn press(cx: &mut gpui::VisualTestContext, key: &str) {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
    }

    /// PROG built here with gcc and make, under the real gdb, stopped on line 8, with the tab Machine code in front and its
    /// machine code read. None, said aloud, where gcc, make or gdb is missing: then the test is NOT proven here.
    fn machine_session<'a>(cx: &'a mut gpui::TestAppContext, tag: &str) -> Option<(Entity<Kernel>, &'a mut gpui::VisualTestContext, PathBuf)> {
        use crate::filejobs::hands::*;
        let have = |p: &str| kernel::tools::which(p).is_some();
        if !(have("gcc") && have("make") && have("gdb")) {
            crate::rows4::aloud(&format!("SKIPPED: job 47 is NOT proven in the window here: gcc {}, make {}, gdb {}", have("gcc"), have("make"), have("gdb")));
            return None;
        }
        let dir = project(tag);
        std::fs::write(dir.join("prog.c"), PROG).unwrap();
        std::fs::write(dir.join("Makefile"), "prog: prog.c\n\tgcc -g -O0 -o prog prog.c\n").unwrap();
        let (k, cx) = open(cx, &dir);
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        click(cx, "file prog.c");
        let e = k.read_with(cx, |k, _| k.editor().cloned().expect("prog.c is open"));
        k.update(cx, |k, cx| k.turn_dot(&e, 7, cx));
        k.update_in(cx, |k, w, cx| k.debug_command("debug.start", w, cx));
        wait_for(&k, cx, "a stop on line 8", &|k| stands(k) && top(k).is_some_and(|f| f.line == 8 && f.function == "main"));
        click(cx, "debug tab Machine code");
        wait_for(&k, cx, "the machine code where it stands", &|k| here(k).is_some_and(|i| Some(i.address) == top(k).and_then(|f| f.instruction_pointer)));
        Some((k, cx, dir))
    }

    /// Job 47, review point 1: the tab Machine code counts only while it can be seen. Picked, with Problems in front of it and
    /// then with the panel below closed, F10 steps a whole line, as without the tab. Real gdb, on PROG.
    #[gpui::test]
    fn the_machine_code_tab_out_of_sight_leaves_f10_a_step_of_a_line(cx: &mut gpui::TestAppContext) {
        let Some((k, cx, dir)) = machine_session(cx, "debug-machine-hidden") else { return };
        let place = |k: &Kernel| top(k).map(|f| (f.line, f.instruction_pointer));
        let one = |k: &Kernel| k.project.as_ref().and_then(|p| p.debug.live.as_ref()).is_some_and(|l| l.one_instruction);
        k.update_in(cx, |k, w, cx| k.run_command("view.problems", w, cx));
        assert!(k.read_with(cx, |k, _| k.below == Some(Below::Problems) && k.project.as_ref().is_some_and(|p| p.debug.side == Side::Machine)), "the tab stays picked behind Problems");
        let was = k.read_with(cx, |k, _| place(k));
        press(cx, "f10");
        wait_for(&k, cx, "a stop after F10", &|k| stands(k) && place(k) != was);
        assert_eq!(k.read_with(cx, |k, _| (top(k).map(|f| f.line), one(k))), (Some(9), false), "behind Problems F10 steps a line");
        k.update(cx, |k, cx| {
            k.below = None;
            cx.notify();
        });
        let was = k.read_with(cx, |k, _| place(k));
        press(cx, "f10");
        wait_for(&k, cx, "a stop after F10", &|k| stands(k) && place(k) != was);
        assert_eq!(k.read_with(cx, |k, _| (top(k).map(|f| f.line), one(k))), (Some(10), false), "with the panel closed F10 steps a line");
        k.update_in(cx, |k, w, cx| k.debug_command("debug.stop", w, cx));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Job 47, review point 2: an answer to an earlier stop that comes late is not shown, also when that stop was on the same
    /// line, as two steps of one instruction are. The answer of the first step is handed in again after the second, as a slow
    /// look would bring it. Real gdb, on PROG.
    #[gpui::test]
    fn a_late_answer_of_an_earlier_stop_on_the_same_line_is_not_shown(cx: &mut gpui::TestAppContext) {
        let Some((k, cx, dir)) = machine_session(cx, "debug-machine-late") else { return };
        let step = |cx: &mut gpui::VisualTestContext| {
            let now = k.read_with(cx, |k, _| here(k)).expect("the instruction where it stands");
            let next = now.address + now.bytes.len() as u64;
            press(cx, "f10");
            wait_for(&k, cx, "one instruction further, on line 8", &|k| stands(k) && top(k).is_some_and(|f| f.line == 8 && f.instruction_pointer == Some(next)) && here(k).is_some_and(|i| i.address == next));
            next
        };
        let first = step(cx);
        let (mark, look, machine) = k.read_with(cx, |k, _| {
            let d = &k.project.as_ref().expect("a project").debug;
            (k.stop_mark().expect("it stands"), d.live.as_ref().and_then(|l| l.look.clone()).expect("a look"), d.machine.clone().expect("machine code"))
        });
        let second = step(cx);
        k.update(cx, |k, cx| _ = k.took(mark, Seen { look, picture: None, machine: Some(machine), registers: None, raw: None, raw_call: None }, cx));
        cx.run_until_parked();
        let shown = k.read_with(cx, |k, _| (here(k).map(|i| i.address), top(k).and_then(|f| f.instruction_pointer)));
        assert_eq!(shown, (Some(second), Some(second)), "the late answer of the stop at {first:#x} was taken for the one at {second:#x}");
        k.update_in(cx, |k, w, cx| k.debug_command("debug.stop", w, cx));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Job 47, driven in the window on a program built here with gcc and make, under the real gdb. lldb-dap is not tried. When
    /// one of them is missing the test says SKIPPED aloud and passes, and the job is then NOT proven.
    /// The program is PROG. Stopped on line 8, the tab Machine code shows the instruction where it stands, marked, with main's
    /// name and the line above it. F10 with the tab in front goes one instruction: the program counter moves by the length of
    /// that instruction, the line stays, and the buttons and the line at the top say "one instruction". F10 again up to the
    /// call, then F11 lands on the first instruction of twice, which Ctrl+Shift+C copies. From another tab the command "Debug:
    /// step over one instruction" goes exactly one instruction too, and brings the tab Machine code in front.
    #[gpui::test]
    fn machine_code_and_steps_of_one_instruction_on_a_program_built_here(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let Some((k, cx, dir)) = machine_session(cx, "debug-machine") else { return };
        let first = k.read_with(cx, |k, _| here(k)).unwrap();
        assert!(first.symbol.starts_with("main+") && first.line == 8 && !first.bytes.is_empty(), "{first:?}");
        assert!(drawn(cx, &format!("machine pc {:#x}", first.address)) && drawn(cx, "machine line prog.c:8"));
        assert!(drawn(cx, "debug.over: Step over one instruction") && drawn(cx, "debug.into: Step into one instruction"));
        // F10: one instruction, on the same line.
        press(cx, "f10");
        let next = first.address + first.bytes.len() as u64;
        wait_for(&k, cx, "one instruction further", &|k| stands(k) && top(k).is_some_and(|f| f.instruction_pointer == Some(next) && f.line == 8) && here(k).is_some_and(|i| i.address == next));
        assert!(drawn(cx, "debug says: prog stands at prog.c, line 8: after one instruction"));
        // F10 up to the call, then F11 into it.
        let mut call = None;
        for _ in 0..6 {
            let now = k.read_with(cx, |k, _| here(k)).unwrap();
            if now.text.starts_with("call") {
                call = Some(now);
                break;
            }
            let after = now.address + now.bytes.len() as u64;
            press(cx, "f10");
            wait_for(&k, cx, "the next instruction", &|k| stands(k) && here(k).is_some_and(|i| i.address == after));
        }
        let call = call.expect("a call on line 8");
        let target = call.text.split_whitespace().nth(1).and_then(|t| u64::from_str_radix(t.trim_start_matches("0x"), 16).ok()).expect("the call names where it goes");
        press(cx, "f11");
        wait_for(&k, cx, "the first instruction of twice", &|k| stands(k) && top(k).is_some_and(|f| f.function == "twice" && f.instruction_pointer == Some(target)) && here(k).is_some_and(|i| i.address == target && i.symbol == "twice"));
        press(cx, COPY);
        let copied = cx.read_from_clipboard().and_then(|i| i.text()).unwrap_or_default();
        assert!(copied.lines().any(|l| l.starts_with(&format!("=> {target:#x}")) && l.ends_with("twice")), "{copied}");
        // Out by its line, then the command of the palette from another tab.
        k.update_in(cx, |k, w, cx| k.debug_command("debug.out", w, cx));
        wait_for(&k, cx, "back in main, with its machine code", &|k| stands(k) && top(k).is_some_and(|f| f.function == "main") && here(k).is_some_and(|i| Some(i.address) == top(k).and_then(|f| f.instruction_pointer)));
        let back = k.read_with(cx, |k, _| here(k)).unwrap();
        assert_eq!(back.address, call.address + call.bytes.len() as u64, "back right after the call");
        click(cx, "debug tab What it writes");
        k.update_in(cx, |k, w, cx| k.run_command("debug.over-instruction", w, cx));
        let after = back.address + back.bytes.len() as u64;
        wait_for(&k, cx, "exactly one instruction by the command, in the tab Machine code", &|k| k.project.as_ref().is_some_and(|p| p.debug.side == Side::Machine) && stands(k) && top(k).is_some_and(|f| f.instruction_pointer == Some(after)) && here(k).is_some_and(|i| i.address == after));
        k.update_in(cx, |k, w, cx| k.debug_command("debug.stop", w, cx));
        crate::rows4::aloud("RAN job 47 in the window with gdb on a program of this computer (not a chip)");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The bytes that both tests of jobs 44 and 46 look for: `pattern` in bytes.c, which `buf` copies, written out here by hand
    /// from its source.
    const PATTERN: [u8; 16] = [0xde, 0xad, 0xbe, 0xef, b'H', b'i', b'!', 0x00, 0x01, 0x7f, 0x80, 0xff, 0x20, 0x41, 0x7e, 0x0a];

    /// Jobs 44 and 46, in the window, from registers and bytes made here, so no debugger is needed. The tab Registers draws a
    /// row for each register with its value in hex and what it says beyond that, marks those that changed, and names the
    /// program counter, the stack pointer and the flags. The tab Raw memory draws 16 bytes to a row, marks those that cannot be
    /// read and those that changed since the stop before, also when read again at the same stop, and says in words what is
    /// wrong with a length. Ctrl+Shift+C copies what each tab shows.
    #[gpui::test]
    fn the_registers_and_raw_memory_tabs_draw_mark_and_copy_what_they_show(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        use quarter_cdev::debug::{Register, Registers};
        let dir = project("debug-regs-raw");
        let (k, cx) = open(cx, &dir);
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        let reg = |name: &str, value: &str, number: Option<u64>, changed: bool| Register { name: name.into(), value: value.into(), number, changed };
        let list = vec![reg("rax", "15", Some(15), true), reg("rbx", "0", Some(0), false), reg("rsp", "0x7fffffffe3c0", Some(0x7fff_ffff_e3c0), false), reg("rip", "0x555555555171 <main+40>", Some(0x5555_5555_5171), true), reg("eflags", "[ PF IF ]", Some(0x206), false)];
        let regs = Regs { of: "main".into(), innermost: true, got: Ok(Registers { list, held: true }) };
        let set = |cx: &mut gpui::VisualTestContext, side: Side, f: &dyn Fn(&mut Debugging)| {
            k.update(cx, |k, cx| {
                let p = k.project.as_mut().expect("a project");
                p.debug.side = side;
                f(&mut p.debug);
                k.below = Some(Below::Debug);
                cx.notify();
            });
            cx.run_until_parked();
        };
        let copied = |cx: &mut gpui::VisualTestContext| {
            cx.simulate_keystrokes(COPY);
            cx.run_until_parked();
            cx.read_from_clipboard().and_then(|i| i.text())
        };
        set(cx, Side::Registers, &|_| {});
        assert!(drawn(cx, "debug tab Registers") && drawn(cx, "debug tab Raw memory") && drawn(cx, "registers hint"));
        set(cx, Side::Raw, &|_| {});
        assert!(drawn(cx, "raw hint") && drawn(cx, "raw where") && drawn(cx, "raw length"));

        // Registers.
        set(cx, Side::Registers, &|d| d.registers = Some(regs.clone()));
        for name in ["register changed rax", "register rbx", "register rsp", "register changed rip", "register eflags"] {
            assert!(drawn(cx, name), "{name} is not drawn");
        }
        let rows = register_rows(&regs);
        let row = |name: &str, hex: &str, value: &str, role: &'static str, changed: bool| RegRow::Register { name: name.into(), hex: hex.into(), value: value.into(), role, changed };
        assert_eq!(rows[1..], [row("rax", "0xf", "15", "", true), row("rbx", "0x0", "0", "", false), row("rsp", "0x7fffffffe3c0", "", "stack pointer", false), row("rip", "0x555555555171", "<main+40>", "program counter", true), row("eflags", "0x206", "[ PF IF ]", "flags", false)]);
        let text = register_text(&rows);
        assert!(text.starts_with("The registers of main, the innermost call, where the program stands. A * marks a value that changed since the last stop.\n"), "{text}");
        let line = |name: &str| text.lines().skip(1).find(|l| l[2..].split_whitespace().next() == Some(name)).unwrap_or_else(|| panic!("{name}: {text}")).to_string();
        assert!(line("rax").starts_with("* rax") && line("rax").split_whitespace().collect::<Vec<_>>() == ["*", "rax", "0xf", "15"], "{text}");
        assert!(line("rbx").starts_with("  rbx"), "{text}");
        assert_eq!(line("rip").split_whitespace().collect::<Vec<_>>(), ["*", "rip", "0x555555555171", "<main+40>", "program", "counter"], "{text}");
        assert!(line("rsp").ends_with("stack pointer") && line("eflags").ends_with("[ PF IF ]  flags"), "{text}");
        assert_eq!(copied(cx).as_deref(), Some(text.as_str()), "Ctrl+Shift+C copies what the tab shows");
        let outer = Regs { innermost: false, ..regs.clone() };
        // A call does not keep every register for the one that called it, so not all of them are as they were then.
        let said = register_rows(&outer);
        assert!(matches!(&said[0], RegRow::Note(n) if n == "The registers of main, a call further out. The program counter, the stack pointer and the registers that each call must keep are as they were when main made its call. The others may still hold what the calls inside it put there. A * marks a value that changed since the last stop."), "{:?}", said[0]);
        set(cx, Side::Registers, &|d| d.registers = Some(Regs { of: "main".into(), innermost: true, got: Err("This debugger gives no registers.".into()) }));
        assert!(drawn(cx, "registers note: This debugger gives no registers."));
        assert_eq!(copied(cx).as_deref(), Some("This debugger gives no registers.\n"));

        // Raw memory: 20 bytes, the last two unreadable. At the second stop bytes 2 and 17 changed.
        let at = 0x7ffd_1000u64;
        let mut first: Vec<Option<u8>> = PATTERN.map(Some).to_vec();
        first.extend([Some(0x45), Some(0x44), None, None]);
        let mut second = first.clone();
        (second[2], second[17]) = (Some(0x42), Some(0x00));
        let (one, two) = (Memory { address: at, bytes: first, wanted: 20 }, Memory { address: at, bytes: second, wanted: 20 });
        set(cx, Side::Raw, &|d| {
            d.raw_call = Some("main".into());
            d.take_raw(1, Ok(one.clone()));
            d.take_raw(2, Ok(two.clone()));
            // Read again at the same stop, it is still held against the first.
            d.take_raw(2, Ok(two.clone()));
        });
        let marked: Vec<usize> = k.read_with(cx, |k, _| k.project.as_ref().unwrap().debug.raw.as_ref().unwrap().changed.iter().enumerate().filter(|x| *x.1).map(|x| x.0).collect());
        assert_eq!(marked, [2, 17]);
        for name in ["raw row 0x7ffd1000", "raw row 0x7ffd1010", "raw changed 0x7ffd1002", "raw changed 0x7ffd1011", "raw byte 0x7ffd1000", "raw byte 0x7ffd1003", "raw unreadable 0x7ffd1012", "raw unreadable 0x7ffd1013", "raw note: 2 of these bytes cannot be read: the program has no memory there. They are marked ??."] {
            assert!(drawn(cx, name), "{name} is not drawn");
        }
        let want = format!("2 of these bytes cannot be read: the program has no memory there. They are marked ??.\n0x00007ffd1000: de ad 42 ef 48 69 21 00 01 7f 80 ff 20 41 7e 0a |..B.Hi!..... A~.| *\n0x00007ffd1010: {:<47} |E.  | *\nChanged since the last stop: 0x7ffd1002, 0x7ffd1011.\n", "45 00 ?? ??");
        assert_eq!(raw_text(&raw_rows(k.read_with(cx, |k, _| k.project.as_ref().unwrap().debug.raw.clone()).as_ref().unwrap())), want);
        assert_eq!(copied(cx), Some(format!("Names such as &buf and $sp are read in main, the call that is shown.\n{want}")), "the tab says in which call it reads");
        // A length that is no number of bytes is said in words, above what was read.
        k.update(cx, |k, cx| {
            let d = &k.project.as_ref().unwrap().debug;
            let (w, l) = (d.raw_where.clone().unwrap(), d.raw_length.clone().unwrap());
            w.update(cx, |i, cx| i.set("&buf", cx));
            l.update(cx, |i, cx| i.set("4 KB", cx));
            k.read_raw(cx);
        });
        cx.run_until_parked();
        let words = "4 KB is not a number of bytes. Give one such as 256 or 0x100.";
        assert!(drawn(cx, &format!("raw note: {words}")));
        assert!(copied(cx).is_some_and(|t| t.starts_with(&format!("{words}\n"))));

        assert_eq!(length_of(""), Ok(RAW_LENGTH));
        assert_eq!([length_of("256"), length_of(" 16 "), length_of("0x100"), length_of("0X10")], [Ok(256), Ok(16), Ok(256), Ok(16)]);
        assert_eq!(length_of("99999999999999999999999999"), Ok(usize::MAX), "a huge length is the most, and the debugger cuts it");
        assert_eq!(length_of("0"), Err("A length of 0 shows no bytes. Give one such as 256.".into()));
        for bad in ["1k", "-5", "2.5", "4 KB", "0x", "ff", "16 bytes", "1e3"] {
            assert_eq!(length_of(bad), Err(format!("{bad} is not a number of bytes. Give one such as 256 or 0x100.")), "{bad}");
        }
        // Bytes are held against the same address, also when the two readings begin apart.
        let m = |address: u64, bytes: &[Option<u8>]| Memory { address, bytes: bytes.to_vec(), wanted: bytes.len() };
        assert_eq!(changed_bytes(&m(0x1000, &[Some(1), Some(2), Some(3), Some(4)]), &m(0x1002, &[Some(3), Some(9), Some(5)])), [false, true, false]);
        assert_eq!(changed_bytes(&m(0x1002, &[Some(3), None]), &m(0x1000, &[Some(7), Some(7), Some(4), Some(4)])), [false, false, true, false]);
        assert_eq!(changed_bytes(&m(u64::MAX, &[Some(1)]), &m(0, &[Some(2)])), [false]);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// bytes.c of quarter-cdev's tests: `buf` holds PATTERN, a page is given back right after `edge`, and the line of the
    /// registers computes r = a * 3.
    const BYTES: &str = include_str!("../../../crates/cdev/tests/c/bytes.c");

    /// Jobs 44 and 46, driven in the window on a program built here with gcc and make, under the real gdb. lldb-dap is not
    /// tried. When one of them is missing the test says SKIPPED aloud and passes, and the jobs are then NOT proven.
    /// Stopped on the line of the registers, the tab Registers shows them: the program counter is where the call stands and
    /// the instruction that the tab Machine code marks, the stack pointer is $sp. F10 there steps a line: with no arguments a
    /// is 5, so eax holds 15, and rax and rip are marked. The tab Raw memory shows the 16 bytes of &buf as its source has them.
    /// F10 sets buf[2] to 0x42, and only that byte is marked. Address 0, a double, an expression that would set r, and a
    /// length beyond reason give words, and r was not set: the program prints 15 66. Ctrl+Shift+C copies both tabs.
    #[gpui::test]
    fn registers_and_raw_memory_on_a_program_built_here(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let have = |p: &str| kernel::tools::which(p).is_some();
        let x86_linux = cfg!(target_os = "linux") && cfg!(target_arch = "x86_64");
        if !(x86_linux && have("gcc") && have("make") && have("gdb")) {
            crate::rows4::aloud(&format!("SKIPPED: jobs 44 and 46 are NOT proven in the window here: Linux on x86-64 {x86_linux}, gcc {}, make {}, gdb {}", have("gcc"), have("make"), have("gdb")));
            return;
        }
        let dir = project("debug-regs-raw-gdb");
        std::fs::write(dir.join("prog.c"), BYTES).unwrap();
        std::fs::write(dir.join("Makefile"), "prog: prog.c\n\tgcc -g -O0 -o prog prog.c\n").unwrap();
        let (k, cx) = open(cx, &dir);
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        click(cx, "file prog.c");
        let e = k.read_with(cx, |k, _| k.editor().cloned().expect("prog.c is open"));
        let line = |text: &str| BYTES.lines().position(|l| l.contains(text)).expect(text) as u32 + 1;
        k.update(cx, |k, cx| k.turn_dot(&e, line("/* registers */") as usize - 1, cx));
        k.update_in(cx, |k, w, cx| k.debug_command("debug.start", w, cx));
        wait_for(&k, cx, "a stop on the line of the registers", &|k| stands(k) && top(k).is_some_and(|f| f.line == line("/* registers */")));
        // With the tab Registers not open, a stop does not read the registers: that costs a person who never opens it nothing.
        let looked = |k: &Kernel| k.project.as_ref().is_some_and(|p| p.debug.live.as_ref().is_some_and(|l| l.look.is_some()));
        wait_for(&k, cx, "the values of the stop", &looked);
        assert!(k.read_with(cx, |k, _| k.project.as_ref().unwrap().debug.registers.is_none()), "the registers were read with the tab Registers closed");
        click(cx, "debug tab Registers");
        let regs = |k: &Kernel| k.project.as_ref()?.debug.registers.as_ref()?.got.clone().ok();
        let pc_of = |r: &quarter_cdev::debug::Registers| r.pc().and_then(|p| p.number);
        let read_here = |k: &Kernel| regs(k).is_some_and(|r| pc_of(&r).is_some() && pc_of(&r) == top(k).and_then(|f| f.instruction_pointer));
        wait_for(&k, cx, "the registers where it stands", &read_here);
        let before = k.read_with(cx, |k, _| regs(k)).unwrap();
        let (debugger, frame) = k.read_with(cx, |k, _| (k.project.as_ref().unwrap().debug.live.as_ref().unwrap().debugger().unwrap(), top(k).unwrap().id));
        assert_eq!(before.sp().and_then(|r| r.number), debugger.evaluate("$sp", frame).unwrap().points_to, "the stack pointer is $sp");
        assert!(drawn(cx, "register rax") && drawn(cx, "register rip") && drawn(cx, "registers note: The registers of main, the innermost call, where the program stands. Nothing is marked: these registers were not read at the stop before, so what changed is not known."));
        click(cx, "debug tab Machine code");
        wait_for(&k, cx, "the machine code where it stands", &|k| here(k).is_some());
        let marked = k.read_with(cx, |k, _| here(k).map(|i| i.address));
        assert_eq!(marked, pc_of(&before), "the program counter is the instruction that the tab Machine code marks");

        // F10 from the tab Registers steps a line.
        click(cx, "debug tab Registers");
        press(cx, "f10");
        wait_for(&k, cx, "a stop on the line of the byte", &|k| stands(k) && top(k).is_some_and(|f| f.line == line("/* a byte */")) && read_here(k));
        let after = k.read_with(cx, |k, _| regs(k)).unwrap();
        let rax = after.list.iter().find(|r| r.name == "rax").cloned().expect("rax");
        assert_eq!(rax.number.map(|n| n & 0xffff_ffff), Some(15), "a * 3 with a = 5: {rax:?}");
        for r in &after.list {
            let was = before.list.iter().find(|b| b.name == r.name).expect("the same registers");
            assert_eq!(r.changed, r.value != was.value, "{} was {} and is {}", r.name, was.value, r.value);
        }
        assert!(drawn(cx, "register changed rax") && drawn(cx, "register changed rip") && drawn(cx, "register rbp"));
        press(cx, COPY);
        let text = cx.read_from_clipboard().and_then(|i| i.text()).unwrap_or_default();
        let words = |l: &str| l.split_whitespace().map(str::to_string).collect::<Vec<_>>();
        assert!(text.lines().any(|l| words(l).get(..3) == Some(&["*".to_string(), "rax".into(), "0xf".into()][..])), "{text}");
        let pc = pc_of(&after).unwrap();
        assert!(text.lines().any(|l| l.starts_with("* rip") && l.contains(&format!("{pc:#x}")) && l.ends_with("program counter")), "{text}");

        // Raw memory at &buf.
        click(cx, "debug tab Raw memory");
        let type_in = |cx: &mut gpui::VisualTestContext, at: &str, length: &str| {
            k.update(cx, |k, cx| {
                let d = &k.project.as_ref().unwrap().debug;
                let (w, l) = (d.raw_where.clone().unwrap(), d.raw_length.clone().unwrap());
                w.update(cx, |i, cx| i.set(at, cx));
                l.update(cx, |i, cx| i.set(length, cx));
                k.read_raw(cx);
            });
            cx.run_until_parked();
        };
        let raw = |k: &Kernel| k.project.as_ref()?.debug.raw.as_ref()?.got.clone().ok();
        type_in(cx, "&buf", "16");
        wait_for(&k, cx, "the bytes of buf", &|k| raw(k).is_some_and(|m| m.bytes.len() == 16));
        let buf = k.read_with(cx, |k, _| raw(k)).unwrap();
        assert_eq!(buf.bytes, PATTERN.map(Some).to_vec(), "the bytes of the source");
        assert_eq!(Some(buf.address), debugger.evaluate("&buf", frame).unwrap().points_to);
        assert!(drawn(cx, &format!("raw row {:#x}", buf.address)) && drawn(cx, &format!("raw byte {:#x}", buf.address + 2)));
        press(cx, "f10");
        wait_for(&k, cx, "buf[2] set", &|k| stands(k) && top(k).is_some_and(|f| f.line == line("/* the end */")) && raw(k).is_some_and(|m| m.bytes.get(2) == Some(&Some(0x42))));
        let changed = k.read_with(cx, |k, _| k.project.as_ref().unwrap().debug.raw.as_ref().unwrap().changed.clone());
        assert_eq!(changed, (0..16).map(|i| i == 2).collect::<Vec<_>>(), "only buf[2] changed");
        assert!(drawn(cx, &format!("raw changed {:#x}", buf.address + 2)) && drawn(cx, &format!("raw byte {:#x}", buf.address + 3)));
        press(cx, COPY);
        let text = cx.read_from_clipboard().and_then(|i| i.text()).unwrap_or_default();
        assert_eq!(text, format!("Names such as &buf and $sp are read in main, the call that is shown.\n0x{:012x}: de ad 42 ef 48 69 21 00 01 7f 80 ff 20 41 7e 0a |..B.Hi!..... A~.| *\nChanged since the last stop: {:#x}.\n", buf.address, buf.address + 2));

        // Words, and nothing was set.
        let shows = |k: &Kernel, words: &str| k.project.as_ref().is_some_and(|p| p.debug.raw_shown().contains(&RawRow::Note(words.into())));
        for (at, length, words) in [
            ("0", "16", "Nothing can be read at 0x0: the program has no memory there."),
            ("0xdead00000000", "16", "Nothing can be read at 0xdead00000000: the program has no memory there."),
            ("1.5", "16", "1.5 is no address: its value is 1.5, a double. Give a pointer, such as &name, or a number, such as 0x7ffd1000."),
            ("r = 100", "16", "r = 100 could change the program, so it was not asked. Give an address, or an expression that only reads, such as &buf."),
            ("$sp", "99999999999999999999", "Only the first 4096 bytes are shown, the most that is read at once."),
            ("$sp", "1k", "1k is not a number of bytes. Give one such as 256 or 0x100."),
        ] {
            type_in(cx, at, length);
            wait_for(&k, cx, words, &|k| shows(k, words));
            assert!(drawn(cx, &format!("raw note: {words}")), "{words}");
        }

        // F10 to the call of twice, F11 into it, Shift+F11 out of it. Each time a register is marked exactly when it is not
        // what it was at the stop just before, whichever function that was in, and rip is marked.
        click(cx, "debug tab Registers");
        let held = |now: &quarter_cdev::debug::Registers, was: &quarter_cdev::debug::Registers, what: &str| {
            for r in &now.list {
                let old = was.list.iter().find(|b| b.name == r.name).expect("the same registers");
                assert_eq!(r.changed, r.value != old.value, "{what}: {} was {} and is {}", r.name, old.value, r.value);
            }
            assert!(now.list.iter().any(|r| r.name == "rip" && r.changed), "{what}: rip is not marked");
        };
        wait_for(&k, cx, "the registers at the end", &read_here);
        let mut was = k.read_with(cx, |k, _| regs(k)).unwrap();
        for (key, function, what) in [("f10", "main", "F10 to the call"), ("f11", "twice", "F11 into twice"), ("shift-f11", "main", "Shift+F11 out of twice")] {
            let before = k.read_with(cx, |k, _| k.stop_mark());
            press(cx, key);
            wait_for(&k, cx, what, &|k| stands(k) && k.stop_mark() != before && top(k).is_some_and(|f| f.function == function) && read_here(k));
            let now = k.read_with(cx, |k, _| regs(k)).unwrap();
            held(&now, &was, what);
            assert!(drawn(cx, "register changed rip"), "{what}");
            was = now;
        }
        k.update_in(cx, |k, w, cx| k.debug_command("debug.start", w, cx));
        wait_for(&k, cx, "the end, with what it printed", &|k| k.project.as_ref().is_some_and(|p| p.debug.live.is_none() && p.debug.output.iter().any(|(own, l)| !own && l.starts_with("15 66 0x"))));
        let printed = k.read_with(cx, |k, _| k.project.as_ref().unwrap().debug.output.iter().filter(|(own, _)| !own).map(|(_, l)| l.clone()).collect::<String>());
        assert!(printed.lines().any(|l| l.starts_with("bumped 0 twice ")), "{printed}");
        crate::rows4::aloud("RAN jobs 44 and 46 in the window with gdb on a program of this computer (not a chip)");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Jobs 44 and 46 in the window on a program that we did not make: Ubuntu's own /usr/bin/sleep, copied into a project,
    /// started with 30 and paused while it waits in the kernel. The tab Registers shows its registers: the program counter is
    /// where the call stands, the stack pointer is $sp. The tab Raw memory reads 64 bytes at $sp, all of them, and the two bytes
    /// before the program counter are 0f 05, which is how Intel's manual writes the instruction syscall.
    #[gpui::test]
    fn registers_and_raw_memory_of_ubuntus_sleep_in_the_window(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let sleep = Path::new("/usr/bin/sleep");
        let x86_linux = cfg!(target_os = "linux") && cfg!(target_arch = "x86_64");
        if !(x86_linux && kernel::tools::which("gdb").is_some() && sleep.is_file()) {
            crate::rows4::aloud(&format!("SKIPPED: jobs 44 and 46 are NOT proven on sleep in the window here: Linux on x86-64 {x86_linux}, gdb {}, sleep {}", kernel::tools::which("gdb").is_some(), sleep.is_file()));
            return;
        }
        let dir = project("debug-regs-sleep");
        std::fs::copy(sleep, dir.join("sleep")).unwrap();
        let (k, cx) = open(cx, &dir);
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        k.update(cx, |k, cx| {
            let args = k.project.as_ref().unwrap().debug.args.clone().unwrap();
            args.update(cx, |i, cx| i.set("30", cx));
        });
        k.update_in(cx, |k, w, cx| k.debug_command("debug.start", w, cx));
        let live = |k: &Kernel| k.project.as_ref().is_some_and(|p| p.debug.live.is_some());
        wait_for(&k, cx, "sleep under gdb", &live);
        // Without a breakpoint it may stop where main would be. Then it goes on.
        std::thread::sleep(std::time::Duration::from_millis(1500));
        cx.run_until_parked();
        if k.read_with(cx, |k, _| stands(k)) {
            k.update_in(cx, |k, w, cx| k.debug_command("debug.start", w, cx));
            wait_for(&k, cx, "sleep runs", &|k| live(k) && !stands(k));
            std::thread::sleep(std::time::Duration::from_millis(800));
        }
        k.update_in(cx, |k, w, cx| k.debug_command("debug.pause", w, cx));
        wait_for(&k, cx, "sleep paused", &stands);
        click(cx, "debug tab Registers");
        let regs = |k: &Kernel| k.project.as_ref()?.debug.registers.as_ref()?.got.clone().ok();
        let pc_of = |r: &quarter_cdev::debug::Registers| r.pc().and_then(|p| p.number);
        wait_for(&k, cx, "the registers of sleep", &|k| regs(k).is_some_and(|r| pc_of(&r).is_some() && pc_of(&r) == top(k).and_then(|f| f.instruction_pointer)));
        let (r, top_call) = k.read_with(cx, |k, _| (regs(k).unwrap(), top(k).unwrap()));
        let debugger = k.read_with(cx, |k, _| k.project.as_ref().unwrap().debug.live.as_ref().unwrap().debugger().unwrap());
        assert_eq!(r.sp().and_then(|s| s.number), debugger.evaluate("$sp", top_call.id).unwrap().points_to, "the stack pointer is $sp");
        assert!(r.flags().is_some_and(|f| f.number.is_some()) && r.list.len() >= 18, "{r:?}");
        for name in ["register rip", "register rsp", "register eflags", "register rax"] {
            assert!(drawn(cx, name), "{name} is not drawn");
        }
        assert!(drawn(cx, &format!("registers note: The registers of {}, the innermost call, where the program stands. Nothing is marked: these registers were not read at the stop before, so what changed is not known.", top_call.function)));
        click(cx, "debug tab Raw memory");
        let type_in = |cx: &mut gpui::VisualTestContext, at: &str, length: &str| {
            k.update(cx, |k, cx| {
                let d = &k.project.as_ref().unwrap().debug;
                let (w, l) = (d.raw_where.clone().unwrap(), d.raw_length.clone().unwrap());
                w.update(cx, |i, cx| i.set(at, cx));
                l.update(cx, |i, cx| i.set(length, cx));
                k.read_raw(cx);
            });
            cx.run_until_parked();
        };
        let raw = |k: &Kernel| k.project.as_ref()?.debug.raw.as_ref()?.got.clone().ok();
        type_in(cx, "$sp", "64");
        wait_for(&k, cx, "64 bytes at $sp", &|k| raw(k).is_some_and(|m| m.bytes.len() == 64));
        let stack = k.read_with(cx, |k, _| raw(k)).unwrap();
        assert!(Some(stack.address) == r.sp().and_then(|s| s.number) && stack.bytes.iter().all(Option::is_some), "{stack:?}");
        assert!(drawn(cx, &format!("raw row {:#x}", stack.address)));
        let pc = pc_of(&r).unwrap();
        type_in(cx, &format!("{:#x}", pc - 2), "2");
        wait_for(&k, cx, "the two bytes before the program counter", &|k| raw(k).is_some_and(|m| m.address == pc - 2));
        assert_eq!(k.read_with(cx, |k, _| raw(k)).unwrap().bytes, [Some(0x0f), Some(0x05)], "syscall");
        press(cx, COPY);
        let text = cx.read_from_clipboard().and_then(|i| i.text()).unwrap_or_default();
        assert!(text.lines().any(|l| l.starts_with(&format!("0x{:012x}: 0f 05", pc - 2))), "{text}");
        k.update_in(cx, |k, w, cx| k.debug_command("debug.stop", w, cx));
        crate::rows4::aloud("RAN jobs 44 and 46 in the window with gdb on Ubuntu's own sleep");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Job 46 at the window sizes people use: Kernel's own first size, 1360 by 860, the size of the other tests of the debugger,
    /// 1920 by 1080, and a small one, 1024 by 768. At the first two every byte of the rows of Raw memory, their characters and
    /// the two fields lie inside the tab. At the small one the tab may be too narrow, and then it scrolls sideways to the last
    /// byte and its characters.
    #[gpui::test]
    fn raw_memory_fits_its_tab_at_the_window_sizes_people_use(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let dir = project("debug-raw-fits");
        let (k, cx) = open(cx, &dir);
        let at = 0x7ffd_1000u64;
        let bytes: Vec<Option<u8>> = (0..32u8).map(|b| Some(b + 0x40)).collect();
        k.update(cx, |k, cx| {
            let p = k.project.as_mut().expect("a project");
            p.debug.side = Side::Raw;
            p.debug.take_raw(1, Ok(Memory { address: at, bytes: bytes.clone(), wanted: 32 }));
            k.below = Some(Below::Debug);
            cx.notify();
        });
        let bounds = |cx: &mut gpui::VisualTestContext, id: String| cx.debug_bounds(Box::leak(id.into_boxed_str()));
        let mut wrong = vec![];
        for (wide, high, must_fit) in [(1360., 860., true), (1920., 1080., true), (1024., 768., false)] {
            cx.simulate_resize(gpui::size(px(wide), px(high)));
            cx.run_until_parked();
            // The tab measures itself as it is drawn, and its rows follow on the next frame.
            cx.update(|w, _| w.refresh());
            cx.run_until_parked();
            let tab = bounds(cx, "debug-raw".into()).expect("the tab Raw memory");
            let edge = tab.right() + px(0.5);
            let out = |cx: &mut gpui::VisualTestContext| {
                let mut out = vec![];
                for a in at..at + 32 {
                    match ["byte", "changed", "unreadable"].iter().find_map(|kind| bounds(cx, format!("raw {kind} {a:#x}"))) {
                        Some(b) if b.right() > edge => out.push(format!("byte {a:#x} ends at {:?}", b.right())),
                        Some(_) => {}
                        None => out.push(format!("byte {a:#x} is not drawn")),
                    }
                    // The characters of the row that begins here, if one does.
                    if let Some(b) = bounds(cx, format!("raw chars {a:#x}")).filter(|b| b.right() > edge) {
                        out.push(format!("the characters of {a:#x} end at {:?}", b.right()));
                    }
                }
                for f in ["raw where", "raw length"] {
                    if bounds(cx, f.into()).is_none_or(|b| b.right() > edge) {
                        out.push(format!("{f} is not inside"));
                    }
                }
                out
            };
            let mut seen = out(cx);
            if !seen.is_empty() && !must_fit {
                // Scrolled sideways as far as it goes, the last byte comes into the tab.
                let middle = tab.center();
                cx.simulate_event(gpui::ScrollEvent { position: middle, delta: gpui::ScrollDelta::Pixels(gpui::point(px(-4000.), px(0.))), ..Default::default() });
                cx.run_until_parked();
                let last = ["byte", "changed"].iter().find_map(|kind| bounds(cx, format!("raw {kind} {:#x}", at + 31)));
                let chars = bounds(cx, format!("raw chars {at:#x}"));
                seen = match (last, chars) {
                    (Some(b), Some(c)) if b.right() <= edge && b.left() >= tab.left() && c.right() <= edge => vec![],
                    other => vec![format!("scrolled sideways, the last byte and the first characters are at {other:?}")],
                };
            }
            if tab.right() > px(wide) + px(0.5) {
                seen.push(format!("the tab itself ends at {:?}, beyond the window", tab.right()));
            }
            wrong.extend(seen.into_iter().map(|s| format!("{wide}x{high}, tab {:?} to {:?}: {s}", tab.left(), tab.right())));
        }
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
        // The characters of each row are drawn inside it too.
        cx.simulate_resize(gpui::size(px(1360.), px(860.)));
        cx.run_until_parked();
        cx.update(|w, _| w.refresh());
        cx.run_until_parked();
        let tab = bounds(cx, "debug-raw".into()).expect("the tab Raw memory");
        let chars = bounds(cx, format!("raw chars {at:#x}")).expect("the characters of the first row");
        assert!(chars.right() <= tab.right() + px(0.5), "the characters end at {:?}, the tab at {:?}", chars.right(), tab.right());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Job 44 at the window sizes people use: 1360 by 860, 1920 by 1080 and 1024 by 768. Each register's number, what its
    /// value says beyond the number, and its role have room for all of their text, as wide as the code font draws it. At the
    /// first two sizes all of it lies inside the tab. At the small one the tab may be too narrow, and then it scrolls sideways:
    /// each part begins inside the tab, and its right end comes in when the tab is scrolled to the end, so every character of
    /// it can be scrolled into sight.
    #[gpui::test]
    fn registers_fit_their_tab_at_the_window_sizes_people_use(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        use quarter_cdev::debug::{Register, Registers};
        let dir = project("debug-regs-fit");
        let (k, cx) = open(cx, &dir);
        let reg = |name: &str, value: &str, number: u64| Register { name: name.into(), value: value.into(), number: Some(number), changed: false };
        // The longest a number gets, a name of a function that gdb writes beside the program counter, and the flags.
        let list = vec![reg("rax", "-516", (-516i64) as u64), reg("rbx", "0", 0), reg("rsp", "0x7fffffffe3c0", 0x7fff_ffff_e3c0), reg("rip", "0x7ffff7e4e8f4 <__GI___clock_nanosleep+196>", 0x7fff_f7e4_e8f4), reg("eflags", "[ IF ZF PF ]", 0x246), reg("fs_base", "0x7ffff7d8a740", 0x7fff_f7d8_a740)];
        let regs = Regs { of: "__GI___clock_nanosleep".into(), innermost: true, got: Ok(Registers { list, held: true }) };
        let parts: Vec<(String, &str, String)> = register_rows(&regs)
            .into_iter()
            .filter_map(|r| match r {
                RegRow::Register { name, hex, value, role, .. } => Some([("hex", hex), ("value", value), ("role", role.to_string())].map(|(p, text)| (name.clone(), p, text))),
                RegRow::Note(_) => None,
            })
            .flatten()
            .filter(|(_, _, text)| !text.is_empty())
            .collect();
        k.update(cx, |k, cx| {
            let p = k.project.as_mut().expect("a project");
            p.debug.side = Side::Registers;
            p.debug.registers = Some(regs.clone());
            k.below = Some(Below::Debug);
            cx.notify();
        });
        let bounds = |cx: &mut gpui::VisualTestContext, id: String| cx.debug_bounds(Box::leak(id.into_boxed_str()));
        let mut wrong = vec![];
        for (wide, high, must_fit) in [(1360., 860., true), (1920., 1080., true), (1024., 768., false)] {
            cx.simulate_resize(gpui::size(px(wide), px(high)));
            cx.run_until_parked();
            cx.update(|w, _| w.refresh());
            cx.run_until_parked();
            let tab = bounds(cx, "debug-registers".into()).expect("the tab Registers");
            let edge = tab.right() + px(0.5);
            let mut seen = vec![];
            let mut drawn_parts = vec![];
            for (name, part, text) in &parts {
                let Some(b) = bounds(cx, format!("register {part} {name}")) else {
                    seen.push(format!("the {part} of {name} is not drawn"));
                    continue;
                };
                let need = RAW_CHAR * text.chars().count() as f32;
                if f32::from(b.size.width) + 0.5 < need {
                    seen.push(format!("the {part} of {name}, {text:?}, has {:?} for the {need} px it needs", b.size.width));
                }
                if must_fit && (b.right() > edge || b.left() < tab.left() - px(0.5)) {
                    seen.push(format!("the {part} of {name} lies from {:?} to {:?}", b.left(), b.right()));
                }
                if !must_fit && b.left() < tab.left() - px(0.5) {
                    seen.push(format!("the {part} of {name} begins at {:?}, left of the tab, where no scroll brings it", b.left()));
                }
                drawn_parts.push((name.clone(), *part));
            }
            if !must_fit {
                // Scrolled sideways as far as it goes, the right end of each part comes into the tab.
                cx.simulate_event(gpui::ScrollEvent { position: tab.center(), delta: gpui::ScrollDelta::Pixels(gpui::point(px(-4000.), px(0.))), ..Default::default() });
                cx.run_until_parked();
                for (name, part) in drawn_parts {
                    if let Some(b) = bounds(cx, format!("register {part} {name}")).filter(|b| b.right() > edge) {
                        seen.push(format!("scrolled to the end, the {part} of {name} still ends at {:?}", b.right()));
                    }
                }
            }
            if tab.right() > px(wide) + px(0.5) {
                seen.push(format!("the tab itself ends at {:?}, beyond the window", tab.right()));
            }
            wrong.extend(seen.into_iter().map(|s| format!("{wide}x{high}, tab {:?} to {:?}: {s}", tab.left(), tab.right())));
        }
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Registers and raw bytes that were not read at the stop before mark nothing, and the tab says that what changed is not
    /// known, instead of letting no mark read as no change.
    #[test]
    fn a_reading_with_nothing_before_it_says_that_nothing_is_marked() {
        use quarter_cdev::debug::{Register, Registers};
        let list = vec![Register { name: "rip".into(), value: "0x1139 <main+4>".into(), number: Some(0x1139), changed: false }];
        let regs = |held: bool| Regs { of: "main".into(), innermost: true, got: Ok(Registers { list: list.clone(), held }) };
        let note = |r: &Regs| match register_rows(r).first() {
            Some(RegRow::Note(n)) => n.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(note(&regs(true)), "The registers of main, the innermost call, where the program stands. A * marks a value that changed since the last stop.");
        assert_eq!(note(&regs(false)), "The registers of main, the innermost call, where the program stands. Nothing is marked: these registers were not read at the stop before, so what changed is not known.");
        let m = Memory { address: 0x1000, bytes: vec![Some(1); 4], wanted: 4 };
        let said = RawRow::Note("These bytes were not read at the stop before, so no byte is marked as changed.".into());
        let mut d = Debugging::default();
        d.take_raw(1, Ok(m.clone()));
        assert!(d.raw_shown().contains(&said), "{:?}", d.raw_shown());
        d.take_raw(2, Ok(m.clone()));
        assert!(!d.raw_shown().contains(&said), "held against stop 1: {:?}", d.raw_shown());
        d.take_raw(4, Ok(m));
        assert!(d.raw_shown().contains(&said), "stop 3 was not read: {:?}", d.raw_shown());
    }

    /// Raw memory marks a byte against the reading of the stop just before, and never against an older one: not when the
    /// stop before read nothing, as when a name was out of reach there, and not when its answer never came.
    #[test]
    fn raw_marks_are_held_against_the_stop_just_before_and_no_older_one() {
        let m = |b: u8| Memory { address: 0x1000, bytes: vec![Some(b); 4], wanted: 4 };
        let mut d = Debugging::default();
        let marks = |d: &Debugging| d.raw.as_ref().map(|r| r.changed.clone()).unwrap_or_default();
        d.take_raw(1, Ok(m(1)));
        d.take_raw(2, Err("buf cannot be read here".into()));
        d.take_raw(3, Ok(m(2)));
        assert_eq!(marks(&d), [false; 4], "stop 2 read nothing, so stop 3 has nothing to be held against");
        d.take_raw(4, Ok(m(3)));
        assert_eq!(marks(&d), [true; 4], "held against stop 3");
        // The answer of stop 5 never came.
        d.take_raw(6, Ok(m(4)));
        assert_eq!(marks(&d), [false; 4], "stop 5 read nothing that was taken");
        // At stop 7 a read fails, and then the same stop is read again.
        d.take_raw(7, Err("buf cannot be read here".into()));
        d.take_raw(7, Ok(m(5)));
        assert_eq!(marks(&d), [true; 4], "held against stop 6");
        d.take_raw(7, Ok(m(5)));
        assert_eq!(marks(&d), [true; 4], "read again at the same stop, still held against stop 6");
        d.take_raw(8, Ok(m(5)));
        assert_eq!(marks(&d), [false; 4], "held against stop 7");
    }

    /// A program that waits in the C library, called from main: the innermost call is not the person's own.
    const WAITS: &str = "#include <unistd.h>\nint main(void) {\n    char buf[16] = \"hello\";\n    sleep(30);\n    return buf[0];\n}\n";

    /// Job 46 where the innermost call is not the person's own: paused in sleep, called from main. The editor, the values and
    /// Calls show main, and Raw memory reads names in main too, without a press on main: &buf of main is read, and $sp is main's
    /// stack pointer. The tab says so, and says that the tab Registers shows the call inside. At the next stop &buf is read in
    /// main again and held against this stop. With gdb and gcc only; else SKIPPED aloud.
    #[gpui::test]
    fn raw_memory_reads_in_the_call_that_is_shown(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let have = |p: &str| kernel::tools::which(p).is_some();
        let x86_linux = cfg!(target_os = "linux") && cfg!(target_arch = "x86_64");
        if !(x86_linux && have("gcc") && have("make") && have("gdb")) {
            crate::rows4::aloud(&format!("SKIPPED: raw memory in the call that is shown is NOT proven here: Linux on x86-64 {x86_linux}, gcc {}, make {}, gdb {}", have("gcc"), have("make"), have("gdb")));
            return;
        }
        let dir = project("debug-raw-call");
        std::fs::write(dir.join("prog.c"), WAITS).unwrap();
        std::fs::write(dir.join("Makefile"), "prog: prog.c\n\tgcc -g -O0 -o prog prog.c\n").unwrap();
        let (k, cx) = open(cx, &dir);
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        k.update_in(cx, |k, w, cx| k.debug_command("debug.start", w, cx));
        let live = |k: &Kernel| k.project.as_ref().is_some_and(|p| p.debug.live.is_some());
        wait_for(&k, cx, "the program under gdb", &live);
        // Without a breakpoint it may stop where main begins. Then it goes on.
        std::thread::sleep(std::time::Duration::from_millis(1500));
        cx.run_until_parked();
        if k.read_with(cx, |k, _| stands(k)) {
            k.update_in(cx, |k, w, cx| k.debug_command("debug.start", w, cx));
            wait_for(&k, cx, "the program runs", &|k| live(k) && !stands(k));
            std::thread::sleep(std::time::Duration::from_millis(800));
        }
        k.update_in(cx, |k, w, cx| k.debug_command("debug.pause", w, cx));
        wait_for(&k, cx, "a pause in sleep", &stands);
        let frames = |k: &Kernel| k.project.as_ref().and_then(|p| p.debug.live.as_ref()?.look.as_ref().map(|l| l.frames.clone())).unwrap_or_default();
        wait_for(&k, cx, "the calls", &|k| frames(k).iter().any(|f| f.function == "main"));
        let all = k.read_with(cx, |k, _| frames(k));
        let main = all.iter().position(|f| f.function == "main").unwrap();
        assert!(main > 0, "the innermost call is in the C library: {:?}", all.iter().map(|f| &f.function).collect::<Vec<_>>());
        let shown = k.read_with(cx, |k, _| k.project.as_ref().and_then(|p| p.debug.live.as_ref()?.look.as_ref().map(|l| l.frame)));
        assert_eq!(shown, Some(main), "the window shows main, the person's own call");
        let regs = |k: &Kernel| k.project.as_ref()?.debug.registers.clone();
        let raw = |k: &Kernel| k.project.as_ref()?.debug.raw.clone();
        let bytes = |k: &Kernel| raw(k)?.got.ok();
        let sp_of = |r: &Regs| r.got.as_ref().ok().and_then(|g| g.sp()).and_then(|s| s.number);
        // The tab Registers first, so that it has read the call inside at this stop.
        click(cx, "debug tab Registers");
        wait_for(&k, cx, "the registers of the call inside", &|k| regs(k).is_some_and(|r| r.of == all[0].function && sp_of(&r).is_some()));
        let inner_sp = k.read_with(cx, |k, _| sp_of(&regs(k).unwrap()));
        click(cx, "debug tab Raw memory");
        let type_in = |cx: &mut gpui::VisualTestContext, at: &str, length: &str| {
            k.update(cx, |k, cx| {
                let d = &k.project.as_ref().unwrap().debug;
                let (w, l) = (d.raw_where.clone().unwrap(), d.raw_length.clone().unwrap());
                w.update(cx, |i, cx| i.set(at, cx));
                l.update(cx, |i, cx| i.set(length, cx));
                k.read_raw(cx);
            });
            cx.run_until_parked();
        };
        let hello = b"hello".map(Some).to_vec();
        type_in(cx, "&buf", "5");
        wait_for(&k, cx, "the bytes of buf of main, with main not pressed", &|k| bytes(k).is_some_and(|m| m.bytes == hello));
        let says = format!("Names such as &buf and $sp are read in main, the call that is shown. The tab Registers shows those of {}.", all[0].function);
        assert!(drawn(cx, &format!("raw note: {says}")), "the tab says in which call it reads: {:?}", k.read_with(cx, |k, _| k.project.as_ref().unwrap().debug.raw_shown()));
        // $sp is main's stack pointer, not that of the call inside.
        let debugger = k.read_with(cx, |k, _| k.project.as_ref().unwrap().debug.live.as_ref().unwrap().debugger().unwrap());
        let main_sp = debugger.evaluate("$sp", all[main].id).unwrap().points_to;
        type_in(cx, "$sp", "16");
        wait_for(&k, cx, "16 bytes at $sp", &|k| bytes(k).is_some_and(|m| m.bytes.len() == 16));
        assert_eq!(k.read_with(cx, |k, _| bytes(k).map(|m| m.address)), main_sp, "$sp of Raw memory is main's");
        assert_ne!(main_sp, inner_sp, "main's stack pointer is not that of the call inside it");
        // The next stop: go on, then pause again. &buf of main is read again, and held against this stop.
        type_in(cx, "&buf", "5");
        wait_for(&k, cx, "the bytes of buf again", &|k| bytes(k).is_some_and(|m| m.bytes == hello));
        let before = k.read_with(cx, |k, _| k.stop_mark());
        k.update_in(cx, |k, w, cx| k.debug_command("debug.start", w, cx));
        wait_for(&k, cx, "the program runs again", &|k| live(k) && !stands(k));
        // A value that is typed while it runs is not set. That is said, and the text stays.
        let ask = k.read_with(cx, |k, _| k.project.as_ref().unwrap().debug.ask.clone()).expect("the field for a value");
        ask.update(cx, |i, cx| {
            i.set_by_automation("buf[0] = 1", cx);
            cx.emit(InputEvent::Enter { shift: false });
        });
        cx.run_until_parked();
        assert_eq!(ask.read_with(cx, |i, _| i.text().to_string()), "buf[0] = 1");
        let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone()));
        assert!(said.as_ref().is_some_and(|t| t.contains("Nothing was set")), "{said:?}");
        std::thread::sleep(std::time::Duration::from_millis(500));
        k.update_in(cx, |k, w, cx| k.debug_command("debug.pause", w, cx));
        let not_read = RawRow::Note("These bytes were not read at the stop before, so no byte is marked as changed.".into());
        wait_for(&k, cx, "the bytes of buf at the next stop", &|k| stands(k) && k.stop_mark() != before && raw(k).is_some_and(|r| r.got.as_ref().is_ok_and(|m| m.bytes == hello)));
        let shown = k.read_with(cx, |k, _| k.project.as_ref().unwrap().debug.raw_shown());
        assert!(!shown.contains(&not_read) && shown.contains(&RawRow::Note("Names such as &buf and $sp are read in main, the call that is shown.".into())), "{shown:?}");
        k.update_in(cx, |k, w, cx| k.debug_command("debug.stop", w, cx));
        crate::rows4::aloud("RAN raw memory in the call that is shown, in the window with gdb on a program of this computer (not a chip)");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(test)]
mod moved_tests {
    use super::moved_line;

    /// Lines are numbers here, counted from 0.
    #[test]
    fn a_line_is_found_again_after_each_kind_of_change() {
        let old = [1, 2, 3, 4, 5];
        assert_eq!(moved_line(&old, &[1, 2, 3, 4, 5, 6, 7], 4), 4, "added below");
        assert_eq!(moved_line(&old, &[8, 9, 1, 2, 3, 4, 5], 4), 6, "added above");
        assert_eq!(moved_line(&old, &[1, 9, 2, 3, 4, 5], 1), 2, "a line put before it");
        assert_eq!(moved_line(&old, &[1, 4, 5], 3), 1, "lines above taken out");
        assert_eq!(moved_line(&old, &[1, 2, 4, 5], 2), 2, "its own line taken out: the next one");
        assert_eq!(moved_line(&old, &[1, 2, 30, 31, 4, 5], 2), 2, "split in two: the first");
        assert_eq!(moved_line(&old, &[9, 1, 2, 30, 4, 5, 9], 2), 3, "rewritten between changes above and below");
        assert_eq!(moved_line(&old, &[1], 4), 0, "the end cut off");
        assert_eq!(moved_line(&old, &[1, 2], 9), 9, "a line the old text did not have is left");
    }
}

/// Breakpoints stay with their lines when the file changes somewhere else than at the cursor.
#[cfg(all(test, unix))]
mod hunt_window {
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use crate::filejobs::hands::*;
    use crate::state::Kernel;

    /// A breakpoint on line 5 and the cursor on line 1. Another program appends 10 lines at the end: it stays on 5. Then it
    /// adds 3 lines at the top: line 5 is now line 8.
    #[gpui::test]
    fn hunt_lines_added_below_leave_a_breakpoint_where_it_is(cx: &mut TestAppContext) {
        let dir = project("hunt-dots");
        let file = dir.join("prog.c");
        let code = "int a;\nint b;\nint c;\nint d;\nint e;\nint f;\n";
        std::fs::write(&file, code).unwrap();
        let (k, cx) = open(cx, &dir);
        click(cx, "file prog.c");
        let e = k.read_with(cx, |k, _| k.editor().cloned().expect("prog.c is open"));
        k.update(cx, |k, cx| k.turn_dot(&e, 4, cx));
        let lines = |k: &Entity<Kernel>, cx: &mut VisualTestContext| k.read_with(cx, |k, cx| {
            let path = k.editor().unwrap().read(cx).path.clone();
            k.project.as_ref().unwrap().debug.points[&path].iter().map(|q| q.line).collect::<Vec<_>>()
        });
        assert_eq!(lines(&k, cx), [5]);
        let write = |cx: &mut VisualTestContext, text: String| {
            // A later time on the file than the read before.
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::fs::write(&file, text).unwrap();
            e.update(cx, |e, cx| e.look_at_disk(cx));
            cx.run_until_parked();
        };
        let more: String = (0..10).map(|n| format!("int more{n};\n")).collect();
        write(cx, format!("{code}{more}"));
        assert_eq!(e.read_with(cx, |e, _| e.buffer.line(4).to_string()), "int e;");
        assert_eq!(lines(&k, cx), [5], "10 lines appended below");
        write(cx, format!("int x;\nint y;\nint z;\n{code}{more}"));
        assert_eq!(lines(&k, cx), [8], "3 lines added above");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

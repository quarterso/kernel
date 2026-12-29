//! A debugger that speaks the Debug Adapter Protocol to gdb 14 or newer, lldb-dap or CodeLLDB.
//! All calls wait for the answer, so a window should make them from a worker thread.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::proc::Group;
use crate::source::{tidy, yours};
use crate::wsl::{Place, place_of};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DebugRequest {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// What the program reads from standard input. Empty means there is nothing to read.
    pub stdin: String,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Stop on the first line of main.
    pub stop_at_entry: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Breakpoint {
    pub path: PathBuf,
    pub line: u32,
    /// Stop only when this C expression is true, such as `i == 3`.
    pub condition: Option<String>,
    /// Print this and go on. `{name}` shows a value.
    pub log: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DebugEvent {
    /// The start waits for the person, and these words say for what. It comes before [`Debugger::launch`] is back, and
    /// the start goes on by itself when the person has answered.
    Asked(String),
    /// `reason` is `breakpoint`, `step`, `pause`, `entry`, or the signal's name, such as `SIGSEGV`.
    /// The place is the innermost line of the person's own code. The path is empty when there is none.
    Stopped {
        reason: String,
        thread: i64,
        path: PathBuf,
        line: u32,
    },
    Continued,
    /// `stdout` and `stderr` come from the program, `console` from the debugger and from log breakpoints.
    Output {
        category: String,
        text: String,
    },
    Exited(i32),
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackFrame {
    /// Good until the program moves again.
    pub id: i64,
    pub function: String,
    pub path: PathBuf,
    pub line: u32,
    pub yours: bool,
    /// The address of the instruction it runs next. In a frame that called another it is where that call comes back.
    /// None when the debugger did not say.
    pub instruction_pointer: Option<u64>,
}

/// What a debugger can do beyond lines and values. Each comes from its answer to `initialize`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Can {
    /// Read the machine code: the request `disassemble`.
    pub disassemble: bool,
    /// Step one instruction instead of one line.
    pub step_instruction: bool,
    /// Stop at an address instead of a line.
    pub instruction_breakpoints: bool,
}

/// One instruction of machine code, as the debugger read it from the program's memory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Instruction {
    pub address: u64,
    /// Empty when the debugger did not give them.
    pub bytes: Vec<u8>,
    /// As the debugger writes it, such as `mov    %rsp,%rbp`. gdb on x86 writes AT&T, as objdump does.
    pub text: String,
    /// The function it is in and how far into it, such as `main+4`. Empty when nobody knows.
    pub symbol: String,
    /// The source it was made from. Empty and 0 when it has none, as in a library or a program built without -g.
    pub path: PathBuf,
    pub line: u32,
    /// Nothing could be read at this address.
    pub unreadable: bool,
}

/// Machine code around an address, such as the program counter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Disassembly {
    pub instructions: Vec<Instruction>,
    /// Which of them stands at the address that was asked for. None when none starts there.
    pub at: Option<usize>,
    /// Why no instructions before the address are shown, when some were asked for and none can be trusted.
    pub no_before: Option<&'static str>,
}

/// Why no instructions before an address are shown, in code whose functions have no names.
pub const BEFORE_UNKNOWN: &str = "The instructions before this one are not shown: without a function name, where they begin cannot be known.";

/// The same where the start of the function is known, but too far back or not readable.
pub const BEFORE_FAR: &str = "The instructions before this one are not shown: they could not be read from the start of their function.";

/// What a window says above machine code that has no source.
pub const NO_SOURCE: &str = "There is no source for this code. It may be in a library, or in a program built without -g. So only its machine code is shown.";

/// What a window says above machine code whose lines are known, but whose files were not found.
pub const SOURCE_ELSEWHERE: &str = "The source files of this code were not found. Its files and lines are named from its debug information, so only its machine code is shown.";

/// [`Debugger::disassemble`] gives at most this many instructions before the address, and as many from it on.
pub const MOST_INSTRUCTIONS: usize = 200;

/// The instructions before an address are read from the start of their function, when it is at most this far.
const FUNCTION_BYTES: u64 = 16 * 1024;

impl Disassembly {
    /// Words for the person when the code has no source, or its files were not found. It looks on the disk for them.
    pub fn note(&self) -> Option<&'static str> {
        if self.instructions.is_empty() {
            return None;
        }
        let mut files: Vec<&Path> = self.instructions.iter().filter(|i| i.line > 0).map(|i| i.path.as_path()).collect();
        files.dedup();
        if files.is_empty() {
            Some(NO_SOURCE)
        } else if files.iter().all(|f| !f.is_file()) {
            Some(SOURCE_ELSEWHERE)
        } else {
            None
        }
    }
}

/// One register of the processor, as the debugger read it for one call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Register {
    pub name: String,
    /// As the debugger writes it, such as `28`, `0x555555555139 <main+4>` or `[ IF ZF PF ]`.
    pub value: String,
    /// Its bits as a number. None when the debugger gave none and none could be asked for.
    pub number: Option<u64>,
    /// Not the value at the last stop of this thread. The innermost call is held against the innermost call there, whichever
    /// function that was; a call further out against the same call.
    pub changed: bool,
}

/// The general registers of a call, in the order in which the debugger gives them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registers {
    pub list: Vec<Register>,
    /// This call was read at the stop just before, so a register that is not marked did not change. False when it was not
    /// read there: then nothing is marked, and nothing is known about what changed.
    pub held: bool,
}

impl Registers {
    fn named(&self, names: &[&str]) -> Option<&Register> {
        names.iter().find_map(|n| self.list.iter().find(|r| r.name == *n))
    }

    /// The program counter: where the instruction that runs next begins.
    pub fn pc(&self) -> Option<&Register> {
        self.named(&["rip", "eip", "pc"])
    }

    /// The stack pointer: the lowest address of the stack that is in use.
    pub fn sp(&self) -> Option<&Register> {
        self.named(&["rsp", "esp", "sp"])
    }

    /// The flags that the last sum or comparison set, such as ZF when it came to zero.
    pub fn flags(&self) -> Option<&Register> {
        self.named(&["eflags", "rflags", "cpsr", "flags"])
    }
}

/// What the window says while the program runs.
pub const REGISTERS_RUNS: &str = "The program runs. Its registers can be read while it stands still.";

/// The same for memory.
pub const MEMORY_RUNS: &str = "The program runs. Its memory can be read while it stands still.";

/// What is said when no place to read was given.
pub const MEMORY_HINT: &str = "Give an address or an expression, such as &buf, $sp or 0x7ffd1000.";

/// [`Debugger::memory`] reads at most this many bytes at once, 256 rows of 16. Kernel's hex viewer dumps as many.
pub const MOST_BYTES: usize = 4096;

/// A page of memory is readable as a whole or not at all. 4096 is the smallest page there is, so a piece of it never reaches
/// over the edge of a larger one.
const PAGE: u64 = 4096;

/// Bytes of memory from an address on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Memory {
    pub address: u64,
    /// One for each byte, None where nothing can be read.
    pub bytes: Vec<Option<u8>>,
    /// How many were asked for. More than are here when that was beyond [`MOST_BYTES`] or beyond the last address.
    pub wanted: usize,
}

impl Memory {
    /// Words for the person about what is shown.
    pub fn notes(&self) -> Vec<String> {
        let mut out = vec![];
        let unread = self.bytes.iter().filter(|b| b.is_none()).count();
        if !self.bytes.is_empty() && unread == self.bytes.len() {
            out.push(format!("Nothing can be read at {:#x}: the program has no memory there.", self.address));
        } else if unread > 0 {
            out.push(format!("{unread} of these bytes cannot be read: the program has no memory there. They are marked ??."));
        }
        if self.wanted > self.bytes.len() {
            out.push(if self.wanted > MOST_BYTES {
                format!("Only the first {MOST_BYTES} bytes are shown, the most that is read at once.")
            } else {
                format!("Only {} bytes are shown: the addresses end there.", self.bytes.len())
            });
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// `Arguments`, `Locals`, `Globals` or `Registers`.
    pub name: String,
    pub reference: i64,
    /// Slow to read, so open it only when asked.
    pub expensive: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Variable {
    /// An array element is named `[3]`.
    pub name: String,
    /// Empty for a struct or an array. Its parts are behind `reference`.
    pub value: String,
    pub type_name: String,
    /// Give this to [`Debugger::variables`] for the parts. 0 when there are none.
    pub reference: i64,
    /// Where the variable itself lives.
    pub address: Option<u64>,
    /// The value is not the one you saw at the last stop.
    pub changed: bool,
    /// For a pointer: the address it holds.
    pub points_to: Option<u64>,
    /// How C names it, ready for [`Debugger::evaluate`], such as `(*(head)).next`.
    pub expression: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adapter {
    Gdb,
    LldbDap,
    CodeLldb,
}

/// The debuggers found for this folder, the best one first.
pub fn adapters(folder: &Path) -> Vec<Adapter> {
    found(&place_of(folder))
        .into_iter()
        .map(|(adapter, _)| adapter)
        .collect()
}

fn found(place: &Place) -> Vec<(Adapter, String)> {
    let linux = matches!(place, Place::Wsl(_)) || cfg!(target_os = "linux");
    let order = if linux {
        [Adapter::Gdb, Adapter::LldbDap, Adapter::CodeLldb]
    } else {
        [Adapter::LldbDap, Adapter::CodeLldb, Adapter::Gdb]
    };
    order
        .into_iter()
        .filter_map(|a| Some((a, locate(place, a)?)))
        .collect()
}

fn locate(place: &Place, adapter: Adapter) -> Option<String> {
    match adapter {
        Adapter::Gdb => {
            let path = place.find("gdb")?;
            let quoted = if matches!(place, Place::Here) && cfg!(windows) {
                format!("\"{path}\"")
            } else {
                crate::wsl::quote(&path)
            };
            // "GNU gdb (Ubuntu 17.1-2ubuntu1) 17.1". Older ones do not speak the protocol.
            let first = place
                .ask(&format!("{quoted} --version"))?
                .lines()
                .next()?
                .to_string();
            let major: u32 = first
                .split_whitespace()
                .last()?
                .split('.')
                .next()?
                .parse()
                .ok()?;
            (major >= 14).then_some(path)
        }
        Adapter::LldbDap => {
            let plain = place.find("lldb-dap");
            // Ubuntu's numbered packages have no plain name.
            let numbered = || {
                (14..=40)
                    .rev()
                    .find_map(|n| place.find(&format!("lldb-dap-{n}")))
            };
            let apple = || {
                if cfg!(target_os = "macos") {
                    place.ask("xcrun --find lldb-dap")
                } else {
                    None
                }
            };
            match place {
                Place::Here => plain.or_else(numbered).or_else(apple),
                Place::Wsl(_) => plain.or_else(|| {
                    place.ask("ls /usr/bin/lldb-dap-* 2>/dev/null | sort -V | tail -n 1")
                }),
            }
        }
        Adapter::CodeLldb => {
            if !matches!(place, Place::Here) {
                return None;
            }
            // It comes with an editor extension, so that is where people have it.
            let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
            let name = if cfg!(windows) {
                "codelldb.exe"
            } else {
                "codelldb"
            };
            let extensions =
                [".vscode/extensions", ".cursor/extensions"].map(|f| Path::new(&home).join(f));
            let mut all: Vec<PathBuf> = extensions
                .iter()
                .flat_map(|f| std::fs::read_dir(f).into_iter().flatten().flatten())
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with("vadimcn.vscode-lldb-")
                })
                .map(|e| e.path().join("adapter").join(name))
                .filter(|p| p.is_file())
                .collect();
            all.sort();
            place
                .find("codelldb")
                .or_else(|| all.pop().map(|p| p.to_string_lossy().into_owned()))
        }
    }
}

/// A program under a debugger. Dropping it ends both.
pub struct Debugger {
    shared: Arc<Shared>,
    adapter: Adapter,
    group: Mutex<Group>,
    /// The program's input, removed at the end.
    input: Option<PathBuf>,
}

struct Shared {
    place: Place,
    adapter: Adapter,
    cwd: PathBuf,
    to: Mutex<Box<dyn Write + Send>>,
    state: Mutex<State>,
    events: Mutex<Sender<Event>>,
}

#[derive(Default)]
struct State {
    next: i64,
    waiting: HashMap<i64, Sender<Value>>,
    thread: i64,
    running: bool,
    /// After this, plain output is the program's. Before it, gdb is talking about itself.
    started: bool,
    ended: bool,
    can_set: bool,
    can: Can,
    at_entry: bool,
    /// The person asked for a stop. Each debugger calls that stop something else.
    pausing: bool,
    breakpoints: HashMap<PathBuf, Vec<Breakpoint>>,
    /// Breakpoint number and whether it found a line.
    placed: HashMap<PathBuf, Vec<(i64, bool)>>,
    run_to: Option<PathBuf>,
    frames: HashMap<i64, String>,
    parents: HashMap<i64, Parent>,
    /// Something was set since the stop. gdb reads the values of a scope once for each stop, and goes on giving the old ones.
    wrote: bool,
    /// Values at the last stop, and at this one.
    before: HashMap<String, String>,
    now: HashMap<String, String>,
    /// For each call of this stop: its thread, and whether it is the innermost one, where the processor stands.
    calls: HashMap<i64, (i64, bool)>,
    /// Registers read at this stop and at the last stop of each thread: thread, then call, then each register's value. The
    /// innermost call is also kept under [`INNERMOST`], so that a stop in another function is held against the one before.
    regs_now: HashMap<i64, Readings>,
    regs_last: HashMap<i64, Readings>,
    /// See [`Debugger::keep_registers`].
    keep_registers: bool,
}

/// The registers read in each call of one stop, by the key of the call.
type Readings = HashMap<String, HashMap<String, String>>;

/// Where the registers of the innermost call are kept, whichever function it is.
const INNERMOST: &str = "innermost";

impl State {
    /// Whether a register is not what it was at the last stop of its thread, and keeps it for the next stop. The innermost
    /// call is held against the innermost call of the stop before, since the processor went on from there. A call further
    /// out is held against the same call at the stop before. A call that was not read then has nothing to be held against.
    fn register_mark(&mut self, frame: i64, key: &str, value: &str) -> bool {
        let Some(call) = self.frames.get(&frame).cloned() else { return false };
        let (thread, innermost) = self.calls.get(&frame).copied().unwrap_or((self.thread, false));
        let changed = self.registers_before(frame).and_then(|r| r.get(key)).is_some_and(|old| old != value);
        let now = self.regs_now.entry(thread).or_default();
        if innermost {
            now.entry(INNERMOST.to_string()).or_default().insert(key.to_string(), value.to_string());
        }
        now.entry(call).or_default().insert(key.to_string(), value.to_string());
        changed
    }

    /// What the registers of a call are held against: what was read at the stop before, as [`State::register_mark`] says.
    /// None when nothing was read there.
    fn registers_before(&self, frame: i64) -> Option<&HashMap<String, String>> {
        let call = self.frames.get(&frame)?;
        let (thread, innermost) = self.calls.get(&frame).copied().unwrap_or((self.thread, false));
        let slot = if innermost { INNERMOST } else { call.as_str() };
        self.regs_last.get(&thread)?.get(slot)
    }

    /// A new stop: what was read at the one before is what the next marks are held against, and nothing older. `thread` is
    /// the thread of the stop before.
    fn registers_stopped(&mut self, thread: i64) {
        let mut now = std::mem::take(&mut self.regs_now);
        self.regs_last.insert(thread, now.remove(&thread).unwrap_or_default());
        self.regs_last.extend(now);
        self.calls.clear();
    }
}

/// What a variables reference stands for, so its parts can be named in C.
#[derive(Clone, Default)]
struct Parent {
    frame: i64,
    /// Empty for a scope.
    expression: String,
    type_name: String,
    key: String,
    registers: bool,
}

enum Event {
    Message(Value),
    Asked,
    Continued,
    Closed,
}

const ANSWER: Duration = Duration::from_secs(20);
/// The first start reads the symbols of libc, which takes a while on a cold disk.
const START: Duration = Duration::from_secs(90);

/// How long the program's last output may come after the word that it ended. gdb 17 took up to 21 ms here.
const LAST_WORDS: Duration = Duration::from_millis(300);

/// A start that is silent for this long may wait for the person. A whole start takes 0.3 s on a Mac.
const QUIET: Duration = Duration::from_secs(2);

/// macOS asks for the password before one program may look into another, and Apple's debugger is silent until it has an
/// answer. Nobody can see from here that the window is open, only that it can be.
const MAC_ASKS: &str = "macOS may be asking for your password, so that the debugger may look into your program. Look for its window, it can be behind this one.";
const MAC_WAITED: &str = "The debugger did not start. macOS may still be asking for your password, so that the debugger may look into your program. Answer in its window, then start again.";
const MAC_REFUSED: &str = "macOS did not let the debugger look into this program. If it asked for your password, start again and give it. macOS never allows this for its own programs.";

/// On a Mac with developer mode off the first start of a debugger asks for the password, and again when that answer is
/// hours old. With developer mode on it never asks.
fn mac_can_ask(adapter: Adapter, place: &Place) -> bool {
    cfg!(target_os = "macos")
        && adapter != Adapter::Gdb
        && place.ask("/usr/sbin/DevToolsSecurity -status").is_none_or(|said| !said.contains("enabled"))
}

/// Apple's words for a refusal name a log that nobody reads.
fn refusal(error: String) -> String {
    let mac = error.contains("Not allowed to attach to process") || error.contains("cannot get permission to debug processes");
    if mac { MAC_REFUSED.into() } else { error }
}

/// Looks until there is something. After `quiet` it calls `silent`, once. `None` when the time is over.
fn look_until<T>(limit: Duration, quiet: Duration, mut look: impl FnMut() -> Option<T>, silent: impl FnOnce()) -> Option<T> {
    let began = Instant::now();
    let mut silent = Some(silent);
    while began.elapsed() < limit {
        if let Some(found) = look() {
            return Some(found);
        }
        if began.elapsed() >= quiet
            && let Some(silent) = silent.take()
        {
            silent();
        }
    }
    None
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Debugger {
    /// Starts the program under the best debugger found. `on_event` is called from a thread of its own.
    pub fn launch(
        request: &DebugRequest,
        breakpoints: &[Breakpoint],
        on_event: impl FnMut(DebugEvent) + Send + 'static,
    ) -> Result<Debugger, String> {
        let place = place_of(&request.cwd);
        let Some((adapter, path)) = found(&place).into_iter().next() else {
            return Err(if cfg!(target_os = "macos") {
                "No debugger was found. Install Apple's command line tools: xcode-select --install"
                    .into()
            } else {
                "No debugger was found. On Ubuntu and in WSL: sudo apt install gdb (version 14 or newer)".into()
            });
        };
        start(place, adapter, &path, request, breakpoints, on_event)
    }

    /// The same with a debugger of your choice.
    pub fn launch_with(
        adapter: Adapter,
        request: &DebugRequest,
        breakpoints: &[Breakpoint],
        on_event: impl FnMut(DebugEvent) + Send + 'static,
    ) -> Result<Debugger, String> {
        let place = place_of(&request.cwd);
        let path = locate(&place, adapter).ok_or("This debugger was not found.")?;
        start(place, adapter, &path, request, breakpoints, on_event)
    }

    pub fn adapter(&self) -> Adapter {
        self.adapter
    }

    pub fn go(&self) -> Result<(), String> {
        self.shared.motion("continue")
    }

    pub fn pause(&self) -> Result<(), String> {
        let thread = {
            let mut state = lock(&self.shared.state);
            if !state.running {
                return Ok(());
            }
            state.pausing = true;
            state.thread.max(1)
        };
        self.shared
            .ask("pause", json!({ "threadId": thread }), ANSWER)
            .map(drop)
    }

    pub fn step_over(&self) -> Result<(), String> {
        self.shared.motion("next")
    }

    pub fn step_in(&self) -> Result<(), String> {
        self.shared.motion("stepIn")
    }

    pub fn step_out(&self) -> Result<(), String> {
        self.shared.motion("stepOut")
    }

    /// One instruction. A call is gone over as a whole.
    pub fn step_over_instruction(&self) -> Result<(), String> {
        self.shared.by_instruction("next")
    }

    /// One instruction, also into a call.
    pub fn step_in_instruction(&self) -> Result<(), String> {
        self.shared.by_instruction("stepIn")
    }

    pub fn can(&self) -> Can {
        lock(&self.shared.state).can
    }

    /// The machine code around an address while the program stands still: up to `before` instructions in front of it, and
    /// `after` from it on. Both are cut to [`MOST_INSTRUCTIONS`].
    pub fn disassemble(&self, address: u64, before: usize, after: usize) -> Result<Disassembly, String> {
        self.shared.disassemble(address, before.min(MOST_INSTRUCTIONS), after.clamp(1, MOST_INSTRUCTIONS))
    }

    /// Goes on until this line. Any other breakpoint on the way still stops it.
    pub fn run_to(&self, path: &Path, line: u32) -> Result<(), String> {
        let path = tidy(path);
        let mut list = lock(&self.shared.state)
            .breakpoints
            .get(&path)
            .cloned()
            .unwrap_or_default();
        list.push(Breakpoint {
            path: path.clone(),
            line,
            ..Breakpoint::default()
        });
        let placed = self.shared.place_breakpoints(&path, &list, ANSWER)?;
        lock(&self.shared.state).run_to = Some(path.clone());
        if placed.last() != Some(&true) {
            self.shared.forget_run_to();
            return Err(format!("There is no code to stop at on line {line}."));
        }
        self.go()
    }

    /// Replaces all breakpoints of one file. The answer says for each if there is code to stop at.
    pub fn set_breakpoints(&self, path: &Path, breakpoints: &[Breakpoint]) -> Vec<bool> {
        let path = tidy(path);
        let placed = self.shared.place_breakpoints(&path, breakpoints, ANSWER);
        lock(&self.shared.state)
            .breakpoints
            .insert(path, breakpoints.to_vec());
        let mut placed = placed.unwrap_or_default();
        placed.resize(breakpoints.len(), false);
        placed
    }

    /// What [`Debugger::set_breakpoints`] would answer now, for the ones given at the start too.
    pub fn breakpoints_placed(&self, path: &Path) -> Vec<bool> {
        lock(&self.shared.state)
            .placed
            .get(&tidy(path))
            .map(|l| l.iter().map(|(_, ok)| *ok).collect())
            .unwrap_or_default()
    }

    /// The calls that led here, innermost first. Empty while the program runs.
    pub fn stack(&self) -> Vec<StackFrame> {
        let thread = lock(&self.shared.state).thread;
        self.shared.stack(thread)
    }

    pub fn scopes(&self, frame: i64) -> Vec<Scope> {
        self.shared.scopes(frame)
    }

    /// The parts of a scope, a struct, an array or what a pointer points to. At most 1000.
    pub fn variables(&self, reference: i64) -> Vec<Variable> {
        self.shared.variables(reference)
    }

    /// The value of a C expression in a frame. It can change the program: `i = 3` sets i.
    pub fn evaluate(&self, text: &str, frame: i64) -> Result<Variable, String> {
        self.shared.evaluate(text, frame)
    }

    pub fn read_memory(&self, address: u64, len: usize) -> Result<Vec<u8>, String> {
        self.shared.read_memory(address, len)
    }

    /// The general registers of a call while the program stands still, with the program counter, the stack pointer and the
    /// flags among them. A value is marked as changed when it is not the one at the last stop: see [`Register::changed`].
    pub fn registers(&self, frame: i64) -> Result<Registers, String> {
        self.shared.registers(frame)
    }

    /// On: the registers of the innermost call are read at each stop, before the stop is told. So the next stop can mark
    /// what changed even when nobody read this one, as when F10 is held down. For a window whose tab Registers is open. Off
    /// at first, since it costs questions to the debugger at every stop.
    pub fn keep_registers(&self, on: bool) {
        lock(&self.shared.state).keep_registers = on;
    }

    /// The bytes at an address, or where an expression points, such as `&buf`, `$sp` or `0x7ffd1000`. An array is read where
    /// it lives. At most [`MOST_BYTES`]. A byte that cannot be read is None. An expression that could change the program,
    /// such as `i = 3` or a call, is not asked at all.
    pub fn memory(&self, place: &str, len: usize, frame: i64) -> Result<Memory, String> {
        self.shared.memory(place, len, frame)
    }

    /// Sets a variable found under `reference` and gives the value it has now.
    pub fn set_variable(&self, reference: i64, name: &str, value: &str) -> Result<String, String> {
        if !lock(&self.shared.state).can_set {
            return Err("This debugger cannot set variables.".into());
        }
        let body = if self.adapter == Adapter::Gdb {
            // gdb cannot find an array element by its name here, but it can set any C expression.
            let parent = lock(&self.shared.state)
                .parents
                .get(&reference)
                .cloned()
                .unwrap_or_default();
            let set = json!({ "expression": parent.part(name, true), "value": value, "frameId": parent.frame });
            lock(&self.shared.state).wrote = true;
            self.shared.ask("setExpression", set, ANSWER)?
        } else {
            self.shared.ask(
                "setVariable",
                json!({ "variablesReference": reference, "name": name, "value": value }),
                ANSWER,
            )?
        };
        Ok(clean_value(&string(&body, "value")))
    }

    /// Is the address in a block that was freed? Only known where glibc's debug symbols are, which gdb brings along.
    pub(crate) fn is_freed(&self, address: u64, frame: i64) -> bool {
        // glibc writes this secret next to the start of a freed block. Its own double free check reads it there.
        let Ok(key) = self.evaluate("(unsigned long)tcache_key", frame) else {
            return false;
        };
        let Some(key) = key.value.parse::<u64>().ok().filter(|k| *k != 0) else {
            return false;
        };
        let Ok(bytes) = self.read_memory(address, 16) else {
            return false;
        };
        bytes
            .get(8..16)
            .and_then(|b| b.try_into().ok())
            .map(u64::from_le_bytes)
            == Some(key)
    }

    /// Is the address part of the program file or of a library, and not of the heap?
    pub(crate) fn is_static(&self, address: u64, frame: i64) -> bool {
        let (command, none) = match self.adapter {
            Adapter::Gdb => (format!("info symbol {address:#x}"), "No symbol matches"),
            _ => (format!("`image lookup -a {address:#x}"), "error:"),
        };
        if let Ok(body) = self.shared.ask(
            "evaluate",
            json!({ "expression": command, "frameId": frame, "context": "repl" }),
            ANSWER,
        ) {
            let text = string(&body, "result");
            if !text.trim().is_empty() && !text.contains(none) {
                return true;
            }
        }
        // Text in quotes has no symbol of its own. It sits below the end of the program's data, near the code.
        let edge = |name: &str| {
            self.evaluate(&format!("&{name}"), frame)
                .ok()
                .and_then(|v| v.points_to)
        };
        match (edge("main"), edge("_end")) {
            (Some(main), Some(end)) => address < end && address >> 24 == main >> 24,
            // Windows programs have no such mark, but their heap is never near the code.
            (Some(main), None) => cfg!(windows) && address.abs_diff(main) < 16 * 1024 * 1024,
            _ => false,
        }
    }

    /// The stack from the innermost frame up to its far end. Below the first number nothing is in use.
    pub(crate) fn stack_range(&self, frame: i64) -> Option<(u64, u64)> {
        let address = |text: &str| {
            self.evaluate(text, frame)
                .ok()
                .and_then(|v| v.points_to.or_else(|| hex(&v.value)))
        };
        let start = address("$sp")?;
        // Windows puts the heap close to the stack, and gdb can read where the stack ends there.
        // Elsewhere 8 MB is the usual limit, and nothing else is that near.
        let end = if cfg!(windows) && self.shared.place == Place::Here {
            address("$_tlb->current_top_of_stack")
        } else {
            None
        };
        Some((
            start,
            end.filter(|e| *e > start)
                .unwrap_or(start + 8 * 1024 * 1024),
        ))
    }
}

impl Drop for Debugger {
    fn drop(&mut self) {
        let ended = lock(&self.shared.state).ended;
        let mut group = lock(&self.group);
        if !ended {
            // Asked nicely, the debugger ends the program itself. The kill that follows is for when it does not.
            let _ = self
                .shared
                .send("disconnect", json!({ "terminateDebuggee": true }));
        }
        group.wait(Duration::from_secs(1));
        group.kill();
        if let Some(input) = &self.input {
            let _ = std::fs::remove_file(input);
        }
    }
}

fn start(
    place: Place,
    adapter: Adapter,
    path: &str,
    request: &DebugRequest,
    breakpoints: &[Breakpoint],
    on_event: impl FnMut(DebugEvent) + Send + 'static,
) -> Result<Debugger, String> {
    let Some(program) = crate::source::program(&request.program) else {
        return Err(format!(
            "{} is not there. Build the program first.",
            request.program.display()
        ));
    };
    let request = &DebugRequest {
        program,
        ..request.clone()
    };
    let mut input = None;
    let mut theirs = String::new();
    if !request.stdin.is_empty() {
        let (name, ours) = place.temp("in");
        std::fs::write(&ours, &request.stdin)
            .map_err(|e| format!("The input could not be written: {e}"))?;
        (theirs, input) = (name, Some(ours));
    }
    // Fetching debug files for libc from the network would make the first start take minutes.
    let env = [("DEBUGINFOD_URLS".to_string(), String::new())];
    let mut args: Vec<String> = Vec::new();
    let mut late_notice = None;
    let mut listener = None;
    match adapter {
        Adapter::Gdb => {
            args.extend(["-q", "-nx", "--interpreter=dap"].map(String::from));
            for (name, value) in request.env.iter().filter(|(_, v)| !v.contains('\n')) {
                args.extend(["-iex".into(), format!("set environment {name}={value}")]);
            }
            if !theirs.is_empty() {
                if cfg!(windows) && place == Place::Here {
                    late_notice = Some(
                        "gdb on Windows cannot give the program its input. Use WSL for that.\n",
                    );
                } else {
                    // gdb runs the program through this one line, which opens the file as input.
                    // The file is a word of its own, so a space or a quote in its name does no harm.
                    args.extend([
                        "-iex".into(),
                        format!(
                            "set exec-wrapper sh -c 'f=$1; shift; exec \"$@\" < \"$f\"' sh {}",
                            crate::wsl::quote(&theirs)
                        ),
                    ]);
                }
            }
        }
        Adapter::LldbDap => {}
        Adapter::CodeLldb => {
            let open = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
            let port = open.local_addr().map_err(|e| e.to_string())?.port();
            args.extend(["--connect".to_string(), port.to_string()]);
            listener = Some(open);
        }
    }
    let crate::wsl::Ready { mut cmd, stop } = place.command(path, &args, &request.cwd, &env);
    if listener.is_some() {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    } else {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
    }
    let mut group =
        Group::spawn(cmd, stop).map_err(|e| format!("The debugger could not start: {e}"))?;
    let (from, to): (Box<dyn Read + Send>, Box<dyn Write + Send>) = if let Some(open) = listener {
        let stream = wait_for(&open, &mut group)?;
        (
            Box::new(stream.try_clone().map_err(|e| e.to_string())?),
            Box::new(stream),
        )
    } else {
        match (group.child.stdout.take(), group.child.stdin.take()) {
            (Some(out), Some(input)) => (Box::new(out), Box::new(input)),
            _ => return Err("The debugger could not be reached.".into()),
        }
    };

    let (events, incoming) = mpsc::channel();
    let shared = Arc::new(Shared {
        place,
        adapter,
        cwd: request.cwd.clone(),
        to: Mutex::new(to),
        state: Mutex::new(State {
            thread: 1,
            ..State::default()
        }),
        events: Mutex::new(events.clone()),
    });
    let (ready, initialized) = mpsc::channel();
    {
        let shared = shared.clone();
        std::thread::spawn(move || read_messages(from, &shared, &events, &ready));
    }
    {
        let shared = shared.clone();
        std::thread::spawn(move || deliver(&shared, &incoming, on_event));
    }
    // From here on a failure drops this, which ends the debugger.
    let debugger = Debugger {
        shared: shared.clone(),
        adapter,
        group: Mutex::new(group),
        input,
    };
    if let Some(text) = late_notice {
        let _ = lock(&shared.events).send(Event::Message(
            json!({ "event": "output", "body": { "category": "console", "output": text } }),
        ));
    }
    debugger.begin(request, breakpoints, &theirs, &initialized)?;
    Ok(debugger)
}

fn wait_for(
    listener: &std::net::TcpListener,
    group: &mut Group,
) -> Result<std::net::TcpStream, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until && group.ended().is_none() {
        if let Ok((stream, _)) = listener.accept() {
            stream.set_nonblocking(false).map_err(|e| e.to_string())?;
            return Ok(stream);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Err("The debugger did not answer.".into())
}

impl Debugger {
    fn begin(
        &self,
        request: &DebugRequest,
        breakpoints: &[Breakpoint],
        input: &str,
        initialized: &Receiver<()>,
    ) -> Result<(), String> {
        let shared = &self.shared;
        let hello = json!({
            "clientID": "kernel", "adapterID": "kernel", "pathFormat": "path",
            "linesStartAt1": true, "columnsStartAt1": true, "supportsVariableType": true, "supportsMemoryReferences": true,
        });
        let able = shared.ask("initialize", hello, START)?;
        {
            let yes = |name: &str| able[name] == json!(true);
            let mut state = lock(&shared.state);
            state.can_set = yes("supportsSetVariable");
            state.can = Can {
                disassemble: yes("supportsDisassembleRequest"),
                step_instruction: yes("supportsSteppingGranularity"),
                instruction_breakpoints: yes("supportsInstructionBreakpoints"),
            };
        }

        let program = shared.place.path(&request.program);
        let mut launch = json!({ "program": program, "args": request.args, "cwd": shared.place.path(&request.cwd) });
        let pairs: serde_json::Map<String, Value> = request
            .env
            .iter()
            .map(|(k, v)| (k.clone(), json!(v)))
            .collect();
        // Without a file lldb leaves the program waiting for a keyboard that nobody has.
        let windows = cfg!(windows) && shared.place == Place::Here;
        let input = if input.is_empty() && !windows {
            "/dev/null"
        } else {
            input
        };
        match self.adapter {
            // Set when gdb started. Given here, gdb would first throw away PATH, HOME and all the rest.
            Adapter::Gdb => {}
            Adapter::LldbDap => {
                launch["env"] = request
                    .env
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
                if !input.is_empty() {
                    launch["initCommands"] =
                        json!([format!("settings set target.input-path \"{input}\"")]);
                }
            }
            Adapter::CodeLldb => {
                launch["env"] = json!(pairs);
                launch["terminal"] = json!("console");
                if !input.is_empty() {
                    launch["stdio"] = json!([input, null, null]);
                }
            }
        }
        // Some adapters answer this only after the breakpoints are in, and Apple's before that.
        let launched = shared.send("launch", launch)?;
        let mut answer = None;
        let mut asked = false;
        let ready = look_until(
            START,
            QUIET,
            || {
                if initialized.recv_timeout(Duration::from_millis(50)).is_ok() {
                    return Some(Ok(()));
                }
                if answer.is_none() {
                    answer = launched.try_recv().ok();
                }
                if let Some(Err(error)) = answer.as_ref().map(result) {
                    return Some(Err(refusal(error)));
                }
                let ended = lock(&shared.state).ended;
                ended.then(|| Err("The debugger stopped before the program started.".into()))
            },
            || {
                asked = mac_can_ask(self.adapter, &shared.place);
                if asked {
                    let _ = lock(&shared.events).send(Event::Asked);
                }
            },
        );
        let late = if asked { MAC_WAITED } else { "The debugger took too long to start." };
        ready.unwrap_or(Err(late.into()))?;
        let begun = self.place_and_go(request, breakpoints);
        // When the program did not start, that is the reason for all that went wrong after it.
        let answer = match (answer, &begun) {
            (Some(answer), _) => Some(answer),
            (None, Ok(())) => launched.recv_timeout(START).ok(),
            (None, Err(_)) => launched.try_recv().ok(),
        };
        if let Some(answer) = &answer {
            result(answer).map_err(refusal)?;
        }
        begun?;
        answer.map(drop).ok_or_else(|| "The program did not start.".into())
    }

    fn place_and_go(&self, request: &DebugRequest, breakpoints: &[Breakpoint]) -> Result<(), String> {
        let shared = &self.shared;
        let mut files: Vec<PathBuf> = Vec::new();
        for b in breakpoints {
            let path = tidy(&b.path);
            if !files.contains(&path) {
                files.push(path);
            }
        }
        for path in files {
            let list: Vec<Breakpoint> = breakpoints
                .iter()
                .filter(|b| tidy(&b.path) == path)
                .cloned()
                .collect();
            shared.place_breakpoints(&path, &list, START)?;
            lock(&shared.state).breakpoints.insert(path, list);
        }
        if request.stop_at_entry {
            shared.ask(
                "setFunctionBreakpoints",
                json!({ "breakpoints": [{ "name": "main" }] }),
                START,
            )?;
            lock(&shared.state).at_entry = true;
        }
        {
            let mut state = lock(&shared.state);
            (state.started, state.running) = (true, true);
        }
        shared.ask("configurationDone", json!({}), START).map(drop)
    }
}

/// Splits the stream into messages. Answers go to who asked, the rest to the event thread.
fn read_messages(
    from: Box<dyn Read + Send>,
    shared: &Shared,
    events: &Sender<Event>,
    ready: &Sender<()>,
) {
    let mut from = BufReader::new(from);
    while let Some(message) = next_message(&mut from) {
        if message["type"] == "response" {
            let waiting = message["request_seq"]
                .as_i64()
                .and_then(|seq| lock(&shared.state).waiting.remove(&seq));
            if let Some(waiting) = waiting {
                let _ = waiting.send(message);
            }
        } else if message["event"] == "initialized" {
            let _ = ready.send(());
        } else if message["type"] == "event" && events.send(Event::Message(message)).is_err() {
            break;
        }
    }
    let mut state = lock(&shared.state);
    state.ended = true;
    // Dropping these wakes everyone who still waits.
    state.waiting.clear();
    drop(state);
    let _ = events.send(Event::Closed);
}

fn next_message(from: &mut impl BufRead) -> Option<Value> {
    loop {
        let mut length = None;
        loop {
            let mut line = Vec::new();
            if from.read_until(b'\n', &mut line).ok()? == 0 {
                return None;
            }
            let line = String::from_utf8_lossy(&line).trim().to_string();
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse::<usize>().ok();
            }
        }
        // A blank line alone is noise. A length beyond reason means the stream is broken.
        let Some(length) = length else { continue };
        if length > 256 * 1024 * 1024 {
            return None;
        }
        let mut body = vec![0; length];
        from.read_exact(&mut body).ok()?;
        if let Ok(message) = serde_json::from_slice(&body) {
            return Some(message);
        }
    }
}

/// Hands the events over one by one, in order. It asks for the stack itself, which the reading thread must not do.
fn deliver(shared: &Shared, incoming: &Receiver<Event>, mut on_event: impl FnMut(DebugEvent)) {
    let mut done = false;
    // gdb hands over the program's last lines a moment after it says that the program is gone.
    // `Ended` waits this long for them, since a window lets go of the debugger when it hears it.
    let mut last_words: Option<Instant> = None;
    loop {
        let event = match last_words {
            Some(until) => match incoming.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(event) => event,
                Err(error) => {
                    (last_words, done) = (None, true);
                    on_event(DebugEvent::Ended);
                    if error == mpsc::RecvTimeoutError::Disconnected {
                        return;
                    }
                    continue;
                }
            },
            None => match incoming.recv() {
                Ok(event) => event,
                Err(_) => return,
            },
        };
        let message = match event {
            Event::Asked => {
                on_event(DebugEvent::Asked(MAC_ASKS.into()));
                continue;
            }
            Event::Continued => {
                on_event(DebugEvent::Continued);
                continue;
            }
            Event::Closed => {
                if !done {
                    on_event(DebugEvent::Ended);
                }
                return;
            }
            Event::Message(message) => message,
        };
        let body = &message["body"];
        match message["event"].as_str().unwrap_or_default() {
            "stopped" => on_event(shared.stopped(body)),
            "continued" => {
                let mut state = lock(&shared.state);
                let news = !std::mem::replace(&mut state.running, true);
                drop(state);
                if news {
                    on_event(DebugEvent::Continued);
                }
            }
            "output" => {
                let started = lock(&shared.state).started;
                let category = match string(body, "category").as_str() {
                    "telemetry" => continue,
                    "stdout" if !started => "console".into(),
                    "" => "console".into(),
                    other => other.to_string(),
                };
                let mut text = string(body, "output");
                // gdb sends a log breakpoint's text with no line end.
                if category == "console" && !text.ends_with('\n') {
                    text.push('\n');
                }
                on_event(DebugEvent::Output { category, text });
            }
            "breakpoint" => shared.breakpoint_moved(&body["breakpoint"]),
            "exited" => on_event(DebugEvent::Exited(
                body["exitCode"]
                    .as_i64()
                    .and_then(|c| i32::try_from(c).ok())
                    .unwrap_or(-1),
            )),
            "terminated" if !done && last_words.is_none() => {
                lock(&shared.state).running = false;
                last_words = Some(Instant::now() + LAST_WORDS);
            }
            _ => {}
        }
    }
}

fn string(value: &Value, name: &str) -> String {
    value[name].as_str().unwrap_or_default().to_string()
}

fn result(answer: &Value) -> Result<Value, String> {
    if answer["success"] == json!(true) {
        return Ok(answer["body"].clone());
    }
    let long = answer["body"]["error"]["format"].as_str();
    let message = long
        .or(answer["message"].as_str())
        .unwrap_or("The debugger refused, and did not say why.");
    Err(message.trim().to_string())
}

/// `0x00007ffe…` is `0x7ffe…`, and a struct's "Node @ 0x…" says nothing a person needs.
fn clean_value(value: &str) -> String {
    let Some(rest) = value.strip_prefix("0x") else {
        let compound = value
            .split_once(" @ 0x")
            .is_some_and(|(_, a)| a.bytes().all(|b| b.is_ascii_hexdigit()));
        return if compound {
            String::new()
        } else {
            value.to_string()
        };
    };
    let digits = rest.trim_start_matches('0');
    if digits.chars().next().is_some_and(|c| c.is_ascii_hexdigit()) {
        format!("0x{digits}")
    } else {
        format!("0x0{digits}")
    }
}

/// The number at the start of `0x7ffe… <total>`.
fn hex(text: &str) -> Option<u64> {
    let digits = text
        .trim()
        .strip_prefix("0x")
        .or_else(|| text.trim().strip_prefix("0X"))?;
    let end = digits
        .find(|c: char| !c.is_ascii_hexdigit())
        .unwrap_or(digits.len());
    u64::from_str_radix(&digits[..end], 16).ok()
}

impl Shared {
    fn send(&self, command: &str, arguments: Value) -> Result<Receiver<Value>, String> {
        let (sender, answer) = mpsc::channel();
        let seq = {
            let mut state = lock(&self.state);
            if state.ended {
                return Err("The program is no longer running.".into());
            }
            state.next += 1;
            let seq = state.next;
            state.waiting.insert(seq, sender);
            seq
        };
        let body =
            json!({ "seq": seq, "type": "request", "command": command, "arguments": arguments })
                .to_string();
        let mut to = lock(&self.to);
        let sent =
            write!(to, "Content-Length: {}\r\n\r\n{body}", body.len()).and_then(|()| to.flush());
        sent.map_err(|_| "The debugger is gone.".to_string())?;
        Ok(answer)
    }

    fn ask(&self, command: &str, arguments: Value, limit: Duration) -> Result<Value, String> {
        let answer = self.send(command, arguments)?;
        match answer.recv_timeout(limit) {
            Ok(answer) => result(&answer),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                Err("The debugger did not answer in time.".into())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err("The program is no longer running.".into())
            }
        }
    }

    fn motion(&self, command: &str) -> Result<(), String> {
        self.motion_with(command, json!({}))
    }

    fn motion_with(&self, command: &str, mut arguments: Value) -> Result<(), String> {
        let thread = {
            let mut state = lock(&self.state);
            if state.running {
                return Err("The program is already running.".into());
            }
            state.running = true;
            state.thread
        };
        // Said before the request goes out, so it always comes before the next stop.
        let _ = lock(&self.events).send(Event::Continued);
        arguments["threadId"] = json!(thread);
        let done = self.ask(command, arguments, ANSWER);
        if done.is_err() {
            lock(&self.state).running = false;
        }
        done.map(drop)
    }

    /// A step of one instruction. A debugger that cannot do that is not asked at all: it would step a whole line instead.
    fn by_instruction(&self, command: &str) -> Result<(), String> {
        if !lock(&self.state).can.step_instruction {
            return Err("This debugger cannot step one instruction, so it did not step. It would have stepped a whole line.".into());
        }
        self.motion_with(command, json!({ "granularity": "instruction" }))
    }

    fn disassemble(&self, address: u64, before: usize, after: usize) -> Result<Disassembly, String> {
        let (can, running) = {
            let state = lock(&self.state);
            (state.can.disassemble, state.running)
        };
        if !can {
            return Err("This debugger cannot read machine code.".into());
        }
        if running {
            return Err("The program runs. Its machine code can be read while it stands still.".into());
        }
        let from_here = self.read_from(address, after).map_err(|e| nothing_at(address, e))?;
        let function = self.function_of(address);
        let (mut list, no_before) = match before {
            0 => (vec![], None),
            _ => match self.before(address, before, function.as_ref()) {
                Ok(list) => (list, None),
                Err(why) => (vec![], Some(why)),
            },
        };
        list.extend(from_here);
        name_them(&mut list, function);
        let at = list.iter().position(|i| i.address == address);
        Ok(Disassembly { instructions: list, at, no_before })
    }

    /// `count` instructions from `address` on. Near the end of what can be read fewer come, since a whole answer would be an
    /// error.
    fn read_from(&self, address: u64, count: usize) -> Result<Vec<Instruction>, String> {
        let mut count = count.max(1);
        loop {
            let asked = json!({ "memoryReference": format!("{address:#x}"), "instructionOffset": 0, "instructionCount": count, "resolveSymbols": true });
            match self.ask("disassemble", asked, ANSWER) {
                Ok(body) => return Ok(instructions(&body, &self.place, &self.cwd)),
                Err(e) if count == 1 || !e.to_lowercase().contains("memory") => return Err(e),
                Err(_) => count = (count / 4).max(1),
            }
        }
    }

    /// The function that holds an address, and where it begins.
    fn function_of(&self, address: u64) -> Option<(String, u64)> {
        let (command, read): (String, fn(&str, u64) -> Option<(String, u64)>) = match self.adapter {
            Adapter::Gdb => (format!("info symbol {address:#x}"), gdb_symbol),
            _ => (format!("`image lookup -a {address:#x}"), lldb_symbol),
        };
        let body = self.ask("evaluate", json!({ "expression": command, "context": "repl" }), ANSWER).ok()?;
        read(&string(&body, "result"), address)
    }

    /// Up to `count` instructions that end where `address` begins. On most machines an instruction can only be read from its own
    /// first byte, so they are read from the start of their function. Without one they are read from a few places a little
    /// before, and kept only from where two readings meet; see [`agreed`]. Else the words why none are shown. gdb 17 does not go
    /// back by itself: it answers an instructionOffset below 0 with instructions from the address on.
    fn before(&self, address: u64, count: usize, function: Option<&(String, u64)>) -> Result<Vec<Instruction>, &'static str> {
        let tail = |mut list: Vec<Instruction>, n: usize| list.split_off(list.len().saturating_sub(n));
        let near = |start: &u64| address.checked_sub(*start).is_some_and(|d| d <= FUNCTION_BYTES);
        if let Some((_, start)) = function.filter(|(_, start)| near(start))
            && let Some(list) = self.between(*start, address)
        {
            return Ok(tail(list, count));
        }
        let readings: Vec<Vec<Instruction>> = [52, 48, 44, 40, 36, 32].iter().filter_map(|back| self.between(address.checked_sub(*back)?, address)).collect();
        match agreed(&readings) {
            Some(list) => Ok(tail(list, count)),
            None => Err(if function.is_some() { BEFORE_FAR } else { BEFORE_UNKNOWN }),
        }
    }

    /// The instructions from `start` that end exactly where `end` begins. None when they do not meet it.
    fn between(&self, start: u64, end: u64) -> Option<Vec<Instruction>> {
        let mut out: Vec<Instruction> = vec![];
        let mut at = start;
        // Few instructions are one byte long, so half a count for each byte left reaches the end in one or two asks.
        for _ in 0..8 {
            if at >= end {
                break;
            }
            let left = usize::try_from(end - at).ok()?;
            let got = self.read_from(at, (left / 2 + 1).min(4096)).ok()?;
            if got.is_empty() {
                return None;
            }
            for i in got {
                let length = i.bytes.len() as u64;
                if i.address != at || length == 0 || i.unreadable {
                    return None;
                }
                at += length;
                out.push(i);
                if at >= end {
                    break;
                }
            }
        }
        (at == end).then_some(out)
    }

    fn stopped(&self, body: &Value) -> DebugEvent {
        let thread = body["threadId"].as_i64().unwrap_or(1);
        let (entry, run_to, pausing) = {
            let mut state = lock(&self.state);
            let last = state.thread;
            state.registers_stopped(last);
            (state.thread, state.running) = (thread, false);
            state.frames.clear();
            state.parents.clear();
            state.wrote = false;
            let now = std::mem::take(&mut state.now);
            state.before.extend(now);
            (
                std::mem::take(&mut state.at_entry),
                state.run_to.is_some(),
                std::mem::take(&mut state.pausing),
            )
        };
        if entry {
            let _ = self.ask(
                "setFunctionBreakpoints",
                json!({ "breakpoints": [] }),
                ANSWER,
            );
        }
        if run_to {
            self.forget_run_to();
        }
        let (thread, stack) = self.own_thread(thread);
        // Read before the stop is told, so that the next stop has them to be held against even when nobody looks at this one.
        if let Some(inner) = stack.first().filter(|_| lock(&self.state).keep_registers) {
            let _ = self.registers(inner.id);
        }
        let top = stack.iter().find(|f| f.yours).or(stack.first());
        let (path, line) = top.map(|f| (f.path.clone(), f.line)).unwrap_or_default();
        let raw = string(body, "reason");
        // gdb and lldb put the name of the signal in different fields.
        let words = [string(body, "description"), string(body, "text")].join(" ");
        let signal = words
            .split(|c: char| !c.is_ascii_alphanumeric())
            .find(|w| w.len() > 3 && w.starts_with("SIG"));
        let reason = match (signal, raw.as_str()) {
            (Some("SIGINT" | "SIGSTOP"), _) => "pause".to_string(),
            (None, "stopped" | "signal" | "exception" | "") if pausing => "pause".to_string(),
            (Some(signal), _) => signal.to_string(),
            (None, "breakpoint" | "function breakpoint") if entry => "entry".to_string(),
            (None, "function breakpoint") => "breakpoint".to_string(),
            (None, "") => "stopped".to_string(),
            (None, _) if words.contains("EXC_BAD_ACCESS") => "SIGSEGV".to_string(),
            (None, "signal" | "exception") => self.signal(&stack).unwrap_or(raw),
            (None, other) => other.to_string(),
        };
        DebugEvent::Stopped {
            reason,
            thread,
            path,
            line,
        }
    }

    /// On Windows a pause stops in a helper thread of the system. The person wants to see a thread of their own.
    fn own_thread(&self, thread: i64) -> (i64, Vec<StackFrame>) {
        let stack = self.stack(thread);
        if stack.iter().any(|f| f.yours) {
            return (thread, stack);
        }
        let all = self.ask("threads", json!({}), ANSWER).unwrap_or_default();
        let others = all["threads"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t["id"].as_i64())
            .filter(|id| *id != thread)
            .take(16);
        for id in others {
            let stack = self.stack(id);
            if stack.iter().any(|f| f.yours) {
                lock(&self.state).thread = id;
                return (id, stack);
            }
        }
        (thread, stack)
    }

    /// gdb says that a signal came, but not which one. It knows when asked.
    fn signal(&self, stack: &[StackFrame]) -> Option<String> {
        let frame = stack.first()?.id;
        let ask = |text: &str| self.evaluate(text, frame).ok().map(|v| v.value);
        // The first is Linux's. Windows has names instead.
        let number = ask("$_siginfo.si_signo").or_else(|| ask("$_siginfo.ExceptionCode"))?;
        let name = match number.as_str() {
            "2" => "pause",
            "4" | "ILLEGAL_INSTRUCTION" => "SIGILL",
            "5" => "SIGTRAP",
            "6" => "SIGABRT",
            "7" => "SIGBUS",
            "8" | "INTEGER_DIVIDE_BY_ZERO" => "SIGFPE",
            "11" | "ACCESS_VIOLATION" | "STACK_OVERFLOW" => "SIGSEGV",
            "13" => "SIGPIPE",
            _ => return None,
        };
        Some(name.to_string())
    }

    fn forget_run_to(&self) {
        let (path, list) = {
            let mut state = lock(&self.state);
            let Some(path) = state.run_to.take() else {
                return;
            };
            let list = state.breakpoints.get(&path).cloned().unwrap_or_default();
            (path, list)
        };
        let _ = self.place_breakpoints(&path, &list, ANSWER);
    }

    fn place_breakpoints(
        &self,
        path: &Path,
        list: &[Breakpoint],
        limit: Duration,
    ) -> Result<Vec<bool>, String> {
        let lines: Vec<Value> = list
            .iter()
            .map(|b| {
                let mut one = json!({ "line": b.line });
                for (name, text) in [("condition", &b.condition), ("logMessage", &b.log)] {
                    if let Some(text) = text.as_ref().filter(|t| !t.trim().is_empty()) {
                        one[name] = json!(text);
                    }
                }
                one
            })
            .collect();
        let body = self.ask(
            "setBreakpoints",
            json!({ "source": { "path": self.place.path(path) }, "breakpoints": lines }),
            limit,
        )?;
        let answers = body["breakpoints"].as_array().cloned().unwrap_or_default();
        let placed: Vec<(i64, bool)> = answers
            .iter()
            .map(|b| (b["id"].as_i64().unwrap_or(-1), b["verified"] == json!(true)))
            .collect();
        let verified = placed.iter().map(|(_, ok)| *ok).collect();
        lock(&self.state).placed.insert(path.to_path_buf(), placed);
        Ok(verified)
    }

    /// Before the program is loaded no line is known, so the debugger says later which ones it found.
    fn breakpoint_moved(&self, breakpoint: &Value) {
        let Some(id) = breakpoint["id"].as_i64() else {
            return;
        };
        let verified = breakpoint["verified"] == json!(true);
        for (known, ok) in lock(&self.state).placed.values_mut().flatten() {
            if *known == id {
                *ok = verified;
            }
        }
    }

    fn stack(&self, thread: i64) -> Vec<StackFrame> {
        let Ok(body) = self.ask(
            "stackTrace",
            json!({ "threadId": thread, "startFrame": 0, "levels": 200 }),
            ANSWER,
        ) else {
            return vec![];
        };
        let frames = body["stackFrames"].as_array().cloned().unwrap_or_default();
        let count = frames.len();
        let mut state = lock(&self.state);
        frames
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let source = f["source"]["path"].as_str().unwrap_or_default();
                // lldb gives code without a source file the name "program`function".
                let path = if source.is_empty() || source.contains('`') {
                    PathBuf::new()
                } else {
                    tidy(&self.place.back(source))
                };
                let frame = StackFrame {
                    id: f["id"].as_i64().unwrap_or(0),
                    function: string(f, "name"),
                    instruction_pointer: f["instructionPointerReference"].as_str().and_then(address),
                    yours: yours(&path, &self.cwd),
                    line: f["line"]
                        .as_u64()
                        .and_then(|l| u32::try_from(l).ok())
                        .filter(|_| !path.as_os_str().is_empty())
                        .unwrap_or(0),
                    path,
                };
                // Counted from main up, so a frame keeps its name when it calls something.
                state
                    .frames
                    .insert(frame.id, format!("{}:{}", count - i, frame.function));
                state.calls.insert(frame.id, (thread, i == 0));
                frame
            })
            .collect()
    }

    fn scopes(&self, frame: i64) -> Vec<Scope> {
        let Ok(body) = self.ask("scopes", json!({ "frameId": frame }), ANSWER) else {
            return vec![];
        };
        let mut state = lock(&self.state);
        let key = state.frames.get(&frame).cloned().unwrap_or_default();
        let scopes = body["scopes"].as_array().cloned().unwrap_or_default();
        scopes
            .iter()
            .map(|s| {
                let scope = Scope {
                    name: string(s, "name"),
                    reference: s["variablesReference"].as_i64().unwrap_or(0),
                    expensive: s["expensive"] == json!(true),
                };
                let registers = s["presentationHint"] == "registers" || scope.name == "Registers";
                // Registers are held apart from values, by call and thread; see [`State::register_mark`].
                let key = if registers { "registers".to_string() } else { key.clone() };
                state.parents.insert(
                    scope.reference,
                    Parent {
                        frame,
                        key,
                        registers,
                        ..Parent::default()
                    },
                );
                scope
            })
            .collect()
    }

    fn variables(&self, reference: i64) -> Vec<Variable> {
        if reference == 0 {
            return vec![];
        }
        let parent = lock(&self.state)
            .parents
            .get(&reference)
            .cloned()
            .unwrap_or_default();
        // No "start" or "count": not every adapter takes them without a kind.
        let Ok(body) = self.ask(
            "variables",
            json!({ "variablesReference": reference }),
            ANSWER,
        ) else {
            return vec![];
        };
        let all = body["variables"].as_array().cloned().unwrap_or_default();
        let wrote = self.adapter == Adapter::Gdb && lock(&self.state).wrote;
        let mut seen = Vec::new();
        let mut out = Vec::new();
        for v in all.iter().take(1000) {
            let raw = string(v, "name");
            let digits = !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit());
            let name = if digits { format!("[{raw}]") } else { raw };
            // lldb offers a name of its own, but `*(head).next` is not C for what it means.
            let expression = parent.part(&name, self.adapter == Adapter::Gdb);
            // An inner variable hides an outer one of the same name, and C can only name the inner one.
            let hidden = parent.expression.is_empty() && seen.contains(&name);
            seen.push(name.clone());
            let ask = !hidden && !parent.registers && out.len() < 64;
            // After something was set, each value is read anew by its name in C.
            if wrote && ask {
                let body = json!({ "expression": expression, "frameId": parent.frame, "context": "watch" });
                if let Ok(new) = self.ask("evaluate", body, ANSWER) {
                    out.push(self.variable(name, &new, "result", &expression, &parent, ask));
                    continue;
                }
            }
            out.push(self.variable(name, v, "value", &expression, &parent, ask));
        }
        out
    }

    /// `ask` allows one more question to the debugger, for the address.
    fn variable(
        &self,
        name: String,
        v: &Value,
        value: &str,
        expression: &str,
        parent: &Parent,
        ask: bool,
    ) -> Variable {
        let type_name = string(v, "type");
        let raw = string(v, value);
        let reference = v["variablesReference"].as_i64().unwrap_or(0);
        let memory = v["memoryReference"].as_str().and_then(hex);
        let pointer = is_pointer(&type_name);
        let gdb = self.adapter == Adapter::Gdb;
        // gdb's memory reference is where a pointer points. The others give where the variable lives.
        let points_to = pointer
            .then(|| {
                if gdb {
                    memory.or_else(|| hex(&raw))
                } else {
                    hex(&raw)
                }
            })
            .flatten();
        let address = if !gdb {
            memory
        } else if ask {
            let body = json!({ "expression": format!("&({expression})"), "frameId": parent.frame, "context": "watch" });
            let found = self.ask("evaluate", body, ANSWER).ok();
            found.and_then(|b| hex(&string(&b, "result")))
        } else {
            None
        };
        let value = clean_value(&raw);
        let key = format!("{}/{name}", parent.key);
        let mut state = lock(&self.state);
        let changed = if parent.registers {
            state.register_mark(parent.frame, &key, &value)
        } else {
            let changed = state.before.get(&key).is_some_and(|old| *old != value);
            state.now.insert(key.clone(), value.clone());
            changed
        };
        if reference != 0 {
            let part = Parent {
                frame: parent.frame,
                expression: expression.to_string(),
                type_name: type_name.clone(),
                key,
                registers: parent.registers,
            };
            state.parents.insert(reference, part);
        }
        Variable {
            name,
            value,
            type_name,
            reference,
            address,
            changed,
            points_to,
            expression: expression.to_string(),
        }
    }

    fn evaluate(&self, text: &str, frame: i64) -> Result<Variable, String> {
        if writes(text) {
            lock(&self.state).wrote = true;
        }
        let body = self.ask(
            "evaluate",
            json!({ "expression": text, "frameId": frame, "context": "watch" }),
            ANSWER,
        )?;
        let key = lock(&self.state)
            .frames
            .get(&frame)
            .map(|f| format!("{f}/watch"))
            .unwrap_or_default();
        let parent = Parent {
            frame,
            key,
            ..Parent::default()
        };
        // Taking the address of `i = 3` or `f(2)` would run it a second time.
        let plain = text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.->[]*() &".contains(&b))
            && !text.contains("--")
            && !calls(text);
        Ok(self.variable(text.to_string(), &body, "result", text, &parent, plain))
    }

    fn read_memory(&self, address: u64, len: usize) -> Result<Vec<u8>, String> {
        let body = self.ask(
            "readMemory",
            json!({ "memoryReference": format!("{address:#x}"), "count": len }),
            ANSWER,
        )?;
        let bytes = base64(body["data"].as_str().unwrap_or_default());
        if bytes.is_empty() && len > 0 {
            Err(format!("Nothing can be read at {address:#x}."))
        } else {
            Ok(bytes)
        }
    }

    /// gdb 17 gives all 83 registers of x86-64 in its scope Registers, those for floating point and vectors too, the general
    /// ones in decimal and the flags as names. lldb puts them in groups, the general ones first.
    fn registers(&self, frame: i64) -> Result<Registers, String> {
        if lock(&self.state).running {
            return Err(REGISTERS_RUNS.into());
        }
        let scopes = self.scopes(frame);
        let reference = {
            let state = lock(&self.state);
            scopes.iter().map(|s| s.reference).find(|r| *r != 0 && state.parents.get(r).is_some_and(|p| p.registers))
        };
        let Some(reference) = reference else {
            return Err("This debugger gives no registers.".into());
        };
        let mut all = self.variables(reference);
        if !all.is_empty() && all.iter().all(|v| v.reference != 0 && v.value.is_empty()) {
            let group = all.iter().find(|v| v.name.to_lowercase().contains("general")).or(all.first()).map_or(0, |v| v.reference);
            all = self.variables(group);
        }
        // gdb gives rip, rsp and rbp parts of their own, what they point to. Their value is still the number.
        let all = all.into_iter().map(|v| Register { number: number(&v.value), name: v.name, value: v.value, changed: v.changed }).collect();
        let mut list = general(all);
        // gdb writes the flags as the names of the bits that are set, refuses to make a number of them, and writes the number
        // in its own command.
        for r in list.iter_mut().filter(|r| r.number.is_none() && ["eflags", "rflags", "cpsr", "flags"].contains(&r.name.as_str())) {
            r.number = match self.adapter {
                Adapter::Gdb => {
                    let asked = json!({ "expression": format!("info registers {}", r.name), "frameId": frame, "context": "repl" });
                    self.ask("evaluate", asked, ANSWER).ok().and_then(|b| info_number(&string(&b, "result"), &r.name))
                }
                _ => self.evaluate(&format!("(unsigned long)${}", r.name), frame).ok().and_then(|v| number(&v.value)),
            };
        }
        if list.is_empty() {
            return Err("The debugger gave no general registers for this call.".into());
        }
        let held = lock(&self.state).registers_before(frame).is_some();
        Ok(Registers { list, held })
    }

    fn memory(&self, place: &str, len: usize, frame: i64) -> Result<Memory, String> {
        let place = place.trim();
        if place.is_empty() {
            return Err(MEMORY_HINT.into());
        }
        if lock(&self.state).running {
            return Err(MEMORY_RUNS.into());
        }
        if len == 0 {
            return Err("A length of 0 shows no bytes. Give one such as 256.".into());
        }
        let address = match address(place).or_else(|| self.register_named(place, frame)) {
            Some(a) => a,
            None => {
                // Asked, `i = 3` would set i, and a call would run.
                if writes(place) {
                    return Err(format!("{place} could change the program, so it was not asked. Give an address, or an expression that only reads, such as &buf."));
                }
                let v = self.only_reading(|| self.evaluate(place, frame)).map_err(|e| format!("{place} cannot be read here: {e}"))?;
                // An array is read where it lives, and a pointer where it points, also behind a typedef that hides which it is,
                // and also an array with a sum in its index. gdb writes both as a string, such as "abc", without the address.
                // The address of the first element is the address in both cases, and C gives none for a number or a struct.
                let lives = || {
                    let first = || self.only_reading(|| self.evaluate(&format!("&({place})[0]"), frame)).ok();
                    let array = v.type_name.trim().ends_with(']').then_some(v.address).flatten();
                    array.or_else(|| first().filter(|a| is_pointer(&a.type_name)).and_then(|a| a.points_to.or_else(|| hex(&a.value))))
                };
                // gdb writes a whole float as 25, also behind a typedef such as float32_t, whose name does not say that it is
                // one. In C, ((x) * 0 + 1) / 2 is 0 only where x is a whole number: for a float it is 0.5.
                let whole = || self.only_reading(|| self.evaluate(&format!("(({place}) * 0 + 1) / 2"), frame)).is_ok_and(|h| h.value == "0");
                let number = address_of(&v).filter(|_| !written_as_number(&v) || whole());
                number.or_else(lives).ok_or_else(|| {
                    let what = if v.value.is_empty() { format!("it is a {}", v.type_name) } else { format!("its value is {}, a {}", v.value, v.type_name) };
                    format!("{place} is no address: {what}. Give a pointer, such as &name, or a number, such as 0x7ffd1000.")
                })?
            }
        };
        // Up to the last address there is, and no further.
        let room = usize::try_from(u64::MAX - address).map_or(usize::MAX, |r| r.saturating_add(1));
        let bytes = self.read_bytes(address, len.min(MOST_BYTES).min(room))?;
        Ok(Memory { address, bytes, wanted: len })
    }

    /// A register named as `$sp`, `$pc` or `$rax`, read as the tab Registers reads it, so the two show the same number. Other
    /// names that begin with $ are left to the debugger.
    fn register_named(&self, place: &str, frame: i64) -> Option<u64> {
        let name = place.strip_prefix('$').filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))?;
        let regs = self.registers(frame).ok()?;
        let found = match name {
            "sp" => regs.sp(),
            "pc" => regs.pc(),
            _ => regs.list.iter().find(|r| r.name == name),
        };
        found?.number
    }

    /// Asks the debugger with calls into the program turned off, where it can do that: gdb then refuses any call, however it
    /// is written. [`calls`] already refused the ones it can see; this is for the rest, such as an operator of C++.
    fn only_reading<T>(&self, ask: impl FnOnce() -> T) -> T {
        if self.adapter != Adapter::Gdb {
            return ask();
        }
        let set = |on: &str| {
            let body = json!({ "expression": format!("set may-call-functions {on}"), "context": "repl" });
            let _ = self.ask("evaluate", body, ANSWER);
        };
        set("off");
        let out = ask();
        set("on");
        out
    }

    /// The bytes from an address on, None where nothing can be read. gdb refuses a whole read when one byte of it cannot be
    /// read, so then it is read again page by page.
    fn read_bytes(&self, address: u64, len: usize) -> Result<Vec<Option<u8>>, String> {
        // These are the debugger's own troubles, not the program's memory.
        let gone = |e: &str| ["The program is no longer running.", "The debugger is gone.", "The debugger did not answer in time."].contains(&e);
        match self.read_some(address, len) {
            Ok((0, got)) if got.len() >= len => return Ok(got.into_iter().take(len).map(Some).collect()),
            Err(e) if gone(&e) => return Err(e),
            _ => {}
        }
        let mut out = Vec::with_capacity(len);
        for (at, n) in pages(address, len) {
            let (skip, got) = match self.read_some(at, n) {
                Ok(read) => read,
                Err(e) if gone(&e) => return Err(e),
                Err(_) => (n, vec![]),
            };
            out.extend((0..n).map(|i| i.checked_sub(skip).and_then(|k| got.get(k)).copied()));
        }
        Ok(out)
    }

    /// One readMemory: how many bytes from `address` on could not be read before the first one that was, and the bytes from
    /// there on. lldb says that with an address of its own, and leaves out what it could not read at the end.
    fn read_some(&self, address: u64, len: usize) -> Result<(usize, Vec<u8>), String> {
        let body = self.ask("readMemory", json!({ "memoryReference": format!("{address:#x}"), "count": len }), ANSWER)?;
        let first = body["address"].as_str().and_then(self::address).unwrap_or(address);
        let skip = usize::try_from(first.saturating_sub(address)).unwrap_or(usize::MAX);
        Ok((skip, base64(body["data"].as_str().unwrap_or_default())))
    }
}

/// The number in a value as debuggers write it: `0x7ffe… <main+4>`, `28`, or `-516`, which is the same bits as a u64.
fn number(value: &str) -> Option<u64> {
    let first = value.split_whitespace().next()?;
    if first.starts_with("0x") || first.starts_with("0X") {
        return hex(first).filter(|_| first.len() > 2 && first[2..].bytes().all(|b| b.is_ascii_hexdigit()));
    }
    first.parse::<u64>().ok().or_else(|| first.parse::<i64>().ok().map(|n| n as u64))
}

/// The number in gdb's `info registers eflags`: `eflags         0x206               [ PF IF ]`.
fn info_number(said: &str, name: &str) -> Option<u64> {
    let line = said.lines().find(|l| l.split_whitespace().next() == Some(name))?;
    let value = line.split_whitespace().nth(1)?;
    value.starts_with("0x").then(|| number(value)).flatten()
}

/// The registers that hold a program's own work, as gdb's `info registers` shows them: on x86 rax to r15, rip, eflags and the
/// segments; on Arm x0 to x30 or r0 to r12, sp, lr, pc and cpsr; on RISC-V the integer ones and pc. The rest are for floating
/// point and vectors. Where none of these names is known, the plain numbers, at most 64.
fn general(all: Vec<Register>) -> Vec<Register> {
    const NAMED: &[&str] = &["rax", "rbx", "rcx", "rdx", "rsi", "rdi", "rbp", "rsp", "rip", "eflags", "rflags", "cs", "ss", "ds", "es", "fs", "gs", "fs_base", "gs_base", "eax", "ebx", "ecx", "edx", "esi", "edi", "ebp", "esp", "eip", "sp", "pc", "fp", "lr", "cpsr", "zero", "ra", "gp", "tp"];
    const NARROW: &[&str] = &["eax", "ebx", "ecx", "edx", "esi", "edi", "ebp", "esp", "eip"];
    // On RISC-V s0 to s11 hold integers. On Arm s0 is a float.
    let riscv = all.iter().any(|r| r.name == "ra");
    let wide = all.iter().any(|r| r.name == "rax");
    let numbered = |name: &str, prefix: &str, most: u32| name.strip_prefix(prefix).is_some_and(|n| (n == "0" || !n.starts_with('0')) && n.parse::<u32>().is_ok_and(|k| k <= most));
    let keep = |name: &str| {
        let own = NAMED.contains(&name) || numbered(name, "r", 15) || numbered(name, "x", 30);
        let rv = riscv && (numbered(name, "t", 6) || numbered(name, "s", 11) || numbered(name, "a", 7));
        // lldb also gives eax beside rax, which is only its lower half.
        (own || rv) && !(wide && NARROW.contains(&name))
    };
    let named: Vec<Register> = all.iter().filter(|r| keep(&r.name)).cloned().collect();
    if named.is_empty() {
        return all.into_iter().filter(|r| r.number.is_some()).take(64).collect();
    }
    named
}

/// Where the value of an expression says to look: where a pointer points, where an array lives, or a whole number.
fn address_of(v: &Variable) -> Option<u64> {
    let kind = v.type_name.trim();
    if is_pointer(kind) {
        return v.points_to.or_else(|| hex(&v.value));
    }
    if kind.ends_with(']') {
        return v.address;
    }
    // gdb writes a whole double without a point, as 2. It is still no address.
    let float = kind.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|w| w == "float" || w == "double" || w.starts_with("_Float"));
    if float {
        return None;
    }
    let mut words = v.value.split_whitespace();
    let one = words.next()?;
    // A pointer behind a typedef, which the type does not show: `0x5555… "abc"` or `0x1139 <bump>`.
    if one.len() > 2 && one.starts_with("0x") && one[2..].bytes().all(|b| b.is_ascii_hexdigit()) {
        return hex(one);
    }
    if words.next().is_some() {
        return None;
    }
    address(one).or_else(|| one.parse::<i64>().ok().map(|n| n as u64))
}

/// The value is a plain number in decimal, such as `25` or `-8`, which [`address_of`] takes as an address. A float without
/// a point is written the same way.
fn written_as_number(v: &Variable) -> bool {
    let kind = v.type_name.trim();
    let mut words = v.value.split_whitespace();
    let one = words.next().unwrap_or_default();
    let digits = one.strip_prefix('-').unwrap_or(one);
    !is_pointer(kind) && !kind.ends_with(']') && words.next().is_none() && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// A range cut where pages begin.
fn pages(address: u64, len: usize) -> Vec<(u64, usize)> {
    let (mut out, mut at, mut left) = (vec![], address, len as u64);
    while left > 0 {
        let n = (PAGE - at % PAGE).min(left);
        out.push((at, n as usize));
        left -= n;
        let Some(next) = at.checked_add(n) else { break };
        at = next;
    }
    out
}

impl Parent {
    /// The C name of one part.
    fn part(&self, name: &str, gdb: bool) -> String {
        if self.expression.is_empty() {
            name.to_string()
        } else if name.starts_with('[') {
            format!("({}){name}", self.expression)
        } else if is_pointer(&self.type_name) {
            // gdb shows what a pointer points to as one part named "value", lldb names it "*p" or gives the fields.
            let whole = if gdb {
                name == "value"
            } else {
                name.starts_with('*')
            };
            if whole {
                format!("*({})", self.expression)
            } else {
                format!("({})->{name}", self.expression)
            }
        } else {
            format!("({}).{name}", self.expression)
        }
    }
}

pub(crate) fn is_pointer(type_name: &str) -> bool {
    // "int (*)(void)" is one, "int (*)[4]" is one, "char *[3]" is an array.
    let plain = type_name
        .trim_end_matches(|c: char| c.is_whitespace())
        .trim_end_matches("const")
        .trim_end();
    plain.ends_with('*') || plain.contains("(*)")
}

/// Whether an expression in C may change something: `i = 3`, `i++`, a call.
pub(crate) fn writes(text: &str) -> bool {
    let compared = ["==", "!=", "<=", ">="].iter().fold(text.replace("<<=", "=").replace(">>=", "="), |t, c| t.replace(c, " "));
    compared.contains('=') || text.contains("++") || text.contains("--") || calls(text)
}

/// Whether an expression in C calls something, however it is written. A ( is a call after a name, after a ], or after a )
/// that closes no cast, with or without spaces between: `f (2)`, `(*fp)(2)`, `(f)(2)` and `fp[0](1)` are calls. `sizeof (x)`,
/// `(char *)(p + 1)` and `(long)(x)` are not. A cast to a type of its own name, such as `(u8)(x)`, is taken for a call: a
/// refusal too many, but a safe one.
fn calls(text: &str) -> bool {
    #[derive(PartialEq)]
    enum Last {
        Nothing,
        Name,
        Sizeof,
        Group,
        Cast,
        Index,
    }
    // The words of a type that a cast can be made of without a name of its own.
    const TYPE: &[&str] = &["char", "short", "int", "long", "unsigned", "signed", "float", "double", "void", "const", "volatile", "_Bool", "bool", "size_t", "ssize_t", "ptrdiff_t", "intptr_t", "uintptr_t", "int8_t", "uint8_t", "int16_t", "uint16_t", "int32_t", "uint32_t", "int64_t", "uint64_t"];
    let cast = |inside: &str| {
        let words: Vec<&str> = inside.split_whitespace().collect();
        let tagged = words.len() == 2 && ["struct", "union", "enum"].contains(&words[0]);
        inside.trim_end().ends_with('*') || tagged || (!words.is_empty() && words.iter().all(|w| TYPE.contains(w)))
    };
    let b = text.as_bytes();
    let (mut last, mut open, mut i) = (Last::Nothing, Vec::new(), 0);
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$') {
                i += 1;
            }
            last = if &text[start..i] == "sizeof" { Last::Sizeof } else { Last::Name };
            continue;
        }
        match c {
            b'(' => {
                if matches!(last, Last::Name | Last::Group | Last::Index) {
                    return true;
                }
                open.push(i);
                last = Last::Nothing;
            }
            b')' => {
                let start = open.pop().map_or(0, |s| s + 1);
                last = if cast(&text[start..i]) { Last::Cast } else { Last::Group };
            }
            b']' => last = Last::Index,
            b'"' | b'\'' => {
                // A string or a character: what is inside it is no code.
                i += 1;
                while i < b.len() && b[i] != c {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                last = Last::Nothing;
            }
            _ => last = Last::Nothing,
        }
        i += 1;
    }
    false
}

/// An address as the protocol writes it: hex after `0x`, else decimal.
fn address(text: &str) -> Option<u64> {
    let text = text.trim();
    let digits = |s: &str, f: fn(&u8) -> bool| !s.is_empty() && s.as_bytes().iter().all(f);
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(h) if digits(h, u8::is_ascii_hexdigit) => u64::from_str_radix(h, 16).ok(),
        None if digits(text, u8::is_ascii_digit) => text.parse().ok(),
        _ => None,
    }
}

/// `554889e5` or `55 48 89 e5`. Anything else is no bytes that can be trusted, so none.
fn bytes_of(text: &str) -> Vec<u8> {
    let hex: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if hex.len() % 2 != 0 || !hex.iter().all(u8::is_ascii_hexdigit) {
        return vec![];
    }
    hex.chunks(2).filter_map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok()).collect()
}

/// The instructions of an answer to `disassemble`. One without an address that can be read is left out, and nothing that is
/// missing or odd makes it fail.
fn instructions(body: &Value, place: &Place, cwd: &Path) -> Vec<Instruction> {
    let all = body["instructions"].as_array().map(Vec::as_slice).unwrap_or_default();
    // The protocol may leave out the file of an instruction that is in the file of the one before it.
    let mut named: Option<&str> = None;
    all.iter()
        .filter(|v| v.is_object())
        .filter_map(|v| {
            // A location with only a name, or a reference for the request source, is no file on the disk, and the file
            // named before it is not carried past it.
            if v["location"].is_object() {
                named = v["location"]["path"].as_str().filter(|p| !p.trim().is_empty());
            }
            let at = match &v["address"] {
                Value::String(s) => address(s)?,
                other => other.as_u64()?,
            };
            let line = v["line"].as_i64().filter(|l| *l > 0).and_then(|l| u32::try_from(l).ok());
            // A file without a line, or a line before any file was named, is no place to show.
            let (path, line) = match (named, line) {
                (Some(file), Some(line)) => {
                    // gdb names the file as the compiler was given it, which is often in the folder of the program.
                    let whole = if file.starts_with('/') || Path::new(file).is_absolute() {
                        file.to_string()
                    } else {
                        format!("{}/{file}", place.path(cwd).trim_end_matches(['/', '\\']))
                    };
                    (tidy(&place.back(&whole)), line)
                }
                _ => (PathBuf::new(), 0),
            };
            Some(Instruction {
                address: at,
                bytes: v["instructionBytes"].as_str().map(bytes_of).unwrap_or_default(),
                text: string(v, "instruction").trim().to_string(),
                symbol: string(v, "symbol").trim().to_string(),
                path,
                line,
                unreadable: v["presentationHint"] == "invalid",
            })
        })
        .collect()
}

/// A function and how far into it, from text such as `main + 17`, or `main` alone. The first address of the function with it.
fn function_and_start(text: &str, address: u64) -> Option<(String, u64)> {
    let (name, into) = match text.rsplit_once(" + ") {
        Some((name, into)) => (name.trim(), into.trim().parse::<u64>().ok()?),
        None => (text.trim(), 0),
    };
    let start = address.checked_sub(into)?;
    (!name.is_empty()).then(|| (name.to_string(), start))
}

/// gdb's answer to `info symbol`, such as `main + 17 in section .text`: the function and the address where it begins.
fn gdb_symbol(said: &str, address: u64) -> Option<(String, u64)> {
    let (what, _) = said.lines().find_map(|l| l.split_once(" in section "))?;
    function_and_start(what, address)
}

/// The same from lldb's `image lookup -a`, whose line `Summary: prog`main + 16 at prog.c:9:13` says it.
fn lldb_symbol(said: &str, address: u64) -> Option<(String, u64)> {
    let summary = said.lines().find_map(|l| l.trim().strip_prefix("Summary:"))?.trim();
    let what = summary.split_once('`').map_or(summary, |(_, w)| w);
    function_and_start(what.split(" at ").next().unwrap_or(what), address)
}

/// Gives each instruction the function it is in and how far into it, such as `main+4`. `known` is a function and its first
/// address, from before the list begins. gdb names only the first instruction of a function.
fn name_them(list: &mut [Instruction], known: Option<(String, u64)>) {
    let mut known = known;
    for i in list {
        if i.symbol.contains('+') {
            // The debugger said it whole.
            continue;
        }
        if !i.symbol.is_empty() {
            known = Some((i.symbol.clone(), i.address));
        }
        if let Some((name, start)) = known.as_ref().filter(|(_, start)| i.address >= *start) {
            i.symbol = if i.address == *start { name.clone() } else { format!("{name}+{}", i.address - start) };
        }
    }
}

/// What readings of the code before an address agree on. Each reading begins at its own address and ends where that address
/// begins. A reading that begins inside an instruction reads junk until it falls in step with the program's own instructions,
/// and two readings that merged prove only that they merged with each other. So only the tail that all of them share is kept,
/// the same instructions at the same addresses. Where that tail begins, every reading came to it from an instruction before
/// it, and two of those differ, or the tail would reach further back: a real meeting. A reading that begins right there is
/// only a tail of the others and proves nothing, so it is left out and the rest are looked at again. None when fewer than two
/// are left, or they share nothing. With instructions of one width every reading is a tail of the longest, so then too.
fn agreed(readings: &[Vec<Instruction>]) -> Option<Vec<Instruction>> {
    let mut left: Vec<&[Instruction]> = readings.iter().map(Vec::as_slice).filter(|r| !r.is_empty()).collect();
    while left.len() >= 2 {
        // The k-th instruction from the end is the same in all of them.
        let same = |k: usize| {
            let x = &left[0][left[0].len() - k];
            left.iter().all(|r| r.len() >= k && r[r.len() - k].address == x.address && r[r.len() - k].bytes == x.bytes)
        };
        let shortest = left.iter().map(|r| r.len()).min().unwrap_or(0);
        let shared = (1..=shortest).take_while(|k| same(*k)).count();
        if shared == 0 {
            return None;
        }
        let before = left.len();
        left.retain(|r| r.len() > shared);
        if left.len() == before {
            let r = left[0];
            return Some(r[r.len() - shared..].to_vec());
        }
    }
    None
}

/// gdb says `Cannot access memory at address 0x0`.
fn nothing_at(address: u64, error: String) -> String {
    if error.to_lowercase().contains("memory") {
        format!("Nothing can be read at {address:#x}, so there is no machine code to show.")
    } else {
        error
    }
}

fn base64(text: &str) -> Vec<u8> {
    let (mut out, mut held, mut bits) = (Vec::with_capacity(text.len() / 4 * 3), 0u32, 0);
    for b in text.bytes() {
        let six = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        held = (held << 6) | u32::from(six);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_cleaned() {
        assert_eq!(clean_value("0x00005555555590a0"), "0x5555555590a0");
        assert_eq!(clean_value("0x0000000000000000"), "0x0");
        assert_eq!(
            clean_value("0x0000555555556028 \"hello\""),
            "0x555555556028 \"hello\""
        );
        assert_eq!(clean_value("Node @ 0x5555555590a0"), "");
        assert_eq!(clean_value("int[4] @ 0x7fffffffe830"), "");
        assert_eq!(clean_value("12"), "12");
        assert_eq!(hex("0x10 <total>"), Some(16));
        assert_eq!(hex("7"), None);
        assert!(
            is_pointer("Node *")
                && is_pointer("char *const")
                && is_pointer("int (*)[4]")
                && !is_pointer("char *[3]")
                && !is_pointer("int")
        );
        assert!(calls("f(2)") && !calls("*(p)") && !calls("(a).b"));
    }

    #[test]
    fn base64_reads() {
        assert_eq!(base64("aGVsbG8="), b"hello");
        assert_eq!(base64("aGk="), b"hi");
        assert_eq!(base64(""), b"");
    }

    #[test]
    fn a_silent_start_is_told_once_and_goes_on() {
        let ms = Duration::from_millis;
        let (mut told, began) = (0, Instant::now());
        let look = || {
            std::thread::sleep(ms(5));
            (began.elapsed() > ms(120)).then_some("ready")
        };
        assert_eq!(look_until(ms(5000), ms(40), look, || told += 1), Some("ready"));
        assert_eq!(told, 1);
        // A quick one says nothing, and one that never comes ends.
        assert_eq!(look_until(ms(5000), ms(40), || Some(1), || panic!("it was quick")), Some(1));
        assert_eq!(look_until(ms(60), ms(20), || { std::thread::sleep(ms(5)); None::<u8> }, || told += 1), None);
        assert_eq!(told, 2);
    }

    /// What Apple's lldb-dap said on 15 December 2026 when it was given /bin/ls.
    #[test]
    fn a_refusal_of_macos_is_told_in_plain_words() {
        let said = "process exited with status -1 (attach failed (Not allowed to attach to process.  Look in the console messages (Console.app), near the debugserver entries, when the attach failed.  The subsystem that denied the attach permission will likely have logged an informative message about why it was denied.))";
        assert_eq!(refusal(said.into()), MAC_REFUSED);
        assert_eq!(refusal("no such file".into()), "no such file");
    }

    /// Answers to `disassemble` as an adapter might give them: fields missing, an address as a number or in decimal, one that
    /// is no address at all, and things that are no instruction. Nothing panics, and what can be read is read.
    #[test]
    fn odd_answers_to_disassemble_are_read_without_a_panic() {
        let body = json!({ "instructions": [
            { "address": "0x1000", "instruction": "push   %rbp", "instructionBytes": "55", "symbol": "main", "location": { "name": "a.c", "path": "/src/a.c" }, "line": 3 },
            { "address": "0x1001", "instruction": "mov    %rsp,%rbp" },
            { "address": 4100, "instruction": "nop", "instructionBytes": "0f 1f 00" },
            { "address": "main+4", "instruction": "nop" },
            { "instruction": "nop" },
            { "address": "4103", "instruction": "ret   ", "instructionBytes": "c3", "line": 9 },
            { "address": "0x1008", "instruction": "??", "presentationHint": "invalid", "instructionBytes": "zz" },
            { "address": "0x1009", "location": { "path": "rel.c" }, "line": 4, "instructionBytes": 7 },
            { "address": "0x100a", "location": { "path": "/src/a.c" }, "line": -2 },
            { "address": "0x100b", "location": { "name": "lib.c", "sourceReference": 3 }, "line": 7 },
            { "address": "0x100c", "line": 8 },
            "not an instruction",
            null,
        ]});
        let got = instructions(&body, &Place::Here, Path::new("/src"));
        let short: Vec<(u64, &str, Vec<u8>, &Path, u32, bool)> = got.iter().map(|i| (i.address, i.text.as_str(), i.bytes.clone(), i.path.as_path(), i.line, i.unreadable)).collect();
        let none = Path::new("");
        assert_eq!(
            short,
            [
                (0x1000, "push   %rbp", vec![0x55], Path::new("/src/a.c"), 3, false),
                (0x1001, "mov    %rsp,%rbp", vec![], none, 0, false),
                (4100, "nop", vec![0x0f, 0x1f, 0x00], none, 0, false),
                // The protocol leaves out the file of an instruction that is in the file of the one before it, so a line
                // without a file is in the file named last.
                (4103, "ret", vec![0xc3], Path::new("/src/a.c"), 9, false),
                (0x1008, "??", vec![], none, 0, true),
                // A file named without its folder is in the folder of the program.
                (0x1009, "", vec![], Path::new("/src/rel.c"), 4, false),
                (0x100a, "", vec![], none, 0, false),
                // A location with no path, only a name or a reference for the request source, is no file, and the one named
                // before it is not carried past it.
                (0x100b, "", vec![], none, 0, false),
                (0x100c, "", vec![], none, 0, false),
            ]
        );
        assert_eq!(got[0].symbol, "main");
        // A line before any file was named is no place to show.
        let first = instructions(&json!({ "instructions": [{ "address": "0x10", "line": 5 }, { "address": "0x11", "location": { "path": "/src/b.c" }, "line": 6 }, { "address": "0x12", "line": 7 }] }), &Place::Here, Path::new("/src"));
        let places: Vec<(&Path, u32)> = first.iter().map(|i| (i.path.as_path(), i.line)).collect();
        assert_eq!(places, [(none, 0), (Path::new("/src/b.c"), 6), (Path::new("/src/b.c"), 7)]);
        for odd in [json!({}), json!({ "instructions": [] }), json!({ "instructions": "many" }), json!(null), json!([1, 2])] {
            assert_eq!(instructions(&odd, &Place::Here, Path::new("/")), [], "{odd}");
        }
    }

    /// Readings of the code before an address, made up here, each one ending at 0x100 where the program stands. A reading that
    /// begins inside an instruction reads junk until it falls in step. Only the tail that all readings share is kept, and only
    /// where they came to it from different instructions: a reading that begins there is only a tail of another.
    #[test]
    fn readings_before_an_address_keep_only_the_tail_that_all_of_them_share() {
        let reading = |parts: &[(u64, usize)]| parts.iter().map(|&(address, n)| Instruction { address, bytes: vec![0x90; n], ..Instruction::default() }).collect::<Vec<_>>();
        let starts = |list: Vec<Instruction>| list.iter().map(|i| i.address).collect::<Vec<_>>();
        // The review's case: from 52 and 48 back two readings merge at 0xd4, out of step, and join the program's instructions,
        // which the readings from 40, 36 and 32 back follow, only at 0xec. Only 0xec on is kept.
        let real: [(u64, usize); 8] = [(0xd8, 4), (0xdc, 4), (0xe0, 4), (0xe4, 4), (0xe8, 4), (0xec, 4), (0xf0, 8), (0xf8, 8)];
        let wrong: [(u64, usize); 7] = [(0xd4, 2), (0xd6, 7), (0xdd, 6), (0xe3, 9), (0xec, 4), (0xf0, 8), (0xf8, 8)];
        let from52 = reading(&[&[(0xcc, 3), (0xcf, 5)][..], &wrong[..]].concat());
        let from48 = reading(&[&[(0xd0, 4)][..], &wrong[..]].concat());
        let behind = [from52, from48, reading(&real), reading(&real[1..]), reading(&real[2..])];
        assert_eq!(agreed(&behind).map(starts), Some(vec![0xec, 0xf0, 0xf8]), "two that merged out of step are no proof");
        // The tail of a reading is no second reading.
        let long = reading(&[(0xd0, 3), (0xd3, 5), (0xd8, 4), (0xdc, 4), (0xe0, 8), (0xe8, 8), (0xf0, 8), (0xf8, 8)]);
        assert_eq!(agreed(&[long.clone(), long[2..].to_vec()]), None, "the tail of a reading is no second reading");
        // Six that begin apart, 52 to 32 bytes back, and all come to 0xe4 from instructions of their own: 0xe4 on is kept.
        let common: [(u64, usize); 3] = [(0xe4, 4), (0xe8, 8), (0xf0, 16)];
        let own: [&[(u64, usize)]; 6] = [&[(0xcc, 9), (0xd5, 15)], &[(0xd0, 7), (0xd7, 13)], &[(0xd4, 5), (0xd9, 11)], &[(0xd8, 3), (0xdb, 9)], &[(0xdc, 1), (0xdd, 7)], &[(0xe0, 4)]];
        let six: Vec<Vec<Instruction>> = own.iter().map(|first| reading(&[*first, &common[..]].concat())).collect();
        assert_eq!(agreed(&six).map(starts), Some(vec![0xe4, 0xe8, 0xf0]));
        // A tail among them is left out, and the rest still meet.
        let a = reading(&[(0xd0, 2), (0xd2, 6), (0xd8, 3), (0xdb, 9), (0xe4, 4), (0xe8, 8), (0xf0, 16)]);
        let b = reading(&[(0xd5, 1), (0xd6, 4), (0xda, 2), (0xdc, 8), (0xe4, 4), (0xe8, 8), (0xf0, 16)]);
        assert_eq!(agreed(&[a.clone(), b.clone(), a[4..].to_vec()]).map(starts), Some(vec![0xe4, 0xe8, 0xf0]));
        // Odd starts and even starts share no instruction start.
        let odd: Vec<(u64, usize)> = (0..23).map(|k| (0xd1 + 2 * k, 2)).chain([(0xff, 1)]).collect();
        let even: Vec<(u64, usize)> = (0..24).map(|k| (0xd0 + 2 * k, 2)).collect();
        assert_eq!(agreed(&[reading(&odd), reading(&even)]), None, "nothing is kept when nothing meets");
        // Instructions of one width: every reading begins on one of them, so each is a tail of the longest, and nothing is kept.
        let aligned: Vec<Vec<Instruction>> = [52u64, 48, 44, 40, 36, 32].iter().map(|back| reading(&(0..*back / 4).map(|k| (0x100 - *back + 4 * k, 4usize)).collect::<Vec<_>>())).collect();
        assert_eq!(agreed(&aligned), None, "readings of one width are tails of each other");
        assert_eq!(agreed(&[a]), None, "one reading alone proves nothing");
        assert_eq!(agreed(&[]), None);
    }

    #[test]
    fn where_a_function_begins_is_read_from_gdb_and_lldb() {
        assert_eq!(gdb_symbol("main + 17 in section .text\n", 0x1149 + 17), Some(("main".into(), 0x1149)));
        assert_eq!(gdb_symbol("main in section .text\n", 0x1149), Some(("main".into(), 0x1149)));
        let libc = "clock_nanosleep + 99 in section .text of /lib/x86_64-linux-gnu/libc.so.6\n";
        assert_eq!(gdb_symbol(libc, 1000), Some(("clock_nanosleep".into(), 901)));
        assert_eq!(gdb_symbol("operator+(A, B) + 4 in section .text\n", 104), Some(("operator+(A, B)".into(), 100)));
        assert_eq!(gdb_symbol("No symbol matches 0x0.\n", 0), None);
        assert_eq!(gdb_symbol("main + 200 in section .text\n", 100), None);
        assert_eq!(gdb_symbol("", 5), None);
        let lldb = "      Address: prog[0x0000000100003f40] (prog.__TEXT.__text + 32)\n      Summary: prog`main + 16 at prog.c:9:13\n";
        assert_eq!(lldb_symbol(lldb, 0x1_0000_3f50), Some(("main".into(), 0x1_0000_3f40)));
        assert_eq!(lldb_symbol("      Summary: libsystem_kernel.dylib`__semwait_signal + 8\n", 108), Some(("__semwait_signal".into(), 100)));
        assert_eq!(lldb_symbol("      Summary: prog`main at prog.c:6\n", 64), Some(("main".into(), 64)));
        assert_eq!(lldb_symbol("error: address not found", 5), None);
    }

    #[test]
    fn each_instruction_is_named_by_its_function() {
        let at = |address: u64, symbol: &str| Instruction { address, symbol: symbol.into(), ..Instruction::default() };
        let names = |list: &[Instruction]| list.iter().map(|i| i.symbol.clone()).collect::<Vec<_>>();
        let mut list = vec![at(0x8, ""), at(0x10, ""), at(0x14, ""), at(0x20, "next"), at(0x22, ""), at(0x30, "label+2")];
        name_them(&mut list, Some(("main".into(), 0x10)));
        assert_eq!(names(&list), ["", "main", "main+4", "next", "next+2", "label+2"]);
        let mut alone = vec![at(0x10, ""), at(0x14, "f")];
        name_them(&mut alone, None);
        assert_eq!(names(&alone), ["", "f"]);
    }

    #[test]
    fn code_without_source_says_so() {
        let mut d = Disassembly { instructions: vec![Instruction { address: 1, ..Instruction::default() }], at: Some(0), no_before: None };
        assert_eq!(d.note(), Some(NO_SOURCE));
        // A line of a file that is not here, as in a C library with its debug information and without its source.
        (d.instructions[0].path, d.instructions[0].line) = ("/no/such/folder/cancellation.c".into(), 44);
        assert_eq!(d.note(), Some(SOURCE_ELSEWHERE));
        // One file that is here is enough.
        let here = std::env::temp_dir().join(format!("cdev-note-{}.c", std::process::id()));
        std::fs::write(&here, "int main(void) { return 0; }\n").unwrap();
        d.instructions.push(Instruction { address: 2, path: here.clone(), line: 1, ..Instruction::default() });
        let said = d.note();
        let _ = std::fs::remove_file(&here);
        assert_eq!(said, None);
        assert_eq!(Disassembly::default().note(), None, "no instruction at all is said otherwise");
    }

    /// Values of registers as gdb 17 and lldb write them.
    #[test]
    fn register_values_are_read_as_numbers() {
        assert_eq!(number("28"), Some(28));
        assert_eq!(number("0"), Some(0));
        assert_eq!(number("0x555555555139 <main+4>"), Some(0x5555_5555_5139));
        assert_eq!(number("0x00007fffffffe3d0"), Some(0x7fff_ffff_e3d0));
        assert_eq!(number("-516"), Some((-516i64) as u64));
        assert_eq!(number("-1"), Some(u64::MAX));
        assert_eq!(number("18446744073709551615"), Some(u64::MAX));
        assert_eq!(info_number("eflags         0x206               [ PF IF ]\n", "eflags"), Some(0x206));
        assert_eq!(info_number("rax 0x1 1\neflags 0x246 [ IF ZF PF ]", "eflags"), Some(0x246));
        assert_eq!(info_number("Invalid register `eflag'", "eflags"), None);
        assert_eq!(info_number("eflags [ PF ]", "eflags"), None);
        assert_eq!(info_number("", "eflags"), None);
        for none in ["[ IF ZF PF ]", "", "  ", "1.5", "0x", "0xg1", "nan(0x8000000000000)", "{v8_bfloat16 = {0, 0}}", "18446744073709551616"] {
            assert_eq!(number(none), None, "{none:?}");
        }
    }

    /// The general registers are kept, in the debugger's order, and those for floating point and vectors are left out.
    #[test]
    fn only_the_general_registers_are_kept() {
        let r = |name: &str| Register { name: name.into(), value: "1".into(), number: Some(1), changed: false };
        let kept = |all: &[&str]| general(all.iter().map(|n| r(n)).collect()).into_iter().map(|r| r.name).collect::<Vec<_>>();
        let x86 = ["rax", "rbx", "rcx", "rdx", "rsi", "rdi", "rbp", "rsp", "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15", "rip", "eflags", "cs", "ss", "ds", "es", "fs", "gs"];
        let with_rest: Vec<&str> = x86.iter().copied().chain(["st0", "st7", "fctrl", "fop", "xmm0", "ymm15", "mxcsr", "fs_base", "gs_base", "k0", "k7", "orig_rax", "pkru", "eax", "ax", "al", "r8d", "r16"]).collect();
        let want: Vec<&str> = x86.iter().copied().chain(["fs_base", "gs_base"]).collect();
        assert_eq!(kept(&with_rest), want);
        let i386 = ["eax", "ecx", "edx", "ebx", "esp", "ebp", "esi", "edi", "eip", "eflags", "cs", "ss", "ds", "es", "fs", "gs"];
        assert_eq!(kept(&[&i386[..], &["st0", "xmm1", "mxcsr"]].concat()), i386);
        assert_eq!(kept(&["x0", "x1", "x29", "x30", "x31", "sp", "pc", "cpsr", "v0", "q0", "d0", "s0", "s31", "h0", "b0", "fpsr", "fpcr", "w0", "x01"]), ["x0", "x1", "x29", "x30", "sp", "pc", "cpsr"]);
        let riscv = ["zero", "ra", "sp", "gp", "tp", "t0", "t6", "fp", "s1", "s11", "a0", "a7", "pc"];
        assert_eq!(kept(&[&riscv[..], &["ft0", "fa0", "fcsr", "s12", "a8", "t7"]].concat()), riscv);
        // A machine that none of these names fits: its plain numbers, at most 64.
        let odd: Vec<Register> = (0..100).map(|n| r(&format!("q{n}"))).chain([Register { name: "v".into(), value: "{…}".into(), number: None, changed: false }]).collect();
        let odd = general(odd);
        assert!(odd.len() == 64 && odd.iter().all(|r| r.number.is_some()), "{odd:?}");
        assert_eq!(general(vec![]), vec![]);
    }

    /// Where a value says to look: a pointer where it points, an array where it lives, a whole number as it is.
    #[test]
    fn where_a_value_says_to_look() {
        let v = |value: &str, type_name: &str, points_to: Option<u64>, address: Option<u64>| Variable { value: value.into(), type_name: type_name.into(), points_to, address, ..Variable::default() };
        assert_eq!(address_of(&v("0x7ffe10", "void *", Some(0x7ffe10), Some(8))), Some(0x7ffe10));
        assert_eq!(address_of(&v("0x7ffe10", "unsigned char (*)[16]", None, None)), Some(0x7ffe10), "from the value");
        assert_eq!(address_of(&v("0x0", "char *", None, None)), Some(0));
        assert_eq!(address_of(&v("", "unsigned char [16]", None, Some(0x7ffe20))), Some(0x7ffe20), "an array where it lives");
        assert_eq!(address_of(&v("5", "int", None, Some(0x7ffe30))), Some(5));
        assert_eq!(address_of(&v("-8", "long", None, None)), Some((-8i64) as u64));
        assert_eq!(address_of(&v("0x10", "unsigned long", None, None)), Some(16));
        assert_eq!(address_of(&v("0x5555deadbeef \"abc\"", "text", None, None)), Some(0x5555_dead_beef), "a char pointer behind a typedef");
        assert_eq!(address_of(&v("0x1139 <bump>", "handler", None, None)), Some(0x1139), "a function pointer behind a typedef");
        for (value, t) in [("2", "double"), ("0", "float"), ("-3", "long double"), ("16", "const double"), ("1", "_Float128"),
            ("1.5", "double"), ("65 'A'", "char"), ("", "struct node"), ("true", "bool"), ("RED", "enum color"), ("", "int [0]"), ("{int (void)} 0x1139 <main>", "int (void)")] {
            assert_eq!(address_of(&v(value, t, None, None)), None, "{value} {t}");
        }
    }

    /// A call is seen however it is written: with a space, through a pointer, in parentheses, or in a cast. What only reads
    /// is not taken for one: a cast, parentheses that group, sizeof.
    #[test]
    fn a_call_is_seen_in_any_spelling() {
        for call in ["f(2)", "f (2)", "f\t(2)", "f\n(2)", "(f)(2)", "(*fp)(2)", "( * fp ) ( )", "fp[0](1)", "s.run()", "s->run ()", "&(f (2))", "buf + f ()", "(char *)f (1)", "$_strlen (s)", "a[f (1)]", "(f)\t(x)", "x ? f () : 0", "(f) (x)"] {
            assert!(writes(call), "{call:?} is a call");
        }
        for read in ["buf", "&buf", "*p", "(char *)p", "(char *)(p + 1)", "(struct node *)(head)", "(unsigned long)(x)", "(long)(x)", "&(buf)", "*(p)", "(p)->next", "a * (b)", "buf[(i)]", "sizeof(buf)", "sizeof (buf)", "$sp", "$pc + 4", "&grid[i+1]", "(int)x", "(void *)0"] {
            assert!(!writes(read), "{read:?} only reads");
        }
    }

    /// A range is cut where pages begin, so a page that cannot be read takes no byte of another with it.
    #[test]
    fn a_range_is_cut_at_pages() {
        assert_eq!(pages(0x1000, 16), [(0x1000, 16)]);
        assert_eq!(pages(0x1ff8, 16), [(0x1ff8, 8), (0x2000, 8)]);
        assert_eq!(pages(0x1ff8, 4096), [(0x1ff8, 8), (0x2000, 4088)]);
        assert_eq!(pages(0x2000, 8192), [(0x2000, 4096), (0x3000, 4096)]);
        assert_eq!(pages(u64::MAX - 3, 4), [(u64::MAX - 3, 4)]);
        assert_eq!(pages(5, 0), []);
        for (address, len) in [(0x7ffd_1234u64, 4096usize), (17, 9000), (4095, 2)] {
            let all = pages(address, len);
            assert_eq!(all.iter().map(|p| p.1).sum::<usize>(), len);
            assert!(all.windows(2).all(|w| w[0].0 + w[0].1 as u64 == w[1].0 && w[1].0 % 4096 == 0), "{all:x?}");
        }
    }

    #[test]
    fn what_memory_says_about_itself() {
        let m = |bytes: Vec<Option<u8>>, wanted: usize| Memory { address: 0x10, bytes, wanted };
        assert_eq!(m(vec![None; 4], 4).notes(), ["Nothing can be read at 0x10: the program has no memory there."]);
        assert_eq!(m(vec![Some(1), None, None], 3).notes(), ["2 of these bytes cannot be read: the program has no memory there. They are marked ??."]);
        assert_eq!(m(vec![Some(1); 4], 4).notes(), Vec::<String>::new());
        assert_eq!(m(vec![Some(1); MOST_BYTES], usize::MAX).notes(), [format!("Only the first {MOST_BYTES} bytes are shown, the most that is read at once.")]);
        assert_eq!(m(vec![Some(1); 2], 9).notes(), ["Only 2 bytes are shown: the addresses end there."]);
        assert_eq!(m(vec![], 0).notes(), Vec::<String>::new());
    }

    #[test]
    fn a_broken_stream_ends_and_never_panics() {
        let mut good =
            &b"junk\r\n\r\nContent-Length: 2\r\n\r\n{}Content-Length: 9999999999999\r\n\r\n"[..];
        assert_eq!(next_message(&mut good), Some(json!({})));
        assert_eq!(next_message(&mut good), None);
        assert_eq!(next_message(&mut &b"Content-Length: 50\r\n\r\n{"[..]), None);
    }
}

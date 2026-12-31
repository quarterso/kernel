//! `kernel-cli chip-debug ELF --server HOST:PORT` (rows 37 to 43, 49 and 50): a debugger for the program on a Cortex-M,
//! through the GDB server of its probe. It steps by line, sets breakpoints and watchpoints, shows the calls that led here,
//! shows and sets variables, watches values while the program runs, and takes its commands from the person, from a file or
//! from `--do`. Commands that stand behind `on halt`, `on reset` or `on download` run each time that this happens.
//!
//! Kernel speaks the remote protocol itself, so no GDB for Arm is needed. Lines, variables and calls come from the ELF's debug
//! information (`debug_info`). A breakpoint is set only while the core runs, as GDB does it, and is one of the chip's
//! comparators. When the chip has none free, the core is taken step by step instead: slow, and with no limit on how many.
//! With `--flash-breakpoints` those that are over are written into the flash as BKPT instructions, so the core runs at its own
//! speed. They stay there from one run to the next, the instruction under one is put back before the core goes over it, and
//! all of them are taken out at the end. Each change erases a sector, and the command says how many that were.
//! `live` reads a value while the core runs through the Tcl port of OpenOCD, when `--memory` names it; the GDB port alone
//! cannot, so without it the core is stopped for a moment at each look.
//! With `--core` more cores or chips are held at once, each by its own server and program.
//! The window debugs a chip with the same `Core`, through [`Session`].

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::crash::program::Program;
use crate::debug_info::{self, Func, Info, Type};
use crate::field;
use crate::flash_image::{self, Flash};
use crate::ocd_memory::Memory;
use crate::rsp::{LR, PC, Server};
use crate::values::{self, Place, View, shown};

mod rules;
mod session;
pub use rules::understood;
pub use session::{About, Answer, Call, ChipEvent, Local, Order, Placed, Request, Rule, Session, Sight, UNSEEN, Worth, address, heard, let_all_go};

pub const USAGE: &str = "kernel-cli chip-debug ELF --server HOST:PORT [--do \"COMMAND; COMMAND\" | --script FILE] [--core NAME=ELF@HOST:PORT ...] [--seconds N] [--reset \"reset halt\"] [--memory HOST:PORT] [--flash-breakpoints] [--yes]\n\n  Without --do and --script the commands are read from the terminal, one on a line.\n  --core     one more core or chip. Its commands begin with its name (m4: step), the first one is called main, and all: is for each\n  --seconds  how long a run or a step may take before the core is stopped (default 10)\n  --reset    what the server is told to reset the chip\n  --memory   the Tcl port of OpenOCD (6666 as a rule): live reads there and never stops the core\n  --flash-breakpoints  breakpoints for which the chip has no comparator are written into its flash, which wears it, and are taken out at the end\n  --yes      the command download may write the flash\n\nCommands:\n  break PLACE        stop at a function or FILE:LINE. delete PLACE takes it away\n  watch VAR [read|write|any]  stop when it is written (or read). unwatch VAR takes it away\n  run [SECONDS]      go on until something stops the core, or for so long\n  step, over, out    to the next line, into calls or over them; to the end of this function\n  instruction        one instruction\n  where, frame N     the calls that led here; choose one\n  print VAR          a variable, x.y, x->y, x[2] or *x. locals shows all of the frame\n  set VAR = VALUE    write it and read it back\n  live VAR SECONDS   its value while the program runs\n  registers          r0 to pc\n  reset, download FILE  reset and halt; write an image into the flash\n  expect VAR = VALUE    a check: exit 3 when it is not so\n  on halt|reset|download COMMAND   run a command each time\n\nExit 0 every command was done, 3 an expect failed or another build is on the chip, 5 a command could not be done, 2 bad input.";

/// Between two looks of `live`.
const LOOK: Duration = Duration::from_millis(100);
const TRAP: [&str; 2] = ["T05", "S05"];
/// Which registers the core gives through the next word while it stands (Armv7-M, C1.6.3 and C1.6.4). 18 is PSP.
const DCRSR: u32 = 0xe000_edf4;
const DCRDR: u32 = 0xe000_edf8;
/// Its bits that stop the core at the first instruction of a fault handler: VC_HARDERR, VC_INTERR, VC_BUSERR, VC_STATERR,
/// VC_CHKERR and VC_MMERR.
const DEMCR: u32 = 0xe000_edfc;
const CATCH: u32 = 0x7d0;
/// The interrupt control and state register: its low nine bits are the number of the exception whose handler runs, 0 in none.
const ICSR: u32 = 0xe000_ed04;

/// The fault that an exception number stands for (Armv7-M, B1.5.2; SecureFault is of Armv8-M). None: it is no fault.
fn fault_name(number: u32) -> Option<&'static str> {
    Some(match number {
        3 => "HardFault",
        4 => "MemManage",
        5 => "BusFault",
        6 => "UsageFault",
        7 => "SecureFault",
        _ => return None,
    })
}

/// Whether an instruction led into the handler of an exception, by lr before and after it: the core puts an EXC_RETURN there.
fn entered(before: u32, now: u32) -> bool {
    (0xffff_ff00..u32::MAX).contains(&now) && before != now
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// Why the core stands still again.
enum Stop {
    Point(u32),
    /// Which watch, and its bytes before.
    Watch(usize, Vec<u8>),
    /// The step has come to another line.
    Line,
    /// The time was over, and Kernel stopped it.
    Late,
    Signal(String),
}

struct Watch {
    text: String,
    at: u32,
    ty: Option<usize>,
    /// The number of the packet: 2 written, 3 read, 4 both.
    kind: char,
    old: Vec<u8>,
}

/// One call on the stack.
struct Frame {
    pc: u32,
    /// An address in the function: a return address can be the first one behind it.
    look: u32,
    regs: [u32; 16],
    /// None: the ELF does not say how this call is undone.
    cfa: Option<u32>,
}

/// What another thread asks of a core that runs. The command line never does.
#[derive(Default)]
struct Cut {
    /// The person wants it to stand still.
    pause: AtomicBool,
    /// Something is to be done for which it has to stand still for a moment. Only a run heeds it, and no step.
    asked: AtomicBool,
    /// Nobody wants to know any more: the chip is let go.
    gone: AtomicBool,
}

/// Whether the chip has the code of the ELF.
enum Build {
    Same,
    /// Why that is not known.
    Unknown(String),
    /// It has other code where the core stands or in main.
    Other(String),
    /// It has other code somewhere else.
    Elsewhere(String),
}

struct Core {
    name: String,
    elf: Program,
    info: Info,
    s: Server,
    reset: String,
    points: Vec<(String, Vec<u32>)>,
    /// The addresses of those that a person sees as set in the window. They, and the stops for one time only, are looked for in
    /// the chip before it runs. None: the command line, which does not look.
    sure: Option<Vec<u32>>,
    watches: Vec<Watch>,
    /// What is set in the chip now.
    set: Vec<(char, u32, u32)>,
    frame: usize,
    hooks: Vec<(String, String)>,
    notes: Vec<String>,
    /// How many of them a person at the terminal has read already.
    read: usize,
    /// The flash of the chip, when breakpoints may be written into it.
    flash: Option<Vec<Flash>>,
    /// The breakpoints that are in the flash now, with what stood there.
    burnt: BTreeMap<u32, [u8; 2]>,
    /// How many sectors were erased for them.
    erased: usize,
    cut: Arc<Cut>,
    /// What runs now ends early when something is asked.
    heeds: bool,
    /// The program memory cannot be read, so calls are found in the code of the ELF. Only a window goes on then, and says it.
    blind: bool,
    /// The innermost exception among the calls that were read last: its EXC_RETURN, and where the core saved r0 to xPSR.
    came: Option<(u32, u32)>,
    /// DEMCR as it was before Kernel asked the core to stop at faults.
    caught: Option<u32>,
}

/// The instruction BKPT 0.
const BKPT: [u8; 2] = [0x00, 0xbe];

/// The bytes of a value that a person wrote. One that does not fit is refused.
fn written(info: &Info, ty: Option<usize>, text: &str) -> Result<Vec<u8>, String> {
    let t = info.plain(ty).ok_or("the ELF does not say of which type it is")?;
    let size = info.size(ty).unwrap_or(0) as usize;
    let whole = || -> Option<i128> {
        let (minus, d) = text.strip_prefix('-').map_or((false, text), |d| (true, d));
        let c = d.strip_prefix('\'').and_then(|d| d.strip_suffix('\'')).and_then(|d| d.chars().next().filter(|c| c.is_ascii() && d.len() == 1));
        let v = match (c, d.strip_prefix("0x")) {
            (Some(c), _) => i128::from(c as u32),
            (_, Some(h)) => i128::from(u64::from_str_radix(h, 16).ok()?),
            _ => i128::from(d.parse::<u64>().ok()?),
        };
        Some(if minus { -v } else { v })
    };
    let (signed, v) = match t {
        Type::Base { kind: 4, .. } if size == 4 => return text.parse::<f32>().map(|v| v.to_le_bytes().to_vec()).map_err(|_| format!("{text} is not a number")),
        Type::Base { kind: 4, .. } if size == 8 => return text.parse::<f64>().map(|v| v.to_le_bytes().to_vec()).map_err(|_| format!("{text} is not a number")),
        Type::Base { kind: 2, .. } if text == "true" || text == "false" => (false, Some(i128::from(text == "true"))),
        Type::Base { kind: 2, .. } => (false, whole().filter(|v| (0..2).contains(v))),
        Type::Base { kind, .. } if matches!(kind, 5..=8 | 16) => (matches!(kind, 5 | 6), whole()),
        Type::Enum { values, .. } => (true, values.iter().find(|x| x.0 == text).map(|x| i128::from(x.1)).or_else(whole)),
        Type::Pointer(_) => (false, whole()),
        _ => return Err("only a number, a pointer or an enum can be set: name one field or element".into()),
    };
    let v = v.ok_or_else(|| format!("{text} is no value of its type"))?;
    let bits = 8 * size as u32;
    if !(1..=8).contains(&size) {
        return Err(format!("a value of {size} bytes cannot be set"));
    }
    let (least, most) = if signed { (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1) } else { (0, (1i128 << bits) - 1) };
    // An enum has a sign or not as the compiler likes: both are taken.
    let most = if matches!(t, Type::Enum { .. }) { (1i128 << bits) - 1 } else { most };
    if v < least || v > most {
        return Err(format!("{text} does not fit into {size} byte(s): {least} to {most}"));
    }
    Ok((v as u64).to_le_bytes()[..size].to_vec())
}

/// The address behind `watch:`, `rwatch:` or `awatch:` of a stop.
fn watched(stop: &str) -> Option<u32> {
    stop.split(';').find_map(|p| p.split_once("watch:")).and_then(|x| u32::from_str_radix(x.1, 16).ok())
}

impl Core {
    fn open(name: &str, elf: &str, server: &str, reset: &str) -> Result<(Core, Option<String>), String> {
        let mut core = Core::attach(name, elf, server, reset)?;
        let doubt = core.same_build()?;
        Ok((core, doubt))
    }

    /// Reads the program and reaches the core, and asks nothing about the build yet.
    fn attach(name: &str, elf: &str, server: &str, reset: &str) -> Result<Core, String> {
        let program = Program::open(Path::new(elf))?;
        let info = debug_info::read(elf)?;
        let s = Server::connect(server)?;
        Core::on(name, program, info, s, server, reset)
    }

    /// The core behind a server that was reached.
    fn on(name: &str, program: Program, info: Info, mut s: Server, server: &str, reset: &str) -> Result<Core, String> {
        // Why it stands still. A server that says nothing of the kind has no core that stands still.
        let t = s.ask("?")?;
        if !t.starts_with(['T', 'S']) {
            return Err(format!("the server at {server} has no core that stands still (it says \"{}\")", crate::semihost::shown(t.as_bytes())));
        }
        Ok(Core { name: name.into(), elf: program, info, s, reset: reset.into(), points: vec![], sure: None, watches: vec![], set: vec![], frame: 0, hooks: vec![], notes: vec![], read: 0, flash: None, burnt: BTreeMap::new(), erased: 0, cut: Arc::default(), heeds: false, blind: false, came: None, caught: None })
    }

    /// Whether the chip has the code of the ELF. An error says that it has other code; a text says why that is not known.
    fn same_build(&mut self) -> Result<Option<String>, String> {
        match self.build()? {
            Build::Same => Ok(None),
            Build::Unknown(why) | Build::Elsewhere(why) => Ok(Some(why)),
            Build::Other(why) => Err(why),
        }
    }

    /// Holds the code where the core stands, that of main and the beginnings of functions against the chip.
    fn build(&mut self) -> Result<Build, String> {
        let pc = self.pc()?;
        let main = self.info.find("main").ok().and_then(|v| v.first().copied());
        let mut doubt = Some("no code of this ELF could be held against the chip".to_string());
        for at in [Some(pc), main].into_iter().flatten().filter(|at| self.elf.half(*at).is_some()).collect::<Vec<_>>() {
            match crate::reset_halt::code_at(&mut self.s, &self.elf, at)? {
                Ok((_, true)) => doubt = None,
                Ok((_, false)) => return Ok(Build::Other(format!("another build is on the chip: its code at {at:#010x} is not that of {}. Flash this one first", self.elf.name))),
                Err(why) => return Ok(Build::Unknown(why)),
            }
        }
        // Two builds often begin main with the same bytes: functions all over the program are looked at too.
        for at in self.info.starts(64).into_iter().filter(|at| self.elf.half(*at).is_some()) {
            match crate::reset_halt::code_at(&mut self.s, &self.elf, at)? {
                Ok((_, true)) => {}
                Ok((_, false)) => return Ok(Build::Elsewhere(format!("the code at {at:#010x} is not that of the ELF: this is another build, or the program has changed its own code"))),
                Err(why) => return Ok(Build::Unknown(why)),
            }
        }
        Ok(doubt.map_or(Build::Same, Build::Unknown))
    }

    /// The core is to stop before its time.
    fn cut(&self) -> bool {
        let c = &self.cut;
        c.pause.load(Ordering::Relaxed) || c.gone.load(Ordering::Relaxed) || self.heeds && c.asked.load(Ordering::Relaxed)
    }

    fn late(&self, until: Instant) -> bool {
        Instant::now() >= until || self.cut()
    }

    /// Why the core stopped, or nothing when it is to be stopped now.
    fn wait(&mut self, until: Instant) -> Result<Option<String>, String> {
        loop {
            if self.cut() {
                return Ok(None);
            }
            if let Some(t) = self.s.stopped(until.min(Instant::now() + LOOK))? {
                return Ok(Some(t));
            }
            if Instant::now() >= until {
                return Ok(None);
            }
        }
    }

    /// Whether the core says that it runs.
    fn runs(&mut self) -> Result<bool, String> {
        Ok(matches!(crate::reset_halt::halted(&mut self.s)?.v.answer, quarter_report::Answer::Crossed))
    }

    fn pc(&mut self) -> Result<u32, String> {
        Ok(self.s.registers()?[PC] & !1)
    }

    fn word(&mut self, at: u32) -> Result<u32, String> {
        let b = self.s.all(at, 4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// The stack pointer of the tasks. The core itself gives it while it stands, so no server has to know it by name. None: it
    /// could not be read, as in QEMU.
    fn psp(&mut self) -> Option<u32> {
        self.s.write(DCRSR, &18u32.to_le_bytes()).ok()?;
        self.word(DCRDR).ok().filter(|v| *v != 0 && v % 4 == 0)
    }

    /// Asks the core to stop when a fault begins, where all that the fault left is still in its place. A core that cannot do
    /// that runs into its handler, and a pause finds it there.
    fn catch_faults(&mut self) {
        let Ok(was) = self.word(DEMCR) else { return };
        self.caught.get_or_insert(was);
        let _ = self.s.write(DEMCR, &(was | CATCH).to_le_bytes());
    }

    /// Whether the last instruction was one that ended in a fault. A step does not stop for DEMCR a second time: a core that goes
    /// on from here runs into the loop of its handler, and nothing would say why.
    fn faulted(&mut self, before: u32, now: u32) -> bool {
        entered(before, now) && self.word(ICSR).is_ok_and(|v| fault_name(v & 0x1ff).is_some())
    }

    fn note(&mut self, t: String) {
        if !self.notes.contains(&t) {
            self.notes.push(t);
        }
    }

    /// Notes it when it is not sure which file the line of this place is in.
    fn doubt(&mut self, at: u32) {
        let why = self.info.row(at).and_then(|r| self.info.unsure(r.file));
        if let Some(t) = why {
            self.note(t);
        }
    }

    fn at_point(&self, pc: u32) -> bool {
        self.points.iter().any(|p| p.1.contains(&pc))
    }

    // ---- running

    /// Sets what stops the core. False: the chip has no room for all of it, and nothing is set.
    fn arm(&mut self, more: &[u32]) -> Result<bool, String> {
        // Those for this time first: when room is short, the ones that stay go into the flash, and only once.
        let mut want: Vec<(char, u32, u32)> = vec![];
        let all = more.iter().chain(self.points.iter().flat_map(|p| &p.1)).map(|at| ('1', *at, 2)).chain(self.watches.iter().map(|w| (w.kind, w.at, w.old.len() as u32)));
        for w in all {
            if !want.contains(&w) {
                want.push(w);
            }
        }
        let mut burn: Vec<u32> = vec![];
        for (kind, at, len) in want {
            let mut kind = kind;
            if kind == '1' && self.burnt.contains_key(&at) {
                burn.push(at);
                continue;
            }
            if self.s.ask(&format!("Z{kind},{at:x},{len:x}"))? != "OK" {
                if kind == '1' && self.flash.as_ref().is_some_and(|f| flash_image::holds(f, at)) {
                    burn.push(at);
                    continue;
                }
                // A breakpoint that the server makes itself: J-Link writes it into the flash.
                if kind != '1' || self.s.ask(&format!("Z0,{at:x},{len:x}"))? != "OK" {
                    self.disarm()?;
                    return Ok(false);
                }
                kind = '0';
                self.note("The server made breakpoints itself, since the chip had no comparator free. J-Link writes them into the flash, and takes them out again.".into());
            }
            self.set.push((kind, at, len));
        }
        if let Err(e) = self.burn(&burn) {
            self.disarm()?;
            return Err(e);
        }
        Ok(true)
    }

    /// Makes the breakpoints in the flash just these: takes others out, and writes those that are not there yet.
    fn burn(&mut self, want: &[u32]) -> Result<(), String> {
        let Some(flash) = &self.flash else { return Ok(()) };
        let mut changes: Vec<(u32, [u8; 2])> = self.burnt.iter().filter(|b| !want.contains(b.0)).map(|b| (*b.0, *b.1)).collect();
        let mut next: BTreeMap<u32, [u8; 2]> = self.burnt.iter().filter(|b| want.contains(b.0)).map(|b| (*b.0, *b.1)).collect();
        for at in want {
            if !next.contains_key(at) {
                let old = self.s.all(*at, 2)?;
                next.insert(*at, [old[0], old[1]]);
                changes.push((*at, BKPT));
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        match flash_image::patch(&mut self.s, flash, &changes) {
            Ok(n) => {
                self.erased += n;
                self.burnt = next;
                Ok(())
            }
            Err(e) => {
                self.burnt.clear();
                Err(format!("the breakpoints in the flash were not changed: {e}. The flash can be half written: write the program into it again before you use it"))
            }
        }
    }

    /// Code as the program has it, without the breakpoints in the flash.
    fn code(&mut self, at: u32, n: usize) -> Result<Vec<u8>, String> {
        let mut b = self.s.all(at, n)?;
        for (point, old) in &self.burnt {
            for (i, x) in old.iter().enumerate() {
                if let Some(to) = (*point + i as u32).checked_sub(at).and_then(|k| b.get_mut(k as usize)) {
                    *to = *x;
                }
            }
        }
        Ok(b)
    }

    fn disarm(&mut self) -> Result<(), String> {
        for (kind, at, len) in std::mem::take(&mut self.set) {
            if self.s.ask(&format!("z{kind},{at:x},{len:x}"))? != "OK" {
                self.note(format!("the stop at {at:#010x} was not taken away again"));
            }
        }
        Ok(())
    }

    /// Whether the breakpoints at these addresses, which are set now, are in the chip: in a comparator, or as an instruction BKPT
    /// in the memory, where the server put it.
    fn seen(&mut self, at: &[u32]) -> Result<bool, String> {
        let soft: Vec<u32> = self.set.iter().filter(|x| x.0 == '0' && at.contains(&x.1)).map(|x| x.1).collect();
        for at in soft {
            if self.s.read(u64::from(at), 2)?.is_none_or(|b| b[1] != BKPT[1]) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// One instruction. Something: it ended in another way than a step does.
    fn one(&mut self) -> Result<Option<Stop>, String> {
        if !self.burnt.is_empty() {
            let pc = self.pc()?;
            // The instruction under a breakpoint has to be there when the core goes over it.
            if self.burnt.contains_key(&pc) {
                let others: Vec<u32> = self.burnt.keys().copied().filter(|at| *at != pc).collect();
                self.burn(&others)?;
            }
        }
        self.s.send("s")?;
        let Some(t) = self.s.stopped(Instant::now() + Duration::from_secs(5))? else {
            // Its answer can still come, in the place of another one.
            self.s.lost = true;
            return Err("the core did not come back from one step".into());
        };
        if !t.starts_with(['T', 'S']) {
            return Err(format!("the server's answer \"{}\" is not a stop of the core", crate::semihost::shown(t.as_bytes())));
        }
        Ok((!TRAP.iter().any(|x| t.starts_with(x))).then(|| Stop::Signal(t)))
    }

    /// The first watch whose bytes are others now.
    fn changed(&mut self) -> Result<Option<Stop>, String> {
        for i in 0..self.watches.len() {
            let (at, n) = (self.watches[i].at, self.watches[i].old.len());
            let now = self.s.all(at, n)?;
            if now != self.watches[i].old {
                return Ok(Some(Stop::Watch(i, std::mem::replace(&mut self.watches[i].old, now))));
            }
        }
        Ok(None)
    }

    /// Gets away from a breakpoint that the core stands at, and lets it run with everything set. False: there is no room in the
    /// chip, or one that has to stop it is not in it now, and it stands still.
    fn start(&mut self, more: &[u32]) -> Result<Result<bool, Stop>, String> {
        let before = self.s.registers()?;
        let pc = before[PC] & !1;
        if self.at_point(pc) || more.contains(&pc) {
            if let Some(s) = self.one()? {
                return Ok(Err(s));
            }
            if let Some(s) = self.changed()? {
                return Ok(Err(s));
            }
            let after = self.s.registers()?;
            let now = after[PC] & !1;
            if now != pc && (self.at_point(now) || more.contains(&now)) {
                return Ok(Err(Stop::Point(now)));
            }
            if self.faulted(before[LR], after[LR]) {
                return Ok(Err(Stop::Signal("T05".into())));
            }
        }
        if !self.arm(more)? {
            return Ok(Ok(false));
        }
        // A stop for this time only can take the comparator of one that stays. The server says yes to that one then, also when it
        // sets none.
        if let Some(sure) = &self.sure {
            let all: Vec<u32> = sure.iter().chain(more).copied().collect();
            if !self.seen(&all)? {
                self.disarm()?;
                return Ok(Ok(false));
            }
        }
        self.s.go()?;
        Ok(Ok(true))
    }

    /// What a stop means. Nothing: the core still runs, and is stopped now.
    fn judge(&mut self, t: Option<String>, more: &[u32]) -> Result<Stop, String> {
        let Some(t) = t else {
            self.s.halt()?;
            self.disarm()?;
            let pc = self.pc()?;
            return Ok(if self.at_point(pc) || more.contains(&pc) { Stop::Point(pc) } else { Stop::Late });
        };
        self.disarm()?;
        if !t.starts_with(['T', 'S']) {
            return Err(format!("the server's answer \"{}\" is not a stop of the core; a program that uses semihosting is read with kernel-cli semihost", crate::semihost::shown(t.as_bytes())));
        }
        if let Some(i) = watched(&t).and_then(|a| self.watches.iter().position(|w| (w.at..w.at.saturating_add(w.old.len() as u32)).contains(&a))) {
            let (at, n) = (self.watches[i].at, self.watches[i].old.len());
            let now = self.s.all(at, n)?;
            return Ok(Stop::Watch(i, std::mem::replace(&mut self.watches[i].old, now)));
        }
        let pc = self.pc()?;
        if self.at_point(pc) || more.contains(&pc) {
            return Ok(Stop::Point(pc));
        }
        if let Some(s) = self.changed()? {
            return Ok(s);
        }
        Ok(Stop::Signal(t))
    }

    /// Runs until something stops the core. `more` are addresses that stop it this time only.
    fn travel(&mut self, more: &[u32], until: Instant) -> Result<Stop, String> {
        match self.start(more)? {
            Err(s) => Ok(s),
            Ok(true) => {
                let t = self.wait(until)?;
                self.judge(t, more)
            }
            Ok(false) => {
                if let Some(w) = self.watches.iter().find(|w| w.kind != '2') {
                    return Err(format!("the chip has no comparator free to see that {} is read", w.text));
                }
                self.note("The chip had no comparator free for all breakpoints and watches, so the core was taken step by step: it ran much slower than it does alone.".into());
                let mut before = self.s.registers()?[LR];
                loop {
                    if let Some(s) = self.one()? {
                        return Ok(s);
                    }
                    if let Some(s) = self.changed()? {
                        return Ok(s);
                    }
                    let now = self.s.registers()?;
                    let pc = now[PC] & !1;
                    if self.at_point(pc) || more.contains(&pc) {
                        return Ok(Stop::Point(pc));
                    }
                    if self.faulted(before, now[LR]) {
                        return Ok(Stop::Signal("T05".into()));
                    }
                    before = now[LR];
                    if self.late(until) {
                        return Ok(Stop::Late);
                    }
                }
            }
        }
    }

    /// Runs to an address with the stack at least as high as `sp`, so not in a deeper call of the same function. Nothing: it is
    /// there.
    fn until(&mut self, at: u32, sp: u32, until: Instant) -> Result<Option<Stop>, String> {
        loop {
            match self.travel(&[at], until)? {
                Stop::Point(p) if p == at => {
                    if self.s.registers()?[13] >= sp {
                        return Ok(None);
                    }
                    if self.at_point(p) {
                        return Ok(Some(Stop::Point(p)));
                    }
                }
                s => return Ok(Some(s)),
            }
        }
    }

    /// The address that the instruction at `pc` comes back to, when it is a call: BL, or BLX with a register.
    fn call_at(&mut self, pc: u32) -> Result<Option<u32>, String> {
        let known = self.elf.half(pc).filter(|_| self.blind);
        let (a, c) = if let Some(a) = known {
            (a, self.elf.half(pc.wrapping_add(2)).unwrap_or(0))
        } else {
            let b = self.code(pc, 4)?;
            (u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[2], b[3]]))
        };
        Ok(if a >> 11 == 0b11110 && c & 0xd000 == 0xd000 {
            Some(pc.wrapping_add(4))
        } else if a & 0xff80 == 0x4780 {
            Some(pc.wrapping_add(2))
        } else {
            None
        })
    }

    /// To the next line, into a call that has lines of its own or over it.
    fn line_step(&mut self, into: bool, until: Instant) -> Result<Stop, String> {
        let mut pc = self.pc()?;
        let from = self.info.row(pc).map(|r| (r.file, r.line)).ok_or("there is no line for this place: use out or instruction")?;
        let low = self.info.func(pc).map(|f| f.low);
        loop {
            if self.late(until) {
                return Ok(Stop::Late);
            }
            let before = self.s.registers()?;
            let back = self.call_at(pc)?;
            if let Some(s) = self.one()? {
                return Ok(s);
            }
            if let Some(s) = self.changed()? {
                return Ok(s);
            }
            let now = self.s.registers()?;
            let at = now[PC] & !1;
            if self.at_point(at) {
                return Ok(Stop::Point(at));
            }
            // The handler of a fault does not come back as that of an interrupt does.
            if self.faulted(before[LR], now[LR]) {
                return Ok(Stop::Signal("T05".into()));
            }
            // An interrupt came between: its handler runs to its end, and the step goes on where it was.
            if now[LR] >= 0xffff_ff00 && before[LR] != now[LR] && back.is_none() {
                // A task has a stack of its own. Where that cannot be read, the core stands in the handler, and that is said.
                let saved = if now[LR] & 4 != 0 {
                    let Some(psp) = self.psp() else { return Ok(Stop::Line) };
                    psp
                } else {
                    now[13]
                };
                let home = self.word(saved.wrapping_add(24))? & !1;
                if let Some(s) = self.until(home, 0, until)? {
                    return Ok(s);
                }
            }
            if let Some(back) = back.filter(|b| *b != at) {
                if into && self.info.row(at).is_some() {
                    let body = self.info.func(at).map_or(at, |f: &Func| self.info.body(f));
                    if body != at {
                        if let Some(s) = self.until(body, 0, until)? {
                            return Ok(s);
                        }
                    }
                    return Ok(Stop::Line);
                }
                if let Some(s) = self.until(back, before[13], until)? {
                    return Ok(s);
                }
            }
            let at = self.pc()?;
            // Back in the function that called.
            if self.info.func(at).map(|f| f.low) != low {
                return Ok(Stop::Line);
            }
            if self.info.row(at).is_some_and(|r| r.at == at && (r.file, r.line) != from) {
                return Ok(Stop::Line);
            }
            pc = at;
        }
    }

    /// One instruction, and why the core stands again.
    fn instruction(&mut self) -> Result<Stop, String> {
        let before = self.s.registers()?[LR];
        if let Some(s) = self.one()? {
            return Ok(s);
        }
        if let Some(s) = self.changed()? {
            return Ok(s);
        }
        let now = self.s.registers()?[LR];
        Ok(if self.faulted(before, now) { Stop::Signal("T05".into()) } else { Stop::Line })
    }

    /// To the end of this function, back where it was called.
    fn out(&mut self, until: Instant) -> Result<Stop, String> {
        let (all, end) = self.frames()?;
        let (Some(up), Some(sp)) = (all.get(1), all[0].cfa) else { return Err(format!("this function has no known caller{}", end.map(|e| format!(": {e}")).unwrap_or_default())) };
        Ok(self.until(up.pc, sp, until)?.unwrap_or(Stop::Line))
    }

    // ---- looking

    /// The calls that led here, the innermost first, and why the list ends when that is not the first call of the program.
    fn frames(&mut self) -> Result<(Vec<Frame>, Option<String>), String> {
        let mut regs = self.s.registers()?;
        self.came = None;
        let mut out: Vec<Frame> = vec![];
        let mut look = regs[PC] & !1;
        loop {
            let pc = regs[PC] & !1;
            let s = &mut self.s;
            let mut word = |at: u32| s.all(at, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            let (cfa, up) = match self.info.caller(look, &regs, &mut word) {
                Ok(x) => x,
                // The handlers of startup code are loops in assembly, of which the ELF says nothing. They have used no stack, and
                // lr still has the EXC_RETURN. 0xffffffff is what lr has after a reset.
                Err(_) if out.is_empty() && (0xffff_ff00..u32::MAX).contains(&regs[LR]) => {
                    let mut up = regs;
                    up[PC] = regs[LR];
                    (regs[13], up)
                }
                Err(e) => {
                    out.push(Frame { pc, look, regs, cfa: None });
                    return Ok((out, Some(e)));
                }
            };
            out.push(Frame { pc, look, regs, cfa: Some(cfa) });
            if up[LR] == 0xffff_ffff || up[LR] == 0 {
                return Ok((out, None));
            }
            if up[PC] & !1 == pc && cfa == regs[13] {
                return Ok((out, Some("the ELF does not say who called this function".into())));
            }
            if out.len() == 64 {
                return Ok((out, Some("more than 64 calls".into())));
            }
            regs = up;
            if up[LR] >= 0xffff_ff00 {
                // The function is an exception handler: the core put r0 to r3, r12, lr, pc and xpsr on the stack before it.
                // Those of a task are on its own stack.
                let saved = if up[LR] & 4 != 0 {
                    let Some(psp) = self.psp() else { return Ok((out, Some("an interrupt came while a task ran on its own stack, and where that is could not be read".into()))) };
                    psp
                } else {
                    cfa
                };
                self.came.get_or_insert((up[LR], saved));
                let mut w = [0u32; 8];
                for (i, v) in w.iter_mut().enumerate() {
                    *v = self.word(saved.wrapping_add(4 * i as u32))?;
                }
                regs[..4].copy_from_slice(&w[..4]);
                (regs[12], regs[LR], regs[PC]) = (w[4], w[5], w[6] & !1);
                // Behind them the registers of the FPU, when bit 4 is 0, and a word that keeps the stack even to 8 bytes.
                regs[13] = saved.wrapping_add(32 + if up[LR] & 16 == 0 { 72 } else { 0 } + if w[7] & 1 << 9 != 0 { 4 } else { 0 });
                look = regs[PC];
            } else {
                look = regs[PC].wrapping_sub(2);
            }
            if self.elf.half(regs[PC] & !1).is_none() && self.elf.half(look).is_none() {
                return Ok((out, Some(format!("the return address {:#010x} is in no code of this ELF", regs[PC]))));
            }
        }
    }

    /// The innermost call alone, which takes far fewer questions than all of them.
    fn innermost(&mut self) -> Result<Frame, String> {
        let regs = self.s.registers()?;
        let pc = regs[PC] & !1;
        let s = &mut self.s;
        let mut word = |at: u32| s.all(at, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let cfa = self.info.caller(pc, &regs, &mut word).ok().map(|x| x.0);
        Ok(Frame { pc, look: pc, regs, cfa })
    }

    fn chosen(&mut self) -> Result<Frame, String> {
        let n = self.frame;
        let (all, end) = self.frames()?;
        let many = all.len();
        all.into_iter().nth(n).ok_or_else(|| format!("there is no frame {n}, only {many}{}", end.map(|e| format!(" ({e})")).unwrap_or_default()))
    }

    /// A frame as its variables need it.
    fn view(&self, f: &Frame) -> View {
        let mut regs = f.regs.map(Some);
        // r0 to r3 and r12 belong to whoever runs: a call that this one waits for may have used them, and has written lr. For a
        // function that an interrupt cut short, the core has put them all on the stack.
        if self.frame > 0 && f.look != f.pc {
            for n in [0, 1, 2, 3, 12, LR] {
                regs[n] = None;
            }
        }
        View { look: f.look, regs, cfa: f.cfa }
    }

    /// An error when a variable of this call has no place yet, neither to read nor to write.
    fn made(&self, text: &str, f: &Frame) -> Result<(), String> {
        let sign = |c: char| !c.is_ascii_alphanumeric() && c != '_';
        let name = text.trim_start_matches(|c: char| c == '*' || c.is_whitespace()).split(sign).next().unwrap_or_default();
        // A call that waits for another one has all in its place. One that an interrupt cut short can stand anywhere.
        let early = f.look == f.pc && values::variable(&self.info, name, f.look).is_ok_and(|v| self.info.unmade(v, f.look, &f.regs));
        if early { Err(format!("it has no value yet: the function has not made room for it{}", if self.frame == 0 { ". Step once" } else { "" })) } else { Ok(()) }
    }

    /// `x`, `x.y`, `x->y`, `x[2]`, `*x`: the place, the type, and whether the place stays the same when the program runs. All that
    /// reads or writes a variable asks here first.
    fn find(&mut self, text: &str, f: &Frame) -> Result<(Place, Option<usize>, bool), String> {
        self.made(text, f)?;
        let v = self.view(f);
        let Core { info, s, .. } = self;
        Ok(values::find(info, text, &v, &mut |at, n| s.all(at, n))?)
    }

    fn fetch(&mut self, p: Place, n: u64, f: &Frame) -> Result<Vec<u8>, String> {
        let v = self.view(f);
        let s = &mut self.s;
        Ok(values::fetch(p, n, &v, &mut |at, n| s.all(at, n))?)
    }

    fn value(&mut self, text: &str) -> Result<String, String> {
        let f = self.chosen()?;
        let (p, ty, _) = self.find(text, &f)?;
        let n = self.info.size(ty).filter(|n| *n > 0).ok_or("the ELF does not say how large it is")?;
        let b = self.fetch(p, n, &f)?;
        Ok(shown(&self.info, ty, &b, 0))
    }

    fn assign(&mut self, text: &str, value: &str) -> Result<String, String> {
        let f = self.chosen()?;
        let (p, ty, _) = self.find(text, &f)?;
        let b = written(&self.info, ty, value)?;
        match p {
            Place::Memory(at) => self.s.write(at, &b)?,
            Place::Register(r) if self.frame == 0 && b.len() <= 4 => {
                let mut w = f.regs[r].to_le_bytes();
                // A smaller value fills its register, with its sign.
                let signed = matches!(self.info.plain(ty), Some(Type::Base { kind: 5 | 6, .. })) && b[b.len() - 1] & 0x80 != 0;
                w[b.len()..].fill(if signed { 0xff } else { 0 });
                w[..b.len()].copy_from_slice(&b);
                self.s.set_register(r, u32::from_le_bytes(w))?;
            }
            Place::Register(_) => return Err("a variable in a register is only set in frame 0".into()),
            Place::Value(_) => return Err("the compiler has made a constant of it here, which has no place to write to".into()),
        }
        let f = self.chosen()?;
        let now = self.fetch(p, b.len() as u64, &f)?;
        if now != b {
            return Err(format!("it was written and is {} when it is read back", shown(&self.info, ty, &now, 0)));
        }
        // A watch does not stop for what the person wrote.
        for i in 0..self.watches.len() {
            let (at, n) = (self.watches[i].at, self.watches[i].old.len());
            self.watches[i].old = self.s.all(at, n)?;
        }
        Ok(shown(&self.info, ty, &now, 0))
    }

    /// The place of a frame, with its address.
    fn here(&self, f: &Frame) -> String {
        format!("{} at {:#010x}", self.info.place(f.look), f.pc)
    }
}

/// All cores, and what is said to the person.
struct Room {
    cores: Vec<Core>,
    out: String,
    /// Printed as it comes, for a person at the terminal.
    direct: bool,
    seconds: u64,
    /// Reads the memory of the first core while it runs.
    memory: Option<Memory>,
    yes: bool,
    /// An expect failed.
    failed: bool,
}

/// The commands that are known, and whether something has to stand behind them.
const KNOWN: [(&str, bool); 22] = [
    ("break", true), ("delete", true), ("watch", true), ("unwatch", true), ("run", false), ("step", false), ("over", false), ("out", false), ("instruction", false), ("where", false), ("frame", true),
    ("print", true), ("locals", false), ("set", true), ("live", true), ("registers", false), ("reset", false), ("download", true), ("expect", true), ("on", true), ("leave", false), ("help", false),
];

fn split(cmd: &str) -> (&str, &str) {
    cmd.split_once(char::is_whitespace).map_or((cmd, ""), |x| (x.0, x.1.trim()))
}

impl Room {
    fn say(&mut self, core: usize, t: &str) {
        let of = if self.cores.len() > 1 { format!("[{}] ", self.cores[core].name) } else { String::new() };
        if self.direct {
            println!("{of}{t}");
            let c = &mut self.cores[core];
            for n in &c.notes[c.read..] {
                println!("{of}Note: {n}");
            }
            c.read = c.notes.len();
            let _ = std::io::stdout().flush();
        } else {
            self.out += &format!("{of}{t}\n");
        }
    }

    /// The cores that a command is for, and the command without their name.
    fn address<'a>(&self, cmd: &'a str) -> Result<(Vec<usize>, &'a str), String> {
        let named = cmd.split_once(':').filter(|x| x.0.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && x.1.starts_with(' '));
        let Some((name, rest)) = named else { return Ok((vec![0], cmd)) };
        if name == "all" {
            return Ok(((0..self.cores.len()).collect(), rest.trim()));
        }
        let i = self.cores.iter().position(|c| c.name == name).ok_or_else(|| format!("there is no core {name}"))?;
        Ok((vec![i], rest.trim()))
    }

    /// Whether a command can be understood, before anything is done.
    fn check(&self, cmd: &str) -> Result<(), String> {
        let (_, cmd) = self.address(cmd)?;
        let (word, rest) = split(cmd);
        let (_, needs) = KNOWN.iter().find(|k| k.0 == word).ok_or_else(|| format!("there is no command {word}\n\n{USAGE}"))?;
        if *needs && rest.is_empty() {
            return Err(format!("{word} needs a word behind it\n\n{USAGE}"));
        }
        if word == "on" {
            let (event, then) = split(rest);
            if !["halt", "reset", "download"].contains(&event) || then.is_empty() {
                return Err("write on halt COMMAND, on reset COMMAND or on download COMMAND".into());
            }
            if self.address(then)?.1 != then {
                return Err("a command behind on is for the core that the event is of: write m4: on halt print x".into());
            }
            return self.check(then);
        }
        if matches!(word, "set" | "expect") && !rest.contains('=') {
            return Err(format!("write {word} VARIABLE = VALUE"));
        }
        if word == "download" && !self.yes {
            return Err("download erases and writes the flash of the chip: add --yes".into());
        }
        Ok(())
    }

    fn event(&mut self, i: usize, event: &str, inner: bool) -> Result<(), String> {
        if inner {
            return Ok(());
        }
        let todo: Vec<String> = self.cores[i].hooks.iter().filter(|h| h.0 == event).map(|h| h.1.clone()).collect();
        for cmd in todo {
            // What a command of an event does starts no event.
            self.one(i, &cmd, true).map_err(|e| format!("on {event} {cmd}: {e}"))?;
        }
        Ok(())
    }

    /// Tells where the core stands and why, and runs what is to run at each halt.
    fn arrived(&mut self, i: usize, stop: Stop, inner: bool) -> Result<(), String> {
        if self.told(i, stop, inner)? { Err("nothing stopped the core in this time (--seconds)".into()) } else { Ok(()) }
    }

    /// The same. True: nothing stopped it, only the time was over.
    fn told(&mut self, i: usize, stop: Stop, inner: bool) -> Result<bool, String> {
        let c = &mut self.cores[i];
        c.frame = 0;
        let pc = c.pc()?;
        c.doubt(pc);
        let place = format!("{} at {pc:#010x}", c.info.place(pc));
        let (why, late) = match stop {
            Stop::Point(_) => ("Breakpoint".to_string(), false),
            Stop::Line => ("Stopped".to_string(), false),
            Stop::Watch(n, old) => {
                let w = &c.watches[n];
                let (a, b) = (shown(&c.info, w.ty, &old, 0), shown(&c.info, w.ty, &w.old, 0));
                (if a == b { format!("Watch {}: used, still {a}", w.text) } else { format!("Watch {}: {a} -> {b}", w.text) }, false)
            }
            Stop::Late => ("Stopped by Kernel, the time was over".to_string(), true),
            Stop::Signal(t) => (format!("The core stopped by itself (signal {}), at a fault or a breakpoint in the program", t.get(1..3).unwrap_or_default()), false),
        };
        self.say(i, &format!("{why}: {place}"));
        self.event(i, "halt", inner)?;
        Ok(late)
    }

    /// All cores run at once. When one stops the others are stopped too.
    fn together(&mut self, which: &[usize]) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(self.seconds);
        let mut ends: Vec<Option<Stop>> = vec![];
        let mut goes: Vec<usize> = vec![];
        let mut fail = None;
        for i in which {
            let mut end = None;
            match self.cores[*i].start(&[]) {
                Ok(Ok(true)) => goes.push(*i),
                Ok(Ok(false)) => fail = Some(format!("{}: the chip has no comparator free for all its breakpoints, and cores that run together are not taken step by step", self.cores[*i].name)),
                Ok(Err(s)) => end = Some(s),
                Err(e) => fail = Some(e),
            }
            ends.push(end);
        }
        let mut first: Option<(usize, String)> = None;
        while fail.is_none() && first.is_none() && ends.iter().all(Option::is_none) && Instant::now() < until {
            for i in &goes {
                match self.cores[*i].s.stopped(Instant::now()) {
                    Ok(Some(t)) => first = Some((*i, t)),
                    Ok(None) => continue,
                    Err(e) => fail = Some(e),
                }
                break;
            }
        }
        let stopped_one = first.is_some() || ends.iter().any(Option::is_some);
        for (n, i) in which.iter().enumerate().filter(|x| goes.contains(x.1)) {
            let t = first.as_ref().filter(|f| f.0 == *i).map(|f| f.1.clone());
            match self.cores[*i].judge(t, &[]) {
                Ok(s) => ends[n] = Some(s),
                Err(e) => fail = Some(e),
            }
        }
        if let Some(e) = fail {
            return Err(e);
        }
        for (i, end) in which.iter().zip(ends) {
            match end {
                Some(Stop::Late) if stopped_one => {
                    let c = &mut self.cores[*i];
                    c.frame = 0;
                    let pc = c.pc()?;
                    c.doubt(pc);
                    let place = c.info.place(pc);
                    self.say(*i, &format!("Stopped with the others: {place} at {pc:#010x}"));
                }
                Some(s) => self.arrived(*i, s, false)?,
                None => {}
            }
        }
        Ok(())
    }

    fn command(&mut self, cmd: &str) -> Result<(), String> {
        let (which, rest) = self.address(cmd)?;
        let rest = rest.to_string();
        if which.len() > 1 && rest == "run" {
            return self.together(&which);
        }
        for i in which {
            self.one(i, &rest, false)?;
        }
        Ok(())
    }

    fn one(&mut self, i: usize, cmd: &str, inner: bool) -> Result<(), String> {
        let (word, rest) = split(cmd);
        let until = Instant::now() + Duration::from_secs(self.seconds);
        let c = &mut self.cores[i];
        match word {
            "break" => {
                let at = c.info.find(rest)?;
                at.iter().for_each(|a| c.doubt(*a));
                let places: Vec<String> = at.iter().map(|a| format!("{} at {a:#010x}", c.info.place(*a))).collect();
                c.points.retain(|p| p.0 != rest);
                c.points.push((rest.to_string(), at));
                self.say(i, &format!("Breakpoint {rest}: {}", places.join("; ")));
            }
            "delete" => {
                let before = c.points.len();
                c.points.retain(|p| p.0 != rest);
                if c.points.len() == before {
                    return Err(format!("there is no breakpoint {rest}"));
                }
            }
            "watch" => {
                let (text, kind) = rest.rsplit_once(' ').and_then(|(t, k)| Some((t.trim(), match k { "write" => '2', "read" => '3', "any" => '4', _ => return None }))).unwrap_or((rest, '2'));
                let f = c.chosen()?;
                let (p, ty, fixed) = c.find(text, &f)?;
                let Place::Memory(at) = p else { return Err(format!("{text} lies in a register or is a constant, which the chip does not watch")) };
                let n = c.info.size(ty).filter(|n| matches!(n, 1 | 2 | 4)).ok_or("only 1, 2 or 4 bytes can be watched: name one field or element")?;
                let old = c.fetch(p, n, &f)?;
                let now = shown(&c.info, ty, &old, 0);
                c.watches.retain(|w| w.text != text);
                c.watches.push(Watch { text: text.to_string(), at, ty, kind, old });
                if !fixed {
                    c.note(format!("{text} is watched at {at:#010x}, where it was when the watch was set. Behind the end of its function something else lies there."));
                }
                self.say(i, &format!("Watch {text} at {at:#010x}, now {now}"));
            }
            "unwatch" => {
                let before = c.watches.len();
                c.watches.retain(|w| w.text != rest);
                if c.watches.len() == before {
                    return Err(format!("{rest} is not watched"));
                }
            }
            "run" if !rest.is_empty() => {
                let long: f64 = rest.parse().ok().filter(|s: &f64| *s > 0.0 && *s <= 3600.0).ok_or("run: the seconds are above 0 and at most 3600")?;
                let s = c.travel(&[], Instant::now() + Duration::from_secs_f64(long))?;
                self.told(i, s, inner)?;
            }
            "run" => {
                let s = c.travel(&[], until)?;
                self.arrived(i, s, inner)?;
            }
            "step" | "over" => {
                let s = c.line_step(word == "step", until)?;
                self.arrived(i, s, inner)?;
            }
            "instruction" => {
                let s = c.instruction()?;
                self.arrived(i, s, inner)?;
            }
            "out" => {
                let s = c.out(until)?;
                self.arrived(i, s, inner)?;
            }
            "where" => {
                let (all, end) = c.frames()?;
                for (n, f) in all.iter().enumerate() {
                    let c = &mut self.cores[i];
                    c.doubt(f.look);
                    let t = format!("#{n} {}", c.here(f));
                    self.say(i, &t);
                }
                if let Some(e) = end {
                    self.say(i, &format!("The list ends here: {e}"));
                }
            }
            "frame" => {
                let old = c.frame;
                c.frame = rest.parse().map_err(|_| format!("frame {rest}: write its number"))?;
                match c.chosen() {
                    Ok(f) => {
                        c.doubt(f.look);
                        let t = format!("#{} {}", c.frame, c.here(&f));
                        self.say(i, &t);
                    }
                    Err(e) => {
                        c.frame = old;
                        return Err(e);
                    }
                }
            }
            "print" => {
                let v = c.value(rest)?;
                self.say(i, &format!("{rest} = {v}"));
            }
            "locals" => {
                let f = c.chosen()?;
                let mut names: Vec<String> = vec![];
                for v in &c.info.vars {
                    if v.scope.as_ref().is_some_and(|s| s.iter().any(|r| (r.0..r.1).contains(&f.look))) && !names.contains(&v.name) {
                        names.push(v.name.clone());
                    }
                }
                let lines: Vec<String> = names.iter().map(|n| format!("{n} = {}", c.value(n).unwrap_or_else(|e| format!("({e})")))).collect();
                for l in lines {
                    self.say(i, &l);
                }
            }
            "set" => {
                let (name, value) = rest.split_once('=').ok_or("write set VARIABLE = VALUE")?;
                let v = c.assign(name.trim(), value.trim())?;
                self.say(i, &format!("{} = {v}", name.trim()));
            }
            "expect" => {
                let (name, value) = rest.split_once('=').ok_or("write expect VARIABLE = VALUE")?;
                let (name, value) = (name.trim(), value.trim());
                let f = c.chosen()?;
                let (p, ty, _) = c.find(name, &f)?;
                let want = written(&c.info, ty, value)?;
                let got = c.fetch(p, want.len() as u64, &f)?;
                let now = shown(&c.info, ty, &got, 0);
                self.failed |= got != want;
                self.say(i, &if got == want { format!("PASS {name} = {now}") } else { format!("FAIL {name} = {now}, expected {value}") });
            }
            "live" => self.live(i, rest, inner)?,
            "registers" => {
                let r = c.s.registers()?;
                let names = ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12", "sp", "lr", "pc"];
                for row in names.iter().zip(r).collect::<Vec<_>>().chunks(4) {
                    let t: Vec<String> = row.iter().map(|(n, v)| format!("{n:<3} {v:#010x}")).collect();
                    self.say(i, &t.join("  "));
                }
            }
            "reset" => {
                crate::reset_halt::reset(&mut c.s, &c.reset.clone())?;
                // "reset" alone lets the core run on some servers: what is read then is not where it stands.
                if c.runs()? {
                    return Err("the chip was reset and is not halted: give --reset \"reset halt\"".into());
                }
                c.frame = 0;
                for n in 0..c.watches.len() {
                    let (at, len) = (c.watches[n].at, c.watches[n].old.len());
                    c.watches[n].old = c.s.all(at, len)?;
                }
                let pc = c.pc()?;
                c.doubt(pc);
                let t = format!("Reset: {} at {pc:#010x}", c.info.place(pc));
                self.say(i, &t);
                self.event(i, "reset", inner)?;
            }
            "download" => {
                c.burn(&[])?;
                let n = crate::flash_image::download(&mut c.s, rest)?;
                c.same_build()?;
                self.say(i, &format!("Download {rest}: {n} bytes written and read back"));
                self.event(i, "download", inner)?;
            }
            "on" => {
                let (event, then) = split(rest);
                c.hooks.push((event.to_string(), then.to_string()));
            }
            "leave" => {
                c.burn(&[])?;
                // The server lets the core run on.
                if c.s.ask("D")? != "OK" {
                    return Err("the server did not let the core go".into());
                }
                self.say(i, "The core runs on, and Kernel has let it go");
            }
            _ => self.say(i, USAGE),
        }
        Ok(())
    }

    fn live(&mut self, i: usize, rest: &str, inner: bool) -> Result<(), String> {
        let (text, seconds) = rest.rsplit_once(' ').ok_or("write live VARIABLE SECONDS")?;
        let text = text.trim();
        let long: f64 = seconds.parse().ok().filter(|s: &f64| *s > 0.0 && *s <= 3600.0).ok_or("live: the seconds are above 0 and at most 3600")?;
        let c = &mut self.cores[i];
        let f = c.chosen()?;
        let (p, ty, fixed) = c.find(text, &f)?;
        if !fixed {
            return Err(format!("{text} has no fixed place in the memory, so it cannot be read while the program runs"));
        }
        let n = c.info.size(ty).filter(|n| *n > 0).ok_or("the ELF does not say how large it is")?;
        if let (Place::Memory(at), true) = (p, self.memory.is_some()) {
            return self.live_running(i, text, (at, ty, n), long, inner);
        }
        let (began, end) = (Instant::now(), Instant::now() + Duration::from_secs_f64(long));
        let mut last: Option<Vec<u8>> = None;
        let mut looks = 0;
        loop {
            let c = &mut self.cores[i];
            let now = c.fetch(p, n, &f)?;
            looks += 1;
            if last.as_ref() != Some(&now) {
                let t = format!("{:.1} s  {text} = {}", began.elapsed().as_secs_f64(), shown(&c.info, ty, &now, 0));
                self.say(i, &t);
                last = Some(now);
            }
            if Instant::now() >= end {
                break;
            }
            match self.cores[i].travel(&[], end.min(Instant::now() + LOOK))? {
                Stop::Late => {}
                s => return self.arrived(i, s, inner),
            }
        }
        self.cores[i].frame = 0;
        self.cores[i].note("live halts the core for a moment at each look, about ten times a second, so the timing of the program is not its own, and a value between two looks is not seen. With --memory and OpenOCD the core is not stopped.".into());
        self.say(i, &format!("{looks} looks. The core stands still again"));
        Ok(())
    }

    /// `live` over the second port: the core is let go once, and stopped once, at the end of the time.
    fn live_running(&mut self, i: usize, text: &str, value: (u32, Option<usize>, u64), long: f64, inner: bool) -> Result<(), String> {
        let (at, ty, n) = value;
        let n = usize::try_from(n).ok().filter(|n| *n <= 4096).ok_or("it has too many bytes to show")?;
        let Some(memory) = &mut self.memory else { return Err("there is no --memory".into()) };
        let c = &mut self.cores[i];
        // Both ports have to speak of the same core: while it stands still they give the same.
        let mut now = memory.read(at, n)?;
        if now != c.s.all(at, n)? {
            return Err(format!("the port of --memory gives other bytes at {at:#010x} than the GDB server: it is of another core or chip"));
        }
        let mut seen = vec![(0.0, now.clone())];
        let mut looks = 1;
        match c.start(&[])? {
            Err(s) => return self.arrived(i, s, inner),
            Ok(false) => return Err("the chip has no comparator free for all breakpoints and watches, and a core that is taken step by step does not run: delete some, or use --flash-breakpoints".into()),
            Ok(true) => {}
        }
        let began = Instant::now();
        let end = began + Duration::from_secs_f64(long);
        let mut fail = None;
        let stopped = loop {
            if let Some(t) = c.s.stopped(end.min(Instant::now() + LOOK))? {
                break Some(t);
            }
            match memory.read(at, n) {
                Ok(b) => {
                    looks += 1;
                    if b != now {
                        seen.push((began.elapsed().as_secs_f64(), b.clone()));
                        now = b;
                    }
                }
                Err(e) => fail = Some(e),
            }
            if fail.is_some() || Instant::now() >= end {
                break None;
            }
        };
        let stop = c.judge(stopped, &[])?;
        c.frame = 0;
        let lines: Vec<String> = seen.iter().map(|(t, b)| format!("{t:.1} s  {text} = {}", shown(&c.info, ty, b, 0))).collect();
        for l in lines {
            self.say(i, &l);
        }
        if let Some(e) = fail {
            return Err(e);
        }
        let Stop::Late = stop else { return self.arrived(i, stop, inner) };
        self.say(i, &format!("{looks} looks while the core ran. It was stopped once, now"));
        Ok(())
    }
}

/// The commands of a text: one on a line, or with ; between them. A # begins a remark.
fn commands(text: &str) -> Vec<String> {
    text.lines().map(|l| l.split('#').next().unwrap_or_default()).flat_map(|l| l.split(';')).map(str::trim).filter(|c| !c.is_empty()).map(String::from).collect()
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["server", "do", "script", "core", "seconds", "reset", "memory"], &["yes", "flash-breakpoints"], USAGE)?;
    let elf = &o.files(1, USAGE)?[0];
    let server = o.need("server", USAGE)?;
    let seconds: u64 = o.one("seconds")?.map_or(Ok(10), str::parse::<u64>).ok().filter(|s| (1..=3600).contains(s)).ok_or("--seconds is 1 to 3600")?;
    let reset = o.one("reset")?.unwrap_or("reset halt");
    if !["reset halt", "reset init", "reset", "system_reset"].contains(&reset) {
        return Err(format!("--reset \"{reset}\": write \"reset halt\", \"reset init\", \"reset\" or \"system_reset\""));
    }
    let script = match (o.one("do")?, o.one("script")?) {
        (Some(_), Some(_)) => return Err("give --do or --script, one of them".into()),
        (Some(t), None) => Some(commands(t)),
        (None, Some(p)) => Some(commands(&field::read_text(p)?)),
        (None, None) => None,
    };
    let mut list = vec![("main".to_string(), elf.clone(), server.to_string())];
    for c in o.many("core") {
        let (name, rest) = c.split_once('=').ok_or_else(|| format!("--core {c}: write NAME=ELF@HOST:PORT"))?;
        let (elf, at) = rest.rsplit_once('@').ok_or_else(|| format!("--core {c}: write NAME=ELF@HOST:PORT"))?;
        if name.is_empty() || name == "all" || list.iter().any(|l| l.0 == name) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("--core {c}: {name} is not a free name of letters and digits"));
        }
        list.push((name.to_string(), elf.to_string(), at.to_string()));
    }
    // Two cores can run from one flash: a breakpoint of the one would stop the other.
    if o.flag("flash-breakpoints") && list.len() > 1 {
        return Err("--flash-breakpoints is for one core, without --core".into());
    }
    let mut room = Room { cores: vec![], out: String::new(), direct: script.is_none(), seconds, memory: None, yes: o.flag("yes"), failed: false };
    let mut open: Vec<String> = vec![];
    for (name, elf, at) in &list {
        match Core::open(name, elf, at, reset) {
            Ok((mut core, doubt)) => {
                if o.flag("flash-breakpoints") {
                    core.flash = Some(flash_image::flash(&mut core.s)?);
                }
                open.extend(doubt.map(|d| format!("{name}: whether the chip has this build: {d}")));
                room.cores.push(core);
            }
            Err(e) if e.starts_with("another build") => return Ok((format!("FAIL: {name}: {e}\n"), 3)),
            Err(e) => return Err(e),
        }
    }
    if let Some(at) = o.one("memory")? {
        // OpenOCD reads from the core that it has chosen itself.
        if room.cores.len() > 1 {
            return Err("--memory is for one core, without --core".into());
        }
        room.memory = Some(Memory::connect(at)?);
    }
    for cmd in script.iter().flatten() {
        room.check(cmd)?;
    }
    for i in 0..room.cores.len() {
        let c = &mut room.cores[i];
        let pc = c.pc()?;
        c.doubt(pc);
        let t = format!("{} stands at {} at {pc:#010x}", c.elf.name, c.info.place(pc));
        room.say(i, &t);
    }
    match script {
        Some(all) => {
            for cmd in all {
                if let Err(e) = room.command(&cmd) {
                    // What comes behind it counts on it.
                    open.push(format!("{cmd}: {e}. The commands behind it were not run"));
                    break;
                }
            }
        }
        None => {
            for line in std::io::stdin().lock().lines() {
                let line = match line {
                    Ok(l) => l,
                    Err(e) => {
                        open.push(format!("the commands could not be read further: {e}"));
                        break;
                    }
                };
                for cmd in commands(&line) {
                    let done = room.check(&cmd).and_then(|()| room.command(&cmd));
                    if let Err(e) = done {
                        println!("Not done: {e}");
                        open.push(format!("{cmd} was not done"));
                    }
                }
            }
        }
    }
    for c in &mut room.cores {
        if let Err(e) = c.burn(&[]) {
            open.push(format!("the breakpoints in the flash of {}: {e}", c.name));
        }
        if c.erased > 0 {
            let n = c.erased;
            c.note(format!("Breakpoints for which the chip had no comparator were written into its flash and taken out again: {n} times a sector was erased. A sector stands some thousand times."));
        }
    }
    let mut out = std::mem::take(&mut room.out);
    for c in &room.cores {
        for n in &c.notes[c.read..] {
            out += &format!("Note: {n}\n");
        }
    }
    for w in &open {
        out += &format!("Not checked: {w}\n");
    }
    Ok((out, if room.failed { 3 } else if open.is_empty() { 0 } else { 5 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::values::base;

    #[test]
    fn values_are_shown_and_written_by_their_type() {
        let mut info = Info::default();
        info.types.insert(1, Type::Base { size: 2, kind: 5 });
        info.types.insert(2, Type::Enum { size: 1, values: vec![("OFF".into(), 0), ("ON".into(), 3)] });
        info.types.insert(3, Type::Struct { size: 4, fields: vec![("a".into(), 0, Some(1), false), ("b".into(), 2, Some(2), false)] });
        info.types.insert(4, Type::Same(Some(1)));
        info.types.insert(5, Type::Array { of: Some(4), counts: vec![2] });
        assert_eq!(shown(&info, Some(4), &[0xfe, 0xff], 0), "-2");
        assert_eq!(shown(&info, Some(3), &[1, 0, 3, 0], 0), "{a = 1, b = ON (3)}");
        assert_eq!(shown(&info, Some(5), &[1, 0, 2, 0], 0), "[1, 2]");
        info.types.insert(6, Type::Enum { size: 1, values: vec![("NONE".into(), -1), ("ONE".into(), 1)] });
        assert_eq!((shown(&info, Some(6), &[0xff], 0), shown(&info, Some(6), &[1], 0)), ("NONE (255)".into(), "ONE (1)".into()));
        assert_eq!(written(&info, Some(1), "-2"), Ok(vec![0xfe, 0xff]));
        assert_eq!(written(&info, Some(2), "ON"), Ok(vec![3]));
        assert!(written(&info, Some(1), "32768").is_err() && written(&info, Some(1), "x").is_err() && written(&info, Some(3), "1").is_err());
        assert_eq!((base(8, b"A"), base(4, &1.5f32.to_le_bytes()), base(7, &[0, 1])), ("65 'A'".into(), "1.5".into(), "256".into()));
        assert_eq!((watched("T05watch:20000004;"), watched("T05thread:1;"), watched("T05thread:1;rwatch:10;")), (Some(0x2000_0004), None, Some(16)));
    }

    #[test]
    fn the_way_into_a_fault_is_told_from_a_call_and_from_a_reset() {
        assert_eq!([0, 2, 3, 4, 5, 6, 7, 11, 15].map(fault_name), [None, None, Some("HardFault"), Some("MemManage"), Some("BusFault"), Some("UsageFault"), Some("SecureFault"), None, None]);
        // From main with its own stack, from a task with registers of the FPU, and a call.
        assert!(entered(0x0800_0123, 0xffff_fff9) && entered(0x0800_0123, 0xffff_ffed) && !entered(0x0800_0123, 0x0800_0457));
        // A step inside of the handler, and lr as a reset leaves it.
        assert!(!entered(0xffff_fff9, 0xffff_fff9) && !entered(0x0800_0123, 0xffff_ffff));
        // The bits of DEMCR that stop at a fault: 4, 6, 7, 8, 9 and 10. Bit 0 would stop at each reset.
        assert_eq!(CATCH, [4, 6, 7, 8, 9, 10].iter().fold(0, |a, b| a | 1u32 << b));
    }

    /// Two things that no compiler writes and a damaged or hostile ELF can say: an array of itself, whose size was asked for until
    /// the stack was full, and a field that lies past the end of all numbers.
    #[test]
    fn types_that_cannot_be_are_not_read() {
        let mut info = Info::default();
        info.types.insert(1, Type::Array { of: Some(1), counts: vec![2] });
        info.types.insert(2, Type::Base { size: 1, kind: 7 });
        info.types.insert(3, Type::Struct { size: 1, fields: vec![("a".into(), u64::MAX, Some(2), false), ("b".into(), 0, Some(2), false)] });
        assert_eq!(info.size(Some(1)), None);
        assert_eq!(shown(&info, Some(1), &[1, 2], 0), "bytes 01 02");
        assert_eq!(shown(&info, Some(3), &[7], 0), "{a = (not read), b = 7}");
    }

    #[test]
    fn a_text_of_commands_is_taken_apart() {
        assert_eq!(commands("break main; run # to main\n\n# all\nstep\n"), ["break main", "run", "step"]);
    }
}

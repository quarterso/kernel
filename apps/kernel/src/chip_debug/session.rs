//! A chip that is debugged from a window. The session has a thread of its own, which owns the [`Core`] that the command line uses
//! too. The window gives it orders and hears of events, and waits for neither.
//!
//! While the core runs, the thread waits in short looks. Three marks end that wait: the person pauses, an order came for which the
//! core has to stand for a moment (a breakpoint was set), or nobody wants the session any more. In the last case the breakpoints
//! are out of the chip already, the server is asked to let it run on, and the last event says whether it did.
//!
//! What is not known is never shown as a value: a variable that cannot be read has the reason in the place of its value.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use super::{Build, Core, Cut, Frame, ICSR, LOOK, Stop, Watch, fault_name};
use crate::crash::program::Program;
use crate::crash::read::{Crash, Reg};
use crate::crash::{self, say};
use crate::debug_info::{self, Info, there, tidy};
use crate::rsp::{LR, PC, Server};
use crate::values::{Place, shown};

/// How long the program memory may be read to hold it against the ELF, when a session begins.
const COMPARE: Duration = Duration::from_secs(3);

/// Bytes at the beginning of the program that a tool may write after the link, such as the checksum in the vector table of an
/// NXP LPC. The ELF has 0 there (`crash::flash` has the same rule).
const HEAD: u32 = 32;

/// The names of the registers that a server gives for `g`.
const NAMES: [&str; 16] = ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12", "sp", "lr", "pc"];

/// Why a breakpoint is not shown as set although the server said yes. A server can take one for the flash that never gets there:
/// OpenOCD writes its instruction as into RAM. J-Link has flash breakpoints that work, and may not show them in the memory.
pub const UNSEEN: &str = "the chip gave it no comparator. The server says that it set this one itself, and Kernel does not see it in the memory of the chip: the program may not stop here";

/// The most RAM that is read to find the tasks. More would take too long.
const MOST_RAM: usize = 512 * 1024;

/// Said when a step may need a comparator that a breakpoint has.
const TIGHT: &str = "The breakpoints use all comparators of the chip. A step over a function, or a run to a line, now goes instruction by instruction, and can take very long. Pause ends it. With one breakpoint less it is fast again.";

/// What a session begins with.
pub struct Request {
    pub elf: PathBuf,
    /// The project, where the sources are looked for when the ELF was built in another folder.
    pub root: PathBuf,
    /// HOST:PORT of the GDB server, as [`address`] gives it.
    pub server: String,
    /// How long the server may take until it listens. Zero for one that runs already.
    pub patience: Duration,
    /// File and line, counted from 1.
    pub points: Vec<(PathBuf, u32)>,
    pub watches: Vec<String>,
}

/// What a breakpoint asks before it stops, and what it writes in place of stopping. Kernel works it out: the chip stands at the
/// line for a moment each time that it comes there. A step stops there whatever the rule says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rule {
    pub path: PathBuf,
    /// Counted from 1.
    pub line: u32,
    /// It stops only when this holds. Empty: always.
    pub when: String,
    /// It writes this and goes on, with the values of the names in { }. Empty: it stops.
    pub write: String,
}

/// The value of a name, or why there is none.
pub type Answer = Box<dyn FnOnce(Result<Worth, String>) + Send>;

pub enum Order {
    Go,
    Over,
    Into,
    Out,
    /// Runs to a line.
    To(PathBuf, u32),
    /// Resets the chip and leaves it standing at its first instruction.
    Reset,
    /// All breakpoints, in the place of those before.
    Points(Vec<(PathBuf, u32)>),
    /// All rules of breakpoints, in the place of those before. The breakpoints themselves come with `Points`.
    Rules(Vec<Rule>),
    /// The names whose change stops the core, in the place of those before.
    Guards(Vec<String>),
    /// Every task of FreeRTOS or Zephyr, with its state, its stack and its calls, as text. Read while the chip stands.
    Tasks(Box<dyn FnOnce(Result<String, String>) + Send>),
    /// Reads the same stop again. `call` counts from the innermost one, and None stays with the one that is shown.
    Look { call: Option<usize>, watches: Vec<String> },
    /// Reads one name.
    Value(String, Answer),
    /// Writes a variable, and reads it back.
    Set(String, String, Answer),
    /// The registers of one peripheral by the names of the maker's SVD file, read while the chip stands.
    Peripheral { svd: PathBuf, name: String, answer: Box<dyn FnOnce(Result<String, String>) + Send> },
}

/// A value as a person writes it in C, and its type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worth {
    pub value: String,
    pub kind: String,
}

/// One call. The innermost is the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub function: String,
    /// Empty when the ELF names no line.
    pub path: PathBuf,
    pub line: u32,
    pub pc: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    pub name: String,
    pub argument: bool,
    pub worth: Result<Worth, String>,
}

/// What is seen while the core stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sight {
    pub calls: Vec<Call>,
    /// Why the list of calls ends, when that is not the first call of the program.
    pub end: Option<String>,
    /// The call that the values are of.
    pub call: usize,
    pub locals: Vec<Local>,
    pub watches: Vec<(String, Result<Worth, String>)>,
    /// Of that call. None: another call may have used it since.
    pub registers: Vec<(&'static str, Option<u32>)>,
    /// Why it is not sure that the line of that call is in the file that is shown for it.
    pub unsure: Option<String>,
    /// The core is in the handler of a fault: its registers as the text that the page of a crash reads.
    pub fault: Option<String>,
}

/// Where a breakpoint ended up. `why` is None when the chip took it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub path: PathBuf,
    pub line: u32,
    pub why: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub program: PathBuf,
    /// When the file was written.
    pub built: Option<SystemTime>,
    pub server: String,
    /// Why it is not known that the chip has this program. None: it was read from the chip and is the same.
    pub doubt: Option<String>,
    /// The sources whose name another source has too, each with as many folders before it as tell it from the others.
    pub names: BTreeMap<PathBuf, String>,
}

#[derive(Debug)]
pub enum ChipEvent {
    Connected(About),
    Points(Vec<Placed>),
    /// From here on, what was read before is old.
    Runs,
    /// It stands, and why.
    Stands(String, Sight),
    /// The same stop, read again.
    Seen(Sight),
    /// A line of the server, or a remark of Kernel.
    Said(String),
    /// An order that was not done.
    Refused(String),
    /// The change of this value does not stop the core, although that was asked for. The reason came before it.
    Unguarded(String),
    /// The last event. `good`: it was ended by the person and the chip was let go.
    Ended { words: String, good: bool },
}

/// HOST:PORT from what a person typed. A port alone is one of this computer.
pub fn address(text: &str) -> Result<String, String> {
    let t = text.trim();
    let (host, port) = t.rsplit_once(':').unwrap_or(("", t));
    // The servers of the probes listen on IPv4, and localhost can be the IPv6 address first.
    let host = if host.is_empty() || host.eq_ignore_ascii_case("localhost") { "127.0.0.1" } else { host };
    match port.parse::<u16>() {
        Ok(p) if p > 0 && !host.contains(char::is_whitespace) => Ok(format!("{host}:{p}")),
        _ => Err(format!("\"{t}\" is no address. Write HOST:PORT, such as 127.0.0.1:3333.")),
    }
}

/// The sessions whose threads still run, and the last words of those that could not let their chip go, until a person hears them.
struct Open {
    cuts: Vec<Arc<Cut>>,
    words: Vec<String>,
}

static OPEN: Mutex<Open> = Mutex::new(Open { cuts: Vec::new(), words: Vec::new() });

fn open() -> MutexGuard<'static, Open> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lets every chip go, for a program that ends. It waits a moment and not longer. Gives what a person has to know: that a chip
/// may stand still now.
pub fn let_all_go() -> Vec<String> {
    let until = Instant::now() + Duration::from_secs(2);
    open().cuts.iter().for_each(|c| c.gone.store(true, Ordering::Release));
    while !open().cuts.is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut o = open();
    let left = o.cuts.len();
    let mut words = std::mem::take(&mut o.words);
    if left > 0 {
        words.push("The server of the chip did not answer in time. The chip may stand still, with a breakpoint in it: reset it.".into());
    }
    words
}

/// A person sees these last words of a session now, so they are not said again at the end. False: they are not of a chip that
/// may stand still, or they were taken already.
pub fn heard(words: &str) -> bool {
    let mut o = open();
    let at = o.words.iter().position(|w| w == words);
    at.map(|i| o.words.remove(i)).is_some()
}

/// Takes a session off the list when its thread ends, also when that was by a fault of ours.
struct Listed(Arc<Cut>);

impl Drop for Listed {
    fn drop(&mut self) {
        open().cuts.retain(|c| !Arc::ptr_eq(c, &self.0));
    }
}

/// The window's end of a session. Dropped, it lets the chip go, and waits for nothing.
pub struct Session {
    orders: Sender<Order>,
    cut: Arc<Cut>,
}

impl Session {
    /// Connects on a thread of its own. All that happens comes to `tell`, the last of it [`ChipEvent::Ended`].
    pub fn start(request: Request, tell: impl Fn(ChipEvent) + Send + 'static) -> Session {
        let cut = Arc::<Cut>::default();
        let (orders, todo) = channel();
        open().cuts.push(cut.clone());
        let listed = Listed(cut.clone());
        let mine = cut.clone();
        std::thread::spawn(move || {
            let (words, good) = match reach(&request, &mine) {
                Err(e) => (e, false),
                Ok(reached) => {
                    let (words, good) = work(&request, reached, &todo, &mine, &tell);
                    if !good {
                        open().words.push(words.clone());
                    }
                    (words, good)
                }
            };
            // Off the list first, so that who hears the last event finds no thread that still has the chip.
            drop(listed);
            tell(ChipEvent::Ended { words, good });
        });
        Session { orders, cut }
    }

    pub fn order(&self, order: Order) {
        // A pause that was asked for before this belongs to the run before.
        if matches!(order, Order::Go | Order::Over | Order::Into | Order::Out | Order::To(..)) {
            self.cut.pause.store(false, Ordering::Release);
        }
        // A look at a program that runs waits for its next stop, and stops it for nothing.
        let now = !matches!(order, Order::Look { .. });
        // An error means that the session has ended, and its last event says so.
        let _ = self.orders.send(order);
        if now {
            self.cut.asked.store(true, Ordering::Release);
        }
    }

    /// Stops the core, also in the middle of a step that takes long.
    pub fn pause(&self) {
        self.cut.pause.store(true, Ordering::Release);
    }

    /// Lets the chip go. The last event says whether it runs on.
    pub fn leave(&self) {
        self.cut.gone.store(true, Ordering::Release);
    }

    /// Waits until the chip was let go. False: not within this time.
    pub fn left(&self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        while open().cuts.iter().any(|c| Arc::ptr_eq(c, &self.cut)) {
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.leave();
    }
}

/// A run and a step end when something stops them. A year is longer than anybody waits.
fn far() -> Instant {
    Instant::now() + Duration::from_secs(365 * 24 * 3600)
}

/// The life of a session from the server on. Gives its last words, and whether the chip was let go as it should.
fn work(r: &Request, reached: (Program, Info, Server), todo: &Receiver<Order>, cut: &Arc<Cut>, tell: &dyn Fn(ChipEvent)) -> (String, bool) {
    let (core, doubt) = match connect(r, reached, cut) {
        Ok(x) => x,
        Err(e) => return (e, false),
    };
    let shown = sources(&core.info.full, &r.root);
    let names = core.info.alike().into_iter().map(|(i, name)| (shown[i].clone(), name)).collect();
    tell(ChipEvent::Connected(About { program: r.elf.clone(), built: core.elf.modified, server: r.server.clone(), doubt, names }));
    let files = shown.iter().map(|f| real(f)).collect();
    let mut d = Desk { core, files, shown, server: r.server.clone(), watches: r.watches.clone(), goes: false, to: vec![], runs: false, told: vec![], rules: vec![], tell };
    let served = d.begin(&r.points).and_then(|()| d.serve(todo));
    match served {
        Ok(()) => d.leave(),
        Err(e) => (format!("The connection to {} was lost: {}. Whether the chip runs or stands is not known.", r.server, e.trim_end_matches('.')), false),
    }
}

/// Where a source of the ELF is on this computer: where it was compiled, else at the end of that path in the project.
fn here(full: &str, root: &Path) -> PathBuf {
    let at = Path::new(full);
    if there(full) {
        // The window names the files of a project from its folder, which can be a link to where the compiler saw them.
        return match real(at).strip_prefix(real(root)) {
            Ok(inside) => root.join(inside),
            Err(_) => at.into(),
        };
    }
    let parts = tidy(full);
    // What lies above the beginning is not known.
    let from = parts.iter().take_while(|p| *p == "..").count();
    (from..parts.len()).map(|from| root.join(parts[from..].join("/"))).find(|p| p.is_file()).unwrap_or_else(|| at.into())
}

/// The same for all sources. A file of the project that two of them could be is none of those that were built elsewhere: a
/// breakpoint in one main.c would stop in another one.
fn sources(full: &[String], root: &Path) -> Vec<PathBuf> {
    let found: Vec<PathBuf> = full.iter().map(|f| here(f, root)).collect();
    let guessed = |i: usize| !there(&full[i]);
    (0..full.len())
        .map(|i| {
            let two = guessed(i) && (0..full.len()).any(|j| j != i && found[j] == found[i] && tidy(&full[j]) != tidy(&full[i]));
            if two { PathBuf::from(&full[i]) } else { found[i].clone() }
        })
        .collect()
}

fn real(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.into())
}

/// Reads the program and reaches the server. Nothing was done to the chip when that fails.
fn reach(r: &Request, cut: &Cut) -> Result<(Program, Info, Server), String> {
    let path = r.elf.to_str().ok_or("The path of the program has signs that are no text.")?;
    let program = Program::open(&r.elf)?;
    let info = debug_info::read(path)?;
    let until = Instant::now() + r.patience;
    loop {
        match Server::connect(&r.server) {
            Ok(s) => return Ok((program, info, s)),
            Err(e) if Instant::now() >= until => return Err(format!("No GDB server answers: {}. Start the server of your probe first.", e.trim_end_matches('.'))),
            Err(_) if cut.gone.load(Ordering::Acquire) => return Err("Nothing was connected.".into()),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// Stops the chip and holds it against the program. A chip with another program is let go again.
fn connect(r: &Request, reached: (Program, Info, Server), cut: &Arc<Cut>) -> Result<(Core, Option<String>), String> {
    let (program, info, server) = reached;
    let name = r.elf.file_name().unwrap_or_default().to_string_lossy().into_owned();
    // A server can stop the chip as soon as somebody connects.
    let mut core = Core::on("chip", program, info, server, &r.server, "reset halt").map_err(|e| format!("Not debugged: {}. The chip may stand still now: reset it if it does.", e.trim_end_matches('.')))?;
    core.cut = cut.clone();
    core.sure = Some(vec![]);
    let refused = match compared(&mut core) {
        Ok(Build::Same) => match core.runs() {
            Ok(false) => return Ok((core, None)),
            Ok(true) => "the server says that the core stands still, and the core says that it runs".to_string(),
            Err(e) => e,
        },
        Ok(Build::Unknown(why)) => {
            core.blind = true;
            match core.runs() {
                Ok(false) => return Ok((core, Some(why))),
                Ok(true) => "the server says that the core stands still, and the core says that it runs".to_string(),
                Err(e) => e,
            }
        }
        Ok(Build::Other(why) | Build::Elsewhere(why)) => format!("the chip does not have {name} in it, so every line and value would be a wrong one. {why}"),
        Err(e) => e,
    };
    // Reaching the chip has stopped it.
    let (_, left) = core.let_go();
    Err(format!("Not debugged: {}. {}", refused.trim_end_matches('.'), if left { "The server was asked to let the chip run on." } else { "The chip may stand still now." }))
}

/// Whether the chip has this program: first the places that the command line looks at, then all of it, as far as time allows.
fn compared(core: &mut Core) -> Result<Build, String> {
    match core.build()? {
        Build::Same => {}
        other => return Ok(other),
    }
    if core.elf.cut {
        return Ok(Build::Unknown("not all of the program is in its file".into()));
    }
    let until = Instant::now() + COMPARE;
    let Core { elf, s, cut, .. } = core;
    let first = elf.loaded().filter(|p| !p.0.ram).map(|p| p.0.at).min().unwrap_or(0);
    // What is loaded into the RAM changes there, and so does a variable that runs where it is loaded to.
    let mut parts: Vec<_> = elf.loaded().filter(|(l, _)| !l.ram && !l.varies && !l.note).collect();
    parts.sort_by_key(|p| !p.0.code);
    let all: usize = parts.iter().map(|p| p.1.len()).sum();
    let mut done = 0;
    let mut data: Option<u32> = None;
    for (l, want) in parts {
        for (i, part) in want.chunks(256).enumerate() {
            let at = l.at.wrapping_add(256 * i as u32);
            if Instant::now() >= until || cut.gone.load(Ordering::Acquire) {
                return Ok(Build::Unknown(format!("only the first {done} of its {all} bytes were compared, to save time. These are the same")));
            }
            let Some(got) = s.read(u64::from(at), part.len() as u64)? else {
                return Ok(Build::Unknown(format!("the memory at {at:#010x} could not be read")));
            };
            done += part.len();
            if got == part {
                continue;
            }
            if got.iter().all(|b| *b == 0) {
                return Ok(Build::Unknown(format!("only zeros came from {at:#010x}, which OpenOCD also gives for memory that it could not read")));
            }
            // A word that is 0 in the ELF and was written after the link.
            let later = |k: usize| (at - first) as usize + k < HEAD as usize && part[k & !3..].iter().take(4).all(|b| *b == 0);
            let Some(k) = (0..part.len()).find(|k| got[*k] != part[*k] && !later(*k)) else { continue };
            let place = at.wrapping_add(k as u32);
            if l.code {
                return Ok(Build::Elsewhere(format!("Its code at {place:#010x} is other code: flash this program first, or debug the one that is on the chip")));
            }
            data.get_or_insert(place);
        }
    }
    Ok(data.map_or(Build::Same, |at| Build::Unknown(format!("the code is the same, and the constants or first values at {at:#010x} are not those of the program"))))
}

/// The chip, and what the window wants of it.
struct Desk<'a> {
    core: Core,
    /// For each file of the ELF: where it really is, to find the one that a breakpoint is in.
    files: Vec<PathBuf>,
    /// The same as the window names it.
    shown: Vec<PathBuf>,
    server: String,
    watches: Vec<String>,
    /// It is to run. Between two looks at the orders it can stand for a moment.
    goes: bool,
    /// Where it stops this time only.
    to: Vec<u32>,
    /// The window was told that it runs.
    runs: bool,
    /// The remarks of the engine that were passed on. One about each step is enough once.
    told: Vec<String>,
    /// The rules of breakpoints, with the addresses that each is for.
    rules: Vec<(Vec<u32>, Rule)>,
    tell: &'a dyn Fn(ChipEvent),
}

impl Desk<'_> {
    fn begin(&mut self, points: &[(PathBuf, u32)]) -> Result<(), String> {
        self.core.catch_faults();
        self.place(points)?;
        self.stands("Kernel connected and stopped it here")
    }

    /// Does what is asked until nobody wants the chip any more. An error means that the connection is gone.
    fn serve(&mut self, todo: &Receiver<Order>) -> Result<(), String> {
        while !self.core.cut.gone.load(Ordering::Acquire) {
            // Taken back before the orders are looked at: one that comes now sets it again, and ends the next wait.
            self.core.cut.asked.swap(false, Ordering::AcqRel);
            let next = if self.goes {
                match todo.try_recv() {
                    Ok(o) => Some(o),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => return Ok(()),
                }
            } else {
                match todo.recv_timeout(LOOK) {
                    Ok(o) => Some(o),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return Ok(()),
                }
            };
            let done = match next {
                Some(o) => self.take(o),
                None if self.goes => self.run(),
                None => Ok(()),
            };
            if let Err(e) = done {
                if self.core.s.lost {
                    return Err(e);
                }
                self.failed(e)?;
            }
            if !self.goes && !self.core.s.alive() {
                return Err("the server closed it".into());
            }
            self.remarks();
        }
        Ok(())
    }

    fn take(&mut self, order: Order) -> Result<(), String> {
        match order {
            // The person sees a program that runs: these are for one that stands, and came too late.
            Order::Go | Order::Over | Order::Into | Order::Out | Order::To(..) if self.goes => Ok(()),
            Order::Go => {
                // A program that resets itself, as a watchdog does, can make the server write its own settings again.
                self.core.catch_faults();
                self.goes = true;
                self.running();
                Ok(())
            }
            Order::To(path, line) => {
                self.to = self.addresses(&path, line)?;
                self.core.catch_faults();
                self.goes = true;
                self.running();
                Ok(())
            }
            Order::Over | Order::Into => {
                self.running();
                let pc = self.core.pc()?;
                // Code without lines goes one instruction for each press.
                let s = if self.core.info.row(pc).is_none() { self.core.instruction()? } else { self.core.line_step(matches!(order, Order::Into), far())? };
                self.stopped(s)
            }
            Order::Out => {
                self.running();
                let s = self.core.out(far())?;
                self.stopped(s)
            }
            Order::Reset => {
                self.goes = false;
                self.running();
                crate::reset_halt::reset_any(&mut self.core.s)?;
                if self.core.runs()? {
                    return Err("the chip was reset and did not halt".into());
                }
                // A server can write its own settings at a reset.
                self.core.catch_faults();
                for n in 0..self.core.watches.len() {
                    let (at, long) = (self.core.watches[n].at, self.core.watches[n].old.len());
                    self.core.watches[n].old = self.core.s.all(at, long)?;
                }
                self.stands("after a reset")
            }
            Order::Points(all) => self.place(&all),
            Order::Rules(all) => {
                self.rules = all.into_iter().map(|r| (self.addresses(&r.path, r.line).unwrap_or_default(), r)).collect();
                Ok(())
            }
            Order::Guards(names) => self.guard(names),
            Order::Tasks(answer) => {
                let got = if self.goes { Err("the chip runs, and its tasks are read while it stands".into()) } else { self.tasks() };
                let lost = got.as_ref().err().filter(|_| self.core.s.lost).cloned();
                answer(got);
                lost.map_or(Ok(()), Err)
            }
            Order::Look { call, watches } => {
                self.watches = watches;
                if self.goes {
                    return Ok(());
                }
                if let Some(n) = call {
                    self.core.frame = n;
                }
                let seen = self.sight()?;
                (self.tell)(ChipEvent::Seen(seen));
                Ok(())
            }
            Order::Value(name, answer) => {
                let got = if self.goes { Err("the chip runs".into()) } else { self.core.chosen().and_then(|f| self.worth(&name, &f)) };
                self.answered(got, answer)
            }
            Order::Set(name, value, answer) => {
                let got = if self.goes { Err("the chip runs, and a value is set while it stands".into()) } else { self.set(&name, &value) };
                self.answered(got, answer)
            }
            Order::Peripheral { svd, name, answer } => {
                let got = if self.goes { Err("the chip runs, and registers are read while it stands".into()) } else { crate::svd::read(&svd, &name, &mut self.core.s) };
                let lost = got.as_ref().err().filter(|_| self.core.s.lost).cloned();
                answer(got);
                lost.map_or(Ok(()), Err)
            }
        }
    }

    /// Gives an answer to who asked. Only a lost connection is more than that.
    fn answered(&mut self, got: Result<Worth, String>, answer: Answer) -> Result<(), String> {
        let lost = got.as_ref().err().filter(|_| self.core.s.lost).cloned();
        answer(got);
        lost.map_or(Ok(()), Err)
    }

    /// Tells the window once that what it shows is old from now on.
    fn running(&mut self) {
        if !self.runs {
            self.runs = true;
            (self.tell)(ChipEvent::Runs);
        }
    }

    /// Runs until something stops the core, or something is asked.
    fn run(&mut self) -> Result<(), String> {
        let to = self.to.clone();
        self.core.heeds = true;
        let s = self.core.travel(&to, far());
        self.core.heeds = false;
        match s? {
            // It was stopped to take an order, or to let it go, and not for the person to see.
            Stop::Late if !self.core.cut.pause.load(Ordering::Acquire) => Ok(()),
            // Written, and with the value that it had. The core stands behind that instruction, which can be at a breakpoint: to go
            // on would step over it.
            Stop::Watch(i, old) if self.core.watches.get(i).is_some_and(|w| w.old == old) => {
                let pc = self.core.pc()?;
                if self.core.at_point(pc) || to.contains(&pc) { self.came(pc, &to) } else { Ok(()) }
            }
            Stop::Point(pc) => self.came(pc, &to),
            s => self.stopped(s),
        }
    }

    /// The core has come to a breakpoint, or to a line that it was sent to.
    fn came(&mut self, pc: u32, to: &[u32]) -> Result<(), String> {
        if to.contains(&pc) || !self.passes(pc)? {
            return self.stopped(Stop::Point(pc));
        }
        // A short loop can be at its breakpoint each time that the person pauses.
        if self.core.cut.pause.load(Ordering::Acquire) { self.stopped(Stop::Late) } else { Ok(()) }
    }

    fn stopped(&mut self, s: Stop) -> Result<(), String> {
        let why = match s {
            Stop::Point(pc) if self.core.at_point(pc) => "at a breakpoint".to_string(),
            Stop::Point(_) => "at the line you chose".into(),
            Stop::Line => "after a step".into(),
            Stop::Late => "paused".into(),
            Stop::Watch(i, old) => self.core.watches.get(i).map_or("a watched value was used".to_string(), |w| {
                let info = &self.core.info;
                format!("{} was {} and is {} now", w.text, shown(info, w.ty, &old, 0), shown(info, w.ty, &w.old, 0))
            }),
            // 2 is what a server says when it was told to stop, and nobody here did that.
            Stop::Signal(t) if t.get(1..3) == Some("02") => "something else than Kernel stopped it".into(),
            Stop::Signal(t) => format!("it stopped by itself, at a fault or a breakpoint in the program (signal {})", t.get(1..3).unwrap_or("not known")),
        };
        self.stands(&why)
    }

    /// Reads where it stands, and tells it.
    fn stands(&mut self, why: &str) -> Result<(), String> {
        self.goes = false;
        self.to.clear();
        self.core.frame = 0;
        self.remarks();
        let seen = self.sight()?;
        self.runs = false;
        let why = if seen.fault.is_some() && why.starts_with("it stopped by itself") { "the program had a fault" } else { why };
        (self.tell)(ChipEvent::Stands(why.into(), seen));
        Ok(())
    }

    /// Whether the core is to go on from this breakpoint, by its rule.
    fn passes(&mut self, pc: u32) -> Result<bool, String> {
        let Some(rule) = self.rules.iter().find(|r| r.0.contains(&pc)).map(|r| r.1.clone()) else { return Ok(false) };
        self.core.frame = 0;
        let f = self.core.innermost()?;
        if !rule.when.is_empty() {
            match self.core.holds(&rule.when, &f) {
                Ok(true) => {}
                Ok(false) => return Ok(true),
                Err(e) if self.core.s.lost => return Err(e),
                Err(e) => {
                    self.core.note(format!("The condition \"{}\" of line {} could not be worked out, so the chip stops there: {e}", rule.when, rule.line));
                    return Ok(false);
                }
            }
        }
        if rule.write.is_empty() {
            return Ok(false);
        }
        let text = self.filled(&rule.write, &f);
        if self.core.s.lost {
            return Err("the server did not answer".into());
        }
        (self.tell)(ChipEvent::Said(text));
        Ok(true)
    }

    /// A line to write, with the values of the names in { }.
    fn filled(&mut self, text: &str, f: &Frame) -> String {
        let (mut out, mut rest) = (String::new(), text);
        while let Some((before, name, after)) = rest.split_once('{').and_then(|(b, r)| r.split_once('}').map(|(n, a)| (b, n, a))) {
            out += before;
            out += &self.worth(name.trim(), f).map_or_else(|why| format!("({why})"), |w| w.value);
            rest = after;
        }
        out + rest
    }

    /// Takes the names whose change stops the core. One that the chip cannot watch is refused with its reason.
    fn guard(&mut self, names: Vec<String>) -> Result<(), String> {
        self.core.watches.clear();
        let f = self.core.innermost()?;
        for text in names {
            let why = match self.guarded(&text, &f) {
                Err(e) if self.core.s.lost => return Err(e),
                Err(e) => Some(e),
                Ok(w) => {
                    self.core.watches.push(w);
                    if self.core.arm(&[])? {
                        self.core.disarm()?;
                        None
                    } else {
                        self.core.watches.pop();
                        Some("the chip has no comparator free for it. One such value less makes room".into())
                    }
                }
            };
            if let Some(why) = why {
                (self.tell)(ChipEvent::Refused(format!("The chip does not stop when {text} changes: {why}.")));
                (self.tell)(ChipEvent::Unguarded(text));
            }
        }
        Ok(())
    }

    fn guarded(&mut self, text: &str, f: &Frame) -> Result<Watch, String> {
        self.core.frame = 0;
        let (p, ty, fixed) = self.core.find(text, f)?;
        let Place::Memory(at) = p else { return Err("it lies in a register or is a constant".into()) };
        if !fixed {
            return Err("it lies on the stack or behind a pointer, where something else can lie later. Name a variable of the whole program, or one field of it".into());
        }
        let n = self.core.info.size(ty).filter(|n| matches!(n, 1 | 2 | 4)).ok_or("only 1, 2 or 4 bytes can be watched. Name one field or element")?;
        if !u64::from(at).is_multiple_of(n) {
            return Err(format!("it lies at {at:#010x}, and a comparator of the chip watches {n} bytes only at a multiple of {n}"));
        }
        let old = self.core.fetch(p, n, f)?;
        Ok(Watch { text: text.into(), at, ty, kind: '2', old })
    }

    /// The registers that a fault left, as the page of a crash reads them. None: no handler of a fault runs, or what the core
    /// saved for it could not be read. The calls have to be read before.
    fn fault(&mut self) -> Option<String> {
        let c = &mut self.core;
        let name = fault_name(c.word(ICSR).ok()? & 0x1ff)?;
        let (exc, from) = c.came?;
        let mut w = [0u32; 8];
        for (i, v) in w.iter_mut().enumerate() {
            *v = c.word(from.wrapping_add(4 * i as u32)).ok()?;
        }
        let mut out = format!("{name}, read by the debugger of Kernel\n");
        let status = [("CFSR", 0xe000_ed28), ("HFSR", 0xe000_ed2c), ("MMFAR", 0xe000_ed34), ("BFAR", 0xe000_ed38)].map(|(n, at)| (n, c.word(at).ok()));
        // A Cortex-M0 has none of them and gives zeros.
        if status[..2].iter().any(|s| s.1.is_some_and(|v| v != 0)) {
            status.iter().filter_map(|s| Some((s.0, s.1?))).for_each(|(n, v)| out += &format!("  {n} = {v:#010x}\n"));
        }
        // SFSR and SFAR are of Armv8-M alone.
        if name == "SecureFault" {
            for (n, at) in [("SFSR", 0xe000_ede4), ("SFAR", 0xe000_ede8)] {
                if let Ok(v) = c.word(at) {
                    out += &format!("  {n} = {v:#010x}\n");
                }
            }
        }
        out += &format!("  EXC_RETURN = {exc:#010x}\nStacked registers\n");
        for (n, v) in ["r0", "r1", "r2", "r3", "r12", "lr", "pc", "xpsr"].iter().zip(w) {
            out += &format!("  {n} = {v:#010x}\n");
        }
        // The stack may end before the last of these.
        out += "Stack\n";
        for row in 0..16u32 {
            let at = from.wrapping_add(16 * row);
            let Ok(b) = c.s.all(at, 16) else { break };
            let words: Vec<String> = b.chunks_exact(4).map(|x| format!("{:08x}", u32::from_le_bytes([x[0], x[1], x[2], x[3]]))).collect();
            out += &format!("  {at:08x}: {}\n", words.join(" "));
        }
        Some(out)
    }

    /// The tasks of the RTOS, from the lists that it keeps in the RAM. The server has to know nothing of them.
    fn tasks(&mut self) -> Result<String, String> {
        let regs = self.core.s.registers()?;
        let number = self.core.word(ICSR)? & 0x1ff;
        let psp = self.core.psp();
        let mut c = Crash { saved: true, lr_saved: true, kept: true, code_sp: Some(regs[13]), psp, ..Crash::default() };
        c.regs.extend((0..13u8).map(|n| (Reg::R(n), regs[usize::from(n)])));
        // The number is all that is known of xPSR, and a core that runs has the Thumb bit.
        c.regs.extend([(Reg::Lr, regs[LR]), (Reg::Pc, regs[PC] & !1), (Reg::Xpsr, 1 << 24 | number)]);
        let Core { elf, s, cut, .. } = &mut self.core;
        let mut read = 0;
        for (from, to) in elf.ram() {
            let mut bytes = vec![];
            while from + (bytes.len() as u32) < to {
                if cut.gone.load(Ordering::Acquire) {
                    return Err("the chip is being let go".into());
                }
                let n = ((to - from) as usize - bytes.len()).min(256);
                if read + n > MOST_RAM {
                    return Err(format!("the variables of this program take more than {} KB, which is too much to read here", MOST_RAM / 1024));
                }
                let Some(b) = s.read(u64::from(from) + bytes.len() as u64, n as u64)? else { break };
                bytes.extend(b);
                read += n;
            }
            c.memory.push((from, bytes));
        }
        let a = crash::look(&c, Some(&*elf), None, &[]);
        let Some(t) = a.tasks else {
            return Err(if a.signs.is_empty() { "Kernel finds no FreeRTOS and no Zephyr in this program.".into() } else { format!("The tasks were not read: {}.", a.signs.join("; ")) });
        };
        let mut out = format!("{}, {} tasks\n", t.system, t.all.len());
        for x in &t.all {
            out += &format!("\n{}{}\n", if x.running { "* " } else { "" }, say::task_line(x));
            if x.running {
                out += "    its calls are those of the list Calls\n";
                continue;
            }
            x.calls.all.iter().for_each(|step| out += &format!("    {}\n", step.place.text()));
            if !x.calls.whole {
                out += &format!("    {}\n", x.calls.end);
            }
        }
        Ok(format!("{out}\n{}\n", t.end))
    }

    /// An order was not done, and the server still answers. When the window thinks that the core runs, it is brought to stand and
    /// shown anew.
    fn failed(&mut self, why: String) -> Result<(), String> {
        (self.tell)(ChipEvent::Refused(why));
        if !self.runs {
            return Ok(());
        }
        self.goes = false;
        let again = |d: &mut Self| -> Result<(), String> {
            if d.core.runs()? {
                d.core.s.halt()?;
            }
            d.core.disarm()?;
            d.stands("the order was not done to its end")
        };
        match again(self) {
            // Without a place where it stands there is nothing true to show.
            Err(e) => {
                self.core.s.lost = true;
                Err(e)
            }
            Ok(()) => Ok(()),
        }
    }

    /// What the server printed and what the engine has to say, each once.
    fn remarks(&mut self) {
        let said = std::mem::take(&mut self.core.s.console);
        let text = String::from_utf8_lossy(&said).into_owned();
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            (self.tell)(ChipEvent::Said(l.into()));
        }
        for n in std::mem::take(&mut self.core.notes) {
            if !self.told.contains(&n) {
                self.told.push(n.clone());
                (self.tell)(ChipEvent::Said(n));
            }
        }
    }

    // ---- breakpoints

    /// Where a line has code, in all functions that it is in.
    fn addresses(&self, path: &Path, line: u32) -> Result<Vec<u32>, String> {
        let file = real(path);
        let files: Vec<usize> = (0..self.files.len()).filter(|i| self.files[*i] == file).collect();
        if files.is_empty() {
            return Err("this program has no code from this file".into());
        }
        let info = &self.core.info;
        // At the first instruction of a function its variables have no place yet: its body is where GDB stops too.
        let at: Vec<u32> = info.at_line(&files, line).into_iter().map(|at| info.func(at).filter(|f| f.low == at).map_or(at, |f| info.body(f))).collect();
        if at.is_empty() { Err("no code here".into()) } else { Ok(at) }
    }

    /// Takes these breakpoints in the place of those before. Each one is tried in the chip, together with those that it took
    /// already, so the window knows now which ones will stop it.
    fn place(&mut self, want: &[(PathBuf, u32)]) -> Result<(), String> {
        self.core.points.clear();
        self.core.sure = Some(vec![]);
        let mut out = vec![];
        for (path, line) in want {
            let why = match self.addresses(path, *line) {
                Err(e) => Some(e),
                Ok(at) => {
                    let held: usize = self.core.points.iter().map(|p| p.1.len()).sum();
                    self.core.points.push((format!("{}:{line}", path.display()), at.clone()));
                    at.iter().for_each(|a| self.core.doubt(*a));
                    if self.core.arm(&[])? {
                        let seen = self.core.seen(&at)?;
                        self.core.disarm()?;
                        if seen {
                            self.core.sure.get_or_insert_default().extend(&at);
                        }
                        (!seen).then(|| UNSEEN.to_string())
                    } else {
                        self.core.points.pop();
                        Some(match held {
                            0 => "the chip did not take it".into(),
                            n => format!("the chip did not take it: it holds {n} already, and may have room for no more"),
                        })
                    }
                }
            };
            out.push(Placed { path: path.clone(), line: *line, why });
        }
        (self.tell)(ChipEvent::Points(out));
        self.tight()
    }

    /// Says it before a step crawls: while it does, nothing else would tell a person why nothing happens. It is tried with one
    /// stop more than the breakpoints.
    fn tight(&mut self) -> Result<(), String> {
        let c = &mut self.core;
        let sure = c.sure.clone().unwrap_or_default();
        let spare = c.info.starts(64).into_iter().find(|at| !c.at_point(*at));
        let (false, Some(spare)) = (sure.is_empty(), spare) else { return Ok(()) };
        // What the engine has to say of this try is about no run.
        let notes = c.notes.clone();
        let taken = c.arm(&[spare])?;
        c.notes = notes;
        let fits = taken && c.seen(&sure)?;
        c.disarm()?;
        if !fits {
            c.note(TIGHT.into());
        }
        Ok(())
    }

    // ---- looking

    /// All that the window shows of a stop. An error only when the connection is gone: what cannot be read is said in its place.
    fn sight(&mut self) -> Result<Sight, String> {
        let (frames, end) = match self.core.frames() {
            Ok(x) => x,
            Err(e) if self.core.s.lost => return Err(e),
            Err(e) => (vec![], Some(e)),
        };
        self.core.frame = self.core.frame.min(frames.len().saturating_sub(1));
        let mut out = Sight { calls: self.calls(&frames), end, call: self.core.frame, ..Sight::default() };
        let watches = self.watches.clone();
        let Some(f) = frames.get(self.core.frame) else {
            out.watches = watches.into_iter().map(|w| (w, Err("where the core stands could not be read".into()))).collect();
            return Ok(out);
        };
        let mut names: Vec<(String, bool)> = vec![];
        for v in self.core.info.around(f.look) {
            if !names.iter().any(|n| n.0 == v.name) {
                names.push((v.name.clone(), v.arg));
            }
        }
        out.locals = names.into_iter().map(|(name, argument)| Local { worth: self.worth(&name, f), name, argument }).collect();
        out.watches = watches.into_iter().map(|w| { let v = self.worth(&w, f); (w, v) }).collect();
        out.registers = NAMES.into_iter().zip(self.core.view(f).regs).collect();
        // A file that is not here is not shown, so there is nothing to doubt.
        out.unsure = self.core.info.row(f.look).filter(|r| self.shown.get(r.file).is_some_and(|p| p.is_file())).and_then(|r| self.core.info.unsure(r.file));
        out.fault = self.fault();
        if self.core.s.lost {
            return Err("the server did not answer".into());
        }
        Ok(out)
    }

    fn calls(&self, frames: &[Frame]) -> Vec<Call> {
        let looks: Vec<u32> = frames.iter().map(|f| f.look).collect();
        let info = &self.core.info;
        self.core.elf.places(&looks).iter().zip(frames).map(|(p, f)| {
            let names: Vec<&str> = p.frames.iter().map(|x| x.function.as_str()).filter(|n| !n.is_empty()).collect();
            let function = match names[..] {
                [] => p.function.as_ref().map_or_else(|| "code without a name".into(), |n| n.0.clone()),
                [one] => one.to_string(),
                [inner, .., outer] => format!("{inner}, inlined into {outer}"),
            };
            let row = info.row(f.look);
            Call { function, path: row.and_then(|r| self.shown.get(r.file).cloned()).unwrap_or_default(), line: row.map_or(0, |r| r.line), pc: f.pc }
        }).collect()
    }

    /// The value of a name in a call. An error is the reason why there is none.
    fn worth(&mut self, text: &str, f: &Frame) -> Result<Worth, String> {
        let c = &mut self.core;
        let (p, ty, _) = c.find(text, f)?;
        let n = c.info.size(ty).filter(|n| *n > 0).ok_or("the ELF does not say how large it is")?;
        let b = c.fetch(p, n, f)?;
        Ok(Worth { value: shown(&c.info, ty, &b, 0), kind: c.info.type_name(ty) })
    }

    fn set(&mut self, name: &str, value: &str) -> Result<Worth, String> {
        let value = self.core.assign(name, value)?;
        Ok(Worth { value, kind: String::new() })
    }

    /// Lets the chip go. Its breakpoints are out already: they are in it only while it runs.
    fn leave(&mut self) -> (String, bool) {
        let name = self.core.elf.name.clone();
        match self.core.let_go() {
            (_, true) => (format!("{name} was let go. The server was told to let the chip run on, and Kernel does not see it any more."), true),
            (true, false) => (format!("The server at {} did not let the chip go. It was told to let {name} run on, and whether that runs is not known.", self.server), false),
            (false, false) => (format!("The server at {} did not let the chip go. {name} stands still on it: reset the chip, or end the server.", self.server), false),
        }
    }
}

impl Core {
    /// Lets the chip run on and ends the debugging: whether the server took the order to run, and whether it let the chip go.
    /// OpenOCD leaves the core standing after `D` unless its configuration says otherwise, so it is told to go on before that.
    /// Other servers do not know this order, and let the core run at `D`.
    fn let_go(&mut self) -> (bool, bool) {
        if self.disarm().is_err() {
            return (false, false);
        }
        // Without a debugger nobody would let the core go on from a fault that its program knows how to handle.
        if let Some(was) = self.caught.take() {
            let _ = self.s.write(super::DEMCR, &was.to_le_bytes());
        }
        let runs = self.s.monitor("resume").is_ok();
        // An answer that did not come in its time could be taken for the next one.
        (runs, !self.s.lost && self.s.ask("D").is_ok_and(|t| t == "OK"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_a_host_and_a_port() {
        assert_eq!(address(" 127.0.0.1:3333 "), Ok("127.0.0.1:3333".into()));
        assert_eq!((address("3333"), address(":2331")), (Ok("127.0.0.1:3333".into()), Ok("127.0.0.1:2331".into())));
        assert_eq!(address("[::1]:3333"), Ok("[::1]:3333".into()));
        // OpenOCD listens on 127.0.0.1 only, and a Mac gives ::1 for localhost first.
        assert_eq!((address("localhost:3333"), address("bench:3333")), (Ok("127.0.0.1:3333".into()), Ok("bench:3333".into())));
        for bad in ["", "probe", "probe:", "probe:0", "probe:70000", "my probe:3333"] {
            assert!(address(bad).unwrap_err().contains("is no address"), "{bad}");
        }
    }

    /// An ELF that was built in another place names folders that are not here. The end of the path finds the file in the project.
    #[test]
    fn a_source_is_found_in_the_project_when_it_was_built_elsewhere() {
        let d = std::env::temp_dir().join(format!("kernel-session-{}", std::process::id()));
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("src/a.c"), "").unwrap();
        let mine = d.join("src/a.c");
        assert_eq!(here(&mine.to_string_lossy(), &d), mine);
        assert_eq!(here("/builder/of/somebody/src/a.c", &d), mine);
        assert_eq!(here("C:\\work\\fw\\src\\a.c", &d), mine);
        assert_eq!(here("/builder/src/b.c", &d), Path::new("/builder/src/b.c"));
        // Two that were built elsewhere and end alike: which one is in the project is not known. The one that is here is known.
        let two = ["/x/src/a.c".to_string(), "/y/src/a.c".to_string()];
        assert_eq!(sources(&two, &d), [Path::new("/x/src/a.c"), Path::new("/y/src/a.c")]);
        let one = [mine.to_string_lossy().into_owned(), "/y/src/a.c".to_string()];
        assert_eq!(sources(&one, &d), [mine.as_path(), Path::new("/y/src/a.c")]);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The makefiles of STM32CubeIDE compile `../Core/Src/main.c` in Debug, and here in a container that is gone.
    #[test]
    fn a_source_that_was_built_elsewhere_through_the_folder_above_is_found() {
        let d = std::env::temp_dir().join(format!("kernel-session-up-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Core/Src")).unwrap();
        std::fs::write(d.join("Core/Src/main.c"), "").unwrap();
        let mine = d.join("Core/Src/main.c");
        for full in ["/workspaces/fw/Debug/../Core/Src/main.c", "C:\\work\\fw\\Debug\\..\\Core\\Src\\main.c", "/../../Core/Src/main.c", "../Core/Src/main.c"] {
            assert_eq!(here(full, &d), mine, "{full}");
        }
        // Two ways to one file are one file. Two files that end alike are still none of those in the project.
        let one = ["/x/boot/../Core/Src/main.c".to_string(), "/x/app/../Core/Src/main.c".to_string()];
        assert_eq!(sources(&one, &d), [mine.as_path(), mine.as_path()]);
        let two = ["/x/Debug/../Core/Src/main.c".to_string(), "/y/Debug/../Core/Src/main.c".to_string()];
        assert_eq!(sources(&two, &d), two.each_ref().map(Path::new));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Behind a link the folder above is that of the folder that the link leads to, and not the one that the text names.
    #[cfg(unix)]
    #[test]
    fn a_path_that_is_here_goes_through_its_links() {
        let d = std::env::temp_dir().join(format!("kernel-session-link-{}", std::process::id()));
        for f in ["far/Core/main.c", "fw/Core/main.c", "far/out/a.o"] {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), "").unwrap();
        }
        std::os::unix::fs::symlink(d.join("far/out"), d.join("fw/Debug")).unwrap();
        assert_eq!(here(&d.join("fw/Debug/../Core/main.c").to_string_lossy(), &d), d.join("far/Core/main.c"));
        std::fs::remove_dir_all(d).unwrap();
    }
}

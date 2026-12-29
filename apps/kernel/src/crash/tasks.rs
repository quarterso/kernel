//! Every task of the RTOS at a crash: its name, state, priority, stack, and the calls that it was in, with their variables.
//!
//! Zephyr says in the ELF where the fields of its threads lie (`_kernel_thread_info_offsets`, made for debuggers); without that
//! table, and for the size of a stack, the debug information says it. FreeRTOS has no such table: its lists are read by the
//! debug information alone, and the count that it keeps itself has to come out.
//!
//! The registers of a task that did not run are where the RTOS put them when it switched. A task whose registers do not fit is
//! listed without calls and says so. A list that breaks off is not whole, and says where.

use super::Answer;
use super::bits::{self, Arch, is_exc_return};
use super::calls::{Calls, of_task};
use super::program::{At, Program};
use super::read::{Crash, Reg};
use super::vars::{self, Item};
use crate::debug_info::{Info, Type};
use crate::values;

/// Tasks that are followed. More than that is a list that runs in a circle, or damaged.
const MOST: usize = 256;
/// "Not in this configuration" in Zephyr's table.
const NONE: u32 = u32::MAX;

#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    /// Its control block.
    pub at: u32,
    pub name: String,
    pub state: String,
    pub priority: Option<i64>,
    /// It had the processor when the crash came.
    pub running: bool,
    /// The lowest address of its stack, and the end above it.
    pub start: Option<u32>,
    pub end: Option<u32>,
    pub sp: Option<u32>,
    /// Bytes at the low end that still have the pattern that the RTOS fills a new stack with. None: not known.
    pub never: Option<u32>,
    /// For the task that ran: the calls of the crash itself.
    pub calls: Calls,
    pub vars: Vec<Vec<Item>>,
}

impl Task {
    /// The bytes of its stack that were in use.
    pub fn used(&self) -> Option<u32> {
        self.end.zip(self.sp).filter(|(end, sp)| sp <= end && self.start.is_none_or(|s| *sp >= s)).map(|(end, sp)| end - sp)
    }

    pub fn size(&self) -> Option<u32> {
        self.end.zip(self.start).and_then(|(end, start)| end.checked_sub(start))
    }

    /// The most bytes that were ever in use.
    pub fn most(&self) -> Option<u32> {
        self.size()?.checked_sub(self.never?)
    }

    pub fn overflowed(&self) -> bool {
        self.sp.zip(self.start).is_some_and(|(sp, start)| sp < start)
    }

    /// The stack in words.
    pub fn stack(&self) -> String {
        if let Some((sp, start)) = self.sp.zip(self.start).filter(|_| self.overflowed()) {
            return format!("overflowed: its stack pointer {sp:#010x} is below the beginning of its stack at {start:#010x}");
        }
        let now = match (self.used(), self.size()) {
            (Some(n), Some(size)) => format!("{n} of {size} bytes in use"),
            (None, Some(size)) => format!("{size} bytes, and how many were in use is not known"),
            _ => match self.sp.zip(self.start) {
                Some((sp, start)) => format!("{} bytes free, and its size is not in the dump", sp - start),
                None => "not known".into(),
            },
        };
        match (self.most(), self.never) {
            (Some(n), _) => format!("{now}, at most {n} so far"),
            (_, Some(n)) => format!("{now}, {n} never used so far"),
            _ => now,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tasks {
    /// "Zephyr" or "FreeRTOS".
    pub system: String,
    pub all: Vec<Task>,
    /// The list was followed to its end, and no task is missing by what the RTOS itself says.
    pub whole: bool,
    /// Why it is whole or not, as a sentence.
    pub end: String,
}

struct Ground<'a> {
    c: &'a Crash,
    p: &'a Program,
    info: Option<&'a Info>,
    arch: Option<Arch>,
    a: &'a Answer,
}

/// The tasks, when the ELF has an RTOS that is known. The caller has to know that the ELF may be used for this dump.
pub(crate) fn of(c: &Crash, p: &Program, arch: Option<Arch>, a: &Answer) -> Option<Tasks> {
    let g = Ground { c, p, info: p.info().ok(), arch, a };
    let (system, all, end) = if let Some((kernel, size)) = p.symbol("_kernel").filter(|_| g.is_zephyr()) {
        let mut all = vec![];
        let end = g.zephyr(kernel, size, &mut all);
        ("Zephyr", all, end)
    } else if ["pxCurrentTCB", "pxCurrentTCBs"].iter().any(|n| p.symbol(n).is_some()) {
        let mut all = vec![];
        let end = g.freertos(&mut all);
        ("FreeRTOS", all, end)
    } else {
        return None;
    };
    // The stack pointer of the crash comes from the text, and the place of the stack from the memory.
    let fits = |t: &Task| t.running && t.sp.zip(t.start).is_some_and(|(sp, start)| sp >= start && t.end.is_none_or(|end| sp <= end));
    let end = end.and_then(|why| if all.is_empty() {
        Err("there is no task in it. The RTOS had not started, or the memory is of another moment or address".into())
    } else if c.loose.iter().any(|part| lie_in(p, &all, *part)) && !all.iter().any(fits) {
        Err("the crash was not on the stack of the task that ran, so nothing ties the RAM file to this crash".into())
    } else {
        Ok(why)
    });
    let (whole, end) = match end {
        Ok(why) => (true, format!("{why}.")),
        Err(why) => (false, format!("The list of tasks is not whole: {why}.")),
    };
    let mut out = Tasks { system: system.into(), all, whole, end };
    let loose = vars::unproven(c, p, Some(&out));
    for t in &mut out.all {
        t.vars = t.calls.all.iter().map(|s| vars::of(c, p, s, &loose, &a.differs)).collect();
    }
    Some(out)
}

/// Whether the list begins in this part of the memory (address and length), or has a control block there.
pub(crate) fn lie_in(p: &Program, all: &[Task], (from, long): (u32, u64)) -> bool {
    let inside = |at: u32| at >= from && u64::from(at - from) < long;
    all.iter().any(|t| inside(t.at)) || ["_kernel", "pxCurrentTCB"].iter().any(|n| p.symbol(n).is_some_and(|s| inside(s.0)))
}

/// Where the fields of a Zephyr thread lie.
struct Offsets {
    current: u32,
    threads: u32,
    next: u32,
    state: u32,
    prio: u32,
    psp: u32,
    name: Option<u32>,
    exc: Exc,
}

/// Whether Zephyr writes down how much the core saved for a thread.
enum Exc {
    At(u32),
    /// It does not, because no thread shares the FPU: always eight registers.
    Eight,
    NotKnown,
}

impl Ground<'_> {
    /// Bytes from the dump, or constants from the ELF. None of the two when they differ: with a wrong table every task would be wrong.
    fn bytes(&self, at: u32, n: usize) -> Result<Vec<u8>, String> {
        if let Some(first) = self.a.differs.within(at, n) {
            return Err(format!("at {first:#010x} the memory that was read out is not the same as the ELF"));
        }
        self.c.bytes(at, n).or_else(|why| self.p.constant(at, n).map(<[u8]>::to_vec).ok_or(why))
    }

    fn word(&self, at: u32) -> Result<u32, String> {
        self.bytes(at, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// How far a field like `base.prio` lies in a type, and its own type.
    fn field(&self, ty: Option<usize>, path: &str) -> Option<(u32, Option<usize>)> {
        let mut at = (0u32, ty);
        for name in path.split('.') {
            let (more, ty, not_read) = values::field(self.info?, at.1, name, 0)?;
            if not_read {
                return None;
            }
            at = (at.0.checked_add(u32::try_from(more).ok()?)?, ty);
        }
        Some(at)
    }

    /// What a pointer field points at.
    fn behind(&self, ty: Option<usize>) -> Option<usize> {
        match self.info?.plain(ty)? {
            Type::Pointer(of) => *of,
            _ => None,
        }
    }

    /// The text of a name, without what a terminal would obey.
    fn name(&self, at: u32, most: usize) -> String {
        let mut b = vec![];
        while b.len() < most {
            match self.bytes(at.wrapping_add(b.len() as u32), 1) {
                Ok(x) if x[0] != 0 => b.extend(x),
                Ok(_) => break,
                Err(_) => return String::new(),
            }
        }
        crate::semihost::shown(&b).replace(['\n', '\t'], ".")
    }

    /// Bytes from the low end of a stack on that still have the pattern of a new one. None when there are none: then nobody knows
    /// whether the RTOS filled it.
    fn never(&self, start: Option<u32>, upto: Option<u32>, fill: u8, mark: Option<u32>) -> Option<u32> {
        let start = start?;
        let size = upto?.checked_sub(start).filter(|n| *n <= 1 << 20)?;
        let b = self.c.bytes(start, size as usize).ok()?;
        // A word that shows an overflow can stand before the pattern.
        let skip = if mark.is_some_and(|m| b.get(..4) == Some(&m.to_le_bytes()[..])) { 4 } else { 0 };
        let n = b[skip..].iter().take_while(|x| **x == fill).count();
        (n >= 8).then_some((skip + n) as u32)
    }

    /// Whether the crash was in the code of a task, and not in a handler. None: not known.
    fn in_task(&self) -> Option<bool> {
        let x = self.c.get(Reg::Xpsr).filter(|_| !self.c.twice.contains(&Reg::Xpsr) && !self.a.live)?;
        Some(bits::exception(x).is_none())
    }

    /// The calls and the stack pointer of the task that ran: those of the crash. What stands in its control block is from its
    /// last switch, and is not used.
    fn running(&self) -> (Calls, Option<u32>) {
        match self.in_task() {
            Some(true) => (self.a.calls.clone(), self.a.calls.all.first().and_then(|s| s.sp)),
            Some(false) => (Calls { end: "It was interrupted by the handler that crashed. The calls that are known are those of the crash.".into(), ..Calls::default() }, self.c.psp),
            None => (Calls { end: "Whether the crash was in this task or in a handler is not known: the dump gives no xPSR of the crash.".into(), ..Calls::default() }, None),
        }
    }

    // ---- Zephyr

    fn is_zephyr(&self) -> bool {
        self.p.symbol("_kernel_thread_info_offsets").is_some() || self.global("_kernel").is_some_and(|g| self.field(g.1, "threads").is_some() || self.field(g.1, "cpus").is_some())
    }

    /// The table of `subsys/debug/thread_info.c`. New entries are only ever added behind the old ones, and each keeps its number.
    fn table(&self) -> Result<Option<Offsets>, String> {
        let (Some((at, size)), Some((count, _))) = (self.p.symbol("_kernel_thread_info_offsets"), self.p.symbol("_kernel_thread_info_num_offsets")) else { return Ok(None) };
        let n = self.word(count)?;
        if n < 9 || size / 4 < n {
            return Err("its table of offsets for debuggers is damaged".into());
        }
        let entry = |i: u32| if i < n { self.word(at.wrapping_add(4 * i)) } else { Ok(NONE) };
        let need = |i: u32, what: &str| entry(i).and_then(|v| if v == NONE { Err(format!("Zephyr was built without {what}")) } else { Ok(v) });
        let version = entry(0)?;
        if version > 1 {
            return Err(format!("its table of offsets for debuggers has version {version}, and only 0 and 1 are read"));
        }
        let list = "the list of its threads (CONFIG_THREAD_MONITOR)";
        Ok(Some(Offsets {
            current: need(1, "the thread that runs in its table")?,
            threads: need(2, list)?,
            next: need(4, list)?,
            state: need(5, "the state of a thread in its table")?,
            prio: need(7, "the priority of a thread in its table")?,
            psp: need(8, "the stack pointer of a thread in its table")?,
            name: Some(entry(9)?).filter(|v| *v != NONE),
            // Entry 13 came with version 1.
            exc: match entry(13)? {
                NONE if n > 13 => Exc::Eight,
                NONE => Exc::NotKnown,
                v => Exc::At(v),
            },
        }))
    }

    /// The same by the types of the debug information.
    fn types(&self) -> Result<Offsets, String> {
        let kernel = self.global("_kernel").ok_or("the ELF has neither its table of offsets for debuggers (CONFIG_DEBUG_THREAD_INFO) nor the type of _kernel")?.1;
        let (threads, first) = self.field(kernel, "threads").ok_or("Zephyr was built without the list of its threads (CONFIG_THREAD_MONITOR)")?;
        let thread = self.behind(first);
        let in_thread = |path: &str| self.field(thread, path).map(|f| f.0).ok_or_else(|| format!("the debug information of its threads has no {path}"));
        let (cpus, all) = self.field(kernel, "cpus").ok_or("the debug information of _kernel has no cpus")?;
        let cpu = match self.info.and_then(|i| i.plain(all)) {
            Some(Type::Array { of, .. }) => *of,
            _ => None,
        };
        let current = self.field(cpu, "current").ok_or("the debug information of _kernel has no current thread")?.0;
        Ok(Offsets {
            current: cpus.wrapping_add(current),
            threads,
            next: in_thread("next_thread")?,
            state: in_thread("base.thread_state")?,
            prio: in_thread("base.prio")?,
            psp: in_thread("callee_saved.psp")?,
            name: in_thread("name").ok(),
            exc: in_thread("arch.mode_exc_return").map_or(Exc::Eight, Exc::At),
        })
    }

    fn zephyr(&self, kernel: u32, size: u32, all: &mut Vec<Task>) -> Result<String, String> {
        let o = match self.table()? {
            Some(o) => o,
            None => self.types()?,
        };
        // `_kernel` is in the memory of the dump, or in a block of its own.
        let own = |off: u32| self.word(kernel.wrapping_add(off)).or_else(|why| {
            let i = off as usize;
            self.c.threads.get(i..i.saturating_add(4)).filter(|_| self.c.threads.len() == size as usize).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or(why)
        });
        let current = own(o.current)?;
        let thread = self.info.and_then(|i| i.structure("k_thread"));
        let place = |path: &str| self.field(thread, path).map(|f| f.0);
        // A Zephyr that switches in another way keeps the registers elsewhere (CONFIG_USE_SWITCH).
        let other = place("switch_handle").is_some();
        let (start, long) = (place("stack_info.start"), place("stack_info.size"));
        let mut at = own(o.threads)?;
        while at != 0 {
            if all.iter().any(|t| t.at == at) {
                return Err(format!("it comes back to the thread at {at:#010x}"));
            }
            if all.len() == MOST {
                return Err(format!("there are more than {MOST} threads"));
            }
            let next = self.word(at.wrapping_add(o.next))?;
            let state = self.bytes(at.wrapping_add(o.state), 1)?[0];
            let prio = self.bytes(at.wrapping_add(o.prio), 1)?[0] as i8;
            let running = at == current;
            let read = |off: Option<u32>| off.and_then(|o| self.word(at.wrapping_add(o)).ok());
            let begin = read(start);
            let end = begin.zip(read(long)).and_then(|(s, n)| s.checked_add(n));
            let psp = at.wrapping_add(o.psp);
            let (calls, sp) = if running {
                self.running()
            } else if other {
                (Calls { end: "This Zephyr keeps the registers of a thread in a way that is not read (CONFIG_USE_SWITCH).".into(), ..Calls::default() }, None)
            } else {
                match self.word(psp) {
                    Err(why) => (Calls::none(&why), None),
                    Ok(sp) => {
                        // struct _callee_saved of arch/arm: r4 to r11, and then psp.
                        let mut kept = [None; 8];
                        (0..8u32).for_each(|i| kept[i as usize] = self.word(psp.wrapping_sub(32 - 4 * i)).ok());
                        let size = match o.exc {
                            Exc::Eight => Some(32),
                            Exc::NotKnown => None,
                            // Its low byte: bit 4 is 0 when the core saved the registers of the FPU too.
                            Exc::At(v) => self.bytes(at.wrapping_add(v), 1).ok().map(|b| if b[0] & 0x10 != 0 { 32 } else { 104 }),
                        };
                        (of_task(self.c, self.p, self.arch, sp, size, kept), Some(sp))
                    }
                }
            };
            all.push(Task {
                at,
                name: o.name.map(|n| self.name(at.wrapping_add(n), 32)).unwrap_or_default(),
                state: zephyr_state(state, running),
                priority: Some(prio.into()),
                running,
                start: begin,
                end,
                sp,
                // CONFIG_INIT_STACKS fills with 0xaa. CONFIG_STACK_SENTINEL puts a word of its own before it.
                never: self.never(begin, end, 0xaa, Some(0xf0f0_f0f0)),
                calls,
                vars: vec![],
            });
            at = next;
        }
        if current != 0 && !all.iter().any(|t| t.running) {
            return Err(format!("the thread that ran, at {current:#010x}, is not in it"));
        }
        Ok(format!("{} threads are in Zephyr's own list, which was followed to its end", all.len()))
    }

    // ---- FreeRTOS

    /// The place and type of a variable of the whole program.
    fn global(&self, name: &str) -> Option<(u32, Option<usize>)> {
        let v = values::variable(self.info?, name, 0).ok()?;
        match v.places[..] {
            [(None, crate::debug_info::Loc::At(at))] => Some((at, v.ty)),
            _ => None,
        }
    }

    fn freertos(&self, all: &mut Vec<Task>) -> Result<String, String> {
        if self.p.symbol("pxCurrentTCB").is_none() {
            return Err("this FreeRTOS runs on several cores, and that is not read".into());
        }
        let need = |name: &str| self.global(name).ok_or_else(|| format!("the ELF has no debug information of {name}. Build FreeRTOS itself with -g too"));
        let (current, tcb) = need("pxCurrentTCB")?;
        let tcb = self.behind(tcb);
        let of = |path: &str| self.field(tcb, path).map(|f| f.0);
        let must = |path: &str| of(path).ok_or_else(|| format!("the debug information of a task has no {path}"));
        let (top, priority, stack) = (must("pxTopOfStack")?, must("uxPriority")?, must("pxStack")?);
        let name = self.field(tcb, "pcTaskName");
        let current = self.word(current)?;
        // Without the scheduler nobody had the processor, whatever pxCurrentTCB says.
        let started = self.global("xSchedulerRunning").and_then(|g| self.word(g.0).ok()).is_none_or(|v| v != 0);
        let said = self.word(need("uxCurrentNumberOfTasks")?.0)? as usize;

        // The control blocks, each with what its list says of it.
        let mut found: Vec<(u32, &str)> = vec![];
        let mut broken: Vec<String> = vec![];
        let (ready, lists) = need("pxReadyTasksLists")?;
        let Some((list, count)) = self.info.and_then(|i| match i.plain(lists)? {
            Type::Array { of, counts } if counts.len() == 1 => Some((*of, counts[0].min(MOST as u64) as u32)),
            _ => None,
        }) else { return Err("the debug information of pxReadyTasksLists is of a kind that is not read".into()) };
        let size = self.info.and_then(|i| i.size(list)).ok_or("the debug information does not say how large a list is")? as u32;
        // A task on this list is on another one too, where it waited. It is about to be ready, so this one counts.
        let mut places: Vec<(u32, String, &str)> = self.global("xPendingReadyList").map(|g| (g.0, "xPendingReadyList".into(), "ready")).into_iter().collect();
        places.extend((0..count).map(|i| (ready.wrapping_add(size.wrapping_mul(i)), format!("the ready list of priority {i}"), "ready")));
        for (n, state) in [("xDelayedTaskList1", "waiting, with a time limit"), ("xDelayedTaskList2", "waiting, with a time limit"), ("xSuspendedTaskList", ""), ("xTasksWaitingTermination", "deleted, and not cleaned up yet")] {
            places.extend(self.global(n).map(|g| (g.0, n.to_string(), state)));
        }
        for (at, what, state) in places {
            match self.owners(at, list) {
                Ok(o) => o.into_iter().for_each(|t| if !found.iter().any(|f| f.0 == t) { found.push((t, state)) }),
                Err(why) => broken.push(format!("{what}: {why}")),
            }
        }
        found.truncate(MOST);
        for (at, state) in found {
            let field = |off: u32| self.word(at.wrapping_add(off));
            let read = |off: Option<u32>| off.and_then(|o| field(o).ok());
            let (Ok(sp), Ok(begin)) = (field(top), field(stack)) else {
                broken.push(format!("the dump does not hold the control block of the task at {at:#010x}"));
                continue;
            };
            let running = started && at == current;
            // configRECORD_STACK_HIGH_ADDRESS keeps the end. Else a stack that is an array of its own has a size in the ELF.
            let end = read(of("pxEndOfStack")).or_else(|| self.p.extent(begin).filter(|x| x.0 == begin).and_then(|x| begin.checked_add(x.1)));
            let (calls, sp) = if running { self.running() } else { (self.switched(sp, end), Some(sp)) };
            let state = match state {
                _ if running => "running".into(),
                // eTaskGetState in tasks.c: a task on the suspended list that waits for something has no time limit.
                "" if read(of("xEventListItem.pxContainer").or_else(|| of("xEventListItem.pvContainer"))).is_some_and(|v| v != 0) || self.notified(at, tcb) => "waiting, without a time limit".into(),
                "" => "suspended".into(),
                s => s.to_string(),
            };
            all.push(Task {
                at,
                name: name.map(|(o, ty)| self.name(at.wrapping_add(o), self.info.and_then(|i| i.size(ty)).unwrap_or(16).min(64) as usize)).unwrap_or_default(),
                state,
                priority: read(Some(priority)).map(i64::from),
                running,
                start: Some(begin),
                end,
                sp,
                // tskSTACK_FILL_BYTE in tasks.c.
                never: self.never(Some(begin), end.or(sp), 0xa5, None),
                calls,
                vars: vec![],
            });
        }
        all.sort_by_key(|t| (!t.running, t.priority.map(std::cmp::Reverse), t.at));
        if !broken.is_empty() {
            return Err(broken.join(". "));
        }
        if all.len() != said {
            return Err(format!("FreeRTOS counts {said} tasks, and its lists hold {}", all.len()));
        }
        Ok(format!("{said} tasks are in the lists of FreeRTOS, as many as it counts itself"))
    }

    /// Whether a task waits for a notification: taskWAITING_NOTIFICATION is 1.
    fn notified(&self, at: u32, tcb: Option<usize>) -> bool {
        let Some((o, ty)) = self.field(tcb, "ucNotifyState") else { return false };
        let n = self.info.and_then(|i| i.size(ty)).unwrap_or(0).min(64) as usize;
        self.bytes(at.wrapping_add(o), n).is_ok_and(|b| b.contains(&1))
    }

    /// The tasks of one list: as many items as it says, and then its own end again.
    fn owners(&self, at: u32, list: Option<usize>) -> Result<Vec<u32>, String> {
        let odd = || "the debug information of a list is of a kind that is not read".to_string();
        let (count, _) = self.field(list, "uxNumberOfItems").ok_or_else(odd)?;
        let (end, mini) = self.field(list, "xListEnd").ok_or_else(odd)?;
        let (first, item) = self.field(mini, "pxNext").ok_or_else(odd)?;
        let item = self.behind(item);
        let (next, owner) = (self.field(item, "pxNext").ok_or_else(odd)?.0, self.field(item, "pvOwner").ok_or_else(odd)?.0);
        let n = self.word(at.wrapping_add(count))?;
        if n as usize > MOST {
            return Err(format!("it says that it has {n} items"));
        }
        let end = at.wrapping_add(end);
        let mut out = vec![];
        let mut item = self.word(end.wrapping_add(first))?;
        for _ in 0..n {
            if item == end {
                return Err(format!("it says that it has {n} items, and it holds {}", out.len()));
            }
            out.push(self.word(item.wrapping_add(owner))?);
            item = self.word(item.wrapping_add(next))?;
        }
        // FreeRTOS makes a list ready when its first task is made. One of zeros was never used.
        if item != end && !(n == 0 && item == 0) {
            return Err(format!("it says that it has {n} items, and it goes on behind them"));
        }
        Ok(out)
    }

    /// The calls of a task that did not run, from what its port of FreeRTOS put on its stack. From pxTopOfStack up:
    /// ARM_CM3, ARM_CM0: r4 to r11. ARM_CM4F, ARM_CM7: r4 to r11 and EXC_RETURN. ARM_CM23 and ARM_CM33 without TrustZone: PSPLIM,
    /// EXC_RETURN, r4 to r11, and with it a word before them. When bit 4 of EXC_RETURN is 0, s16 to s31 follow. Then comes what
    /// the core saved. The dump does not say which port it is, so exactly one has to fit.
    fn switched(&self, top: u32, end: Option<u32>) -> Calls {
        // Where EXC_RETURN and r4 stand, in words, and how many words there are. Which processors have it.
        const PORTS: [(Option<u32>, u32, u32, bool); 4] = [(None, 0, 8, true), (Some(8), 0, 9, true), (Some(1), 2, 10, false), (Some(2), 3, 11, false)];
        let old = self.arch.map(|a| matches!(a, Arch::V6 | Arch::V7));
        let word = |i: u32| self.word(top.wrapping_add(4 * i));
        let fits: Vec<(u32, u32, u32)> = PORTS.iter().filter(|p| old.is_none_or(|o| o == p.3)).filter_map(|&(exc, r4, n, _)| {
            let exc = match exc {
                None => None,
                // It has to go back to a task, which uses PSP.
                Some(i) => Some(word(i).ok().filter(|v| is_exc_return(*v) && v & 0xc == 0xc)?),
            };
            let more = exc.is_some_and(|v| v & 0x10 == 0);
            let frame = top.wrapping_add(4 * (n + if more { 16 } else { 0 }));
            let (pc, xpsr) = (self.word(frame.wrapping_add(24)).ok()?, self.word(frame.wrapping_add(28)).ok()?);
            let size = if more { 104 } else { 32 };
            // In a task the number of the exception is 0.
            let good = pc & 1 == 0 && self.p.at(pc) == At::Instruction && xpsr >> 24 & 1 == 1 && xpsr & 0x1ff == 0 && end.is_none_or(|e| frame.saturating_add(32) <= e.saturating_add(8));
            good.then_some((frame, size, top.wrapping_add(4 * r4)))
        }).collect();
        match fits[..] {
            [(frame, size, r4)] => {
                let mut kept = [None; 8];
                (0..8u32).for_each(|i| kept[i as usize] = self.word(r4.wrapping_add(4 * i)).ok());
                of_task(self.c, self.p, self.arch, frame, Some(size), kept)
            }
            [] => match self.word(top) {
                Err(why) => Calls::none(&why),
                Ok(_) => Calls::none(&format!("what stands at its stack pointer {top:#010x} is not what a port of FreeRTOS for a Cortex-M saves")),
            },
            _ => Calls::none(&format!("the registers at its stack pointer {top:#010x} can be read in more than one way")),
        }
    }
}

/// The bits of `thread_state` in include/zephyr/kernel_structs.h. Bit 2 was "not started yet" in older versions, and is
/// "sleeping" in newer ones. The dump does not say which version it is.
fn zephyr_state(v: u8, running: bool) -> String {
    let all = [(0x08, "ended"), (0x20, "being aborted"), (0x10, "suspended"), (0x40, "being suspended"), (0x02, "waiting"), (0x04, "sleeping or not started"), (0x01, "not a real thread")];
    let words: Vec<&str> = all.iter().filter(|(bit, _)| v & bit != 0).map(|x| x.1).collect();
    match (running, words.is_empty()) {
        (true, true) => "running".into(),
        (true, false) => format!("running, {}", words.join(", ")),
        (false, true) => "ready".into(),
        (false, false) => words.join(", "),
    }
}

#[cfg(test)]
mod tests {
    use super::super::look;
    use super::super::read::read;
    use super::super::say;
    use super::*;

    /// How the files are made, with every number: `tests/crash/tasks/make.py`. The values below are worked out by hand from it.
    const ZEPHYR: &[u8] = include_bytes!("../../tests/crash/tasks/zephyr.elf");
    const TYPES: &[u8] = include_bytes!("../../tests/crash/tasks/zephyr-types.elf");
    const ZEPHYR_RAM: &[u8] = include_bytes!("../../tests/crash/tasks/zephyr-ram.bin");
    const FREERTOS: &[u8] = include_bytes!("../../tests/crash/tasks/freertos.elf");
    const FREERTOS_RAM: &[u8] = include_bytes!("../../tests/crash/tasks/freertos-ram.bin");
    const TEXT: &str = include_str!("../../crash-sample/crash.txt");
    const RAM: u32 = 0x2000_4000;

    fn crash(ram: &[u8]) -> Crash {
        let mut c = read(TEXT);
        c.memory.push((RAM, ram.to_vec()));
        c
    }

    fn answer(elf: &[u8], c: &Crash) -> Answer {
        look(c, Some(&Program::read("a.elf", elf.to_vec()).unwrap()), None, &[])
    }

    fn tasks(elf: &[u8], c: &Crash) -> Tasks {
        answer(elf, c).tasks.unwrap()
    }

    fn put(ram: &mut [u8], at: u32, v: u32) {
        let i = (at - RAM) as usize;
        ram[i..i + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn rows(t: &Tasks) -> Vec<(&str, &str, Option<i64>, Option<u32>, Option<u32>, Option<u32>)> {
        t.all.iter().map(|t| (t.name.as_str(), t.state.as_str(), t.priority, t.used(), t.size(), t.most())).collect()
    }

    fn functions(t: &Task) -> Vec<String> {
        t.calls.all.iter().map(|s| s.place.text()).collect()
    }

    fn value(t: &Task, step: usize, name: &str) -> String {
        t.vars[step].iter().find(|v| v.name == name).unwrap().value()
    }

    /// Zephyr by its table of offsets, and by its types alone: one answer.
    #[test]
    fn each_thread_of_zephyr_has_its_state_its_stack_and_its_calls() {
        for elf in [ZEPHYR, TYPES] {
            let a = answer(elf, &crash(ZEPHYR_RAM));
            let t = a.tasks.unwrap();
            assert_eq!((t.system.as_str(), t.whole), ("Zephyr", true), "{}", t.end);
            assert_eq!(rows(&t), [
                ("idle", "ready", Some(15), Some(32), Some(256), Some(32)),
                ("worker", "waiting", Some(5), Some(48), Some(256), Some(128)),
                ("main", "running", Some(-1), Some(16), Some(1024), Some(512)),
            ]);
            // What the core saved for the thread that ran is old. Its calls are those of the crash.
            assert_eq!(t.all[2].calls, a.calls);
            let w = &t.all[1];
            assert_eq!((w.calls.whole, w.calls.all[0].how, w.calls.all[0].pc), (true, super::super::calls::How::Switched, 0x0800_0050), "{}", w.calls.end);
            assert!(functions(w)[0].starts_with("read_sensor") && functions(w)[1].starts_with("show_all"), "{:?}", functions(w));
            // r0 is BOARD.sensors + 1, whose scale is 10. r4 and r5 are 2 and 1.
            assert!(value(w, 0, "s").contains("scale = 10}"), "{}", value(w, 0, "s"));
            assert_eq!((value(w, 1, "count"), value(w, 1, "i")), ("2".into(), "1".into()));
            assert_eq!((t.all[0].calls.all.len(), t.all[0].calls.whole), (1, true), "{}", t.all[0].calls.end);
        }
    }

    /// FreeRTOS on a Cortex-M4F. `net` had used the FPU, so 18 words more lie in what the core saved for it, and 16 more above r11.
    #[test]
    fn each_task_of_freertos_has_its_state_its_stack_and_its_calls() {
        let t = tasks(FREERTOS, &crash(FREERTOS_RAM));
        assert_eq!((t.system.as_str(), t.whole), ("FreeRTOS", true), "{}", t.end);
        assert_eq!(rows(&t), [
            ("sense", "running", Some(3), Some(8), Some(1016), Some(504)),
            ("net", "waiting, without a time limit", Some(2), Some(228), Some(504), Some(248)),
            ("log", "waiting, with a time limit", Some(1), Some(92), Some(248), Some(120)),
            ("IDLE", "ready", Some(0), Some(68), Some(248), Some(68)),
        ]);
        for w in [&t.all[1], &t.all[2]] {
            assert!(w.calls.whole && w.calls.end.contains("show_all is the function of a FreeRTOS task"), "{}", w.calls.end);
            assert_eq!((w.calls.all.len(), value(w, 1, "count"), value(w, 1, "i")), (2, "2".into(), "1".into()));
        }
        assert_eq!((t.all[1].calls.all[0].sp, t.all[2].calls.all[0].sp), (Some(0x2000_46e0), Some(0x2000_44e0)));
        assert!(functions(&t.all[3])[0].starts_with("show_all") && t.all[3].calls.whole, "{}", t.all[3].calls.end);
    }

    /// The core dump of Zephyr can have `_kernel` in a block of its own and not in its memory. A block of another length is of
    /// another configuration, and is not used.
    #[test]
    fn the_threads_block_of_a_core_dump_is_used_when_its_length_fits() {
        let mut c = read(TEXT);
        c.memory.push((RAM + 0x100, ZEPHYR_RAM[0x100..].to_vec()));
        assert!(tasks(ZEPHYR, &c).end.contains("does not hold the memory at 0x20004008"));
        c.threads = ZEPHYR_RAM[..0x20].to_vec();
        assert!(tasks(ZEPHYR, &c).whole);
        c.threads.push(0);
        assert!(!tasks(ZEPHYR, &c).whole);
    }

    /// The table of offsets is 64 bytes at 0x08000100, from 0xe80 in the file. Its sixth word says where the state of a thread is. With
    /// another value there the list is followed to its end all the same, and every state is wrong.
    #[test]
    fn a_table_that_differs_from_the_elf_gives_no_whole_list() {
        let mut table = ZEPHYR[0xe80..0xec0].to_vec();
        let mut c = crash(ZEPHYR_RAM);
        c.memory.push((0x0800_0100, table.clone()));
        assert!(tasks(ZEPHYR, &c).whole);
        table[20] ^= 1;
        c.memory[1].1 = table;
        let t = tasks(ZEPHYR, &c);
        assert!(!t.whole && t.end.contains("at 0x08000114 the memory that was read out is not the same as the ELF"), "{}", t.end);
    }

    #[test]
    fn a_list_that_lies_is_not_whole() {
        // The list of Zephyr goes in a circle: worker goes back to idle, and main is never reached.
        let mut ram = ZEPHYR_RAM.to_vec();
        put(&mut ram, RAM + 0x180 + 0x5c, RAM + 0x200);
        let t = tasks(ZEPHYR, &crash(&ram));
        assert!(!t.whole && t.end.contains("comes back to the thread at 0x20004200") && t.all.len() == 2, "{}", t.end);
        // It ends early: the thread that ran is missing.
        put(&mut ram, RAM + 0x180 + 0x5c, 0);
        let t = tasks(ZEPHYR, &crash(&ram));
        assert!(!t.whole && t.end.contains("0x20004100, is not in it"), "{}", t.end);
        // FreeRTOS counts one more than its lists have.
        let mut ram = FREERTOS_RAM.to_vec();
        put(&mut ram, RAM, 5);
        let t = tasks(FREERTOS, &crash(&ram));
        assert!(!t.whole && t.end.contains("counts 5 tasks, and its lists hold 4"), "{}", t.end);
        // A list says that it has two items, and has one.
        let mut ram = FREERTOS_RAM.to_vec();
        put(&mut ram, RAM + 0x80, 2);
        let t = tasks(FREERTOS, &crash(&ram));
        assert!(!t.whole && t.end.contains("xDelayedTaskList1"), "{}", t.end);
    }

    /// A RAM of zeros has lists without a task. That is no whole list: there is always one task that runs, or none was started.
    #[test]
    fn a_ram_of_zeros_has_no_whole_list() {
        for elf in [ZEPHYR, FREERTOS] {
            let t = tasks(elf, &crash(&[0; ZEPHYR_RAM.len()]));
            assert!(!t.whole && t.all.is_empty() && t.end.contains("there is no task in it"), "{}", t.end);
        }
    }

    /// The lists tie a RAM file to the crash when the crash was on the stack of the task that ran.
    #[test]
    fn a_ram_file_is_tied_to_the_crash_by_the_task_that_ran() {
        for (elf, ram) in [(ZEPHYR, ZEPHYR_RAM), (FREERTOS, FREERTOS_RAM)] {
            let mut c = crash(ram);
            c.loose = vec![(RAM, ram.len() as u64)];
            assert!(tasks(elf, &c).whole);
            // In a handler, and without psp: nothing shows that the task is the one of this crash.
            c.regs.insert(Reg::Xpsr, 0x2100_000f);
            let t = tasks(elf, &c);
            assert!(!t.whole && t.end.contains("nothing ties the RAM file to this crash"), "{}", t.end);
            // When only another file is loose, the list does not need that. And the list says nothing of the other file.
            let p = Program::read("a.elf", elf.to_vec()).unwrap();
            c.loose = vec![(0x1000_0000, 0x100)];
            let t = tasks(elf, &c);
            assert!(t.whole, "{}", t.end);
            c.loose.push((RAM, ram.len() as u64));
            assert_eq!(vars::unproven(&c, &p, Some(&t)), [(0x1000_0000, 0x100)]);
        }
    }

    /// What the dump does not hold is said, and a task whose saved registers do not fit has no calls.
    #[test]
    fn a_task_whose_registers_do_not_fit_has_no_calls() {
        let mut ram = ZEPHYR_RAM.to_vec();
        put(&mut ram, 0x2000_44d0 + 24, 0x1234_5678);
        let t = tasks(ZEPHYR, &crash(&ram));
        assert!(t.whole && t.all[1].calls.all.is_empty() && t.all[1].calls.end.contains("0x12345678"), "{}", t.all[1].calls.end);
        let mut ram = FREERTOS_RAM.to_vec();
        put(&mut ram, 0x2000_449c + 32, 0);
        let t = tasks(FREERTOS, &crash(&ram));
        assert!(t.whole && t.all[2].calls.all.is_empty() && t.all[2].calls.end.contains("is not what a port of FreeRTOS"), "{}", t.all[2].calls.end);
        // No RAM at all.
        let t = tasks(ZEPHYR, &read(TEXT));
        assert!(!t.whole && t.all.is_empty() && t.end.contains("the dump does not hold the memory"), "{}", t.end);
    }

    /// The stack of `worker` begins at 0x20004400. At its very end it is full and still good, and a stack pointer below it is an overflow.
    #[test]
    fn a_stack_that_overflowed_is_a_warning() {
        let mut ram = ZEPHYR_RAM.to_vec();
        put(&mut ram, RAM + 0x180 + 0x48, 0x2000_4400);
        let a = answer(ZEPHYR, &crash(&ram));
        assert_eq!(a.tasks.as_ref().unwrap().all[1].used(), Some(256));
        assert!(!a.warns.iter().any(|w| w.contains("overflowed")), "{:?}", a.warns);
        put(&mut ram, RAM + 0x180 + 0x48, 0x2000_43fc);
        let a = answer(ZEPHYR, &crash(&ram));
        assert!(a.warns.iter().any(|w| w.contains("The stack of the task worker has overflowed")), "{:?}", a.warns);
        assert!(say::task_line(&a.tasks.unwrap().all[1]).contains("overflowed: its stack pointer 0x200043fc"));
    }

    /// In a handler the thread that ran was interrupted: the calls of the crash are not its own.
    #[test]
    fn a_crash_in_a_handler_is_not_given_to_the_task() {
        let mut c = crash(ZEPHYR_RAM);
        // 0x2100000f: the number of the exception is 15, SysTick.
        c.regs.insert(Reg::Xpsr, 0x2100_000f);
        let t = tasks(ZEPHYR, &c);
        assert!(t.all[2].running && t.all[2].calls.all.is_empty() && t.all[2].calls.end.contains("interrupted by the handler"), "{}", t.all[2].calls.end);
        assert_eq!(t.all[2].used(), None);
    }

    #[test]
    fn an_elf_without_an_rtos_has_no_tasks() {
        assert_eq!(answer(include_bytes!("../../crash-sample/thermometer.elf"), &read(TEXT)).tasks, None);
    }
}

//! The debugger's window on a chip. The engine is `kernel::chip_debug`, the one that the command line uses, on a thread of its own.
//! Here its events become what the panel draws, and the presses of a person become its orders. The program of a chip is never
//! started on this computer: it is only read.

use std::io::BufRead;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use kernel::chip_debug::{About, ChipEvent, Order, Request, Rule, Session, Sight, Worth};
use quarter_cdev::debug::{Register, Registers, Variable};
use quarter_cdev::proc::Group;

use super::*;

/// In the folder of Kernel's settings: what chips said last while Kernel was closing, until a window shows it.
const WORDS: &str = "chip-words.txt";

/// Keeps words that no window can show any more for the next start, behind those that wait already.
pub(crate) fn keep_words(dir: &Path, words: &[String]) {
    use std::io::Write;
    if words.is_empty() {
        return;
    }
    let all: String = words.iter().map(|w| w.replace('\n', " ") + "\n").collect();
    let file = std::fs::create_dir_all(dir).and_then(|()| std::fs::OpenOptions::new().create(true).append(true).open(dir.join(WORDS)));
    // Kernel is closing, so there is nobody to tell when it does not work.
    _ = file.and_then(|mut f| f.write_all(all.as_bytes()));
}

/// What a second Stop says. It stands until the last event of that session tells more.
pub(super) const DOUBT: &str = "The server did not say yet that it let the chip go, and Kernel waits no longer. The chip may stand still: reset it if it does.";

/// How long a server that Kernel has just started may take until it listens.
const PATIENCE: Duration = Duration::from_secs(10);

/// A session, and what it told last.
pub(super) struct Chip {
    session: Session,
    server: String,
    /// None until the chip was reached.
    about: Option<About>,
    /// The person has ended it, and the chip is being let go.
    leaves: bool,
    sight: Option<Sight>,
    /// At the stop before, to mark what changed.
    before: Option<Sight>,
}

impl Chip {
    /// Lets the chip go and waits for it a moment, away from the window's time.
    pub(super) fn let_go(&self) {
        self.session.leave();
        self.session.left(Duration::from_secs(6));
    }

    pub(super) fn order(&self, o: Order) {
        self.session.order(o);
    }

    /// Why the calls end where they do, when that is not the beginning of the program.
    pub(super) fn end(&self) -> Option<&String> {
        self.sight.as_ref()?.end.as_ref()
    }

    /// The name of a source, when its file name alone is that of another one too.
    pub(super) fn named(&self, f: &Path) -> Option<&String> {
        self.about.as_ref()?.names.get(f)
    }

    /// Whether its values may be spoken of: it was reached, and is not being let go.
    pub(super) fn is_there(&self) -> bool {
        self.about.is_some() && !self.leaves
    }
}

/// The server of a probe that Kernel has started. It ends with this.
pub(super) struct Probe {
    group: Group,
    /// The chip that it was started for, as the person typed it, and where it listens.
    target: String,
    server: String,
    /// The last lines that it wrote, for a person who has to know why it ended.
    said: Arc<Mutex<VecDeque<String>>>,
}

impl Probe {
    fn start(r: &kernel::probes::Ready, target: String) -> Result<Probe, String> {
        let mut cmd = Command::new(&r.program);
        cmd.args(&r.words).current_dir(&r.folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        let mut group = Group::spawn(cmd, None).map_err(|e| format!("{} could not start: {e}", r.program))?;
        let said: Arc<Mutex<VecDeque<String>>> = Arc::default();
        if let Some(out) = group.child.stderr.take() {
            let said = said.clone();
            // It ends with the server.
            std::thread::spawn(move || {
                for l in std::io::BufReader::new(out).lines().map_while(Result::ok).filter(|l| !l.trim().is_empty()) {
                    let mut s = said.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    s.push_back(l.chars().take(300).collect());
                    if s.len() > 3 {
                        s.pop_front();
                    }
                }
            });
        }
        Ok(Probe { group, target, server: r.server.clone(), said })
    }

    /// Ends the server, and waits a moment until its port is free. Not for the window's own time.
    fn end(self) {
        let Probe { group, server, .. } = self;
        drop(group);
        // What it started itself can hold the port a little longer.
        for _ in 0..100 {
            if !kernel::probes::listens(&server) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The last lines of a server that has ended. None while it runs.
    fn ended(&mut self) -> Option<String> {
        self.group.ended()?;
        let s = self.said.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Some(s.iter().cloned().collect::<Vec<_>>().join(" "))
    }
}

/// What a person typed in a field.
fn typed_in(i: &Option<Entity<Input>>, cx: &App) -> String {
    i.as_ref().map(|i| i.read(cx).text().trim().to_string()).unwrap_or_default()
}

/// The breakpoints that a chip is given. Until it says that it took one, that one is drawn hollow. One whose condition Kernel
/// does not understand is not set, and says it: without the condition it would be another one.
fn points_for(d: &mut Debugging) -> Vec<(PathBuf, u32)> {
    let mut out = vec![];
    for (f, v) in &mut d.points {
        for q in v.iter_mut().filter(|q| !q.off) {
            q.nowhere = true;
            q.why = match kernel::chip_debug::understood(&q.when) {
                Err(why) if !q.when.is_empty() => format!("not set: {why}"),
                _ => {
                    out.push((f.clone(), q.line as u32));
                    "not set in the chip yet".into()
                }
            };
        }
    }
    out
}

/// The conditions of the breakpoints, and what they write in place of stopping.
fn rules_for(d: &Debugging) -> Vec<Rule> {
    d.points.iter().flat_map(|(f, v)| v.iter().filter(|q| !q.off && !(q.when.is_empty() && q.write.is_empty())).map(move |q| Rule { path: f.clone(), line: q.line as u32, when: q.when.clone(), write: q.write.clone() })).collect()
}

/// What the head of the panel says of a chip. None when it stands at a line, which is said as for every program.
pub(super) fn says(l: &Live) -> Option<String> {
    let c = l.chip()?;
    if c.leaves {
        return Some("Letting the chip go".into());
    }
    if c.about.is_none() {
        return Some(format!("Connecting to {}", c.server));
    }
    match &l.stop {
        None => Some(format!("{} runs on the chip", l.program)),
        Some((why, _, 0)) => {
            let place = c.sight.as_ref().and_then(|s| s.calls.first()).map_or("a place that could not be read".to_string(), |x| format!("{} at {:#010x}", x.function, x.pc));
            Some(format!("{} stands in {place}: {why}", l.program))
        }
        Some(_) => None,
    }
}

/// The function of the call that is shown.
fn function(s: &Sight) -> Option<&str> {
    s.calls.get(s.call).map(|c| c.function.as_str())
}

/// What was seen of a chip, as the panel draws it. A value that is not known has the reason in the place of its type, and no
/// value: nothing here can be taken for a number.
fn look_of(now: &Sight, before: Option<&Sight>, turned: &HashSet<String>) -> Look {
    let frames = now.calls.iter().enumerate().map(|(i, c)| StackFrame { id: i as i64, function: c.function.clone(), path: c.path.clone(), line: c.line, yours: c.path.is_file(), instruction_pointer: Some(u64::from(c.pc)) }).collect();
    let mut out = Look { frames, frame: now.call, ..Look::default() };
    let was = before.filter(|b| function(b) == function(now));
    for (title, argument) in [("Arguments", true), ("Locals", false)] {
        let all: Vec<_> = now.locals.iter().filter(|l| l.argument == argument).collect();
        if all.is_empty() {
            continue;
        }
        let open = !turned.contains(title);
        out.rows.push(look::Row { key: title.into(), name: title.into(), parts: true, open, ..look::Row::default() });
        for l in all {
            let (value, kind) = match &l.worth {
                Ok(w) => (w.value.clone(), w.kind.clone()),
                Err(why) => (String::new(), why.clone()),
            };
            if !value.is_empty() {
                out.plain.insert(l.name.clone(), value.clone());
            }
            if open {
                let old = was.and_then(|b| b.locals.iter().find(|x| x.name == l.name));
                let changed = matches!((old.map(|x| &x.worth), &l.worth), (Some(Ok(a)), Ok(b)) if a != b);
                out.rows.push(look::Row { key: format!("{title}/{}", l.name), depth: 1, name: l.name.clone(), value, kind, changed, of: 1, expression: l.name.clone(), ..look::Row::default() });
            }
        }
    }
    out.watches = now.watches.iter().map(|(text, w)| {
        let old = before.and_then(|b| b.watches.iter().find(|x| x.0 == *text));
        let changed = matches!((old.map(|x| &x.1), w), (Some(Ok(a)), Ok(b)) if a != b);
        (text.clone(), w.as_ref().map(|w| Variable { name: text.clone(), value: w.value.clone(), type_name: w.kind.clone(), changed, ..Variable::default() }).map_err(String::clone))
    }).collect();
    out
}

fn registers_seen(now: &Sight, before: Option<&Sight>) -> Regs {
    let before = before.filter(|b| b.call == 0 && now.call == 0 && !b.registers.is_empty());
    let list: Vec<Register> = now.registers.iter().map(|(name, v)| {
        let old = before.and_then(|b| b.registers.iter().find(|r| r.0 == *name)).and_then(|r| r.1);
        Register { name: (*name).into(), value: if v.is_none() { "not known in this call".into() } else { String::new() }, number: v.map(u64::from), changed: old.is_some() && old != *v }
    }).collect();
    let got = if list.is_empty() { Err("The registers could not be read.".to_string()) } else { Ok(Registers { list, held: before.is_some() }) };
    Regs { of: function(now).unwrap_or("this place").into(), innermost: now.call == 0, got }
}

impl Kernel {
    /// Shows once what chips said last when Kernel was closed.
    pub(crate) fn say_kept_words(&mut self, dir: &Path) {
        let file = dir.join(WORDS);
        let Ok(words) = std::fs::read_to_string(&file) else { return };
        _ = std::fs::remove_file(file);
        if !words.trim().is_empty() {
            self.note("When Kernel was closed, a chip was still being debugged. It may not have been let go.", Some(words.trim().replace('\n', " ")), false, None);
        }
    }

    /// F5 on a program for a chip. Without an address it asks for one, and nothing else happens.
    pub(super) fn debug_chip(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.project.as_mut() else { return };
        let root = p.root.clone();
        let d = &mut p.debug;
        // A probe's server takes one client.
        if d.rtt.is_some() {
            d.said = Some(("The RTT log is being read. Stop that first: the server of the probe takes one at a time.".into(), false));
            return cx.notify();
        }
        let program = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let typed = typed_in(&d.server, cx);
        if typed.is_empty() {
            d.said = Some((format!("{program} is a program for a chip, so it does not run on this computer. Give the address of the GDB server of your probe, and press F5 again."), false));
            if let Some(i) = &d.server {
                let focus = i.read(cx).focus.clone();
                window.focus(&focus, cx);
            }
            return cx.notify();
        }
        let server = match kernel::chip_debug::address(&typed) {
            Ok(a) => a,
            Err(words) => {
                d.said = Some((words, false));
                return cx.notify();
            }
        };
        let patience = if d.probe.is_some() { PATIENCE } else { Duration::ZERO };
        let request = Request { elf: path, root: root.clone(), server: server.clone(), patience, points: points_for(d), watches: d.watches.clone() };
        let (send, events) = async_channel::unbounded();
        let session = Session::start(request, move |e| _ = send.send_blocking(e));
        // They wait until the chip is reached, and are there before anybody can let it go on.
        let rules = rules_for(d);
        if !rules.is_empty() {
            session.order(Order::Rules(rules));
        }
        if !d.guards.is_empty() {
            session.order(Order::Guards(d.guards.clone()));
        }
        let chip = Chip { session, server, about: None, leaves: false, sight: None, before: None };
        d.live = Some(Live { engine: Engine::Chip(Box::new(chip)), program, stop: None, look: None, picture: None, machine_frame: None, one_instruction: false, stops: 0 });
        d.stood = false;
        let ticket = d.ticket;
        self.show_all_dots(cx);
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let got = events.recv().await;
                // The thread is gone and said nothing: that is a fault of ours, and the chip was not let go.
                let fault = got.is_err();
                let e = got.unwrap_or_else(|_| ChipEvent::Ended { words: "The debugger of the chip failed inside Kernel. The chip may stand still: reset it.".into(), good: false });
                let last = matches!(e, ChipEvent::Ended { .. });
                let shown = this.update_in(cx, |k, w, cx| {
                    // Said in the window now, so Kernel does not say it again when it is closed.
                    let stays = matches!(&e, ChipEvent::Ended { words, good: false } if kernel::chip_debug::heard(words) || fault);
                    if k.project.as_ref().is_some_and(|p| p.root == root && p.debug.ticket == ticket && p.debug.live.is_some()) {
                        k.chip_event(e, w, cx);
                        cx.notify();
                    } else if let ChipEvent::Ended { words, good } = e {
                        // The person did not wait for the end. Now it is known, so the doubt goes.
                        if let Some(d) = k.project.as_mut().filter(|p| p.root == root).map(|p| &mut p.debug).filter(|d| d.given_up == Some(ticket) && d.said.as_ref().is_some_and(|s| s.0 == DOUBT)) {
                            d.said = Some((words.clone(), good));
                        }
                        // Or the person has opened another folder.
                        if stays {
                            k.note(words, None, false, None);
                        }
                        cx.notify();
                    }
                });
                // Without a window the words wait for the end of Kernel.
                if last || shown.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Debugs `elf` through the GDB server of an emulator that Kernel started, as a chip is debugged through that of its
    /// probe. What the person typed for their probe stays.
    pub(crate) fn debug_emulated(&mut self, elf: PathBuf, server: String, window: &mut Window, cx: &mut Context<Self>) {
        self.below = Some(Below::Debug);
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        if d.live.is_some() || d.starting.is_some() {
            self.note("A program is being debugged already.", Some("Stop it, and press Debug again.".into()), false, None);
            return cx.notify();
        }
        let Some(input) = d.server.clone() else { return };
        for list in [&mut d.programs, &mut d.chips] {
            if !list.contains(&elf) {
                list.push(elf.clone());
            }
        }
        d.program = Some(elf.clone());
        d.said = None;
        d.ticket += 1;
        let was = input.read(cx).text().to_string();
        input.update(cx, |i, cx| i.set(&server, cx));
        self.debug_chip(elf, window, cx);
        input.update(cx, |i, cx| i.set(&was, cx));
    }

    /// Lets go of the emulator at `server` before it ends, when that is what is debugged.
    pub(crate) fn leave_emulated(&mut self, server: &str) {
        let ours = self.project.as_ref().and_then(|p| p.debug.live.as_ref()).and_then(Live::chip).filter(|c| c.server == server);
        let Some(c) = ours else { return };
        c.let_go();
        self.leave_chip();
    }

    /// Gets the debug probe free for an upload, and says which chip the person named for it. What is given with that ends the
    /// server that holds the probe, and is not for the window's own time. F5 starts that server again afterwards.
    #[allow(clippy::type_complexity)]
    pub(crate) fn probe_for_upload(&mut self, cx: &mut Context<Self>) -> Result<(String, Option<Box<dyn FnOnce() + Send>>), String> {
        let emulated = self.emulated_server();
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return Ok((String::new(), None)) };
        if d.starting.is_some() || d.live.as_ref().and_then(Live::chip).is_some_and(|c| emulated.as_ref() != Some(&c.server)) {
            return Err("The chip is being debugged, and the probe does one thing at a time. Stop the debugger first (Shift+F5).".into());
        }
        if d.rtt.is_some() {
            return Err("The RTT log is being read, and the probe does one thing at a time. Stop that first.".into());
        }
        let target = typed_in(&d.target, cx);
        let probe = d.probe.take();
        if let Some(p) = &probe {
            d.again = Some(p.server.clone());
        }
        Ok((target, probe.map(|p| Box::new(move || p.end()) as Box<dyn FnOnce() + Send>)))
    }

    /// Debugs the program that was just written into the chip, through the server of the probe.
    pub(crate) fn debug_on_chip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.below = Some(Below::Debug);
        self.start_probe(window, cx);
    }

    /// The field for the name of the chip, for the card of the upload. Only while the panel of the debugger, which has the same
    /// one, is not open.
    pub(crate) fn chip_name_field(&self, p: &Project) -> Option<AnyElement> {
        let i = p.debug.target.as_ref().filter(|_| self.below != Some(Below::Debug))?;
        Some(div().flex().items_center().w(px(320.)).h(px(28.)).px_2().rounded_md().bg(crate::view::soft(&self.theme)).debug_selector(|| "own-chip".into()).child(i.clone()).into_any_element())
    }

    /// Starts the server of the one probe that is plugged in, and connects to it. One that runs for the same chip is used again.
    /// One for another chip is ended first.
    pub(super) fn start_probe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ask_trust() {
            return cx.notify();
        }
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug).filter(|d| d.live.is_none() && d.starting.is_none()) else { return };
        d.again = None;
        let target = typed_in(&d.target, cx);
        // One that ended is started again.
        if d.probe.as_mut().is_some_and(|p| p.target == target && p.ended().is_none()) {
            return self.start_debug(window, cx);
        }
        let old = d.probe.take();
        d.ticket += 1;
        (d.starting, d.said) = (Some("Starting the server of the probe"), None);
        let ticket = d.ticket;
        let work = cx.background_spawn(async move {
            // It holds the probe and the port, so nothing is started before it has ended.
            if let Some(p) = old {
                p.end();
            }
            kernel::probes::ready_in(&target, &root).and_then(|r| Ok((Probe::start(&r, target)?, r.server)))
        });
        cx.spawn_in(window, async move |this, cx| {
            let got = work.await;
            this.update_in(cx, |k, w, cx| {
                let Some(d) = k.project.as_mut().map(|p| &mut p.debug).filter(|d| d.ticket == ticket) else { return };
                d.starting = None;
                match got {
                    Ok((probe, server)) => {
                        d.probe = Some(probe);
                        if let Some(i) = d.server.clone() {
                            i.update(cx, |i, cx| i.set(&server, cx));
                        }
                        k.start_debug(w, cx);
                    }
                    Err(words) => d.said = Some((words, false)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn chip_event(&mut self, e: ChipEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        let Some(l) = d.live.as_mut() else { return };
        // What still comes from a chip that is being let go is of no use to anyone, but for its last words.
        if l.chip().is_none_or(|c| c.leaves) && !matches!(e, ChipEvent::Ended { .. }) {
            return;
        }
        match e {
            ChipEvent::Connected(about) => if let Some(c) = l.chip_mut() { c.about = Some(about) },
            ChipEvent::Points(all) => {
                for p in all {
                    if let Some(q) = d.points.get_mut(&p.path).and_then(|v| v.iter_mut().find(|q| q.line == p.line as usize && !q.off)) {
                        q.nowhere = p.why.is_some();
                        q.why = p.why.unwrap_or_default();
                    }
                }
                self.show_all_dots(cx);
            }
            ChipEvent::Runs => {
                (l.stop, l.look, d.edit, d.registers) = (None, None, None, None);
                (d.peripheral_read, d.tasks) = (None, None);
                self.show_all_dots(cx);
            }
            ChipEvent::Stands(why, sight) => {
                let at = sight.calls.first().map(|c| (c.path.clone(), c.line as usize)).unwrap_or_default();
                l.stop = Some((why, at.0.clone(), at.1));
                l.stops += 1;
                if let Some(c) = l.chip_mut() {
                    c.before = c.sight.take();
                }
                d.stood = true;
                self.chip_seen(sight, cx);
                if at.1 > 0 && at.0.is_file() {
                    self.open_file_at(&at.0, Some(at.1), 1, window, cx);
                    self.show_all_dots(cx);
                }
            }
            ChipEvent::Seen(sight) => self.chip_seen(sight, cx),
            ChipEvent::Said(line) => {
                d.output.push_back((true, line + "\n"));
                let many = d.output.len().saturating_sub(4000);
                d.output.drain(..many);
            }
            ChipEvent::Refused(words) => self.note(words, None, false, None),
            // The sign beside the value must not say that it stops the chip.
            ChipEvent::Unguarded(name) => {
                d.guards.retain(|g| *g != name);
                self.keep_debug(cx);
            }
            ChipEvent::Ended { mut words, good } => {
                if !good && let Some(said) = d.probe.as_mut().and_then(Probe::ended) {
                    words.push_str(&format!(" The server that Kernel started has ended. Its last words: {said}"));
                    d.probe = None;
                }
                d.live = None;
                (d.said, d.edit, d.registers, d.tasks) = (Some((words, good)), None, None, None);
                d.points.values_mut().flatten().for_each(|q| (q.nowhere, q.why) = (false, String::new()));
                self.show_all_dots(cx);
            }
        }
    }

    /// Takes what was read of the stop where the chip stands.
    fn chip_seen(&mut self, sight: Sight, cx: &mut Context<Self>) {
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        let Some(l) = d.live.as_mut().filter(|l| l.stop.is_some()) else { return };
        let Some(c) = l.chip_mut() else { return };
        let look = look_of(&sight, c.before.as_ref(), &d.turned);
        d.registers = Some(registers_seen(&sight, c.before.as_ref()));
        c.sight = Some(sight);
        l.look = Some(look);
        // The open tab follows the chip from stop to stop.
        if d.side == Side::Peripherals {
            self.read_peripheral(cx);
        }
        self.show_all_dots(cx);
        cx.notify();
    }

    /// A key or a button while a chip is debugged. `here` is the line of the cursor, counted from 0.
    pub(super) fn chip_command(&mut self, id: &str, here: Option<(PathBuf, usize)>, cx: &mut Context<Self>) {
        let Some(l) = self.project.as_ref().and_then(|p| p.debug.live.as_ref()) else { return };
        let Some(c) = l.chip().filter(|c| c.is_there()) else { return };
        match (id, here) {
            ("debug.pause", _) => c.session.pause(),
            _ if l.stop.is_none() => {}
            ("debug.start", _) => c.order(Order::Go),
            ("debug.over", _) => c.order(Order::Over),
            ("debug.into", _) => c.order(Order::Into),
            ("debug.out", _) => c.order(Order::Out),
            ("debug.to-line", Some((f, line))) => c.order(Order::To(f, line as u32 + 1)),
            ("debug.over-instruction" | "debug.into-instruction", _) => {
                self.note("A chip is stepped by lines so far, and not by one instruction.", None, false, None);
                cx.notify();
            }
            _ => {}
        }
    }

    /// Resets the chip. It stands at its first instruction afterwards.
    pub(super) fn reset_chip(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.project.as_ref().and_then(|p| p.debug.live.as_ref()).and_then(Live::chip).filter(|c| c.is_there()) {
            c.order(Order::Reset);
        }
        cx.notify();
    }

    /// Tells the chip which breakpoints there are now.
    pub(super) fn chip_points(&mut self) {
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        let (all, rules) = (points_for(d), rules_for(d));
        if let Some(c) = d.live.as_ref().and_then(Live::chip) {
            c.order(Order::Rules(rules));
            c.order(Order::Points(all));
        }
    }

    /// Lets a change of this value stop the chip, or not any more.
    pub(super) fn turn_guard(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        match d.guards.iter().position(|g| g == name) {
            Some(i) => _ = d.guards.remove(i),
            None => d.guards.push(name.into()),
        }
        if let Some(c) = d.live.as_ref().and_then(Live::chip) {
            c.order(Order::Guards(d.guards.clone()));
        }
        self.keep_debug(cx);
        cx.notify();
    }

    /// Reads the tasks of the RTOS out of the RAM of the chip.
    pub(super) fn read_tasks(&mut self, cx: &mut Context<Self>) {
        let Some(l) = self.project.as_ref().and_then(|p| p.debug.live.as_ref()) else { return };
        let Some(c) = l.chip().filter(|c| c.is_there() && l.stop.is_some()) else { return };
        let mark = mark_of(l);
        let (send, got) = async_channel::bounded(1);
        c.order(Order::Tasks(Box::new(move |v| _ = send.try_send(v))));
        cx.spawn(async move |this, cx| {
            // No answer comes when the session has ended before.
            let Ok(out) = got.recv().await else { return };
            this.update(cx, |k, cx| {
                let Some(d) = k.project.as_mut().map(|p| &mut p.debug) else { return };
                // The chip may stand somewhere else by now.
                if d.live.as_ref().and_then(mark_of) == mark {
                    d.tasks = Some(out);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn tasks_view(&self, d: &Debugging, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let stands = d.live.as_ref().is_some_and(|l| l.chip().is_some() && l.stop.is_some());
        let hint = match () {
            _ if d.live.as_ref().is_none_or(|l| l.chip().is_none()) => "The tasks of FreeRTOS or Zephyr are read from a chip while it is debugged.",
            _ if !stands => "They are read while the chip stands still: pause it.",
            _ if d.tasks.is_none() => "Kernel reads the variables of the program out of the RAM for this. That can take some seconds, so it is not done by itself at each stop.",
            _ => "",
        };
        let (text, bad) = match &d.tasks {
            Some(Ok(text)) => (text.clone(), false),
            Some(Err(why)) => (why.clone(), true),
            None => (String::new(), false),
        };
        div().id("debug-tasks").debug_selector(|| "debug tasks".into()).flex().flex_col().flex_1().min_h_0().overflow_y_scroll().px_3().pb_2().gap_2()
            .when(stands, |x| x.child(div().flex().flex_none().child(button(t, "tasks-read", if d.tasks.is_some() { "Read the tasks again" } else { "Read the tasks" }, Some("refresh-cw"), Kind::Quiet, cx.listener(|k, _, _, cx| k.read_tasks(cx))))))
            .when(!hint.is_empty(), |x| x.child(div().flex_none().text_size(px(12.)).text_color(c(t.ink_3)).child(hint)))
            .child(div().flex().flex_col().flex_none().font_family(t.font_mono).text_size(px(12.)).line_height(px(17.)).text_color(c(if bad { t.changed_ink } else { t.ink }))
                .children(text.lines().map(|l| div().flex_none().min_h(px(17.)).child(l.to_string()))))
            .into_any_element()
    }

    /// Opens the page of a crash with what the fault left in the chip.
    fn explain_chip_fault(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.project.as_ref().and_then(|p| p.debug.live.as_ref()).and_then(Live::chip) else { return };
        let (Some(a), Some(text)) = (&c.about, c.sight.as_ref().and_then(|s| s.fault.clone())) else { return };
        let elf = a.program.clone();
        self.analyze_from_log(Some(&elf), &text, cx);
    }

    /// Shift+F5, or Stop. The first press lets the chip go and hears whether it did. The second waits for nothing. False: no chip
    /// is debugged, or it is not waited for any more.
    pub(super) fn leave_chip(&mut self) -> bool {
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return false };
        let Some(l) = d.live.as_mut() else { return false };
        let Some(c) = l.chip_mut().filter(|c| !c.leaves) else { return false };
        c.leaves = true;
        c.session.leave();
        (l.stop, l.look, d.edit, d.registers) = (None, None, None, None);
        true
    }

    /// Asks the chip for something, and gives the answer to the window when it comes.
    fn ask_chip(&self, order: impl FnOnce(kernel::chip_debug::Answer) -> Order, then: impl FnOnce(&mut Kernel, Result<Worth, String>, &mut Context<Kernel>) + 'static, cx: &mut Context<Self>) {
        let Some(c) = self.project.as_ref().and_then(|p| p.debug.live.as_ref()).and_then(Live::chip) else { return };
        let (send, got) = async_channel::bounded(1);
        c.order(order(Box::new(move |v| _ = send.try_send(v))));
        cx.spawn(async move |this, cx| {
            // No answer comes when the session has ended before.
            let Ok(out) = got.recv().await else { return };
            this.update(cx, |k, cx| then(k, out, cx)).ok();
        })
        .detach();
    }

    /// Writes a variable in the chip, and shows what stands there now.
    pub(super) fn set_in_chip(&mut self, name: String, value: String, cx: &mut Context<Self>) {
        self.ask_chip(|a| Order::Set(name, value, a), |k, out, cx| {
            if let Err(e) = out {
                k.note(e, None, false, None);
            }
            k.look_again(cx);
        }, cx);
    }

    /// The value of the name under the pointer. One that cannot be read says why.
    pub(super) fn value_in_chip(&mut self, editor: &Entity<Editor>, at: Pos, name: String, cx: &mut Context<Self>) {
        let (editor, ask) = (editor.clone(), name.clone());
        let mark = |k: &Kernel| k.project.as_ref().and_then(|p| p.debug.live.as_ref()).and_then(mark_of);
        let asked = mark(self);
        self.ask_chip(|a| Order::Value(ask, a), move |k, out, cx| {
            // The chip went on in the meantime, so this is the value of a moment that is over.
            if mark(k) != asked {
                return;
            }
            match out {
                Ok(v) => editor.update(cx, |e, cx| e.show_card(at, format!("{name} = {}\n{}", v.value, v.kind), cx)),
                // It is no variable here, so the language may know what it is.
                Err(e) if e.starts_with("there is no variable") => if quarter_kit::prefs(cx).on("editor.hover") { k.explain(&editor, at, cx) },
                Err(why) => editor.update(cx, |e, cx| e.show_card(at, format!("{name}: {why}"), cx)),
            }
        }, cx);
    }

    // ---------- the panel

    /// Which program, how old it is, and on which chip. With it, for as long as the session lasts, that it is not known whether the
    /// chip has this program.
    pub(super) fn chip_bar(&self, p: &Project, cx: &Context<Self>) -> Option<AnyElement> {
        let t = &self.theme;
        let l = p.debug.live.as_ref()?;
        let a = l.chip()?.about.as_ref()?;
        let unsure = l.chip()?.sight.as_ref().filter(|_| l.stop.is_some()).and_then(|s| s.unsure.as_ref());
        let when = a.built.map_or("at a time that is not known".to_string(), |b| crate::when::label(&chrono::DateTime::<chrono::Local>::from(b).to_rfc3339()));
        let name = p.relative(&a.program).unwrap_or_else(|| a.program.display().to_string());
        let about = format!("{name}, built {when}, through the server at {}", a.server);
        let seen = format!("chip about: {about}");
        Some(div().flex().flex_col().flex_none().px_3().pb_1().text_size(px(12.)).line_height(relative(1.45))
            .child(div().text_color(c(t.ink_3)).debug_selector(move || seen).child(about))
            .children(a.doubt.as_ref().map(|why| div().text_color(c(t.changed_ink)).debug_selector(|| "chip doubt".into()).child(format!("It is not sure that the chip has this program in it. The reason: {}. If it has another one, the lines and values here are wrong.", why.trim_end_matches('.')))))
            .children(l.chip()?.sight.as_ref().filter(|_| l.stop.is_some()).and_then(|s| s.fault.as_ref()).map(|_| {
                div().flex().items_center().gap_2().py_1().text_color(c(t.removed_ink)).debug_selector(|| "chip fault".into())
                    .child(icon("alert", 13., c(t.removed_ink)))
                    .child(div().min_w_0().child("The program had a fault and stands in its handler. Calls shows the way there."))
                    .child(button(t, "chip-explain", "Explain this fault", Some("bug"), Kind::Primary, cx.listener(|k, _, _, cx| k.explain_chip_fault(cx))))
            }))
            .children(unsure.map(|why| div().text_color(c(t.changed_ink)).debug_selector(|| "chip file not sure".into()).child(format!("{why}."))))
            .into_any_element())
    }

    /// Where the chip is, while none is debugged. Empty when the program that is picked runs on this computer.
    pub(super) fn chip_fields(&self, d: &Debugging, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = &self.theme;
        if !d.for_a_chip() {
            return vec![];
        }
        let field = |name: &'static str, seen: &'static str, i: &Entity<Input>| div().flex().flex_none().flex_col().gap_1().pt_2().child(small_title(t, name)).child(div().flex().items_center().h(px(28.)).px_2().rounded_md().bg(crate::view::soft(t)).debug_selector(move || seen.to_string()).child(i.clone())).into_any_element();
        let mut out = vec![];
        out.extend(d.server.iter().map(|i| field("Address of the GDB server", "chip address", i)));
        out.push(div().flex().pt_2().child(button(t, "chip-connect", "Connect", Some("cpu"), Kind::Primary, cx.listener(|k, _, w, cx| k.run_command("debug.start", w, cx))).debug_selector(|| "chip connect".into())).into_any_element());
        out.extend(d.target.iter().map(|i| field("No server yet? The chip, as the server calls it", "chip target", i)));
        out.push(div().flex().pt_2().child(button(t, "chip-probe", "Start the server of the probe", Some("play"), Kind::Quiet, cx.listener(|k, _, w, cx| k.start_probe(w, cx))).debug_selector(|| "chip probe".into())).into_any_element());
        out.push(div().pt_3().text_size(px(12.)).text_color(c(t.ink_3)).line_height(relative(1.5)).child("Kernel builds first, and then reaches the chip through the GDB server of its probe, such as OpenOCD, pyOCD or the one of J-Link. It does not write the program into the chip: Upload and watch does that. When the chip has another program, Kernel says so and does not debug it. The server that Kernel starts is OpenOCD, or that of SEGGER for a J-Link.").into_any_element());
        out
    }
}

#[cfg(all(test, unix))]
mod tests;

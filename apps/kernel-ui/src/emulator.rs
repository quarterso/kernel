//! Run the firmware with no board. The person picks the chip QEMU pretends to be; its serial line shows in the serial
//! monitor with the names from the ELF, and a fault it prints gets the crash page, as with a board. Stop ends QEMU. On
//! Windows the card itself shows what the firmware prints.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{AnyElement, App, Context, FontWeight, Role, SharedString, Window, div, prelude::*, px};
use kernel::emulate::{self, Live};
use quarter_kit::{Kind, button, c, icon, icon_button};

use crate::state::{Kernel, Project};

/// macOS refuses a speed for a port that is not a real line, and 0 asks for none.
const SPEED: u32 = if cfg!(target_os = "macos") { 0 } else { 115_200 };

/// The card of a run: what runs, on which chip, and how it ended.
pub struct Emu {
    image: PathBuf,
    program: &'static str,
    machines: &'static [(&'static str, &'static str)],
    machine: Option<&'static str>,
    starting: bool,
    live: Option<Live>,
    /// Which run this is: what an older one has to say is not heard.
    turn: u64,
    /// The port and speed the serial window had before, given back afterwards.
    held: Option<(String, u32)>,
    said: Option<String>,
    /// What the firmware printed, where the serial window cannot show it (Windows), and a fault in it.
    lines: Vec<String>,
    fault: Option<String>,
    /// The next run stands at its first instruction, and the debugger is attached to it.
    wait: bool,
}

impl Emu {
    /// Takes what the firmware has written since the last look, when it writes into a file. True when it is more.
    fn read_lines(&mut self) -> bool {
        let Some(l) = self.live.as_ref().filter(|l| l.port.is_empty()) else { return false };
        let lines = l.lines();
        if lines == self.lines {
            return false;
        }
        self.fault = kernel::monitor::fault(&lines);
        self.lines = lines;
        true
    }

    /// The image that runs now.
    pub fn running(&self) -> Option<PathBuf> {
        self.live.as_ref().map(|_| self.image.clone())
    }
}

/// Takes the serial window off the port of the emulator, and gives it what it had before.
fn give_back(ours: &str, held: Option<(String, u32)>, cx: &mut App) {
    // A run that wrote into a file never took the serial window.
    if ours.is_empty() {
        return;
    }
    // The person may have picked a real board in the meantime: that one stays.
    let held = match quarter_serial_ui::let_go(cx) {
        Some((port, speed)) if port != ours => Some((port, speed)),
        _ => held,
    };
    // The names of the run are not those of a board.
    quarter_serial_ui::knows(None, cx);
    let (port, speed) = held.map_or((None, 115_200), |(p, s)| (Some(p), s));
    quarter_serial_ui::watch("kernel", "quarter.kernel", port, speed, Some("the emulator stopped".into()), cx);
}

impl Kernel {
    fn emu(&mut self) -> Option<&mut Emu> {
        self.project.as_mut().and_then(|p| p.flash.emu.as_mut())
    }

    /// The example with firmware that needs no board, opened as a project.
    pub fn open_board_example(&mut self, cx: &mut Context<Self>) {
        let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from) else {
            self.tell("Could not create the example.", Some("Kernel did not find your own folder to put it in.".into()));
            return cx.notify();
        };
        let parent = home.join("Kernel samples");
        match std::fs::create_dir_all(&parent).map_err(|e| format!("{}: {e}", parent.display())).and_then(|()| emulate::sample(&parent)) {
            Ok((dir, made)) => {
                // Kernel wrote it just now: it is trusted from the start. One that was there may have been changed.
                if made {
                    _ = kernel::trust::trust_now(&dir, false);
                }
                self.open_folder(&dir, cx);
            }
            Err(e) => self.tell("Could not create the example.", Some(e)),
        }
        cx.notify();
    }

    /// Where the debugger's server of a running emulator listens.
    pub fn emulated_server(&self) -> Option<String> {
        self.project.as_ref()?.flash.emu.as_ref()?.live.as_ref().map(|l| l.gdb.clone())
    }

    /// Opens the card that asks which chip to pretend to be.
    pub fn ask_emulator(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        if self.emu().is_some_and(|e| e.live.is_some() || e.starting) {
            self.show_overview(cx);
            return cx.notify();
        }
        let Some(image) = self.built_elf().or_else(|| emulate::newest_elf(&root)) else {
            self.tell("There is no built firmware yet.", Some("Build the project first. Kernel runs the ELF file of the build.".into()));
            return cx.notify();
        };
        match emulate::choices(&image) {
            Err(e) => self.tell("This firmware cannot run without a board.", Some(e)),
            Ok((program, machines)) => {
                if let Some(p) = &mut self.project {
                    p.flash.emu = Some(Emu { image, program, machines, machine: None, starting: false, live: None, turn: 0, held: None, said: None, lines: vec![], fault: None, wait: false });
                }
                self.show_overview(cx);
            }
        }
        cx.notify();
    }

    pub fn run_emulator(&mut self, machine: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        // The firmware is the project's own code, and semihosting lets it reach files of this computer.
        if self.ask_trust() {
            self.insist_for("Run with no board");
            return cx.notify();
        }
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let Some((image, name)) = self.emu().filter(|e| !e.starting && e.live.is_none()).map(|e| (e.image.clone(), e.program)) else { return };
        let Some(program) = kernel::tools::which(name) else {
            return self.offer(name, "Running firmware with no board needs QEMU.", cx);
        };
        static TURN: AtomicU64 = AtomicU64::new(1);
        let turn = TURN.fetch_add(1, Ordering::Relaxed);
        if let Some(e) = self.emu() {
            (e.machine, e.starting, e.turn, e.said) = (Some(machine), true, turn, None);
            (e.lines, e.fault) = (vec![], None);
        }
        let work = cx.background_spawn(async move { Live::start(&program, &root, &image, machine) });
        cx.spawn_in(window, async move |this, cx| {
            let live = work.await;
            let Ok(Some((port, held))) = this.update(cx, |k, cx| k.emulator_started(turn, live, cx)) else { return };
            if !port.is_empty() {
                // The serial window has to hold the port before the first line is printed.
                cx.background_executor().timer(Duration::from_millis(1500)).await;
            }
            if this.update_in(cx, |k, w, cx| {
                let Some(e) = k.emu().filter(|e| e.turn == turn) else { return };
                if e.wait {
                    // The debugger lets it go.
                    k.debug_emulator(w, cx);
                } else if let Some(l) = e.live.as_mut().filter(|l| !l.port.is_empty()) {
                    l.go();
                }
            }).is_err() {
                return;
            }
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let go_on = this.update(cx, |k, cx| match k.emu() {
                    // The project was closed, or the card: QEMU ended with it.
                    None => {
                        give_back(&port, held.clone(), cx);
                        false
                    }
                    Some(e) if e.turn != turn => false,
                    Some(e) => match e.live.as_mut().map(Live::ended) {
                        // Stopped by a press, which gave the port back itself.
                        None => false,
                        Some(None) => {
                            if e.read_lines() {
                                cx.notify();
                            }
                            true
                        }
                        Some(Some(how)) => {
                            e.read_lines();
                            (e.live, e.said) = (None, Some(how));
                            give_back(&port, held.clone(), cx);
                            k.give_build(cx);
                            cx.notify();
                            false
                        }
                    },
                });
                if !matches!(go_on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Shows the port of a run that began in the serial monitor. Gives that port and what the window held before.
    fn emulator_started(&mut self, turn: u64, live: Result<Live, String>, cx: &mut Context<Self>) -> Option<(String, Option<(String, u32)>)> {
        // A run that is not wanted any more ends as it is dropped here.
        let e = self.emu().filter(|e| e.turn == turn && e.starting)?;
        e.starting = false;
        let live = match live {
            Ok(l) => l,
            Err(why) => {
                e.said = Some(why);
                cx.notify();
                return None;
            }
        };
        let (port, image, machine) = (live.port.clone(), e.image.clone(), e.machine.unwrap_or_default());
        if port.is_empty() {
            if let Some(e) = self.emu() {
                e.live = Some(live);
            }
            cx.notify();
            return Some((port, None));
        }
        let held = quarter_serial_ui::let_go(cx);
        if let Some(e) = self.emu() {
            (e.live, e.held) = (Some(live), held.clone());
        }
        let mark = format!("QEMU, machine {machine}, {}", chrono::Local::now().format("%H:%M"));
        quarter_serial_ui::watch("kernel", "quarter.kernel", Some(port.clone()), SPEED, Some(mark), cx);
        self.give_build_of(image, None, true, cx);
        cx.notify();
        Some((port, held))
    }

    /// Attaches the debugger to the firmware that runs in QEMU: breakpoints, stepping and values as on a board.
    pub fn debug_emulator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ask_trust() {
            self.insist_for("Debug");
            return cx.notify();
        }
        let Some((image, server)) = self.emu().and_then(|e| Some((e.image.clone(), e.live.as_ref()?.gdb.clone()))) else { return };
        self.debug_emulated(image, server, window, cx);
    }

    /// Ends QEMU, when it runs, and gives the serial window back.
    pub fn stop_emulator(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.emu() else { return };
        let starting = std::mem::take(&mut e.starting);
        e.read_lines();
        let Some(live) = e.live.take() else {
            if starting {
                e.said = Some("Stopped.".into());
                cx.notify();
            }
            return;
        };
        e.said = Some("Stopped.".into());
        let (port, held) = (live.port.clone(), e.held.take());
        // A debugger lets go first, while there is somebody to let go of.
        self.leave_emulated(&live.gdb);
        // The window lets go first, so it does not tell of a board that was pulled out.
        give_back(&port, held, cx);
        drop(live);
        self.give_build(cx);
        cx.notify();
    }

    /// The card under the buttons of the overview.
    pub fn emulator_card(&self, p: &Project, cx: &Context<Self>) -> Option<AnyElement> {
        let e = p.flash.emu.as_ref()?;
        let t = &self.theme;
        let file = e.image.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let busy = e.starting || e.live.is_some();
        let chip = e.machine.unwrap_or_default();
        let title = if e.starting { format!("Starting QEMU for {file}…") } else if e.live.is_some() { format!("{file} runs in QEMU, machine {chip}, with no board") } else { format!("Run {file} with no board") };
        let head = div().flex().items_center().gap_2()
            .child(icon("cpu", 16., c(t.action)))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(title))
            .when(busy, |d| d.child(button(t, "emu-stop", "Stop", Some("square"), Kind::Quiet, cx.listener(|k, _, _, cx| k.stop_emulator(cx)))))
            .when(e.live.as_ref().is_some_and(|l| !l.port.is_empty()), |d| d.child(button(t, "emu-serial", "Serial monitor", Some("terminal"), Kind::Quiet, cx.listener(|k, _, _, cx| k.watch_board(cx)))))
            .when(e.live.is_some(), |d| d.child(button(t, "emu-debug", "Debug", Some("bug"), Kind::Quiet, cx.listener(|k, _, w, cx| k.debug_emulator(w, cx)))))
            .when(!busy, |d| {
                d.child(icon_button(t, "emu-x", "x", "Close", false, cx.listener(|k, _, _, cx| {
                    if let Some(p) = &mut k.project {
                        p.flash.emu = None;
                    }
                    cx.notify();
                })))
            });
        let ask = (!busy).then(|| {
            let machines = e.machines;
            let (wait, word, mark) = (e.wait, if e.wait { "Stop at the start and debug: on" } else { "Stop at the start and debug: off" }, if e.wait { Kind::Primary } else { Kind::Quiet });
            div().flex().flex_col().gap_1p5()
                .child(div().text_size(px(12.)).text_color(c(t.ink_2)).child("Which chip should QEMU pretend to be? Pick the one your firmware was linked for. QEMU has no sensors of yours and not the chip's timing."))
                .child(div().flex().flex_wrap().gap_2().children(machines.iter().map(|(name, what)| {
                    let name: &'static str = name;
                    button(t, name, format!("{what} ({name})"), Some("play"), Kind::Quiet, cx.listener(move |k, _, w, cx| k.run_emulator(name, w, cx)))
                })))
                .child(div().flex().child(button(t, "emu-wait", word, Some("bug"), mark, cx.listener(move |k, _, _, cx| {
                    if let Some(e) = k.emu() {
                        e.wait = !wait;
                    }
                    cx.notify();
                }))))
        });
        Some(
            div().id("emulator-card").role(Role::Status).aria_label(SharedString::from("Run with no board")).flex().flex_col().flex_none().gap_2().px_4().py_3().rounded_xl().bg(c(t.action_soft))
                .child(head)
                .children(e.said.clone().map(|s| div().text_color(c(t.ink_2)).child(s)))
                .children((!e.lines.is_empty()).then(|| {
                    let from = e.lines.len().saturating_sub(16);
                    div().flex().flex_col().px_3().py_2().rounded_md().bg(c(t.surface)).font_family(t.font_mono).text_size(px(11.5)).text_color(c(t.ink_2))
                        .children(e.lines[from..].iter().map(|l| div().min_h(px(16.)).truncate().child(l.clone())))
                }))
                .children(e.fault.clone().map(|text| {
                    let image = e.image.clone();
                    div().flex().child(button(t, "emu-fault", "Analyze this fault", Some("bug"), Kind::Primary, cx.listener(move |k, _, _, cx| k.analyze_from_log(Some(&image), &text, cx))))
                }))
                .children(ask)
                .into_any_element(),
        )
    }
}

#[cfg(all(test, unix))]
mod tests {
    use crate::filejobs::hands::*;
    use gpui::TestAppContext;

    /// No QEMU is needed to be asked which chip it should be: the built ELF says which QEMU it takes.
    #[gpui::test]
    fn the_card_asks_which_chip_for_the_built_firmware(cx: &mut TestAppContext) {
        let dir = project("emulator-card");
        std::fs::create_dir_all(dir.join("build")).unwrap();
        std::fs::copy(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/crash-sample/thermometer.elf"), dir.join("build/fw.elf")).unwrap();
        let (k, cx) = open(cx, &dir);
        k.update_in(cx, |k, w, cx| k.run_command("task.emulate", w, cx));
        k.update(cx, |k, _| {
            let e = k.emu().expect("the card is there");
            assert_eq!(e.program, "qemu-system-arm");
            assert!(e.image.ends_with("build/fw.elf"), "{}", e.image.display());
            assert!(e.running().is_none(), "nothing runs before a chip is picked");
        });
    }
}

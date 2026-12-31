//! Upload and watch, in one press. The project's own flash task runs; the serial window lets go of the port for it and
//! opens it again afterwards, with a line that says new firmware is on the board. What the tool printed is read for a
//! plain answer. An upload the tool did not confirm is "not checked", in amber, and never told as success.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use gpui::{AnyElement, Context, FontWeight, Role, SharedString, div, prelude::*, px};
use kernel::upload::{self, Done, Outcome, Plan, Shell};
use quarter_compat::TaskGroup;
use quarter_kit::{Kind, button, c, icon, icon_button};

use crate::state::{Kernel, Notice, Project};

/// How long one press may take, the build included.
const LIMIT: Duration = Duration::from_secs(15 * 60);
/// Lines of the tool's output that are kept for the card.
const KEEP: usize = 400;

#[derive(Default)]
pub struct Flash {
    pub now: Option<Flashing>,
    /// When the last upload from this project to a board began. Names from an ELF older than that are not proven: the
    /// build of that upload would have written it later. (An ELF that the tool did not need to link again is older too,
    /// and is then marked not proven although it may be the right one.)
    pub uploaded: Option<SystemTime>,
    /// What the tool printed is shown.
    pub shown: bool,
    /// The firmware in QEMU, with no board: src/emulator.rs.
    pub emu: Option<crate::emulator::Emu>,
    /// The PlatformIO environment that Build, Test and Upload are for. None: the tool's default.
    pub env: Option<String>,
    /// The project is for an Arm chip and has no flash tool of its own: Kernel loads it over the debug probe.
    pub own: Option<upload::Own>,
}

/// In the folder of Kernel's settings: the environment picked in each project.
fn env_file() -> Option<PathBuf> {
    Some(crate::state::config_dir()?.join("pio-env.json"))
}

pub struct Flashing {
    pub plan: Plan,
    pub lines: Vec<String>,
    pub began: Instant,
    /// The clock time it started: the build it runs writes the ELF after this.
    pub started: SystemTime,
    pub stop: Arc<AtomicBool>,
    pub done: Option<Done>,
    /// The port the window held before, given back when the upload fails.
    pub held: Option<(String, u32)>,
}

impl Kernel {
    /// Whether the open project can be uploaded with one press.
    pub fn can_upload(&self) -> bool {
        upload::tool(self.tasks()).is_some() || self.loads_itself()
    }

    /// Whether Kernel writes the program into the chip, since no tool of the project does.
    fn loads_itself(&self) -> bool {
        self.project.as_ref().is_some_and(|p| p.flash.own.is_some())
    }

    /// Looks in the background whether this is a project that Kernel has to load itself, and where its program is.
    pub fn find_own(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        let Some(setup) = &p.setup else { return };
        if upload::tool(&setup.tasks).is_some() {
            p.flash.own = None;
            return;
        }
        let (tasks, root, same) = (setup.tasks.clone(), p.root.clone(), p.root.clone());
        let work = cx.background_spawn(async move { upload::own(&tasks, &root) });
        cx.spawn(async move |this, cx| {
            let own = work.await;
            this.update(cx, |k, cx| {
                if let Some(p) = k.project.as_mut().filter(|p| p.root == same && p.flash.own != own) {
                    p.flash.own = own;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn uploading(&self) -> bool {
        self.project.as_ref().and_then(|p| p.flash.now.as_ref()).is_some_and(|f| f.done.is_none())
    }

    /// The picked environment, when the project still has it.
    pub fn pio_env(&self) -> Option<String> {
        let env = self.project.as_ref()?.flash.env.clone()?;
        upload::envs(self.tasks()).contains(&env).then_some(env)
    }

    pub fn remember_env(&mut self) {
        let Some(p) = &mut self.project else { return };
        p.flash.env = env_file().and_then(|f| crate::state::kept_list(&f).get(p.root.to_string_lossy().as_ref()).and_then(|v| v.as_str()).map(str::to_string));
    }

    pub fn pick_env(&mut self, env: Option<String>, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        p.flash.env = env.clone();
        // The Run button starts the last task again, and that one may be for the environment before.
        p.last_task = None;
        if let Some(f) = env_file() {
            let root = p.root.to_string_lossy().into_owned();
            crate::state::change_list(&f, |all| match env {
                Some(e) => _ = all.insert(root, e.into()),
                None => _ = all.remove(&root),
            });
        }
        self.read_size(cx);
        self.give_build(cx);
        cx.notify();
    }

    /// The environments of the project, to pick the one that Build and Upload are for.
    pub fn env_row(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let t = &self.theme;
        let all = upload::envs(self.tasks());
        if all.len() < 2 {
            return None;
        }
        let picked = self.pio_env();
        let chips = std::iter::once(None).chain(all.into_iter().map(Some)).enumerate().map(|(i, env)| {
            let label = env.clone().unwrap_or_else(|| "Default".into());
            let kind = if env == picked { Kind::Primary } else { Kind::Quiet };
            button(t, ("env-pick", i), label, None, kind, cx.listener(move |k, _, _, cx| k.pick_env(env.clone(), cx)))
        });
        Some(div().flex().flex_none().flex_wrap().items_center().gap_2().child(div().text_size(px(12.)).text_color(c(t.ink_3)).child("Build and upload for")).children(chips).into_any_element())
    }

    pub fn upload_and_watch(&mut self, cx: &mut Context<Self>) {
        if self.uploading() {
            return;
        }
        // The project's own build and upload (A37): they wait for the folder to be trusted.
        if self.ask_trust() {
            return cx.notify();
        }
        if self.loads_itself() {
            return self.upload_own(cx);
        }
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let Some(mut plan) = upload::plan(self.tasks(), &root) else {
            self.notice = Some(Notice { text: "This project has no upload Kernel knows.".into(), detail: Some("Kernel uploads with PlatformIO, ESP-IDF, Zephyr west, the Arduino CLI, cargo embed and the Pico SDK, found by the files they leave in the project, with a flash or upload target of a Makefile, and over a debug probe for an Arm chip.".into()), good: false, back: None, get: None });
            cx.notify();
            return;
        };
        if plan.tool == upload::Tool::PlatformIo
            && let Some(env) = self.pio_env()
            && let Some(command) = upload::in_env("pio: upload", &env)
        {
            (plan.command, plan.task) = (command, format!("pio: upload {env}"));
            // Another environment's speed would give only noise.
            (plan.speed, plan.speed_from) = upload::env_speed(&root, &env).map_or((115_200, None), |s| (s, Some("platformio.ini".to_string())));
        }
        if let Some(program) = kernel::get::program_of(&plan.command).filter(|p| kernel::tools::which(p).is_none()) {
            let program = program.to_string();
            return self.offer(&program, "Upload and watch needs it.", cx);
        }
        // The tool may need the probe that a server of Kernel holds.
        let freed = match self.probe_for_upload(cx) {
            Ok(x) => x.1,
            Err(words) => {
                self.tell("Nothing was uploaded.", Some(words));
                return cx.notify();
            }
        };
        self.save_for_run(cx);
        // The serial window shows the emulator until now: the board gets it back.
        self.stop_emulator(cx);
        if let Some(w) = &plan.warning {
            self.say(format!("{}: {w}", plan.task), false);
        }
        // The window lets go of the port first, or the tool finds it busy.
        let held = quarter_serial_ui::let_go(cx);
        let boards = quarter_serial_ui::boards();
        let port = upload::pick(held.as_ref().map(|h| h.0.as_str()), &boards);
        // A monitor that was open keeps its speed; else the one the project's files name.
        let speed = held.as_ref().map_or(plan.speed, |h| h.1);
        let stop = Arc::new(AtomicBool::new(false));
        self.say(format!("Upload with {}: {}", plan.tool.name(), upload::command(&plan, port.as_deref()).unwrap_or_else(|e| e)), true);
        let Some(p) = &mut self.project else { return };
        p.flash.now = Some(Flashing { plan: plan.clone(), lines: vec![], began: Instant::now(), started: SystemTime::now(), stop: stop.clone(), done: None, held: held.clone() });
        p.flash.shown = false;

        let (tx, rx) = async_channel::unbounded::<String>();
        let work = cx.background_spawn(async move {
            if let Some(free) = freed {
                free();
            }
            upload::run(&plan, port.as_deref(), &boards, &Shell::login(), &[], LIMIT, &stop, |l| {
                let _ = tx.try_send(l.to_string());
            })
        });
        self.await_upload(rx, work, speed, cx);
    }

    /// The upload of a project without a flash tool: its own build task, and then its program over the debug probe.
    fn upload_own(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let (root, known) = (p.root.clone(), p.flash.own.as_ref().is_some_and(|o| o.chip.is_some()));
        if p.size.presets.as_ref().is_some_and(|l| l.chosen.is_none()) {
            self.tell(crate::preset::ASK, Some("This project has more than one. Press one in the overview, and upload again.".into()));
            return self.show_overview(cx);
        }
        // The program that a person picked for this preset. Without presets it is the newest one after the build.
        let chosen = p.size.presets.as_ref().and_then(|l| l.elf.clone());
        let Some(task) = self.first_of(TaskGroup::Build).and_then(|ix| self.tasks().get(ix).cloned()) else {
            self.tell("This project has no build task, so nothing was uploaded.", None);
            return cx.notify();
        };
        let (target, freed) = match self.probe_for_upload(cx) {
            Ok(x) => x,
            Err(words) => {
                self.tell("Nothing was uploaded.", Some(words));
                return cx.notify();
            }
        };
        if target.is_empty() && !known {
            self.tell("Which chip is it?", Some(kernel::probes::NAME_IT.into()));
            return self.show_overview(cx);
        }
        self.save_for_run(cx);
        self.keep_debug(cx);
        self.stop_emulator(cx);
        let held = quarter_serial_ui::let_go(cx);
        let port = upload::pick(held.as_ref().map(|h| h.0.as_str()), &quarter_serial_ui::boards());
        let speed = held.as_ref().map_or(115_200, |h| h.1);
        let plan = Plan { tool: upload::Tool::Probe, task: task.name, command: task.command, cwd: task.cwd, env: task.env, speed: 115_200, speed_from: None, warning: task.warning };
        let stop = Arc::new(AtomicBool::new(false));
        self.say(format!("Upload over the debug probe: {}, then the program goes into the chip", plan.task), true);
        let Some(p) = &mut self.project else { return };
        p.flash.now = Some(Flashing { plan: plan.clone(), lines: vec![], began: Instant::now(), started: SystemTime::now(), stop: stop.clone(), done: None, held });
        p.flash.shown = false;
        let (tx, rx) = async_channel::unbounded::<String>();
        let work = cx.background_spawn(async move {
            if let Some(free) = freed {
                free();
            }
            let done = upload::run_own(&root, Some(&plan), chosen.as_deref(), &target, &Shell::login(), LIMIT, &stop, |l| {
                let _ = tx.try_send(l.to_string());
            });
            // The serial line is beside the probe, and no tool names it.
            Done { port, ..done }
        });
        self.await_upload(rx, work, speed, cx);
    }

    /// Shows what an upload prints as it comes, and takes its end.
    fn await_upload(&mut self, rx: async_channel::Receiver<String>, work: gpui::Task<Done>, speed: u32, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Ok(l) = rx.recv().await {
                let mut all = vec![l];
                while let Ok(l) = rx.try_recv() {
                    all.push(l);
                }
                let ok = this.update(cx, |k, cx| {
                    if let Some(f) = k.project.as_mut().and_then(|p| p.flash.now.as_mut()) {
                        f.lines.extend(all);
                        let over = f.lines.len().saturating_sub(KEEP);
                        f.lines.drain(..over);
                    }
                    cx.notify();
                });
                if ok.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let done = work.await;
            this.update(cx, |k, cx| k.uploaded(done, speed, cx)).ok();
        })
        .detach();
        cx.notify();
    }

    pub fn stop_upload(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.project.as_ref().and_then(|p| p.flash.now.as_ref()) {
            f.stop.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    fn uploaded(&mut self, done: Done, speed: u32, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        let Some(f) = &mut p.flash.now else { return };
        let o = done.outcome.clone();
        if o.watch() {
            p.flash.uploaded = Some(f.started);
        }
        // A probe often has no serial line of its own: then there is nothing to watch, and no window is opened for it.
        let silent = f.plan.tool == upload::Tool::Probe && done.port.is_none() && quarter_serial_ui::boards().is_empty();
        if o.watch() && !silent {
            let time = chrono::Local::now().format("%H:%M").to_string();
            let mark = kernel::monitor::upload_marker(&p.root, &time);
            let mark = if o.good() { mark } else { format!("{mark}, upload not checked") };
            quarter_serial_ui::watch_upload("kernel", "quarter.kernel", done.port.clone(), speed, Some(mark), cx);
        } else if let Some((port, speed)) = f.held.clone() {
            // Nothing new is on the board: the person gets back the port they had open.
            quarter_serial_ui::watch_upload("kernel", "quarter.kernel", Some(port), speed, None, cx);
        }
        if o.watch() {
            self.give_build(cx);
        }
        // The upload built it first: a new ELF may be there even when the upload failed.
        self.read_size(cx);
        let Some(p) = &mut self.project else { return };
        let Some(f) = &mut p.flash.now else { return };
        // A failure shows what the tool printed at once.
        p.flash.shown = !o.watch();
        f.done = Some(done);
        let text = format!("{}. {}", o.title(), o.detail());
        self.say(text, o.good());
        cx.notify();
    }

    /// Opens the serial window with what the project's build knows: names for code addresses, and its faults.
    pub fn watch_board(&mut self, cx: &mut Context<Self>) {
        quarter_serial_ui::open("kernel", "quarter.kernel", cx);
        self.give_build(cx);
    }

    /// Gives the serial window the project's ELF, read in the background. Names from an ELF older than the last upload
    /// that Kernel saw, or with no upload seen, are marked not proven.
    pub fn give_build(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        // While the firmware runs in QEMU the lines are of that very ELF, and not of a board.
        if let Some(image) = p.flash.emu.as_ref().and_then(|e| e.running()) {
            return self.give_build_of(image, None, true, cx);
        }
        let Some(elf) = self.built_elf() else { return };
        let uploaded = p.flash.uploaded;
        self.give_build_of(elf, uploaded, false, cx);
    }

    /// The ELF of the project's last build.
    pub fn built_elf(&self) -> Option<PathBuf> {
        let p = self.project.as_ref()?;
        // Another environment's program would give wrong names, so there is none until this one is built.
        if let Some(env) = self.pio_env() {
            return Some(p.root.join(".pio/build").join(env).join("firmware.elf")).filter(|f| f.is_file());
        }
        match upload::tool(self.tasks()) {
            Some(tool) => kernel::monitor::elf_of(tool, &p.root),
            None => match &p.size.presets {
                Some(l) => l.elf.clone(),
                None => p.flash.own.as_ref().and_then(|o| o.elf.clone()).filter(|f| f.is_file()),
            },
        }
    }

    pub fn give_build_of(&mut self, elf: PathBuf, uploaded: Option<SystemTime>, emulated: bool, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        let reading = cx.background_spawn({
            let elf = elf.clone();
            async move { kernel::crash::program::Program::open(&elf) }
        });
        cx.spawn(async move |_, cx| {
            let Ok(program) = reading.await else { return };
            let program = Arc::new(program);
            let proven = emulated || kernel::monitor::proven(&program, uploaded);
            let file = elf.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let about = match (proven, uploaded) {
                _ if emulated => format!("{file}, running in QEMU"),
                (true, _) => file,
                (false, Some(_)) => format!("{file}, not proven: it is older than the last upload"),
                (false, None) => format!("{file}, not proven: Kernel did not see this board's upload"),
            };
            let names = program.clone();
            let build = quarter_serial_ui::Build {
                about,
                proven,
                name: Box::new(move |line: &str| kernel::monitor::name_addresses(line, &names, proven).into_iter().map(|n| quarter_serial_ui::Named { at: n.at, text: n.text, unproven: n.unproven }).collect()),
                fault: Box::new(kernel::monitor::fault),
                check: checker(program.clone()),
                unprinted: to_check(kernel::monitor::not_printed()),
                analyze: std::rc::Rc::new(move |text: String, cx: &mut gpui::App| {
                    let elf = elf.clone();
                    me.update(cx, |k, cx| k.analyze_from_log(Some(&elf), &text, cx)).ok();
                }),
            };
            cx.update(|cx| quarter_serial_ui::knows(Some(build), cx));
        })
        .detach();
    }

    /// The card under the buttons of the overview: the upload as it runs, then its answer.
    pub fn flash_card(&self, p: &Project, cx: &Context<Self>) -> Option<AnyElement> {
        let t = &self.theme;
        let Some(f) = p.flash.now.as_ref() else {
            if let Some(own) = &p.flash.own {
                let words = match &own.chip {
                    Some(chip) => format!("Upload and watch builds this project and writes its program into the chip over your debug probe. By the files of the project the chip is {chip}, as OpenOCD calls it. If that is wrong, or your probe is a J-Link, name it here:"),
                    None => "Upload and watch builds this project and writes its program into the chip over your debug probe. The files of the project do not say which chip it is, so name it here:".to_string(),
                };
                return Some(
                    div().flex().flex_col().flex_none().gap_1p5().max_w(px(620.)).text_size(px(12.)).text_color(c(t.ink_3)).debug_selector(|| "own-flash".into())
                        .child(words)
                        .children(self.chip_name_field(p))
                        .into_any_element(),
                );
            }
            // A project with CMake presets says how it is built, and not how a board is loaded.
            // Only one for a chip: presets are used for programs of this computer too.
            return p.size.presets.as_ref().filter(|l| l.elf.is_some() || !l.elves.is_empty() || l.presets.iter().any(|x| x.cross)).map(|_| {
                div().flex_none().text_size(px(12.)).text_color(c(t.ink_3)).debug_selector(|| "no-flash-tool".into()).child("This project has no known flash tool: load the board with the tool of the chip vendor.").into_any_element()
            });
        };
        let (bg, ink, name, title, detail) = match f.done.as_ref().map(|d| &d.outcome) {
            None => (t.action_soft, t.action_soft_ink, "arrow-up-from-dot", format!("Uploading with {}…", f.plan.tool.name()), f.lines.last().cloned().unwrap_or_else(|| "Starting".into())),
            Some(o @ Outcome::Uploaded { .. }) => (t.added_bg, t.added_ink, "circle-check", o.title().to_string(), o.detail()),
            Some(o @ Outcome::NotChecked) => (t.changed_bg, t.changed_ink, "alert", o.title().to_string(), o.detail()),
            Some(o) => (t.removed_bg, t.removed_ink, "circle-x", o.title().to_string(), o.detail()),
        };
        let running = f.done.is_none();
        let watching = f.done.as_ref().filter(|d| d.outcome.watch()).map(|d| match &d.port {
            Some(port) => format!("Watching {port} at {} baud{}.", f.held.as_ref().map_or(f.plan.speed, |h| h.1), f.plan.speed_from.as_ref().filter(|_| f.held.is_none()).map_or(String::new(), |w| format!(", from {w}"))),
            None if f.plan.tool == upload::Tool::Probe => "The new program runs. Pick a port in the serial window if the board has one, or debug it.".to_string(),
            None => "The serial window waits for the board, or asks which port to watch.".to_string(),
        });
        let took = f.done.as_ref().map(|d| format!("{:.0} s", d.took.as_secs_f64())).unwrap_or_default();
        let head = div().flex().items_center().gap_2()
            .child(icon(name, 16., c(ink)))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).text_color(c(ink)).child(title))
            .child(div().flex_none().text_size(px(11.5)).text_color(c(t.ink_3)).child(took))
            .when(running, |d| d.child(button(t, "upload-stop", "Stop", Some("square"), Kind::Quiet, cx.listener(|k, _, _, cx| k.stop_upload(cx)))))
            .when(f.plan.tool == upload::Tool::Probe && f.done.as_ref().is_some_and(|d| d.outcome.watch()), |d| {
                d.child(button(t, "upload-debug", "Debug it", Some("bug"), Kind::Quiet, cx.listener(|k, _, w, cx| k.debug_on_chip(w, cx))))
            })
            .when(!running, |d| {
                d.child(button(t, "upload-out", if p.flash.shown { "Hide what it printed" } else { "What it printed" }, Some("terminal"), Kind::Quiet, cx.listener(|k, _, _, cx| {
                    if let Some(p) = &mut k.project {
                        p.flash.shown = !p.flash.shown;
                    }
                    cx.notify();
                })))
                .child(icon_button(t, "upload-x", "x", "Close", false, cx.listener(|k, _, _, cx| {
                    if let Some(p) = &mut k.project {
                        p.flash.now = None;
                    }
                    cx.notify();
                })))
            });
        let out = (p.flash.shown || running).then(|| {
            let n = if running { 6 } else { 40 };
            let from = f.lines.len().saturating_sub(n);
            div().flex().flex_col().px_3().py_2().rounded_md().bg(c(t.surface)).font_family(t.font_mono).text_size(px(11.5)).text_color(c(t.ink_2))
                .children(f.lines[from..].iter().map(|l| div().min_h(px(16.)).truncate().child(l.clone())))
                .when(f.lines.is_empty(), |d| d.child(div().text_color(c(t.ink_3)).child("Nothing printed yet.")))
        });
        Some(
            div().id("upload-card").role(Role::Status).aria_label(SharedString::from("Upload")).flex().flex_col().flex_none().gap_2().px_4().py_3().rounded_xl().bg(c(bg))
                .child(head)
                .when(!running, |d| d.child(div().text_color(c(t.ink_2)).child(detail)))
                .children(watching.map(|w| div().flex().items_center().gap_2().text_size(px(12.)).text_color(c(t.ink_2)).child(icon("cpu", 13., c(t.ink_3))).child(w)))
                .children(out)
                .into_any_element(),
        )
    }
}

/// The answer of the engine, in the words of the serial window.
fn to_check(k: kernel::monitor::BuildCheck) -> quarter_serial_ui::Check {
    use kernel::monitor::Verdict;
    let level = match k.verdict {
        Verdict::Pass => quarter_serial_ui::Level::Pass,
        Verdict::Fail => quarter_serial_ui::Level::Fail,
        Verdict::NotChecked => quarter_serial_ui::Level::NotChecked,
    };
    quarter_serial_ui::Check { level, text: k.text }
}

/// What the serial window asks of every new lines of the log: is the build ID the board printed this ELF's?
fn checker(program: Arc<kernel::crash::program::Program>) -> Box<dyn Fn(&[String]) -> Option<quarter_serial_ui::Check>> {
    Box::new(move |lines: &[String]| kernel::monitor::which_build_in(lines, &program).map(to_check))
}

#[cfg(test)]
mod build_check_tests {
    use super::*;
    use quarter_serial_ui::Level;

    /// Row 32. What the serial window shows under "Names from ..." for the ELF of arm-none-eabi-gcc 14.2, read as the
    /// window reads it, on the lines of a board that printed the ID of that build, of another build, and none.
    #[test]
    fn the_window_says_pass_fail_or_not_checked_for_the_build_on_the_board() {
        let elf = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/crash-sample/gcc-thermometer.elf");
        let check = checker(Arc::new(kernel::crash::program::Program::open(&elf).unwrap()));
        let lines = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (pass, fail) = (check(&lines(&["boot", "Build ID: b23555ba5616de04312fa3bf7247b21894a430af"])).unwrap(), check(&lines(&["Build ID: 9f8e7d6c5b4a3921"])).unwrap());
        assert_eq!((pass.level, fail.level), (Level::Pass, Level::Fail));
        assert!(pass.text.starts_with("The board runs this ELF"), "{}", pass.text);
        assert!(fail.text.contains("another build"), "{}", fail.text);
        assert_eq!(check(&lines(&["temp=23.5"])), None, "no ID in these lines: the window keeps what it had");
        let said = to_check(kernel::monitor::not_printed());
        assert_eq!(said.level, Level::NotChecked);
        assert!(said.text.contains("printed no build ID"), "{}", said.text);
    }
}

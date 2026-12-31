//! CMake presets in the window: which one is built, the question when none is chosen yet, and the question when a build has
//! more than one program for a chip. The choice and the ELF come from `kernel::cmake_build`; this file only shows them.

use gpui::{AnyElement, Context, Div, FontWeight, Window, div, prelude::*, px};
use kernel::cmake_build::{self, Look};
use quarter_compat::{Task, TaskGroup, TaskSource};
use quarter_kit::{Kind, button, c};

use crate::state::{Kernel, Project};

/// The question of a build that has no chosen preset.
pub const ASK: &str = "Choose a CMake preset first.";

/// The preset whose task this is, by the names that `quarter_compat` gives them.
fn whose<'a>(task: &Task, look: &'a Look) -> Option<&'a str> {
    let its = |n: &str| task.name == format!("cmake: build {n}") || task.name == format!("cmake: test {n}") || (task.name.starts_with("cmake: run ") && task.name.ends_with(&format!(" ({n})")));
    look.presets.iter().map(|p| p.name.as_str()).filter(|_| task.source == TaskSource::CMake).find(|n| its(n))
}

impl Kernel {
    fn presets(&self) -> Option<&Look> {
        self.project.as_ref()?.size.presets.as_ref()
    }

    /// Reads the presets now when the first look in the background has not ended yet.
    fn know_presets(&mut self) {
        let there = self.tasks().iter().any(|t| t.source == TaskSource::CMake && t.name.starts_with("cmake: build "));
        if let Some(p) = &mut self.project
            && there
            && p.size.presets.is_none()
        {
            p.size.presets = cmake_build::look(&p.root);
        }
    }

    /// The first task of a group. Among the tasks of CMake presets it is the one of the chosen preset, and None when that one has
    /// no such task.
    pub fn first_of(&self, group: TaskGroup) -> Option<usize> {
        let tasks = self.tasks();
        let first = tasks.iter().position(|t| t.group == group)?;
        let Some((look, name)) = self.presets().and_then(|l| Some((l, l.chosen.as_deref()?))) else { return Some(first) };
        if whose(&tasks[first], look).is_none() {
            return Some(first);
        }
        tasks.iter().position(|t| t.group == group && whose(t, look) == Some(name))
    }

    /// Runs a task that Kernel picked by itself, as the Run and Build buttons do. When it is one of a preset and no preset is
    /// chosen, the person is asked, and nothing starts.
    pub fn start_task(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.know_presets();
        let group = self.tasks().get(ix).filter(|t| self.presets().is_some_and(|l| l.chosen.is_none() && whose(t, l).is_some())).map(|t| t.group);
        let Some(group) = group else { return self.run_task(ix, window, cx) };
        if let Some(p) = &mut self.project {
            p.size.after = Some(group);
        }
        self.tell(ASK, Some("This project has more than one. Press one in the overview: Kernel starts it and keeps the choice for this project.".into()));
        self.show_overview(cx);
    }

    /// Whoever starts the build of a preset by its name has chosen it.
    pub fn chosen_by(&mut self, task: &Task, cx: &mut Context<Self>) {
        self.know_presets();
        let name = self.presets().filter(|_| task.group == TaskGroup::Build).and_then(|l| whose(task, l)).map(str::to_string);
        if let Some(name) = name
            && self.presets().is_some_and(|l| l.chosen.as_deref() != Some(name.as_str()))
        {
            self.keep_preset(&name, cx);
        }
    }

    /// Keeps the choice, forgets the numbers of the preset before, and reads the build of this one.
    fn keep_preset(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let Some(p) = &mut self.project else { return false };
        if let Err(e) = cmake_build::choose(&p.root, name) {
            self.tell("The preset was not kept.", Some(e));
            cx.notify();
            return false;
        }
        p.size.asking = false;
        if let Some(l) = &mut p.size.presets
            && l.chosen.as_deref() != Some(name)
        {
            // The Run button starts the last task again, and that one may be of the preset before.
            if p.last_task.as_ref().is_some_and(|t| t.starts_with("cmake: ")) {
                p.last_task = None;
            }
            (l.chosen, l.elf, l.why, l.database) = (Some(name.to_string()), None, None, None);
            l.elves.clear();
            p.size.clear();
        }
        if self.notice.as_ref().is_some_and(|n| n.text == ASK) {
            self.notice = None;
        }
        self.read_size(cx);
        cx.notify();
        true
    }

    /// A press on a preset. A build that waited for the answer starts.
    pub fn choose_preset(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.keep_preset(name, cx) {
            return;
        }
        let after = self.project.as_mut().and_then(|p| p.size.after.take());
        if let Some(ix) = after.and_then(|g| self.first_of(g)) {
            self.run_task(ix, window, cx);
        }
    }

    fn choose_elf(&mut self, elf: &str, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        let Some(name) = p.size.presets.as_ref().and_then(|l| l.chosen.clone()) else { return };
        if let Err(e) = cmake_build::choose_elf(&p.root, &name, elf) {
            self.tell("The program was not kept.", Some(e));
            return cx.notify();
        }
        p.size.asking = false;
        p.size.clear();
        self.read_size(cx);
        cx.notify();
    }

    /// The top of the size card of a project with presets: the chosen one, the questions, and what was not read.
    pub fn preset_part(&self, p: &Project, look: &Look, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let small = |w: String| div().text_size(px(11.5)).text_color(c(t.ink_3)).child(w);
        let row = || div().flex().flex_wrap().items_center().gap_2();
        let which = look.chosen.is_none() || p.size.asking;
        let presets: Vec<AnyElement> = look.presets.iter().enumerate().filter(|_| which).map(|(i, x)| {
            let (name, seen_as) = (x.name.clone(), format!("preset {}", x.name));
            let label = if look.last.as_ref() == Some(&x.name) { format!("{name} (built last)") } else { name.clone() };
            button(t, ("preset", i), label, None, Kind::Quiet, cx.listener(move |k, _, w, cx| k.choose_preset(&name, w, cx))).debug_selector(move || seen_as).into_any_element()
        }).collect();
        let elves: Vec<AnyElement> = look.elves.iter().enumerate().filter(|_| look.elf.is_none() || p.size.asking).map(|(i, x)| {
            let (elf, seen_as) = (x.clone(), format!("preset-elf {x}"));
            button(t, ("preset-elf", i), x.clone(), None, Kind::Quiet, cx.listener(move |k, _, _, cx| k.choose_elf(&elf, cx))).debug_selector(move || seen_as).into_any_element()
        }).collect();
        let more = look.chosen.is_some() && (look.presets.len() > 1 || look.elves.len() > 1);
        div().flex().flex_col().gap_1p5()
            .children(look.chosen.as_ref().map(|n| {
                row().child(div().font_weight(FontWeight::MEDIUM).child(format!("CMake preset: {n}")))
                    .when(more, |d| d.child(button(t, "preset-change", if p.size.asking { "Keep preset" } else { "Change preset" }, None, Kind::Quiet, cx.listener(|k, _, _, cx| {
                        if let Some(p) = &mut k.project {
                            p.size.asking = !p.size.asking;
                        }
                        cx.notify();
                    })).debug_selector(|| "preset-change".into())))
            }))
            .when(!presets.is_empty(), |d| d.child(small("Presets".into())).child(row().children(presets)))
            .when(!elves.is_empty(), |d| d.child(small("Programs in the build folder of this preset".into())).child(row().children(elves)))
            .children(look.left.iter().map(|l| small(format!("CMake presets: {l}."))))
    }
}

/// A project in the shape that STM32CubeMX writes, opened in the window. The ELF is a real one that arm-none-eabi-gcc made
/// (apps/kernel/crash-sample), and no CMake runs here.
#[cfg(all(test, unix))]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    use gpui::{Entity, TestAppContext, VisualTestContext};
    use quarter_compat::TaskGroup;

    use crate::filejobs::hands::*;
    use crate::state::Kernel;

    const RULES: &str = "section .debug_info absent\nstring \"DEBUG BUILD\" absent\nsymbol *test_key* absent\nsymbol *IWDG* present\nreadout-protection enabled\n";
    const PRESETS: &str = r#"{"version":3,"configurePresets":[{"name":"default","hidden":true,"generator":"Ninja","binaryDir":"${sourceDir}/build/${presetName}","toolchainFile":"${sourceDir}/cmake/gcc-arm-none-eabi.cmake"},{"name":"Debug","inherits":"default"},{"name":"Release","inherits":"default"}]}"#;

    fn cubemx(tag: &str) -> PathBuf {
        let dir = project(tag);
        std::fs::write(dir.join("CMakeLists.txt"), "project(fw C ASM)\nadd_executable(fw src/main.c)\n").unwrap();
        std::fs::write(dir.join("CMakePresets.json"), PRESETS).unwrap();
        std::fs::write(dir.join("release-gate.txt"), RULES).unwrap();
        dir
    }

    /// The bytes are written, and not copied: a copy can keep the old time of the file.
    fn built(dir: &Path, preset: &str) {
        let elf = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/crash-sample/release-good.elf")).unwrap();
        let to = dir.join("build").join(preset);
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join("fw.elf"), elf).unwrap();
    }

    fn wait(k: &Entity<Kernel>, cx: &mut VisualTestContext, what: &str, ok: impl Fn(&Kernel) -> bool) {
        cx.executor().allow_parking();
        for _ in 0..300 {
            cx.run_until_parked();
            if k.read_with(cx, |k, _| ok(k)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the window never showed {what}");
    }

    fn words(k: &Kernel) -> Vec<&'static str> {
        match k.project.as_ref().and_then(|p| p.size.gate.as_ref()) {
            Some(Ok(rows)) => rows.iter().map(|r| r.word()).collect(),
            _ => vec![],
        }
    }

    #[gpui::test]
    fn a_cubemx_style_project_shows_size_and_gate_after_build(cx: &mut TestAppContext) {
        let dir = cubemx("presets-build");
        let (k, cx) = open(cx, &dir);
        wait(&k, cx, "the presets", |k| k.project.as_ref().is_some_and(|p| p.size.presets.is_some()));
        // Two presets and no choice: a question, and no numbers. There is no flash tool, so Kernel loads the board itself.
        assert!(drawn(cx, "preset Debug") && drawn(cx, "preset Release") && drawn(cx, "own-flash"));
        click(cx, "preset Debug");
        let why = |k: &Kernel| k.project.as_ref().and_then(|p| p.size.presets.as_ref()).and_then(|l| l.why.clone()).unwrap_or_default();
        wait(&k, cx, "that Debug is not built", move |k| why(k).starts_with("The preset Debug is not built"));
        assert!(!drawn(cx, "preset Release"), "the question is answered");

        // The build ends. The terminal that ran it calls this when it exits.
        built(&dir, "Debug");
        k.update(cx, |k, cx| k.read_size(cx));
        wait(&k, cx, "the gate", |k| !words(k).is_empty());
        // By hand: four rules that this image holds, and the readout line, which an ELF cannot judge.
        assert_eq!(k.read_with(cx, |k, _| words(k)), ["Not checked", "PASS", "PASS", "PASS", "PASS"]);
        assert!(drawn(cx, "gate PASS: symbol *IWDG* present") && drawn(cx, "size-compared") && !drawn(cx, "size-doubt"));
        k.read_with(cx, |k, _| {
            let s = k.project.as_ref().unwrap().size.now.clone().unwrap();
            assert!(s.elf.ends_with("build/Debug/fw.elf") && s.berkeley.text > 0);
        });

        // A source one minute newer than the ELF: no line of the gate counts.
        let at = SystemTime::now() + Duration::from_secs(60);
        std::fs::File::options().append(true).open(dir.join("src/main.c")).unwrap().set_modified(at).unwrap();
        k.update(cx, |k, cx| k.read_size(cx));
        wait(&k, cx, "the doubt", |k| k.project.as_ref().is_some_and(|p| p.size.doubt.is_some()));
        assert_eq!(k.read_with(cx, |k, _| words(k)), ["Not checked"; 5]);
        assert!(drawn(cx, "size-doubt") && !drawn(cx, "size-compared"));

        // The other preset has no build, so nothing of Debug stays on the page.
        click(cx, "preset-change");
        click(cx, "preset Release");
        wait(&k, cx, "that Release is not built", move |k| why(k).starts_with("The preset Release is not built"));
        assert!(k.read_with(cx, |k, _| k.project.as_ref().is_some_and(|p| p.size.now.is_none() && p.size.gate.is_none())));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// An editor beside Kernel writes a source that is in the build, and nobody comes back to Kernel, builds, or presses
    /// anything. Only the clock runs. The PASS goes, as the image is not of the source any more. With the old time of the
    /// source the answer stands again, also by itself.
    #[gpui::test]
    fn an_edit_in_another_editor_takes_the_pass_of_a_preset_away(cx: &mut TestAppContext) {
        let dir = cubemx("presets-outside-edit");
        built(&dir, "Debug");
        let (k, cx) = open(cx, &dir);
        wait(&k, cx, "the presets", |k| k.project.as_ref().is_some_and(|p| p.size.presets.is_some()));
        click(cx, "preset Debug");
        wait(&k, cx, "the gate", |k| words(k).contains(&"PASS"));
        let source = dir.join("src/main.c");
        let was = std::fs::metadata(&source).unwrap().modified().unwrap();
        let time = |at: SystemTime| std::fs::File::options().append(true).open(&source).unwrap().set_modified(at).unwrap();
        let ticks = |k: &Entity<Kernel>, cx: &mut VisualTestContext, what: &str, ok: &dyn Fn(&Kernel) -> bool| {
            for _ in 0..300 {
                cx.executor().advance_clock(crate::state::WATCH);
                cx.run_until_parked();
                if k.read_with(cx, |k, _| ok(k)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("the window never showed {what} by itself");
        };
        let stands = |k: &Kernel| k.project.as_ref().is_some_and(|p| p.size.old.is_none());

        time(SystemTime::now() + Duration::from_secs(60));
        ticks(&k, cx, "that the source is newer", &|k| stands(k) && words(k) == ["Not checked"; 5]);
        assert!(drawn(cx, "size-doubt") && !drawn(cx, "gate PASS: symbol *IWDG* present"));

        time(was);
        ticks(&k, cx, "the PASS again", &|k| stands(k) && words(k).contains(&"PASS"));
        assert!(!drawn(cx, "size-doubt"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Build with two presets and no choice asks, and starts nothing. The answer is then the build, and in a folder that nobody
    /// trusted that one still waits.
    #[gpui::test]
    fn build_asks_for_the_preset_once_and_waits_for_trust(cx: &mut TestAppContext) {
        let dir = cubemx("presets-ask");
        let (k, cx) = open_untrusted(cx, &dir);
        wait(&k, cx, "the tasks", |k| k.first_of(TaskGroup::Build).is_some());
        let terms = |k: &Kernel| k.project.as_ref().map(|p| p.terms.len());
        let before = k.read_with(cx, |k, _| terms(k));
        let said = |k: &Kernel| k.notice.as_ref().map(|n| n.text.clone()).unwrap_or_default();
        k.update_in(cx, |k, w, cx| k.run_group(TaskGroup::Build, w, cx));
        cx.run_until_parked();
        assert_eq!(k.read_with(cx, |k, _| said(k)), super::ASK);
        click(cx, "preset Release");
        assert_eq!(k.read_with(cx, |k, _| said(k)), kernel::trust::ASK);
        k.read_with(cx, |k, _| {
            assert_eq!(terms(k), before, "something was started");
            let ix = k.first_of(TaskGroup::Build).unwrap();
            assert_eq!(k.tasks()[ix].name, "cmake: build Release", "Build now means the chosen preset");
        });
        // It is kept: the next look at this project has it.
        assert_eq!(kernel::cmake_build::look(&dir).unwrap().chosen.as_deref(), Some("Release"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

//! Where the flash and RAM went: a part of a board project's overview. It reads the last build after each upload and
//! each task that ends, and compares it with the build before. What is not counted is said under it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use gpui::{AnyElement, Context, Div, FontWeight, Role, SharedString, div, prelude::*, px, relative};
use kernel::budget::{self, Row};
use kernel::cmake_build::{self, Look};
use kernel::gate;
use kernel::stack_budget;
use kernel::size::{Grew, Size, Stands, build_before, build_name, bytes, change, grew, region_line, short_file, since_rows};
use kernel::upload;
use quarter_kit::{c, icon, inputs, small_title};
use quarter_shell::theme::Theme;

use crate::crashes::{Watched, shut};
use crate::cwork::Rounds;
use crate::state::{Kernel, Project};

#[derive(Default)]
pub struct Sizes {
    pub now: Option<Arc<Size>>,
    /// The build before, and what grew since.
    pub grew: Option<Grew>,
    /// The build before the one shown, for the lines of the budget that say `grow`.
    pub before: Option<Arc<Size>>,
    /// size-budget.txt held against the build shown: None when the project has no such file, else its rows (worst first) or
    /// what is wrong with it.
    pub budget: Option<Result<Vec<Row>, String>>,
    /// release-gate.txt held against the ELF of the build shown: None when the project has no such file.
    pub gate: Option<Result<Vec<gate::Row>, String>>,
    /// Which commit the build names, in one sentence. None without a gate, and when it is a row of the gate already.
    pub commit: Option<String>,
    /// stack-budget.txt held against the call graph beside the build shown: None when the project has no such file.
    pub stack: Option<Result<Vec<stack_budget::Row>, String>>,
    pub error: Option<String>,
    /// For a project with CMake presets: which one is chosen, and what there is to ask.
    pub presets: Option<Look>,
    /// Why the ELF shown may not be the build that is wanted: its budgets and its gate are then Not checked.
    pub doubt: Option<String>,
    /// The person wants to change the preset.
    pub asking: bool,
    /// What to start when the preset is chosen.
    pub after: Option<quarter_compat::TaskGroup>,
    /// The files that the card was read from, as they were just before the read.
    files: Option<Watched>,
    /// The ELF among them. It stays known when it is gone, so that it is seen when it comes back.
    elf: Option<PathBuf>,
    /// Which of the files changed since. Until they are read again no PASS and no FAIL is shown.
    pub old: Option<String>,
    reading: bool,
    /// Something changed while it was read, so it is read once more.
    again: bool,
    /// The ELF that was read, and what its answers rest on besides the files above.
    stands: Option<(PathBuf, Stands)>,
    /// How often the build was read: a look at what one read rests on says nothing of the next.
    turn: usize,
    rounds: Rounds,
    /// Somebody saved while the build was read, so the look comes right after it.
    asked: bool,
}

impl Sizes {
    /// Forgets the build shown, as when a different preset is chosen.
    pub fn clear(&mut self) {
        (self.now, self.grew, self.before, self.budget) = (None, None, None, None);
        (self.gate, self.commit, self.stack, self.error, self.doubt) = (None, None, None, None, None);
        (self.old, self.stands) = (None, None);
    }

    /// Looks at the files behind the card. From the first change on the answers count as old, until new ones are there.
    fn look(&mut self, now: bool) -> inputs::Look {
        let Some(w) = &mut self.files else { return inputs::Look::Same };
        let l = w.look(now);
        if let inputs::Look::Moving(v) | inputs::Look::Settled(v) = &l
            && (self.old.is_none() || !v.is_empty())
        {
            self.old = Some(if v.is_empty() { "A file that could not be opened is read again.".into() } else { inputs::say(v) });
        }
        l
    }
}

impl Kernel {
    /// Looks whether the ELF, its map, the gate and the budgets are still what the card was read from, and reads them again once
    /// nobody writes them any more. The clock calls it with `now` false.
    pub fn look_at_size(&mut self, now: bool, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        match p.size.look(now) {
            inputs::Look::Same => return,
            inputs::Look::Moving(_) => {}
            inputs::Look::Settled(_) => self.read_size(cx),
        }
        cx.notify();
    }

    /// Looks whether the sources and the checked-out commit still are what the answers of the card rest on. When they are not,
    /// no PASS stays, and the build is read again. `now` is for a save and for the window that comes back.
    pub fn look_at_build(&mut self, now: bool, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        if p.size.reading {
            p.size.asked |= now;
            return;
        }
        let Some((elf, was)) = p.size.stands.clone() else { return };
        if !p.size.rounds.begins(now, Instant::now()) {
            return;
        }
        let (root, same, turn) = (p.root.clone(), p.root.clone(), p.size.turn);
        let work = cx.background_spawn(async move {
            let begun = Instant::now();
            (was.since(&Stands::of(&root, &elf)), begun.elapsed())
        });
        cx.spawn(async move |this, cx| {
            let (why, took) = work.await;
            this.update(cx, |k, cx| {
                let away = k.away;
                let Some(p) = k.project.as_mut().filter(|p| p.root == same) else { return };
                let more = p.size.rounds.ended(took, away, Instant::now());
                if p.size.reading {
                    // The read that began meanwhile sees the change itself, unless it came after its beginning.
                    p.size.asked |= more;
                    return;
                }
                match why.filter(|_| p.size.turn == turn && p.size.stands.is_some()) {
                    Some(why) => {
                        p.size.old = Some(why);
                        k.read_size(cx);
                        cx.notify();
                    }
                    None if more => k.look_at_build(true, cx),
                    None => {}
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reads the project's last build in the background, when it is a board's project or one with CMake presets.
    pub fn read_size(&mut self, cx: &mut Context<Self>) {
        self.find_own(cx);
        let picked = self.pio_env();
        let Some(p) = &mut self.project else { return };
        let Some(setup) = &p.setup else { return };
        let tool = upload::tool(&setup.tasks);
        if tool.is_none() && !quarter_compat::presets::FILES.iter().any(|f| p.root.join(f).is_file()) {
            p.size.presets = None;
            return;
        }
        if p.size.reading {
            p.size.again = true;
            return;
        }
        p.size.reading = true;
        let (root, same, last) = (p.root.clone(), p.root.clone(), p.size.elf.clone());
        // The gate reads and hashes the whole ELF, so it is done here and not on the thread of the window.
        let work = cx.background_spawn(async move {
            let look = if tool.is_none() { cmake_build::look(&root) } else { None };
            let last_built = match tool {
                // The program of the picked PlatformIO environment, and of no other.
                Some(tool) => match &picked {
                    Some(env) => Some(root.join(".pio/build").join(env).join("firmware.elf")).filter(|f| f.is_file()),
                    None => kernel::monitor::elf_of(tool, &root),
                },
                None => look.as_ref().and_then(|l| l.elf.clone()),
            };
            // Before the read, so that a change while they are read is seen.
            let watched = last_built.clone().or(last);
            let behind = kernel::size::behind(&root, watched.as_deref());
            let mut files = Watched::all(&behind);
            files.shut = shut(&behind);
            let stands = last_built.as_ref().map(|elf| (elf.clone(), Stands::of(&root, elf)));
            let read = match (tool, &last_built) {
                (Some(tool), Some(elf)) => Some(kernel::size::read_build(tool, elf)),
                (Some(_), None) => Some(Err(kernel::size::NO_BUILD.to_string())),
                (None, elf) => elf.as_deref().map(kernel::size::of_elf),
            };
            let elf = read.as_ref().and_then(|r| r.as_ref().ok()).map(|s| s.elf.clone());
            let held = elf.as_deref().and_then(|e| gate::held(&root, e));
            let stack = elf.as_deref().and_then(|e| stack_budget::of_project(&root, e));
            let doubt = elf.as_deref().and_then(|e| cmake_build::doubt(&root, e));
            files.shut.extend(shut(&behind));
            (look, read, held, stack, doubt, files, watched, stands)
        });
        cx.spawn(async move |this, cx| {
            let (look, read, held, stacked, doubt, files, watched, stands) = work.await;
            this.update(cx, |k, cx| {
                let Some(p) = k.project.as_mut().filter(|p| p.root == same) else { return };
                p.size.reading = false;
                // What was read may be of the preset before, or of the build before.
                if std::mem::take(&mut p.size.again) {
                    return k.read_size(cx);
                }
                (p.size.files, p.size.elf, p.size.old) = (Some(files), watched, None);
                if let Some(l) = &look {
                    p.servers.use_database(l.database.clone());
                }
                p.size.presets = look;
                match read {
                    // The card says why there is no build to read.
                    None => p.size.clear(),
                    Some(Ok(s)) => {
                        // Another build of the same ELF than the one shown: that one becomes the build before.
                        p.size.before = build_before(p.size.now.as_ref(), p.size.before.as_ref(), &s);
                        p.size.grew = p.size.before.as_ref().map(|old| grew(old, &s));
                        p.size.budget = budget::of_project(&p.root, &s, p.size.before.as_deref());
                        p.size.commit = held.as_ref().and_then(|h| h.as_ref().ok()).filter(|(_, b)| !matches!(b, gate::Built::Different(..))).map(|(_, b)| b.words());
                        p.size.gate = held.map(|h| h.map(|(rows, _)| rows));
                        p.size.stack = stacked;
                        if let Some(why) = &doubt {
                            if let Some(Ok(rows)) = &mut p.size.budget {
                                rows.iter_mut().for_each(|r| (r.verdict, r.note) = (gate::not_checked(r.verdict.clone(), why), why.clone()));
                            }
                            if let Some(Ok(rows)) = &mut p.size.stack {
                                rows.iter_mut().for_each(|r| (r.verdict, r.note) = (gate::not_checked(r.verdict.clone(), why), why.clone()));
                            }
                        }
                        p.size.doubt = doubt;
                        p.size.now = Some(Arc::new(s));
                        p.size.error = None;
                    }
                    Some(Err(e)) => p.size.error = Some(e),
                }
                (p.size.stands, p.size.turn) = (stands, p.size.turn + 1);
                let asked = std::mem::take(&mut p.size.asked);
                cx.notify();
                // What changed while it was read is no answer about the files of now.
                k.look_at_size(false, cx);
                k.look_at_build(asked, cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn size_card(&self, p: &Project, cx: &Context<Self>) -> Option<AnyElement> {
        let t = &self.theme;
        let look = p.size.presets.as_ref();
        if upload::tool(self.tasks()).is_none() && look.is_none() {
            return None;
        }
        let preset = look.map(|l| self.preset_part(p, l, cx));
        let head = |beside: String| {
            div().flex().items_center().justify_between().gap_2().h(px(30.)).px_3().bg(c(t.surface_sunken))
                .child(div().flex().items_center().gap_2().child(icon("cpu", 14., c(t.ink_3))).child(small_title(t, "Where the flash and RAM went".to_string())))
                .child(div().min_w_0().truncate().text_size(px(11.)).text_color(c(t.ink_3)).child(beside))
        };
        let Some(s) = p.size.now.as_ref() else {
            let said = p.size.error.clone().or_else(|| look.and_then(|l| l.why.clone())).unwrap_or_else(|| "Reading the last build…".into());
            return Some(div().flex().flex_col().flex_none().rounded_lg().overflow_hidden().child(head(String::new())).child(div().flex().flex_col().gap_3().px_4().py_3().text_color(c(t.ink_2)).children(preset).child(said)).into_any_element());
        };
        let elf = build_name(&s.elf);
        let bars = region_bars(t, s);
        let since = p.size.grew.as_ref().map(|g| since_part(t, g));
        // The last read failed: what is shown is an earlier build, and its PASS and FAIL say nothing of the one now.
        let earlier = p.size.error.as_ref().map(|e| {
            let words = format!("What is below is from an earlier build. Its budget, stack and release gate checks are not shown. The last build could not be read: {e}");
            div().px_4().py_2().rounded_md().bg(c(t.removed_bg)).text_color(c(t.removed_ink)).debug_selector(|| "size-earlier".into()).child(words)
        });
        // The files changed and are not read again yet: the PASS and FAIL of before are not about them.
        let old = p.size.old.as_ref().filter(|_| earlier.is_none()).map(|why| {
            let words = format!("Not checked: {why} What is below is from before. Kernel reads the files again as soon as they are no longer being written.");
            div().px_4().py_2().rounded_md().bg(c(t.changed_bg)).text_color(c(t.changed_ink)).debug_selector(|| "size-old".into()).child(words)
        });
        let stands = earlier.is_none() && old.is_none();
        let checks = stands.then(|| [budget_part(t, &p.size.budget), stack_part(t, &p.size.stack), gate_part(t, &p.size.gate)]);
        let compared = match &p.size.doubt {
            _ if !stands => None,
            Some(why) => Some(div().px_4().py_2().rounded_md().bg(c(t.changed_bg)).text_color(c(t.changed_ink)).debug_selector(|| "size-doubt".into()).child(format!("Not checked: {why}"))),
            None => look.map(|_| div().px_4().text_size(px(11.5)).text_color(c(t.ink_3)).debug_selector(|| "size-compared".into()).child(cmake_build::COMPARED)),
        };
        let commit = stands.then(|| p.size.commit.clone()).flatten().map(|w| div().px_4().text_size(px(11.5)).text_color(c(t.ink_3)).debug_selector(|| "gate-commit".into()).child(w));
        let files: Vec<(String, u64)> = s.files.as_ref().map(|f| f.files.iter().take(6).map(|x| (short_file(&x.name), x.bytes.flash + x.bytes.ram)).collect()).unwrap_or_default();
        let stacks: Vec<(String, u64)> = s.stacks.as_ref().map(|st| st.frames.iter().take(6).map(|f| (f.function.clone(), f.bytes)).collect()).unwrap_or_default();
        let lists = div().flex().flex_wrap().gap_4()
            .child(list(t, "Largest in flash", &s.in_flash))
            .child(list(t, "Largest in RAM", &s.in_ram))
            .when(!files.is_empty(), |d| d.child(list(t, "By source file", &files)))
            .when(!stacks.is_empty(), |d| d.child(list(t, "Stack per function", &stacks)));
        let not = div().flex().flex_col().gap_0p5().text_size(px(11.5)).text_color(c(t.ink_3))
            .child(div().font_weight(FontWeight::MEDIUM).child("Not counted"))
            .children(s.not_counted.iter().map(|w| div().child(w.clone())));
        Some(
            div().id("size").role(Role::Region).aria_label(SharedString::from("Where the flash and RAM went")).flex().flex_col().flex_none().rounded_lg().overflow_hidden()
                .child(head(format!("{elf}: text {} B, data {} B, bss {} B", s.berkeley.text, s.berkeley.data, s.berkeley.bss)))
                .child(div().flex().flex_col().gap_3().px_4().py_3().children(preset).children(earlier).children(old).children(compared).children(bars).children(since).children(checks.into_iter().flatten()).children(commit).child(lists).child(not))
                .into_any_element(),
        )
    }
}

/// One bar for each memory of the chip, or the two totals when no map names them.
pub(crate) fn region_bars(t: &Theme, s: &Size) -> Vec<AnyElement> {
    if s.regions.is_empty() {
        vec![total_row(t, "Flash", s.total.flash), total_row(t, "RAM", s.total.ram)]
    } else {
        s.regions.iter().map(|r| bar(t, &r.region.name, r.reach, r.region.length, r.over)).collect()
    }
}

/// "Since the build before": the totals, then what grew in each memory and by file.
pub(crate) fn since_part(t: &Theme, g: &Grew) -> Div {
    let sign = |n: i128| if n > 0 { t.removed_ink } else if n < 0 { t.added_ink } else { t.ink_2 };
    div().flex().flex_col().gap_1().px_4().py_2().rounded_md().bg(c(t.surface))
        .child(div().flex().items_center().gap_3()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Since the build before"))
            .child(div().text_color(c(sign(g.flash))).child(format!("{} flash", change(g.flash))))
            .child(div().text_color(c(sign(g.ram))).child(format!("{} RAM", change(g.ram)))))
        .children(since_rows(g).into_iter().map(|(n, d, v)| div().flex().gap_3().text_size(px(12.)).child(div().flex_1().min_w_0().truncate().font_family(t.font_mono).child(n)).child(div().flex_none().text_color(c(sign(v))).child(d))))
        .children(g.notes.iter().map(|n| div().text_size(px(11.5)).text_color(c(t.ink_3)).child(n.clone())))
}

fn bar(t: &Theme, name: &str, used: u64, of: u64, over: u64) -> AnyElement {
    let share = if of == 0 { 0. } else { (used as f32 / of as f32).min(1.) };
    let ink = if over > 0 { t.removed_ink } else if share > 0.9 { t.changed_ink } else { t.action };
    div().flex().items_center().gap_3()
        .child(div().flex_none().w(px(70.)).font_weight(FontWeight::MEDIUM).child(name.to_string()))
        .child(div().flex_1().h(px(8.)).rounded_full().bg(c(t.line)).child(div().h_full().w(relative(share.max(0.004))).rounded_full().bg(c(ink))))
        .child(div().flex_none().w(px(250.)).text_size(px(12.)).text_color(c(if over > 0 { t.removed_ink } else { t.ink_2 })).child(region_line(used, of, over)))
        .into_any_element()
}

fn total_row(t: &Theme, name: &str, used: u64) -> AnyElement {
    div().flex().items_center().gap_3()
        .child(div().flex_none().w(px(70.)).font_weight(FontWeight::MEDIUM).child(name.to_string()))
        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(bytes(used)))
        .child(div().text_size(px(12.)).text_color(c(t.ink_3)).child("used; the chip's size is not known"))
        .into_any_element()
}

fn list(t: &Theme, title: &str, rows: &[(String, u64)]) -> Div {
    div().flex().flex_col().gap_0p5().w(px(260.))
        .child(div().pb_1().text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(c(t.ink_3)).child(title.to_string()))
        .children(rows.iter().take(6).map(|(n, b)| div().flex().gap_2().text_size(px(12.)).child(div().flex_1().min_w_0().truncate().font_family(t.font_mono).child(n.clone())).child(div().flex_none().text_color(c(t.ink_2)).child(bytes(*b)))))
        .when(rows.is_empty(), |d| d.child(div().text_size(px(12.)).text_color(c(t.ink_3)).child("None")))
}

/// The budget: one row for each line of size-budget.txt, the worst margin first. Without the file, one line says how to add it.
fn budget_part(t: &Theme, budget: &Option<Result<Vec<Row>, String>>) -> AnyElement {
    let part = || div().flex().flex_col().gap_1().px_4().py_2().rounded_md().bg(c(t.surface)).child(div().font_weight(FontWeight::SEMIBOLD).child("Budget"));
    match budget {
        None => part().child(div().text_size(px(12.)).text_color(c(t.ink_3)).child(budget::HOW)).into_any_element(),
        Some(Err(e)) => part()
            .child(div().text_size(px(12.)).text_color(c(t.removed_ink)).child("size-budget.txt cannot be used, so nothing was checked:"))
            .children(e.lines().map(|l| div().text_size(px(12.)).font_family(t.font_mono).child(l.to_string())))
            .into_any_element(),
        Some(Ok(rows)) => part()
            .children(rows.iter().map(|r| {
                let ink = match r.word() { "PASS" => t.added_ink, "FAIL" => t.removed_ink, _ => t.changed_ink };
                let detail = if r.verdict.found.is_empty() { r.note.clone() } else { format!("{}: {}", r.verdict.found, r.note) };
                div().flex().gap_3().text_size(px(12.))
                    .child(div().flex_none().w(px(84.)).font_weight(FontWeight::MEDIUM).text_color(c(ink)).child(r.word()))
                    .child(div().flex_none().w(px(200.)).truncate().font_family(t.font_mono).child(r.rule.text.clone()))
                    .child(div().flex_1().min_w_0().text_color(c(t.ink_2)).child(detail))
            }))
            .child(div().text_size(px(11.5)).text_color(c(t.ink_3)).child(format!("size-budget.txt, read with the last build. {}.", budget::UNITS)))
            .into_any_element(),
    }
}

/// What the part says for each task: the word, the task, and what was found with its margin and its worst chain.
pub(crate) fn stack_lines(rows: &[stack_budget::Row]) -> Vec<(&'static str, String, String)> {
    rows.iter().map(|r| {
        let detail = if r.verdict.found.is_empty() { r.note.clone() } else { format!("{}: {}.{}", r.verdict.found, r.note, r.tail()) };
        (r.word(), r.rule.task.clone(), detail)
    }).collect()
}

/// The stack of each task against its limit, the worst margin first. Without the file, one line says how to add it.
pub(crate) fn stack_part(t: &Theme, stack: &Option<Result<Vec<stack_budget::Row>, String>>) -> AnyElement {
    let part = || div().flex().flex_col().gap_1().px_4().py_2().rounded_md().bg(c(t.surface)).child(div().font_weight(FontWeight::SEMIBOLD).child("Stack per task"));
    match stack {
        None => part().child(div().text_size(px(12.)).text_color(c(t.ink_3)).child(stack_budget::HOW)).into_any_element(),
        Some(Err(e)) => part()
            .child(div().text_size(px(12.)).text_color(c(t.removed_ink)).child("stack-budget.txt cannot be used, so nothing was checked:"))
            .children(e.lines().map(|l| div().text_size(px(12.)).font_family(t.font_mono).child(l.to_string())))
            .into_any_element(),
        Some(Ok(rows)) => part()
            .children(stack_lines(rows).into_iter().map(|(word, task, detail)| {
                let ink = match word { "PASS" => t.added_ink, "FAIL" => t.removed_ink, _ => t.changed_ink };
                div().flex().gap_3().text_size(px(12.))
                    .child(div().flex_none().w(px(84.)).font_weight(FontWeight::MEDIUM).text_color(c(ink)).child(word))
                    .child(div().flex_none().w(px(140.)).truncate().font_family(t.font_mono).child(task))
                    .child(div().flex_1().min_w_0().text_color(c(t.ink_2)).child(detail))
            }))
            .child(div().text_size(px(11.5)).text_color(c(t.ink_3)).child("stack-budget.txt, with the call graph (.ci files) beside the build. A call through a pointer, recursion or a function with no figure is said, not passed. The exception frame of an interrupt is counted in a task when the budget has an isr line."))
            .into_any_element(),
    }
}

/// What the part says for each line of the gate: the word, the rule as written, and what was found with the reason.
pub(crate) fn gate_lines(rows: &[gate::Row]) -> Vec<(&'static str, String, String)> {
    rows.iter().map(|r| {
        let detail = if r.verdict.found.is_empty() { r.note.clone() } else { format!("{}: {}", r.verdict.found, r.note) };
        (r.word(), r.rule.text.clone(), detail)
    }).collect()
}

/// The release gate: one row for each line of release-gate.txt, what failed first. Without the file, one line says how to add it.
fn gate_part(t: &Theme, gate: &Option<Result<Vec<gate::Row>, String>>) -> AnyElement {
    let part = || div().flex().flex_col().gap_1().px_4().py_2().rounded_md().bg(c(t.surface)).child(div().font_weight(FontWeight::SEMIBOLD).child("Release gate"));
    match gate {
        None => part().child(div().text_size(px(12.)).text_color(c(t.ink_3)).child(gate::HOW)).into_any_element(),
        Some(Err(e)) => part()
            .child(div().text_size(px(12.)).text_color(c(t.removed_ink)).child("release-gate.txt cannot be used, so nothing was checked:"))
            .children(e.lines().map(|l| div().text_size(px(12.)).font_family(t.font_mono).child(l.to_string())))
            .into_any_element(),
        Some(Ok(rows)) => part()
            .children(gate_lines(rows).into_iter().map(|(word, rule, detail)| {
                let ink = match word { "PASS" => t.added_ink, "FAIL" => t.removed_ink, _ => t.changed_ink };
                let seen_as = format!("gate {word}: {rule}");
                div().flex().gap_3().text_size(px(12.)).debug_selector(move || seen_as.clone())
                    .child(div().flex_none().w(px(84.)).font_weight(FontWeight::MEDIUM).text_color(c(ink)).child(word))
                    .child(div().flex_none().w(px(240.)).truncate().font_family(t.font_mono).child(rule))
                    .child(div().flex_1().min_w_0().text_color(c(t.ink_2)).child(detail))
            }))
            .child(div().text_size(px(11.5)).text_color(c(t.ink_3)).child("release-gate.txt, read with the last build. A name cannot be checked in a stripped ELF, and that is said, not passed."))
            .into_any_element(),
    }
}

#[cfg(test)]
mod window_tests {
    use std::path::{Path, PathBuf};

    use gpui::{Context, IntoElement, Render, Window, div, prelude::*};
    use kernel::size::{Size, grew, read_files};
    use kernel::stack_budget::{self, Graph};
    use quarter_shell::theme::{Mode, Theme};

    fn data(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data").join(name)
    }

    fn build(v: &str) -> Size {
        read_files(&data(&format!("gnu-i386-{v}.elf")), Some(&data(&format!("gnu-i386-{v}.map"))), None, "").unwrap()
    }

    /// The two parts of the Size page that show the memories, drawn by the same functions the page uses.
    struct Page {
        t: Theme,
        now: Size,
        g: Option<kernel::size::Grew>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().flex_col().children(super::region_bars(&self.t, &self.now)).children(self.g.as_ref().map(|g| super::since_part(&self.t, g)))
        }
    }

    /// Rows 64 and 65. A window is opened on a real build and on the one after it, and drawn: the memories and the growth
    /// are what `ld` and `size` said, and the page says them in these words.
    #[gpui::test]
    fn the_window_draws_each_memory_and_what_grew(cx: &mut gpui::TestAppContext) {
        let (before, now) = (build("v1"), build("v2"));
        let g = grew(&before, &now);
        // What the page says, from the same functions that draw it.
        let said: Vec<String> = now.regions.iter().map(|r| format!("{} {}", r.region.name, kernel::size::region_line(r.reach, r.region.length, r.over))).collect();
        assert_eq!(said, ["FLASH 475 B of 64.0 KB (0.7%)", "RAM 1.5 KB of 8.0 KB (18.8%)"]);
        let rows: Vec<(String, String)> = kernel::size::since_rows(&g).into_iter().take(2).map(|r| (r.0, r.1)).collect();
        assert_eq!(rows, [("FLASH".to_string(), "-32 B".to_string()), ("RAM".to_string(), "+192 B".to_string())]);
        // One bar for each memory of the chip, and the growth part is built from the same build.
        assert_eq!(super::region_bars(&Theme::new(Mode::Light, None), &now).len(), 2, "FLASH and RAM, each with a bar");
        // And it is drawn in a window, twice (the second time as after a new build), without a panic.
        let (page, cx) = cx.add_window_view(|_, _| Page { t: Theme::new(Mode::Light, None), now, g: Some(g) });
        cx.run_until_parked();
        page.update(cx, |p, cx| {
            p.now = build("v1");
            p.g = None;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(page.read_with(cx, |p, _| p.g.is_none() && p.now.regions.len() == 2));
    }

    /// The Stack per task part, drawn by the function the page uses, from rows of the real checker.
    struct StackPage {
        t: Theme,
        rows: Option<Result<Vec<stack_budget::Row>, String>>,
    }

    impl Render for StackPage {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(super::stack_part(&self.t, &self.rows))
        }
    }

    fn rows(budget: &str) -> Vec<stack_budget::Row> {
        let g = Graph::folder(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/tests/stack/build")).unwrap();
        stack_budget::check(&stack_budget::parse(budget).unwrap(), Some(&g))
    }

    /// Row 62. The page is drawn from a budget of three tasks (one over, one that cannot be known, one that fits), once with
    /// no file, once with a file that cannot be read, and once with its rows. The part is built from the same rows.
    #[gpui::test]
    fn the_window_draws_each_task_with_its_margin(cx: &mut gpui::TestAppContext) {
        let rows = rows("task uart entry uart_loop limit 200 B\ntask irq entry SysTick_Handler limit 64 B\ntask rec entry fact limit 1 KiB");
        let said: Vec<(String, String, String)> = rows.iter().map(|r| (r.word().to_string(), r.rule.task.clone(), r.verdict.found.clone())).collect();
        assert_eq!(said, [("FAIL".to_string(), "uart".to_string(), "208 B of 200 B".to_string()), ("Not checked".to_string(), "rec".to_string(), "at least 32 B".to_string()), ("PASS".to_string(), "irq".to_string(), "24 B of 64 B".to_string())]);
        let lines = super::stack_lines(&rows);
        assert_eq!(lines.len(), 3, "one line for each task");
        assert_eq!(lines[0], ("FAIL", "uart".to_string(), "208 B of 200 B: 8 B over. Worst chain: uart_loop > format_line > itoa.".to_string()));
        assert_eq!(lines[2], ("PASS", "irq".to_string(), "24 B of 64 B: 40 B to spare. Worst chain: SysTick_Handler > tick.".to_string()));
        assert_eq!(rows[0].note, "8 B over");
        assert!(rows[1].note.contains("calls itself in a ring"));
        assert_eq!(rows[2].note, "40 B to spare");
        let (page, cx) = cx.add_window_view(|_, _| StackPage { t: Theme::new(Mode::Light, None), rows: Some(Ok(rows)) });
        cx.run_until_parked();
        for next in [None, Some(Err("line 1: 512 has no unit".to_string()))] {
            page.update(cx, |p, cx| {
                p.rows = next;
                cx.notify();
            });
            cx.run_until_parked();
        }
        assert!(page.read_with(cx, |p, _| matches!(p.rows, Some(Err(_)))));
        // Without a file the part says how to add one.
        assert!(stack_budget::HOW.contains("stack-budget.txt") && stack_budget::HOW.contains("-fcallgraph-info=su"));
    }

    /// uart_loop 40 > format_line 120 > itoa 48 = 208 B. The page says which number of a person counts, and which does not.
    #[test]
    fn the_window_names_the_assume_lines() {
        let line = |budget: &str| super::stack_lines(&rows(budget)).remove(0);
        assert_eq!(line("task uart entry uart_loop limit 200 B\nassume itoa 8 B"), ("FAIL", "uart".to_string(), "208 B of 200 B: 8 B over. Worst chain: uart_loop > format_line > itoa. Assume itoa 8 B was not used: the compiler says 48 B.".to_string()));
        assert!(line("task l entry log_it limit 1 KiB\nassume memcpy 80 B").2.ends_with("Assume memcpy 80 B was used."));
    }

    /// The Release gate part, drawn by the function the page uses, from rows of the real checker.
    struct GatePage {
        t: Theme,
        gate: Option<Result<Vec<kernel::gate::Row>, String>>,
    }

    impl Render for GatePage {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(super::gate_part(&self.t, &self.gate))
        }
    }

    fn sample(rel: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel").join(rel)
    }

    fn gate_of(elf: &str, gate: &str) -> Vec<kernel::gate::Row> {
        let img = kernel::gate::Image::open(&sample(elf)).unwrap();
        let rules = kernel::gate::parse(&std::fs::read_to_string(sample(gate)).unwrap()).unwrap();
        kernel::gate::check(&rules, &img)
    }

    /// Rows 121 to 123. The page is drawn from the gate that passes on the real arm-none-eabi-gcc ELF, from the planted
    /// failing gate, from a stripped file, from a gate that cannot be read, and with no gate at all.
    #[gpui::test]
    fn the_window_draws_the_release_gate_as_pass_fail_or_not_checked(cx: &mut gpui::TestAppContext) {
        let ok = gate_of("crash-sample/gcc-thermometer.elf", "crash-sample/release-gate.txt");
        let words = |rows: &[kernel::gate::Row]| gate_words(rows);
        assert!(!ok.is_empty() && words(&ok).iter().all(|w| *w == "PASS"), "{:?}", super::gate_lines(&ok));
        let bad = gate_of("crash-sample/gcc-thermometer.elf", "crash-sample/release-gate-planted.txt");
        let lines = super::gate_lines(&bad);
        assert_eq!(lines[0].0, "FAIL", "what failed comes first: {lines:?}");
        assert!(lines.iter().any(|l| l.0 == "FAIL" && l.1 == "symbol read_sensor absent" && l.2.contains("read_sensor")), "{lines:?}");
        let stripped = {
            let img = kernel::gate::Image::open(&sample("tests/crash/stripped.elf")).unwrap();
            kernel::gate::check(&kernel::gate::parse("symbol Reset_Handler present\nsymbol *test_key* absent").unwrap(), &img)
        };
        assert!(words(&stripped).iter().all(|w| *w == "Not checked"), "{:?}", super::gate_lines(&stripped));
        let (page, cx) = cx.add_window_view(|_, _| GatePage { t: Theme::new(Mode::Light, None), gate: Some(Ok(ok)) });
        cx.run_until_parked();
        for next in [Some(Ok(bad)), Some(Ok(stripped)), Some(Err("release-gate.txt cannot be read: permission denied".to_string())), None] {
            page.update(cx, |p, cx| {
                p.gate = next;
                cx.notify();
            });
            cx.run_until_parked();
        }
        assert!(page.read_with(cx, |p, _| p.gate.is_none()));
        // Without a file the part says how to add one.
        assert!(kernel::gate::HOW.contains("release-gate.txt"));
    }

    fn gate_words(rows: &[kernel::gate::Row]) -> Vec<&'static str> {
        rows.iter().map(|r| r.word()).collect()
    }
}

/// Row 121 in the window: a board's project with a built ELF and a release-gate.txt is opened, and the page shows each line of
/// the gate as the real checker judged the real ELF (made by arm-none-eabi-gcc 14.2.1, crash-sample/release-make.sh).
#[cfg(all(test, unix))]
mod gate_window {
    use std::path::{Path, PathBuf};

    use gpui::TestAppContext;

    use crate::filejobs::hands::*;

    const RULES: &str = "section .debug_info absent\nstring \"DEBUG BUILD\" absent\nsymbol *test_key* absent\nsymbol *IWDG* present\nreadout-protection enabled\n";

    /// A PlatformIO project whose last build is the given ELF.
    fn board(tag: &str, elf: &str) -> PathBuf {
        let dir = project(tag);
        std::fs::write(dir.join("platformio.ini"), "[env:board]\nplatform = ststm32\nboard = nucleo_f401re\nframework = stm32cube\n").unwrap();
        std::fs::create_dir_all(dir.join(".pio/build/board")).unwrap();
        std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/crash-sample").join(elf), dir.join(".pio/build/board/firmware.elf")).unwrap();
        std::fs::write(dir.join("release-gate.txt"), RULES).unwrap();
        dir
    }

    fn lines(k: &gpui::Entity<crate::state::Kernel>, cx: &mut gpui::VisualTestContext) -> Option<Vec<(&'static str, String)>> {
        k.read_with(cx, |k, _| match k.project.as_ref()?.size.gate.as_ref()? {
            Ok(rows) => Some(super::gate_lines(rows).into_iter().map(|l| (l.0, l.1)).collect()),
            Err(e) => panic!("the gate could not be used: {e}"),
        })
    }

    fn wait_for_the_gate(k: &gpui::Entity<crate::state::Kernel>, cx: &mut gpui::VisualTestContext) -> Vec<(&'static str, String)> {
        cx.executor().allow_parking();
        for _ in 0..300 {
            cx.run_until_parked();
            if let Some(l) = lines(k, cx) {
                return l;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the window never showed the gate");
    }

    #[gpui::test]
    fn the_page_shows_the_release_build_holding_every_check_it_can_judge(cx: &mut TestAppContext) {
        let dir = board("gate-good", "release-good.elf");
        let (k, cx) = open(cx, &dir);
        let l = wait_for_the_gate(&k, cx);
        let words: Vec<&str> = l.iter().map(|x| x.0).collect();
        // By hand: four rules that the release build holds, and the readout line, which an ELF cannot judge.
        assert_eq!(words, ["Not checked", "PASS", "PASS", "PASS", "PASS"], "{l:?}");
        assert_eq!(l[0].1, "readout-protection enabled");
        assert!(drawn(cx, "gate PASS: symbol *IWDG* present") && drawn(cx, "gate Not checked: readout-protection enabled"), "the page draws the lines");
        // This firmware names no commit of the folder, and the page says that it is not known.
        assert!(drawn(cx, "gate-commit"), "the page does not say which commit");
        let commit = k.read_with(cx, |k, _| k.project.as_ref().and_then(|p| p.size.commit.clone())).unwrap_or_default();
        assert!(commit.starts_with("Commit: not known which one the build was made from."), "{commit}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[gpui::test]
    fn the_page_shows_the_debug_build_failing_each_check_first(cx: &mut TestAppContext) {
        let dir = board("gate-debug", "release-debug.elf");
        let (k, cx) = open(cx, &dir);
        let l = wait_for_the_gate(&k, cx);
        let words: Vec<&str> = l.iter().map(|x| x.0).collect();
        assert_eq!(words, ["FAIL", "FAIL", "FAIL", "FAIL", "Not checked"], "what failed comes first: {l:?}");
        for rule in ["section .debug_info absent", "string \"DEBUG BUILD\" absent", "symbol *test_key* absent", "symbol *IWDG* present"] {
            assert!(l.iter().any(|x| x.0 == "FAIL" && x.1 == rule), "{rule} did not fail: {l:?}");
            assert!(drawn(cx, &format!("gate FAIL: {rule}")), "the page does not draw {rule}");
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn tick(cx: &mut gpui::VisualTestContext) {
        cx.executor().advance_clock(crate::state::WATCH);
        cx.run_until_parked();
    }

    /// Ticks of the clock, until the gate has these words and stands.
    fn wait_for_words(k: &gpui::Entity<crate::state::Kernel>, cx: &mut gpui::VisualTestContext, want: &[&str]) {
        cx.executor().allow_parking();
        let mut last = vec![];
        for _ in 0..100 {
            tick(cx);
            last = lines(k, cx).unwrap_or_default().iter().map(|l| l.0).collect();
            if last == want && k.read_with(cx, |k, _| k.project.as_ref().is_some_and(|p| p.size.old.is_none())) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("the gate never said {want:?}: {last:?}");
    }

    /// Another program writes the gate, and then another build writes the ELF. Kernel is left alone: the PASS goes at the first
    /// look, and the card has the answer about the new files after that.
    #[gpui::test]
    fn the_card_answers_again_by_itself_when_the_gate_or_the_elf_changes(cx: &mut TestAppContext) {
        let dir = board("gate-watched", "release-good.elf");
        let elf = dir.join(".pio/build/board/firmware.elf");
        let (k, cx) = open(cx, &dir);
        wait_for_the_gate(&k, cx);
        tick(cx);
        assert!(drawn(cx, "gate PASS: symbol *IWDG* present") && !drawn(cx, "size-old"), "nothing changed, so the answer stays");

        // By hand: the image has IWDG, so a rule that forbids it fails.
        std::fs::write(dir.join("release-gate.txt"), "symbol *IWDG* absent\n").unwrap();
        tick(cx);
        assert!(!drawn(cx, "gate PASS: symbol *IWDG* present"), "the PASS of the gate of before is still shown");
        assert!(drawn(cx, "size-old"), "the card does not say that the gate changed");
        wait_for_words(&k, cx, &["FAIL"]);
        assert!(drawn(cx, "gate FAIL: symbol *IWDG* absent") && !drawn(cx, "size-old"));

        // The debug build has no IWDG.
        std::fs::write(&elf, std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/crash-sample/release-debug.elf")).unwrap()).unwrap();
        wait_for_words(&k, cx, &["PASS"]);

        // Away and back: it is seen although the last read had no ELF.
        std::fs::remove_file(&elf).unwrap();
        tick(cx);
        assert!(!drawn(cx, "gate PASS: symbol *IWDG* absent"), "a PASS of an ELF that is gone");
        let failed = |cx: &mut gpui::VisualTestContext| k.read_with(cx, |k, _| k.project.as_ref().is_some_and(|p| p.size.error.is_some()));
        for _ in 0..100 {
            if failed(cx) {
                break;
            }
            tick(cx);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(failed(cx), "there is no build");
        std::fs::write(&elf, std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/crash-sample/release-good.elf")).unwrap()).unwrap();
        wait_for_words(&k, cx, &["FAIL"]);
        assert!(!failed(cx));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The gate says of which commit the build is. A commit made in a terminal beside Kernel makes that answer an old one, so
    /// the build is read again. While nothing changes it is not.
    #[gpui::test]
    fn a_commit_made_beside_kernel_makes_the_gate_answer_again(cx: &mut TestAppContext) {
        let dir = board("gate-commit", "release-good.elf");
        let run = |args: &[&str]| git(&dir, &[&["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false"][..], args].concat());
        run(&["init", "-q", "-b", "main"]);
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "first"]);
        let (k, cx) = open(cx, &dir);
        wait_for_the_gate(&k, cx);
        let turn = |cx: &mut gpui::VisualTestContext| k.read_with(cx, |k, _| k.project.as_ref().map_or(0, |p| p.size.turn));
        for _ in 0..3 {
            tick(cx);
        }
        let before = turn(cx);
        for _ in 0..3 {
            tick(cx);
        }
        assert_eq!(turn(cx), before, "nothing changed, and the build was read again");
        run(&["commit", "-q", "--allow-empty", "-m", "second"]);
        for _ in 0..300 {
            tick(cx);
            if turn(cx) > before {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(turn(cx) > before, "the gate still answers for the commit of before");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The next link fails and leaves no ELF. The card must not show the earlier build's PASS rows as this build's.
    #[gpui::test]
    fn hunt_a_build_that_cannot_be_read_shows_no_verdict_as_its_own(cx: &mut TestAppContext) {
        let dir = board("hunt-gone-elf", "release-good.elf");
        let (k, cx) = open(cx, &dir);
        wait_for_the_gate(&k, cx);
        assert!(drawn(cx, "gate PASS: symbol *IWDG* present"), "the good build is drawn first");
        std::fs::remove_file(dir.join(".pio/build/board/firmware.elf")).unwrap();
        k.update(cx, |k, cx| k.read_size(cx));
        cx.executor().allow_parking();
        let mut failed = false;
        for _ in 0..300 {
            cx.run_until_parked();
            failed = k.read_with(cx, |k, _| k.project.as_ref().is_some_and(|p| p.size.error.is_some()));
            if failed {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(failed, "the read did not fail without an ELF");
        cx.run_until_parked();
        assert!(!drawn(cx, "gate PASS: symbol *IWDG* present"), "a PASS of the build before is shown as this build's");
        assert!(drawn(cx, "size-earlier"), "the card does not say that it shows an earlier build");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(test)]
mod look_tests {
    use super::*;

    fn place(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kernel-ui-size-look-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sizes(files: &[PathBuf]) -> Sizes {
        Sizes { files: Some(Watched::all(files)), ..Sizes::default() }
    }

    #[test]
    fn a_newer_source_or_another_commit_is_told_and_the_same_is_not() {
        let at = |doubt: Option<&str>, commit: Option<&str>| Stands { doubt: doubt.map(String::from), commit: commit.map(String::from) };
        let was = at(None, Some("abc\n"));
        assert_eq!(was.since(&was.clone()), None);
        // The words of the doubt itself, so that the person reads which source it is.
        assert_eq!(was.since(&at(Some("src/main.c is newer."), Some("abc\n"))).as_deref(), Some("src/main.c is newer."));
        assert_eq!(at(Some("src/main.c is newer."), None).since(&at(None, None)).as_deref(), Some("What spoke against this build is gone."));
        for other in [Some("def\n"), Some("abc\n M src/main.c\n"), None] {
            assert!(was.since(&at(None, other)).is_some_and(|w| w.contains("checked-out commit")), "{other:?}");
        }
    }

    /// The PASS goes at the first look and does not come back when the file is whole: only the new read may show one.
    #[test]
    fn the_checks_are_old_from_the_first_change_until_they_are_made_again() {
        let dir = place("old");
        let (elf, gate) = (dir.join("firmware.elf"), dir.join("release-gate.txt"));
        std::fs::write(&elf, "one").unwrap();
        let mut s = sizes(&[elf.clone(), gate.clone()]);
        assert_eq!((s.look(false), s.old.clone()), (inputs::Look::Same, None));
        std::fs::write(&elf, "half").unwrap();
        assert!(matches!(s.look(false), inputs::Look::Moving(_)));
        assert_eq!(s.old.as_deref(), Some("firmware.elf changed on disk."));
        assert!(matches!(s.look(false), inputs::Look::Settled(_)));
        assert_eq!(s.old.as_deref(), Some("firmware.elf changed on disk."));
        assert_eq!(s.look(false), inputs::Look::Same);
        assert!(s.old.is_some(), "nothing was read yet");
        // A gate that comes to be counts too, and the window that comes back does not wait for a second look.
        let mut s = sizes(&[elf, gate.clone()]);
        std::fs::write(&gate, "build-id present\n").unwrap();
        assert!(matches!(s.look(true), inputs::Look::Settled(_)));
        assert_eq!(s.old.as_deref(), Some("release-gate.txt changed on disk."));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_could_not_be_opened_is_read_again_once_it_can_be() {
        let dir = place("shut");
        let gate = dir.join("release-gate.txt");
        std::fs::write(&gate, "build-id present\n").unwrap();
        let mut s = sizes(std::slice::from_ref(&gate));
        s.files.as_mut().unwrap().shut = vec![gate];
        assert_eq!(s.look(false), inputs::Look::Settled(vec![]));
        assert_eq!(s.old.as_deref(), Some("A file that could not be opened is read again."));
        assert_eq!(s.look(false), inputs::Look::Same);
        // Nothing was read yet, so there is nothing to look at.
        assert_eq!(Sizes::default().look(true), inputs::Look::Same);
        let _ = std::fs::remove_dir_all(dir);
    }
}

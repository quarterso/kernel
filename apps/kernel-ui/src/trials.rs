//! The tests of the project as a list: which passed, which did not and where, and one or all of them again.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use kernel::code_now::{self, Code};
use gpui::{AnyElement, Context, FocusHandle, FontWeight, KeyDownEvent, Role, ScrollHandle, SharedString, Window, div, prelude::*, px, relative};
use quarter_compat::TaskGroup;
use quarter_kit::{Kind, button, c, icon, icon_button};
use quarter_trials::{State, Suite, Trial};

use crate::state::{Kernel, Project};
use crate::workspace::Below;

/// A test: its suite, its group there, and its name. With an empty name it is the group itself.
type Key = (usize, String, String);

/// What a run that ended is said to be, by how many passed, failed and were left out.
fn ended(good: usize, bad: usize, left: usize) -> String {
    let also = if left > 0 { format!(" {left} skipped.") } else { String::new() };
    match (good, bad) {
        (0, 0) if left > 0 => format!("All {left} tests were skipped."),
        (0, 0) => "No tests were found.".into(),
        (_, 0) => format!("{good} tests passed.{also}"),
        _ => format!("{bad} of {} tests failed.{also}", good + bad),
    }
}

/// Stops its run when nobody holds it any more, as when the project is closed.
#[derive(Default)]
struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct Trials {
    pub suites: Vec<Suite>,
    /// Tasks of the project that test something too, and that no suite here covers.
    outside: Vec<String>,
    all: Vec<(usize, Trial)>,
    index: HashMap<Key, usize>,
    /// What could not be run, by its suite.
    broken: BTreeMap<usize, String>,
    /// The suite that runs, and since when.
    now: Option<(usize, Instant)>,
    queue: Vec<(usize, Vec<String>)>,
    cancel: Stop,
    picked: Option<Key>,
    /// Groups that are the other way round than they begin: one with a failure is open, the others are closed.
    turned: HashSet<(usize, String)>,
    /// Tests whose result is from a run before this one, or from before the code changed.
    old: HashSet<Key>,
    /// By suite, the code as it was when the suite last ran, and what is said once it changed.
    code: HashMap<usize, Arc<Code>>,
    changed: BTreeMap<usize, String>,
    focus: Option<FocusHandle>,
    scroll: ScrollHandle,
}

/// What the thread that runs a suite tells: the code that the suite begins with, each test as it ends, and at last all of it,
/// with the code at the end.
enum Heard {
    Begins(Code),
    One(Trial),
    Ended(quarter_trials::Report, Code),
}

fn key(s: usize, t: &Trial) -> Key {
    (s, t.group.clone(), t.name.clone())
}

struct Group {
    suite: usize,
    name: String,
    /// Places in `all`, those that failed first.
    tests: Vec<usize>,
    wrong: usize,
    open: bool,
}

impl Trials {
    /// Of those that ran this time.
    pub fn count(&self, s: State) -> usize {
        self.all.iter().filter(|t| t.1.state == s && !self.old.contains(&key(t.0, &t.1))).count()
    }

    /// Every test that failed when it last ran, this time or before. The badge of the tab keeps them in sight after a
    /// run of one test.
    pub fn standing_failed(&self) -> usize {
        self.all.iter().filter(|t| t.1.state == State::Failed).count()
    }

    /// The suites with a test whose result is not from before.
    fn shown(&self) -> HashSet<usize> {
        self.all.iter().filter(|o| !self.old.contains(&key(o.0, &o.1))).map(|o| o.0).collect()
    }

    /// What the head says when the code changed since a suite ran, and nothing of the suite ran again.
    fn aged(&self) -> Option<&String> {
        let shown = self.shown();
        self.changed.iter().find(|c| self.now.is_none() && !shown.contains(c.0)).map(|c| c.1)
    }

    /// The suites that have a result of now, each with the code it was made from. None while tests run.
    pub fn fresh(&self) -> Vec<(usize, Arc<Code>)> {
        if self.now.is_some() || !self.queue.is_empty() {
            return vec![];
        }
        let shown = self.shown();
        let mut all: Vec<_> = self.code.iter().filter(|c| shown.contains(c.0)).map(|(s, c)| (*s, c.clone())).collect();
        all.sort_by_key(|c| c.0);
        all
    }

    /// The code is no longer what this suite ran with: its results stay to be read, as results from before. Says whether
    /// anything changed. A suite that ran again since the look began keeps what it found.
    pub fn code_changed(&mut self, s: usize, was: &Arc<Code>, why: String) -> bool {
        if self.now.is_some() || !self.queue.is_empty() || !self.code.get(&s).is_some_and(|c| Arc::ptr_eq(c, was)) {
            return false;
        }
        self.make_old(s, why);
        true
    }

    fn make_old(&mut self, s: usize, why: String) {
        self.old.extend(self.all.iter().filter(|o| o.0 == s).map(|o| key(o.0, &o.1)));
        self.changed.insert(s, why);
    }

    /// A suite begins, with this code. What stands of it from a run just before was made from other code when that changed.
    fn begins(&mut self, s: usize, code: Code) {
        if let Some(why) = self.code.get(&s).and_then(|was| code_now::since(&was.changed(&code))) {
            self.make_old(s, why);
        }
        self.code.insert(s, Arc::new(code));
    }

    /// The sign and the ink of a group: green only when every test in it passed, and none of them is from before.
    fn stands(&self, g: &Group) -> (State, bool) {
        let state = if g.wrong > 0 {
            State::Failed
        } else if g.tests.iter().all(|i| self.all[*i].1.state == State::Skipped) {
            State::Skipped
        } else {
            State::Passed
        };
        (state, state == State::Passed && g.tests.iter().any(|i| self.old.contains(&key(g.suite, &self.all[*i].1))))
    }

    fn picked(&self) -> Option<&(usize, Trial)> {
        self.all.get(*self.index.get(self.picked.as_ref()?)?)
    }

    fn hear(&mut self, s: usize, t: Trial) {
        let k = key(s, &t);
        self.old.remove(&k);
        // The first one that went wrong is the one to look at.
        if t.state == State::Failed && self.picked().is_none_or(|p| p.1.state != State::Failed) {
            self.picked = Some(k.clone());
        }
        match self.index.get(&k) {
            Some(i) => self.all[*i].1 = t,
            None => {
                self.index.insert(k, self.all.len());
                self.all.push((s, t));
            }
        }
    }

    fn keep(&mut self, fits: impl Fn(&(usize, Trial)) -> bool) {
        self.all.retain(fits);
        self.index = self.all.iter().enumerate().map(|(i, o)| (key(o.0, &o.1), i)).collect();
        self.old.retain(|k| self.index.contains_key(k));
    }

    /// By suite and group, with those that have a failure first.
    fn groups(&self) -> Vec<Group> {
        let mut groups: BTreeMap<(usize, &str), Vec<usize>> = BTreeMap::new();
        self.all.iter().enumerate().for_each(|(i, o)| groups.entry((o.0, &o.1.group)).or_default().push(i));
        let mut out: Vec<Group> = groups.into_iter().map(|((suite, name), mut tests)| {
            let bad = |i: &usize| self.all[*i].1.state == State::Failed;
            let wrong = tests.iter().filter(|i| bad(i)).count();
            tests.sort_by_key(|i| !bad(i));
            Group { suite, name: name.into(), tests, wrong, open: (wrong > 0) != self.turned.contains(&(suite, name.to_string())) }
        }).collect();
        out.sort_by_key(|g| g.wrong == 0);
        out
    }

    /// What was asked for again: the tests that failed, by their suites.
    fn failed(&self) -> Vec<(usize, Vec<String>)> {
        (0..self.suites.len()).filter_map(|s| {
            let v: Vec<String> = self.all.iter().filter(|o| o.0 == s && o.1.state == State::Failed).map(|o| o.1.id.clone()).collect();
            (!v.is_empty()).then(|| (s, if self.suites[s].kit.picks() { v } else { vec![] }))
        }).collect()
    }

    fn turn(&mut self, g: (usize, String)) {
        if !self.turned.remove(&g) {
            self.turned.insert(g);
        }
    }

    /// Moves by keys over what can be seen.
    fn step(&mut self, by: isize) {
        let rows: Vec<Key> = self.groups().iter().flat_map(|g| std::iter::once((g.suite, g.name.clone(), String::new())).chain(g.tests.iter().filter(|_| g.open).map(|i| key(g.suite, &self.all[*i].1)))).collect();
        let at = self.picked.as_ref().and_then(|p| rows.iter().position(|r| r == p));
        let to = at.map_or(0, |i| (i as isize + by).clamp(0, rows.len() as isize - 1) as usize);
        self.scroll.scroll_to_item(to + self.broken.len());
        self.picked = rows.get(to).cloned();
    }
}

fn face(s: State) -> &'static str {
    match s { State::Passed => "circle-check", State::Failed => "circle-x", State::Skipped => "minus" }
}

fn time(s: f64) -> String {
    if s < 0.0005 { String::new() } else if s < 1. { format!("{:.0} ms", s * 1000.) } else { format!("{s:.1} s") }
}

impl Kernel {
    /// Looks which test tools the project has.
    pub fn find_trials(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let same = root.clone();
        let tasks: Vec<(String, String, PathBuf)> = self.tasks().iter().filter(|t| t.group == TaskGroup::Test).map(|t| (t.name.clone(), t.command.clone(), t.cwd.clone())).collect();
        let work = move || {
            let found = quarter_trials::find(&root);
            let outside: Vec<String> = tasks.into_iter().filter(|t| !found.is_empty() && !quarter_trials::covers(&found, &t.1, &t.2)).map(|t| t.0).collect();
            (found, outside)
        };
        self.ask(cx, work, move |k, (found, outside), cx| {
            let Some(p) = k.project.as_mut().filter(|p| p.root == same && p.trials.now.is_none()) else { return };
            if p.trials.suites != found {
                // The numbers of the suites are others now.
                p.trials = Trials::default();
                p.trials.suites = found;
            }
            p.trials.outside = outside;
            p.trials.focus.get_or_insert_with(|| cx.focus_handle().tab_stop(true));
        });
    }

    /// The command "Run the tests": as a list where the tool is known, and else as a task in the terminal.
    pub fn run_tests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.project.as_ref().map(|p| p.trials.suites.len()) {
            Some(0) => self.run_group(TaskGroup::Test, window, cx),
            Some(n) => self.run_trials((0..n).map(|i| (i, vec![])).collect(), cx),
            None => {}
        }
    }

    /// Runs suites, one after the other: all of each, or some of its tests.
    pub fn run_trials(&mut self, what: Vec<(usize, Vec<String>)>, cx: &mut Context<Self>) {
        // Tests run the project's own code (A37): they wait for the folder to be trusted.
        if self.ask_trust() {
            return cx.notify();
        }
        self.save_for_run(cx);
        self.below = Some(Below::Tests);
        let Some(p) = &mut self.project else { return };
        let t = &mut p.trials;
        // A new run: what stands in the list is from before until it is heard again, so only what runs now is counted. A
        // test asked for while a run goes on is part of that run.
        if t.queue.is_empty() && (t.now.is_none() || t.cancel.0.load(Ordering::Relaxed)) {
            t.old = t.index.keys().cloned().collect();
        }
        for (s, only) in what {
            t.broken.remove(&s);
            t.changed.remove(&s);
            let some: HashSet<&String> = only.iter().collect();
            let keys: Vec<Key> = t.all.iter().filter(|o| o.0 == s && (some.is_empty() || some.contains(&o.1.id))).map(|o| key(o.0, &o.1)).collect();
            t.old.extend(keys);
            t.queue.retain(|q| q.0 != s || !only.is_empty() && !q.1.is_empty() && q.1 != only);
            t.queue.push((s, only));
        }
        self.next_trials(cx);
    }

    pub fn stop_trials(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.project {
            p.trials.queue.clear();
            p.trials.cancel.0.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    fn next_trials(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        let t = &mut p.trials;
        if t.now.is_some() || t.queue.is_empty() {
            return cx.notify();
        }
        let (s, only) = t.queue.remove(0);
        let Some(suite) = t.suites.get(s).cloned() else { return };
        (t.now, t.cancel) = (Some((s, Instant::now())), Stop::default());
        let (cancel, root) = (t.cancel.0.clone(), p.root.clone());
        let (send, recv) = async_channel::unbounded();
        let some = only.clone();
        let (folder, excludes) = (p.root.clone(), p.hidden());
        std::thread::spawn(move || {
            let told = send.clone();
            // The code before the first test is built: what is saved while they run counts as changed.
            let code = Code::look(&folder, &excludes);
            let _ = send.send_blocking(Heard::Begins(code.clone()));
            let r = quarter_trials::run(&suite, &some, &[], &cancel, &mut |t| _ = told.send_blocking(Heard::One(t.clone())));
            let _ = send.send_blocking(Heard::Ended(r, code.again()));
        });
        cx.spawn(async move |this, cx| {
            while let Ok(first) = recv.recv().await {
                // All that came meanwhile at once: thousands of small tests end in a second.
                let mut all = vec![first];
                while let Ok(m) = recv.try_recv() {
                    all.push(m);
                }
                let go_on = this.update(cx, |k, cx| {
                    let Some(p) = k.project.as_mut().filter(|p| p.root == root) else { return false };
                    for m in all {
                        match m {
                            Heard::Begins(code) => p.trials.begins(s, code),
                            Heard::One(t) => p.trials.hear(s, t),
                            Heard::Ended(r, after) => {
                                let t = &mut p.trials;
                                t.now = None;
                                // What the tests made is not a change.
                                if let Some(was) = t.code.remove(&s) {
                                    t.code.insert(s, Arc::new(Arc::unwrap_or_clone(was).with_made(&after)));
                                }
                                r.trials.into_iter().for_each(|x| t.hear(s, x));
                                // A test that is not there any more goes from the list: one that was asked for by its
                                // name, or after a run of all any that was not heard again.
                                if !r.stopped && r.broken.is_none() {
                                    let (old, gone): (HashSet<Key>, HashSet<String>) = (if only.is_empty() { t.old.clone() } else { HashSet::new() }, r.gone.into_iter().collect());
                                    t.keep(|o| o.0 != s || !gone.contains(&o.1.id) && !old.contains(&key(o.0, &o.1)));
                                }
                                match r.broken { Some(b) => _ = t.broken.insert(s, b), None => _ = t.broken.remove(&s) }
                                let (good, bad) = (t.count(State::Passed), t.count(State::Failed));
                                if t.queue.is_empty() && !r.stopped {
                                    let text = if !t.broken.is_empty() { "Not all of the tests could be run.".to_string() } else { ended(good, bad, t.count(State::Skipped)) };
                                    let fine = bad == 0 && good > 0 && t.broken.is_empty();
                                    k.say(text, fine);
                                }
                                k.refresh(cx);
                                k.next_trials(cx);
                                k.look_at_code(true, cx);
                                return false;
                            }
                        }
                    }
                    cx.notify();
                    true
                });
                if !matches!(go_on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Opens the place where a test went wrong, and else the test itself.
    fn go_to_trial(&mut self, s: usize, t: Trial, window: &mut Window, cx: &mut Context<Self>) {
        let Some(suite) = self.project.as_ref().and_then(|p| p.trials.suites.get(s).cloned()) else { return };
        let work = cx.background_spawn(async move { t.place.as_ref().filter(|_| t.state == State::Failed).and_then(|p| Some((quarter_trials::locate(&suite.dir, &p.0)?, p.1))).or_else(|| quarter_trials::definition(&suite, &t)) });
        cx.spawn_in(window, async move |this, cx| {
            let found: Option<(PathBuf, usize)> = work.await;
            this.update_in(cx, |k, w, cx| match found {
                Some((f, line)) => k.open_file_at(&f, Some(line), 1, w, cx),
                None => {
                    k.note("Where this test is written was not found.", None, false, None);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The commands that have to do with one test or with those that failed.
    pub fn test_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(x) = self.project.as_ref().map(|p| &p.trials) else { return };
        let one = x.picked().cloned();
        match id {
            "test.stop" => self.stop_trials(cx),
            "test.failed" => {
                let again = x.failed();
                if again.is_empty() { self.note("No test in the list failed.", None, true, None) } else { self.run_trials(again, cx) }
            }
            _ => match one {
                Some((s, t)) if id == "test.go" => self.go_to_trial(s, t, window, cx),
                Some((s, t)) => { let only = if x.suites[s].kit.picks() { vec![t.id] } else { vec![] }; self.run_trials(vec![(s, only)], cx) }
                None => self.note("Pick a test in the list first.", None, false, None),
            },
        }
        self.below = Some(Below::Tests);
        cx.notify();
    }

    fn tests_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        let Some(x) = self.project.as_mut().map(|p| &mut p.trials) else { return };
        let group = x.picked.as_ref().map(|k| (k.0, k.1.clone()));
        let is_group = x.picked.as_ref().is_some_and(|k| k.2.is_empty());
        let open = group.as_ref().is_some_and(|g| x.groups().iter().any(|o| o.suite == g.0 && o.name == g.1 && o.open));
        match e.keystroke.key.as_str() {
            "up" => x.step(-1),
            "down" => x.step(1),
            "pageup" => x.step(-12),
            "pagedown" => x.step(12),
            "left" if !is_group => x.picked = group.map(|g| (g.0, g.1, String::new())),
            "left" | "right" => if let Some(g) = group.filter(|_| is_group && open == (e.keystroke.key == "left")) { x.turn(g) },
            "enter" if is_group => if let Some(g) = group { x.turn(g) },
            "enter" => self.test_command("test.go", window, cx),
            "space" if !is_group && x.now.is_none() => self.test_command("test.this", window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn tests_panel(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let x = &p.trials;
        if x.suites.is_empty() {
            return div().p_4().text_color(c(t.ink_3)).line_height(relative(1.5)).child("No tests were found here that Kernel can list. It knows cargo, pytest, unittest, Go, CTest, Vitest, Jest, PlatformIO, and make with a target called test or check.").into_any_element();
        }
        let (good, bad, left, old) = (x.count(State::Passed), x.count(State::Failed), x.count(State::Skipped), x.old.len());
        let many = x.suites.len();
        let number = |n: usize, word: &str, ink| div().flex().items_center().gap_1().text_color(c(ink)).child(div().font_weight(FontWeight::SEMIBOLD).child(n.to_string())).child(word.to_string());
        let head = div().flex().flex_none().items_center().gap_2().px_2().py_1p5()
            .child(match x.now {
                Some(_) => button(t, "tests-stop", "Stop", Some("square"), Kind::Quiet, cx.listener(|k, _, _, cx| k.stop_trials(cx))).debug_selector(|| "tests-stop".into()),
                None => button(t, "tests-all", "Run all", Some("play"), Kind::Primary, cx.listener(move |k, _, _, cx| k.run_trials((0..many).map(|i| (i, vec![])).collect(), cx))).debug_selector(|| "tests-all".into()),
            })
            .when(x.now.is_none() && x.all.iter().any(|o| o.1.state == State::Failed), |d| d.child(button(t, "tests-again", "Run the failed ones", Some("refresh-cw"), Kind::Quiet, cx.listener(move |k, _, w, cx| k.test_command("test.failed", w, cx)))))
            .children(x.now.map(|(s, since)| div().flex().items_center().gap_1p5().text_color(c(t.ink_2)).child(quarter_kit::busy_mark("kernel", 15., c(t.action), cx)).child(format!("{}, {:.0} s", x.suites[s].kit.name(), since.elapsed().as_secs_f64()))))
            .child(div().flex_1().min_w_0().truncate().text_color(c(t.ink_3)).children(x.aged().cloned()))
            .when(bad > 0, |d| d.child(number(bad, "failed", t.removed_ink)))
            .when(good > 0, |d| d.child(number(good, "passed", t.added_ink)))
            .when(left > 0, |d| d.child(number(left, "left out", t.ink_3)))
            .when(old > 0, |d| d.child(number(old, if x.now.is_some() { "to go" } else { "from before" }, t.ink_3)));

        let mut rows: Vec<AnyElement> = vec![];
        for (s, said) in &x.broken {
            rows.push(div().flex().flex_none().flex_col().gap_1().m_1().p_2().rounded_lg().bg(c(t.removed_bg))
                .child(div().flex().items_center().gap_2().font_weight(FontWeight::SEMIBOLD).text_color(c(t.removed_ink)).child(icon("circle-x", 15., c(t.removed_edge))).child(format!("{}: not all of it could be run", x.suites[*s].kit.name())))
                .child(div().id(("broken", *s)).max_h(px(260.)).overflow_y_scroll().font_family(t.font_mono).text_size(px(11.5)).line_height(px(16.)).text_color(c(t.ink_2)).children(said.lines().map(|l| div().min_h(px(16.)).child(l.to_string())))).into_any_element());
        }
        'all: for g in x.groups() {
            let (s, group, wrong) = (g.suite, g.name.clone(), g.wrong);
            let title = if group.is_empty() { x.suites[s].kit.name().to_string() } else if many > 1 { format!("{}  {group}", x.suites[s].kit.name()) } else { group.clone() };
            let me = (s, group.clone(), String::new());
            let on = x.picked.as_ref() == Some(&me);
            let (state, before) = x.stands(&g);
            let seen_as = format!("test-group {group}");
            rows.push(div().id(SharedString::from(format!("group {s} {group}"))).debug_selector(move || seen_as.clone()).role(Role::TreeItem).aria_label(SharedString::from(title.clone())).flex().flex_none().items_center().gap_1p5().h(px(26.)).px_1p5().rounded_md().cursor_pointer().when(on, |d| d.bg(c(t.surface_selected))).when(!on, |d| d.hover(|h| h.bg(c(t.surface_hover))))
                .child(icon(if g.open { "chevron-down" } else { "chevron-right" }, 13., c(t.ink_3)))
                .child(icon(face(state), 14., c(match state { _ if before => t.ink_3, State::Failed => t.removed_edge, State::Passed => t.added_edge, State::Skipped => t.ink_3 })))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().flex_none().text_size(px(11.5)).text_color(c(t.ink_3)).child(if wrong > 0 { format!("{wrong} of {} failed", g.tests.len()) } else { g.tests.len().to_string() }))
                .on_click(cx.listener(move |k, _, w, cx| {
                    if let Some(p) = &mut k.project {
                        p.trials.turn((me.0, me.1.clone()));
                        p.trials.picked = Some(me.clone());
                        if let Some(f) = &p.trials.focus { w.focus(f, cx) }
                    }
                    cx.notify();
                })).into_any_element());
            for i in g.tests.into_iter().filter(|_| g.open) {
                if rows.len() > 1500 {
                    rows.push(div().p_2().text_color(c(t.ink_3)).child("There are more. Close a group above to see them.").into_any_element());
                    break 'all;
                }
                let one = &x.all[i].1;
                let me = key(s, one);
                let (on, old) = (x.picked.as_ref() == Some(&me), x.old.contains(&me));
                let ink = match one.state { _ if old => t.ink_3, State::Passed => t.added_edge, State::Failed => t.removed_edge, State::Skipped => t.ink_3 };
                let seen_as = format!("trial {}", one.name);
                rows.push(div().id(("trial", i)).debug_selector(move || seen_as.clone()).role(Role::ListItem).aria_label(SharedString::from(one.name.clone())).aria_selected(on).flex().flex_none().items_center().gap_2().h(px(24.)).pl(px(26.)).pr_2().rounded_md().cursor_pointer().when(on, |d| d.bg(c(t.surface_selected))).when(!on, |d| d.hover(|h| h.bg(c(t.surface_hover))))
                    .child(icon(face(one.state), 13., c(ink)))
                    .child(div().flex_1().min_w_0().truncate().text_color(c(if old { t.ink_3 } else { t.ink })).child(one.name.clone()))
                    .children(one.seconds.map(|s| div().flex_none().text_size(px(11.5)).text_color(c(t.ink_3)).child(time(s))))
                    .on_click(cx.listener(move |k, e: &gpui::ClickEvent, w, cx| {
                        if let Some(p) = &mut k.project {
                            p.trials.picked = Some(me.clone());
                            if let Some(f) = &p.trials.focus { w.focus(f, cx) }
                        }
                        // Twice goes there.
                        if e.click_count() > 1 { k.test_command("test.go", w, cx) }
                        cx.notify();
                    })).into_any_element());
            }
        }
        if rows.is_empty() {
            rows.push(div().p_3().text_color(c(t.ink_3)).child(format!("Found: {}. Run them, and each test stands here.", x.suites.iter().map(|s| s.kit.name()).collect::<Vec<_>>().join(", "))).into_any_element());
        }

        let detail = x.picked().map(|(s, one)| {
            let picks = x.suites[*s].kit.picks();
            let old = x.old.contains(&key(*s, one));
            div().flex().flex_col().flex_1().min_w_0().min_h_0()
                .child(div().flex().flex_none().items_center().gap_1p5().px_3().py_1p5().child(icon(face(one.state), 15., c(match one.state { _ if old => t.ink_3, State::Passed => t.added_edge, State::Failed => t.removed_edge, State::Skipped => t.ink_3 }))).child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(one.name.clone()))
                    .child(icon_button(t, "trial-go", "file-code", "Go to it", false, cx.listener(|k, _, w, cx| k.test_command("test.go", w, cx))).debug_selector(|| "trial-go".into()))
                    .when(picks && x.now.is_none(), |d| d.child(icon_button(t, "trial-run", "play", if x.suites[*s].kit == quarter_trials::Kit::PlatformIo { "Run its folder" } else { "Run this test" }, false, cx.listener(|k, _, w, cx| k.test_command("test.this", w, cx))))))
                .when(old, |d| d.child(div().flex_none().px_3().pb_1().text_size(px(12.)).text_color(c(t.ink_3)).child(x.changed.get(s).map_or("From the run before this one.".to_string(), |why| format!("From before the last change. {why}")))))
                .children(one.place.as_ref().map(|(f, n)| div().flex_none().px_3().pb_1().text_size(px(12.)).text_color(c(t.action_soft_ink)).child(format!("{}, line {n}", f.display()))))
                .child(div().id("trial-said").flex_1().min_h_0().overflow_y_scroll().px_3().pb_2().font_family(t.font_mono).text_size(px(12.)).line_height(px(17.)).text_color(c(t.ink_2))
                    .when(one.said.is_empty(), |d| d.font_family(t.font_ui).text_color(c(t.ink_3)).child(match one.state { State::Passed => "It passed, and said nothing.", State::Failed => "It failed, and said nothing.", State::Skipped => "It was left out, and does not say why." }))
                    .children(one.said.lines().map(|l| div().min_h(px(17.)).child(l.to_string()))))
        });
        let outside = (!x.outside.is_empty()).then(|| div().flex().flex_none().flex_wrap().items_center().gap_1p5().px_2().py_1().text_size(px(12.)).text_color(c(t.ink_3)).child("Not in this list, and run in the terminal:").children(x.outside.iter().take(6).enumerate().map(|(i, n)| {
            let name = n.clone();
            button(t, SharedString::from(format!("outside {i}")), n.clone(), Some("play"), Kind::Quiet, cx.listener(move |k, _, w, cx| if let Some(ix) = k.tasks().iter().position(|t| t.name == name) { k.run_task(ix, w, cx) }))
        })));
        let list = div().id("trials").role(Role::Tree).aria_label("The tests").flex().flex_col().w(relative(if detail.is_some() { 0.45 } else { 1. })).min_h_0().overflow_y_scroll().track_scroll(&x.scroll).px_1p5().pb_2().children(rows);
        let list = match &x.focus { Some(f) => list.track_focus(f).focus_visible(|s| s.bg(c(t.surface_sunken))).on_key_down(cx.listener(Self::tests_key)), None => list };
        div().flex().flex_col().flex_1().min_h_0().child(head).child(div().flex().flex_1().min_h_0().child(list).children(detail)).children(outside).into_any_element()
    }
}

#[cfg(all(test, unix))]
mod window_tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use quarter_code::Pos;
    use quarter_trials::State;

    use super::*;
    use crate::filejobs::hands::*;

    /// A small cargo project made here: two passing tests and one that fails, in a file, and a second file that only passes.
    fn small_project(tag: &str) -> (PathBuf, usize) {
        let base = std::env::temp_dir().join(format!("kernel-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("project");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"smallp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
        // The names are such that the failed one would come last by its name.
        let lib = "pub fn two() -> u32 { 2 }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn a_adds() { assert_eq!(1 + 1, super::two()); }\n    #[test]\n    fn b_also_fine() {}\n    #[test]\n    fn z_is_wrong() {\n        assert_eq!(super::two(), 3, \"two is not three\");\n    }\n}\n";
        std::fs::write(dir.join("src/lib.rs"), lib).unwrap();
        // By hand: the assert is on the 10th line of the file (1: pub fn, 2: cfg, 3: mod, 4-5: a_adds, 6-7: b, 8: attribute, 9: fn z_is_wrong, 10: assert).
        let line = lib.lines().position(|l| l.contains("two is not three")).unwrap() + 1;
        assert_eq!(line, 10);
        std::fs::write(dir.join("tests/clean.rs"), "#[test]\nfn only_good() {}\n").unwrap();
        (dir, line)
    }

    fn wait(cx: &mut VisualTestContext, until: impl Fn(&mut VisualTestContext) -> bool) -> bool {
        cx.executor().allow_parking();
        for _ in 0..1800 {
            cx.run_until_parked();
            if until(cx) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        false
    }

    fn y(cx: &mut VisualTestContext, id: &str) -> f32 {
        let p = at(cx, id).unwrap_or_else(|| panic!("the window draws nothing called {id}"));
        f32::from(p.y)
    }

    fn state(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> (usize, bool, usize) {
        k.read_with(cx, |k, _| k.project.as_ref().map_or((0, true, 0), |p| (p.trials.suites.len(), p.trials.now.is_none(), p.trials.all.len())))
    }

    /// Row 90. A person opens a project with tests, presses Tests and Run all: cargo really runs a small project made here, and
    /// the list shows each test with its mark, the one that failed above those that passed and its group first, with the counts
    /// in the head. A press on the failed one picks it and shows what it said; the button "Go to it" and the Enter key open
    /// src/lib.rs with the cursor on the line of the assert (worked by hand: line 10). The failed test, run again by itself,
    /// fails again; made to pass in the file, a run of the failed ones leaves none. Driven: real clicks and keys, a real cargo.
    /// Not driven: pytest (no pytest is started here; the reader for it has its own tests in crates/trials) and the pixels.
    #[gpui::test]
    fn the_tests_of_a_small_cargo_project_are_listed_failed_first_and_a_press_goes_to_the_line(cx: &mut TestAppContext) {
        if !std::process::Command::new("cargo").arg("--version").output().is_ok_and(|o| o.status.success()) {
            println!("SKIPPED: cargo is not here");
            return;
        }
        let (dir, line) = small_project("trials");
        let (k, cx) = open(cx, &dir);
        assert!(wait(cx, |cx| state(&k, cx).0 == 1), "Kernel found the cargo project");
        click(cx, "view.tests");
        assert!(drawn(cx, "tests-all"), "the Tests panel has Run all");
        click(cx, "tests-all");
        assert!(wait(cx, |cx| { let s = state(&k, cx); s.1 && s.2 >= 4 }), "the run ended with its tests: {:?}", state(&k, cx));
        let (good, bad, broken) = k.read_with(cx, |k, _| { let t = &k.project.as_ref().unwrap().trials; (t.count(State::Passed), t.count(State::Failed), t.broken.clone()) });
        assert_eq!((good, bad), (3, 1), "a_adds, b_also_fine and only_good passed, z_is_wrong failed; broken: {broken:?}");
        assert!(broken.is_empty());
        // The list: the failed one stands above the two that passed, in its group.
        assert!(drawn(cx, "trial tests::z_is_wrong") && drawn(cx, "trial tests::a_adds") && drawn(cx, "trial tests::b_also_fine"));
        let (bad_y, a_y, b_y) = (y(cx, "trial tests::z_is_wrong"), y(cx, "trial tests::a_adds"), y(cx, "trial tests::b_also_fine"));
        assert!(bad_y < a_y && bad_y < b_y, "failed first: {bad_y} {a_y} {b_y}");
        // The group that has a failure comes before the one that only passed, which stays closed.
        let groups: Vec<String> = k.read_with(cx, |k, _| k.project.as_ref().unwrap().trials.groups().iter().map(|g| format!("{}|{}", g.name, g.wrong)).collect());
        assert_eq!(groups.len(), 2, "{groups:?}");
        assert!(groups[0].ends_with("|1") && groups[1].ends_with("|0"), "{groups:?}");
        assert!(drawn(cx, &format!("test-group {}", groups[0].split('|').next().unwrap())) && !drawn(cx, "trial only_good"), "the clean group is closed");
        // A press on the failed test picks it and shows what it said.
        click(cx, "trial tests::z_is_wrong");
        let said = k.read_with(cx, |k, _| k.project.as_ref().unwrap().trials.picked().map(|(_, t)| (t.name.clone(), t.said.clone(), t.place.clone())));
        let (name, text, place) = said.expect("a test is picked");
        assert_eq!(name, "tests::z_is_wrong");
        assert!(text.contains("two is not three"), "{text}");
        assert_eq!(place, Some((PathBuf::from("src/lib.rs"), line)));
        // Go to it: the button, then the Enter key.
        assert!(drawn(cx, "trial-go"));
        click(cx, "trial-go");
        let at_line = |k: &Entity<Kernel>, cx: &mut VisualTestContext| k.read_with(cx, |k, cx| k.editor().map(|e| { let e = e.read(cx); (e.path.clone(), e.cursor()) }));
        assert!(wait(cx, |cx| at_line(&k, cx).is_some()), "no file was opened");
        assert_eq!(at_line(&k, cx), Some((dir.join("src/lib.rs"), Pos { line: line - 1, col: 0 })));
        k.update_in(cx, |k, w, cx| k.close_tab(0, w, cx));
        assert!(at_line(&k, cx).is_none());
        click(cx, "trial tests::z_is_wrong");
        cx.simulate_keystrokes("enter");
        assert!(wait(cx, |cx| at_line(&k, cx).is_some()), "Enter opened nothing");
        assert_eq!(at_line(&k, cx), Some((dir.join("src/lib.rs"), Pos { line: line - 1, col: 0 })));
        // The failed ones again: still failed, and the three that did not run stand as from before.
        k.update_in(cx, |k, w, cx| k.test_command("test.failed", w, cx));
        assert!(wait(cx, |cx| { let s = state(&k, cx); s.1 && k.read_with(cx, |k, _| { let t = &k.project.as_ref().unwrap().trials; t.old.len() == 3 && t.count(State::Failed) == 1 }) }));
        let (good, bad) = k.read_with(cx, |k, _| { let t = &k.project.as_ref().unwrap().trials; (t.all.iter().filter(|o| o.1.state == State::Passed).count(), t.count(State::Failed)) });
        assert_eq!((good, bad), (3, 1), "the list still holds all four, one failed");
        // Mended in the file: the failed ones are run again and none is left.
        let mended = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap().replace("super::two(), 3,", "super::two(), 2,");
        k.update_in(cx, |k, w, cx| k.close_tab(0, w, cx));
        std::fs::write(dir.join("src/lib.rs"), mended).unwrap();
        k.update_in(cx, |k, w, cx| k.test_command("test.failed", w, cx));
        assert!(wait(cx, |cx| state(&k, cx).1));
        let bad = k.read_with(cx, |k, _| k.project.as_ref().unwrap().trials.all.iter().filter(|o| o.1.state == State::Failed).count());
        assert_eq!(bad, 0, "z_is_wrong passes now");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(all(test, unix))]
mod hunt_window {
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use quarter_trials::State;

    use crate::filejobs::hands::*;
    use crate::state::Kernel;

    fn wait(k: &Entity<Kernel>, cx: &mut VisualTestContext, until: impl Fn(&super::Trials) -> bool) -> bool {
        cx.executor().allow_parking();
        for _ in 0..1800 {
            cx.run_until_parked();
            if k.read_with(cx, |k, _| k.project.as_ref().is_some_and(|p| until(&p.trials))) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        false
    }

    /// By hand: four tests, of which c and d fail. Then c and d are mended and a is broken. "Run the failed ones" runs c and d
    /// only, so 2 passed, and a and b stand as from the run before. Not "4 tests passed".
    #[gpui::test]
    fn hunt_a_run_of_the_failed_ones_counts_only_what_ran(cx: &mut TestAppContext) {
        if !std::process::Command::new("cargo").arg("--version").output().is_ok_and(|o| o.status.success()) {
            crate::rows4::aloud("SKIPPED: cargo is not here");
            return;
        }
        let base = std::env::temp_dir().join(format!("kernel-ui-hunt-part-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("project");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"partp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
        let lib = |a: u32, c: u32, d: u32| format!("pub fn two() -> u32 {{ 2 }}\n#[cfg(test)]\nmod tests {{\n    #[test]\n    fn a_adds() {{ assert_eq!(super::two(), {a}); }}\n    #[test]\n    fn b_fine() {{}}\n    #[test]\n    fn c_wrong() {{ assert_eq!(super::two(), {c}); }}\n    #[test]\n    fn d_wrong() {{ assert_eq!(super::two(), {d}); }}\n}}\n");
        std::fs::write(dir.join("src/lib.rs"), lib(2, 3, 4)).unwrap();
        let (k, cx) = open(cx, &dir);
        assert!(wait(&k, cx, |t| t.suites.len() == 1), "Kernel found the cargo project");
        k.update(cx, |k, cx| k.run_trials(vec![(0, vec![])], cx));
        assert!(wait(&k, cx, |t| t.now.is_none() && t.queue.is_empty() && t.all.len() >= 4), "the run of all ended");
        let counts = |k: &Entity<Kernel>, cx: &mut VisualTestContext| k.read_with(cx, |k, _| { let t = &k.project.as_ref().unwrap().trials; (t.count(State::Passed), t.count(State::Failed), t.old.len()) });
        assert_eq!(counts(&k, cx), (2, 2, 0), "a_adds and b_fine pass, c_wrong and d_wrong fail");

        std::fs::write(dir.join("src/lib.rs"), lib(5, 2, 2)).unwrap();
        k.update_in(cx, |k, w, cx| k.test_command("test.failed", w, cx));
        assert!(wait(&k, cx, |t| t.now.is_none() && t.queue.is_empty() && t.count(State::Failed) == 0), "the run of the failed ones ended");
        assert_eq!(counts(&k, cx), (2, 0, 2), "only c and d ran: 2 passed, and 2 are from before");
        let said = k.read_with(cx, |k, _| k.log.iter().rev().find(|l| l.text.contains("passed")).map(|l| l.text.clone()));
        assert_eq!(said.as_deref(), Some("2 tests passed."));
        // One passing test run by itself does not hide a failure that was not run again.
        k.update(cx, |k, cx| k.run_trials(vec![(0, vec![])], cx));
        assert!(wait(&k, cx, |t| t.now.is_none() && t.queue.is_empty() && t.old.is_empty() && t.count(State::Failed) == 1), "a_adds fails now");
        let c = k.read_with(cx, |k, _| k.project.as_ref().unwrap().trials.all.iter().find(|t| t.1.name.ends_with("c_wrong")).map(|t| t.1.id.clone()).unwrap());
        k.update(cx, |k, cx| k.run_trials(vec![(0, vec![c])], cx));
        assert!(wait(&k, cx, |t| t.now.is_none() && t.queue.is_empty() && t.count(State::Passed) == 1), "c_wrong alone ran");
        let badge = k.read_with(cx, |k, _| k.project.as_ref().unwrap().trials.standing_failed());
        assert_eq!((counts(&k, cx), badge), ((1, 0, 3), 1), "a_adds still failed when it last ran");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

/// Results of tests, once the code is not what they ran with.
#[cfg(test)]
mod old_code {
    use super::*;

    fn trial(name: &str, state: State) -> Trial {
        Trial { id: name.into(), group: "g".into(), name: name.into(), state, seconds: None, said: String::new(), place: None }
    }

    /// Two suites that ran with the code of an empty folder: the first with two tests that passed, the second with one.
    fn ran() -> Trials {
        let mut t = Trials::default();
        for (s, names) in [(0, &["a", "b"][..]), (1, &["c"][..])] {
            t.begins(s, Code::default());
            names.iter().for_each(|n| t.hear(s, trial(n, State::Passed)));
        }
        t
    }

    #[test]
    fn a_changed_file_takes_the_green_from_its_suite_and_the_results_stay() {
        let mut t = ran();
        let fresh = t.fresh();
        assert_eq!(fresh.iter().map(|f| f.0).collect::<Vec<_>>(), [0, 1]);
        assert!(t.groups().iter().all(|g| t.stands(g) == (State::Passed, false)));
        assert!(t.code_changed(0, &fresh[0].1, "The code changed since: a.c.".into()));
        assert_eq!((t.count(State::Passed), t.old.len(), t.all.len()), (1, 2, 3), "only the test of the other suite still counts");
        assert_eq!(t.groups().iter().map(|g| t.stands(g)).collect::<Vec<_>>(), [(State::Passed, true), (State::Passed, false)]);
        assert_eq!(t.aged().map(String::as_str), Some("The code changed since: a.c."));
        assert_eq!(t.fresh().iter().map(|f| f.0).collect::<Vec<_>>(), [1], "a suite that lost its green is not looked at again");
    }

    #[test]
    fn a_look_that_ends_after_a_new_run_says_nothing_about_it() {
        let mut t = ran();
        let old = t.fresh();
        t.begins(0, Code::default());
        assert!(!t.code_changed(0, &old[0].1, "x".into()), "the suite ran again since");
        t.now = Some((1, Instant::now()));
        assert!(t.fresh().is_empty() && !t.code_changed(1, &old[1].1, "x".into()), "tests run now");
        assert_eq!(t.count(State::Passed), 3);
    }

    /// One test is run again after a file changed, and nothing looked in between: the others are not from this code.
    #[test]
    fn a_run_that_begins_with_other_code_makes_the_rest_old() {
        let dir = std::env::temp_dir().join(format!("kernel-old-code-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.c"), "1").unwrap();
        let mut t = ran();
        t.begins(0, Code::look(&dir, &[]));
        t.hear(0, trial("a", State::Passed));
        assert_eq!((t.count(State::Passed), t.old.len()), (2, 1), "b is from before");
        assert_eq!(t.changed.get(&0).map(String::as_str), Some("The code changed since: a.c."));
        assert_eq!(t.aged(), None, "what ran now is from this code, so the head does not say so of the whole");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod words {
    use super::ended;

    #[test]
    fn a_run_in_which_every_test_was_skipped_found_tests() {
        assert_eq!(ended(0, 0, 4), "All 4 tests were skipped.");
        assert_eq!(ended(0, 0, 0), "No tests were found.");
        assert_eq!((ended(3, 0, 5), ended(1, 2, 5)), ("3 tests passed. 5 skipped.".to_string(), "2 of 3 tests failed. 5 skipped.".to_string()));
        assert_eq!((ended(3, 0, 0), ended(1, 2, 0)), ("3 tests passed.".to_string(), "2 of 3 tests failed.".to_string()));
    }
}

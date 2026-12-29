//! The review of changes as a page: what does not fit together first, then each discipline's files in the
//! words of the app that knows them, then what was not checked.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AnyElement, Context, Div, Entity, FontWeight, Role, ScrollHandle, SharedString, Window, div, prelude::*, px};
use kernel::machine::{self, Machine, Part, Piece};
use kernel::record::{self, Choice, Decided, Reason, Record};
use kernel::release;
use kernel::sessions::FileState;
use kernel::threads::Threads;
use kernel::told::Since;
use quarter_explain::Sort;
use quarter_kit::FollowsFocus;
use quarter_kit::input::{Input, InputEvent};
use quarter_kit::report::{As, keep_if};
use quarter_kit::{Kind, button, c, file_icon, icon, small_title};

use crate::state::{Kernel, Problem, Project, Span, Tab, checkpoint_title};
use crate::told::app_icon;

/// Said when a report is not saved, as the files are not the ones that were reviewed.
const CHANGED: &str = "Files changed since this review was made";

/// What a report tells of, to be looked at once more right before it is written: the question for a name can stay open for as
/// long as a person likes, and the files can change under it.
struct Held {
    root: PathBuf,
    paths: Vec<String>,
    from: Since,
    to: Option<Since>,
    /// Every file that was changed when the review was made, by [`differing`]. None when nobody could say.
    all: Option<BTreeMap<String, String>>,
    before: BTreeMap<String, String>,
    after: BTreeMap<String, String>,
}

impl Held {
    /// An error says which files are not what they were. Then nothing may be written.
    fn still(&self) -> Result<(), String> {
        let mut names = moved(&self.before, &record::versions(&self.root, &self.paths, Some(&self.from)));
        names.extend(moved(&self.after, &record::versions(&self.root, &self.paths, self.to.as_ref())));
        let mut unknown = None;
        if let Some(was) = &self.all {
            match differing(&self.root, &self.from, self.to.as_ref()) {
                Ok(now) => names.extend(moved(was, &now)),
                Err(e) => unknown = Some(format!("Kernel could not look for other changed files: {}", e.trim().trim_end_matches('.'))),
            }
        }
        match changed_words(names).or(unknown) {
            Some(why) => Err(why),
            None => Ok(()),
        }
    }
}

/// Every file that is not the same in both versions, with its version now, to hold a later look against. Of the last commit it is
/// the list that the review itself is made of, which a project without a commit has too. Since a checkpoint it can have more files
/// than the review: a file that Git does not know is in it also when nothing in it changed, so its name alone says too little.
fn differing(root: &Path, from: &Since, to: Option<&Since>) -> Result<BTreeMap<String, String>, String> {
    let files = if *from == Since::Commit && to.is_none() { machine::since_commit(&kernel::git::status(root)?) } else { release::changed(root, from, to)? };
    let paths: Vec<String> = files.into_iter().map(|f| f.path).collect();
    let versions = record::versions(root, &paths, to);
    Ok(with_versions(&paths, &versions))
}

/// Each of the files with its version. One that could not be read has an empty one, so that it is not left out.
fn with_versions(paths: &[String], versions: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    paths.iter().map(|p| (p.clone(), versions.get(p).cloned().unwrap_or_default())).collect()
}

/// The files whose version is not the same in both, or that only one of them has.
fn moved(was: &BTreeMap<String, String>, now: &BTreeMap<String, String>) -> Vec<String> {
    let gone_or_other = was.iter().filter(|(p, v)| now.get(*p) != Some(*v)).map(|x| x.0);
    gone_or_other.chain(now.keys().filter(|p| !was.contains_key(*p))).cloned().collect()
}

/// Without a full stop: the sentence around it has one.
fn changed_words(mut names: Vec<String>) -> Option<String> {
    names.sort();
    names.dedup();
    let told = match &names[..] {
        [] => return None,
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, more @ ..] => format!("{a}, {b} and {} more", more.len()),
    };
    Some(format!("{CHANGED}: {told}"))
}

#[derive(Default)]
pub struct Whole {
    pub machine: Option<Arc<Machine>>,
    /// The page is shown, not one file.
    pub on: bool,
    /// A person chose between the page and a file, so it stays with that.
    pub chosen: bool,
    /// The parts that changed, the old one over the new.
    pub solids: Vec<(String, gpui::Entity<quarter_kit::part::PartPage>)>,
    /// What the person decided about each file and finding, and where the changes came from.
    pub decided: Decided,
    pub reasons: BTreeMap<String, Vec<Reason>>,
    /// The versions of the files that this review is about.
    versions: BTreeMap<String, String>,
    /// Every file that was changed when this review was made, by [`differing`]. None when nobody could say.
    all: Option<BTreeMap<String, String>>,
    ticket: u64,
    /// The two versions that this is about.
    of: Option<(Since, Option<Since>)>,
    /// The finding that a reason is typed for.
    pub reason: Option<(String, Entity<Input>)>,
    /// The files that one click marked as kept, so that one click takes it back.
    marked: Vec<String>,
    /// How many more files of a part are shown than at first.
    longer: BTreeMap<&'static str, usize>,
    scroll: ScrollHandle,
}

impl Whole {
    /// Empty for another span. The ticket goes on, so an answer about the span before comes too late.
    pub fn clear(&mut self) {
        *self = Whole { ticket: self.ticket + 1, ..Whole::default() };
    }
}

impl Kernel {
    /// Reviews what changed since the picked checkpoint, or since the last commit when there is none.
    pub fn review_whole(&mut self, cx: &mut Context<Self>) {
        let ends = self.ends();
        let Some(p) = &mut self.project else { return };
        if let Some(r) = &p.release {
            let Some(from) = r.before.as_ref().and_then(|b| b.at.clone()) else { return };
            let of = (from, r.after.at.clone());
            // Two versions out of the history stay as they are. Only the folder moves on.
            if p.whole.of.as_ref() == Some(&of) && of.1.is_some() {
                return;
            }
            return self.review_span(of.0, of.1, None, cx);
        }
        let files: Vec<machine::Changed> = match (&ends, &p.detail) {
            (Some(_), Some(d)) => d
                .files
                .iter()
                .filter_map(|f| {
                    let state = match f.state {
                        FileState::Added => "added",
                        FileState::Deleted => "deleted",
                        FileState::Modified | FileState::TypeChanged | FileState::Other => "changed",
                        _ => return None,
                    };
                    Some(machine::Changed { path: f.path.clone(), state })
                })
                .collect(),
            (None, _) => p.around.git.as_ref().map(machine::since_commit).unwrap_or_default(),
            _ => return,
        };
        let (from, to) = match ends {
            Some((from, to)) => match (Since::named(&from), to.map(|t| Since::named(&t))) {
                (Some(f), None) => (f, None),
                (Some(f), Some(Some(t))) => (f, Some(t)),
                _ => return,
            },
            None => (Since::Commit, None),
        };
        self.review_span(from, to, Some(files), cx);
    }

    /// Makes the review again after a file changed. The list of changed files is asked for first: the one that is there is from
    /// before, and a review of it would leave the same file out again.
    fn review_again(&mut self, cx: &mut Context<Self>) {
        if self.project.as_ref().is_some_and(|p| p.release.is_some()) {
            return self.review_whole(cx);
        }
        self.read_git(true, cx);
        self.refresh_review(cx);
    }

    /// Reviews one span. Without a list of files, the two versions are compared here.
    fn review_span(&mut self, from: Since, to: Option<Since>, files: Option<Vec<machine::Changed>>, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        p.whole.of = Some((from.clone(), to.clone()));
        p.whole.ticket += 1;
        let (root, ticket) = (p.root.clone(), p.whole.ticket);
        let (top, ends) = (root.clone(), (from.clone(), to.clone()));
        let why = quarter_kit::prefs(cx).on("agent.why");
        let work = move || {
            // The checkpoints come with a list of the engine's, which is not made as the one that is held against later.
            let own = files.is_none() || from == Since::Commit;
            let files = files.map_or_else(|| release::changed(&root, &from, to.as_ref()), Ok)?;
            let all = if own { None } else { differing(&root, &from, to.as_ref()).ok() };
            let m = machine::review(&root, &files, &from, to.as_ref());
            let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
            let versions = record::versions(&root, &paths, to.as_ref());
            let all = if own { Some(with_versions(&paths, &versions)) } else { all };
            let decided = Decided::read(&root, &record::span(&root, &from, to.as_ref())).only_current(&versions, &m);
            let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
            let reasons = match (home, kernel::api::data_dir()) {
                (Some(h), Some(d)) if why => record::reasons(&root, &Threads::read(&h, &d, &root), &paths, record::began(&root, &from)),
                _ => BTreeMap::new(),
            };
            // What was asked after the second version has no part in it.
            let until = to.as_ref().map_or(u64::MAX, |t| record::began(&root, t));
            let reasons: BTreeMap<String, Vec<Reason>> = reasons.into_iter().filter_map(|(f, mut v)| { v.retain(|r| r.time <= until); (!v.is_empty()).then_some((f, v)) }).collect();
            Ok((m, decided, reasons, versions, all))
        };
        self.ask(cx, work, move |k, out: Result<_, String>, cx| {
            let (m, decided, reasons, versions, all) = match out {
                Ok(v) => v,
                Err(e) => {
                    if let Some(p) = k.project.as_mut().filter(|p| p.whole.ticket == ticket) {
                        p.whole.of = None;
                        if let Some(r) = &mut p.release { r.failed = Some(e) }
                    }
                    return;
                }
            };
            let changed = m.parts.iter().flat_map(|x| &x.pieces).filter(|f| f.state == "changed" && quarter_solid::reads(&f.path) && f.told.as_ref().is_some_and(|t| t.refused.is_none())).take(4);
            let solids: Vec<_> = changed.map(|f| {
                let page = k.part_page(&top, &f.path, Some(ends.clone()), cx);
                page.update(cx, |p, cx| {
                    p.bare = true;
                    p.view.update(cx, |v, _| (v.calm, v.hint) = (true, "Green is added, red is removed. Click a face to measure it. Ctrl and the wheel zoom.".into()));
                });
                (f.path.clone(), page)
            }).collect();
            let Some(p) = k.project.as_mut().filter(|p| p.whole.ticket == ticket) else { return };
            if !p.whole.chosen {
                p.whole.on = m.is_more_than_code() || !m.findings.is_empty();
            }
            (p.whole.machine, p.whole.solids, p.whole.decided, p.whole.reasons, p.whole.versions, p.whole.all) = (Some(Arc::new(m)), solids, decided, reasons, versions, all);
        });
    }

    fn decide(&mut self, f: impl FnOnce(&mut Decided), cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        f(&mut p.whole.decided);
        if let Err(e) = p.whole.decided.write(&p.root) {
            self.note("Decision not saved.", Some(e), false, None);
        }
        cx.notify();
    }

    /// Another name on the page, because the person said so. What they decided before keeps the name that it had.
    fn call_me(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        match Decided::call_me(&p.root, name) {
            Ok(()) => (p.whole.decided.me, p.whole.decided.other) = (name.into(), None),
            Err(e) => self.note("Name not saved.", Some(e), false, None),
        }
        cx.notify();
    }

    /// Keeps files as this review shows them, not as they may be by now.
    fn keep(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let Some(seen) = self.project.as_ref().map(|p| p.whole.versions.clone()) else { return };
        if let Some(p) = paths.iter().find(|p| !seen.contains_key(*p)) {
            self.tell("Not every file was marked as accepted.", Some(format!("Could not read {p}, so its version is unknown.")));
        }
        self.decide(move |d| paths.into_iter().for_each(|p| if let Some(v) = seen.get(&p) { d.set(p, Choice::Kept, v.clone()) }), cx);
    }

    /// Marks every file that has no decision yet, and remembers which, for Undo.
    fn keep_all(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.keep(paths.clone(), cx);
        if let Some(p) = &mut self.project {
            p.whole.marked = paths.into_iter().filter(|f| p.whole.decided.files.contains_key(f)).collect();
        }
    }

    fn unmark(&mut self, cx: &mut Context<Self>) {
        let Some(paths) = self.project.as_mut().map(|p| std::mem::take(&mut p.whole.marked)) else { return };
        self.decide(move |d| paths.iter().for_each(|f| if d.files.get(f).is_some_and(|m| m.choice == Choice::Kept) { d.files.remove(f); }), cx);
    }

    /// A file was put back, so it leaves the changes and stays in the record.
    pub fn decided_back(&mut self, paths: &[String], undone: bool, cx: &mut Context<Self>) {
        let paths = paths.to_vec();
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()).filter(|_| !paths.is_empty()) else { return };
        let mut now = record::versions(&root, &paths, None);
        self.decide(move |d| paths.into_iter().for_each(|p| if undone { d.files.remove(&p); } else { let v = now.remove(&p).unwrap_or_default(); d.set(p, Choice::PutBack, v); }), cx);
    }

    /// Takes a finding as it is, and asks for the reason, which goes on the page.
    fn accept(&mut self, title: String, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_reason(cx);
        let Some(p) = &mut self.project else { return };
        let Some(finding) = p.whole.machine.as_ref().and_then(|m| m.findings.iter().find(|f| f.key() == title)).cloned() else { return };
        let why = p.whole.decided.accepted(&finding).map(|f| f.why.clone()).unwrap_or_default();
        let input = cx.new(|cx| Input::new("Reason for accepting. Shown in the report.", self.theme.clone(), cx));
        input.update(cx, |i, cx| i.set(&why, cx));
        cx.subscribe(&input, |k: &mut Self, _, e, cx| if matches!(e, InputEvent::Enter { .. } | InputEvent::Escape) { k.keep_reason(cx) }).detach();
        window.focus(&input.read(cx).focus.clone(), cx);
        p.whole.reason = Some((title, input));
        self.decide(move |d| d.accept(&finding, &why), cx);
    }

    /// Keeps the reason that is being typed, whatever the person does next.
    pub fn keep_reason(&mut self, cx: &mut Context<Self>) {
        let Some((title, input)) = self.project.as_mut().and_then(|p| p.whole.reason.take()) else { return };
        let why = input.read(cx).text().to_string();
        // The reason belongs to what was accepted when the box was opened, also when the finding is another one by now.
        self.decide(move |d| if let Some(f) = d.fine.get_mut(&title) { f.why = why.trim().into() }, cx);
    }

    /// Makes the record of this review, away from the window, and hands it on. When a file has changed since the review
    /// was made, the review is made again instead: a page must not tell of one version and name another.
    fn with_record(&mut self, since: String, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, quarter_report::Report, String, Held, &mut Context<Self>) + 'static) {
        self.keep_reason(cx);
        let Some(p) = &self.project else { return };
        let (Some(m), Some((from, to))) = (p.whole.machine.clone(), p.whole.of.clone()) else { return };
        let (root, name, decided, reasons, versions, all) = (p.root.clone(), p.name.clone(), p.whole.decided.clone(), p.whole.reasons.clone(), p.whole.versions.clone(), p.whole.all.clone());
        let work = move || {
            let facts = release::facts(&root, &m, &from, to.as_ref());
            // Also a file that is not in the review counts, when it was changed since.
            if facts.after != versions || all.as_ref().is_some_and(|was| differing(&root, &from, to.as_ref()).is_ok_and(|now| now != *was)) {
                return None;
            }
            let by = decided.me.clone();
            let when = chrono::Local::now().format("%-d %B %Y, %H:%M").to_string();
            let r = Record { project: &name, span: &since, by: &by, when: &when, machine: &m, decided: &decided, reasons: &reasons, versions: &versions, facts: &facts };
            let (page, text) = (r.report(""), r.markdown());
            let paths = m.parts.iter().flat_map(|p| &p.pieces).map(|p| p.path.clone()).collect();
            Some((page, text, Held { root, paths, from, to, all, before: facts.before, after: facts.after }))
        };
        self.ask(cx, work, move |k, out, cx| match out {
            Some((report, text, held)) => then(k, report, text, held, cx),
            None => {
                k.tell(&format!("{CHANGED}."), Some("It is being updated now. Check it, then save it.".into()));
                k.review_again(cx);
            }
        });
    }

    fn write_report(&mut self, since: String, kind: As, cx: &mut Context<Self>) {
        self.with_record(since, cx, move |k, report, _, held, cx| {
            let Some(folder) = k.project.as_ref().map(|p| p.root.parent().unwrap_or(&p.root).to_path_buf()) else { return };
            let name = format!("{} {}", report.title, k.project.as_ref().and_then(|p| p.release.as_ref()?.span()).unwrap_or_default());
            let root = held.root.clone();
            keep_if(report, kind, &folder, name.trim(), |k: &mut Kernel| &mut k.saving, cx, move |_| held.still(), move |k, text, good, cx| k.said_of_report(text, None, good, &root, cx));
        });
    }

    /// Says how the saving of a report ended. When the files changed meanwhile, the review is made again.
    fn said_of_report(&mut self, text: String, detail: Option<String>, good: bool, root: &Path, cx: &mut Context<Self>) {
        let old = !good && (text.contains(CHANGED) || detail.as_ref().is_some_and(|d| d.contains(CHANGED)));
        let detail = if old { Some(format!("{} The review is being updated now. Check it, then save it.", detail.unwrap_or_default()).trim().to_string()) } else { detail };
        self.note(text, detail, good, None);
        if old && self.project.as_ref().is_some_and(|p| p.root == root) {
            self.review_again(cx);
        }
        cx.notify();
    }

    /// The same as Markdown, for a repository or a wiki.
    pub(crate) fn write_record(&mut self, since: String, cx: &mut Context<Self>) {
        self.with_record(since, cx, |k, _, text, held, cx| {
            let Some(root) = k.project.as_ref().map(|p| p.root.clone()) else { return };
            let rx = cx.prompt_for_new_path(&quarter_kit::save::dir(Some(&root)), Some(&format!("review-{}.md", chrono::Local::now().format("%Y-%m-%d"))));
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(asked))) = rx.await else { return };
                let to = quarter_kit::save::with_extension(asked.clone(), "md");
                // The dialog asked about the name as typed. With ".md" added it can be another file that is there: that
                // one was never asked about, so it is not written over (audit H8).
                let (file, name) = (to.clone(), to.display().to_string());
                let out = cx.background_spawn(async move {
                    if file != asked && file.exists() {
                        return Err(format!("{} is there already, and the save dialog asked only about {}. Choose another name.", file.display(), asked.display()));
                    }
                    held.still().map_err(|e| format!("{e}."))?;
                    std::fs::write(&file, text).map_err(|e| e.to_string())
                })
                .await;
                if out.is_ok() {
                    quarter_kit::save::used(&to);
                }
                this.update(cx, |k, cx| match out {
                    Ok(()) => k.said_of_report(format!("Wrote {name}."), None, true, &root, cx),
                    Err(e) => k.said_of_report("Report not saved.".into(), Some(e), false, &root, cx),
                })
                .ok();
            })
            .detach();
        });
    }

    /// Opens a file of the review at a line. What the folder has now can be another version than the one that was looked at.
    fn open_piece(&mut self, full: &std::path::Path, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let of = self.project.as_ref().and_then(|p| p.release.as_ref()).filter(|r| r.after.at.is_some()).map(|r| r.after.name.clone());
        if !full.is_file() {
            self.tell("This file is no longer in the folder.", of.map(|n| format!("The review is about {n}.")));
            return cx.notify();
        }
        self.open_file_at(full, line, 1, window, cx);
        if let Some(n) = of {
            self.note(format!("This is the current file, not the one in {n}. Lines may have moved."), None, true, None);
        }
    }

    /// The row above the changed files that opens the page.
    pub fn whole_row(&self, p: &Project, cx: &Context<Self>) -> Option<Div> {
        let t = &self.theme;
        let m = p.whole.machine.as_ref()?;
        let on = p.whole.on;
        Some(
            div().flex_none().px_2().pt_1p5().child(
                quarter_kit::reach(t, div().id("whole")).role(Role::Button).aria_label("All changes").aria_selected(on).flex().items_center().gap_2().h(px(34.)).px_2().rounded_md().cursor_pointer()
                    .when(on, |d| d.bg(c(t.surface_selected)))
                    .when(!on, |d| d.hover(|h| h.bg(c(t.surface_hover))))
                    .child(icon("columns-2", 16., c(t.action)))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child("All changes"))
                    .when(!m.findings.is_empty(), |d| d.child(div().flex().flex_none().items_center().gap_1().text_size(px(12.)).text_color(c(t.changed_ink)).child(icon("alert", 13., c(t.changed_edge))).child(m.findings.len().to_string())))
                    .on_click(cx.listener(|k, _, _, cx| {
                        if let Some(p) = &mut k.project {
                            (p.whole.on, p.whole.chosen) = (true, true);
                        }
                        cx.notify();
                    })),
            ),
        )
    }

    /// What the review is about, in the words that its page and its report have.
    pub fn review_span_text(&self, p: &Project) -> String {
        if let Some(r) = &p.release {
            return r.span().unwrap_or_default();
        }
        let Some((session, pick)) = p.session().zip(p.pick.as_ref()) else { return "since the last commit".into() };
        let title = session.checkpoints.iter().find(|x| x.n == pick.n).map(|x| checkpoint_title(x, &session.checkpoints)).unwrap_or_default();
        let first = session.checkpoints.iter().map(|k| k.n).min() == Some(pick.n);
        if p.span == Span::ThisStep && !first { format!("in: {title}") } else { format!("since: {title}") }
    }

    /// The review that is in front, when there is one to save.
    pub(crate) fn review_in_front(&self) -> Option<String> {
        let p = self.project.as_ref().filter(|p| p.tab == Tab::Changes && p.whole.machine.as_ref().is_some_and(|m| !m.parts.is_empty()))?;
        let shown = match &p.release {
            Some(r) => r.picking.is_none() && r.failed.is_none() && r.before.is_some(),
            None => matches!(p.problem, Some(Problem::NoEngine(_))) || (p.problem.is_none() && (p.whole.on || p.raw.as_ref().is_some_and(|r| r.sessions.is_empty()))),
        };
        shown.then(|| self.review_span_text(p))
    }

    /// Save report… and Export to Excel… of the File menu: of the page that is in front.
    pub fn save_report(&mut self, kind: As, cx: &mut Context<Self>) {
        if self.at_crash {
            self.keep_crash(kind, cx);
        } else if let Some(since) = self.review_in_front() {
            self.write_report(since, kind, cx);
        } else {
            self.tell("Nothing to save as a report here.", Some("A report is made from a hard fault analysis or from a review of changes. Open one of them first.".into()));
        }
        cx.notify();
    }

    pub fn whole_page(&self, p: &Project, since: &str, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let Some(m) = p.whole.machine.clone() else {
            return div().p_4().child(quarter_kit::busy(t, "kernel", self.jobs, cx)).into_any_element();
        };
        let files: usize = m.parts.iter().map(|p| p.pieces.len()).sum();
        let text = m.clone();
        let title = format!("Review of {}, {since}", p.name);
        let (done, all) = record::done(&m, &p.whole.decided);
        let span = since.to_string();
        let note = "This review compares names, not meaning. A part or net with a different name in the code is not found.".to_string();
        let open: Vec<String> = m.not_checked.iter().cloned().chain([note]).collect();
        // The place of that list among the parts of the page below, which has the same conditions.
        let at_open = 2 + usize::from(record::done(&m, &p.whole.decided).1 > 0) + usize::from(p.whole.decided.foreign.is_some()) + usize::from(p.whole.decided.other.is_some()) + m.parts.len() + usize::from(!m.notes.is_empty()) + usize::from(!record::put_back(&m, &p.whole.decided).is_empty()) + usize::from(!m.checked.is_empty());
        let head = div().flex().flex_none().items_center().gap_3()
            .child(
                div().flex_1().min_w_0()
                    .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(machine::heading(&m)))
                    .child(
                        div().flex().flex_wrap().gap_x_1().text_size(px(12.5)).text_color(c(t.ink_3))
                            .child(div().min_w_0().child(format!("{files} {} changed {since}. {}.", if files == 1 { "file" } else { "files" }, match m.findings.len() { 0 => "No findings".to_string(), 1 => "1 finding".into(), n => format!("{n} findings") })))
                            .child(
                                quarter_kit::reach(t, div().id("to-not-checked")).role(Role::Link).aria_label("Go to the list of what was not checked").cursor_pointer().text_color(c(t.action_soft_ink)).hover(|h| h.underline())
                                    .child(match open.len() { 1 => "1 item not checked".to_string(), n => format!("{n} items not checked") })
                                    .on_click(cx.listener(move |k, _, _, cx| {
                                        if let Some(p) = &k.project { p.whole.scroll.scroll_to_top_of_item(at_open) }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(button(t, "whole-excel", "Export to Excel…", None, Kind::Quiet, { let span = span.clone(); cx.listener(move |k, _, _, cx| k.write_report(span.clone(), As::Excel, cx)) }))
            .child(button(t, "whole-page-out", "Save report…", Some("file-text"), Kind::Primary, { let span = span.clone(); cx.listener(move |k, _, _, cx| k.write_report(span.clone(), As::Page, cx)) }));
        let also = div().flex().flex_none().gap_2()
            .child(button(t, "whole-copy", "Copy for a pull request", Some("copy"), Kind::Quiet, cx.listener(move |k, _, _, cx| k.copy(machine::letter(&text, &title), cx))))
            .child(button(t, "whole-record", "Save as Markdown…", None, Kind::Quiet, cx.listener(move |k, _, _, cx| k.write_record(span.clone(), cx))));
        let rest: Vec<String> = m.parts.iter().flat_map(|x| &x.pieces).map(|x| x.path.clone()).filter(|x| !p.whole.decided.files.contains_key(x)).collect();
        let back = record::put_back(&m, &p.whole.decided);
        let bar = (all > 0).then(|| {
            let part = done as f32 / all as f32;
            div().flex().flex_none().items_center().gap_3()
                .child(div().flex_1().h(px(6.)).rounded_full().bg(c(t.line)).overflow_hidden().child(div().h_full().w(gpui::relative(part)).rounded_full().bg(c(if done == all { t.added_edge } else { t.action }))))
                .child(div().flex_none().text_size(px(12.5)).text_color(c(t.ink_2)).child(format!("{done} of {all} decided{}", match back.len() { 0 => String::new(), n => format!(", {n} put back") })))
                .when(!rest.is_empty(), |d| d.child(button(t, "keep-rest", match rest.len() { 1 => "Accept the last one".to_string(), n if done == 0 => format!("Accept all {n}"), n => format!("Accept the other {n}") }, Some("check"), Kind::Quiet, cx.listener(move |k, _, _, cx| k.keep_all(rest.clone(), cx)))))
                .when(!p.whole.marked.is_empty(), |d| d.child(button(t, "unmark", "Undo", Some("undo-2"), Kind::Quiet, cx.listener(|k, _, _, cx| k.unmark(cx)))))
        });
        let quiet = |name: &str, list: &[String]| {
            div().flex().flex_col().flex_none().gap_1().child(small_title(t, name.to_string())).children(list.iter().take(24).map(|n| div().text_size(px(12.5)).text_color(c(t.ink_2)).child(n.clone()))).when(list.len() > 24, |d| d.child(div().text_size(px(12.5)).text_color(c(t.ink_3)).child(format!("{} more. The report lists all of them.", list.len() - 24))))
        };
        div().id("whole-page").flex().flex_col().flex_1().min_w_0().min_h_0().overflow_y_scroll().follows_focus().track_scroll(&p.whole.scroll).p_4().gap_4()
            .child(head)
            .children(bar)
            .children(p.whole.decided.foreign.as_ref().map(|f| div().flex_none().text_size(px(12.5)).text_color(c(t.changed_ink)).child(f.clone())))
            .children(p.whole.decided.other.clone().map(|name| {
                let words = format!("The report says \"Reviewed by {}\". The project's own Git settings give your name as {name}.", p.whole.decided.me);
                div().flex().flex_none().items_center().gap_2().child(div().flex_1().min_w_0().text_size(px(12.5)).text_color(c(t.ink_2)).child(words)).child(button(t, "call-me", format!("Use {name}"), None, Kind::Quiet, cx.listener(move |k, _, _, cx| k.call_me(&name, cx))))
            }))
            .when(m.findings.is_empty(), |d| d.child(div().flex_none().text_size(px(12.5)).text_color(c(t.ink_2)).child("No inconsistencies found in what is checked here: names of removed parts and nets, pin numbers, settings, flights and tests. This does not prove that everything is consistent.")))
            .when(!m.findings.is_empty(), |d| {
                d.child(div().flex().flex_col().flex_none().gap_2().children(m.findings.iter().enumerate().map(|(i, f)| {
                    let (fine, name) = (p.whole.decided.accepted(f).is_some(), f.key().to_string());
                    div().debug_selector(move || format!("finding {i}")).when(fine, |d| d.opacity(0.62)).flex().flex_col().flex_none().rounded_xl().bg(c(t.changed_bg)).overflow_hidden()
                        .child(
                            div().flex().items_start().gap_2().px_3().py_2().bg(c(t.changed_bg))
                                .child(div().pt(px(2.)).child(icon("alert", 16., c(t.changed_edge))))
                                .child(div().flex_1().min_w_0().child(div().font_weight(FontWeight::SEMIBOLD).child(f.title.clone())).child(div().text_size(px(12.5)).text_color(c(t.ink_2)).child(f.detail.clone())))
                                .child(button(t, ("fine", i), if fine { "Reopen" } else { "Accept" }, Some(if fine { "undo-2" } else { "check" }), Kind::Quiet, cx.listener(move |k, _, w, cx| { let name = name.clone(); if fine { if let Some(p) = &mut k.project { p.whole.reason = None } k.decide(move |d| _ = d.fine.remove(&name), cx) } else { k.accept(name, w, cx) } }))),
                        )
                        .children(p.whole.decided.accepted(f).map(|x| {
                            let line = div().flex().flex_none().items_center().gap_2().px_3().py_1p5();
                            match p.whole.reason.as_ref().filter(|r| r.0 == f.key()) {
                                Some((_, input)) => line.child(div().flex().flex_1().items_center().h(px(30.)).px_2().rounded_md().bg(crate::view::soft(t)).child(input.clone())).child(button(t, ("reason-keep", i), "Save", Some("check"), Kind::Quiet, cx.listener(|k, _, _, cx| k.keep_reason(cx)))),
                                None => {
                                    let name = f.key().to_string();
                                    line.child(div().flex_1().min_w_0().text_size(px(12.5)).child(record::accepted(x))).child(button(t, ("reason", i), if x.why.is_empty() { "Add reason" } else { "Edit reason" }, None, Kind::Quiet, cx.listener(move |k, _, w, cx| k.accept(name.clone(), w, cx))))
                                }
                            }
                        }))
                        .children(f.places.iter().enumerate().map(|(j, x)| {
                            let (full, line) = (p.root.join(&x.path), x.line);
                            quarter_kit::reach(t, div().id(SharedString::from(format!("place {i} {j}")))).role(Role::Button).aria_label(SharedString::from(x.at())).flex().items_center().gap_3().h(px(27.)).px_3().cursor_pointer().hover(|h| h.bg(c(t.surface_hover)))
                                .child(div().flex_none().max_w(px(300.)).truncate().text_size(px(12.5)).text_color(c(t.action_soft_ink)).child(x.at()))
                                .child(div().flex_1().min_w_0().truncate().font_family(t.font_mono).text_size(px(12.)).text_color(c(t.ink_2)).child(x.text.clone()))
                                .on_click(cx.listener(move |k, _, w, cx| k.open_piece(&full, Some(line), w, cx)))
                        }))
                        .when(f.more > 0, |d| d.child(div().px_3().pb_1p5().text_size(px(12.)).text_color(c(t.ink_3)).child(format!("And {} more.", f.more))))
                })))
            })
            // What only tells of a change comes after the files, and is no warning.
            .children(m.parts.iter().enumerate().map(|(i, x)| self.discipline(p, i, x, cx)))
            .when(!m.notes.is_empty(), |d| d.child(quiet("Notes", &m.notes)))
            .when(!back.is_empty(), |d| d.child(quiet("Put back", &back.iter().map(|b| b.to_string()).collect::<Vec<_>>())))
            .when(!m.checked.is_empty(), |d| d.child(quiet("Checked", &m.checked)))
            .child(quiet("Not checked", &open))
            .child(also)
            .into_any_element()
    }

    fn discipline(&self, p: &Project, i: usize, x: &Part, cx: &Context<Self>) -> Div {
        const MOST: usize = 12;
        const STEP: usize = 100;
        let t = &self.theme;
        let shown = MOST + p.whole.longer.get(x.name).copied().unwrap_or(0);
        let (name, left) = (x.name, x.pieces.len().saturating_sub(shown));
        div().flex().flex_col().flex_none().rounded_lg().overflow_hidden()
            .child(
                div().flex().items_center().gap_2().h(px(34.)).px_3().bg(c(t.surface_sunken))
                    .child(icon(app_icon(x.app), 17., c(t.action)))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(x.name))
                    .child(div().flex_1())
                    .child(div().text_size(px(12.)).text_color(c(t.ink_3)).child(x.pieces.len().to_string())),
            )
            .children(x.pieces.iter().take(shown).enumerate().map(|(j, f)| self.piece(p, i, j, f, cx)))
            .when(left > 0, |d| d.child(div().flex().px_3().py_1p5().child(button(t, ("longer", i), if left > STEP { format!("Show {STEP} of {left} more files") } else { format!("Show {left} more {}", if left == 1 { "file" } else { "files" }) }, Some("chevron-down"), Kind::Quiet, cx.listener(move |k, _, _, cx| {
                if let Some(p) = &mut k.project { *p.whole.longer.entry(name).or_default() += STEP }
                cx.notify();
            })))))
    }

    fn piece(&self, p: &Project, i: usize, j: usize, f: &Piece, cx: &Context<Self>) -> Div {
        const LINES: usize = 6;
        let t = &self.theme;
        let path = f.path.clone();
        let has_checkpoint = p.pick.is_some() && p.release.is_none();
        let full = p.root.join(&f.path);
        // Only a file that the last commit has, under the same name and not in a conflict, can go back to it.
        let back_to_commit = p.around.git.as_ref().and_then(|s| s.files.iter().find(|g| g.path == f.path)).is_some_and(|g| kernel::git::may_put_back(g).is_ok());
        let (name, ink) = file_icon(t, &f.path);
        let said = machine::said(f);
        let lines: Vec<_> = f.told.iter().flat_map(|x| &x.lines).filter(|l| l.sort != Sort::Look).collect();
        let word = |s: &str, ink: &'static str| div().min_w_0().truncate().font_family(t.font_mono).text_size(px(12.)).text_color(c(ink)).child(s.to_string());
        div().flex().flex_col().flex_none()
            .child(
                quarter_kit::reach(t, div().id(SharedString::from(format!("piece {i} {j}")))).role(Role::Button).aria_label(SharedString::from(f.path.clone())).flex().items_center().gap_2().h(px(30.)).px_3().cursor_pointer().hover(|h| h.bg(c(t.surface_hover)))
                    .child(icon(name, 15., ink))
                    .child(div().flex_none().max_w(px(360.)).truncate().child(f.path.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_color(c(t.ink_3)).child(said))
                    .child({
                        let (kept, name) = (p.whole.decided.files.get(&f.path).is_some_and(|m| m.choice == Choice::Kept) && !p.whole.decided.unsure.contains(&f.path), f.path.clone());
                        quarter_kit::reach(t, div().id(SharedString::from(format!("keep {i} {j}")))).role(Role::CheckBox).aria_label(SharedString::from(format!("Accept {}", f.path))).flex().flex_none().items_center().gap_1().h(px(22.)).px_1p5().rounded_md().text_size(px(12.)).when(kept, |d| d.text_color(c(t.added_ink))).when(!kept, |d| d.text_color(c(t.ink_2))).hover(|h| h.bg(c(t.surface_selected))).child(icon("check", 12., c(if kept { t.added_edge } else { t.ink_3 }))).child(if kept { "Accepted" } else { "Accept" })
                            .on_click(cx.listener(move |k, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(p) = &mut k.project { p.whole.marked.clear() }
                                if kept {
                                    let name = name.clone();
                                    k.decide(move |d| _ = d.files.remove(&name), cx);
                                } else {
                                    k.keep(vec![name.clone()], cx);
                                }
                            }))
                    })
                    .when(has_checkpoint && f.state != "added", |d| {
                        let (name, at) = (f.path.clone(), p.pick.as_ref().map(crate::state::Pick::name).unwrap_or_default());
                        d.child(quarter_kit::reach(t, div().id(SharedString::from(format!("back {i} {j}")))).debug_selector(move || format!("back {i} {j}")).role(Role::Button).aria_label(SharedString::from(format!("Put {} back", f.path))).flex().flex_none().items_center().gap_1().h(px(22.)).px_1p5().rounded_md().text_size(px(12.)).text_color(c(t.ink_2)).hover(|h| h.bg(c(t.surface_selected))).child(icon("undo-2", 12., c(t.ink_3))).child("Put back…").on_click(cx.listener(move |k, _, _, cx| {
                            cx.stop_propagation();
                            k.plan(at.clone(), vec![name.clone()], cx);
                        })))
                    })
                    // Without a checkpoint the way back is the last commit, after a question.
                    .when(p.pick.is_none() && p.release.is_none() && back_to_commit, |d| {
                        let to = full.clone();
                        d.child(quarter_kit::reach(t, div().id(SharedString::from(format!("back {i} {j}")))).debug_selector(move || format!("back {i} {j}")).role(Role::Button).aria_label(SharedString::from(format!("Put {} back to the last commit", f.path))).flex().flex_none().items_center().gap_1().h(px(22.)).px_1p5().rounded_md().text_size(px(12.)).text_color(c(t.ink_2)).hover(|h| h.bg(c(t.surface_selected))).child(icon("undo-2", 12., c(t.ink_3))).child("Put back…").on_click(cx.listener(move |k, _, w, cx| {
                            cx.stop_propagation();
                            k.ask_file_job(kernel::fileops::Job::PutBack(to.clone()), w, cx);
                        })))
                    })
                    .on_click(cx.listener(move |k, _, w, cx| {
                        if has_checkpoint {
                            k.pick_file(&path, cx);
                        } else {
                            k.open_piece(&full, None, w, cx);
                        }
                    })),
            )
            .children(lines.iter().take(LINES).map(|l| {
                let (before, after) = machine::apart(&l.before, &l.after);
                div().flex().items_center().gap_2().h(px(22.)).pl(px(36.)).pr_3()
                    .child(icon(match l.sort { Sort::Added => "plus", Sort::Removed => "minus", _ => "dot" }, 11., c(match l.sort { Sort::Added => t.added_edge, Sort::Removed => t.removed_edge, _ => t.changed_edge })))
                    .child(div().flex_none().w(px(150.)).truncate().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).child(l.what.clone()))
                    .child(div().flex_none().w(px(84.)).truncate().text_size(px(12.)).text_color(c(t.ink_3)).child(if l.field == quarter_explain::PLAIN { String::new() } else { l.field.clone() }))
                    .when(!l.before.is_empty(), |d| d.child(word(&before, t.removed_ink)))
                    .when(!l.before.is_empty() && !l.after.is_empty(), |d| d.child(icon("arrow-right", 11., c(t.ink_3))))
                    .when(!l.after.is_empty(), |d| d.child(word(&after, t.added_ink)))
            }))
            .children(p.whole.solids.iter().find(|s| s.0 == f.path).map(|s| div().flex_none().h(px(330.)).mx_3().my_2().rounded_lg().overflow_hidden().child(s.1.clone())))
            .children(p.whole.reasons.get(&f.path).into_iter().flatten().rev().take(2).map(|r| div().flex().items_start().gap_1p5().pl(px(36.)).pr_3().py_0p5().text_size(px(12.)).text_color(c(t.ink_2)).child(div().pt(px(2.)).child(icon("message-square", 12., c(t.action)))).child(div().flex_1().min_w_0().child(format!("Asked of {}: {}", r.agent, r.asked)))))
            .when(lines.len() > LINES, |d| d.child(div().pl(px(36.)).pb_1().text_size(px(12.)).text_color(c(t.ink_3)).child(format!("And {} more.", lines.len() - LINES))))
    }
}

#[cfg(test)]
mod held_tests {
    use super::*;

    fn at(files: &[(&str, &str)]) -> BTreeMap<String, String> {
        files.iter().map(|(p, v)| (p.to_string(), v.to_string())).collect()
    }

    #[test]
    fn a_file_with_another_version_or_none_is_moved() {
        let was = at(&[("a.c", "1"), ("b.c", "2"), ("c.c", "gone")]);
        assert_eq!(moved(&was, &was.clone()), Vec::<String>::new());
        // b.c was written, c.c came back and cannot be read, and d.c can be read now.
        assert_eq!(moved(&was, &at(&[("a.c", "1"), ("b.c", "9"), ("d.c", "4")])), ["b.c", "c.c", "d.c"]);
    }

    #[test]
    fn the_words_name_what_changed_since_the_review() {
        let said = |names: &[&str]| changed_words(names.iter().map(|n| n.to_string()).collect());
        assert_eq!(said(&[]), None);
        assert_eq!(said(&["a.c", "a.c"]).as_deref(), Some("Files changed since this review was made: a.c"));
        assert_eq!(said(&["c.c", "b.c", "a.c"]).as_deref(), Some("Files changed since this review was made: a.c, b.c and 1 more"));
    }

    /// A file that is not in the review changes, of a review since the last commit, since a checkpoint and in a project without a
    /// commit. It is named. When it is as it was, the review holds again.
    #[test]
    fn a_file_outside_the_review_that_changes_is_named() {
        use crate::filejobs::hands;
        let commit = |dir: &Path| {
            std::fs::write(dir.join("b.c"), "int b;\n").unwrap();
            hands::git(dir, &["add", "-A"]);
            hands::git(dir, &["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "second"]);
            hands::git(dir, &["update-ref", "refs/quarter/undo/s/1", "HEAD"]);
            std::fs::write(dir.join("a.c"), "int a;\nint a2;\n").unwrap();
        };
        let held = |dir: &Path, from: Since| {
            let paths = vec!["a.c".to_string()];
            let (before, after) = (record::versions(dir, &paths, Some(&from)), record::versions(dir, &paths, None));
            let all = differing(dir, &from, None).expect("Git answers");
            Held { root: dir.into(), paths, from, to: None, all: Some(all), before, after }
        };
        let dir = hands::repo("held-others");
        commit(&dir);
        for from in [Since::Commit, Since::named("s/1").unwrap()] {
            let h = held(&dir, from);
            assert_eq!(h.still(), Ok(()));
            std::fs::write(dir.join("b.c"), "int b;\nint b2;\n").unwrap();
            assert_eq!(h.still(), Err("Files changed since this review was made: b.c".into()));
            std::fs::write(dir.join("b.c"), "int b;\n").unwrap();
            assert_eq!(h.still(), Ok(()));
        }
        // u.c is in the checkpoint and Git does not know it, so it counts as changed with the same bytes too. It is not in the
        // review. Before, only its name was held, and a new text in it went by.
        std::fs::write(dir.join("u.c"), "int u;\n").unwrap();
        hands::git(&dir, &["add", "u.c"]);
        let tree = hands::git(&dir, &["write-tree"]);
        let point = hands::git(&dir, &["-c", "user.name=T", "-c", "user.email=t@e.com", "commit-tree", &tree, "-p", "HEAD", "-m", "point"]);
        hands::git(&dir, &["update-ref", "refs/quarter/undo/s/2", &point]);
        hands::git(&dir, &["rm", "-q", "--cached", "u.c"]);
        let h = held(&dir, Since::named("s/2").unwrap());
        assert!(h.all.as_ref().is_some_and(|a| a.contains_key("u.c")), "{:?}", h.all);
        assert_eq!(h.still(), Ok(()));
        std::fs::write(dir.join("u.c"), "int u;\nint u2;\n").unwrap();
        assert_eq!(h.still(), Err("Files changed since this review was made: u.c".into()));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());

        let dir = hands::project("held-no-commit");
        hands::git(&dir, &["init", "-q", "-b", "main"]);
        let was = differing(&dir, &Since::Commit, None).expect("a project without a commit has changes too");
        std::fs::write(dir.join("b.c"), "int b;\n").unwrap();
        let now = differing(&dir, &Since::Commit, None).unwrap();
        assert_eq!(moved(&was, &now), ["b.c"]);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The review since the last commit has a.c. Another program writes a second file while the save dialog is open, or before Save
    /// is pressed. The report without that file is not written, and the review that is made again has it.
    #[gpui::test]
    fn a_review_since_the_last_commit_is_not_saved_without_a_file_that_changed_meanwhile(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands;
        let dir = hands::repo("review-others");
        for f in ["b0.c", "b1.c", "c0.c", "c1.c"] {
            std::fs::write(dir.join(f), "int x;\n").unwrap();
        }
        hands::git(&dir, &["add", "-A"]);
        hands::git(&dir, &["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "second"]);
        std::fs::write(dir.join("a.c"), "int a;\nint b;\n").unwrap();
        let (k, cx) = hands::open(cx, &dir);
        let reviewed = |cx: &mut gpui::VisualTestContext, file: &str| {
            for _ in 0..100 {
                cx.run_until_parked();
                if k.read_with(cx, |k, _| k.project.as_ref().and_then(|p| p.whole.machine.as_ref()).is_some_and(|m| m.parts.iter().flat_map(|p| &p.pieces).any(|f| f.path == file))) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!("the review does not have {file}");
        };
        let edit = |file: &str| std::fs::write(dir.join(file), "int x;\nint y;\n").unwrap();
        let said = |cx: &mut gpui::VisualTestContext| k.read_with(cx, |k, _| k.notice.as_ref().map(|n| format!("{} {}", n.text, n.detail.clone().unwrap_or_default()))).unwrap_or_default();
        reviewed(cx, "a.c");
        for (i, excel) in [true, false].into_iter().enumerate() {
            let to = dir.parent().unwrap().join(if excel { "review.xlsx" } else { "review.md" });
            let press = |cx: &mut gpui::VisualTestContext| {
                k.update(cx, |k, cx| {
                    k.notice = None;
                    if excel { k.write_report("since the last commit".into(), As::Excel, cx) } else { k.write_record("since the last commit".into(), cx) }
                });
                cx.run_until_parked();
            };
            let choose = |cx: &mut gpui::VisualTestContext| {
                cx.simulate_new_path_selection(|_| Some(to.clone()));
                cx.run_until_parked();
            };
            let (b, c) = (format!("b{i}.c"), format!("c{i}.c"));
            press(cx);
            edit(&b);
            choose(cx);
            let words = said(cx);
            assert!(words.contains("ot saved") && words.contains(&format!("{CHANGED}: {b}.")), "{words}");
            assert!(!to.exists(), "the review without {b} was written");
            reviewed(cx, &b);

            edit(&c);
            press(cx);
            assert!(!cx.did_prompt_for_new_path(), "it asks where to save a review without {c}");
            assert!(said(cx).starts_with(CHANGED), "{}", said(cx));
            reviewed(cx, &c);

            press(cx);
            choose(cx);
            assert!(to.exists(), "{}", said(cx));
        }
        let text = std::fs::read_to_string(dir.parent().unwrap().join("review.md")).unwrap();
        assert!(["a.c", "b0.c", "c0.c", "b1.c", "c1.c"].iter().all(|f| text.contains(f)), "{text}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

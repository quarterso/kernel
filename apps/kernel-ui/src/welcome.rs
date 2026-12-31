//! The start page: pick a project, set how Kernel looks, learn the keys. Closing a project comes back here.

use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, Div, FontWeight, Role, SharedString, Stateful, Window, div, prelude::*, px, relative};
use quarter_kit::FollowsFocus;
use quarter_kit::dock;
use quarter_kit::{Kind, appear, button, c, icon, icon_button, key_text, scale, small_title};

use quarter_kit::input::{Input, InputEvent};
use crate::state::{Dialog, Kernel};

/// All repositories of one folder, and what of their pull requests needs the person, once that was asked.
pub struct Fleet {
    pub folder: PathBuf,
    /// `None` while Git is still asked.
    pub repos: Option<Vec<kernel::fleet::Repo>>,
    /// `None` until the person asks; then the answer of each repository on GitHub.
    pub waiting: Option<Vec<kernel::fleet::Waiting>>,
    pub reading: bool,
    /// The folded group of detached checkouts with nothing of their own is open.
    pub detached_open: bool,
    /// "Fetch all" was pressed and has not finished.
    pub fetching: bool,
    /// "Fetch all" would run the programs of these repositories, and the person has not said yes to them yet. The
    /// question is on the page until they answer.
    pub asking: Option<Vec<PathBuf>>,
    /// What the look left out: more repositories than it takes, linked folders.
    pub notes: Vec<String>,
    /// What the last "Fetch all" did, in words.
    pub fetch_said: Option<String>,
    /// Checks that fail on many pull requests at once, which the person opened to see which ones.
    pub opened: std::collections::HashSet<String>,
    /// A pull request read here, file by file, in place of the table.
    pub pr: Option<PrView>,
}

pub struct PrView {
    pub repo: String,
    /// Which repository's folder and which number: an answer for another one is not shown here.
    pub key: kernel::fleet::PrKey,
    pub n: u64,
    pub title: String,
    pub url: String,
    /// `None` while `gh` is asked. Each file with its rows, coloured.
    pub files: Option<Result<Vec<(kernel::hosting::PrFile, Vec<crate::diff::DiffRow>)>, String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Projects,
    Examples,
    Learn,
}

/// What a person reads when the checkpoint engine is missing or did not start: what is off and what still works. The
/// words of the engine itself name tools that a person never installs, so they are only ever copied.
pub const ENGINE_GAP: &str = "Checkpoints are off. Checkpoints and put back need a separate Quarter engine that is missing here or did not start. It is not part of the open-source Kernel. Editing, Git and reviews still work.";

/// What does not work while the checkpoint engine is missing, in plain words. The engine is a program that runs when a
/// checkpoint, a review of a session or a put-back is asked for, so nothing shows while it works, or while it has not been asked.
pub fn engine_gap(engine: &Option<Result<String, String>>) -> Option<String> {
    matches!(engine, Some(Err(_))).then(|| ENGINE_GAP.to_string())
}

/// The folder name `git clone` makes for an address.
pub fn clone_name(url: &str) -> Option<String> {
    let last = url.trim().trim_end_matches(['/', '\\']).rsplit(['/', ':', '\\']).next()?;
    let name = last.strip_suffix(".git").unwrap_or(last);
    (!name.is_empty() && !name.starts_with('.') && !name.starts_with('-')).then(|| name.to_string())
}

/// Whether the text can be an address Git clones from: a web or SSH address, `user@host:path`, or a folder.
fn looks_like_git_address(url: &str) -> bool {
    let u = url.trim();
    let drive = u.len() > 2 && u.as_bytes()[1] == b':' && u.as_bytes()[0].is_ascii_alphabetic() && matches!(u.as_bytes()[2], b'\\' | b'/');
    !u.starts_with('-') && !u.contains(char::is_whitespace)
        && (u.contains("://") || (u.contains('@') && u.contains(':')) || u.starts_with(['/', '.', '~']) || drive)
}

/// The grey line under the address of Clone: what will happen, or why the next button is not there. None while empty.
pub fn clone_hint(url: &str) -> Option<String> {
    let u = url.trim();
    if u.is_empty() {
        return None;
    }
    match clone_name(u) {
        Some(name) if looks_like_git_address(u) => Some(format!("Will clone into a folder named {name}.")),
        _ => Some("This does not look like a Git address. One looks like https://github.com/owner/project or git@github.com:owner/project.git".into()),
    }
}

thread_local! {
    /// The days of the recent list that the person folded away.
    static FOLDED: std::cell::RefCell<std::collections::HashSet<String>> = Default::default();
}

/// What a recent entry is: its icon and its word.
fn kind(p: &Path) -> (&'static str, &'static str) {
    if p.is_dir() {
        return if p.join(".git").exists() { ("git-branch", "Git project") } else { ("folder", "Folder") };
    }
    match p.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
        Some("elf" | "axf") => ("cpu", "Program"),
        Some("c" | "h" | "cpp" | "rs" | "py" | "go" | "js" | "ts") => ("file-code", "Source file"),
        _ => ("file", "File"),
    }
}

const GAP: f32 = 12.;

impl Kernel {
    /// The one rail at the left of the start, the examples, Learn and the hard fault: the places, and Settings at its
    /// foot, as in every app.
    pub fn start_rail(&self, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let crash = self.at_crash && self.crash.is_some();
        let nav = |page: Page, name: &'static str, label: &'static str| {
            quarter_kit::pieces::rail_item(t, label, name, label, !crash && self.page == page, cx.listener(move |k, _, _, cx| {
                if k.at_crash {
                    k.leave_crash(cx);
                }
                k.page = page;
                cx.notify();
            }))
            .into_any_element()
        };
        // With a project open the start pages cannot be shown: the one way from the hard fault page is back to the project.
        let mut top = if self.project.is_some() {
            vec![quarter_kit::pieces::rail_item(t, "rail-project", "folder-open", "Back to project", false, cx.listener(|k, _, _, cx| k.leave_crash(cx))).into_any_element()]
        } else {
            vec![nav(Page::Projects, "house", "Start"), nav(Page::Examples, "layout-grid", "Examples"), nav(Page::Learn, "book-open", "Learn")]
        };
        top.push(quarter_kit::pieces::rail_item(t, "Hard fault", "bug", "Analyze a hard fault", crash, cx.listener(|k, _, _, cx| k.open_crash(cx))).into_any_element());
        quarter_kit::pieces::rail(
            t,
            top,
            [quarter_kit::pieces::rail_item(t, "rail-settings", "settings", "Settings", false, cx.listener(|k, _, _, cx| k.open_settings("look", cx))).into_any_element()],
        )
    }

    pub fn welcome(&self, window: &Window, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        // Only the version is said at the bottom left. A missing engine is one toast and a dot in the status bar of a project.
        let version = quarter_kit::status::build_label();
        let rail = self.start_rail(cx);
        let id = match self.page {
            Page::Projects => "page-projects",
            Page::Examples => "page-examples",
            Page::Learn => "page-learn",
        };
        let page = match self.page {
            Page::Projects => self.projects(window, cx),
            Page::Examples => self.examples_page(cx),
            Page::Learn => self.learn_page(),
        };
        div()
            .flex()
            .flex_1()
            .w_full()
            .min_w_0()
            .min_h_0()
            .bg(c(t.bg))
            .child(rail)
            .child(
                div().flex().flex_col().flex_1().min_w_0().min_h_0()
                    .child(div().flex().flex_col().flex_1().min_w_0().min_h_0().child(appear(div().flex().flex_col().flex_1().min_w_0().min_h_0().child(page), id)))
                    .child(div().id("status-build").flex().flex_none().px(px(quarter_kit::scale::S5)).py(px(quarter_kit::scale::S2)).text_size(px(quarter_kit::scale::NOTE)).text_color(c(t.ink_3)).child(version)),
            )
    }

    /// The calm start: New, Open and the recent projects by day. The table of repositories takes its place when asked.
    fn projects(&self, _window: &Window, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        if let Some(f) = &self.fleet {
            return div().flex().flex_col().flex_1().min_w_0().min_h_0().p(px(quarter_kit::scale::S5)).child(self.fleet_card(f, cx)).into_any_element();
        }
        // The same start as every app: the heading Start, one line, the main button in blue and the others grey.
        let actions = [
            button(t, "open", "Open folder…", Some("folder-open"), Kind::Primary, cx.listener(|k, _, _, cx| k.choose_folder(cx))).into_any_element(),
            button(t, "clone", "Clone…", Some("git-fork"), Kind::Quiet, cx.listener(|k, _, w, cx| k.ask_clone(w, cx))).into_any_element(),
            button(t, "new", "New…", Some("folder-plus"), Kind::Quiet, cx.listener(|k, _, _, cx| k.new_project(cx))).into_any_element(),
            button(t, "worked-example", "Try the worked example", Some("flask-conical"), Kind::Quiet, cx.listener(|k, _, _, cx| k.open_worked_example(cx))).debug_selector(|| "worked-example".into()).into_any_element(),
        ];
        // A new person has no folder to open again, so the way in stands here, on a row of its own under the buttons.
        let examples = self.shown().is_empty().then(|| {
            div().debug_selector(|| "start-examples".into()).flex().flex_col().w_full().pt(px(quarter_kit::scale::S4)).gap(px(quarter_kit::scale::S2))
                .child(div().text_size(px(scale::LABEL)).font_weight(FontWeight::MEDIUM).text_color(c(t.ink_2)).child("Open one"))
                .child(self.open_one(false, cx))
                .into_any_element()
        });
        quarter_kit::pieces::welcome_with(t, "Explain a chip's crash from its registers and ELF, or open a folder with code to build, run and test.", actions.into_iter().chain(examples), self.recent_list(cx)).into_any_element()
    }

    /// The projects opened lately, by day: its kind and its last two folders under the name. What is not found right now
    /// is named and kept, never dropped.
    fn recent_list(&self, cx: &Context<Self>) -> AnyElement {
        use chrono::{DateTime, Local};
        use quarter_kit::pieces::{by_day, day_head, day_name, list_row, short_place, short_time};
        let t = &self.theme;
        let today = Local::now().date_naive();
        let (mut found, mut gone): (Vec<(PathBuf, DateTime<Local>)>, Vec<PathBuf>) = (vec![], vec![]);
        for p in self.shown() {
            match std::fs::metadata(&p).and_then(|m| m.modified()) {
                Ok(m) => found.push((p, m.into())),
                Err(_) => gone.push(p),
            }
        }
        let mut col: Vec<AnyElement> = vec![];
        let forget = |id: (&'static str, usize), p: PathBuf, cx: &Context<Self>| {
            let group = SharedString::from(format!("{} {}", id.0, id.1));
            div().invisible().group_hover(group, |s| s.visible()).child(icon_button(t, id, "x", "Remove from this list", false, cx.listener(move |k, _, _, cx| {
                cx.stop_propagation();
                k.forget_folder(&p);
                cx.notify();
            })))
        };
        for (n, (day, list)) in by_day(found).into_iter().enumerate() {
            let name = day_name(day, today);
            let (folded, key) = (FOLDED.with(|f| f.borrow().contains(&name)), name.clone());
            col.push(day_head(t, ("recent-day", n), name, !folded, move |_, w, _| {
                FOLDED.with(|f| {
                    let mut f = f.borrow_mut();
                    if !f.remove(&key) {
                        f.insert(key.clone());
                    }
                });
                w.refresh();
            }).into_any_element());
            if !folded {
                let mut cards: Vec<AnyElement> = vec![];
                for (i, (p, when)) in list.into_iter().enumerate() {
                    let (mark, what) = kind(&p);
                    // One grey line: where it is, the branch, what changed. The whole path is in the tooltip.
                    let mut parts: Vec<String> = vec![];
                    let place = short_place(&p);
                    if !place.is_empty() {
                        parts.push(place);
                    }
                    match kernel::project::branch(&p) {
                        Some(b) => parts.push(b),
                        None if parts.is_empty() => parts.push(what.to_string()),
                        None => {}
                    }
                    if let Some(g) = self.glances.get(&p).filter(|g| g.changed > 0) {
                        parts.push(format!("{} changed", g.changed));
                    }
                    let title = p.file_name().map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
                    let (open, full, theme, gone_p) = (p.clone(), SharedString::from(p.display().to_string()), t.clone(), p.clone());
                    cards.push(quarter_kit::pieces::info_card(t, ("recent", n * 100 + i), mark, title, parts.join("  \u{b7}  "), short_time(when, today))
                        .relative()
                        .group(SharedString::from(format!("forget {}", n * 100 + i)))
                        .tooltip(move |_, cx| quarter_kit::tip(full.clone(), &theme, cx))
                        .child(div().absolute().bottom(px(6.)).right(px(6.)).child(forget(("forget", n * 100 + i), gone_p, cx)))
                        .on_click(cx.listener(move |k, _, _, cx| k.open_folder(&open, cx)))
                        .into_any_element());
                }
                col.push(div().flex().flex_wrap().gap(px(GAP)).children(cards).into_any_element());
            }
            col.push(div().h(px(16.)).into_any_element());
        }
        if !gone.is_empty() {
            col.push(div().flex().items_center().h(px(32.)).font_weight(FontWeight::SEMIBOLD).child("Not found right now").into_any_element());
            for (i, p) in gone.into_iter().enumerate() {
                let title = p.file_name().map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
                let (full, theme, gone_p) = (SharedString::from(p.display().to_string()), t.clone(), p.clone());
                col.push(
                    list_row(t, ("gone", i), "alert", title, format!("Kept in the list, in {}", short_place(&p)), "")
                        .group(SharedString::from(format!("forget-gone {i}")))
                        .tooltip(move |_, cx| quarter_kit::tip(full.clone(), &theme, cx))
                        .child(forget(("forget-gone", i), gone_p, cx))
                        .into_any_element(),
                );
            }
        }
        if col.is_empty() {
            col.push(div().pt(px(8.)).text_color(c(t.ink_2)).child("Folders you open are listed here, by day. No code at hand? Try the worked example: it needs no Git, no compiler and no board.").into_any_element());
        }
        let nearby = (!self.nearby.is_empty()).then(|| {
            quarter_kit::look::card(t).flex().flex_col().flex_none().mb(px(16.)).p(px(quarter_kit::scale::S3)).gap_1()
                .child(small_title(t, format!("Found {}. Add the ones you want", self.nearby.len())))
                .children(self.nearby.iter().enumerate().map(|(i, x)| {
                    let add = x.clone();
                    div().flex().flex_none().items_center().gap_2().h(px(32.))
                        .child(icon("folder", 14., c(t.ink_2)))
                        .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(x.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(c(t.ink_3)).child(x.display().to_string()))
                        .child(button(t, ("near", i), "Add", Some("plus"), Kind::Quiet, cx.listener(move |k, _, _, cx| {
                            k.nearby.retain(|p| p != &add);
                            k.keep_folder(&add);
                            k.look_at_recent(cx);
                            cx.notify();
                        })))
                }))
        });
        div().flex().flex_col().children(nearby).children(col).into_any_element()
    }

    /// The samples of "Open one": all of them on the examples page, and the drone and the C program on the start page while
    /// Recent is empty. There the worked example of a crash (`crash`) is a button already.
    fn open_one(&self, crash: bool, cx: &Context<Self>) -> Div {
        use quarter_kit::pieces::tile_card;
        let t = &self.theme;
        div().flex().flex_wrap().gap(px(quarter_kit::scale::S4))
            .when(crash, |d| d.child(tile_card(t, "ex-crash", "Worked example: explain a crash", "A made-up crash to its line, a saved report, size by function and pins. Needs nothing installed.", "bug").on_click(cx.listener(|k, _, _, cx| k.open_worked_example(cx)))))
            .when(crash, |d| d.child(tile_card(t, "ex-noboard", "Firmware with no board", "Run it in QEMU, debug it, find its fault and read its registers. Needs QEMU, make and arm-none-eabi-gcc.", "cpu").on_click(cx.listener(|k, _, _, cx| k.open_board_example(cx)))))
            .child(tile_card(t, "ex-quad", "Review a small drone", "Board, firmware, frame and flight changed. See what no longer fits. Needs Git.", "columns-2").debug_selector(|| "ex-quad".into()).on_click(cx.listener(|k, _, _, cx| k.open_quad(cx))))
            .child(tile_card(t, "ex-sample", "Try the sample", "A small C program with a Makefile. Build it, change it, see what changed. Needs Git, and make and clang to build.", "flask-conical").on_click(cx.listener(|k, _, _, cx| k.open_sample(cx))))
    }

    /// Examples and the other ways to begin, behind their place on the rail.
    fn examples_page(&self, cx: &Context<Self>) -> AnyElement {
        use quarter_kit::pieces::{examples_page, group_title, tile_card};
        let t = &self.theme;
        let grid = || div().flex().flex_wrap().gap(px(quarter_kit::scale::S4));
        let body = div()
            .child(group_title(t, "Open one"))
            .child(self.open_one(true, cx))
            .child(group_title(t, "Other ways to begin"))
            .child(grid()
                .child(tile_card(t, "begin-find", "Find projects in a folder", "Pick a folder. Kernel lists the projects with Git in it.", "search").on_click(cx.listener(|k, _, _, cx| k.look_for_projects(cx))))
                .child(tile_card(t, "begin-crash", "Analyze a hard fault", "Your own crash: the registers from its log, and the ELF file of that build.", "bug").on_click(cx.listener(|k, _, _, cx| k.open_crash(cx)))))
            .children((!self.tables.is_empty()).then(|| {
                div().child(group_title(t, "All repositories of a folder")).child(grid().children(self.tables.iter().take(3).enumerate().map(|(i, f)| {
                    let (folder, name) = (f.clone(), f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.display().to_string()));
                    tile_card(t, ("table", i), name, f.display().to_string(), "folder").on_click(cx.listener(move |k, _, _, cx| {
                        k.page = Page::Projects;
                        k.survey(folder.clone(), cx)
                    }))
                })))
            }));
        examples_page(t, "Open one and look around. Nothing leaves this computer.", body).into_any_element()
    }

    /// Five steps and the keys worth knowing: one centred column.
    fn learn_page(&self) -> AnyElement {
        let t = &self.theme;
        let key = |id: &str, text: &'static str| {
            let key = self.keys.iter().find(|b| b.command == id).map(|b| key_text(&b.keys)).unwrap_or_default();
            div().flex().items_center().justify_between().h(px(40.)).child(text).child(div().flex().items_center().h(px(24.)).px(px(10.)).rounded(px(8.)).bg(c(quarter_kit::tokens::colour(t, "pill"))).font_family(t.font_mono).text_size(px(12.)).text_color(c(t.ink_2)).child(key))
        };
        let step = |n: &'static str, title: &'static str, text: &'static str| {
            div().flex().items_center().gap(px(12.)).py(px(8.))
                .child(div().flex().flex_none().items_center().justify_center().size(px(40.)).rounded(px(10.)).bg(c(quarter_kit::tokens::colour(t, "fill"))).font_weight(FontWeight::SEMIBOLD).child(n))
                .child(div().flex().flex_col().flex_1().min_w_0().child(div().font_weight(FontWeight::SEMIBOLD).child(title)).child(div().text_size(px(scale::LABEL)).text_color(c(t.ink_2)).child(text)))
        };
        div().id("learn").flex().flex_col().flex_1().min_w_0().min_h_0().overflow_y_scroll().follows_focus().items_center().px(px(40.)).pt(px(72.)).pb(px(40.)).child(
            div().flex().flex_col().w_full().max_w(px(640.))
                .child(div().text_size(px(24.)).line_height(relative(1.2)).font_weight(FontWeight::SEMIBOLD).child("Learn"))
                .child(div().pt(px(8.)).text_color(c(t.ink_2)).child("Your first minutes in Kernel. New here? Step 1 needs nothing else installed."))
                .child(div().pt(px(20.)).flex().flex_col().gap(px(8.))
                    .child(step("1", "Try the worked example", "It is on the Start page. From a crash to its line, and a saved report."))
                    .child(step("2", "Open a folder", "Any folder with code. Kernel finds its tasks and puts them under Run."))
                    .child(step("3", "Start Claude Code", "It runs on the right, with your own login. If it is not installed, the panel says where to get it."))
                    .child(step("4", "Read what it did", "Every turn is on the timeline. Pick one to see its changes, line by line."))
                    .child(step("5", "Put it back", "One file or everything. This needs a project with Git. Your files are saved first, so you can redo.")))
                .child(div().pt(px(44.)).pb(px(8.)).text_size(px(scale::TITLE)).font_weight(FontWeight::SEMIBOLD).child("Keys worth knowing"))
                .child(key("file.quick-open", "Find a file, command or function"))
                .child(key("search.files", "Search in all files"))
                .child(key("view.terminal", "Terminal"))
                .child(key("view.agent", "Coding agent"))
                .child(key("edit.next-occurrence", "Select the next match too"))
                .child(key("edit.comment", "Turn lines into comments"))
                .child(key("checkpoint.take", "Take a checkpoint")),
        ).into_any_element()
    }

    // ---------- all repositories of a folder

    /// Asks Git about every repository in `folder` and shows them as one table on the start page.
    pub fn survey(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.remember_table(&folder);
        // The table is on the first page: asked for from Examples, it was made and not seen.
        self.page = Page::Projects;
        self.fleet = Some(Fleet { folder: folder.clone(), repos: None, waiting: None, reading: false, detached_open: false, fetching: false, asking: None, notes: vec![], fetch_said: None, opened: Default::default(), pr: None });
        let same = folder.clone();
        self.ask(cx, move || kernel::fleet::survey_report(&folder), move |k, s, _| {
            if let Some(f) = k.fleet.as_mut().filter(|f| f.folder == same) {
                (f.repos, f.notes) = (Some(s.repos), s.notes);
            }
        });
    }

    /// Fetches every repository of the table. Only the person's press on "Fetch all" comes here. Afterwards Git is asked
    /// again, so the table shows what the fetch brought.
    pub fn fetch_all(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.fleet.as_mut().filter(|f| !f.fetching) else { return };
        let Some(repos) = f.repos.clone() else { return };
        // A fetch starts what a repository names. Each folder is asked once, and the yes is kept.
        let need = kernel::fleet::untrusted(&repos);
        if !need.is_empty() {
            f.asking = Some(need);
            return cx.notify();
        }
        self.fetch_now(cx);
    }

    /// The person said yes to the question: keep it, and fetch.
    pub fn trust_and_fetch(&mut self, cx: &mut Context<Self>) {
        let Some(paths) = self.fleet.as_mut().and_then(|f| f.asking.take()) else { return };
        if let Err(e) = kernel::fleet::trust(&paths) {
            self.tell("The answer was not kept, so nothing was fetched.", Some(e));
            return cx.notify();
        }
        self.fetch_now(cx);
    }

    fn fetch_now(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.fleet.as_mut().filter(|f| !f.fetching) else { return };
        let Some(repos) = f.repos.clone() else { return };
        f.fetching = true;
        f.fetch_said = None;
        let (same, again) = (f.folder.clone(), f.folder.clone());
        self.ask(cx, move || {
            let done = kernel::fleet::fetch_all(&repos);
            (done, kernel::fleet::survey_report(&again))
        }, move |k, (done, s), _| {
            if let Some(f) = k.fleet.as_mut().filter(|f| f.folder == same) {
                let bad: Vec<String> = done.iter().filter_map(|d| d.error.as_ref().map(|e| format!("{}: {e}", d.name))).collect();
                f.fetch_said = Some(match (done.len(), bad.len()) {
                    (0, _) => "No repository here has a remote to fetch from.".to_string(),
                    (n, 0) => format!("Fetched {n} repositories."),
                    (n, b) => format!("Fetched {} of {n}. Not fetched: {}", n - b, bad.join("; ")),
                });
                (f.repos, f.notes, f.fetching) = (Some(s.repos), s.notes, false);
            }
        });
    }

    /// Reads the open pull requests of every repository in the table, through `gh` and the sign-in it has.
    pub fn read_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.fleet.as_mut().filter(|f| !f.reading) else { return };
        let Some(repos) = f.repos.clone() else { return };
        f.reading = true;
        let same = f.folder.clone();
        self.ask(cx, move || kernel::fleet::waiting(&repos), move |k, w, _| {
            if let Some(f) = k.fleet.as_mut().filter(|f| f.folder == same) {
                (f.waiting, f.reading) = (Some(w), false);
            }
        });
    }

    /// Reads the diff of pull request `n` of the repository at `root`, to show it here. Nothing is sent to GitHub.
    pub fn read_pr(&mut self, repo: String, root: PathBuf, item: &kernel::hosting::Item, cx: &mut Context<Self>) {
        if let Err(e) = kernel::trust::check(&root) {
            self.note(kernel::trust::ASK, Some(e.trim_start_matches(kernel::trust::ASK).trim().to_string()), false, None);
            return cx.notify();
        }
        let Some(f) = self.fleet.as_mut() else { return };
        let n = item.id;
        let key = kernel::fleet::PrKey::new(&root, n);
        f.pr = Some(PrView { repo, key: key.clone(), n, title: item.title.clone(), url: item.url.clone(), files: None });
        let root_asked = root.clone();
        let work = move || {
            kernel::hosting::pr_diff(&root, n).map(|files| {
                files
                    .into_iter()
                    .map(|file| {
                        let mut rows = crate::diff::rows_of(&file.hunks);
                        crate::diff::dress(&mut rows, Path::new(&file.path));
                        (file, rows)
                    })
                    .collect::<Vec<_>>()
            })
        };
        self.ask(cx, work, move |k, out, _| {
            // The answer of another repository's #n, or of an earlier press, is not for this page.
            if let Some(p) = k.fleet.as_mut().and_then(|f| f.pr.as_mut()).filter(|p| p.key.is(&root_asked, n)) {
                p.files = Some(out);
            }
        });
    }

    fn pr_page(&self, p: &PrView, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let url = p.url.clone();
        let mut body: Vec<AnyElement> = vec![];
        match &p.files {
            None => body.push(div().p_4().text_color(c(t.ink_3)).child("Reading the diff with gh…").into_any_element()),
            Some(Err(e)) => body.push(div().p_4().text_color(c(t.removed_ink)).child(format!("The diff was not read: {e}")).into_any_element()),
            Some(Ok(files)) => {
                // A very long diff is cut, so the window stays quick. GitHub shows all of it.
                const MOST: usize = 6000;
                let mut shown = 0;
                for (i, (file, rows)) in files.iter().enumerate() {
                    let head = match (&file.was, file.binary) {
                        (_, true) => format!("{}, a binary file: no lines to show", file.path),
                        (Some(was), _) => format!("{} (was {was})", file.path),
                        (None, _) => file.path.clone(),
                    };
                    body.push(div().id(("pr-file", i)).flex_none().mt_2().px_3().py_1().rounded_md().bg(c(t.surface_sunken)).font_weight(FontWeight::MEDIUM).text_size(px(12.5)).child(head).into_any_element());
                    for r in rows.iter().take(MOST.saturating_sub(shown)) {
                        let part = if let crate::diff::DiffRow::Line(l) = r { 0..l.text.len() } else { 0..0 };
                        body.push(crate::diff::diff_row(t, r, &part).into_any_element());
                    }
                    shown += rows.len();
                }
                if shown > MOST {
                    body.push(div().p_3().text_color(c(t.ink_3)).child(format!("{} more lines are not shown here. Open it on GitHub for all of it.", shown - MOST)).into_any_element());
                }
                if files.is_empty() {
                    body.push(div().p_4().text_color(c(t.ink_3)).child("This pull request changes no file.").into_any_element());
                }
            }
        }
        let count = match &p.files {
            Some(Ok(f)) => format!(", {} files", f.len()),
            _ => String::new(),
        };
        dock::panel(t)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div().flex().flex_none().items_center().gap_2().h(px(scale::TAB + scale::S2)).pl(px(scale::S3)).pr(px(scale::S2))
                    .child(div().flex_1().min_w_0().truncate().child(small_title(t, format!("{} #{}{count}: {}", p.repo, p.n, p.title))))
                    .child(button(t, "pr-web", "On GitHub", Some("external-link"), Kind::Quiet, cx.listener(move |_, _, _, cx| {
                        if !url.is_empty() {
                            cx.open_url(&url);
                        }
                    })))
                    .child(button(t, "pr-back", "Back to the table", Some("list-tree"), Kind::Quiet, cx.listener(|k, _, _, cx| {
                        if let Some(f) = k.fleet.as_mut() {
                            f.pr = None;
                        }
                        cx.notify();
                    }))),
            )
            .child(div().flex_none().px_4().pb_1().text_size(px(12.)).text_color(c(t.ink_3)).child("Read only. Nothing is checked out, and no review is sent."))
            .child(div().id("pr-diff").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().follows_focus().px_2().pb_2().children(body))
            .into_any_element()
    }

    /// Starts Kernel again on `folder`, in a window of its own. This window stays as it is.
    pub fn open_in_new_window(&mut self, folder: &Path) {
        self.start_window(folder, None);
    }

    /// Starts Kernel again on a file of another repository, at its line.
    pub fn open_file_in_new_window(&mut self, file: &Path, line: usize) {
        self.start_window(file, Some(line));
    }

    fn start_window(&mut self, folder: &Path, line: Option<usize>) {
        let started = std::env::current_exe().and_then(|exe| {
            let (exe, args) = match line {
                Some(n) => kernel::project::new_window_at(&exe, folder, n),
                None => kernel::project::new_window(&exe, folder),
            };
            std::process::Command::new(exe).args(args).spawn()
        });
        match started {
            // Its end is waited for, so it leaves nothing behind when it closes before this one.
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
                self.say(format!("{} opens in a window of its own.", folder.display()), true);
            }
            Err(e) => self.tell("The second window did not start.", Some(e.to_string())),
        }
    }

    fn fleet_card(&self, f: &Fleet, cx: &Context<Self>) -> AnyElement {
        if let Some(p) = &f.pr {
            return self.pr_page(p, cx);
        }
        let t = &self.theme;
        let n = f.repos.as_ref().map_or(0, Vec::len);
        let worktrees: usize = f.repos.iter().flatten().map(|r| r.worktrees.len()).sum();
        let title = match &f.repos {
            None => format!("Asking Git about the repositories in {}…", f.folder.display()),
            Some(_) => format!("{n} repositories in {}{}", f.folder.display(), if worktrees > 0 { format!(", with {worktrees} worktrees beside them") } else { String::new() }),
        };
        let fetch_line = f.repos.as_deref().map(kernel::fleet::fetch_summary).unwrap_or_default();
        let mut rows: Vec<AnyElement> = vec![];
        let all: &[kernel::fleet::Repo] = f.repos.as_deref().unwrap_or_default();
        let (shown, folded) = kernel::fleet::fold_detached(all);
        let add = |rows: &mut Vec<AnyElement>, tag: &str, i: usize, r: &kernel::fleet::Repo| {
            rows.push(self.fleet_row(SharedString::from(format!("{tag}-{i}")), r, false, cx).into_any_element());
            for (j, w) in r.worktrees.iter().enumerate() {
                rows.push(self.fleet_row(SharedString::from(format!("{tag}-wt-{i}-{j}")), w, true, cx).into_any_element());
            }
        };
        for (i, r) in shown.iter().enumerate() {
            add(&mut rows, "repo", i, r);
        }
        if !folded.is_empty() {
            let open = f.detached_open;
            let words = format!("{} detached {} with nothing of their own", folded.len(), if folded.len() == 1 { "checkout" } else { "checkouts" });
            rows.push(
                quarter_kit::reach(t, div().id("fleet-detached")).role(Role::Button).aria_label(SharedString::from(format!("{words}. {}", if open { "Press to fold" } else { "Press to show" })))
                    .flex().flex_none().items_center().gap_2().h(px(scale::TABLE_ROW)).px(px(scale::S2)).cursor_pointer().hover(|h| h.bg(c(t.surface_hover)))
                    .child(icon(if open { "chevron-down" } else { "chevron-right" }, 12., c(t.ink_3)))
                    .child(div().text_size(px(scale::LABEL)).text_color(c(t.ink_3)).child(words))
                    .on_click(cx.listener(|k, _, _, cx| {
                        if let Some(f) = k.fleet.as_mut() {
                            f.detached_open = !f.detached_open;
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            if open {
                for (i, r) in folded.iter().enumerate() {
                    add(&mut rows, "idle", i, r);
                }
            }
        }
        // One panel with a line around it, the rows split by lines: a table, not cards.
        dock::panel(t)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div().flex().flex_none().items_center().gap_2().h(px(scale::TAB + scale::S2)).pl(px(scale::S3)).pr(px(scale::S2))
                    .child(button(t, "fleet-back", "Back", None, Kind::Quiet, cx.listener(|k, _, _, cx| {
                        k.fleet = None;
                        cx.notify();
                    })))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(scale::TITLE)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(icon_button(t, "fleet-again", "refresh-cw", "Look again", false, cx.listener(|k, _, _, cx| {
                        if let Some(d) = k.fleet.as_ref().map(|f| f.folder.clone()) {
                            k.survey(d, cx);
                        }
                    })))
                    .child(button(t, "fleet-fetch", if f.fetching { "Fetching…" } else { "Fetch all" }, Some("download"), Kind::Quiet, cx.listener(|k, _, _, cx| k.fetch_all(cx))))
                    .child(button(t, "fleet-prs", if f.reading { "Reading…" } else { "Pull requests" }, Some("git-fork"), Kind::Quiet, cx.listener(|k, _, _, cx| k.read_waiting(cx)))),
            )
            .child({
                let (theme, said) = (t.clone(), SharedString::from("Read only: the branch, what no remote has, what is behind, what is changed on disk. Unsaved text in other editors is not seen. Nothing here fetches or writes until you press Fetch all, and GitHub is asked only when you press Pull requests (open ones with a problem)."));
                div().id("fleet-note").flex_none().px(px(scale::S3)).py(px(scale::S1)).text_size(px(scale::LABEL)).text_color(c(t.ink_3)).child("Read only until you press Fetch all.").tooltip(move |_, cx| quarter_kit::tip(said.clone(), &theme, cx))
            })
            .when(!fetch_line.is_empty(), |d| d.child(div().flex_none().px_4().pb_1().text_size(px(scale::LABEL)).text_color(c(t.ink_2)).child(fetch_line.clone())))
            .when_some(f.fetch_said.clone(), |d, said| d.child(div().flex_none().px_4().pb_1().text_size(px(scale::LABEL)).text_color(c(t.ink_2)).child(said)))
            .children(f.notes.iter().map(|n| div().flex_none().px_4().pb_1().text_size(px(scale::LABEL)).text_color(c(t.changed_ink)).child(n.clone())))
            .when_some(f.asking.as_ref(), |d, asked| {
                d.child(
                    div().flex().flex_none().items_center().gap_2().p(px(scale::S2)).bg(c(t.surface_sunken))
                        .child(div().flex_1().min_w_0().text_size(px(scale::LABEL)).child(kernel::fleet::trust_question(asked)))
                        .child(button(t, "fleet-trust", "Trust them and fetch", Some("download"), Kind::Primary, cx.listener(|k, _, _, cx| k.trust_and_fetch(cx))))
                        .child(button(t, "fleet-notrust", "Not now", None, Kind::Quiet, cx.listener(|k, _, _, cx| {
                            if let Some(f) = k.fleet.as_mut() {
                                f.asking = None;
                            }
                            cx.notify();
                        }))),
                )
            })
            .when_some(f.waiting.as_ref(), |d, w| d.child(self.waiting_list(w, &f.opened, cx)))
            .child(div().id("fleet").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().follows_focus().children(rows))
            .into_any_element()
    }

    fn fleet_row(&self, id: impl Into<gpui::ElementId>, r: &kernel::fleet::Repo, inner: bool, cx: &Context<Self>) -> Stateful<Div> {
        let t = &self.theme;
        let ink = match r.level() {
            // Red only for work that could be lost. A look that failed or could not read is amber.
            1 => t.removed_ink,
            0 | 2 | 3 => t.changed_ink,
            4 => t.ink,
            _ => t.ink_3,
        };
        let (open, window, add) = (r.path.clone(), r.path.clone(), r.path.clone());
        let known = self.shown().contains(&r.path);
        let id = id.into();
        div()
            .id(id.clone())
            .group("fleet-row")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(scale::S3))
            // Two lines: the name, and under it how old its fetch is.
            .min_h(px(scale::TABLE_ROW + scale::S4))
            .py(px(scale::S1))
            .pl(px(if inner { 30. } else { scale::S2 }))
            .pr(px(scale::S2))
            .hover(|h| h.bg(c(t.surface_hover)))
            .child(icon(if inner { "git-branch" } else { "folder" }, 14., c(if inner { t.ink_3 } else { t.action })))
            // A worktree's row stands in, and its name is narrower by as much, so the columns stay in line.
            .child(div().flex().flex_col().w(px(if inner { 198. } else { 220. })).min_w_0()
                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(r.name.clone()))
                .child(div().truncate().text_size(px(scale::NOTE)).text_color(c(t.ink_3)).child({
                    // Under the name, so that the words of the row keep their room: the age of the last fetch, which
                    // "behind" is only as new as. A worktree shares its repository's.
                    let own = match (&r.of, r.linked) {
                        (Some(_), _) => "a worktree of a repository outside this folder".to_string(),
                        (None, 0) => String::new(),
                        (None, n) => format!("{n} worktrees in all"),
                    };
                    let age = if inner { String::new() } else { r.fetched_words() };
                    [own, age].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ")
                })))
            // The branch is narrow and cut with dots when it must be; the words take all the room that is left.
            .child(div().flex().flex_none().items_center().gap_1().w(px(130.)).text_size(px(scale::LABEL)).text_color(c(t.ink_2)).child(icon("git-branch", 13., c(t.ink_3))).child(div().min_w_0().truncate().child(r.on())))
            .child(div().flex_1().min_w_0().text_size(px(scale::LABEL)).text_color(c(ink)).child(r.words()))
            // The buttons lie over the end of the row when the pointer is on it. They take no room in the row.
            .child(
                div().absolute().right(px(8.)).top_0().bottom_0().items_center().gap_1().px_1().bg(c(t.surface_hover)).flex().invisible().group_hover("fleet-row", |s| s.visible())
                    .when(!known, |d| d.child(button(t, SharedString::from(format!("{id:?}-add")), "Add", Some("plus"), Kind::Quiet, cx.listener(move |k, _, _, cx| {
                        k.keep_folder(&add);
                        k.look_at_recent(cx);
                        cx.notify();
                    }))))
                    .child(button(t, SharedString::from(format!("{id:?}-window")), "New window", Some("external-link"), Kind::Quiet, cx.listener(move |k, _, _, cx| {
                        k.open_in_new_window(&window);
                        cx.notify();
                    })))
                    .child(button(t, SharedString::from(format!("{id:?}-open")), "Open", Some("folder-open"), Kind::Quiet, cx.listener(move |k, _, _, cx| k.open_folder(&open, cx)))),
            )
    }

    /// One pull request as a row. A press on it reads its diff here. A failed check's name opens that check's page.
    fn pr_row(&self, id: SharedString, repo: &str, root: &Path, item: &kernel::hosting::Item, words: String, bad: bool, indent: bool, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let (repo, root, it) = (repo.to_string(), root.to_path_buf(), item.clone());
        let ink = if bad { t.removed_ink } else { t.ink_2 };
        let links = item.failed.iter().filter(|f| !f.url.is_empty()).take(3).enumerate().map(|(k, f)| {
            let url = f.url.clone();
            quarter_kit::reach(t, div().id(SharedString::from(format!("{id}-log{k}")))).role(Role::Button).aria_label(SharedString::from(format!("Open the log of the check {} on GitHub", f.name))).flex_none().px_1().rounded_sm().cursor_pointer().text_size(px(scale::NOTE)).text_color(c(t.action)).hover(|h| h.bg(c(t.surface_hover)))
                .child(format!("log: {}", f.name))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url);
                }))
        }).collect::<Vec<_>>();
        let label = SharedString::from(format!("Read the diff of {repo} #{}: {}", item.id, item.title));
        quarter_kit::reach(t, div().id(id)).role(Role::Button).aria_label(label).flex().flex_none().items_center().gap_2().h(px(scale::TABLE_ROW)).pl(px(if indent { scale::S5 } else { scale::S2 })).pr(px(scale::S2)).cursor_pointer().hover(|h| h.bg(c(t.surface_hover)))
            .child(div().flex_none().w(px(if indent { 140. } else { 300. })).truncate().text_size(px(scale::LABEL)).text_color(c(ink)).child(if indent { repo.clone() } else { words }))
            .child(div().flex_none().w(px(56.)).text_size(px(scale::LABEL)).text_color(c(t.ink_3)).child(format!("#{}", item.id)))
            .child(div().flex_1().min_w_0().truncate().text_size(px(scale::LABEL)).child(item.title.clone()))
            .children(links)
            .child(div().flex_none().text_size(px(scale::NOTE)).text_color(c(t.ink_3)).child(item.checks.words()))
            .on_click(cx.listener(move |k, _, _, cx| k.read_pr(repo.clone(), root.clone(), &it, cx)))
            .into_any_element()
    }

    fn waiting_list(&self, all: &[kernel::fleet::Waiting], opened: &std::collections::HashSet<String>, cx: &Context<Self>) -> quarter_kit::follow::Follow {
        let t = &self.theme;
        let p = kernel::fleet::problems(all, 3);
        let mut rows: Vec<AnyElement> = vec![];
        for (g, group) in p.groups.iter().enumerate() {
            let (name, open) = (group.check.clone(), opened.contains(&group.check));
            rows.push(
                quarter_kit::reach(t, div().id(SharedString::from(format!("group-{g}")))).role(Role::Button).aria_label(SharedString::from(format!("{}. Press to {}", group.words(), if open { "fold it" } else { "show the pull requests" }))).flex().flex_none().items_center().gap_2().h(px(scale::FORM_ROW)).px(px(scale::S2)).cursor_pointer().hover(|h| h.bg(c(t.surface_hover)))
                    .child(icon(if open { "chevron-down" } else { "chevron-right" }, 12., c(t.ink_3)))
                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_size(px(scale::LABEL)).text_color(c(t.removed_ink)).child(group.words()))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(scale::NOTE)).text_color(c(t.ink_3)).child("It fails on many at once. That is often the runner or the bill, not the code."))
                    .on_click(cx.listener(move |k, _, _, cx| {
                        if let Some(f) = k.fleet.as_mut() {
                            if !f.opened.remove(&name) {
                                f.opened.insert(name.clone());
                            }
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            if open {
                for (j, r) in group.rows.iter().enumerate() {
                    rows.push(self.pr_row(SharedString::from(format!("group-{g}-{j}")), &r.repo, &r.path, &r.item, String::new(), true, true, cx));
                }
            }
        }
        for (j, r) in p.rows.iter().enumerate() {
            let bad = r.item.state == kernel::hosting::State::Bad;
            rows.push(self.pr_row(SharedString::from(format!("pr-{j}")), &r.repo, &r.path, &r.item, format!("{}: {}", r.repo, r.words()), bad, false, cx));
        }
        let unknown: usize = all.iter().map(|w| w.unknown).sum();
        let unread: Vec<String> = all.iter().filter_map(|w| w.unread_words()).collect();
        let quiet: Vec<String> = all.iter().filter_map(|w| w.note.as_ref().map(|n| format!("{}: {n}", w.repo))).collect();
        let title = if p.total == 0 { "No open pull request has a problem now".to_string() } else { format!("Open pull requests with a problem: {}", p.total) };
        div().id("waiting").flex().flex_col().flex_none().max_h(px(300.)).overflow_y_scroll().follows_focus().py(px(scale::S1)).bg(c(t.surface_sunken))
            .child(div().px_1p5().child(small_title(t, title)))
            .child(div().px_1p5().pb_1().text_size(px(scale::NOTE)).text_color(c(t.ink_3)).child("What GitHub says. A failed check on a draft can be the runner or billing, not the code. Press a row to read its diff here. Kernel sends nothing to GitHub."))
            .when(unknown > 0, |d| d.child(div().px_1p5().pb_1().text_size(px(scale::NOTE)).text_color(c(t.ink_3)).child(format!("For {unknown} open pull requests GitHub has not said yet whether they conflict (not known yet). It works that out when asked: press the button again in a minute."))))
            .children(rows)
            .when(!unread.is_empty(), |d| d.child(div().px_1p5().pt_1().text_size(px(scale::NOTE)).text_color(c(t.ink_3)).child(format!("Not all read: {}", unread.join("; ")))))
            .when(!quiet.is_empty(), |d| d.child(div().px_1p5().pt_1().text_size(px(scale::NOTE)).text_color(c(t.ink_3)).child(format!("Not read: {}", quiet.join("; ")))))
    }

    // ---------- new and cloned projects

    pub fn ask_clone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| Input::new("https://github.com/you/project.git", self.theme.clone(), cx));
        cx.subscribe_in(&input, window, |k, _, e, _, cx| match e {
            InputEvent::Enter { .. } => k.clone_now(cx),
            InputEvent::Escape => k.dismiss(cx),
            _ => cx.notify(),
        })
        .detach();
        window.focus(&input.read(cx).focus.clone(), cx);
        self.dialog = Some(Dialog::Clone { input, running: false });
        cx.notify();
    }

    /// Asks where to put it, then runs the person's own git.
    pub fn clone_now(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Clone { input, running: false }) = &self.dialog else { return };
        let url = input.read(cx).text().trim().to_string();
        let Some(name) = clone_name(&url).filter(|_| looks_like_git_address(&url)) else { return };
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Put it here".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(parent) = paths.into_iter().next() else { return };
            this.update(cx, |k, cx| {
                if let Some(Dialog::Clone { running, .. }) = &mut k.dialog {
                    *running = true;
                }
                let target = parent.join(&name);
                let into = target.clone();
                k.ask(
                    cx,
                    move || {
                        quarter_engine::git::clones(&parent).run(&["clone", "--", &url, &into.to_string_lossy()])
                    },
                    move |k, out, cx| {
                        k.dialog = None;
                        match out {
                            Ok(o) if o.code == 0 => k.open_folder(&target, cx),
                            Ok(o) => k.tell("The repository was not cloned.", Some(format!("{} Check the address, and that you may read it.", o.err.trim().lines().last().unwrap_or_default()))),
                            Err(e) => k.tell("The repository was not cloned.", Some(format!("{e} {}", crate::state::GET_GIT))),
                        }
                    },
                );
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A new folder with Git in it, so checkpoints work from the start.
    pub fn new_project(&mut self, cx: &mut Context<Self>) {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default();
        let rx = cx.prompt_for_new_path(&home, Some("my-project"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            this.update(cx, |k, cx| {
                // A name that is taken is never written over.
                if let Err(e) = std::fs::create_dir(&path) {
                    k.tell("The folder was not made.", Some(format!("{e}. Press New again and choose another name or place.")));
                    return cx.notify();
                }
                let dir = path.clone();
                k.ask(cx, move || quarter_engine::git::works(&dir).run(&["init"]), move |k, out, cx| {
                    // The folder opens either way; without Git, checkpoints and put-back stay off, and the person hears why now.
                    let failed = match out {
                        // Kernel made this folder: it is trusted from the start.
                        Ok(o) if o.code == 0 => {
                            _ = kernel::trust::trust_now(&path, false);
                            None
                        }
                        Ok(o) => Some(o.err.trim().lines().last().unwrap_or_default().to_string()),
                        Err(e) => Some(e),
                    };
                    // Opening a folder clears the note, so the reason is said after it.
                    k.open_folder(&path, cx);
                    if let Some(why) = failed {
                        k.tell("The folder was made, but it has no Git, so checkpoints are off in it.", Some(format!("{why} {}", crate::state::GET_GIT)));
                        cx.notify();
                    }
                });
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_says_where_it_will_go_or_why_it_cannot() {
        assert_eq!(clone_hint("  "), None);
        assert_eq!(clone_hint("https://github.com/example/suite.git").as_deref(), Some("Will clone into a folder named suite."));
        assert_eq!(clone_hint("git@github.com:owner/drone-fc.git").as_deref(), Some("Will clone into a folder named drone-fc."));
        assert_eq!(clone_hint("/home/me/work/blinky/").as_deref(), Some("Will clone into a folder named blinky."));
        assert_eq!(clone_hint(r"C:\Work\blinky").as_deref(), Some("Will clone into a folder named blinky."));
        for bad in ["hello", "github.com owner project", "--upload-pack=evil", "https://"] {
            assert!(clone_hint(bad).unwrap().starts_with("This does not look like a Git address"), "{bad}");
        }
    }

    #[test]
    fn the_engine_is_spoken_of_only_when_it_is_missing_and_then_in_plain_words() {
        assert_eq!(engine_gap(&None), None);
        assert_eq!(engine_gap(&Some(Ok("1.0".into()))), None);
        let said = engine_gap(&Some(Err("no such file".into()))).unwrap();
        assert!(said.starts_with("Checkpoints are off."), "{said}");
        assert!(!said.contains("no such file"), "the words of the system do not reach the person: {said}");
    }

    /// Everything on the repository page that can be pressed has the role of a button and a name, as the buttons of the
    /// title bar do, so that a person with a screen reader, or a program that drives the window through accessibility,
    /// can press it. A press on a plain `div` with `on_click` cannot be found that way.
    #[test]
    fn every_row_of_the_repository_page_that_is_pressed_is_a_button() {
        let src = include_str!("welcome.rs");
        let page = src.split("mod tests {").next().unwrap();
        for (name, from) in [("pr_row", "fn pr_row("), ("waiting_list", "fn waiting_list("), ("fleet_card", "fn fleet_card(")] {
            let body = page.split(from).nth(1).unwrap_or_else(|| panic!("no {name}")).split("\n    fn ").next().unwrap();
            // Each element with an id that is pressed has the role of a button: one by one, not by their number.
            for part in body.split("div().id(").skip(1) {
                if part.contains(".on_click(") {
                    let head: String = part.chars().take(200).collect();
                    assert!(part.contains(".role(Role::Button)"), "{name}: a pressed element is no button: div().id({head}");
                }
            }
        }
    }


    #[test]
    fn a_clone_is_named_like_git_names_it() {
        assert_eq!(clone_name("https://github.com/a/relay.git").as_deref(), Some("relay"));
        assert_eq!(clone_name("git@gitlab.com:me/course/").as_deref(), Some("course"));
        assert_eq!(clone_name("https://host/.git"), None);
        assert_eq!(clone_name("--upload-pack=x"), None);
        assert_eq!(clone_name(""), None);
    }
}

/// The first ten minutes of a new person: the start page with nothing opened yet, and the drone sample on a copy of Kernel
/// whose checkpoint engine is missing.
#[cfg(all(test, unix))]
mod first_ten_tests {
    use std::path::{Path, PathBuf};

    use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
    use quarter_kit::report::As;

    use crate::filejobs::hands::*;
    use crate::state::{Kernel, Pick, Problem, Tab};

    const GONE: &str = "/nonexistent/quarter";

    /// The words that the window gives a screen reader: a test cannot read pixels.
    fn words(cx: &mut VisualTestContext) -> String {
        cx.simulate_accessibility_activation();
        cx.run_until_parked();
        cx.update(|w, _| w.refresh());
        cx.run_until_parked();
        let json = cx.update(|w, _| w.debug_a11y_tree_json()).expect("an accessibility tree");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let said = v["nodes"].as_object().expect("nodes").values().flat_map(|n| [&n["aria"]["label"], &n["aria"]["value"]]);
        said.filter_map(|s| s.as_str()).collect::<Vec<_>>().join("\n")
    }

    fn folder(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kernel-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn drone(tag: &str) -> PathBuf {
        quiet_home();
        kernel::sample::create_quad(&folder(tag), |_| {}).expect("the drone sample")
    }

    /// The engine of this window is not there, as in a copy of Kernel that came without it.
    fn no_engine(k: &Entity<Kernel>, cx: &mut VisualTestContext) {
        k.update(cx, |k, cx| {
            k.engine = GONE.into();
            k.ask_version(cx);
            k.refresh(cx);
        });
        cx.run_until_parked();
    }

    fn changes(k: &Entity<Kernel>, cx: &mut VisualTestContext) {
        k.update(cx, |k, cx| {
            k.project.as_mut().expect("a project is open").tab = Tab::Changes;
            cx.notify();
        });
        cx.run_until_parked();
    }

    fn findings(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> usize {
        k.read_with(cx, |k, _| k.project.as_ref().and_then(|p| p.whole.machine.as_ref()).map_or(0, |m| m.findings.len()))
    }

    /// The window with nothing opened.
    fn start(cx: &mut TestAppContext) -> (Entity<Kernel>, &mut VisualTestContext) {
        quiet_home();
        cx.executor().allow_parking();
        cx.update(|cx| quarter_kit::settings::init("Kernel", kernel::prefs::PAGES, cx));
        let (k, cx) = cx.add_window_view(|w, cx| Kernel::new(None, None, None, w, cx));
        k.update(cx, |k, cx| {
            k.recent.clear();
            k.kept.clear();
            cx.notify();
        });
        cx.run_until_parked();
        (k, cx)
    }

    fn done(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[gpui::test]
    fn first_ten_the_drone_without_an_engine_shows_its_findings(cx: &mut TestAppContext) {
        let root = drone("first-findings");
        let (k, cx) = open(cx, &root);
        no_engine(&k, cx);
        changes(&k, cx);
        let n = findings(&k, cx);
        assert!(n > 0, "the sample has findings to show");
        for i in 0..n {
            assert!(drawn(cx, &format!("finding {i}")), "finding {i} of {n} is not on the page");
        }
        assert!(!drawn(cx, "engine-off-page"), "the page that only says Checkpoints are off stands in front of the review");
        let said = words(cx);
        for want in ["Checkpoints are off", "compares with the last commit", "Review two versions", "Copy details"] {
            assert!(said.contains(want), "the window does not say {want:?}:\n{said}");
        }
        // The raw words of the system are there for whoever asks for them.
        click(cx, "engine-details");
        let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text())).unwrap_or_default();
        assert!(copied.contains(GONE), "the details that were copied: {copied:?}");
        done(&root);
    }

    #[gpui::test]
    fn first_ten_no_words_name_an_internal_tool(cx: &mut TestAppContext) {
        let dir = repo("first-words");
        let (k, cx) = open(cx, &dir);
        no_engine(&k, cx);
        changes(&k, cx);
        let mut seen = vec![("the Changes tab", words(cx))];
        k.update(cx, |k, cx| k.take_checkpoint(cx));
        cx.run_until_parked();
        k.read_with(cx, |k, _| {
            seen.push(("the notice after Take checkpoint", k.notice.as_ref().map(|n| format!("{} {}", n.text, n.detail.clone().unwrap_or_default())).unwrap_or_default()));
            seen.push(("Activity", k.log.iter().map(|l| l.text.clone()).collect::<Vec<_>>().join("\n")));
            seen.push(("Settings, About", crate::prefs::engine_row(&k.engine_version)));
            seen.push(("the start page and the status bar", super::engine_gap(&k.engine_version).unwrap_or_default()));
        });
        let bad: Vec<_> = seen.iter().filter(|(_, s)| ["quarter-cli", "QUARTER_BIN", "quarter was not found", GONE].iter().any(|x| s.contains(x))).collect();
        assert!(bad.is_empty(), "internal names reach a person: {bad:#?}");
        done(&dir);
    }

    #[test]
    fn first_ten_the_words_say_what_still_works() {
        let said = super::engine_gap(&Some(Err("x".into()))).unwrap();
        assert!(said.contains("still work"), "{said}");
    }

    /// A session that was not an agent's has no turns. Its row in the timeline says how many checkpoints it has, and no
    /// count of nothing.
    #[test]
    fn first_ten_a_session_by_hand_says_what_it_holds() {
        let session = |agent: bool, turns: u32, files: u64, points: u32| -> kernel::undo::Session {
            let checkpoints: Vec<serde_json::Value> = (1..=points)
                .map(|n| serde_json::json!({"n": n, "ref": format!("refs/quarter/s/{n}"), "kind": if n == 1 { "start" } else { "mark" }, "label": "", "created": "2026-12-22T20:00:00Z", "head": null, "mode": "stat", "bytes": 0, "files_changed": 0}))
                .collect();
            serde_json::from_value(serde_json::json!({"session": "s", "agent": agent, "worktree": null, "started": "2026-12-22T20:00:00Z", "last": "2026-12-22T20:00:00Z", "turns": turns, "bytes": 0, "files_changed": files, "checkpoints": checkpoints})).unwrap()
        };
        assert_eq!(crate::view::session_facts(&session(false, 0, 0, 1)), "1 checkpoint");
        assert_eq!(crate::view::session_facts(&session(false, 0, 2, 3)), "3 checkpoints \u{b7} 2 files");
        assert_eq!(crate::view::session_facts(&session(true, 4, 0, 5)), "4 turns");
    }

    /// The first time the window closes while Kernel stays beside the clock, it stays open this once to say so, with the
    /// way to change it. The next close hides it, and nothing is said again.
    #[gpui::test]
    fn first_ten_the_first_close_says_that_kernel_stays_beside_the_clock(cx: &mut TestAppContext) {
        let dir = project("first-close");
        let (k, cx) = open(cx, &dir);
        cx.update(|_, cx| {
            cx.set_global(crate::tray::Wants(true));
            cx.set_global(crate::tray::Told(false));
            crate::tray::follow(cx);
        });
        let hidden = |cx: &mut VisualTestContext| cx.cx.update(|cx| crate::tray::hidden(cx));
        cx.update(quarter_kit::titlebar::close);
        cx.run_until_parked();
        assert!(!hidden(cx) && cx.windows().len() == 1, "the first close hid the window without a word");
        let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| format!("{} {}", n.text, n.detail.clone().unwrap_or_default())).unwrap_or_default());
        assert!(said.contains("beside the clock") && said.contains("Quit Kernel"), "{said}");
        assert!(words(cx).contains("Change in Settings"), "no way to change it");
        cx.update(quarter_kit::titlebar::close);
        assert!(hidden(cx), "the second close does not hide the window");
        cx.cx.update(crate::tray::open);
        cx.run_until_parked();
        k.update(cx, |k, _| k.notice = None);
        cx.update(quarter_kit::titlebar::close);
        cx.run_until_parked();
        assert!(hidden(cx) && k.read_with(cx, |k, _| k.notice.is_none()), "it was said twice");
        done(&dir);
    }

    /// A folder whose review has no parts keeps a short page. This one holds before and after the change.
    #[gpui::test]
    fn first_ten_nothing_to_review_keeps_a_short_page(cx: &mut TestAppContext) {
        // Everything in it is committed, so nothing changed and there is nothing to review.
        let dir = repo("first-short");
        let (k, cx) = open(cx, &dir);
        no_engine(&k, cx);
        changes(&k, cx);
        assert!(drawn(cx, "engine-off-page"), "the short page is not there");
        assert!(!drawn(cx, "finding 0"));
        assert!(words(cx).contains("Review two versions"));
        done(&dir);
    }

    /// An engine that goes away while a checkpoint is picked: the review is of the last commit again, and says so.
    #[gpui::test]
    fn first_ten_an_engine_that_goes_away_leaves_the_review_of_the_last_commit(cx: &mut TestAppContext) {
        let root = drone("first-gone");
        let (k, cx) = open(cx, &root);
        k.update(cx, |k, _| k.project.as_mut().unwrap().pick = Some(Pick { session: "s".into(), n: 1 }));
        no_engine(&k, cx);
        changes(&k, cx);
        assert!(k.read_with(cx, |k, _| k.project.as_ref().unwrap().pick.is_none()), "a checkpoint that cannot be read stays picked");
        assert!(drawn(cx, "finding 0"));
        done(&root);
    }

    #[gpui::test]
    fn first_ten_the_review_without_an_engine_can_be_saved_from_the_menu(cx: &mut TestAppContext) {
        let root = drone("first-save");
        let (k, cx) = open(cx, &root);
        no_engine(&k, cx);
        changes(&k, cx);
        k.update(cx, |k, cx| {
            k.notice = None;
            k.save_report(As::Page, cx);
        });
        let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone()));
        assert_ne!(said.as_deref(), Some("Nothing to save as a report here."));
        done(&root);
    }

    #[gpui::test]
    fn first_ten_an_empty_recent_shows_the_two_examples(cx: &mut TestAppContext) {
        let (_, cx) = start(cx);
        let said = words(cx);
        for want in ["Review a small drone", "Try the sample"] {
            assert!(said.contains(want), "the start page does not offer {want:?}:\n{said}");
        }
        let row = cx.debug_bounds("start-examples").expect("the examples have a row");
        assert!(f32::from(row.size.width) >= 560., "the tiles stand beside the buttons, not under them: {row:?}");
    }

    #[gpui::test]
    fn first_ten_the_drone_tile_of_the_start_page_opens_its_review(cx: &mut TestAppContext) {
        let (k, cx) = start(cx);
        k.update(cx, |k, _| k.engine = GONE.into());
        click(cx, "ex-quad");
        assert!(findings(&k, cx) > 0, "the drone did not open on its review");
        assert!(drawn(cx, "finding 0"));
    }

    /// An engine that writes down what it was asked, and then stops as one that crashed does.
    fn crashing_engine(tag: &str) -> (String, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let d = folder(tag);
        let (bin, asked) = (d.join("engine"), d.join("asked.txt"));
        std::fs::write(&bin, format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 99\n", asked.display())).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        (bin.display().to_string(), asked)
    }

    /// An engine that is there and fails (it ran too long, or it crashed) is not a missing one. The picked checkpoint stays,
    /// and the page does not say that the part is missing.
    #[gpui::test]
    fn first_ten_an_engine_that_fails_keeps_the_picked_checkpoint(cx: &mut TestAppContext) {
        let root = drone("first-fails");
        let (engine, asked) = crashing_engine("first-fails-engine");
        let (k, cx) = open(cx, &root);
        let pick = Pick { session: "s".into(), n: 1 };
        k.update(cx, |k, cx| {
            k.engine = engine;
            k.project.as_mut().unwrap().pick = Some(pick.clone());
            k.refresh(cx);
        });
        cx.run_until_parked();
        changes(&k, cx);
        k.read_with(cx, |k, _| {
            let p = k.project.as_ref().unwrap();
            assert!(p.pick.as_ref() == Some(&pick), "the picked checkpoint was dropped");
            assert!(matches!(p.problem, Some(Problem::Other(_))), "an engine that crashed is said to be missing");
        });
        assert!(!drawn(cx, "engine-off-page") && !drawn(cx, "engine-details"), "the page says the part is missing");
        done(&root);
        done(&asked);
    }

    /// A reason that is half typed for an accepted finding is kept when the engine goes away and the review starts again.
    #[gpui::test]
    fn first_ten_a_reason_being_typed_stays_when_the_engine_goes(cx: &mut TestAppContext) {
        let root = drone("first-reason");
        let (k, cx) = open(cx, &root);
        no_engine(&k, cx);
        changes(&k, cx);
        let key = k.update(cx, |k, cx| {
            let theme = k.theme.clone();
            let input = cx.new(|cx| quarter_kit::input::Input::new("Reason", theme, cx));
            input.update(cx, |i, cx| i.set("The new part was chosen on purpose", cx));
            let p = k.project.as_mut().unwrap();
            let f = p.whole.machine.as_ref().expect("a review").findings[0].clone();
            p.whole.decided.accept(&f, "");
            p.whole.decided.write(&p.root).unwrap();
            p.whole.reason = Some((f.key().to_string(), input));
            // A checkpoint was picked when the engine went.
            p.pick = Some(Pick { session: "s".into(), n: 1 });
            f.key().to_string()
        });
        k.update(cx, |k, cx| k.refresh(cx));
        cx.run_until_parked();
        let why = k.read_with(cx, |k, _| k.project.as_ref().unwrap().whole.decided.fine.get(&key).map(|f| f.why.clone()));
        assert_eq!(why.as_deref(), Some("The new part was chosen on purpose"));
        done(&root);
    }

    /// The C sample takes a checkpoint when it is made, as the drone does, so its README's put-back step has a place to go to.
    #[gpui::test]
    fn first_ten_the_c_sample_takes_a_checkpoint_when_it_is_made(cx: &mut TestAppContext) {
        let (engine, asked) = crashing_engine("first-sample-engine");
        let (k, cx) = start(cx);
        let made = PathBuf::from(std::env::var_os("HOME").unwrap()).join("Kernel samples").join("words");
        let _ = std::fs::remove_dir_all(&made);
        k.update(cx, |k, cx| {
            k.engine = engine;
            k.open_sample(cx);
        });
        cx.run_until_parked();
        let said = std::fs::read_to_string(&asked).unwrap_or_default();
        assert!(said.lines().any(|l| (l.starts_with("undo mark") || l.starts_with("undo start")) && l.contains("words")), "no checkpoint was asked for:\n{said}");
        let _ = std::fs::remove_dir_all(&made);
        done(&asked);
    }

    /// Without a checkpoint, a changed file can be put back to the last commit from the review, after a question.
    #[gpui::test]
    fn first_ten_a_changed_file_goes_back_to_the_last_commit(cx: &mut TestAppContext) {
        quiet_home();
        let root = kernel::sample::create(&folder("first-back")).expect("the sample");
        let table = root.join("src/table.c");
        let was = std::fs::read_to_string(&table).unwrap();
        std::fs::write(&table, format!("{was}\n/* a change */\n")).unwrap();
        let (k, cx) = open(cx, &root);
        no_engine(&k, cx);
        changes(&k, cx);
        let at = k.read_with(cx, |k, _| {
            let m = k.project.as_ref()?.whole.machine.clone()?;
            m.parts.iter().enumerate().find_map(|(i, p)| p.pieces.iter().position(|x| x.path == "src/table.c").map(|j| (i, j)))
        });
        let (i, j) = at.expect("the changed file is in the review");
        click(cx, &format!("back {i} {j}"));
        assert_eq!(std::fs::read_to_string(&table).unwrap(), format!("{was}\n/* a change */\n"), "nothing is written before the question is answered");
        click(cx, "file-go");
        assert_eq!(std::fs::read_to_string(&table).unwrap(), was, "the file is not as the last commit has it");
        done(&root);
    }

    /// Put back is not offered for a file that the last commit does not have: a new file made ready and changed again, and a
    /// renamed one. A file that was only changed still has it.
    #[gpui::test]
    fn first_ten_put_back_is_only_for_a_file_the_last_commit_has(cx: &mut TestAppContext) {
        quiet_home();
        let root = kernel::sample::create(&folder("first-back-new")).expect("the sample");
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git").args(["-c", "user.name=T", "-c", "user.email=t@e.com"]).args(args).current_dir(&root).output().expect("git runs");
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        std::fs::write(root.join("src/fresh.c"), "int fresh;\n").unwrap();
        git(&["add", "src/fresh.c"]);
        std::fs::write(root.join("src/fresh.c"), "int fresh;\nint more;\n").unwrap();
        git(&["mv", "src/table.c", "src/tables.c"]);
        let (main, main_rel) = (root.join("src/main.c"), "src/main.c");
        let was = std::fs::read_to_string(&main).unwrap();
        std::fs::write(&main, format!("{was}\n/* a change */\n")).unwrap();
        let (k, cx) = open(cx, &root);
        no_engine(&k, cx);
        changes(&k, cx);
        let at = |k: &Entity<Kernel>, cx: &mut VisualTestContext, path: &str| {
            k.read_with(cx, |k, _| {
                let m = k.project.as_ref()?.whole.machine.clone()?;
                m.parts.iter().enumerate().find_map(|(i, p)| p.pieces.iter().position(|x| x.path == path).map(|j| (i, j)))
            })
        };
        for path in ["src/fresh.c", "src/tables.c"] {
            let (i, j) = at(&k, cx, path).unwrap_or_else(|| panic!("{path} is in the review"));
            assert!(!drawn(cx, &format!("back {i} {j}")), "{path} offers Put back");
        }
        let (i, j) = at(&k, cx, main_rel).expect("the changed file is in the review");
        assert!(drawn(cx, &format!("back {i} {j}")), "{main_rel} has no Put back");
        assert_eq!(std::fs::read_to_string(root.join("src/fresh.c")).unwrap(), "int fresh;\nint more;\n");
        done(&root);
    }

    /// With a task running, the Kernel mark asks before it closes the project, which would stop the task. A second press
    /// goes on.
    #[gpui::test]
    fn first_ten_the_mark_asks_before_it_stops_what_runs(cx: &mut TestAppContext) {
        let dir = repo("first-mark-runs");
        let (k, cx) = open(cx, &dir);
        k.update_in(cx, |k, w, cx| k.run_line("Long", "echo ready; sleep 60", w, cx));
        let view = k.read_with(cx, |k, _| k.project.as_ref().unwrap().terms[0].view.clone());
        for _ in 0..100 {
            cx.run_until_parked();
            if view.read_with(cx, |v, _| v.is_running()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(view.read_with(cx, |v, _| v.is_running()), "the task runs");
        click(cx, "app-mark");
        assert!(k.read_with(cx, |k, _| k.project.is_some()), "the mark closed the project with a task running");
        let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| format!("{} {}", n.text, n.detail.clone().unwrap_or_default()))).unwrap_or_default();
        assert!(said.contains("A task is still running") && said.contains("again"), "{said}");
        assert!(view.read_with(cx, |v, _| v.is_running()), "the task was stopped before the second press");
        click(cx, "app-mark");
        assert!(k.read_with(cx, |k, _| k.project.is_none()), "the second press did not go to Start");
        done(&dir);
    }

    /// With a task running and a commit message typed, the Kernel mark asks one question that names both. A second press
    /// goes to Start: the two questions do not take turns for ever.
    #[gpui::test]
    fn first_ten_the_mark_asks_once_for_typed_words_and_what_runs(cx: &mut TestAppContext) {
        let dir = repo("first-mark-both");
        let (k, cx) = open(cx, &dir);
        k.update_in(cx, |k, w, cx| k.run_line("Long", "echo ready; sleep 60", w, cx));
        let view = k.read_with(cx, |k, _| k.project.as_ref().unwrap().terms[0].view.clone());
        for _ in 0..100 {
            cx.run_until_parked();
            if view.read_with(cx, |v, _| v.is_running()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(view.read_with(cx, |v, _| v.is_running()), "the task runs");
        k.update(cx, |k, cx| {
            let theme = k.theme.clone();
            let input = cx.new(|cx| quarter_kit::input::Input::new("What is this commit for?", theme, cx));
            input.update(cx, |i, cx| i.set("Fix the pin", cx));
            k.project.as_mut().unwrap().around.message = Some(input);
        });
        click(cx, "app-mark");
        assert!(k.read_with(cx, |k, _| k.project.is_some()), "the first press closed the project");
        let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| format!("{} {}", n.text, n.detail.clone().unwrap_or_default()))).unwrap_or_default();
        assert!(said.contains("A task is") && said.contains("the commit message") && said.contains("again"), "{said}");
        click(cx, "app-mark");
        assert!(k.read_with(cx, |k, _| k.project.is_none()), "the second press did not go to Start");
        done(&dir);
    }

    /// The Kernel mark at the top left goes back to Start, and File has Open recent.
    #[gpui::test]
    fn first_ten_the_mark_goes_to_start_and_file_has_open_recent(cx: &mut TestAppContext) {
        use crate::workspace::{COMMANDS, Found, WITHOUT_PROJECT};
        let (dir, other) = (repo("first-mark"), repo("first-mark-other"));
        assert!(COMMANDS.iter().any(|(id, _)| *id == "folder.recent") && WITHOUT_PROJECT.contains(&"folder.recent"), "File has no Open recent");
        let (k, cx) = open(cx, &dir);
        k.update(cx, |k, cx| {
            k.recent = vec![dir.clone(), other.clone()];
            k.kept.clear();
            cx.notify();
        });
        k.update_in(cx, |k, w, cx| k.run_command("folder.recent", w, cx));
        cx.run_until_parked();
        let rows = k.read_with(cx, |k, _| k.finder.as_ref().map(|f| f.rows.iter().filter_map(|r| if let Found::Repo(p) = r { Some(p.clone()) } else { None }).collect::<Vec<_>>()));
        let rows = rows.expect("Open recent opens a list");
        assert!(rows.contains(&other) && !rows.contains(&dir), "{rows:?}");
        k.update_in(cx, |k, w, cx| k.close_finder(w, cx));
        cx.run_until_parked();
        click(cx, "app-mark");
        assert!(k.read_with(cx, |k, _| k.project.is_none()), "the mark did not go back to Start");
        done(&dir);
        done(&other);
    }

    /// With Voltage not on this computer, the parts list of the drone says what to install, and shows the lines that changed.
    #[gpui::test]
    fn first_ten_a_parts_list_without_voltage_says_what_to_install(cx: &mut TestAppContext) {
        let root = drone("first-voltage");
        let (k, cx) = open(cx, &root);
        no_engine(&k, cx);
        changes(&k, cx);
        let told = k.read_with(cx, |k, _| {
            let m = k.project.as_ref()?.whole.machine.clone()?;
            m.parts.iter().flat_map(|p| &p.pieces).find(|x| x.path == "hw/bom.csv").and_then(|x| x.told.clone())
        });
        let t = told.expect("the parts list is told");
        assert_eq!(t.headline, "Install Voltage to see what changed in this circuit parts list");
        assert!(t.lines.iter().any(|l| l.before.contains("ICM-20602") && l.after.contains("ICM-42688-P")), "{t:?}");
        done(&root);
    }

    #[gpui::test]
    fn first_ten_with_a_recent_folder_the_start_page_is_as_it_was(cx: &mut TestAppContext) {
        let dir = project("first-recent");
        let (k, cx) = start(cx);
        k.update(cx, |k, cx| {
            k.recent = vec![dir.clone()];
            cx.notify();
        });
        cx.run_until_parked();
        let said = words(cx);
        assert!(!said.contains("Review a small drone") && !said.contains("Try the sample"), "{said}");
        assert!(!drawn(cx, "start-examples"));
        done(&dir);
    }
}

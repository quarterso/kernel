//! What the window knows, and every engine call it makes. Calls run off the main thread; a result that
//! belongs to an older question is dropped.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui::{
    App, ClipboardItem, Context, Entity, FocusHandle, PathPromptOptions, Subscription, UniformListScrollHandle, Window,
    prelude::*,
};
use kernel::connect;
use kernel::project::{self, TreeRow};
pub use kernel::project::Preview;
use kernel::sessions::{PersonApproval, PutBackPlanView, SessionDetail, SessionsView};
use kernel::source::{SourceError, UndoSource, engine_for_this_app};
use kernel::vault::{Difference, Vault};
use kernel::undo::{self, CheckpointKind, ContractError, Plan, Session, Sessions, Show, ShowKind};
use quarter_engine::process::{ProcessError, ProcessRunner};
use quarter_shell::theme::{Mode, Theme};
use quarter_shell::{Capability, Palette};

use quarter_compat::keymap::Binding;
use quarter_compat::{ProjectSetup, TaskGroup};
use quarter_search::FileIndex;

use crate::diff::{DiffRow, Line, dress};
use crate::editor::{Editor, Mark};
use crate::when;
use quarter_kit::input::Input;
use quarter_kit::report::As;
use crate::welcome::Page;
use quarter_kit::dock::{Dock, Place};
use quarter_kit::{BarState, Glide};
use crate::workspace::{Below, COMMANDS, Edge, Finder, SearchPanel, Sizes, TermTab};

/// What to do when Git did not start.
pub const GET_GIT: &str = "If Git is not installed, get it at https://git-scm.com/downloads, then close Kernel and start it again.";

/// How often the window looks at a few folder times for a new checkpoint. It starts no process.
pub(crate) const WATCH: Duration = quarter_kit::inputs::EVERY;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Files,
    Search,
    Git,
}

impl Side {
    /// Its name in the kit's dock, which remembers it.
    pub fn key(self) -> &'static str {
        match self {
            Side::Files => "files",
            Side::Search => "search",
            Side::Git => "git",
        }
    }
}

/// The agent's panel at the right, in the dock.
const AGENT: &str = "agent";

/// The dock as it starts the first time: files open at the left, the agent closed, the sizes Kernel always had.
pub fn first_dock(file: Option<PathBuf>) -> Dock {
    let s = Sizes::default();
    Dock::load(file, [Some(Side::Files.key()), None, None], [s.left, s.right, s.below])
}

/// Compare the picked checkpoint with the files now, or with the checkpoint before it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Span {
    SinceHere,
    ThisStep,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Pick {
    pub session: String,
    pub n: u32,
}

impl Pick {
    pub fn name(&self) -> String {
        format!("{}/{}", self.session, self.n)
    }
}

pub enum Problem {
    /// The folder has no Git repository, so there is nowhere to keep checkpoints.
    NoRepository,
    NoEngine(String),
    Other(String),
}

/// The right side of the Changes tab.
/// One row on screen: a whole line of the diff, or a piece of one that is wrapped.
pub struct Piece {
    pub row: usize,
    pub part: std::ops::Range<usize>,
}

pub enum FileView {
    Loading,
    Diff { rows: Vec<DiffRow>, widest: usize, truncated: bool },
    /// A part, with the old one over the new.
    Part(Entity<quarter_kit::part::PartPage>),
    /// No lines to show, and why.
    Note { title: String, lines: Vec<String> },
}

pub struct FileTab {
    pub path: PathBuf,
    pub title: String,
    /// None for a file that cannot be edited here: binary, too big or gone.
    pub editor: Option<Entity<Editor>>,
    pub viewer: Option<crate::viewer::Viewer>,
    /// Set when another Quarter app knows this file.
    pub known: Option<crate::told::Known>,
    /// Set when it is a conversation.
    pub talk: Option<crate::talk::Page>,
    /// Set for a Markdown file: what is drawn beside its source.
    pub markdown: Option<Entity<crate::markdown::MarkdownView>>,
    pub preview: Preview,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Changes,
    /// Pins and clocks of an `.ioc`, only while that page is open.
    Pins,
    File(usize),
}

pub struct Project {
    pub root: PathBuf,
    pub name: String,
    pub branch: Option<String>,
    pub connected: bool,
    stamp: Option<(SystemTime, usize)>,
    pub raw: Option<Sessions>,
    pub list: Option<SessionsView>,
    pub problem: Option<Problem>,
    pub pick: Option<Pick>,
    pub span: Span,
    pub detail: Option<SessionDetail>,
    pub file: Option<String>,
    /// What Git ignores, differs from the picked checkpoint, and has a copy in the vault.
    pub kept: Vec<Difference>,
    pub view: Option<FileView>,
    /// What another Quarter app says about the file in `view`.
    pub told: Option<(String, quarter_explain::Told)>,
    pub overview: Option<Arc<kernel::overview::Overview>>,
    pub tree: Vec<TreeRow>,
    pub(crate) expanded: HashSet<PathBuf>,
    pub tabs: Vec<FileTab>,
    pub tab: Tab,
    /// The files whose tabs were closed, the last one at the end, with the line and column of the cursor.
    pub closed: Vec<(PathBuf, usize, usize)>,
    pub terms: Vec<TermTab>,
    pub agent: Option<Entity<crate::term_view::TermView>>,
    /// What runs in it.
    pub agent_name: &'static str,
    pub setup: Option<ProjectSetup>,
    pub index: Option<Arc<FileIndex>>,
    pub last_task: Option<String>,
    pub trail: crate::workspace::Trail,
    pub servers: crate::servers::Servers,
    pub around: crate::panels::Around,
    pub c: crate::cwork::CWork,
    pub talk: crate::talk::Talk,
    pub whole: crate::whole::Whole,
    /// Set while two versions are compared that the person chose.
    pub release: Option<crate::release::Release>,
    /// Pins and clocks of a project of STM32CubeMX, once they were opened.
    pub pins: Option<crate::pins::PinPage>,
    pub trials: crate::trials::Trials,
    pub debug: crate::debugging::Debugging,
    /// Upload and watch: the one that runs or ran last, and when the board last took firmware.
    pub flash: crate::flash::Flash,
    /// Where the flash and RAM of the last build went.
    pub size: crate::size::Sizes,
    /// What the files of the other apps say of names in the code, and when they were read.
    pub known: Option<(Arc<kernel::known::Known>, std::time::Instant)>,
    sessions_ticket: u64,
    review_ticket: u64,
    show_ticket: u64,
    pub diff_scroll: UniformListScrollHandle,
    pub tree_scroll: UniformListScrollHandle,
}

impl Project {
    /// The path from the project's top folder, with forward slashes.
    pub fn relative(&self, path: &Path) -> Option<String> {
        Some(path.strip_prefix(&self.root).ok()?.to_string_lossy().replace('\\', "/"))
    }

    /// The patterns of the files that the project hides everywhere, for a look at its code. Code that is only hidden from search
    /// is still compiled, so it counts.
    pub fn hidden(&self) -> Vec<String> {
        self.setup.as_ref().map(|s| s.files_excluded().to_vec()).unwrap_or_default()
    }

    pub fn session(&self) -> Option<&Session> {
        let p = self.pick.as_ref()?;
        self.raw.as_ref()?.sessions.iter().find(|s| s.session == p.session)
    }
}

#[derive(Clone)]
pub struct Notice {
    pub text: String,
    pub detail: Option<String>,
    pub good: bool,
    /// The way back after a put-back: what the button says, and the checkpoint it goes to.
    pub back: Option<(&'static str, String)>,
    /// A program that is missing, and how to get it.
    pub get: Option<kernel::get::Get>,
}

pub enum Dialog {
    /// `extra` is what Git ignores and the vault has: it goes along unless the person turns that off.
    Plan { view: Box<PutBackPlanView>, paths: Vec<String>, running: bool, changed: bool, extra: Vec<Difference>, with_extra: bool },
    Connect { file: String, text: Result<String, String> },
    Clone { input: Entity<Input>, running: bool },
    /// A new name for what stands at a place.
    Rename { input: Entity<Input>, old: String, path: PathBuf, pos: quarter_lsp::LspPos, client: std::sync::Arc<quarter_lsp::Client>, running: bool, asked: crate::mend::Asked },
    /// Make, rename or delete a file or folder of the project. `ask` is the question of a delete, `said` what was refused.
    Files { job: kernel::fileops::Job, input: Option<Entity<Input>>, ask: String, said: Option<String> },
    /// A new branch from the Git panel: its name, what Git refused, and whether Git is at it.
    Branch { input: Entity<Input>, said: Option<String>, running: bool },
    /// What can be done about a place: fixes, and other changes.
    Fixes { all: Vec<quarter_lsp::Action>, client: std::sync::Arc<quarter_lsp::Client>, running: bool, asked: crate::mend::Asked },
}

pub struct LogLine {
    pub at: String,
    pub text: String,
    pub good: bool,
}

pub struct Kernel {
    pub focus: FocusHandle,
    /// The hold of the keyboard of what lies over the window: a dialog, or the list of all tasks.
    pub over_focus: FocusHandle,
    /// File, Edit, View and the others in the title bar.
    pub menus: gpui::Entity<quarter_kit::menu::MenuBar>,
    pub theme: Theme,
    /// The folders opened lately, newest first, at most eight.
    pub recent: Vec<PathBuf>,
    /// The folders the person added by hand, such as the repositories of a table. None of them is pushed out.
    pub kept: Vec<PathBuf>,
    /// The folders whose repositories were shown as one table, newest first. `kernel --repos` opens the first.
    pub tables: Vec<PathBuf>,
    /// The windows this one started on other repositories.
    pub windows: kernel::project::Opened,
    /// Projects found in a folder the person picked, to add or leave.
    pub nearby: Vec<PathBuf>,
    /// All repositories of a folder the person picked, as one table.
    pub fleet: Option<crate::welcome::Fleet>,
    pub project: Option<Project>,
    /// The page about a crash, and whether it is in front. It keeps what was written when somebody leaves it.
    pub crash: Option<crate::crashes::Crashes>,
    pub at_crash: bool,
    pub engine: String,
    pub engine_version: Option<Result<String, String>>,
    /// The toast about a missing engine was closed.
    pub engine_said: bool,
    /// Settings, About says that the address and the report were copied, until the settings are opened again.
    pub feedback_copied: bool,
    pub commands: Palette,
    pub finder: Option<Finder>,
    pub search: Option<SearchPanel>,
    pub keys: Vec<Binding>,
    pub page: Page,
    /// How far the side panels are open now, in pixels, as they slide.
    pub slide: [Glide; 3],
    pub bars: Vec<Entity<BarState>>,
    pub sizes: Sizes,
    /// Which panel is open at the left and the right, and the sizes, as the kit remembers them for the next start.
    pub dock: Dock,
    /// Shift pressed twice opens Search everywhere.
    pub shift: quarter_kit::everywhere::DoubleShift,
    pub drag: Option<Edge>,
    pub right_open: bool,
    /// Long lines of a diff go on in the next row.
    pub wrap: bool,
    /// How many characters fit in a row of the diff, as it was last drawn.
    pub diff_cols: std::rc::Rc<std::cell::Cell<usize>>,
    pub below: Option<Below>,
    /// The list of tasks under the Run button is open.
    pub menu: Option<()>,
    pub dialog: Option<Dialog>,
    pub notice: Option<Notice>,
    /// The words of the good-news toast that already has its six seconds running.
    pub toast_armed: Option<String>,
    pub log: Vec<LogLine>,
    pub side: Option<Side>,
    /// What a panel showed last, so it has something in it while it slides shut.
    pub last_side: Side,
    pub last_below: Option<Below>,
    pub busy: usize,
    /// Something takes long enough to say so. Short work is not shown: it would only flicker.
    pub slow: bool,
    /// How often it got slow, to say something else each time.
    pub jobs: usize,
    /// One for each of `kernel::tools::TOOLS`, once they were looked for.
    pub tools: Vec<Option<kernel::tools::Found>>,
    pub glances: std::collections::HashMap<PathBuf, kernel::git::Glance>,
    /// The Quarter apps on this computer.
    pub suite: Vec<quarter_link::Installed>,
    /// A file to open once the window can focus it, as another app asked.
    pub(crate) bring: Option<(PathBuf, Option<usize>)>,
    /// Counts what was typed, to save once it stops.
    pub typed: usize,
    /// The file and the text that a press of close warned about. A second press drops it only while both are the
    /// same: a tab number moves when a tab to its left closes, and the text moves with every letter typed.
    closing: Option<(PathBuf, u64)>,
    pub sure: quarter_kit::titlebar::Once,
    reopen: bool,
    /// How often a press asked for trust again, and what that note said: it stands out, and comes in again for each press.
    pub insist: (u32, String),
    /// Another window is in front: the whole code of the project is looked at less often until this one comes back.
    pub away: bool,
    /// The report that is being saved.
    pub saving: Option<quarter_kit::work::Job>,
    _active: Subscription,
}

fn commands() -> Palette {
    let mut p = Palette::new();
    for (id, title) in COMMANDS {
        p.register(id, title, Capability::Checkpoints).expect("command ids are unique");
    }
    p
}

fn recent_file() -> Option<PathBuf> {
    Some(config_dir()?.join("recent.json"))
}

fn kept_file() -> Option<PathBuf> {
    Some(config_dir()?.join("kept.json"))
}

fn tables_file() -> Option<PathBuf> {
    Some(config_dir()?.join("tables.json"))
}

/// A file of what this window keeps for next time.
fn keeps(name: &str) -> Option<PathBuf> {
    // The window tests run at the same time and share one settings folder: each has files of its own.
    #[cfg(test)]
    let name = &format!("{:?}-{name}", std::thread::current().id());
    Some(config_dir()?.join(name))
}

/// Keeps which folder is open, for the next start. Closing the project forgets it.
fn keep_last(root: Option<&Path>) {
    let Some(f) = keeps("last.json") else { return };
    match root {
        Some(r) => {
            let _ = f.parent().map(std::fs::create_dir_all);
            let _ = quarter_link::whole(&f, serde_json::json!(r).to_string());
        }
        None => _ = std::fs::remove_file(f),
    }
}

/// The folder that comes back when Kernel is started with nothing to open: the one that was open, if it is still there.
/// Opening it has the same trust rules as any other way.
pub fn start_folder(bare: bool, cx: &App) -> Option<PathBuf> {
    if !bare || !quarter_kit::prefs(cx).on("window.reopen") {
        return None;
    }
    let text = std::fs::read_to_string(keeps("last.json")?).ok()?;
    serde_json::from_str::<PathBuf>(&text).ok().filter(|p| p.is_dir())
}

/// The folder of the table that was shown last, for `kernel --repos` without a folder.
pub fn last_table() -> Option<PathBuf> {
    tables_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| project::parse_recent(&t).into_iter().find(|p| p.is_dir()))
}

/// Kernel's first settings file held the look and the keys, which all Quarter apps share now.
pub fn bring_old_settings() {
    let Some(dir) = quarter_kit::settings::quarter_dir().filter(|d| !d.join("settings.json").exists()) else { return };
    let old = std::fs::read_to_string(dir.join("Kernel/settings.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let Some(serde_json::Value::Object(mut old)) = old else { return };
    old.retain(|k, _| k == "look" || k == "keys");
    if !old.is_empty() {
        let _ = std::fs::write(dir.join("settings.json"), format!("{:#}\n", serde_json::Value::Object(old)));
    }
}

/// A small file with something for each project. One that cannot be read is set aside and not written over, since it
/// holds what was kept for every other project too.
pub(crate) fn kept_list(f: &Path) -> serde_json::Map<String, serde_json::Value> {
    let Ok(text) = std::fs::read(f) else { return Default::default() };
    if text.iter().all(u8::is_ascii_whitespace) {
        return Default::default();
    }
    serde_json::from_slice(&text).unwrap_or_else(|_| {
        let _ = std::fs::rename(f, f.with_extension("unreadable.json"));
        Default::default()
    })
}

pub(crate) fn keep_list(f: &Path, all: serde_json::Map<String, serde_json::Value>) {
    let _ = f.parent().map(std::fs::create_dir_all);
    let _ = quarter_link::whole(f, serde_json::Value::Object(all).to_string());
}

/// Changes such a list while no other window does. Without that, two windows that keep something in one moment each write
/// what they read before, and what the first one kept is gone. A lock that does not come soon, or a folder that knows no
/// locks, does not hold the window.
pub(crate) fn change_list(f: &Path, change: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>)) {
    let _ = f.parent().map(std::fs::create_dir_all);
    let lock = std::fs::File::options().create(true).truncate(false).write(true).open(f.with_extension("lock")).ok();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while lock.as_ref().is_some_and(|l| matches!(l.try_lock(), Err(std::fs::TryLockError::WouldBlock))) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut all = kept_list(f);
    change(&mut all);
    keep_list(f, all);
    drop(lock);
}

pub fn config_dir() -> Option<PathBuf> {
    Some(quarter_kit::settings::quarter_dir()?.join("Kernel"))
}


fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Kernel {
    pub fn new(folder: Option<PathBuf>, line: Option<usize>, review: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        quarter_kit::keep_focus(&focus, window, cx);
        let active = cx.observe_window_activation(window, |this, window, cx| {
            this.away = !window.is_window_active();
            if !this.away {
                this.look_at_files(true, cx);
                this.pins_again(cx);
                this.refresh(cx);
                this.read_git(true, cx);
                this.read_around(cx);
                this.find_suite(cx);
                quarter_kit::settings::reload(cx);
            } else if quarter_kit::prefs(cx).choice("editor.save") == "leave" {
                this.save_all(cx);
            }
        });
        cx.observe_window_appearance(window, |k, window, cx| k.use_settings(window, cx)).detach();
        cx.observe_global_in::<quarter_kit::Prefs>(window, |k, window, cx| k.use_settings(window, cx)).detach();
        let recent =
            recent_file().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| project::parse_recent(&t)).unwrap_or_default();
        let theme = quarter_kit::theme_for(window, cx);
        let menus = cx.new(|_| quarter_kit::menu::MenuBar::new(theme.clone(), vec![]));
        cx.subscribe_in(&menus, window, |k: &mut Self, _, e: &quarter_kit::menu::Pick, w, cx| k.run_command(&e.0, w, cx)).detach();
        let dock = first_dock(config_dir().map(|d| d.join("dock.json")));
        let mut this = Kernel {
            focus,
            over_focus: cx.focus_handle(),
            menus,
            theme,
            recent,
            kept: kept_file().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| project::parse_kept(&t)).unwrap_or_default(),
            tables: tables_file().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| project::parse_recent(&t)).unwrap_or_default(),
            windows: Default::default(),
            nearby: vec![],
            fleet: None,
            project: None,
            crash: None,
            at_crash: false,
            engine: engine_for_this_app(),
            engine_version: None,
            engine_said: false,
            feedback_copied: false,
            commands: commands(),
            finder: None,
            search: None,
            keys: crate::keys(cx),
            page: Page::Projects,
            slide: [Glide::at(0.); 3],
            bars: (0..4).map(|_| BarState::new(cx)).collect(),
            sizes: Sizes { left: dock.size(Place::Left), right: dock.size(Place::Right), below: dock.size(Place::Bottom), ..Sizes::default() },
            drag: None,
            right_open: dock.is_open(Place::Right, AGENT),
            wrap: true,
            diff_cols: Default::default(),
            below: None,
            menu: None,
            dialog: None,
            notice: None,
            toast_armed: None,
            log: vec![],
            // Search and Git need a project to fill them, so a window starts with the files where either was.
            side: dock.shown(Place::Left).map(|_| Side::Files),
            dock,
            shift: Default::default(),
            last_side: Side::Files,
            last_below: None,
            busy: 0,
            slow: false,
            jobs: 0,
            tools: vec![],
            glances: Default::default(),
            suite: vec![],
            bring: None,
            typed: 0,
            closing: None,
            sure: Default::default(),
            reopen: false,
            insist: Default::default(),
            away: false,
            saving: None,
            _active: active,
        };
        this.ask_version(cx);
        let weak = cx.entity().downgrade();
        let (ask, save, dropped, told) = (weak.clone(), weak.clone(), weak.clone(), weak.clone());
        let typed = weak.clone();
        ask_before_close(
            window,
            cx,
            // Typed words that no file holds ask once, as leaving the project does. The second press means it.
            move |cx| typed.update(cx, |k, cx| {
                let go = k.may_leave("closing the window", None, cx);
                cx.notify();
                go
            }).unwrap_or(true),
            move |cx| ask.update(cx, |k, cx| { k.keep_reason(cx); k.keep_tabs(cx); k.close_question(cx) }).ok().flatten(),
            // Save in the window's question. Files are saved here and now, without formatting, so the answer is known at
            // once; a save that waited for a dialog or a formatter left the window open and said nothing. The fault
            // registers have no file yet: their page opens with its save dialog, and the window says so.
            move |_, cx| save.update(cx, |k, cx| {
                k.save_all(cx);
                k.save_pins(cx);
                if k.crash.as_ref().is_some_and(|c| c.unsaved(cx)) {
                    k.tell("Save the report, then close again.", Some("The fault registers are only in this window until the report is saved.".into()));
                    k.open_crash(cx);
                    k.keep_crash(As::Page, cx);
                } else if k.unsaved(cx) {
                    // Of a file that another program changed the editor says it once. Any other reason it says each time, after this.
                    let why = crate::workspace::held_words(&k.held_back(cx)).map(|(names, how)| format!("Not saved: {names}. {how} ")).unwrap_or_default();
                    k.tell("Some files were not saved, so the window stays open.", Some(format!("{why}Close again and choose Don't save to drop what you typed.")));
                }
                cx.notify();
                k.close_question(cx).is_none()
            }).unwrap_or(false),
            // Don't save: the copies kept for a crash go too, so a later open does not bring the dropped text back.
            move |cx| _ = dropped.update(cx, |k, cx| k.forget_drafts(cx)),
            // The first close that would leave Kernel beside the clock: the window says so, and stays open this once.
            move |cx| _ = told.update(cx, |k, cx| {
                k.note(crate::tray::TOLD, Some(crate::tray::TOLD_MORE.into()), false, None);
                cx.notify();
            }),
        );
        crate::tray::init(window, cx);
        this.find_tools(cx);
        this.look_at_recent(cx);
        this.find_suite(cx);
        if let Some(report) = config_dir().and_then(|d| quarter_kit::crash::last(&d)) {
            this.tell("Kernel stopped by a mistake of its own last time.", Some(format!("Text you had not saved comes back with its file. What happened is in {}. Nothing was sent.", report.display())));
        }
        if let Some(f) = folder.and_then(|f| std::path::absolute(f).ok()) {
            if let Some((elf, text)) = kernel::crash::sample::find(&f).filter(|_| !f.join(".git").exists()) {
                this.open_crash_with(&elf, text.as_deref(), cx);
            } else if f.is_file() {
                this.bring = Some((f.clone(), line));
                this.open_folder(f.parent().unwrap_or(&f), cx);
            } else {
                this.open_folder(&f, cx);
            }
            if let Some(words) = review {
                this.open_release(Some(words), cx);
                // What was open here before does not come in front of it.
                this.reopen = false;
            }
        }
        // After the folder, as that clears what the window said before.
        if let Some(d) = config_dir() {
            this.say_kept_words(&d);
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH).await;
                let on = this.update(cx, |k, cx| {
                    // Also while another window is in front: an editor beside Kernel is the usual case.
                    k.look_at_files(false, cx);
                    k.look_for_checkpoints(cx);
                });
                if on.is_err() {
                    break;
                }
            }
        })
        .detach();
        this
    }

    /// Says that Kernel is here, and looks which other Quarter apps are.
    fn find_suite(&mut self, cx: &mut Context<Self>) {
        self.ask(
            cx,
            || {
                let Some(dir) = quarter_link::cards_dir() else { return vec![] };
                if let Ok(me) = std::env::current_exe() {
                    let _ = quarter_link::announce(&dir, quarter_shell::theme::AppId::Kernel, env!("CARGO_PKG_VERSION"), &me);
                }
                quarter_link::installed(&dir)
            },
            |k, found, _| k.suite = found,
        );
    }

    pub fn say(&mut self, text: impl Into<String>, good: bool) {
        self.log.push(LogLine { at: when::now_clock(), text: text.into(), good });
        if self.log.len() > 500 {
            self.log.remove(0);
        }
    }

    /// Says that this folder runs nothing of its own yet, with the button that trusts it. Nothing is remembered on Not now.
    pub fn ask_trust(&mut self) -> bool {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return false };
        match kernel::trust::check(&root) {
            Ok(()) => false,
            Err(_) => {
                self.note(kernel::trust::ASK, Some("Its Git hooks, tools, tests and agents wait until you trust it. Reading, search and history work now.".into()), false, None);
                true
            }
        }
    }

    /// A press that waits for trust: the note is there already, so it names what was pressed and stands out.
    pub fn insist_for(&mut self, what: &str) {
        let detail = format!("{what} waits until you trust this folder. Nothing was started.");
        self.note(kernel::trust::ASK, Some(detail.clone()), false, None);
        self.insist = (self.insist.0 + 1, detail);
    }

    /// Trusts the open folder and what is in it now.
    pub fn trust_project(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        match kernel::trust::trust_now(&root, false) {
            Ok(()) => {
                self.note("This folder is trusted. Its tools may run now.", None, true, None);
                // What waited starts now: language servers for the open files, and the pull requests.
                self.serve_again(cx);
                self.read_online(cx);
            }
            Err(e) => self.tell("This folder was not trusted.", Some(e)),
        }
        cx.notify();
    }

    pub fn note(&mut self, text: impl Into<String>, detail: Option<String>, good: bool, back: Option<(&'static str, String)>) {
        let text = text.into();
        self.say(match &detail {
            Some(d) => format!("{text} {d}"),
            None => text.clone(),
        }, good);
        self.notice = Some(Notice { text, detail, good, back, get: None });
    }

    fn source(&self) -> Option<UndoSource> {
        let root = &self.project.as_ref()?.root;
        Some(UndoSource::new(ProcessRunner::new(self.engine.clone()), root.to_string_lossy()))
    }

    fn vault(&self) -> Option<Vault> {
        Some(Vault::open(&kernel::api::data_dir()?, &self.project.as_ref()?.root))
    }

    /// Copies what Git ignores for a checkpoint that was just taken. One from before this window was open is
    /// left without: the files may have moved on since.
    fn keep_ignored(&mut self, cx: &mut Context<Self>) {
        if !quarter_kit::prefs(cx).on("checkpoints.ignored") {
            return;
        }
        let Some(vault) = self.vault() else { return };
        let Some(raw) = self.project.as_ref().and_then(|p| p.raw.as_ref()) else { return };
        let newest = raw.sessions.iter().flat_map(|s| s.checkpoints.iter().map(move |c| (c, c.name(&s.session)))).max_by(|a, b| a.0.created.cmp(&b.0.created));
        let Some((at, name)) = newest.map(|(c, n)| (c.created.clone(), n)) else { return };
        if !when::is_fresh(&at, 15) || vault.has(&name) {
            return;
        }
        self.ask(cx, move || vault.keep(&name), |k, out, _| {
            if let Err(e) = out {
                k.say(format!("Files that Git ignores were not copied: {e}"), false);
            }
        });
    }

    /// Runs `work` off the main thread, then `done` on it.
    pub fn ask<R: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> R + Send + 'static,
        done: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
    ) {
        self.busy += 1;
        if self.busy == 1 {
            self.jobs += 1;
            let job = self.jobs;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(350)).await;
                this.update(cx, |k, cx| {
                    if k.busy > 0 && k.jobs == job {
                        k.slow = true;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.spawn(async move |this, cx| {
            let out = cx.background_spawn(async move { work() }).await;
            this.update(cx, |k, cx| {
                k.busy = k.busy.saturating_sub(1);
                k.slow &= k.busy > 0;
                done(k, out, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn ask_version(&mut self, cx: &mut Context<Self>) {
        let source = UndoSource::new(ProcessRunner::new(self.engine.clone()), ".");
        self.ask(cx, move || source.version(), |k, out, _| {
            match &out {
                Ok(v) => k.say(format!("Engine {} is ready.", v.version), true),
                Err(_) => k.say(crate::welcome::ENGINE_GAP, false),
            }
            k.engine_version = Some(out.map(|v| v.version).map_err(|e| e.to_string()));
        });
    }

    // ---------- folders

    pub fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = rx.await;
            this.update(cx, |k, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(p) = paths.first() {
                        k.open_folder(p, cx);
                    }
                }
                Ok(Err(e)) => {
                    k.note("The folder window did not open.", Some(e.to_string()), false, None);
                    cx.notify();
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    pub fn open_folder(&mut self, path: &Path, cx: &mut Context<Self>) {
        quarter_kit::timing::until_drawn("Open a project");
        let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        if !full.is_dir() {
            self.note(format!("{} is not a folder.", full.display()), None, false, None);
            return cx.notify();
        }
        // The open folder and its tabs go away here. Files with edits not saved keep it open, as Close Project does.
        if self.unsaved(cx) {
            self.note("Some files have changes that are not saved.", Some(format!("Save them or close their tabs first, then open {}.", full.display())), false, None);
            return cx.notify();
        }
        if !self.may_leave(&format!("opening {}", full.display()), None, cx) {
            return cx.notify();
        }
        self.keep_reason(cx);
        self.keep_debug(cx);
        self.keep_tabs(cx);
        let root = kernel::api::top_folder(&full);
        let expanded = HashSet::new();
        self.say(format!("Opened {}.", root.display()), true);
        self.notice = None;
        self.dialog = None;
        self.at_crash = false;
        // After the notice is cleared, so that a list that was not saved is said.
        self.remember_recent(format!("{} was not added to the folders opened lately. Open it again to add it.", root.display()), |l| project::push_recent(l, &root));
        self.project = Some(Project {
            name: root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string()),
            branch: project::branch(&root),
            connected: false,
            stamp: project::checkpoint_stamp(&root),
            raw: None,
            list: None,
            problem: None,
            pick: None,
            span: Span::SinceHere,
            detail: None,
            file: None,
            kept: vec![],
            view: None,
            told: None,
            overview: None,
            tree: project::tree_rows(&root, &expanded),
            expanded,
            tabs: vec![],
            tab: Tab::Overview,
            closed: vec![],
            terms: vec![],
            agent: None,
            agent_name: "",
            setup: None,
            index: None,
            last_task: None,
            trail: Default::default(),
            servers: Default::default(),
            around: Default::default(),
            c: Default::default(),
            talk: Default::default(),
            whole: Default::default(),
            release: None,
            pins: None,
            trials: Default::default(),
            debug: Default::default(),
            flash: Default::default(),
            size: Default::default(),
            known: None,
            sessions_ticket: 0,
            review_ticket: 0,
            show_ticket: 0,
            diff_scroll: UniformListScrollHandle::new(),
            tree_scroll: UniformListScrollHandle::new(),
            root,
        });
        keep_last(self.project.as_ref().map(|p| p.root.as_path()));
        self.finder = None;
        self.search = None;
        self.menu = None;
        // Search and Git are filled by a press on them: kept open over another folder, one had no box to type in.
        if matches!(self.side, Some(Side::Search | Side::Git)) {
            self.side = Some(Side::Files);
        }
        // The overview has the room until something happens below it.
        self.below = None;
        self.reopen = true;
        self.refresh(cx);
        // Opening only reads. The bar says what waits, once, until the folder is trusted.
        self.ask_trust();
        self.read_project(cx);
        self.remember_linux();
        self.remember_debug(cx);
        self.remember_env();
        self.read_git(true, cx);
        self.read_around(cx);
    }

    /// Looks for repositories in a folder the person picks, three folders deep, and lists them. No folder is
    /// looked into without being picked.
    pub fn look_for_projects(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Look here".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(dir) = paths.into_iter().next() else { return };
            this.update(cx, |k, cx| {
                k.survey(dir.clone(), cx);
                k.ask(cx, move || project::find_repositories(&dir, 3, 60), |k, found, cx| {
                    let shown = k.shown();
                    let fresh: Vec<PathBuf> = found.into_iter().filter(|p| !shown.contains(p)).collect();
                    if fresh.is_empty() && k.fleet.as_ref().is_none_or(|f| f.repos.as_ref().is_some_and(Vec::is_empty)) {
                        k.tell("No other projects with Git are in that folder.", None);
                    }
                    k.nearby = fresh;
                    cx.notify();
                });
            })
            .ok();
        })
        .detach();
    }

    /// Tells the dock what is open now. It writes only when that changed, so a press is remembered and a frame is not.
    pub fn keep_dock(&mut self) {
        self.dock.set(Place::Left, self.side.map(Side::key));
        self.dock.set(Place::Right, self.right_open.then_some(AGENT));
    }

    /// The sizes of the panels, once an edge was let go.
    pub fn keep_sizes(&mut self) {
        let s = &self.sizes;
        for (p, v) in [(Place::Left, s.left), (Place::Right, s.right), (Place::Bottom, s.below)] {
            self.dock.resize(p, v);
        }
        self.dock.save();
    }

    /// Changes the list of folders opened lately on disk, where another window may have changed it a moment ago, and
    /// takes the result as this window's own. When the list is refused (busy, or a folder that cannot be written), the
    /// note says why and `redo`: what was not saved and the one action that tries it again.
    pub fn remember_recent(&mut self, redo: String, change: impl FnOnce(Vec<PathBuf>) -> Vec<PathBuf>) {
        match recent_file() {
            Some(f) => match project::change_recent(&f, change) {
                Ok(l) => self.recent = l,
                Err(why) => self.note(why.to_string(), Some(redo), false, None),
            },
            None => self.recent = change(std::mem::take(&mut self.recent)),
        }
    }

    /// The same for the folders added by hand.
    pub fn remember_kept(&mut self, redo: String, change: impl FnOnce(Vec<PathBuf>) -> Vec<PathBuf>) {
        match kept_file() {
            Some(f) => match project::change_kept(&f, change) {
                Ok(l) => self.kept = l,
                Err(why) => self.note(why.to_string(), Some(redo), false, None),
            },
            None => self.kept = change(std::mem::take(&mut self.kept)),
        }
    }

    /// Remembers the folder of a table of repositories, merged into what other windows wrote.
    pub fn remember_table(&mut self, folder: &Path) {
        let redo = format!("{} was not added to the folders of tables. Show its table again to add it.", folder.display());
        match tables_file() {
            Some(f) => match project::change_tables(&f, |l| project::push_recent(l, folder)) {
                Ok(l) => self.tables = l,
                Err(why) => self.note(why.to_string(), Some(redo), false, None),
            },
            None => self.tables = project::push_recent(std::mem::take(&mut self.tables), folder),
        }
    }

    /// Keeps a folder in the list of the start page, however many others were opened since.
    pub fn keep_folder(&mut self, path: &Path) {
        self.remember_kept(format!("{} was not added to the start page. Add it again.", path.display()), |l| project::add_kept(l, path));
    }

    /// Takes a folder out of the start page's list, whichever list it is in.
    pub fn forget_folder(&mut self, path: &Path) {
        let redo = format!("{} is still on the start page. Remove it again.", path.display());
        self.remember_recent(redo.clone(), |mut l| {
            l.retain(|p| p != path);
            l
        });
        self.remember_kept(redo, |mut l| {
            l.retain(|p| p != path);
            l
        });
    }

    /// What the start page lists: the folders opened lately, then the ones added by hand.
    pub fn shown(&self) -> Vec<PathBuf> {
        let mut all = self.recent.clone();
        all.extend(self.kept.iter().filter(|p| !self.recent.contains(p)).cloned());
        all
    }

    /// Whether a file has edits that are not saved.
    fn unsaved(&self, cx: &Context<Self>) -> bool {
        self.project.iter().flat_map(|p| p.tabs.iter().filter_map(|t| t.editor.as_ref())).any(|e| e.read(cx).is_dirty()) || self.project.as_ref().and_then(|p| p.pins.as_ref()).is_some_and(crate::pins::PinPage::is_changed)
    }

    /// What was typed into a box of this project and is in no file: the commit message, the comments for the agent.
    fn typed(&self, cx: &Context<Self>) -> Option<String> {
        let p = self.project.as_ref()?;
        let message = p.around.message.as_ref().map(|m| m.read(cx).text().to_string()).unwrap_or_default();
        let draft = p.talk.draft.as_ref().map(|d| d.1.read(cx).text().to_string()).unwrap_or_default();
        typed_words(&message, p.talk.remarks.len(), &draft)
    }

    /// Whether the project may be left. Typed words that no file holds, and `running`, what runs and would stop, ask one
    /// question: the second press means it.
    fn may_leave(&mut self, doing: &str, running: Option<&str>, cx: &mut Context<Self>) -> bool {
        let typed = self.typed(cx);
        if (typed.is_none() && running.is_none()) || self.sure.sure("leave") {
            return true;
        }
        match (running, typed) {
            (Some(r), Some(what)) => self.note(format!("{r} still running in this project, and not kept yet: {what}."), Some(format!("Commit or send them first, or press again to drop them, stop what runs and go on with {doing}.")), false, None),
            (Some(r), None) => self.note(format!("{r} still running in this project."), Some(format!("Press again to stop what runs and go on with {doing}.")), false, None),
            (None, Some(what)) => self.note(format!("Not kept yet: {what}."), Some(format!("Commit or send them first, or press again to drop them and go on with {doing}.")), false, None),
            (None, None) => {}
        }
        false
    }

    /// Whether the window may go. It asks once when there are edits that are not saved.
    /// What is not saved, for the question when the window closes: None when nothing would be lost.
    pub fn close_question(&self, cx: &Context<Self>) -> Option<String> {
        unsaved_words(self.unsaved(cx), self.crash.as_ref().is_some_and(|k| k.unsaved(cx)))
    }

    #[allow(dead_code)]
    fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        // A reason that is being typed belongs to a decision that is kept.
        self.keep_reason(cx);
        let (files, registers) = (self.unsaved(cx), self.crash.as_ref().is_some_and(|k| k.unsaved(cx)));
        if !(files || registers) || self.sure.sure("window") {
            return true;
        }
        match (files, registers) {
            (true, true) => self.note("Some files and the fault registers are not saved.", Some("Save the files and the report, or close again to discard the changes.".into()), false, None),
            (true, _) => self.note("Some files have changes that are not saved.", Some("Save them, or close again to discard the changes.".into()), false, None),
            _ => {
                // The page with them comes to the front, for Save report… is there.
                self.open_crash(cx);
                self.note("The fault registers are not saved.", Some("Save the report, or close again to discard them.".into()), false, None);
            }
        }
        cx.notify();
        false
    }

    /// Back to the start page. Files with edits not saved keep the project open.
    pub fn close_project(&mut self, cx: &mut Context<Self>) {
        self.leave_project(None, cx);
    }

    /// As [`Self::close_project`]. `running` names what runs and stops with the project, so that one question asks about
    /// it and about typed words together.
    fn leave_project(&mut self, running: Option<String>, cx: &mut Context<Self>) {
        self.keep_reason(cx);
        if self.unsaved(cx) {
            self.note("Some files have changes that are not saved.", Some("Save them first, then close the project.".into()), false, None);
        } else if self.may_leave("closing the project", running.as_deref(), cx) {
            self.keep_debug(cx);
            self.keep_tabs(cx);
            keep_last(None);
            self.project = None;
            self.look_at_recent(cx);
            self.notice = None;
            self.below = None;
            self.search = None;
            self.menu = None;
        }
        cx.notify();
    }

    /// What runs in the project now and stops when it closes, with its verb: "A task is", "2 terminals and the coding
    /// agent are". None when nothing runs.
    fn running_words(&self, cx: &Context<Self>) -> Option<String> {
        let p = self.project.as_ref()?;
        let live = |task: bool| p.terms.iter().filter(|t| t.task.is_some() == task && t.view.read(cx).is_running()).count();
        let count = |n: usize, one: &str, many: &str| match n {
            0 => None,
            1 => Some(one.to_string()),
            n => Some(format!("{n} {many}")),
        };
        let agent = p.agent.as_ref().is_some_and(|a| a.read(cx).is_running());
        let parts: Vec<String> = [count(live(false), "a terminal", "terminals"), count(live(true), "a task", "tasks"), agent.then(|| "the coding agent".to_string())].into_iter().flatten().collect();
        let many = parts.len() > 1 || live(false) > 1 || live(true) > 1;
        let words = match parts.as_slice() {
            [] => return None,
            [one] => one.clone(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        };
        let mut c = words.chars();
        let first = c.next().map(|f| f.to_uppercase().collect::<String>()).unwrap_or_default();
        Some(format!("{first}{} {}", c.as_str(), if many { "are" } else { "is" }))
    }

    /// The Kernel mark at the top left: back to Start, with its Recent and Examples. An open project closes as File, Close
    /// this project closes it. That stops its terminals, tasks and coding agent, so while one runs it asks first, in the
    /// same one question as typed words: a second press goes on.
    pub fn go_start(&mut self, cx: &mut Context<Self>) {
        if self.project.is_some() {
            let running = self.running_words(cx);
            self.leave_project(running, cx);
        }
        if self.project.is_none() {
            self.page = crate::welcome::Page::Projects;
            self.at_crash = false;
        }
        cx.notify();
    }

    /// Which files and folders are open in this project and where the person is in each, so it opens the same way next time.
    pub(crate) fn keep_tabs(&self, cx: &App) {
        // Before last time's files are back there is nothing to say about them.
        if self.reopen {
            return;
        }
        let (Some(p), Some(f)) = (&self.project, keeps("open.json")) else { return };
        let kept: Vec<(usize, &FileTab, String)> = p.tabs.iter().enumerate().filter(|(_, t)| t.talk.is_none()).filter_map(|(i, t)| Some((i, t, p.relative(&t.path)?))).collect();
        let tabs: Vec<&String> = kept.iter().map(|k| &k.2).collect();
        let places: Vec<_> = kept.iter().map(|k| k.1.editor.as_ref().map(|e| e.read(cx).place())).collect();
        let dirs: Vec<String> = p.expanded.iter().filter_map(|d| p.relative(d)).collect();
        let at = match p.tab {
            Tab::File(i) => kept.iter().position(|k| k.0 == i).map_or(-2, |n| n as i64),
            Tab::Changes => -1,
            Tab::Overview | Tab::Pins => -2,
        };
        let key = p.root.to_string_lossy().into_owned();
        let now = serde_json::json!({ "tabs": tabs, "at": at, "places": places, "dirs": dirs });
        change_list(&f, |all| {
            all.shift_remove(&key);
            all.insert(key, now);
            while all.len() > 50 {
                let Some(oldest) = all.keys().next().cloned() else { break };
                all.shift_remove(&oldest);
            }
        });
    }

    /// Opens the files that were open when this project was last closed. Called once the window can focus them.
    pub fn open_kept_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.reopen) {
            return;
        }
        self.open_tabs_again(window, cx);
        if let Some((f, line)) = self.bring.take() {
            self.open_file_at(&f, line, 1, window, cx);
        }
    }

    fn open_tabs_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let Some(v) = keeps("open.json")
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .map(|v| v[root.to_string_lossy().as_ref()].clone())
        else {
            return;
        };
        if let Some(p) = &mut self.project {
            p.expanded.extend(v["dirs"].as_array().into_iter().flatten().filter_map(|d| d.as_str()).map(|d| root.join(d)).filter(|d| d.is_dir()));
            p.tree = project::tree_rows(&p.root, &p.expanded);
        }
        for (i, t) in v["tabs"].as_array().into_iter().flatten().enumerate() {
            let Some(path) = t.as_str().map(|t| root.join(t)).filter(|p| p.is_file()) else { continue };
            self.open_file(&path, window, cx);
            let place = serde_json::from_value::<(usize, usize, f32, f32)>(v["places"][i].clone());
            if let (Ok(place), Some(e)) = (place, self.editor().cloned()) {
                e.update(cx, |e, cx| e.put_back_place(place, cx));
            }
        }
        if let Some(p) = &mut self.project {
            p.tab = match usize::try_from(v["at"].as_i64().unwrap_or(-1)) {
                Ok(i) if i < p.tabs.len() => Tab::File(i),
                _ if v["at"] == -1 => Tab::Changes,
                _ => Tab::Overview,
            };
            // The person was at none of these: the files of last time were opened for them.
            p.trail = Default::default();
        }
        // Opening each file kept the list as far as it was: keep it whole again.
        self.keep_tabs(cx);
    }

    /// Makes the drone sample and opens it on the review of the whole machine.
    pub fn open_quad(&mut self, cx: &mut Context<Self>) {
        // A checkpoint before the changes, so each of them can be put back. Without an engine the sample works all the same.
        let engine = self.engine.clone();
        self.make_sample(move |d| kernel::sample::create_quad(d, |root| _ = UndoSource::new(ProcessRunner::new(&engine), root.to_string_lossy()).take_checkpoint("before the changes")), true, cx);
    }

    /// Makes the sample project in the person's own folder and opens it.
    pub fn open_sample(&mut self, cx: &mut Context<Self>) {
        // A checkpoint when it is made, as the drone has, so a file changed as its README says can be put back. Without an
        // engine the way back is the last commit.
        let engine = self.engine.clone();
        self.make_sample(move |d| kernel::sample::create_then(d, |root| _ = UndoSource::new(ProcessRunner::new(&engine), root.to_string_lossy()).take_checkpoint("the sample as it came")), false, cx);
    }

    fn make_sample(&mut self, make: impl FnOnce(&Path) -> Result<PathBuf, String> + Send + 'static, changes: bool, cx: &mut Context<Self>) {
        let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from) else {
            self.tell("The sample was not made.", Some("Kernel did not find your own folder to put it in.".into()));
            return cx.notify();
        };
        let parent = home.join("Kernel samples");
        self.ask(
            cx,
            move || std::fs::create_dir_all(&parent).map_err(|e| e.to_string()).and_then(|()| make(&parent)),
            move |k, out, cx| match out {
                Ok(root) => {
                    // Kernel made this folder from its own sample: it is trusted from the start, recorded now.
                    let _ = kernel::trust::trust_now(&root, false);
                    k.open_folder(&root, cx);
                    if changes {
                        if let Some(p) = &mut k.project {
                            p.tab = Tab::Changes;
                        }
                        // What was open here before does not come in front of the review.
                        k.reopen = false;
                    }
                }
                Err(e) => k.tell("The sample was not made.", Some(e)),
            },
        );
    }

    pub fn tell(&mut self, text: &str, detail: Option<String>) {
        self.note(text, detail, false, None);
    }

    /// Uses the chosen look and keys, and keeps them for next time.
    /// The settings changed, here, in their window or in another Quarter app.
    fn use_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys = crate::keys(cx);
        if keys != self.keys {
            self.keys = keys;
            crate::bind(&self.keys, cx);
        }
        self.set_mode(quarter_kit::theme_for(window, cx).mode, cx);
        crate::tray::follow(cx);
    }

    /// The person asked for it, in the card that says why: checkpoints need a Git repository.
    pub fn create_repository(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let dir = root.clone();
        self.ask(
            cx,
            move || quarter_engine::git::works(&dir).run(&["init"]),
            move |k, out, cx| match out {
                Ok(o) if o.code == 0 => {
                    k.say("Created a Git repository in this folder.", true);
                    k.open_folder(&root, cx);
                }
                Ok(o) => k.note("Git did not create a repository.", Some(o.err), false, None),
                Err(e) => k.note("This folder has no Git repository yet.", Some(format!("{e} {GET_GIT}")), false, None),
            },
        );
    }

    pub fn toggle_dir(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.project {
            if !p.expanded.remove(path) {
                p.expanded.insert(path.to_path_buf());
            }
            p.tree = project::tree_rows(&p.root, &p.expanded);
            cx.notify();
        }
    }

    pub fn open_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor().is_some_and(|e| e.read(cx).path != path) {
            self.leave(cx);
        }
        let Some(p) = &self.project else { return };
        let ix = match p.tabs.iter().position(|t| t.path == path) {
            Some(ix) => ix,
            None => {
                let preview = project::preview(path);
                let viewer = crate::viewer::viewer_for(path);
                let has_rows = matches!(viewer, Some(crate::viewer::Viewer::Data { .. }));
                let editor = (viewer.is_none() && matches!(preview, Preview::Text(_))).then(|| self.make_editor(path, window, cx)).flatten();
                let viewer = match (viewer, &self.project) {
                    (Some(crate::viewer::Viewer::Part(_)), Some(p)) => {
                        let root = p.root.clone();
                        Some(crate::viewer::Viewer::Part(Some(self.part_page(&root, &path.to_string_lossy(), None, cx))))
                    }
                    (v, _) => v,
                };
                let markdown = editor.clone().filter(|_| kernel::markdown::is_markdown(path)).map(|e| self.make_markdown(e, cx));
                let Some(p) = &mut self.project else { return };
                p.tabs.push(FileTab {
                    markdown,
                    path: path.to_path_buf(),
                    title: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    // The editor has the text; only what it cannot show keeps a preview.
                    preview: if editor.is_some() { Preview::Text(vec![]) } else { preview },
                    editor,
                    viewer,
                    known: None,
                    talk: None,
                });
                let ix = p.tabs.len() - 1;
                if has_rows {
                    self.read_page(path, 0, 0, cx);
                }
                self.look_at_known(path, cx);
                ix
            }
        };
        if let Some(p) = &mut self.project {
            p.tab = Tab::File(ix);
        }
        self.keep_tabs(cx);
        self.read_lines(cx);
        self.focus_middle(window, cx);
        cx.notify();
    }

    /// What stands beside the lines of the file in front: who changed them, why, and what differs from the last commit.
    pub fn read_lines(&mut self, cx: &mut Context<Self>) {
        self.read_blame(cx);
        self.read_why(cx);
        self.mark_margins(cx);
    }

    /// Marks the lines that differ from the last commit, beside the line numbers.
    pub fn mark_margins(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor().cloned() else { return };
        let Some((root, rel)) = self.project.as_ref().and_then(|p| Some((p.root.clone(), p.relative(&editor.read(cx).path)?))) else { return };
        let (now, version) = (editor.read(cx).buffer.text(), editor.read(cx).buffer.version());
        self.ask(
            cx,
            move || {
                // Read as the editor reads the file, or each line with a letter that is not UTF-8 counts as changed.
                let was = crate::workspace::decoded(&quarter_engine::git::reads(&root).bytes(&["show", &format!("HEAD:{rel}")]).ok()?).0;
                Some(marks(&was.replace("\r\n", "\n"), &now.replace("\r\n", "\n")))
            },
            move |_, found, cx| {
                editor.update(cx, |e, cx| {
                    if e.buffer.version() == version {
                        e.marks = found.unwrap_or_default();
                        cx.notify();
                    }
                })
            },
        );
    }

    /// Closes a tab. One with edits not saved is saved first only when asked: here it stays open and says so.
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.project.as_ref().and_then(|p| p.tabs.get(ix)?.editor.clone());
        let this = editor.as_ref().filter(|e| e.read(cx).is_dirty()).map(|e| (e.read(cx).path.clone(), e.read(cx).buffer.version()));
        if !close_now(this.as_ref(), self.closing.as_ref()) {
            self.closing = this;
            self.note("This file has changes that are not saved.", Some("Save it, or close it again now, without typing, to drop them.".into()), false, None);
            return cx.notify();
        }
        self.closing = None;
        if let Some(t) = self.project.as_mut().and_then(|p| Some((p.tabs.get(ix)?.path.clone(), p))).filter(|(f, _)| f.is_file()) {
            let at = editor.as_ref().map(|e| e.read(cx).cursor()).map_or((0, 0), |c| (c.line, c.col));
            t.1.closed.push((t.0, at.0, at.1));
        }
        self.drop_tab(ix, cx);
        self.keep_tabs(cx);
        self.read_lines(cx);
        self.focus_middle(window, cx);
    }

    /// The tab that was closed last and is not open again, with the cursor where it was.
    pub fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some((path, line, col)) = self.project.as_mut().and_then(|p| p.closed.pop()) {
            if path.is_file() && self.project.as_ref().is_some_and(|p| p.tabs.iter().all(|t| t.path != path)) {
                self.open_file_at(&path, Some(line + 1), col + 1, window, cx);
                return self.focus_middle(window, cx);
            }
        }
    }

    /// The person chose to drop what is not saved: the drafts of those files go too.
    pub fn forget_drafts(&mut self, cx: &mut Context<Self>) {
        let Some(d) = config_dir() else { return };
        for p in self.project.iter().flat_map(|p| p.tabs.iter().filter_map(|t| t.editor.as_ref())).filter(|e| e.read(cx).is_dirty()).map(|e| e.read(cx).path.clone()).collect::<Vec<_>>() {
            quarter_kit::drafts::drop(&d, &p);
        }
    }

    pub(crate) fn drop_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(e) = self.project.as_ref().and_then(|p| p.tabs.get(ix)?.editor.clone()) {
            if let Some(d) = config_dir() {
                quarter_kit::drafts::drop(&d, &e.read(cx).path);
            }
            self.told_closed(&e, cx);
        }
        let Some(p) = &mut self.project else { return };
        if ix < p.tabs.len() {
            p.tabs.remove(ix);
            p.tab = match p.tab {
                Tab::File(a) if a > ix => Tab::File(a - 1),
                Tab::File(a) if a == ix && p.tabs.is_empty() => Tab::Overview,
                Tab::File(a) if a == ix => Tab::File(a.min(p.tabs.len() - 1)),
                t => t,
            };
            cx.notify();
        }
    }

    // ---------- sessions, changes, one file

    /// The answers on the screen stay true by themselves: a file behind one of them changed on disk, and nobody has to press
    /// anything. `now` is when the window comes to the front.
    fn look_at_files(&mut self, now: bool, cx: &mut Context<Self>) {
        self.look_at_code(now, cx);
        self.look_at_size(now, cx);
        self.look_at_build(now, cx);
        if self.at_crash {
            self.look_at_crash(now, cx);
        }
    }

    fn look_for_checkpoints(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        let now = project::checkpoint_stamp(&p.root);
        if now != p.stamp {
            p.stamp = now;
            self.refresh(cx);
            self.read_git(true, cx);
        } else {
            self.read_git(false, cx);
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.read_known(cx);
        let Some(source) = self.source() else { return };
        let Some(p) = &mut self.project else { return };
        p.tree = project::tree_rows(&p.root, &p.expanded);
        p.branch = project::branch(&p.root);
        p.connected = ["settings.local.json", "settings.json"]
            .iter()
            .any(|f| std::fs::read_to_string(p.root.join(".claude").join(f)).is_ok_and(|t| connect::is_connected(&t)));
        let editors: Vec<_> = p.tabs.iter().filter_map(|t| t.editor.clone()).collect();
        let shown = |k: &Self, cx: &Context<Self>| k.editor().map(|e| e.read(cx).buffer.version());
        let before = shown(self, cx);
        for e in editors {
            e.update(cx, |e, cx| e.look_at_disk(cx));
        }
        if shown(self, cx) != before {
            self.read_lines(cx);
        }
        let Some(p) = &mut self.project else { return };
        p.sessions_ticket += 1;
        let ticket = p.sessions_ticket;
        self.ask(cx, move || source.sessions(true), move |k, out, cx| {
            if let Some(p) = k.project.as_mut().filter(|p| p.sessions_ticket == ticket) {
                match out {
                    Ok(s) => {
                        p.problem = None;
                        p.list = Some(SessionsView::from_contract(&s));
                        p.raw = Some(s);
                        k.keep_ignored(cx);
                        k.keep_pick(cx);
                        k.read_why(cx);
                    }
                    Err(e) => {
                        p.raw = None;
                        p.list = None;
                        p.detail = None;
                        let why = problem(e);
                        // Without the engine no checkpoint can be read, so the review is of the last commit again. A reason
                        // that is being typed is kept first. An engine that is there and failed keeps the pick.
                        let lost = matches!(why, Problem::NoEngine(_)) && p.pick.take().is_some();
                        p.problem = Some(why);
                        if lost {
                            k.keep_reason(cx);
                            if let Some(p) = &mut k.project {
                                p.whole.clear();
                            }
                            k.review_whole(cx);
                        }
                    }
                }
            }
        });
        cx.notify();
    }

    /// Keeps the picked checkpoint when it is still there, else picks the start of the newest session.
    fn keep_pick(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        let Some(raw) = &p.raw else { return };
        let there = |k: &Pick| raw.sessions.iter().any(|s| s.session == k.session && s.checkpoints.iter().any(|c| c.n == k.n));
        if !p.pick.as_ref().is_some_and(there) {
            let newest = raw.sessions.iter().max_by(|a, b| a.session.cmp(&b.session));
            p.pick = newest.and_then(|s| Some(Pick { session: s.session.clone(), n: s.checkpoints.iter().map(|c| c.n).min()? }));
            p.span = Span::SinceHere;
        }
        self.load_review(cx);
    }

    pub fn pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.project {
            p.pick = Some(pick);
            p.tab = Tab::Changes;
            self.load_review(cx);
        }
    }

    pub fn set_span(&mut self, span: Span, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.project {
            p.span = span;
            self.load_review(cx);
        }
    }

    /// The two ends of the comparison on screen. A session's first checkpoint has no step before it.
    pub fn ends(&self) -> Option<(String, Option<String>)> {
        let p = self.project.as_ref()?;
        let pick = p.pick.as_ref()?;
        let before = p.session()?.checkpoints.iter().map(|c| c.n).filter(|n| *n < pick.n).max();
        Some(match (p.span, before) {
            (Span::ThisStep, Some(b)) => (format!("{}/{b}", pick.session), Some(pick.name())),
            _ => (pick.name(), None),
        })
    }

    /// Reads the changes again without asking for the sessions.
    pub fn refresh_review(&mut self, cx: &mut Context<Self>) {
        self.load_review(cx);
    }

    fn load_review(&mut self, cx: &mut Context<Self>) {
        let vault = self.vault();
        let (Some((from, to)), Some(source)) = (self.ends(), self.source()) else {
            if let Some(p) = &mut self.project {
                p.detail = None;
            }
            return cx.notify();
        };
        let Some(p) = &mut self.project else { return };
        p.review_ticket += 1;
        let ticket = p.review_ticket;
        let work = move || {
            // Copies of ignored files tell about the files now, not about a step between two checkpoints.
            let kept = vault.filter(|_| to.is_none()).and_then(|v| Some((v.read(&from)?, v.differences(&from)?)));
            source.review(&from, to.as_deref()).map(|r| (r, kept))
        };
        self.ask(cx, work, move |k, out, cx| {
            let Some(p) = k.project.as_mut().filter(|p| p.review_ticket == ticket) else { return };
            match out {
                Ok((r, kept)) => {
                    p.detail = p.session().map(|s| SessionDetail::new(s, &r));
                    if let (Some(d), Some((copies, kept))) = (&mut p.detail, &kept) {
                        d.name_kept(copies, kept);
                    }
                    p.kept = kept.map(|(_, k)| k).unwrap_or_default();
                    let files = p.detail.as_ref().map(|d| d.files.as_slice()).unwrap_or_default();
                    if !p.file.as_ref().is_some_and(|f| files.iter().any(|x| &x.path == f)) {
                        // A file with lines to read first: one with a closer look has none.
                        p.file = files.iter().find(|f| f.state.restorable() && f.lens.is_empty()).or(files.first()).map(|f| f.path.clone());
                        p.view = None;
                    }
                    k.load_show(cx);
                    k.review_whole(cx);
                }
                Err(e) => {
                    p.detail = None;
                    k.note("The changes could not be read.", Some(said(e)), false, None);
                }
            }
        });
        cx.notify();
    }

    pub fn pick_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.project {
            (p.whole.on, p.whole.chosen) = (false, true);
            if p.file.as_deref() != Some(path) {
                p.diff_scroll = UniformListScrollHandle::new();
                p.view = Some(FileView::Loading);
            }
            p.file = Some(path.to_string());
            self.load_show(cx);
        }
    }

    fn load_show(&mut self, cx: &mut Context<Self>) {
        let (Some((from, to)), Some(source)) = (self.ends(), self.source()) else { return };
        let Some(p) = &mut self.project else { return };
        let Some(file) = p.file.clone() else {
            p.view = None;
            return;
        };
        if let Some(d) = p.kept.iter().find(|d| d.path == file) {
            p.show_ticket += 1;
            let what = if d.database { "this database" } else { "this file" };
            p.view = Some(FileView::Note {
                title: format!("Git ignores {what}, so Kernel keeps its own copy."),
                lines: vec!["Its content is not shown here. Put back to here brings the old one back.".into(), "The copy stays on this computer, outside the project.".into()],
            });
            return cx.notify();
        }
        p.show_ticket += 1;
        let ticket = p.show_ticket;
        p.told = None;
        let root = p.root.clone();
        // Another Quarter app may know more about this file than its lines say.
        let at = |x: &str| kernel::told::Since::named(x);
        if let Some(start) = at(&from) {
            let (root, f, end) = (root.clone(), file.clone(), to.as_deref().map(at));
            self.ask(cx, move || match end {
                Some(None) => None,
                end => kernel::told::told(&root, &f, &start, end.flatten().as_ref()).map(|t| (f, t)),
            }, move |k, out, _| {
                if let Some(p) = k.project.as_mut().filter(|p| p.show_ticket == ticket) {
                    p.told = out;
                }
            });
        }
        let solid = matches!(kernel::told::known(&root.join(&file)), Some(quarter_link::Kind::Solid | quarter_link::Kind::Model));
        if let (true, Some(start), Some(end)) = (solid, at(&from), match to.as_deref().map(at) { None => Some(None), Some(None) => None, Some(e) => Some(e) }) {
            let page = self.part_page(&root, &file, Some((start, end)), cx);
            if let Some(p) = &mut self.project {
                p.view = Some(FileView::Part(page));
            }
            return cx.notify();
        }
        let work = move || {
            let shown = source.show(&from, to.as_deref(), &file)?;
            // A table's rows are lines too. The engine leaves them to a program that a person may not have.
            let table = shown.kind == ShowKind::Data && shown.hunks.is_empty() && [".csv", ".tsv"].iter().any(|e| file.to_lowercase().ends_with(e));
            let end = to.as_deref().map(at);
            let texts = match (table, at(&from), end) {
                (false, ..) | (_, None, _) | (.., Some(None)) => None,
                (true, Some(start), end) => kernel::told::both(&root, &file, &start, end.flatten().as_ref()),
            };
            let mut view = match texts {
                Some((a, b)) => lines_view(&a, &b),
                None => file_view(&shown),
            };
            if let FileView::Diff { rows, .. } = &mut view {
                dress(rows, Path::new(&file));
            }
            Ok(view)
        };
        self.ask(cx, work, move |k, out: Result<_, kernel::source::SourceError>, _| {
            if let Some(p) = k.project.as_mut().filter(|p| p.show_ticket == ticket) {
                p.view = Some(match out {
                    Ok(v) => v,
                    Err(e) => FileView::Note { title: "This file could not be read.".into(), lines: vec![said(e)] },
                });
            }
        });
        cx.notify();
    }

    // ---------- checkpoints and put-backs

    pub fn take_checkpoint(&mut self, cx: &mut Context<Self>) {
        let (Some(source), Some(vault)) = (self.source(), self.vault()) else { return };
        let work = move || {
            let t = source.take_checkpoint("by hand")?;
            let copies = t.checkpoint.as_ref().map(|c| vault.keep(c));
            Ok::<_, SourceError>((t, copies))
        };
        self.ask(cx, work, |k, out, cx| {
            match out {
                Ok((t, copies)) if t.checkpoint.is_some() => {
                    let also = match copies {
                        Some(Ok(c)) if !c.files.is_empty() => format!(" With {} that Git ignores.", plural(c.files.len(), "file", "files")),
                        Some(Err(e)) => format!(" Files that Git ignores were not copied: {e}."),
                        _ => String::new(),
                    };
                    let what = match t.skipped.len() {
                        0 => "Your files are saved as they are now.".to_string(),
                        n => format!("{} not in it. The Changes list names them.", plural(n, "file is", "files are")),
                    };
                    k.note("Checkpoint taken.", Some(what + &also), true, None)
                }
                Ok(_) => k.note("No checkpoint was taken.", None, false, None),
                Err(e) => {
                    let why = match problem(e) {
                        Problem::NoRepository => "This folder has no Git repository, and checkpoints are kept in one. Open Changes and press Create a Git repository here.".to_string(),
                        Problem::NoEngine(_) => "Checkpoints and put back need a separate Quarter engine that is missing here or did not start. It is not part of the open-source Kernel. Use Git to keep your work.".to_string(),
                        Problem::Other(e) => e,
                    };
                    k.note("No checkpoint was taken.", Some(why), false, None)
                }
            }
            k.refresh(cx);
        });
    }

    /// Asks the engine for the plan. Nothing is written; the plan window shows it.
    pub fn plan(&mut self, checkpoint: String, paths: Vec<String>, cx: &mut Context<Self>) {
        let (Some(source), Some(vault)) = (self.source(), self.vault()) else { return };
        let asked = paths.clone();
        let work = move || {
            let plan = source.plan(&checkpoint, &asked)?;
            // One file was asked for: then nothing else goes along.
            let extra = if asked.is_empty() { vault.differences(&checkpoint).unwrap_or_default() } else { vec![] };
            Ok::<_, SourceError>((plan, extra))
        };
        self.ask(cx, work, move |k, out, _| match out {
            Ok((p, extra)) => k.show_plan(&p, paths, extra, false),
            Err(e) => k.note("The plan could not be made.", Some(said(e)), false, None),
        });
    }

    pub fn plan_picked(&mut self, cx: &mut Context<Self>) {
        match self.project.as_ref().and_then(|p| p.pick.as_ref()).map(Pick::name) {
            Some(name) => self.plan(name, vec![], cx),
            None => {
                self.tell("There is no checkpoint to go back to yet.", Some("Take one, or pick one on the Changes page.".into()));
                cx.notify();
            }
        }
    }

    fn show_plan(&mut self, plan: &Plan, paths: Vec<String>, extra: Vec<Difference>, changed: bool) {
        let mut view = PutBackPlanView::from_contract(plan);
        // The engine has no copy of these, and the vault does: they do not stay as they are.
        view.stays.retain(|s| !extra.iter().any(|d| d.path == s.path || (s.path.ends_with('/') && d.path.starts_with(&s.path))));
        if view.step_count() == 0 && view.refused.is_none() && extra.is_empty() {
            self.dialog = None;
            self.note("Nothing to put back.", Some("The files are already as this checkpoint has them.".into()), true, None);
        } else {
            self.dialog = Some(Dialog::Plan { view: Box::new(view), paths, running: false, changed, extra, with_extra: true });
        }
    }

    /// The person pressed the button in the plan window. Only exactly that plan is applied.
    pub fn put_back(&mut self, cx: &mut Context<Self>) {
        let (Some(source), Some(vault)) = (self.source(), self.vault()) else { return };
        let to_backup = matches!(&self.dialog, Some(Dialog::Plan { view, .. }) if self.is_backup(&view.checkpoint));
        let Some(Dialog::Plan { view, paths, running, extra, with_extra, .. }) = &mut self.dialog else { return };
        if *running {
            return;
        }
        let yes = PersonApproval { plan_id: view.plan_id.clone(), confirmed: true };
        let approved = view.approval_request(paths).ok().and_then(|r| r.approve(&yes));
        let more: Vec<String> = if *with_extra { extra.iter().map(|d| d.path.clone()).collect() } else { vec![] };
        if approved.is_none() && more.is_empty() {
            return;
        }
        *running = true;
        let (paths, asked, extra) = (paths.clone(), view.plan_id.clone(), extra.clone());
        let (redoing, checkpoint) = (view.takes_back_an_undo || to_backup, view.checkpoint.clone());
        let work = move || {
            // The engine saves its own checkpoint before it writes. With nothing for it to do, one is taken here.
            let (plan, backup) = match &approved {
                Some(a) => {
                    let p = source.put_back(a)?;
                    let b = p.backup.clone();
                    (Some(p), b)
                }
                None => (None, source.take_checkpoint("before a put-back")?.checkpoint),
            };
            let ignored = match (&backup, more.is_empty()) {
                (_, true) => None,
                (None, _) => None,
                // The files as they are now are copied first. Without that copy nothing is written over.
                (Some(b), false) => Some(vault.keep(b).and_then(|_| vault.put_back(&checkpoint, &more))),
            };
            Ok::<_, SourceError>((plan, backup, ignored))
        };
        self.ask(cx, work, move |k, out, cx| {
            k.dialog = None;
            match out {
                // The files moved on since the plan was shown: nothing was written, and this is the new plan.
                Ok((Some(p), ..)) if !p.applied && p.refused.is_none() && p.plan != asked => k.show_plan(&p, paths, extra, true),
                Ok((Some(p), ..)) if !p.applied => k.note("Nothing was put back.", p.refused, false, None),
                Ok((plan, backup, ignored)) => {
                    let mut done = plan.as_ref().map(|p| p.done.len()).unwrap_or(0);
                    let mut left: Vec<String> = plan.iter().flat_map(|p| p.failed.iter().map(|f| f.path.clone())).collect();
                    match ignored {
                        Some(Ok(r)) => {
                            done += r.done.len();
                            left.extend(r.failed.iter().map(|f| format!("{} ({})", f.path, f.reason)));
                        }
                        Some(Err(e)) => left.push(format!("the files that Git ignores ({e})")),
                        None => {}
                    }
                    let paths: Vec<String> = plan.iter().flat_map(|p| p.done.iter().cloned()).collect();
                    k.decided_back(&paths, redoing, cx);
                    let word = if redoing { "Redone" } else { "Put back" };
                    let detail = (!left.is_empty()).then(|| format!("Not done: {}.", left.join(", ")));
                    k.note(format!("{word}: {}.", plural(done, "file", "files")), detail, left.is_empty(), backup.map(|b| (if redoing { "Undo again…" } else { "Redo…" }, b)));
                }
                Err(e) => k.note("The put-back did not finish.", Some(said(e)), false, None),
            }
            k.refresh(cx);
        });
        cx.notify();
    }

    fn is_backup(&self, name: &str) -> bool {
        let raw = self.project.as_ref().and_then(|p| p.raw.as_ref());
        raw.iter().flat_map(|r| &r.sessions).any(|s| s.checkpoints.iter().any(|c| c.kind == CheckpointKind::Backup && c.name(&s.session) == name))
    }

    // ---------- Claude Code

    fn connect_file(&self) -> Option<PathBuf> {
        Some(self.project.as_ref()?.root.join(".claude").join("settings.local.json"))
    }

    pub fn show_connect(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.connect_file() else { return };
        let text = connect::with_hooks(std::fs::read_to_string(&f).ok().as_deref(), &self.engine);
        self.dialog = Some(Dialog::Connect { file: f.display().to_string(), text });
        cx.notify();
    }

    /// The person pressed "Add to this project" in the window that shows the whole file.
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.connect_file() else { return };
        let Some(Dialog::Connect { text: Ok(shown), .. }) = self.dialog.take() else { return };
        // Read again: what is written must be what was shown.
        let now = connect::with_hooks(std::fs::read_to_string(&f).ok().as_deref(), &self.engine);
        if now.as_ref() != Ok(&shown) {
            self.note("The settings file changed since you looked.", Some("Nothing was written.".into()), false, None);
            return self.show_connect(cx);
        }
        let out = f.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&f, shown));
        match out {
            Ok(()) => self.note(
                "Claude Code is connected.",
                Some("Sessions you start in this folder from now on get a checkpoint before they work and after each turn.".into()),
                true,
                None,
            ),
            Err(e) => self.note("The settings file was not written.", Some(e.to_string()), false, None),
        }
        self.refresh(cx);
    }

    pub fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.say("Copied.", true);
        cx.notify();
    }

    // ---------- window

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.theme = quarter_kit::tokens::theme(mode);
        let t = self.theme.clone();
        if let Some(k) = &self.crash {
            k.dress(&t, cx);
        }
        if let Some(p) = &self.project {
            let tabs = p.tabs.iter().filter_map(|x| match &x.viewer {
                Some(crate::viewer::Viewer::Part(v)) => v.clone(),
                _ => None,
            });
            let shown = match &p.view {
                Some(FileView::Part(v)) => Some(v.clone()),
                _ => None,
            };
            for v in tabs.chain(shown).chain(p.whole.solids.iter().map(|s| s.1.clone())).collect::<Vec<_>>() {
                v.update(cx, |v, cx| v.dress(t.clone(), cx));
            }
        }
        if let Some(p) = &self.project {
            for e in p.tabs.iter().filter_map(|t| t.editor.as_ref()) {
                e.update(cx, |e, _| e.theme = t.clone());
            }
            for v in p.terms.iter().map(|x| &x.view).chain(p.agent.as_ref()) {
                v.update(cx, |v, _| v.theme = t.clone());
            }
        }
        let typed = self.project.iter().flat_map(|p| p.release.iter().map(|r| &r.word).chain(p.whole.reason.iter().map(|r| &r.1)).chain(p.pins.iter().flat_map(|x| x.inputs())));
        for i in self.search.iter().map(|s| &s.input).chain(self.finder.iter().map(|f| &f.input)).chain(typed) {
            i.update(cx, |i, _| i.theme = t.clone());
        }
        cx.notify();
    }

    /// Escape: the task list, then a dialog that is not at work, then the notice.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_none() {
            match &self.dialog {
                Some(Dialog::Plan { running: true, .. } | Dialog::Clone { running: true, .. } | Dialog::Rename { running: true, .. } | Dialog::Fixes { running: true, .. } | Dialog::Branch { running: true, .. }) => {}
                Some(_) => self.dialog = None,
                None => self.notice = None,
            }
        }
        cx.notify();
    }

    /// The key of a command as a person reads it, or nothing.
    pub fn key_for(&self, id: &str) -> String {
        self.keys.iter().find(|b| b.command == id).map(|b| quarter_kit::key_text(&b.keys)).unwrap_or_default()
    }

    pub fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() && id != "app.quit" {
            return;
        }
        // The Edit menu, while a terminal has the keyboard: it copies and pastes there. Its other commands would change the open file
        // out of sight, so they do nothing.
        if matches!(id, "edit.copy" | "edit.paste" | "edit.cut" | "edit.undo" | "edit.redo" | "edit.select-all") {
            let term = self.project.iter().flat_map(|p| p.terms.iter().map(|t| &t.view).chain(p.agent.as_ref())).find(|v| v.read(cx).focus.is_focused(window)).cloned();
            if let Some(v) = term {
                v.update(cx, |v, cx| match id {
                    "edit.copy" => _ = v.copy_selected(cx),
                    "edit.paste" => v.paste_clipboard(cx),
                    _ => {}
                });
                return;
            }
        }
        // What belongs to the project is seen in the project, and not behind the page about a crash.
        if self.project.is_some() && !id.starts_with("edit.") && !crate::workspace::WITHOUT_PROJECT.contains(&id) && !crate::workspace::REPORTS.contains(&id) {
            self.at_crash = false;
        }
        // A command about the open file, chosen from the list with no file in front, says so and does not just do nothing.
        if self.project.is_some() && self.editor().is_none() && matches!(id, "edit.find" | "edit.replace" | "edit.rename" | "edit.fix" | "edit.format" | "edit.go-to-definition" | "edit.find-references" | "edit.go-to-app") {
            self.tell("Open a file first.", None);
            return cx.notify();
        }
        // What edits or searches the text is done where the text can be seen.
        if id.starts_with("edit.") && id != "edit.format-on-save" {
            self.show_source(window, cx);
        }
        match id {
            "folder.open" => self.choose_folder(cx),
            "folder.recent" => self.open_recent(window, cx),
            "app.quit" => quit(cx),
            "view.theme" => {
                let t = self.theme.clone();
                cx.defer(move |cx| quarter_kit::settings::other_look(&t, cx));
            }
            "view.text-larger" => self.size_text(1, cx),
            "view.text-smaller" => self.size_text(-1, cx),
            "view.text-normal" => self.size_text(0, cx),
            "app.settings" => self.open_settings("look", cx),
            "view.serial" => self.watch_board(cx),
            "help.about" => self.open_settings("about", cx),
            "file.crash" => self.open_crash(cx),
            "file.report" => self.save_report(As::Page, cx),
            "file.excel" => self.save_report(As::Excel, cx),
            "file.copy-result" => self.copy_result(cx),
            _ if self.project.is_none() => {}
            "file.versions" => if let Some(root) = self.project.as_ref().map(|p| p.root.clone()) {
                let unsaved = self.unsaved(cx);
                if let Err(e) = quarter_kit::versions::show(Some(&root), unsaved, "quarter.kernel", cx) {
                    self.say(e, false);
                    cx.notify();
                }
            },
            "folder.close" => self.close_project(cx),
            "file.save" if self.project.as_ref().is_some_and(|p| p.tab == Tab::Pins) => self.save_pins(cx),
            "file.save" => self.save(cx),
            "edit.format" => self.format_file(false, cx),
            "edit.format-on-save" => self.toggle_format_on_save(cx),
            "edit.rename" => self.ask_rename(window, cx),
            "edit.fix" => self.ask_fixes(cx),
            "file.save-all" => {
                self.save_pins(cx);
                self.save_all_formatted(cx);
            }
            "file.close-tab" => {
                if let Some(Tab::File(ix)) = self.project.as_ref().map(|p| p.tab) {
                    self.close_tab(ix, window, cx);
                }
            }
            "file.reopen-tab" => self.reopen_tab(window, cx),
            "edit.next-problem" | "edit.previous-problem" => self.step_problem(id == "edit.next-problem", window, cx),
            "terminal.next" | "terminal.previous" => self.step_terminal(id == "terminal.next", window, cx),
            "terminal.find" => self.find_in_terminal(window, cx),
            "file.quick-open" => self.open_finder("", window, cx),
            "palette.commands" => self.open_finder(">", window, cx),
            "edit.go-to-line" => self.open_finder(":", window, cx),
            "edit.go-to-symbol" => self.open_finder("@", window, cx),
            "view.overview" => self.show_overview(cx),
            "view.git" => {
                self.open_git(window, cx);
                self.side = if self.side == Some(Side::Git) { None } else { Some(Side::Git) };
            }
            "view.history" => self.below = if self.below == Some(Below::History) { None } else { Some(Below::History) },
            "view.services" => self.below = if self.below == Some(Below::Services) { None } else { Some(Below::Services) },
            "search.files" => {
                self.side = Some(Side::Search);
                self.open_search(window, cx);
            }
            "view.files" => self.side = if self.side == Some(Side::Files) { None } else { Some(Side::Files) },
            "view.changes" => self.show_changes(cx),
            "review.versions" => self.open_release(None, cx),
            "view.pins" => self.open_pins(None, cx),
            "view.agent" => self.toggle_agent(window, cx),
            "view.terminal" => self.toggle_terminal(window, cx),
            "view.why" => self.toggle_why(cx),
            "agent.comment" => self.comment(window, cx),
            "view.problems" => self.below = if self.below == Some(Below::Problems) { None } else { Some(Below::Problems) },
            "view.new-terminal" => self.new_terminal(window, cx),
            "view.activity" => self.below = if self.below == Some(Below::Activity) { None } else { Some(Below::Activity) },
            "view.refresh" => {
                self.refresh(cx);
                self.read_git(true, cx);
            }
            "go.back" => self.go_back(window, cx),
            "go.forward" => self.go_forward(window, cx),
            "tab.next" | "tab.previous" => self.step_tab(id == "tab.next", window, cx),
            "task.run" => self.run_group(TaskGroup::Run, window, cx),
            "task.upload" => self.upload_and_watch(cx),
            "task.emulate" => self.ask_emulator(cx),
            "task.build" => self.run_group(TaskGroup::Build, window, cx),
            "task.test" => self.run_tests(window, cx),
            "test.failed" | "test.this" | "test.stop" | "test.go" => self.test_command(id, window, cx),
            "view.tests" => {
                self.below = if self.below == Some(Below::Tests) { None } else { Some(Below::Tests) };
                // A tool may have come since the project was opened.
                self.find_trials(cx);
            }
            "view.markdown" => self.next_markdown(window, cx),
            "memory.check" => self.check_memory(cx),
            "edit.go-to-app" => self.go_to_app(cx),
            "view.debug" => self.below = if self.below == Some(Below::Debug) { None } else { Some(Below::Debug) },
            id if id.starts_with("debug.") => self.debug_command(id, window, cx),
            "agent.start" => self.start_agent(window, cx),
            "agent.beside" => self.agent_beside(cx),
            "agent.connect" => self.show_connect(cx),
            "checkpoint.take" => self.take_checkpoint(cx),
            "checkpoint.put-back" => self.plan_picked(cx),
            _ => {
                if let Some(e) = self.editor().cloned() {
                    e.update(cx, |e, cx| e.run(id, window, cx));
                }
            }
        }
        cx.notify();
    }

    fn step_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        // The overview and the changes come first, then each file.
        let pins = usize::from(p.pins.is_some());
        let n = p.tabs.len() + 2 + pins;
        let at = match p.tab {
            Tab::Overview => 0,
            Tab::Changes => 1,
            Tab::Pins => 2,
            Tab::File(i) => i + 2 + pins,
        };
        let to = quarter_kit::tabs::step(n, at, forward);
        p.tab = match to {
            0 => Tab::Overview,
            1 => Tab::Changes,
            2 if pins == 1 => Tab::Pins,
            _ => Tab::File(to - 2 - pins),
        };
        self.read_lines(cx);
        self.focus_middle(window, cx);
        cx.notify();
    }
}

/// Which lines of `now` were added or changed since `then`, and after which a line is gone.
fn marks(then: &str, now: &str) -> Vec<(usize, Mark)> {
    use similar::{Algorithm, DiffOp, capture_diff_slices};
    let (a, b): (Vec<&str>, Vec<&str>) = (then.lines().collect(), now.lines().collect());
    let mut out = vec![];
    for op in capture_diff_slices(Algorithm::Patience, &a, &b) {
        match op {
            DiffOp::Equal { .. } => {}
            DiffOp::Insert { new_index, new_len, .. } => out.extend((new_index..new_index + new_len).map(|l| (l, Mark::Added))),
            DiffOp::Replace { new_index, new_len, .. } => out.extend((new_index..new_index + new_len).map(|l| (l, Mark::Changed))),
            DiffOp::Delete { new_index, .. } => out.push((new_index.saturating_sub(1), Mark::RemovedBelow)),
        }
    }
    out
}

pub fn quit(cx: &mut App) {
    crate::tray::quit(cx);
}

fn longest(lens: impl Iterator<Item = usize>) -> usize {
    lens.enumerate().max_by_key(|(_, n)| *n).map(|(i, _)| i).unwrap_or(0)
}

/// Why a call to the engine failed, as a person reads it. An engine that is missing or does not start names tools a person
/// never installs, so the window says what is off instead. The Changes tab and Settings, About copy its own words.
fn said(e: SourceError) -> String {
    match e {
        SourceError::Process(ProcessError::NotFound(_) | ProcessError::Another(_) | ProcessError::Spawn(_)) => crate::welcome::ENGINE_GAP.into(),
        e => e.to_string(),
    }
}

fn problem(e: SourceError) -> Problem {
    match e {
        SourceError::Contract(ContractError::Engine { kind, .. }) if kind == "not_a_repo" => Problem::NoRepository,
        SourceError::Contract(ContractError::Engine { message, .. }) => Problem::Other(message),
        // Only an engine that is missing or does not start is said to be off. One that ran too long or crashed says why.
        SourceError::Process(e @ (ProcessError::NotFound(_) | ProcessError::Another(_) | ProcessError::Spawn(_))) => Problem::NoEngine(e.to_string()),
        e => Problem::Other(e.to_string()),
    }
}

/// The lines that differ between two texts, with three around them.
fn lines_view(a: &str, b: &str) -> FileView {
    const MOST: usize = 2000;
    let d = similar::TextDiff::from_lines(a, b);
    let mut rows = vec![];
    for g in d.grouped_ops(3) {
        let Some((first, last)) = g.first().zip(g.last()) else { continue };
        rows.push(DiffRow::Gap(format!("Lines {} to {}", first.new_range().start + 1, last.new_range().end.max(first.new_range().start + 1))));
        for x in g.iter().flat_map(|op| d.iter_changes(op)) {
            let op = match x.tag() {
                similar::ChangeTag::Equal => ' ',
                similar::ChangeTag::Delete => '-',
                similar::ChangeTag::Insert => '+',
            };
            let n = |i: Option<usize>| i.map(|i| (i + 1) as _);
            rows.push(DiffRow::line(op, n(x.old_index()), n(x.new_index()), x.value()));
        }
    }
    if rows.is_empty() {
        return FileView::Note { title: "No lines differ.".into(), lines: vec!["Only how its lines end changed.".into()] };
    }
    let truncated = rows.len() > MOST;
    rows.truncate(MOST);
    let widest = longest(rows.iter().map(|r| match r {
        DiffRow::Line(l) => l.text.chars().count(),
        DiffRow::Gap(_) => 0,
    }));
    FileView::Diff { rows, widest, truncated }
}

fn file_view(s: &Show) -> FileView {
    let mut rows = vec![];
    for h in &s.hunks {
        rows.push(DiffRow::Gap(format!("Lines {} to {}", h.new_start, (h.new_start + h.new_lines).saturating_sub(1).max(h.new_start))));
        rows.extend(h.lines.iter().map(|l| DiffRow::line(l.op.chars().next().unwrap_or(' '), l.old, l.new, &l.text)));
    }
    if !rows.is_empty() {
        let widest = longest(rows.iter().map(|r| match r {
            DiffRow::Line(l) => l.text.chars().count(),
            DiffRow::Gap(_) => 0,
        }));
        return FileView::Diff { rows, widest, truncated: s.truncated };
    }
    let size = |n: Option<u64>| n.map(kernel::sessions::human_bytes).unwrap_or_else(|| "not there".into());
    let sizes = format!("Then: {}. Now: {}.", size(s.sizes.then), size(s.sizes.now));
    let (title, mut lines) = match s.kind {
        _ if s.status == "unchanged" => ("Its content is the same. Only who may read or run it changed, and a put-back leaves that alone.", vec![]),
        ShowKind::Settings => ("Settings changed. Values stay hidden here.", vec![]),
        ShowKind::Data => ("Data changed.", vec![]),
        ShowKind::Binary => ("A binary file. There are no lines to compare.", vec![sizes]),
        ShowKind::TooBig => ("This file is over 1 MB, so its lines are not shown.", vec![sizes]),
        ShowKind::NotStored => ("The checkpoint has no copy of this file.", s.reason.iter().map(|r| format!("Why: {r}.")).collect()),
        ShowKind::Submodule => ("A submodule. Kernel does not put its files back.", vec![]),
        _ => ("No lines differ. The file is empty, or only its type or permissions changed.", vec![sizes]),
    };
    lines.extend(s.lens.iter().map(|l| l.trim().to_string()).filter(|l| !l.starts_with("(key names are file data") && !l.contains("Install quarter-cli")));
    FileView::Note { title: title.into(), lines }
}

/// Cuts the lines of a diff into rows of at most `cols` characters, at a space where there is one near.
pub fn pieces(rows: &[DiffRow], cols: usize) -> Vec<Piece> {
    let mut out = vec![];
    for (row, r) in rows.iter().enumerate() {
        let DiffRow::Line(Line { text, .. }) = r else {
            out.push(Piece { row, part: 0..0 });
            continue;
        };
        let mut at = 0;
        loop {
            let rest = &text[at..];
            let Some((end, _)) = rest.char_indices().nth(cols.max(20)) else {
                out.push(Piece { row, part: at..text.len() });
                break;
            };
            // Only a space in the last third counts: a cut further back would waste the row.
            let cut = rest[..end].rfind(' ').filter(|i| *i > end * 2 / 3).map(|i| i + 1).unwrap_or(end);
            out.push(Piece { row, part: at..at + cut });
            at += cut;
        }
    }
    out
}

/// "Start", "Turn 2", "Between turns", "Before a put-back", "Before a redo", "Saved by hand".
pub fn checkpoint_title(c: &undo::Checkpoint, all: &[undo::Checkpoint]) -> String {
    match c.kind {
        CheckpointKind::Start if c.n == 0 => "Start".into(),
        CheckpointKind::Turn if !c.label.is_empty() => {
            let mut t = c.label.clone();
            if let Some(f) = t.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            t
        }
        CheckpointKind::Backup => {
            // The label ends in the checkpoint that was gone back to. Going back to a backup is a redo.
            let to = c.label.rsplit('/').next().and_then(|n| n.parse::<u32>().ok());
            let redo = all.iter().any(|x| Some(x.n) == to && x.kind == CheckpointKind::Backup);
            if redo { "Before a redo".into() } else { "Before a put-back".into() }
        }
        CheckpointKind::Between => "Between turns".into(),
        CheckpointKind::Mark | CheckpointKind::Start => "Saved by hand".into(),
        _ => format!("Checkpoint {}", c.n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_that_cannot_be_read_is_set_aside_and_not_lost() {
        let d = std::env::temp_dir().join(format!("kernel-lists-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let f = d.join("debug.json");
        let one = |k: &str| serde_json::Map::from_iter([(k.to_string(), serde_json::json!(1))]);
        assert!(kept_list(&f).is_empty());
        keep_list(&f, one("a project"));
        assert_eq!(kept_list(&f), one("a project"));
        // Cut in the middle, as a crash would leave it.
        std::fs::write(&f, "{\"a project\":1,\"another\":{\"poi").unwrap();
        assert!(kept_list(&f).is_empty());
        keep_list(&f, one("a third"));
        assert_eq!(kept_list(&f), one("a third"));
        assert!(std::fs::read_to_string(d.join("debug.unreadable.json")).unwrap().contains("another"));
        std::fs::write(&f, "").unwrap();
        assert!(kept_list(&f).is_empty() && f.exists(), "an empty file holds nothing to keep");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Four windows that each keep something for ten projects at once. All forty are there afterwards.
    #[test]
    fn what_two_windows_keep_in_one_moment_is_all_kept() {
        let d = std::env::temp_dir().join(format!("kernel-lists-at-once-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let f = d.join("debug.json");
        std::thread::scope(|s| {
            for w in 0..4 {
                let f = &f;
                s.spawn(move || {
                    for n in 0..10 {
                        change_list(f, |all| {
                            all.insert(format!("project {w}-{n}"), serde_json::json!(n));
                        });
                    }
                });
            }
        });
        assert_eq!(kept_list(&f).len(), 40);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn long_lines_are_cut_at_a_space_and_nothing_is_lost() {
        let line = |t: &str| DiffRow::line('+', None, None, t);
        let long = "é".repeat(50);
        let rows = [DiffRow::Gap("g".into()), line("short"), line("one two three four five six seven"), line(&long), line("")];
        let p = pieces(&rows, 20);
        let text = |i: usize| p.iter().filter(|x| x.row == i).map(|x| match &rows[i] { DiffRow::Line(l) => &l.text[x.part.clone()], _ => "" }).collect::<Vec<_>>();
        assert_eq!(text(2), ["one two three four ", "five six seven"]);
        assert_eq!((text(3).concat(), text(3).len()), (long.clone(), 3));
        assert_eq!((text(0).len(), text(1), text(4).len()), (1, vec!["short"], 1));
    }

    /// Files is open the first time. Closed with its button, it is still closed when Kernel starts again.
    #[test]
    fn the_files_panel_stays_closed_after_a_restart() {
        let dir = std::env::temp_dir().join(format!("kernel-dock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = Some(dir.join("dock.json"));
        let mut d = first_dock(file.clone());
        assert_eq!(d.shown(Place::Left), Some("files"));
        assert!(!d.toggle(Place::Left, Side::Files.key()));
        let again = first_dock(file);
        assert_eq!(again.shown(Place::Left), None);
        assert!(!again.is_open(Place::Right, AGENT));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn margins_mark_what_changed() {
        assert_eq!(marks("a\nb\nc\n", "a\nB\nc\nd\n").iter().map(|(l, m)| (*l, *m == Mark::Added)).collect::<Vec<_>>(), [(1, false), (3, true)]);
        assert!(marks("a\nb\nc\n", "a\nc\n") == [(0, Mark::RemovedBelow)]);
        assert!(marks("a\n", "a\n").is_empty());
    }
}

/// Whether a tab closes at this press. `this` is its file and text when it has edits not saved, `warned` what the last
/// press warned about. Only a press right after the warning, on the same file with the same text, drops the edits.
pub fn close_now(this: Option<&(PathBuf, u64)>, warned: Option<&(PathBuf, u64)>) -> bool {
    this.is_none() || this == warned
}

/// The kit's question before a window closes (Save, Don't save, Cancel), with one more step: `dropped` runs when the
/// person chose Don't save, before the window goes. A crash or a quit that asked nothing leaves the drafts in place.
fn ask_before_close(
    window: &mut Window,
    cx: &mut App,
    typed: impl Fn(&mut App) -> bool + 'static,
    unsaved: impl Fn(&mut App) -> Option<String> + 'static,
    save: impl Fn(&mut Window, &mut App) -> bool + 'static,
    dropped: impl Fn(&mut App) + 'static,
    told: impl Fn(&mut App) + 'static,
) {
    let asking = std::rc::Rc::new(std::cell::Cell::new(false));
    let (unsaved, save, dropped) = (std::rc::Rc::new(unsaved), std::rc::Rc::new(save), std::rc::Rc::new(dropped));
    quarter_kit::titlebar::before_close(window, cx, move |w, cx| {
        if crate::tray::first_stay(cx) {
            told(cx);
            return false;
        }
        if crate::tray::stays(w, cx) {
            return false;
        }
        // First: Save in the question below cannot keep these, and the window goes once the files are saved.
        if !typed(cx) {
            crate::tray::show(w, cx);
            return false;
        }
        let Some(what) = unsaved(cx) else { return true };
        if asking.replace(true) {
            return false;
        }
        crate::tray::show(w, cx);
        let rx = w.prompt(
            gpui::PromptLevel::Warning,
            &format!("Save {what} before closing?"),
            Some("What is not saved is lost when the window closes."),
            &[gpui::PromptButton::ok("Save"), gpui::PromptButton::new("Don't save"), gpui::PromptButton::cancel("Cancel")],
            cx,
        );
        let (handle, asking, save, dropped) = (w.window_handle(), asking.clone(), save.clone(), dropped.clone());
        cx.spawn(async move |cx| {
            let answer = rx.await.ok();
            asking.set(false);
            cx.update(|cx| match answer {
                Some(0) => {
                    handle.update(cx, |_, w, cx| if save(w, cx) { w.remove_window() }).ok();
                }
                Some(1) => {
                    dropped(cx);
                    handle.update(cx, |_, w, _| w.remove_window()).ok();
                }
                _ => {}
            });
        })
        .detach();
        false
    });
}

/// What was typed and is in no file, in words for the question; None when nothing would be lost.
pub fn typed_words(message: &str, remarks: usize, draft: &str) -> Option<String> {
    let mut out = vec![];
    if !message.trim().is_empty() {
        out.push("the commit message".to_string());
    }
    let n = remarks + usize::from(!draft.trim().is_empty());
    if n > 0 {
        out.push(if n == 1 { "a comment for the agent".to_string() } else { format!("{n} comments for the agent") });
    }
    (!out.is_empty()).then(|| out.join(" and "))
}

/// What the window says is not saved: the files, the fault registers, or both.
pub fn unsaved_words(files: bool, registers: bool) -> Option<String> {
    match (files, registers) {
        (true, true) => Some("the files and the fault registers".into()),
        (true, false) => Some("the files".into()),
        (false, true) => Some("the fault registers".into()),
        (false, false) => None,
    }
}

#[cfg(test)]
mod close_tests {
    use super::{typed_words, unsaved_words};

    /// Typed words that no file holds are named, so closing the project or opening another folder asks once.
    #[test]
    fn typed_words_no_file_holds_are_named() {
        assert_eq!(typed_words("", 0, ""), None);
        assert_eq!(typed_words("  \n", 0, "  "), None, "blank is nothing");
        assert_eq!(typed_words("Fix the pin", 0, "").as_deref(), Some("the commit message"));
        assert_eq!(typed_words("", 1, "").as_deref(), Some("a comment for the agent"));
        assert_eq!(typed_words("", 0, "why here?").as_deref(), Some("a comment for the agent"), "the one being written counts");
        assert_eq!(typed_words("m", 2, "x").as_deref(), Some("the commit message and 3 comments for the agent"));
    }

    /// Both ways out of a project, and the folder switch, go through the guard, and leave the debug boxes kept.
    #[test]
    fn leaving_a_project_asks_for_typed_words_and_keeps_the_debug_boxes() {
        let src = include_str!("state.rs");
        for f in ["pub fn open_folder(", "fn leave_project("] {
            let body = &src[src.find(f).expect("fn")..];
            let body = &body[..body.find("\n    }\n").unwrap()];
            assert!(body.contains("self.may_leave("), "{f} asks");
            assert!(body.contains("self.keep_debug(cx)"), "{f} keeps the typed arguments");
            assert!(body.find("self.may_leave(") < body.find("self.keep_debug("), "{f}: kept only when it goes on");
        }
    }

    /// B2: the warning of a tab is for that file with that text. Ten minutes of typing later, or on another tab that
    /// moved into its place, close warns again.
    #[test]
    fn a_tab_close_warning_holds_only_for_the_same_file_and_text() {
        use std::path::PathBuf;
        let a = (PathBuf::from("/p/a.c"), 7);
        assert!(super::close_now(None, None));
        assert!(!super::close_now(Some(&a), None));
        assert!(super::close_now(Some(&a), Some(&a)));
        assert!(!super::close_now(Some(&(PathBuf::from("/p/a.c"), 8)), Some(&a)), "typed after the warning");
        assert!(!super::close_now(Some(&(PathBuf::from("/p/b.c"), 7)), Some(&a)), "another tab moved into its place");
    }

    #[test]
    fn the_window_names_what_is_not_saved_and_asks_before_it_closes() {
        assert_eq!(unsaved_words(false, false), None);
        assert_eq!(unsaved_words(true, false).as_deref(), Some("the files"));
        assert_eq!(unsaved_words(false, true).as_deref(), Some("the fault registers"));
        assert_eq!(unsaved_words(true, true).as_deref(), Some("the files and the fault registers"));
        // The window asks (Save, Don't save, Cancel) with the kit's words, as every app does, and no longer by a banner.
        // Kernel's own `ask_before_close` is the kit's `before_close_ask` with one step more: Don't save drops the drafts.
        let src = include_str!("state.rs");
        let asker = &src[src.find("fn ask_before_close(").expect("the window asks")..];
        assert!(src.contains("ask_before_close(\n            window,") && asker.contains("PromptButton::ok(\"Save\")") && asker.contains("PromptButton::new(\"Don't save\")") && asker.contains("PromptButton::cancel(\"Cancel\")"), "the close button asks");
    }
}

#[cfg(all(test, unix))]
mod hunt_window {
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use quarter_code::Pos;

    use crate::filejobs::hands::*;
    use crate::state::Kernel;

    /// Three comments on lines, not sent. Closing the window asks once, as closing the project does. The second press means it.
    #[gpui::test]
    fn hunt_closing_the_window_asks_about_comments_that_were_not_sent(cx: &mut TestAppContext) {
        let dir = project("hunt-close");
        std::fs::write(dir.join("a.c"), "int a1;\nint a2;\nint a3;\n").unwrap();
        let (k, cx) = open(cx, &dir);
        click(cx, "file a.c");
        let e = k.read_with(cx, |k, _| k.editor().cloned().expect("a.c is open"));
        let comment = |k: &Entity<Kernel>, cx: &mut VisualTestContext, line: usize| {
            e.update(cx, |e, cx| e.go_to(line, 0, cx));
            k.update_in(cx, |k, w, cx| k.run_command("agent.comment", w, cx));
            cx.run_until_parked();
            let input = k.read_with(cx, |k, _| k.project.as_ref().and_then(|p| p.talk.draft.as_ref().map(|d| d.1.clone())).expect("a comment is being written"));
            input.update(cx, |i, cx| i.set_by_automation("why?", cx));
            cx.run_until_parked();
            click(cx, "remark-keep");
        };
        for line in 0..3 {
            comment(&k, cx, line);
        }
        cx.update(quarter_kit::titlebar::close);
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1, "the window went with three comments not sent");
        let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone()));
        assert_eq!(said.as_deref(), Some("Not kept yet: 3 comments for the agent."));
        cx.update(quarter_kit::titlebar::close);
        cx.run_until_parked();
        assert!(cx.windows().is_empty(), "the second press closes");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(test)]
mod side_tests {
    use super::Side;
    use crate::filejobs::hands::*;

    #[gpui::test]
    fn another_folder_does_not_open_on_a_search_panel_without_a_box(cx: &mut gpui::TestAppContext) {
        let (dir, other) = (project("side-one"), project("side-two"));
        let (k, cx) = open(cx, &dir);
        k.update_in(cx, |k, w, cx| {
            k.run_command("search.files", w, cx);
            k.open_folder(&other, cx);
            assert!(k.side == Some(Side::Files));
        });
        cx.run_until_parked();
        for d in [dir, other] {
            let _ = std::fs::remove_dir_all(d.parent().unwrap());
        }
    }
}

#[cfg(test)]
mod silent_command_tests {
    use crate::filejobs::hands::*;

    #[gpui::test]
    fn a_command_about_a_file_says_when_none_is_open(cx: &mut gpui::TestAppContext) {
        let dir = project("no-file-command");
        let (k, cx) = open(cx, &dir);
        for id in ["edit.find", "edit.format", "edit.rename"] {
            let said = k.update_in(cx, |k, w, cx| {
                k.notice = None;
                k.run_command(id, w, cx);
                k.notice.as_ref().map(|n| n.text.clone())
            });
            assert_eq!(said.as_deref(), Some("Open a file first."), "{id}");
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

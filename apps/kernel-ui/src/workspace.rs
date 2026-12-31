//! The parts of the window that hold others: terminals, the agent, find anything, project search, tasks.
//! `state.rs` keeps the project and its checkpoints.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, Context, Entity, SharedString, Window, prelude::*};
use kernel::agents::{self, Agent};
use quarter_cdev::build::BuildRequest;
use quarter_compat::{ProjectSetup, Task, TaskGroup};
use quarter_search::{FileIndex, TextHit, TextQuery, search_many};
use quarter_term::{LinkTarget, TermConfig};

use crate::editor::{Editor, EditorEvent};
use quarter_kit::everywhere::{self, Item, Kind};
use quarter_kit::input::{Input, InputEvent};
use crate::state::{Kernel, Notice, Tab};
use crate::term_view::{TermView, TermViewEvent};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Bottom,
    Timeline,
    Changes,
    Outline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Below {
    Term(usize),
    Build,
    Tests,
    Debug,
    Problems,
    Why,
    History,
    Services,
    Activity,
}

pub struct Sizes {
    pub left: f32,
    pub right: f32,
    pub below: f32,
    pub timeline: f32,
    pub changes: f32,
    pub outline: f32,
}

impl Default for Sizes {
    fn default() -> Self {
        Sizes { left: 264., right: 400., below: 220., timeline: 260., changes: 250., outline: 220. }
    }
}

pub struct TermTab {
    pub view: Entity<TermView>,
    pub task: Option<String>,
}

/// One row of Find anything.
#[derive(Clone, PartialEq)]
pub enum Found {
    Command { id: String, title: String, key: String },
    File { path: String, marks: Vec<usize> },
    Symbol { name: String, line: usize },
    /// A function or a type of the project. The line counts from 0.
    Def { name: String, path: String, line: usize, marks: Vec<usize> },
    /// A line of the project that holds the words. The line and the column count from 1.
    Text { words: String, path: String, line: usize, col: usize, marks: Vec<usize> },
    Line(usize),
    Task(usize, String),
    /// A repository Kernel knows: opened lately, added by hand, or in the table of a folder.
    Repo(PathBuf),
}

pub struct Finder {
    pub input: Entity<Input>,
    pub rows: Vec<Found>,
    pub at: usize,
    /// Only the folders opened lately, for File, Open recent.
    pub recent: bool,
    /// The code of the project that is being looked through for the words in the box.
    pub looking: Option<crate::find_code::Looking>,
}

pub struct SearchPanel {
    pub input: Entity<Input>,
    pub hits: Vec<TextHit>,
    pub case: bool,
    pub regex: bool,
    pub state: SharedString,
    cancel: Arc<AtomicBool>,
    ticket: u64,
    /// Search every repository of the folder around this project, not only this one.
    pub wide: bool,
    /// Those repositories, this one first, once Git was asked. Their hits carry whole paths.
    pub roots: Vec<PathBuf>,
}

/// The commands a person can run, with the words shown for them.
pub const COMMANDS: &[(&str, &str)] = &[
    ("folder.open", "Open folder…"),
    ("folder.recent", "Open recent…"),
    ("file.crash", "Analyze a hard fault…"),
    ("folder.close", "Close this project"),
    ("file.save", "Save"),
    ("file.save-all", "Save all"),
    ("file.report", "Save report…"),
    ("file.excel", "Export to Excel…"),
    ("file.copy-result", "Copy the result as text"),
    ("file.close-tab", "Close this tab"),
    ("file.reopen-tab", "Open the closed tab again"),
    ("file.quick-open", "Find a file, command or symbol"),
    ("edit.find", "Find in this file"),
    ("edit.find-next", "Go to the next match"),
    ("edit.find-previous", "Go to the match before"),
    ("edit.replace", "Replace in this file"),
    ("edit.comment", "Turn lines into comments, or back"),
    ("edit.duplicate-line", "Duplicate lines"),
    ("edit.duplicate-line-up", "Duplicate lines upward"),
    ("edit.indent", "Indent lines"),
    ("edit.outdent", "Outdent lines"),
    ("edit.delete-line", "Delete lines"),
    ("edit.move-line-up", "Move lines up"),
    ("edit.move-line-down", "Move lines down"),
    ("edit.next-occurrence", "Select the next match too"),
    ("edit.select-every", "Select every match"),
    ("edit.select-line", "Select the line"),
    ("edit.line-below", "New line below"),
    ("edit.line-above", "New line above"),
    ("edit.complete", "Offer what could come next"),
    ("edit.go-to-definition", "Go to where this is defined"),
    ("edit.find-references", "Find where this is used"),
    ("edit.go-to-app", "Open what this name is on the board or in the flight"),
    ("edit.next-problem", "Go to the next problem"),
    ("edit.previous-problem", "Go to the problem before"),
    ("edit.rename", "Rename this everywhere"),
    ("edit.fix", "Fixes and other changes for this place"),
    ("edit.format", "Format this file"),
    ("edit.format-on-save", "Format on save in this project, on or off"),
    ("edit.matching-bracket", "Go to the other bracket"),
    ("go.back", "Go back to where I was"),
    ("go.forward", "Go forward again"),
    ("edit.go-to-line", "Go to a line"),
    ("edit.go-to-symbol", "Go to a function or type"),
    ("search.files", "Search in all files"),
    ("view.files", "Show files"),
    ("view.markdown", "Markdown: source, preview or both"),
    ("view.changes", "Show what changed"),
    ("review.versions", "Review two versions…"),
    ("view.pins", "Pins and clocks of an STM32CubeMX project"),
    ("view.agent", "Show or hide the coding agent"),
    ("view.terminal", "Show or hide the terminal"),
    ("view.serial", "Serial monitor…"),
    ("file.versions", "Versions of this project, without Git…"),
    ("view.new-terminal", "New terminal"),
    ("terminal.next", "Go to the next terminal"),
    ("terminal.previous", "Go to the terminal before"),
    ("terminal.find", "Find in the terminal"),
    ("view.text-larger", "Make code and terminal text larger"),
    ("view.text-smaller", "Make code and terminal text smaller"),
    ("view.text-normal", "Code and terminal text at its normal size"),
    ("view.problems", "Show problems"),
    ("view.tests", "Show the tests of this project"),
    ("view.overview", "Show the project's overview"),
    ("view.git", "Show Git: changes, commit, pull requests"),
    ("view.why", "Why is this line here: what was asked, and what the agent said"),
    ("view.history", "Show the commit graph"),
    ("view.services", "Show containers"),
    ("view.activity", "Show activity"),
    ("view.theme", "Switch between light and dark"),
    ("task.build", "Build"),
    ("task.run", "Run"),
    ("task.upload", "Upload to the board and watch its serial line"),
    ("task.emulate", "Run the firmware with no board, in QEMU"),
    ("task.test", "Run the tests"),
    ("test.failed", "Run the tests that failed"),
    ("test.this", "Run the picked test"),
    ("test.go", "Go to the picked test"),
    ("test.stop", "Stop the tests"),
    ("debug.start", "Debug: start the program, or go on"),
    ("debug.breakpoint", "Breakpoint in this line, on or off"),
    ("debug.over", "Debug: step over"),
    ("debug.into", "Debug: step into"),
    ("debug.over-instruction", "Debug: step over one instruction"),
    ("debug.into-instruction", "Debug: step into one instruction"),
    ("debug.out", "Debug: step out"),
    ("debug.to-line", "Debug: run to this line"),
    ("debug.pause", "Debug: pause"),
    ("debug.stop", "Debug: stop the program"),
    ("debug.rtt", "Read the RTT log of the chip, or stop reading it"),
    ("view.debug", "Show the debugger"),
    ("memory.check", "Check this C program's memory"),
    ("agent.start", "Start the coding agent"),
    ("agent.beside", "New agent beside this one, in its own copy of the project"),
    ("agent.comment", "Comment on these lines for the agent"),
    ("agent.connect", "Connect Claude Code's turns to the timeline"),
    ("checkpoint.take", "Take a checkpoint now"),
    ("checkpoint.put-back", "Put files back to the picked checkpoint"),
    ("view.refresh", "Refresh"),
    ("app.settings", "Settings"),
    ("app.quit", "Quit Kernel"),
    ("help.about", "About Kernel"),
];

/// The size after a step up or down, within the limits of the setting. A step of 0 is the size it starts with.
pub fn text_size(now: i64, by: i64) -> i64 {
    if by == 0 { 13 } else { (now + by).clamp(9, 28) }
}

/// What works without a project: the menus have only these then.
pub const WITHOUT_PROJECT: &[&str] = &["folder.open", "folder.recent", "file.crash", "view.serial", "view.theme", "view.text-larger", "view.text-smaller", "view.text-normal", "app.settings", "app.quit", "help.about"];
/// What works where something can be saved or copied as a report, with a project or without.
pub const REPORTS: &[&str] = &["file.report", "file.excel", "file.copy-result"];

/// Whether the menus have a command: with a project, and on the page about a hard fault.
pub fn offered(id: &str, project: bool, fault: bool) -> bool {
    project || WITHOUT_PROJECT.contains(&id) || (fault && REPORTS.contains(&id))
}

/// What a right click in the text of a file offers, in parts. A file that cannot be changed has only what reads.
pub fn editor_menu(read_only: bool) -> &'static [&'static [(&'static str, &'static str)]] {
    const COPY: (&str, &str) = ("edit.copy", "Copy");
    const ALL: (&str, &str) = ("edit.select-all", "Select all");
    const DEFINED: (&str, &str) = ("edit.go-to-definition", "Go to where this is defined");
    const USED: (&str, &str) = ("edit.find-references", "Find where this is used");
    if read_only {
        return &[&[COPY, ALL], &[DEFINED, USED]];
    }
    &[
        &[("edit.cut", "Cut"), COPY, ("edit.paste", "Paste"), ALL],
        &[DEFINED, USED, ("edit.rename", "Rename this everywhere")],
        &[("edit.fix", "Fixes for this place"), ("edit.comment", "Turn into comments, or back"), ("edit.format", "Format this file")],
    ]
}

/// Where the person was before each jump, and what they went back from.
#[derive(Default)]
pub struct Trail {
    back: Vec<(PathBuf, quarter_code::Pos)>,
    ahead: Vec<(PathBuf, quarter_code::Pos)>,
}

impl Kernel {
    // ---------- back and forward

    fn here(&self, cx: &App) -> Option<(PathBuf, quarter_code::Pos)> {
        self.editor().map(|e| (e.read(cx).path.clone(), e.read(cx).buffer.newest().head))
    }

    /// Before a jump: remembers the place, for "Go back".
    pub fn leave(&mut self, cx: &App) {
        let Some(here) = self.here(cx) else { return };
        let Some(p) = &mut self.project else { return };
        p.trail.ahead.clear();
        if p.trail.back.last() != Some(&here) {
            p.trail.back.push(here);
        }
        if p.trail.back.len() > 200 {
            p.trail.back.remove(0);
        }
    }

    /// To the place before the last jump, or forward again. Files that are gone are left out.
    fn walk(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.here(cx);
        let Some(p) = &mut self.project else { return };
        let mut trail = std::mem::take(&mut p.trail);
        let (from, to) = if forward { (&mut trail.ahead, &mut trail.back) } else { (&mut trail.back, &mut trail.ahead) };
        let open: Vec<PathBuf> = p.tabs.iter().map(|t| t.path.clone()).collect();
        let next = std::iter::from_fn(|| from.pop()).find(|x| Some(x) != here.as_ref() && (open.contains(&x.0) || x.0.is_file()));
        if let Some((path, at)) = next {
            to.extend(here);
            self.open_file(&path, window, cx);
            // Back to a preview that was only read stays a preview.
            let same = self.preview_focus(cx).is_some();
            if let Some(e) = self.editor().cloned().filter(|e| !same || e.read(cx).buffer.newest().head != at) {
                e.update(cx, |e, cx| e.go_to(at.line, at.col, cx));
            }
            self.focus_middle(window, cx);
        }
        if let Some(p) = &mut self.project {
            p.trail = trail;
        }
    }

    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.walk(false, window, cx);
    }

    pub fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.walk(true, window, cx);
    }

    // ---------- terminals

    fn term(&mut self, title: &str, config: TermConfig, window: &mut Window, cx: &mut Context<Self>) -> Entity<TermView> {
        let theme = self.theme.clone();
        let getting = title.starts_with("Get ") || title.starts_with("Install ");
        let config = TermConfig { scrollback: quarter_kit::prefs(cx).choice("terminal.history").parse().unwrap_or(10_000), ..config };
        let view = cx.new(|cx| TermView::new(title, config, theme, cx));
        cx.subscribe_in(&view, window, move |k, _, e, window, cx| match e {
            TermViewEvent::Open(target) => k.open_target(target, window, cx),
            TermViewEvent::Exited => {
                // A task may have made or changed files.
                k.refresh(cx);
                k.read_git(true, cx);
                k.read_around(cx);
                // A build may have written a new ELF.
                k.read_size(cx);
                if getting {
                    k.find_tools(cx);
                    k.serve_again(cx);
                }
            }
            TermViewEvent::Title => cx.notify(),
        })
        .detach();
        view
    }

    fn config(&self, program: Option<String>, args: Vec<String>, cwd: Option<PathBuf>, env: Vec<(String, String)>) -> TermConfig {
        let root = self.project.as_ref().map(|p| p.root.clone());
        TermConfig { program, args, cwd: cwd.or(root), env, cols: 100, rows: 24, scrollback: 10_000 }
    }

    pub fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shell = quarter_kit::prefs(cx).text("terminal.shell");
        let config = self.config((!shell.is_empty()).then_some(shell), vec![], None, vec![]);
        let view = self.term("Terminal", config, window, cx);
        window.focus(&view.read(cx).focus.clone(), cx);
        if let Some(p) = &mut self.project {
            p.terms.push(TermTab { view, task: None });
            self.below = Some(Below::Term(p.terms.len() - 1));
        }
        cx.notify();
    }

    pub fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.project.as_ref().map(|p| p.terms.len()).unwrap_or(0);
        match self.below {
            Some(Below::Term(_)) => {
                self.below = None;
                self.focus_middle(window, cx);
            }
            _ if count == 0 => self.new_terminal(window, cx),
            _ => self.show_terminal(count - 1, window, cx),
        }
        cx.notify();
    }

    pub fn show_terminal(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.project.as_ref().and_then(|p| p.terms.get(ix)) {
            window.focus(&t.view.read(cx).focus.clone(), cx);
            self.below = Some(Below::Term(ix));
            cx.notify();
        }
    }

    /// The next terminal, or the one before, and around at the end.
    pub fn step_terminal(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.project.as_ref().map_or(0, |p| p.terms.len());
        if n > 0 {
            let to = match self.below {
                Some(Below::Term(ix)) => (ix + if forward { 1 } else { n - 1 }) % n,
                _ => 0,
            };
            self.show_terminal(to, window, cx);
        }
    }

    /// The terminal that has the keyboard, the agent's too, or else the one that is shown.
    pub fn find_in_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let shown = if let Some(Below::Term(ix)) = self.below { p.terms.get(ix).map(|t| t.view.clone()) } else { None };
        let held = p.terms.iter().map(|t| &t.view).chain(p.agent.as_ref()).find(|v| v.read(cx).focus.contains_focused(window, cx)).cloned();
        match held.or(shown) {
            Some(v) => v.update(cx, |v, cx| v.open_find(window, cx)),
            None => self.tell("There is no terminal to look in. Open one first.", None),
        }
    }

    /// Text of code and terminals, one pixel up or down, or back to its first size. Kept, as from the settings.
    pub fn size_text(&mut self, by: i64, cx: &mut Context<Self>) {
        let to = text_size(quarter_kit::prefs(cx).number("text.size"), by);
        if let Err(e) = quarter_kit::settings::set("text.size", serde_json::json!(to), cx) {
            self.tell("The size of the text was not kept.", Some(e));
        }
    }

    pub fn close_terminal(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        if ix < p.terms.len() {
            // Dropping the view ends the program in it.
            p.terms.remove(ix);
            let n = p.terms.len();
            // What is in front stays there: another terminal or another panel is not left for a tab that was closed.
            self.below = match self.below {
                Some(Below::Term(a)) if a > ix => Some(Below::Term(a - 1)),
                Some(Below::Term(a)) if a == ix => (n > 0).then(|| Below::Term(ix.min(n - 1))),
                other => other,
            };
            self.focus_middle(window, cx);
            cx.notify();
        }
    }

    // ---------- the agent

    pub fn toggle_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.right_open = !self.right_open;
        match self.project.as_ref().and_then(|p| p.agent.as_ref()).filter(|_| self.right_open) {
            Some(a) => window.focus(&a.read(cx).focus.clone(), cx),
            None => self.focus_middle(window, cx),
        }
        cx.notify();
    }

    /// Runs a fixed command line in a terminal tab of its own.
    pub fn run_line(&mut self, title: &str, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        // The one door of the buttons that start a line: Pull, Push and Fetch run Git hooks, Start all builds and runs what the
        // compose file says, and on Windows a shell looks in the folder for a program first. All of it waits for trust.
        if self.ask_trust() {
            self.insist_for(title);
            return cx.notify();
        }
        let config = self.shell_config(line, None, vec![]);
        let view = self.term(title, config, window, cx);
        let Some(p) = &mut self.project else { return };
        let tab = TermTab { view, task: Some(title.to_string()) };
        let ix = match p.terms.iter().position(|t| t.task.as_deref() == Some(title)) {
            Some(i) => {
                p.terms[i] = tab;
                i
            }
            None => {
                p.terms.push(tab);
                p.terms.len() - 1
            }
        };
        self.say(format!("Started: {line}"), true);
        self.show_terminal(ix, window, cx);
    }

    /// Runs the person's own Claude Code, with their own login, in this folder.
    pub fn start_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_agent(self.agent(cx), None, None, window, cx);
    }

    /// A second agent that never writes the files of the first: a Git worktree of this project on its own branch,
    /// opened in a new Kernel window that starts the agent there. Its changes, diff and commits are its own; the work
    /// comes back by merging its branch, as any branch.
    pub fn agent_beside(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        // Making the copy runs the project's checkout hook.
        if self.ask_trust() {
            return cx.notify();
        }
        let Some((place, branch)) = beside_place(&root, |p| p.exists()) else {
            self.tell("There is no room beside this project for another copy.", None);
            return cx.notify();
        };
        self.say(format!("Making a copy of the project for the second agent in {}…", place.display()), true);
        let (dir, at) = (root.clone(), place.clone());
        self.ask(
            cx,
            move || quarter_engine::git::works(&dir).run(&["worktree", "add", "-b", &branch, &at.to_string_lossy()]),
            move |k, out, cx| match out {
                Ok(o) if o.code == 0 => {
                    let started = std::env::current_exe().and_then(|me| std::process::Command::new(me).arg(&place).arg("--agent").spawn());
                    match started {
                        Ok(_) => k.say(format!("The second agent works in {}. Its changes stay there until you merge its branch.", place.display()), true),
                        Err(e) => k.tell("The copy is made, but its window did not open.", Some(format!("{e}. Open {} in Kernel.", place.display()))),
                    }
                    cx.notify();
                }
                Ok(o) => k.tell("No copy was made for a second agent.", Some(o.err.trim().lines().last().unwrap_or("Git said no.").to_string())),
                Err(e) => k.tell("No copy was made for a second agent.", Some(e)),
            },
        );
        cx.notify();
    }

    /// The agent this person works with.
    pub fn agent(&self, cx: &gpui::App) -> &'static Agent {
        agents::find(quarter_kit::prefs(cx).choice("agent.which")).unwrap_or(&agents::AGENTS[0])
    }

    /// Kernel's own commands as a server of tools for this project.
    pub fn agent_server(&self) -> Option<agents::Server> {
        let root = &self.project.as_ref()?.root;
        let cli = std::env::current_exe().ok()?.with_file_name(if cfg!(windows) { "kernel-cli.exe" } else { "kernel-cli" });
        cli.is_file().then(|| agents::Server::new(&cli, root, &self.engine))
    }

    /// The same for the agents that read it from a file.
    fn agent_tools(&self, server: &agents::Server) -> Option<PathBuf> {
        let file = crate::state::config_dir()?.join("agent-tools.json");
        std::fs::create_dir_all(file.parent()?).ok()?;
        std::fs::write(&file, server.json().to_string()).ok()?;
        Some(file)
    }

    /// Starts the agent with words for it to begin with.
    pub fn start_agent_with(&mut self, words: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.run_agent(self.agent(cx), Some(words), None, window, cx);
    }

    /// The same, and whether the words went to the agent. False when the agent is not on this computer or the folder is not
    /// trusted yet: the caller keeps what it meant to give.
    pub fn give_agent(&mut self, words: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.run_agent(self.agent(cx), Some(words), None, window, cx)
    }

    /// Puts words into the agent's box and sends nothing: a new agent starts without them, and they are typed in as one
    /// line, so no line end can send them before the person presses Enter.
    pub fn put_in_agent_box(&mut self, words: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let line = words.split_whitespace().collect::<Vec<_>>().join(" ");
        let running = self.project.as_ref().and_then(|p| p.agent.as_ref()).is_some_and(|a| a.read(cx).is_running());
        if !self.run_agent(self.agent(cx), None, None, window, cx) {
            return false;
        }
        let Some(a) = self.project.as_ref().and_then(|p| p.agent.clone()) else { return false };
        let wait = std::time::Duration::from_millis(if running { 0 } else { 2500 });
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(wait).await;
            a.update(cx, |v, _| v.paste(&line));
        })
        .detach();
        true
    }

    /// Goes on with an earlier session, in the agent that held it.
    pub fn go_on_with(&mut self, program: &str, session: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(a) = agents::find(program) {
            self.run_agent(a, None, Some(session), window, cx);
        }
    }

    /// The words are passed as they are: no shell reads them, so a file's name in them cannot run anything.
    fn run_agent(&mut self, agent: &'static Agent, words: Option<&str>, session: Option<&str>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.right_open = true;
        // An agent runs the project's own commands: it waits for the folder to be trusted.
        if self.ask_trust() {
            cx.notify();
            return false;
        }
        let running = self.project.as_ref().and_then(|p| p.agent.as_ref()).is_some_and(|a| a.read(cx).is_running());
        let mut later = None;
        if running {
            // It is in the middle of something. The words wait in its box.
            later = words.map(String::from);
        } else {
            let own = quarter_kit::prefs(cx).text("agent.program");
            let own = if agent.program == self.agent(cx).program { own } else { String::new() };
            // Every way in comes here. Without the program a terminal would only show the shell's error, so the panel
            // opens on its own words instead: where to get it, or the others that are here.
            if own.is_empty() && kernel::tools::which(agent.program).is_none() {
                self.say(format!("{} is not on this computer.", agent.name), false);
                cx.notify();
                return false;
            }
            let found = kernel::tools::which(agent.program).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| agent.program.into());
            let program = if own.is_empty() { found } else { own.clone() };
            let batch = cfg!(windows) && agents::is_batch(Path::new(&program));
            // Kernel's own tools go along for this run: nothing is written in the project or in the agent's settings.
            let server = self.agent_server().filter(|_| quarter_kit::prefs(cx).on("agent.tools"));
            let file = server.as_ref().and_then(|s| self.agent_tools(s));
            let start = agent.start(words, session, server.as_ref().zip(file.as_deref()), batch);
            later = start.then_type.or(later);
            let config = if cfg!(windows) || !own.is_empty() {
                self.config(Some(program), start.args, None, start.env)
            } else {
                // Through the shell, so the person's PATH and node setup are the ones used.
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
                let line = ["-l".to_string(), "-c".into(), format!("exec {} \"$@\"", agent.program), agent.program.into()];
                self.config(Some(shell), line.into_iter().chain(start.args).collect(), None, start.env)
            };
            let view = self.term(agent.name, config, window, cx);
            if let Some(p) = &mut self.project {
                p.agent = Some(view);
                p.agent_name = agent.name;
            }
        }
        let Some(a) = self.project.as_ref().and_then(|p| p.agent.clone()) else { return false };
        window.focus(&a.read(cx).focus.clone(), cx);
        if let Some(text) = later {
            // One that just started needs a moment before it takes text. Nothing is sent: the person presses Enter.
            let wait = std::time::Duration::from_millis(if running { 0 } else { 2500 });
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(wait).await;
                a.update(cx, |v, _| v.paste(&text));
            })
            .detach();
        }
        cx.notify();
        true
    }

    fn shell_config(&self, line: &str, cwd: Option<PathBuf>, env: Vec<(String, String)>) -> TermConfig {
        let (program, args) = if cfg!(windows) {
            ("cmd.exe".to_string(), vec!["/d".into(), "/s".into(), "/c".into(), line.to_string()])
        } else {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
            (shell, vec!["-l".into(), "-c".into(), line.to_string()])
        };
        self.config(Some(program), args, cwd, env)
    }

    // ---------- tasks

    pub fn tasks(&self) -> &[Task] {
        self.project.as_ref().and_then(|p| p.setup.as_ref()).map(|s| s.tasks.as_slice()).unwrap_or_default()
    }

    /// The task the Run button starts: the last one used here, else the first Run, Build, then any.
    pub fn main_task(&self) -> Option<usize> {
        let t = self.tasks();
        let last = self.project.as_ref().and_then(|p| p.last_task.as_ref());
        t.iter()
            .position(|x| Some(&x.name) == last)
            .or_else(|| self.first_of(TaskGroup::Run))
            .or_else(|| self.first_of(TaskGroup::Build))
            .or(if t.is_empty() { None } else { Some(0) })
    }

    pub fn run_group(&mut self, group: TaskGroup, window: &mut Window, cx: &mut Context<Self>) {
        match self.first_of(group) {
            Some(ix) => self.start_task(ix, window, cx),
            None => {
                self.notice = Some(Notice { text: "This project has no such task.".into(), detail: Some("Kernel reads them from Make, npm, Cargo, VS Code and JetBrains files. Without one, type the command in the terminal.".into()), good: false, back: None, get: None });
                cx.notify();
            }
        }
    }

    /// Says that a program is not on this computer, with a button that gets it when there is a sure way.
    pub fn offer(&mut self, program: &str, why: &str, cx: &mut Context<Self>) {
        let get = kernel::get::get(program, kernel::get::System::here(), |p| kernel::tools::which(p).is_some());
        let detail = match &get {
            Some(g) => format!("{}. It {}.", why.trim_end_matches('.'), if g.does.starts_with("errors") || g.does.starts_with("links") || g.does.starts_with("what") { format!("gives {}", g.does) } else { g.does.to_string() }),
            None => format!("{why} Kernel does not know a sure way to get it on this computer. Install it yourself, start Kernel again, and press again."),
        };
        self.notice = Some(Notice { text: format!("{program} is not on this computer."), detail: Some(detail), good: false, back: None, get });
        cx.notify();
    }

    /// Runs the installer's line in a terminal, where the person sees and answers it.
    pub fn get_it(&mut self, g: &kernel::get::Get, window: &mut Window, cx: &mut Context<Self>) {
        self.notice = None;
        if let Some(p) = &mut self.project {
            // Once it is there, the servers are looked for again.
            p.servers.ask_again();
        }
        self.run_line(&format!("Get {}", g.program), &g.line, window, cx);
    }

    pub fn run_task(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut task) = self.tasks().get(ix).cloned() else { return };
        // A picked PlatformIO environment: the task is for that one.
        if let Some(command) = self.pio_env().and_then(|env| kernel::upload::in_env(&task.name, &env)) {
            task.command = command;
        }
        self.menu = None;
        // Run, Build and Test run the project's own code: they wait for the folder to be trusted.
        if self.ask_trust() {
            self.insist_for(&task.name);
            return cx.notify();
        }
        // What it depends on comes first. A variable with no value would be empty to the shell: `"${fileDirname}/build"` would
        // be `/build`.
        let Some(setup) = self.project.as_ref().and_then(|p| p.setup.as_ref()) else { return };
        let steps = match kernel::run_task::steps(setup, &task) {
            Ok(s) => s,
            Err(why) => {
                self.tell(&format!("{} is not run: {why}", task.name), None);
                return cx.notify();
            }
        };
        self.chosen_by(&task, cx);
        for t in steps.iter() {
            if let Some(w) = &t.warning {
                self.say(format!("{}: {w}", t.name), false);
            }
        }
        // A C build is read here, so its errors can be told in plain words. The rest runs in a terminal.
        if task.group == TaskGroup::Build && self.is_c() && !task.name.contains("clean") {
            if let Some(p) = &mut self.project {
                p.last_task = Some(task.name.clone());
                p.c.last = Some(task.clone());
            }
            let steps = steps.into_iter().map(|t| (t.name, BuildRequest { command: t.command, cwd: t.cwd, env: t.env })).collect();
            return self.build_steps(task.name.clone(), steps, cx);
        }
        let line = if steps.len() == 1 { Some(steps[0].command.clone()) } else { kernel::run_task::one_line(&steps, cfg!(windows)) };
        let Some(line) = line else {
            let names = steps.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ");
            self.tell(&format!("{} is not run: its steps work in different folders or with different variables.", task.name), Some(format!("Run them one by one, in this order: {names}.")));
            return cx.notify();
        };
        if let Some(program) = steps.iter().filter_map(|t| kernel::get::program_of(&t.command)).find(|p| kernel::tools::which(p).is_none()) {
            let program = program.to_string();
            return self.offer(&program, "This task needs it.", cx);
        }
        self.save_for_run(cx);
        // The line of several steps goes to each folder by itself.
        let config = self.shell_config(&line, Some(steps[0].cwd.clone()), if steps.len() == 1 || cfg!(windows) { steps[0].env.clone() } else { vec![] });
        let view = self.term(&task.name, config, window, cx);
        let Some(p) = &mut self.project else { return };
        p.last_task = Some(task.name.clone());
        let tab = TermTab { view, task: Some(task.name.clone()) };
        // The same task again uses its tab again.
        let ix = match p.terms.iter().position(|t| t.task.as_ref() == Some(&task.name)) {
            Some(i) => {
                p.terms[i] = tab;
                i
            }
            None => {
                p.terms.push(tab);
                p.terms.len() - 1
            }
        };
        self.below = Some(Below::Term(ix));
        self.say(format!("Started: {}", steps.iter().map(|t| t.command.as_str()).collect::<Vec<_>>().join(", then ")), true);
        cx.notify();
    }

    // ---------- files in the editor

    pub fn editor(&self) -> Option<&Entity<Editor>> {
        let p = self.project.as_ref()?;
        match p.tab {
            Tab::File(ix) => p.tabs.get(ix)?.editor.as_ref(),
            Tab::Changes | Tab::Overview | Tab::Pins => None,
        }
    }

    pub fn focus_middle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.preview_focus(cx).or_else(|| self.editor().map(|e| e.read(cx).focus.clone())).unwrap_or(self.focus.clone());
        window.focus(&focus, cx);
    }

    pub fn make_editor(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<Editor>> {
        let seen = crate::editor::modified(path);
        let (text, encoding) = decoded(&std::fs::read(path).ok()?);
        let theme = self.theme.clone();
        let editor = cx.new(|cx| {
            let mut e = Editor::open(path, seen, &text, theme, cx);
            // Saved back in the spelling it came in, so no letter outside ASCII changes.
            e.encoding = encoding;
            if let Some(setup) = self.project.as_ref().and_then(|p| p.setup.as_ref()) {
                let s = setup.editor(path, &e.language.name().to_lowercase());
                if let Some(w) = s.tab_size.filter(|w| *w > 0) {
                    e.buffer.indent.width = w;
                }
                if let Some(spaces) = s.insert_spaces {
                    e.buffer.indent.tabs = !spaces;
                }
                let set = quarter_kit::prefs(cx);
                if let Ok(w) = set.choice("editor.tab").parse() {
                    e.buffer.indent.width = w;
                }
                match set.choice("editor.indent") {
                    "spaces" => e.buffer.indent.tabs = false,
                    "tabs" => e.buffer.indent.tabs = true,
                    _ => {}
                }
                e.trim = s.trim_trailing.unwrap_or(false);
                e.final_newline = s.final_newline.unwrap_or(false);
            }
            e
        });
        let weak = editor.downgrade();
        cx.subscribe_in(&editor, window, move |k, _, e, window, cx| {
            let Some(ed) = weak.upgrade() else { return };
            match e {
            EditorEvent::Said(text, good) => {
                k.notice = Some(Notice { text: text.clone(), detail: None, good: *good, back: None, get: None });
                k.say(text.clone(), *good);
                cx.notify();
            }
            EditorEvent::Changed => {
                k.sure.clear();
                k.move_dots(&ed, cx);
                k.tell_soon(&ed, cx);
                k.save_soon(cx);
                k.keep_draft(&ed, cx);
                cx.notify();
            }
            EditorEvent::Moved => {
                // A jump to a line, from a search or a problem, is seen in the source.
                if k.editor() == Some(&ed) {
                    k.show_source(window, cx);
                }
                k.read_line(cx);
                cx.notify();
            }
            EditorEvent::Typed(ch) if quarter_kit::prefs(cx).on("editor.complete") => k.complete(&ed, Some(*ch), cx),
            EditorEvent::Typed(_) => {}
            EditorEvent::Complete => k.complete(&ed, None, cx),
            EditorEvent::Rest(at) if k.value_at(&ed, *at, cx) => {}
            EditorEvent::Rest(at) if quarter_kit::prefs(cx).on("editor.hover") => k.explain(&ed, *at, cx),
            EditorEvent::Rest(_) => {}
            EditorEvent::Define(at) => k.define(&ed, *at, window, cx),
            EditorEvent::References(at) => k.references(&ed, *at, window, cx),
            EditorEvent::Break(line) => k.turn_dot(&ed, *line, cx),
            EditorEvent::Menu(at) => {
                let rows = editor_menu(ed.read(cx).read_only).iter().map(|part| part.iter().map(|(id, title)| (*id, *title, k.key_for(id))).collect()).collect();
                ed.update(cx, |e, cx| e.show_menu(*at, rows, cx));
            }
            EditorEvent::Run(id) => k.run_command(id, window, cx),
            }
        })
        .detach();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut words = vec![];
        if let Some(d) = crate::state::config_dir().and_then(|d| quarter_kit::drafts::find(&d, path, &text)) {
            editor.update(cx, |e, cx| {
                e.bring_back(&d.text, cx);
                if d.moved_on {
                    e.behind_disk();
                }
            });
            let more = if d.moved_on { "The file changed on disk since then, so look before you save. Undo shows what is on disk." } else { "Save it, or undo to go back to the file on disk." };
            words.push((format!("{BACK}{name} is back."), more.to_string()));
        }
        if encoding != Encoding::Utf8 {
            words.push((format!("{name} is {}, not UTF-8.", encoding.name()), "It is saved back the same way. A letter that cannot be written that way is refused when you save.".into()));
        }
        let (mixed, crlf) = { let b = &editor.read(cx).buffer; (b.had_mixed_line_ends(), b.is_crlf()) };
        if mixed {
            words.push((format!("{name} has both LF and CRLF line ends."), format!("A save writes {} at the end of every line.", if crlf { "CRLF" } else { "LF" })));
        }
        self.opened_words(words);
        self.serve(&editor, cx);
        self.show_dots(&editor, cx);
        Some(editor)
    }

    /// What a person has to know about a file that was just opened, in one notice. The word that unsaved text came back stays on
    /// the screen, also when the next file of last time is opened right after it.
    fn opened_words(&mut self, words: Vec<(String, String)>) {
        let mut keep = self.notice.as_ref().is_some_and(|n| n.text.starts_with(BACK));
        for (text, more) in words {
            if let Some(n) = self.notice.as_mut().filter(|_| keep) {
                n.detail = Some(format!("{} {text} {more}", n.detail.as_deref().unwrap_or_default()));
            } else {
                self.notice = Some(Notice { text, detail: Some(more), good: true, back: None, get: None });
            }
            keep = true;
        }
    }

    /// Opens a file or an address a program printed. The person clicked it.
    pub fn open_target(&mut self, target: &LinkTarget, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            LinkTarget::Url(u) if u.starts_with("http://") || u.starts_with("https://") => cx.open_url(u),
            LinkTarget::Url(_) => {}
            LinkTarget::File { path, line, col } => {
                let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
                // What a program printed opens only when it is a file inside the project.
                if let Some(full) = quarter_term::inside(&root, path) {
                    // Without the \\?\ of Windows, or it is another file than the one that is open already.
                    let full = kernel::place::plain(&full);
                    self.open_file_at(&full, line.map(|l| l as usize), col.unwrap_or(1) as usize, window, cx);
                }
            }
        }
    }

    pub fn open_file_at(&mut self, path: &Path, line: Option<usize>, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        if line.is_some() {
            self.leave(cx);
        }
        self.open_file(path, window, cx);
        if let (Some(line), Some(e)) = (line, self.editor().cloned()) {
            e.update(cx, |e, cx| e.go_to(line.saturating_sub(1), col.saturating_sub(1), cx));
        }
    }

    /// File, Save: the one save that may write over a change made outside, on its second press after being told.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor().cloned() else { return };
        // Formatting saves later, by itself. A file changed outside goes straight to the question of writing over it.
        if self.format_on_save(cx) && e.read(cx).is_dirty() && !e.read(cx).changed_outside() && kernel::format::program(&e.read(cx).path).is_ok() {
            return self.format_file(true, cx);
        }
        if e.update(cx, |e, cx| e.save(false, true, cx)) {
            self.told_saved(&e, cx);
            self.after_save(cx);
        }
    }

    /// A save that nobody pressed for this file: after formatting, a pause, a build. It never writes over a change
    /// made outside; the editor says which file it left.
    pub fn save_file(&mut self, e: &Entity<Editor>, cx: &mut Context<Self>) {
        if e.update(cx, |e, cx| e.save(false, false, cx)) {
            self.told_saved(e, cx);
            self.after_save(cx);
        }
    }

    pub fn save_all(&mut self, cx: &mut Context<Self>) {
        let editors: Vec<_> = self.project.iter().flat_map(|p| p.tabs.iter().filter_map(|t| t.editor.clone())).collect();
        let mut any = false;
        for e in editors {
            any |= e.update(cx, |e, cx| e.is_dirty() && e.save(false, false, cx));
        }
        if any {
            self.after_save(cx);
        }
    }

    /// The files that a save which nobody pressed for them leaves alone, since another program changed or deleted them.
    pub fn held_back(&self, cx: &App) -> Vec<String> {
        let Some(p) = &self.project else { return vec![] };
        p.tabs
            .iter()
            .filter(|t| t.editor.as_ref().is_some_and(|e| e.read(cx).is_dirty() && e.read(cx).changed_outside()))
            .map(|t| p.relative(&t.path).unwrap_or_else(|| t.title.clone()))
            .collect()
    }

    /// The save before something runs that a person started. The editor says only once why it left a file. Here it is named each
    /// time, since what runs is not what the window shows.
    pub fn save_for_run(&mut self, cx: &mut Context<Self>) {
        self.save_all(cx);
        let held = self.held_back(cx);
        self.say_held(&held, "What you started uses the version on disk.", cx);
    }

    /// The save before Git takes files: `only` one that was ticked, or a folder, or else all that changed. Of the files that stay
    /// unsaved, those that Git takes now are named.
    pub fn save_for_git(&mut self, only: Option<&str>, cx: &mut Context<Self>) {
        self.save_all(cx);
        let held: Vec<String> = self.held_back(cx).into_iter().filter(|f| only.is_none_or(|t| in_tick(f, t))).collect();
        self.say_held(&held, "Git takes the version on disk.", cx);
    }

    fn say_held(&mut self, held: &[String], what: &str, cx: &mut Context<Self>) {
        if let Some((names, how)) = held_words(held) {
            self.tell(&format!("Not saved: {names}. {what}"), Some(how));
            cx.notify();
        }
    }

    /// Keeps a copy of text that is not saved, once typing rests for a second.
    fn keep_draft(&mut self, e: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(dir) = crate::state::config_dir() else { return };
        let (path, dirty, version) = (e.read(cx).path.clone(), e.read(cx).is_dirty(), e.read(cx).buffer.version());
        if !dirty {
            return quarter_kit::drafts::drop(&dir, &path);
        }
        let e = e.downgrade();
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            let Ok(Some((text, from))) = e.read_with(cx, |e, _| (e.is_dirty() && e.buffer.version() == version).then(|| (e.buffer.text(), e.made_from()))) else { return };
            cx.background_spawn(async move {
                let _ = quarter_kit::drafts::keep(&dir, &path, &text, &from);
            })
            .await;
        })
        .detach();
    }

    /// Saves once nothing was typed for a second, when the person chose that.
    fn save_soon(&mut self, cx: &mut Context<Self>) {
        if quarter_kit::prefs(cx).choice("editor.save") != "pause" {
            return;
        }
        self.typed += 1;
        let at = self.typed;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            this.update(cx, |k, cx| {
                if k.typed == at {
                    k.save_all(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn after_save(&mut self, cx: &mut Context<Self>) {
        self.mark_margins(cx);
        self.read_blame(cx);
        self.read_why(cx);
        self.read_git(true, cx);
        self.refresh_review(cx);
        // What was built or tested before is not from the text that was just saved.
        self.look_at_code(true, cx);
        self.look_at_build(true, cx);
    }

    // ---------- find anything

    /// `start` is what the box begins with: "" for everything, ">" commands, "@" symbols, ":" a line.
    pub fn open_finder(&mut self, start: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_finder_as(start, false, window, cx);
    }

    /// File, Open recent: the same box, with only the folders opened lately.
    pub fn open_recent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_finder_as("", true, window, cx);
    }

    fn open_finder_as(&mut self, start: &str, recent: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        let hint = if recent { "Open a folder you opened lately" } else { "Search everywhere: code, files, commands, repositories. > commands, @ functions, : a line" };
        let input = cx.new(|cx| Input::new(hint, self.theme.clone(), cx));
        input.update(cx, |i, cx| {
            i.set(start, cx);
            i.to_end(cx);
        });
        cx.subscribe_in(&input, window, |k, _, e, window, cx| {
            let Some(f) = &mut k.finder else { return };
            let n = f.rows.len();
            match e {
                InputEvent::Changed => k.find(cx),
                InputEvent::Up => f.at = f.at.checked_sub(1).unwrap_or(n.saturating_sub(1)),
                InputEvent::Down => f.at = if f.at + 1 < n { f.at + 1 } else { 0 },
                InputEvent::Enter { .. } => {
                    let row = f.rows.get(f.at).cloned();
                    k.choose(row, window, cx);
                }
                InputEvent::Escape => k.close_finder(window, cx),
            }
            cx.notify();
        })
        .detach();
        window.focus(&input.read(cx).focus.clone(), cx);
        self.finder = Some(Finder { input, rows: vec![], at: 0, recent, looking: None });
        self.find(cx);
        cx.notify();
    }

    pub fn close_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finder = None;
        self.focus_middle(window, cx);
        cx.notify();
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.finder else { return };
        let text = f.input.read(cx).text().to_string();
        let mut rows = vec![];
        let mut looking = None;
        if f.recent {
            let (here, q) = (self.project.as_ref().map(|p| p.root.clone()), text.trim().to_lowercase());
            let lately = self.shown().into_iter().filter(|r| Some(r) != here.as_ref());
            rows.extend(lately.filter(|r| r.to_string_lossy().to_lowercase().contains(&q)).map(Found::Repo));
        } else if let Some(q) = text.strip_prefix('>') {
            rows.extend(self.commands.search(q.trim()).into_iter().map(|c| Found::Command { id: c.id.clone(), title: c.title.clone(), key: self.key_for(&c.id) }));
            let q = q.trim().to_lowercase();
            rows.extend(self.tasks().iter().enumerate().filter(|(_, t)| t.name.to_lowercase().contains(&q)).map(|(i, t)| Found::Task(i, t.name.clone())));
        } else if let Some(q) = text.strip_prefix('@') {
            if let Some(e) = self.editor() {
                let q = q.trim().to_lowercase();
                rows.extend(e.read(cx).symbols.iter().filter(|s| s.name.to_lowercase().contains(&q)).map(|s| Found::Symbol { name: s.name.clone(), line: s.line }));
            }
        } else if let Some(q) = text.strip_prefix(':') {
            rows.extend(q.trim().parse().ok().filter(|n| *n > 0 && self.editor().is_some()).map(Found::Line));
        } else {
            if let Some(ix) = self.project.as_ref().and_then(|p| p.index.clone()) {
                if text.trim().is_empty() {
                    let open: Vec<String> = self.project.iter().flat_map(|p| p.tabs.iter().rev().filter_map(|t| p.relative(&t.path))).collect();
                    rows.extend(open.iter().cloned().map(|path| Found::File { path, marks: vec![] }));
                    rows.extend(ix.files().iter().filter(|f| !open.contains(f)).take(40).map(|f| Found::File { path: f.clone(), marks: vec![] }));
                } else {
                    let name = text.split(':').next().unwrap_or_default();
                    rows.extend(ix.rank(name, 40).into_iter().map(|h| Found::File { path: h.path, marks: h.positions }));
                }
            }
            if !text.trim().is_empty() {
                // Commands and repositories in one list from the kit, below the files and the code.
                let items = self.everywhere_items();
                let below: Vec<Found> = everywhere::search(text.trim(), &items, 20)
                    .into_iter()
                    .filter_map(|h| {
                        let it = &items[h.item];
                        match it.kind {
                            Kind::Command => Some(Found::Command { id: it.id.clone(), title: it.title.clone(), key: it.detail.clone() }),
                            Kind::Repo => Some(Found::Repo(PathBuf::from(&it.id))),
                            _ => None,
                        }
                    })
                    .collect();
                match self.look_in_code(text.trim(), rows.clone(), below.clone(), cx) {
                    Some(l) => {
                        rows = l.rows();
                        looking = Some(l);
                    }
                    None => rows.extend(below),
                }
            }
        }
        if looking.is_none() {
            rows.truncate(60);
        }
        if let Some(f) = &mut self.finder {
            f.rows = rows;
            f.at = 0;
            f.looking = looking;
        }
    }

    /// What Search everywhere finds besides files: every command this window offers, and the repositories it knows.
    pub fn everywhere_items(&self) -> Vec<Item> {
        let mut items: Vec<Item> = COMMANDS
            .iter()
            .filter(|(id, _)| offered(id, self.project.is_some(), self.at_crash))
            .map(|(id, title)| Item::new(Kind::Command, *id, *title, self.key_for(id)))
            .collect();
        let here = self.project.as_ref().map(|p| p.root.clone());
        let mut repos = self.shown();
        repos.extend(self.fleet.iter().flat_map(|f| f.repos.iter().flatten()).map(|r| r.path.clone()));
        let mut seen = std::collections::HashSet::new();
        for r in repos.into_iter().filter(|r| Some(r) != here.as_ref()) {
            if seen.insert(r.clone()) {
                let name = r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| r.display().to_string());
                let dir = r.parent().map(|d| d.display().to_string()).unwrap_or_default();
                items.push(Item::new(Kind::Repo, r.display().to_string(), name, dir));
            }
        }
        items
    }

    pub fn choose(&mut self, row: Option<Found>, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.finder.as_ref().map(|f| f.input.read(cx).text().to_string()).unwrap_or_default();
        self.finder = None;
        self.focus_middle(window, cx);
        match row {
            Some(Found::Command { id, .. }) => self.run_command(&id, window, cx),
            Some(Found::Task(ix, _)) => self.run_task(ix, window, cx),
            Some(Found::Repo(path)) => self.open_folder(&path, cx),
            Some(Found::File { path, .. }) => {
                let line = typed.split(':').nth(1).and_then(|n| n.trim().parse().ok());
                if let Some(full) = self.project.as_ref().map(|p| p.root.join(&path)) {
                    self.open_file_at(&full, line, 1, window, cx);
                }
            }
            Some(Found::Def { path, line, .. }) => {
                if let Some(full) = self.project.as_ref().map(|p| p.root.join(&path)) {
                    self.open_file_at(&full, Some(line + 1), 1, window, cx);
                }
            }
            Some(Found::Text { path, line, col, .. }) => {
                if let Some(full) = self.project.as_ref().map(|p| p.root.join(&path)) {
                    self.open_file_at(&full, Some(line), col, window, cx);
                }
            }
            Some(Found::Symbol { line, .. }) => {
                self.leave(cx);
                if let Some(e) = self.editor().cloned() {
                    e.update(cx, |e, cx| e.go_to(line, 0, cx));
                }
            }
            Some(Found::Line(n)) => {
                self.leave(cx);
                if let Some(e) = self.editor().cloned() {
                    e.update(cx, |e, cx| e.go_to(n - 1, 0, cx));
                }
            }
            None => {}
        }
        cx.notify();
    }

    // ---------- search in all files

    /// Rows that came from elsewhere, such as the places a language server named, shown in the search panel. A search
    /// that is still running does not take their place.
    pub fn show_hits(&mut self, hits: Vec<TextHit>, state: String, window: &mut Window, cx: &mut Context<Self>) {
        self.make_search(window, cx);
        if let Some(s) = &mut self.search {
            s.cancel.store(true, Ordering::Relaxed);
            s.cancel = Arc::default();
            s.ticket += 1;
            s.hits = hits;
            s.state = state.into();
        }
        self.side = Some(crate::state::Side::Search);
        cx.notify();
    }

    fn make_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let input = cx.new(|cx| Input::new("Search in all files", self.theme.clone(), cx));
            cx.subscribe_in(&input, window, |k, _, e, window, cx| match e {
                InputEvent::Changed | InputEvent::Enter { .. } => k.search_now(cx),
                InputEvent::Escape => k.focus_middle(window, cx),
                _ => {}
            })
            .detach();
            self.search = Some(SearchPanel { input, hits: vec![], case: false, regex: false, state: "".into(), cancel: Arc::default(), ticket: 0, wide: false, roots: vec![] });
        }
    }

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.make_search(window, cx);
        let picked = self.editor().and_then(|e| e.read(cx).picked_text());
        if let Some(s) = &self.search {
            let input = s.input.clone();
            if let Some(t) = picked {
                input.update(cx, |i, cx| i.set(&t, cx));
                self.search_now(cx);
            }
            window.focus(&input.read(cx).focus.clone(), cx);
        }
        cx.notify();
    }

    /// Turns the search of every repository around this one on or off. The repositories are found once, by Git.
    pub fn search_wide(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let Some(s) = &mut self.search else { return };
        s.wide = !s.wide;
        if !s.wide || !s.roots.is_empty() {
            return self.search_now(cx);
        }
        // Only a folder of repositories that the person showed as a table, and never the parent of this project, which
        // may be the Desktop.
        let Some(folder) = kernel::project::table_for(&self.tables, &root) else {
            s.wide = false;
            s.state = "All repositories needs a folder of them. Show one on the start page (Find projects in a folder, or kernel --repos FOLDER) that holds this project.".into();
            return cx.notify();
        };
        s.state = format!("Looking for the repositories in {}…", folder.display()).into();
        self.ask(
            cx,
            move || {
                let mut all = vec![root.clone()];
                all.extend(kernel::fleet::survey(&folder).into_iter().map(|r| r.path).filter(|p| !crate::servers::same_file(p, &root)));
                all
            },
            |k, roots, cx| {
                if let Some(s) = &mut k.search {
                    s.roots = roots;
                }
                k.search_now(cx);
            },
        );
        cx.notify();
    }

    pub fn search_now(&mut self, cx: &mut Context<Self>) {
        const LIMIT: usize = 2000;
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let Some(s) = &mut self.search else { return };
        let roots = if s.wide && !s.roots.is_empty() { s.roots.clone() } else { vec![root.clone()] };
        s.cancel.store(true, Ordering::Relaxed);
        s.cancel = Arc::default();
        s.ticket += 1;
        let (ticket, cancel, text) = (s.ticket, s.cancel.clone(), s.input.read(cx).text().to_string());
        if text.len() < 2 {
            s.hits.clear();
            s.state = if text.is_empty() { "" } else { "Type two characters or more." }.into();
            return cx.notify();
        }
        s.state = "Searching…".into();
        let query = TextQuery { text, regex: s.regex, case_sensitive: s.case, whole_word: false, include: vec![], exclude: vec![], limit: LIMIT };
        cx.spawn(async move |this, cx| {
            let (hits, end) = cx
                .background_spawn(async move {
                    let mut hits = vec![];
                    // A hit in another repository carries its whole path, so it is never taken for one of this one.
                    let end = search_many(&roots, &query, &cancel, |i, mut h| {
                        if i > 0 {
                            h.path = roots[i].join(&h.path).to_string_lossy().into_owned();
                        }
                        hits.push(h)
                    });
                    (hits, end)
                })
                .await;
            this.update(cx, |k, cx| {
                if let Some(s) = k.search.as_mut().filter(|s| s.ticket == ticket) {
                    let files = hits.iter().map(|h| &h.path).collect::<std::collections::HashSet<_>>().len();
                    s.state = match end {
                        Err(e) => e.into(),
                        Ok(_) if hits.is_empty() => "Nothing found.".into(),
                        Ok(sum) => format!("{}{} in {files} {}{}", hits.len(), if hits.len() >= LIMIT { " or more" } else { "" }, if files == 1 { "file" } else { "files" }, if s.wide { format!(" {}", sum.roots_words()) } else { String::new() }).into(),
                    };
                    s.hits = hits;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Reads what VS Code, JetBrains, Make and the rest left in the project, and lists its files.
    pub fn read_project(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let same = root.clone();
        self.ask(
            cx,
            move || {
                let setup = ProjectSetup::load(&root);
                let index = FileIndex::scan(&root, &setup.excluded());
                let sum = kernel::overview::read(&root, index.files());
                (setup, Arc::new(index), Arc::new(sum), kernel::git::glance(&root))
            },
            move |k, (setup, index, sum, glance), cx| {
                if let Some(g) = glance {
                    k.glances.insert(same.clone(), g);
                }
                let Some(p) = k.project.as_mut().filter(|p| p.root == same) else { return };
                let first = p.setup.is_none();
                let (tasks, notes) = (setup.tasks.len(), setup.notes.clone());
                p.setup = Some(setup);
                p.index = Some(index);
                p.overview = Some(sum);
                if first {
                    k.say(format!("Found {tasks} {} in this project's own files.", if tasks == 1 { "task" } else { "tasks" }), true);
                    for n in notes {
                        k.say(n, true);
                    }
                }
                k.find_trials(cx);
                k.read_known(cx);
                if first {
                    k.read_size(cx);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_page_has_only_commands_that_work_there() {
        let at = |project, fault| COMMANDS.iter().map(|c| c.0).filter(|id| offered(id, project, fault)).collect::<Vec<_>>();
        assert_eq!(at(false, false), ["folder.open", "folder.recent", "file.crash", "view.serial", "view.text-larger", "view.text-smaller", "view.text-normal", "view.theme", "app.settings", "app.quit", "help.about"]);
        assert_eq!(at(false, true).len(), at(false, false).len() + 3);
        assert_eq!(at(true, false).len(), COMMANDS.len());
        // Every one of them is run before the line that stops without a project.
        let run = include_str!("state.rs");
        let stop = run.find("_ if self.project.is_none() => {}").unwrap();
        let begin = run.find("pub fn run_command").unwrap();
        for id in WITHOUT_PROJECT.iter().chain(REPORTS) {
            assert!(run[begin..stop].contains(&format!("\"{id}\" => ")), "{id} does nothing without a project");
        }
    }

    #[test]
    fn a_tick_is_about_its_file_or_its_folder() {
        assert!(in_tick("a.c", "a.c") && in_tick("src/new/x.c", "src/new/"));
        assert!(!in_tick("a.c", "b.c") && !in_tick("src/newer.c", "src/new/") && !in_tick("a.cpp", "a.c") && !in_tick("src/a.c", "a.c"));
    }

    #[test]
    fn the_menus_have_the_same_places_as_in_the_other_apps() {
        let m = quarter_kit::menu::menus(COMMANDS.iter().map(|(id, title)| (*id, *title, String::new())));
        let last = m.last().unwrap();
        assert_eq!((last.title, last.parts[0][0].title.as_str()), ("Help", "About Kernel"));
        let file = &m[0];
        let saves: Vec<&str> = file.parts.iter().find(|p| p.iter().any(|i| i.id == "file.save")).unwrap().iter().map(|i| i.title.as_str()).collect();
        assert_eq!((file.title, &saves[..]), ("File", &["Save", "Save all", "Save report…", "Export to Excel…"][..]));
        assert!(file.parts[0].iter().take(3).map(|i| i.title.as_str()).eq(["Open folder…", "Open recent…", "Analyze a hard fault…"]));
    }
}

/// How the bytes of a file spell its letters. A file is saved back the way it came.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    /// Windows-1252, which most older Latin-1 files are.
    Windows1252,
    Utf16Le,
    Utf16Be,
}

impl Encoding {
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Windows1252 => "Windows-1252",
            Encoding::Utf16Le | Encoding::Utf16Be => "UTF-16",
        }
    }
}

/// The start of the notice that unsaved text came back with its file.
const BACK: &str = "What you had not saved in ";

/// Whether a file is what was ticked in the list of changes, or lies in the folder that was. Git names a new folder with a
/// slash at its end.
fn in_tick(file: &str, ticked: &str) -> bool {
    let t = ticked.trim_end_matches('/');
    file.strip_prefix(t).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The names of files that were left as they are on disk, and what to do. None when there are none.
pub fn held_words(files: &[String]) -> Option<(String, String)> {
    let how = match files {
        [] => return None,
        [_] => "Another program changed or deleted it since you opened it. Go to it and press Save to write your text over that, or close its tab without saving.",
        _ => "Other programs changed or deleted them since you opened them. Go to each and press Save to write your text over that, or close its tab without saving.",
    };
    Some((files.join(", "), how.into()))
}

/// The text of a file, and how it was spelled. One that is not UTF-8, such as an older vendor header with a degree sign
/// in Latin-1, still opens: UTF-16 by its mark, anything else as Windows-1252 read byte for byte.
pub fn decoded(bytes: &[u8]) -> (String, Encoding) {
    match std::str::from_utf8(bytes) {
        Ok(t) => (t.to_string(), Encoding::Utf8),
        Err(_) => match kernel::project::utf16(bytes) {
            Some((t, low_first)) => (t, if low_first { Encoding::Utf16Le } else { Encoding::Utf16Be }),
            None => (bytes.iter().map(|&b| windows_1252(b)).collect(), Encoding::Windows1252),
        },
    }
}

const HIGH: [char; 32] = ['€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ'];

fn windows_1252(b: u8) -> char {
    if (0x80..0xa0).contains(&b) { HIGH[(b - 0x80) as usize] } else { b as char }
}

/// The bytes a text is saved as, in the spelling its file came in. A letter that spelling has no byte for is the error:
/// nothing is written then, rather than a "?" in its place.
pub fn file_bytes(text: &str, encoding: Encoding) -> Result<Vec<u8>, char> {
    match encoding {
        Encoding::Utf8 => Ok(text.as_bytes().to_vec()),
        Encoding::Windows1252 => text
            .chars()
            .map(|c| match c as u32 {
                n @ (0..0x80 | 0xa0..0x100) => Ok(n as u8),
                _ => HIGH.iter().position(|h| *h == c).map(|i| 0x80 + i as u8).ok_or(c),
            })
            .collect(),
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let le = encoding == Encoding::Utf16Le;
            let mut out = if le { vec![0xff, 0xfe] } else { vec![0xfe, 0xff] };
            for u in text.encode_utf16() {
                out.extend(if le { u.to_le_bytes() } else { u.to_be_bytes() });
            }
            Ok(out)
        }
    }
}

#[cfg(test)]
mod decoded_tests {
    use super::{Encoding, decoded, file_bytes};

    /// B4: one Latin-1 degree sign in a comment of a C header. The file opens with the sign in place.
    #[test]
    fn a_file_that_is_not_utf8_still_opens() {
        assert_eq!(decoded(b"int a; // ok\n"), ("int a; // ok\n".to_string(), Encoding::Utf8));
        assert_eq!(decoded(b"#define T_MAX 85 /* \xb0C */\n"), ("#define T_MAX 85 /* \u{b0}C */\n".to_string(), Encoding::Windows1252));
        assert_eq!(decoded(b"\x93q\x94"), ("\u{201c}q\u{201d}".to_string(), Encoding::Windows1252));
        assert_eq!(decoded(&[0xff, 0xfe, b'h', 0, b'i', 0]), ("hi".to_string(), Encoding::Utf16Le));
    }

    /// B4 step 2: an edited file is written back in its own spelling, byte for byte where nothing changed, and a letter
    /// that spelling cannot hold is refused instead of written wrong.
    #[test]
    fn a_file_is_saved_back_in_its_own_spelling() {
        // The last one has the mark of UTF-16 and is cut in the middle of a letter: no byte of it may go.
        for bytes in [&b"/* 85 \xb0C, \x80 5, \x93q\x94 */\n"[..], &[0xff, 0xfe, b'h', 0, 0xb0, 0], &[0xfe, 0xff, 0, b'h', 0, 0xb0], &[0xff, 0xfe, b'h', b'i', b'!']] {
            let (text, how) = decoded(bytes);
            assert_eq!(file_bytes(&text, how).as_deref(), Ok(bytes), "{how:?}");
        }
        let (text, how) = decoded(b"\xb0C\n");
        assert_eq!(file_bytes(&format!("{text}// more\n"), how), Ok(b"\xb0C\n// more\n".to_vec()));
        assert_eq!(file_bytes("\u{3bc}s", Encoding::Windows1252), Err('\u{3bc}'));
    }
}

/// Where a second agent's copy goes: beside the project, `NAME-agent-2`, `-3` and on, with a branch of the same name.
/// None when the folder has no parent or 2 to 99 are all taken.
pub fn beside_place(root: &Path, taken: impl Fn(&Path) -> bool) -> Option<(PathBuf, String)> {
    let parent = root.parent()?;
    let name = root.file_name()?.to_string_lossy().into_owned();
    (2..100).map(|n| (parent.join(format!("{name}-agent-{n}")), format!("agent-{n}"))).find(|(p, _)| !taken(p))
}

#[cfg(test)]
mod trust_doors {
    /// Every door that runs what a project brings checks trust first (docs/kernel-trust.md). A door added later without
    /// the check fails here: add it to the list with its check.
    #[test]
    fn every_door_that_runs_project_code_waits_for_trust() {
        let files = [
            ("workspace.rs", include_str!("workspace.rs")),
            ("debugging.rs", include_str!("debugging.rs")),
            ("debugging/chip.rs", include_str!("debugging/chip.rs")),
            ("servers.rs", include_str!("servers.rs")),
            ("panels.rs", include_str!("panels.rs")),
            ("welcome.rs", include_str!("welcome.rs")),
            ("mend.rs", include_str!("mend.rs")),
            ("trials.rs", include_str!("trials.rs")),
            ("flash.rs", include_str!("flash.rs")),
            ("cwork.rs", include_str!("cwork.rs")),
            ("emulator.rs", include_str!("emulator.rs")),
        ];
        let doors = [
            ("workspace.rs", "fn run_agent("),
            ("workspace.rs", "pub fn run_task("),
            ("workspace.rs", "pub fn run_line("),
            ("workspace.rs", "pub fn agent_beside("),
            ("debugging.rs", "fn start_debug("),
            ("debugging/chip.rs", "fn start_probe("),
            ("servers.rs", "pub fn serve("),
            ("panels.rs", "pub fn read_online("),
            ("welcome.rs", "pub fn read_pr("),
            ("mend.rs", "pub fn format_editor("),
            ("trials.rs", "pub fn run_trials("),
            ("flash.rs", "pub fn upload_and_watch("),
            ("emulator.rs", "pub fn run_emulator("),
            ("cwork.rs", "pub fn build_c("),
            ("cwork.rs", "pub fn build_steps("),
            ("cwork.rs", "pub fn check_memory("),
        ];
        for (file, door) in doors {
            let src = files.iter().find(|f| f.0 == file).unwrap().1;
            let body = src.split(door).nth(1).unwrap_or_else(|| panic!("{door} is not in {file}")).split("\n    pub fn ").next().unwrap().split("\n    fn ").next().unwrap();
            assert!(body.contains("ask_trust()") || body.contains("trust::allowed(") || body.contains("trust::check("), "{file} {door} runs project code without asking for trust");
        }
        let git = include_str!("../../kernel/src/git.rs");
        for door in ["fn work(", "fn work_with("] {
            let body = git.split(door).nth(1).unwrap().split("\n}").next().unwrap();
            assert!(body.contains("trust::check("), "kernel git {door} runs hooks without asking for trust");
        }
    }
}

#[cfg(all(test, unix))]
mod button_trust_tests {
    use crate::filejobs::hands::*;
    use gpui::TestAppContext;

    /// A folder that came from somewhere can bring a Git hook and a compose file. In a folder nobody trusted, Pull, Push,
    /// Fetch and Start all say so and start nothing: no terminal opens.
    #[gpui::test]
    fn in_a_folder_nobody_trusted_pull_push_fetch_and_start_all_start_nothing(cx: &mut TestAppContext) {
        let dir = repo("buttons-untrusted");
        std::fs::write(dir.join("compose.yaml"), "services:\n  x:\n    image: busybox\n").unwrap();
        let (k, cx) = open_untrusted(cx, &dir);
        let terms = |k: &gpui::Entity<crate::state::Kernel>, cx: &mut gpui::VisualTestContext| k.read_with(cx, |k, _| k.project.as_ref().map(|p| p.terms.len()));
        let before = terms(&k, cx);
        let asked = |k: &gpui::Entity<crate::state::Kernel>, cx: &mut gpui::VisualTestContext| {
            let said = k.update(cx, |k, _| k.notice.take().map(|n| n.text));
            said.as_deref() == Some(kernel::trust::ASK)
        };
        click(cx, "view.git");
        // Opening the folder has already said it once; only what a button says counts.
        k.update(cx, |k, _| k.notice = None);
        for button in ["git-pull", "git-push", "git-fetch"] {
            click(cx, button);
            assert_eq!(terms(&k, cx), before, "{button} started a terminal in a folder nobody trusted");
            assert!(asked(&k, cx), "{button} did not ask for trust");
        }
        // Start all shows only where Docker answers, so the test says that it did.
        k.update(cx, |k, cx| {
            k.project.as_mut().expect("a project is open").around.containers = Some(Ok(vec![]));
            k.below = Some(crate::workspace::Below::Services);
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "compose-up");
        assert_eq!(terms(&k, cx), before, "Start all started a terminal in a folder nobody trusted");
        assert!(asked(&k, cx), "Start all did not ask for trust");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(test)]
mod beside_tests {
    use super::*;

    #[test]
    fn a_second_agent_gets_the_first_free_copy_beside_the_project() {
        let root = Path::new("/work/drone-fc");
        let (p, b) = beside_place(root, |_| false).unwrap();
        assert_eq!(p, Path::new("/work/drone-fc-agent-2"));
        assert_eq!(b, "agent-2");
        let (p, b) = beside_place(root, |p| p.ends_with("drone-fc-agent-2") || p.ends_with("drone-fc-agent-3")).unwrap();
        assert_eq!(p, Path::new("/work/drone-fc-agent-4"));
        assert_eq!(b, "agent-4");
        assert!(beside_place(root, |_| true).is_none());
        assert!(beside_place(Path::new("/"), |_| false).is_none());
    }
}

#[cfg(test)]
mod close_terminal_tests {
    use super::Below;
    use crate::filejobs::hands::*;

    #[gpui::test]
    fn closing_a_tab_leaves_the_panel_that_is_in_front(cx: &mut gpui::TestAppContext) {
        let dir = project("close-term");
        let (k, cx) = open(cx, &dir);
        k.update_in(cx, |k, w, cx| {
            k.new_terminal(w, cx);
            k.new_terminal(w, cx);
            k.below = Some(Below::Problems);
            k.close_terminal(0, w, cx);
            assert_eq!(k.below, Some(Below::Problems));
            k.new_terminal(w, cx);
            k.close_terminal(0, w, cx);
            assert_eq!(k.below, Some(Below::Term(0)), "the terminal in front stays in front");
        });
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

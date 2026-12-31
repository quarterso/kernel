//! The panels around the code that show what is going on: Git, hosting, the outline, earlier agent sessions,
//! history, containers, and the tools on this computer. Reading happens off the main thread.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{AnyElement, Context, Div, FontWeight, Role, SharedString, Stateful, Window, canvas, div, fill, point, prelude::*, px, size, uniform_list};
use kernel::git::{self, Changed, Commit, Mark};
use kernel::hosting::{self, Act, Group, Host, Item, Online, State};
use kernel::agents::{AGENTS, Agent};
use kernel::get::System;
use kernel::{claude, containers, tools};
use quarter_code::syntax::SymbolKind;
use quarter_kit::FollowsFocus;
use quarter_kit::{Kind, button, c, file_icon, icon, icon_button, small_title};
use quarter_shell::theme::Theme;

use quarter_kit::input::{Input, InputEvent};
use crate::state::{Kernel, Project, Tab};
use crate::when;

/// What is known of a project beside its files. Everything is optional: a folder may have none of it.
#[derive(Default)]
pub struct Around {
    pub git: Option<git::Status>,
    /// Why Git's status could not be read, when the folder has a repository.
    pub git_error: Option<String>,
    /// A commit is being made: a second press waits for it.
    pub committing: bool,
    /// Pull requests and checks are not asked for in a folder that nobody trusted.
    pub online_waits: bool,
    pub commits: Arc<Vec<Commit>>,
    pub host: Option<Host>,
    pub online: Option<Online>,
    /// The person's open work in Jira. `None` when its program is not here, or has not answered yet.
    pub jira: Option<Result<Vec<quarter_work::Task>, quarter_work::Trouble>>,
    pub past: Vec<claude::Past>,
    pub containers: Option<Result<Vec<containers::Container>, String>>,
    pub branches: Vec<String>,
    pub message: Option<gpui::Entity<Input>>,
    /// Changes when something outside touched the repository.
    pub stamp: Vec<Option<std::time::SystemTime>>,
}

impl Around {
    pub fn mark(&self, path: &str) -> Option<&Changed> {
        let files = &self.git.as_ref()?.files;
        files.binary_search_by(|f| f.path.as_str().cmp(path)).ok().map(|i| &files[i])
    }

    /// Does anything in this folder differ from the last commit?
    pub fn touched(&self, dir: &str) -> bool {
        let Some(g) = &self.git else { return false };
        let at = g.files.partition_point(|f| f.path.as_str() < dir);
        g.files[at..].iter().take_while(|f| f.path.starts_with(dir)).any(|f| f.path[dir.len()..].starts_with('/'))
    }
}

pub fn mark_icon(m: Mark) -> &'static str {
    match m {
        Mark::Modified => "dot",
        Mark::Added | Mark::Untracked => "plus",
        Mark::Deleted => "minus",
        Mark::Renamed => "arrow-right",
        Mark::Conflict => "alert",
    }
}

pub fn mark_color(t: &Theme, m: Mark) -> &'static str {
    match m {
        Mark::Modified | Mark::Renamed => t.changed_ink,
        Mark::Added | Mark::Untracked => t.added_ink,
        Mark::Deleted | Mark::Conflict => t.removed_ink,
    }
}

fn state_color(t: &Theme, s: State) -> &'static str {
    match s {
        State::Good => t.added_edge,
        State::Bad => t.removed_edge,
        State::Running => t.action,
        State::Plain => t.ink_3,
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Things worth asking an agent, about what is open now. The words go to Claude Code as they are shown.
fn prompts(file: Option<&str>, problems: usize, changed: usize) -> Vec<(&'static str, String, String)> {
    let mut v = vec![];
    if problems > 0 {
        let n = if problems == 1 { "problem" } else { "problems" };
        v.push(("circle-x", format!("Fix the {problems} {n}"), "Build this project, then fix the errors and warnings it reports. Change as little as you can.".to_string()));
    }
    if changed > 0 {
        v.push(("eye", format!("Review my {changed} changed {}", if changed == 1 { "file" } else { "files" }), "Review my uncommitted changes. List real problems first, with file and line. Do not edit anything.".to_string()));
    }
    if let Some(f) = file {
        v.push(("book-open", format!("Explain {f}"), format!("Explain {f}: what it is for, how it works, and what to watch out for. Do not edit anything.")));
        v.push(("flask-conical", format!("Write tests for {f}"), format!("Write tests for {f} in the way this project already tests. Run them.")));
    } else {
        v.push(("book-open", "Show me around this project".into(), "Give me a short tour of this project: what it does, the main files, how to build and test it. Do not edit anything.".into()));
    }
    v
}

/// The files of the next commit whose text in the editor is not saved: the commit would hold them as they were before.
fn unsaved_in(staged: &[&str], typed: Vec<String>) -> Vec<String> {
    typed.into_iter().filter(|t| staged.contains(&t.as_str())).collect()
}

impl Kernel {
    // ---------- reading

    /// Reads Git again when its own files say something happened, or when `force` is set.
    pub fn read_git(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        let Some(dir) = kernel::project::git_dir(&p.root) else { return };
        let stamp: Vec<_> = ["index", "HEAD", "refs/heads", "refs/remotes", "packed-refs", "FETCH_HEAD"].iter().map(|f| std::fs::metadata(dir.join(f)).and_then(|m| m.modified()).ok()).collect();
        let history = p.around.stamp != stamp;
        if !force && !history {
            return;
        }
        p.around.stamp = stamp;
        let (root, same) = (p.root.clone(), p.root.clone());
        let work = move || {
            let more = history.then(|| (git::log(&root, 400).unwrap_or_default(), git::branches(&root).unwrap_or_default(), git::remote(&root)));
            (git::status(&root), more)
        };
        self.ask(cx, work, move |k, (status, more), cx| {
            let Some(p) = k.project.as_mut().filter(|p| p.root == same) else { return };
            (p.around.git, p.around.git_error) = match status {
                Ok(s) => (Some(s), None),
                Err(e) => (None, Some(e)),
            };
            let no_checkpoints = p.raw.as_ref().is_none_or(|r| r.sessions.is_empty());
            if let Some(b) = &p.around.git {
                p.branch = Some(b.branch.clone());
            }
            if let Some((commits, branches, remote)) = more {
                p.around.commits = Arc::new(commits);
                p.around.branches = branches;
                let host = remote.as_deref().and_then(hosting::host_of);
                if p.around.host != host || p.around.online.is_none() {
                    p.around.host = host;
                    k.read_online(cx);
                }
            }
            if no_checkpoints {
                k.review_whole(cx);
            }
        });
    }

    pub fn read_online(&mut self, cx: &mut Context<Self>) {
        let Some((root, host)) = self.project.as_ref().and_then(|p| Some((p.root.clone(), p.around.host?))) else { return };
        // gh and glab use the person's sign-in at a remote the folder names (A35): not before the folder is trusted.
        let waits = !kernel::trust::allowed(&root);
        if let Some(p) = &mut self.project {
            p.around.online_waits = waits;
        }
        if waits {
            return;
        }
        let same = root.clone();
        self.ask(cx, move || hosting::read(&root, host), move |k, o, _| {
            if let Some(p) = k.project.as_mut().filter(|p| p.root == same) {
                p.around.online = Some(o);
            }
        });
    }

    pub fn read_jira(&mut self, cx: &mut Context<Self>) {
        let Some(same) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        self.ask(cx, || tools::which(quarter_work::JIRA).map(|_| quarter_work::jira()), move |k, out, _| {
            if let Some(p) = k.project.as_mut().filter(|p| p.root == same) {
                p.around.jira = out;
            }
        });
    }

    fn jira_rows(&self, p: &Project, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = &self.theme;
        let Some(answer) = &p.around.jira else { return vec![] };
        let mut out = vec![section(t, "Jira", answer.as_ref().map_or(0, Vec::len)).into_any_element()];
        match answer {
            Err(quarter_work::Trouble::SignIn) => out.push(div().px_1().child(button(t, "jira-in", "Sign in to Jira", Some("link"), Kind::Quiet, cx.listener(|k, _, w, cx| k.run_line("Sign in to Jira", quarter_work::JIRA_SIGN_IN, w, cx)))).into_any_element()),
            Err(quarter_work::Trouble::Other(e)) => out.push(div().px_1().text_size(px(12.)).text_color(c(t.ink_3)).child(e.clone()).into_any_element()),
            Ok(tasks) if tasks.is_empty() => out.push(div().px_1().text_color(c(t.ink_3)).child("No open work is yours.").into_any_element()),
            Ok(tasks) => out.extend(tasks.iter().enumerate().map(|(i, x)| {
                let state = if x.stage == quarter_work::Stage::Doing { State::Running } else { State::Plain };
                let row = Item { title: x.title.clone(), detail: format!("{} {}", x.key, x.status), url: x.url.clone().unwrap_or_default(), state, id: i as u64 + 1, ..Item::default() };
                let acts = vec![("git-branch", "Start a branch for it", Act::Line(x.branch_line())), ("sparkles", "Start on it with the agent", Act::Ask(x.order()))];
                self.online_row("Jira", i, &row, acts, cx).into_any_element()
            })),
        }
        out
    }

    /// Earlier agent sessions and containers: cheap to read, and worth a fresh look when the window comes back.
    pub fn read_around(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let same = root.clone();
        let work = move || {
            let past = home().map(|h| claude::sessions(&h, &root, 12)).unwrap_or_default();
            let docker = tools::which("docker").map(|_| containers::list(&root));
            (past, docker)
        };
        self.ask(cx, work, move |k, (past, docker), _| {
            if let Some(p) = k.project.as_mut().filter(|p| p.root == same) {
                p.around.past = past;
                p.around.containers = docker;
            }
        });
    }

    /// The facts shown beside each recent project.
    pub fn look_at_recent(&mut self, cx: &mut Context<Self>) {
        let all = self.shown();
        self.ask(cx, move || all.into_iter().filter_map(|p| Some((p.clone(), git::glance(&p)?))).collect::<std::collections::HashMap<_, _>>(), |k, g, _| k.glances = g);
    }

    pub fn find_tools(&mut self, cx: &mut Context<Self>) {
        self.ask(
            cx,
            || std::thread::scope(|s| tools::TOOLS.iter().map(|t| s.spawn(move || tools::look(t))).collect::<Vec<_>>().into_iter().map(|h| h.join().ok().flatten()).collect::<Vec<_>>()),
            |k, found, _| k.tools = found,
        );
    }

    /// Who last changed each line of the file in front, for the end of the current line.
    pub fn read_blame(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor().cloned() else { return };
        let Some((root, rel)) = self.project.as_ref().and_then(|p| Some((p.root.clone(), p.relative(&e.read(cx).path)?))) else { return };
        let version = e.read(cx).buffer.version();
        self.ask(cx, move || git::blame(&root, &rel), move |_, out, cx| {
            e.update(cx, |e, cx| {
                if e.buffer.version() == version {
                    e.blame = out.unwrap_or_default();
                    cx.notify();
                }
            })
        });
    }

    // ---------- Git commands

    fn git_do(&mut self, what: &'static str, work: impl FnOnce(&std::path::Path) -> Result<String, String> + Send + 'static, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        self.ask(cx, move || work(&root), move |k, out, cx| {
            match out {
                Ok(t) if t.is_empty() => {}
                Ok(t) => k.say(t, true),
                Err(e) => k.tell(what, Some(e)),
            }
            k.refresh(cx);
            k.read_git(true, cx);
        });
    }

    pub fn toggle_staged(&mut self, path: String, staged: bool, cx: &mut Context<Self>) {
        // Git takes the file from the disk: what is typed and not saved would not be in it.
        if !staged {
            self.save_for_git(Some(&path), cx);
        }
        self.git_do("Git did not take that.", move |r| if staged { git::unstage(r, &[path]) } else { git::stage(r, &[path]) }.map(|()| String::new()), cx);
    }

    pub fn stage_all(&mut self, cx: &mut Context<Self>) {
        self.save_for_git(None, cx);
        // Git is asked now, as the list on the screen can be from before a file was saved elsewhere.
        self.git_do("Git did not take that.", |r| {
            let all: Vec<String> = git::status(r)?.files.into_iter().filter(|f| f.open.is_some()).map(|f| f.path).collect();
            if all.is_empty() { Ok(String::new()) } else { git::stage(r, &all).map(|()| String::new()) }
        }, cx);
    }

    pub fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.project.as_ref().and_then(|p| p.around.message.clone()) else { return };
        let text = m.read(cx).text().trim().to_string();
        let ready = self.project.as_ref().and_then(|p| p.around.git.as_ref()).is_some_and(|g| g.files.iter().any(|f| f.staged.is_some()));
        if self.project.as_ref().is_some_and(|p| p.around.committing) {
            return;
        }
        if text.is_empty() || !ready {
            self.tell(if ready { "Write what the commit is for first." } else { "Tick the files that belong in the commit first." }, None);
            return cx.notify();
        }
        let left_out = self.project.as_ref().map(|p| {
            let staged = p.around.git.iter().flat_map(|g| &g.files).filter(|f| f.staged.is_some()).map(|f| f.path.as_str()).collect::<Vec<_>>();
            let typed = p.tabs.iter().filter_map(|t| t.editor.as_ref()).filter(|e| e.read(cx).is_dirty()).filter_map(|e| p.relative(&e.read(cx).path)).collect::<Vec<_>>();
            unsaved_in(&staged, typed)
        }).unwrap_or_default();
        if !left_out.is_empty() && !self.sure.sure("commit without unsaved text") {
            self.tell(&format!("Not saved: {}. What you typed there would not be in the commit.", left_out.join(", ")), Some("Save and tick the file again, or press Commit again to commit without it.".into()));
            return cx.notify();
        }
        let clear = m.clone();
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        if let Some(p) = &mut self.project {
            p.around.committing = true;
        }
        let written = text.clone();
        self.ask(cx, move || git::commit(&root, &text), move |k, out, cx| {
            if let Some(p) = &mut k.project {
                p.around.committing = false;
            }
            match out {
                Ok(sha) => {
                    // What was typed while Git was at it is the next message, and stays.
                    if clear.read(cx).text().trim() == written {
                        clear.update(cx, |i, cx| i.set("", cx));
                    }
                    k.say(format!("Committed {sha}."), true);
                }
                Err(e) => k.tell("The commit was not made.", Some(e)),
            }
            k.refresh(cx);
            k.read_git(true, cx);
        });
    }

    pub fn open_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project.as_ref().is_some_and(|p| p.around.message.is_none()) {
            let input = cx.new(|cx| Input::new("What is this commit for?", self.theme.clone(), cx));
            cx.subscribe_in(&input, window, |k, _, e, window, cx| match e {
                InputEvent::Enter { .. } => k.commit(cx),
                InputEvent::Escape => k.focus_middle(window, cx),
                _ => {}
            })
            .detach();
            if let Some(p) = &mut self.project {
                p.around.message = Some(input);
            }
        }
        if self.project.as_ref().is_some_and(|p| p.around.jira.is_none()) {
            self.read_jira(cx);
        }
        // The list is read again when it comes in sight: a file may have changed with the window in front all the time.
        self.read_git(true, cx);
    }

    /// The Changes tab, with Git asked again.
    pub fn show_changes(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.project {
            p.tab = Tab::Changes;
        }
        self.read_git(true, cx);
        cx.notify();
    }

    // ---------- drawing

    pub fn git_panel(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let Some(g) = &p.around.git else {
            let said = match &p.around.git_error {
                Some(e) => format!("Git did not say how this folder stands: {e}"),
                None if kernel::project::git_dir(&p.root).is_some() => "Asking Git…".to_string(),
                None => "This folder has no Git repository.".to_string(),
            };
            return div().p_3().text_color(c(t.ink_3)).child(said).into_any_element();
        };
        let ready = g.files.iter().filter(|f| f.staged.is_some()).count();
        let mut rows: Vec<AnyElement> = vec![];
        for (i, f) in g.files.iter().take(400).enumerate() {
            let staged = f.staged.is_some() && f.open.is_none();
            let m = f.open.or(f.staged).unwrap_or(Mark::Modified);
            let (name, dir) = match f.path.trim_end_matches('/').rsplit_once('/') {
                Some((d, n)) => (n.to_string(), d.to_string()),
                None => (f.path.clone(), String::new()),
            };
            let (tick, open) = (f.path.clone(), p.root.join(&f.path));
            rows.push(
                quarter_kit::reach(t, div().id(("git", i))).role(Role::ListItem).aria_label(SharedString::from(f.path.clone())).flex().flex_none().items_center().gap_1p5().h(px(24.)).px_1().rounded_md().cursor_pointer().hover(|h| h.bg(c(t.surface_hover)))
                    .child(
                        quarter_kit::reach(t, div().id(("tick", i))).role(Role::CheckBox).aria_label("In the next commit").aria_selected(staged).flex().flex_none().items_center().justify_center().size(px(15.)).rounded(px(4.)).bg(c(t.line_strong)).when(f.staged.is_some(), |d| d.bg(c(t.action_soft))).when(staged, |d| d.bg(c(t.action)).child(icon("check", 11., c(t.ink_on_brand)))).when(f.staged.is_some() && !staged, |d| d.child(div().w(px(7.)).h(px(2.)).bg(c(t.action))))
                            .on_click(cx.listener(move |k, _, _, cx| {
                                cx.stop_propagation();
                                k.toggle_staged(tick.clone(), staged, cx);
                            })),
                    )
                    .child({
                        let (n, ink) = file_icon(t, &name);
                        icon(n, 14., ink)
                    })
                    .child(div().flex_none().max_w(px(130.)).truncate().text_color(c(mark_color(t, m))).child(name))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(11.)).text_color(c(t.ink_3)).child(dir))
                    .when(f.added > 0, |d| d.child(div().flex_none().text_size(px(11.)).font_family(t.font_mono).text_color(c(t.added_ink)).child(format!("+{}", f.added))))
                    .when(f.removed > 0, |d| d.child(div().flex_none().text_size(px(11.)).font_family(t.font_mono).text_color(c(t.removed_ink)).child(format!("-{}", f.removed))))
                    .child(icon(mark_icon(m), 13., c(mark_color(t, m))))
                    .on_click(cx.listener(move |k, _, w, cx| k.open_file(&open, w, cx)))
                    .into_any_element(),
            );
        }
        let sync = |id: &'static str, name: &'static str, tip: &'static str, n: u32, line: &'static str| {
            quarter_kit::reach(t, div().id(id)).debug_selector(move || id.into()).role(Role::Button).aria_label(tip).flex().items_center().gap_1().h(px(26.)).px_2().rounded_md().cursor_pointer().hover(|h| h.bg(c(t.surface_hover))).text_size(px(12.)).child(icon(name, 13., c(if n > 0 { t.action } else { t.ink_3 }))).child(if n > 0 { format!("{tip} {n}") } else { tip.to_string() })
                // Pushing and pulling run in a terminal: Git may ask for a password there.
                .on_click(cx.listener(move |k, _, w, cx| k.run_line(tip, line, w, cx)))
        };
        div()
            .id("git-panel")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll().follows_focus()
            .px_1p5()
            .pb_2()
            .child(
                div().flex().flex_none().items_center().justify_between().gap_2().px_2().pb_1p5()
                    .child(div().flex().min_w_0().items_center().gap_1().text_size(px(12.)).child(icon("git-branch", 13., c(t.ink_3))).child(div().truncate().child(g.branch.clone())))
                    .child(button(t, "git-new-branch", "New branch", Some("plus"), Kind::Quiet, cx.listener(|k, _, w, cx| k.ask_branch(w, cx))).debug_selector(|| "git-new-branch".into())),
            )
            .child(
                div().flex().flex_none().items_center().gap_1().px_1().pb_1p5()
                    .child(sync("git-pull", "download", "Pull", g.behind, "git pull --ff-only"))
                    .child(sync("git-push", "arrow-up-right", "Push", g.ahead, "git push"))
                    .child(sync("git-fetch", "refresh-cw", "Fetch", 0, "git fetch --all --prune")),
            )
            .when(!g.files.is_empty(), |d| {
                d.child(
                    div().flex().flex_col().flex_none().gap_1p5().mx_1().mb_1p5()
                        .children(p.around.message.clone().map(|m| div().flex().items_center().h(px(30.)).px_2().rounded_md().bg(crate::view::soft(t)).child(m)))
                        .child(
                            div().flex().gap_1()
                                .child(button(t, "git-commit", if ready > 0 { format!("Commit {ready}") } else { "Commit".into() }, Some("check"), if ready > 0 { Kind::Primary } else { Kind::Quiet }, cx.listener(|k, _, _, cx| k.commit(cx))))
                                .child(button(t, "git-all", "Tick all", None, Kind::Quiet, cx.listener(|k, _, _, cx| k.stage_all(cx)))),
                        ),
                )
            })
            .child(section(t, "Changes", g.files.len()))
            .when(g.files.is_empty(), |d| d.child(div().px_1().py_1().text_color(c(t.ink_3)).child("Nothing changed since the last commit.")))
            .children(rows)
            .when(g.files.len() > 400, |d| d.child(div().px_1().py_1().text_size(px(12.)).text_color(c(t.ink_3)).child(format!("And {} more. Tick all takes them too.", g.files.len() - 400))))
            .children(self.jira_rows(p, cx))
            .children(self.online_rows(p, cx))
            .into_any_element()
    }

    fn online_rows(&self, p: &Project, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = &self.theme;
        let Some(host) = p.around.host else { return vec![] };
        let (requests, program) = match host {
            Host::GitHub => ("Pull requests", "gh"),
            Host::GitLab => ("Merge requests", "glab"),
        };
        let mut out = vec![];
        let Some(o) = &p.around.online else {
            let said = if p.around.online_waits { format!("{requests} and checks show once you trust this folder.") } else { "Asking the server…".to_string() };
            return vec![div().px_1().pt_3().text_color(c(t.ink_3)).child(said).into_any_element()];
        };
        if host == Host::GitHub && p.branch.as_deref().is_some_and(|b| !matches!(b, "main" | "master")) {
            out.push(div().px_1().pt_2().child(button(t, "new-request", "Open a pull request…", Some("git-branch"), Kind::Quiet, cx.listener(|k, _, w, cx| k.run_line("Pull request", "gh pr create --web", w, cx)))).into_any_element());
        }
        for (title, group, items) in [(requests, Group::Requests, &o.requests), ("Checks", Group::Checks, &o.checks), ("Issues", Group::Issues, &o.issues)] {
            if items.is_empty() {
                continue;
            }
            out.push(section(t, title, items.len()).into_any_element());
            out.extend(items.iter().enumerate().map(|(i, x)| self.online_row(title, i, x, x.acts(host, group), cx).into_any_element()));
        }
        if let Some(n) = &o.note {
            let hint = if tools::which(program).is_none() { format!("Install {program} to see {} here.", requests.to_lowercase()) } else { n.clone() };
            out.push(div().px_1().pt_3().text_size(px(12.)).text_color(c(t.ink_3)).child(hint).into_any_element());
        }
        out
    }

    fn online_row(&self, group: &'static str, i: usize, x: &Item, acts: Vec<(&'static str, &'static str, Act)>, cx: &Context<Self>) -> Stateful<Div> {
        let t = &self.theme;
        let url = x.url.clone();
        quarter_kit::reach(t, div().id((group, i))).group("online").relative().role(Role::Link).aria_label(SharedString::from(x.title.clone())).flex().flex_none().items_center().gap_2().h(px(36.)).px_1().rounded_md().cursor_pointer().hover(|h| h.bg(c(t.surface_hover)))
            .child(div().flex_none().size(px(8.)).rounded_full().bg(c(state_color(t, x.state))))
            .child(div().flex().flex_col().flex_1().min_w_0().child(div().truncate().child(x.title.clone())).child(div().truncate().text_size(px(11.)).text_color(c(t.ink_3)).child(x.detail.clone())))
            .child(div().absolute().right_0().top(px(5.)).flex().flex_none().rounded_md().bg(c(t.surface_hover)).invisible().group_hover("online", |s| s.visible()).children(acts.into_iter().enumerate().map(|(n, (name, about, act))| {
                icon_button(t, SharedString::from(format!("{group} {i} {n}")), name, about, false, cx.listener(move |k, _, w, cx| {
                    cx.stop_propagation();
                    match &act {
                        Act::Line(l) => k.run_line(about, l, w, cx),
                        Act::Ask(words) => k.start_agent_with(words, w, cx),
                    }
                }))
            })))
            .on_click(cx.listener(move |_, _, _, cx| {
                if !url.is_empty() {
                    cx.open_url(&url);
                }
            }))
    }

    /// The functions and types of the file in front.
    pub fn outline(&self, cx: &Context<Self>) -> Option<Div> {
        let t = &self.theme;
        let e = self.editor()?.read(cx);
        let here = e.cursor().line;
        let at = e.symbols.iter().rposition(|s| s.line <= here && here <= s.end_line);
        Some(
            div().flex().flex_col().flex_none().h(px(self.sizes.outline))
                .child(div().flex().flex_none().items_center().h(px(30.)).px_3().child(small_title(t, format!("Outline ({})", e.symbols.len()))))
                .child(
                    div().id("outline").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().follows_focus().px_1p5().pb_1()
                        .when(e.symbols.is_empty(), |d| d.child(div().px_1p5().text_color(c(t.ink_3)).child("This file has no functions or types.")))
                        .children(e.symbols.iter().enumerate().take(600).map(|(i, s)| {
                            let (name, kind) = match s.kind {
                                SymbolKind::Function | SymbolKind::Method => ("parentheses", quarter_code::TokenKind::Function),
                                SymbolKind::Module => ("box", quarter_code::TokenKind::Keyword),
                                SymbolKind::Constant | SymbolKind::Variable => ("equal", quarter_code::TokenKind::Constant),
                                SymbolKind::Section => ("hash", quarter_code::TokenKind::Keyword),
                                SymbolKind::Macro => ("zap", quarter_code::TokenKind::Function),
                                _ => ("braces", quarter_code::TokenKind::Type),
                            };
                            let (line, ink, on) = (s.line, crate::editor::token_color(t, kind), at == Some(i));
                            quarter_kit::reach(t, div().id(("symbol", i))).role(Role::TreeItem).aria_label(SharedString::from(s.name.clone())).flex().flex_none().items_center().gap_1p5().h(px(22.)).pl(px(6. + 12. * s.depth as f32)).pr_1p5().rounded_md().cursor_pointer().when(on, |d| d.bg(c(t.surface_selected))).when(!on, |d| d.hover(|h| h.bg(c(t.surface_hover))))
                                .child(icon(name, 13., ink))
                                .child(div().flex_1().min_w_0().truncate().child(s.name.clone()))
                                .child(div().flex_none().text_size(px(11.)).text_color(c(t.ink_3)).child((line + 1).to_string()))
                                .on_click(cx.listener(move |k, _, w, cx| {
                                    if let Some(e) = k.editor().cloned() {
                                        k.leave(cx);
                                        e.update(cx, |e, cx| e.go_to(line, 0, cx));
                                        k.focus_middle(w, cx);
                                    }
                                }))
                        })),
                ),
        )
    }

    /// The agent panel before one runs: start it, start it on something useful, or go on with an earlier session.
    pub fn agent_home(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let file = match p.tab {
            // Only what is open as text: a picture needs no tests.
            Tab::File(i) => p.tabs.get(i).filter(|f| f.editor.is_some()).and_then(|f| p.relative(&f.path)),
            Tab::Changes | Tab::Overview | Tab::Pins => None,
        };
        let changed = p.around.git.as_ref().map(|g| g.files.len()).unwrap_or(0);
        let agent = self.agent(cx);
        let seen = |program: &str| tools::TOOLS.iter().position(|x| x.program == program).and_then(|i| self.tools.get(i)).cloned().flatten();
        let here = seen(agent.program);
        // Until the programs of this computer are looked for, nobody knows. Start waits, so it never runs into nothing.
        let looking = self.tools.is_empty();
        let missing = !looking && here.is_none();
        let get = missing.then(|| agent.get(System::here(), |p| tools::which(p).is_some())).flatten();
        // The others that are on this computer: one press changes to them.
        let others: Vec<&'static Agent> = AGENTS.iter().filter(|a| a.program != agent.program && seen(a.program).is_some()).collect();
        let row = |id: (&'static str, usize), name: &str, title: String, detail: String| {
            quarter_kit::reach(t, div().id(id)).role(Role::Button).aria_label(SharedString::from(title.clone())).flex().flex_none().items_center().gap_2().min_h(px(32.)).px_2().rounded_lg().cursor_pointer().hover(|h| h.bg(c(t.surface_hover)))
                .child(icon(name, 15., c(t.action)))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(div().flex_none().text_size(px(11.)).text_color(c(t.ink_3)).child(detail))
        };
        div()
            .id("agent-home")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll().follows_focus()
            .p_2()
            .child(
                div().flex().flex_none().items_center().gap_3().p_2p5().mb_1().rounded_xl().bg(c(t.surface_sunken))
                    .child(div().flex().flex_none().items_center().justify_center().size(px(38.)).rounded_lg().bg(c(t.action_soft)).child(icon("sparkles", 20., c(t.action))))
                    .child(
                        div().flex_1().min_w_0().child(div().font_weight(FontWeight::SEMIBOLD).child(agent.name)).child(div().truncate().text_size(px(12.)).text_color(c(t.ink_3)).child(match &here {
                            Some(f) => format!("Version {}, with your own login", f.version),
                            None if missing => "Not found on this computer".into(),
                            None if looking => format!("Looking for {} on this computer…", agent.name),
                            None => "With your own login and plan".into(),
                        })),
                    )
                    .children(get.map(|g| button(t, "agent-get", "Get it", Some("download"), Kind::Primary, cx.listener(move |k, _, w, cx| k.get_it(&g, w, cx)))))
                    .when(!missing && !looking, |d| d.child(button(t, "agent-start", "Start", Some("play"), Kind::Primary, cx.listener(|k, _, w, cx| k.start_agent(w, cx)))))
                    .when(!missing && !looking, |d| d.child(button(t, "agent-beside", "Another beside it", Some("copy"), Kind::Quiet, cx.listener(|k, _, _, cx| k.agent_beside(cx))))),
            )
            .when(!agent.note.is_empty(), |d| d.child(div().px_2().pb_1().text_size(px(12.)).text_color(c(t.ink_3)).child(agent.note)))
            .when(!others.is_empty(), |d| {
                d.child(section(t, "Or work with", 0)).children(others.into_iter().enumerate().map(|(i, a)| {
                    row(("other-agent", i), "bot", a.name.to_string(), String::new()).on_click(cx.listener(move |k, _, _, cx| {
                        if let Err(e) = quarter_kit::settings::set("agent.which", a.program.into(), cx) {
                            k.tell("The agent was not changed.", Some(e));
                        }
                        cx.notify();
                    }))
                }))
            })
            .child(section(t, "Start with", 0))
            .children(prompts(file.as_deref(), p.servers.count(quarter_lsp::Severity::Error) + p.servers.count(quarter_lsp::Severity::Warning), changed).into_iter().enumerate().map(|(i, (name, title, text))| {
                row(("prompt", i), name, title, String::new()).on_click(cx.listener(move |k, _, w, cx| k.start_agent_with(&text, w, cx)))
            }))
            .when(!p.connected && p.problem.is_none() && agent.program == "claude", |d| d.child(row(("connect", 0), "link", "Put every turn on the timeline".into(), "two hooks".into()).on_click(cx.listener(|k, _, _, cx| k.show_connect(cx)))))
            .when(!p.around.past.is_empty(), |d| {
                d.child(section(t, "Earlier sessions here", p.around.past.len())).children(p.around.past.iter().enumerate().map(|(i, s)| {
                    let path = s.path.clone();
                    row(("past", i), "message-square", s.title.clone(), when::ago_ms(s.last)).on_click(cx.listener(move |k, _, w, cx| k.open_talk(&path, None, w, cx)))
                }))
            })
            .into_any_element()
    }

    /// Every branch's commits, as a graph.
    pub fn history(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        if p.around.commits.is_empty() {
            return div().p_3().text_color(c(t.ink_3)).child("No commits yet.").into_any_element();
        }
        let lanes = p.around.commits.iter().take(400).map(|x| x.lane.max(x.through.iter().copied().max().unwrap_or(0))).max().unwrap_or(0).min(9) + 1;
        uniform_list(
            "history",
            p.around.commits.len(),
            cx.processor(move |k, range: std::ops::Range<usize>, _, _| {
                let t = k.theme.clone();
                let Some(p) = &k.project else { return vec![] };
                let all = p.around.commits.clone();
                range
                    .filter_map(|i| {
                        let x = all.get(i)?;
                        let (first, last) = (i == 0, x.parents.is_empty());
                        let from_above = !first && all[i - 1].through.contains(&x.lane) || (!first && all[i - 1].lane == x.lane && !all[i - 1].parents.is_empty());
                        let (lane, through) = (x.lane.min(9), x.through.clone());
                        let colors: Vec<_> = (0..quarter_kit::palette::SERIES.len()).map(quarter_kit::palette::series).collect();
                        let base = c(t.surface);
                        Some(
                            div().flex().w_full().items_center().gap_2().h(px(24.)).px_2().hover(|h| h.bg(c(t.surface_hover)))
                                .child(
                                    canvas(|_, _, _| (), move |b, (), w, _| {
                                        let x = |l: usize| b.left() + px(7. + 12. * l as f32);
                                        for l in through.iter().copied().filter(|l| *l < 10) {
                                            w.paint_quad(fill(gpui::Bounds::new(point(x(l) - px(0.75), b.top()), size(px(1.5), b.size.height)), colors[l % 6].opacity(0.7)));
                                        }
                                        let ink = colors[lane % 6];
                                        if from_above {
                                            w.paint_quad(fill(gpui::Bounds::new(point(x(lane) - px(0.75), b.top()), size(px(1.5), b.size.height / 2.)), ink.opacity(0.7)));
                                        }
                                        if !last {
                                            w.paint_quad(fill(gpui::Bounds::new(point(x(lane) - px(0.75), b.top() + b.size.height / 2.), size(px(1.5), b.size.height / 2.)), ink.opacity(0.7)));
                                        }
                                        let dot = gpui::Bounds::centered_at(point(x(lane), b.top() + b.size.height / 2.), size(px(9.), px(9.)));
                                        w.paint_quad(fill(dot, ink).corner_radii(px(4.5)).border_widths(px(2.)).border_color(base));
                                    })
                                    .flex_none()
                                    .w(px(14. + 12. * (lanes - 1) as f32))
                                    .h_full(),
                                )
                                .children(x.names.iter().take(2).map(|n| div().flex_none().max_w(px(110.)).truncate().px_1p5().rounded(px(4.)).bg(c(t.action_soft)).text_color(c(t.action_soft_ink)).text_size(px(11.)).child(n.clone())))
                                .child(div().flex_1().min_w(px(120.)).truncate().child(x.subject.clone()))
                                .child(div().flex_none().max_w(px(100.)).truncate().text_size(px(12.)).text_color(c(t.ink_2)).child(x.author.clone()))
                                .child(div().flex_none().w(px(106.)).text_right().text_size(px(12.)).text_color(c(t.ink_3)).child(when::label(&x.when)))
                                .child(div().flex_none().w(px(58.)).font_family(t.font_mono).text_size(px(11.)).text_color(c(t.ink_3)).child(x.sha.chars().take(7).collect::<String>())),
                        )
                    })
                    .collect()
            }),
        )
        .flex_1()
        .min_h_0()
        .into_any_element()
    }

    pub fn services(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let file = containers::compose_file(&p.root);
        let say = |text: String| div().p_3().text_color(c(t.ink_3)).child(text).into_any_element();
        let list = match &p.around.containers {
            None => return say("Containers show here once Docker is installed.".into()),
            Some(Err(e)) => return say(format!("Docker did not answer: {e}")),
            Some(Ok(l)) => l,
        };
        div()
            .id("services")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll().follows_focus()
            .p_1p5()
            .when_some(file, |d, f| {
                d.child(
                    div().flex().flex_none().items_center().gap_1p5().px_1().pb_1p5().child(div().text_color(c(t.ink_2)).child(f))
                        .child(button(t, "compose-up", "Start all", Some("play"), Kind::Quiet, cx.listener(|k, _, w, cx| k.run_line("Compose", "docker compose up", w, cx))).debug_selector(|| "compose-up".into()))
                        .child(button(t, "compose-down", "Stop all", Some("square"), Kind::Quiet, cx.listener(|k, _, w, cx| k.run_line("Compose", "docker compose down", w, cx)))),
                )
            })
            .when(list.is_empty(), |d| d.child(div().px_1().text_color(c(t.ink_3)).child("No containers on this computer.")))
            .children(list.iter().enumerate().map(|(i, x)| {
                // Docker's own names are letters, digits and a few signs, so nothing here can be read by a shell.
                let safe = x.name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
                let logs = format!("docker logs -f --tail 200 {}", x.name);
                div().id(("container", i)).flex().flex_none().items_center().gap_2().h(px(26.)).px_1().rounded_md().hover(|h| h.bg(c(t.surface_hover)))
                    .child(div().flex_none().size(px(8.)).rounded_full().bg(c(if x.running { t.added_edge } else { t.line_strong })))
                    .child(div().flex_none().w(px(170.)).truncate().when(x.ours, |d| d.font_weight(FontWeight::SEMIBOLD)).child(x.name.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_color(c(t.ink_3)).child(x.image.clone()))
                    .when(!x.ports.is_empty(), |d| d.child(div().flex_none().font_family(t.font_mono).text_size(px(11.)).text_color(c(t.action_soft_ink)).child(x.ports.clone())))
                    .child(div().flex_none().w(px(130.)).truncate().text_right().text_size(px(12.)).text_color(c(t.ink_3)).child(x.status.clone()))
                    .when(safe, |d| d.child(icon_button(t, ("logs", i), "file-text", "Logs", false, cx.listener(move |k, _, w, cx| k.run_line("Logs", &logs, w, cx)))))
            }))
            .into_any_element()
    }

    /// The path of the file in front, and the function the cursor is in.
    pub fn crumbs(&self, p: &Project, cx: &Context<Self>) -> Option<Div> {
        let t = &self.theme;
        let e = self.editor()?.read(cx);
        let rel = p.relative(&e.path)?;
        let here = e.cursor().line;
        let inside: Vec<String> = e.symbols.iter().filter(|s| s.line <= here && here <= s.end_line).map(|s| s.name.clone()).collect();
        let parts: Vec<String> = std::iter::once(p.name.clone()).chain(rel.split('/').map(String::from)).collect();
        let last = parts.len() - 1;
        let sep = || icon("chevron-right", 11., c(t.ink_3));
        let git = p.around.mark(&rel);
        Some(
            div().flex().flex_none().items_center().gap_1().h(px(26.)).px_3().text_size(px(12.)).text_color(c(t.ink_3)).overflow_hidden()
                .children(parts.into_iter().enumerate().map(|(i, x)| {
                    div().flex().flex_none().items_center().gap_1().when(i > 0, |d| d.child(sep())).when(i == last, |d| {
                        let (n, ink) = file_icon(t, &x);
                        d.child(icon(n, 13., ink)).text_color(c(t.ink))
                    }).child(x)
                }))
                .children(inside.into_iter().map(|s| div().flex().flex_none().items_center().gap_1().child(sep()).child(div().text_color(c(t.ink_2)).font_family(t.font_mono).child(s))))
                .child(div().flex_1())
                .children(git.map(|g| div().flex().flex_none().gap_1().font_family(t.font_mono).text_size(px(11.)).child(div().text_color(c(t.added_ink)).child(format!("+{}", g.added))).child(div().text_color(c(t.removed_ink)).child(format!("-{}", g.removed)))))
                .child(div().flex_none().child(format!("{} lines", e.buffer.line_count()))),
        )
    }

    /// What Kernel works with, and what of it is here.
    pub fn tool_list(&self) -> Vec<AnyElement> {
        let t = &self.theme;
        let mut out = vec![];
        for (kind, title) in tools::Kind::ALL {
            let of: Vec<_> = tools::TOOLS.iter().enumerate().filter(|(_, x)| x.kind == kind).collect();
            let here = of.iter().filter(|(i, _)| self.tools.get(*i).is_some_and(Option::is_some)).count();
            out.push(div().flex().flex_none().items_center().justify_between().pt_2p5().pb_0p5().px_1().child(small_title(t, title)).child(div().text_size(px(11.)).text_color(c(t.ink_3)).child(format!("{here} of {}", of.len()))).into_any_element());
            // Fifteen agents are known. Those that are not here would push all the rest off the page.
            let quiet = kind == tools::Kind::Agent;
            for (n, (i, x)) in of.into_iter().enumerate() {
                if quiet && n > 2 && !self.tools.get(i).is_some_and(Option::is_some) {
                    continue;
                }
                let found = self.tools.get(i).cloned().flatten();
                let on = found.is_some();
                out.push(
                    div().flex().flex_none().items_center().gap_2().h(px(34.)).px_1()
                        .child(icon(if on { "circle-check" } else { "minus" }, 15., c(if on { t.added_edge } else { t.line_strong })))
                        .child(div().flex().flex_col().flex_1().min_w_0().child(div().when(!on, |d| d.text_color(c(t.ink_3))).child(x.name)).child(div().truncate().text_size(px(11.)).text_color(c(t.ink_3)).child(x.does)))
                        .child(div().flex_none().font_family(t.font_mono).text_size(px(11.)).text_color(c(t.ink_3)).child(found.map(|f| f.version).unwrap_or_default()))
                        .into_any_element(),
                );
            }
        }
        out
    }
}

pub fn section(t: &Theme, title: &'static str, n: usize) -> Div {
    div().flex().flex_none().items_center().gap_1p5().px_1().pt_2p5().pb_1().child(small_title(t, title)).when(n > 0, |d| d.child(div().px_1p5().rounded_full().bg(c(t.surface_hover)).text_size(px(10.5)).text_color(c(t.ink_2)).child(n.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_touched_only_by_what_is_in_it() {
        let f = |p: &str| Changed { path: p.into(), staged: None, open: Some(Mark::Modified), added: 1, removed: 0, from: None };
        let a = Around { git: Some(git::Status { files: vec![f("src-old/a.c"), f("src/b.c"), f("srcs.txt")], ..Default::default() }), ..Default::default() };
        assert!(a.touched("src") && a.touched("src-old"));
        assert!(!a.touched("sr") && !a.touched("srcs") && !a.touched("tests"));
        assert!(a.mark("src/b.c").is_some() && a.mark("src").is_none());
    }

    #[test]
    fn the_offers_follow_what_is_going_on() {
        assert_eq!(prompts(None, 0, 0).len(), 1);
        let p = prompts(Some("src/a.c"), 1, 2);
        assert_eq!(p.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["Fix the 1 problem", "Review my 2 changed files", "Explain src/a.c", "Write tests for src/a.c"]);
    }
}

/// The Git panel in a folder nobody trusted: a press that would run the project's hooks asks first.
#[cfg(all(test, unix))]
mod hunt_window {
    use std::os::unix::fs::PermissionsExt;

    use gpui::TestAppContext;

    use crate::filejobs::hands::*;

    #[gpui::test]
    fn hunt_push_in_an_untrusted_folder_asks_and_runs_no_hook(cx: &mut TestAppContext) {
        let dir = repo("hunt-push");
        let far = dir.parent().unwrap().join("far.git");
        git(&dir, &["init", "-q", "--bare", far.to_str().unwrap()]);
        git(&dir, &["remote", "add", "origin", far.to_str().unwrap()]);
        git(&dir, &["push", "-q", "-u", "origin", "main"]);
        let mark = dir.parent().unwrap().join("hook.mark");
        let hook = dir.join(".git/hooks/pre-push");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", mark.display())).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (k, cx) = open_untrusted(cx, &dir);
        k.update_in(cx, |k, w, cx| k.run_command("view.git", w, cx));
        let mut shown = false;
        for _ in 0..300 {
            cx.run_until_parked();
            shown = drawn(cx, "git-push");
            if shown {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(shown, "the Git panel shows Push");
        for button in ["git-push", "git-pull", "git-fetch"] {
            k.update(cx, |k, _| k.notice = None);
            click(cx, button);
            let (terminals, said) = k.read_with(cx, |k, _| (k.project.as_ref().map_or(0, |p| p.terms.len()), k.notice.as_ref().map(|n| n.text.clone())));
            assert_eq!(terminals, 0, "{button} started a terminal in a folder nobody trusted");
            assert_eq!(said.as_deref(), Some(kernel::trust::ASK), "{button} did not ask");
        }
        assert!(!mark.exists(), "the hook of the folder ran");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

/// The Commit button with nothing to commit says why, on the screen and not only in the activity list.
#[cfg(test)]
mod commit_words_tests {
    use crate::filejobs::hands::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn commit_with_nothing_ticked_says_so(cx: &mut TestAppContext) {
        let dir = repo("commit-words");
        std::fs::write(dir.join("a.c"), "int b;\n").unwrap();
        let (k, cx) = open(cx, &dir);
        k.update_in(cx, |k, w, cx| {
            k.open_git(w, cx);
            k.notice = None;
            k.commit(cx);
        });
        cx.run_until_parked();
        let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone()));
        assert_eq!(said.as_deref(), Some("Tick the files that belong in the commit first."));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// a.c is typed in and not saved, and new.c came to be after the list was read. "Tick all" takes both as they are now. What is
    /// typed after that is not in the commit: the first press on Commit says so, and the second one means it.
    #[gpui::test]
    fn tick_all_takes_the_files_as_they_are_and_commit_names_the_text_it_leaves_out(cx: &mut TestAppContext) {
        let dir = repo("tick-now");
        for (k, v) in [("user.name", "T"), ("user.email", "t@e.com"), ("commit.gpgsign", "false")] {
            git(&dir, &["config", k, v]);
        }
        let (k, cx) = open(cx, &dir);
        let type_in = |k: &gpui::Entity<crate::state::Kernel>, cx: &mut gpui::VisualTestContext, text: &str| {
            let text = text.to_string();
            k.update(cx, |k, cx| {
                let e = k.editor().cloned().expect("a.c is open");
                let start = quarter_code::Pos { line: 0, col: 0 };
                e.update(cx, |e, cx| e.change(vec![(start..start, text)], cx));
            });
            cx.run_until_parked();
        };
        k.update_in(cx, |k, w, cx| {
            k.open_git(w, cx);
            k.open_file(&dir.join("a.c"), w, cx);
        });
        cx.run_until_parked();
        type_in(&k, cx, "// one\n");
        std::fs::write(dir.join("new.c"), "int n;\n").unwrap();
        k.update(cx, |k, cx| k.stage_all(cx));
        cx.run_until_parked();
        assert_eq!(git(&dir, &["show", ":a.c"]), "// one\nint a;", "the text that was typed is ticked");
        assert_eq!(git(&dir, &["show", ":new.c"]), "int n;", "the file that came after the list is ticked");

        type_in(&k, cx, "// two\n");
        k.update(cx, |k, cx| {
            let m = k.project.as_ref().and_then(|p| p.around.message.clone()).expect("the box for the message");
            m.update(cx, |m, cx| m.set("work", cx));
            k.commit(cx);
        });
        cx.run_until_parked();
        let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone())).unwrap_or_default();
        assert!(said.starts_with("Not saved: a.c."), "{said}");
        assert_eq!(git(&dir, &["log", "--format=%s"]), "first", "nothing was committed yet");
        k.update(cx, |k, cx| k.commit(cx));
        cx.run_until_parked();
        assert_eq!(git(&dir, &["log", "--format=%s"]), "work\nfirst");
        assert!(k.read_with(cx, |k, cx| k.editor().is_some_and(|e| e.read(cx).is_dirty())), "what was typed is still there");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// a.c has typed text, and another program saved it since. A tick on b.c says nothing about it. A tick on a.c says what Git
    /// takes, and not that something was started.
    #[gpui::test]
    fn a_tick_says_that_git_takes_the_version_on_disk(cx: &mut TestAppContext) {
        let dir = repo("tick-held");
        std::fs::write(dir.join("b.c"), "int b;\n").unwrap();
        let (k, cx) = open(cx, &dir);
        k.update_in(cx, |k, w, cx| k.open_file(&dir.join("a.c"), w, cx));
        cx.run_until_parked();
        k.update(cx, |k, cx| {
            let e = k.editor().cloned().expect("a.c is open");
            let start = quarter_code::Pos { line: 0, col: 0 };
            e.update(cx, |e, cx| e.change(vec![(start..start, "// mine\n".to_string())], cx));
        });
        cx.run_until_parked();
        std::fs::write(dir.join("a.c"), "int other;\n").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().append(true).open(dir.join("a.c")).unwrap().set_modified(later).unwrap();
        let said = |cx: &mut gpui::VisualTestContext| k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone())).unwrap_or_default();
        k.update(cx, |k, cx| k.toggle_staged("b.c".into(), false, cx));
        cx.run_until_parked();
        assert!(!said(cx).starts_with("Not saved:"), "{}", said(cx));
        k.update(cx, |k, cx| k.toggle_staged("a.c".into(), false, cx));
        cx.run_until_parked();
        assert_eq!(said(cx), "Not saved: a.c. Git takes the version on disk.");
        assert_eq!(git(&dir, &["show", ":a.c"]), "int other;");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn only_files_of_the_commit_are_named() {
        let of = |typed: &[&str]| super::unsaved_in(&["a.c", "src/b.c"], typed.iter().map(|s| s.to_string()).collect());
        assert_eq!(of(&["src/b.c", "notes.txt"]), ["src/b.c"]);
        assert!(of(&["b.c"]).is_empty() && of(&[]).is_empty());
    }
}

//! Make, rename and delete a file or folder from the file list. The rules (what is refused, never writing over a file)
//! are in `kernel::fileops`; this is the window around them: the question, the tabs that follow a rename, and the list.
//! A tab with work that is not saved stops a rename or a delete of its file: nothing typed is lost.
//! None of it runs a program of the project, so it asks no trust.

use std::path::{Path, PathBuf};

use gpui::{Context, Window, prelude::*};
use kernel::fileops::{self, Job};
use kernel::project;
use quarter_kit::input::{Input, InputEvent};

use crate::state::{Dialog, Kernel, Tab};

impl Kernel {
    /// Where a new file goes when no row was pressed: the folder of the open file, else the project's own.
    pub fn here_folder(&self) -> Option<PathBuf> {
        let p = self.project.as_ref()?;
        let open = match p.tab {
            Tab::File(i) => p.tabs.get(i).and_then(|t| t.path.parent().map(Path::to_path_buf)),
            _ => None,
        };
        Some(open.filter(|d| d.starts_with(&p.root) && d.is_dir()).unwrap_or_else(|| p.root.clone()))
    }

    /// Opens the question for a job: the four choices of a right-click, a name to write, or the words of a delete.
    pub fn ask_file_job(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.as_ref().is_some_and(|d| !matches!(d, Dialog::Files { .. })) {
            return;
        }
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let mut ask = String::new();
        let input = match &job {
            Job::Choose(_) => None,
            Job::PutBack(p) => {
                // Git runs while it writes the file, as it does for a branch: a folder that nobody trusted waits.
                if !p.starts_with(&root) || self.ask_trust() {
                    return cx.notify();
                }
                ask = format!("Put {} back as the last commit has it? What changed in it since is lost. Commit it or copy it first to keep it.", fileops::rel(&root, p));
                None
            }
            Job::Delete(p) => match fileops::delete_words(&root, p) {
                Ok(words) => {
                    ask = words;
                    None
                }
                Err(e) => {
                    self.tell(&e, None);
                    return cx.notify();
                }
            },
            Job::NewFile(_) | Job::NewFolder(_) | Job::Rename(_) | Job::Move(_) => {
                let (hint, start) = match &job {
                    Job::Rename(p) => ("New name", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                    Job::Move(p) => ("Folder to move it to, such as src/drivers", p.parent().map(|d| fileops::rel(&root, d)).filter(|r| !r.is_empty()).unwrap_or_else(|| ".".to_string())),
                    Job::NewFolder(_) => ("Folder name, such as drivers/uart", String::new()),
                    _ => ("File name, such as drivers/uart.c", String::new()),
                };
                let theme = self.theme.clone();
                let input = cx.new(|cx| {
                    let mut i = Input::new(hint, theme, cx);
                    i.set(&start, cx);
                    i
                });
                cx.subscribe_in(&input, window, |k, _, e, w, cx| match e {
                    InputEvent::Enter { .. } => k.file_job_now(w, cx),
                    InputEvent::Escape => k.dismiss(cx),
                    InputEvent::Changed => {
                        if let Some(Dialog::Files { said, .. }) = &mut k.dialog {
                            *said = None;
                        }
                        cx.notify();
                    }
                    _ => cx.notify(),
                })
                .detach();
                window.focus(&input.read(cx).focus.clone(), cx);
                Some(input)
            }
        };
        self.dialog = Some(Dialog::Files { job, input, ask, said: None });
        cx.notify();
    }

    /// The first open file under `path` that has work that is not saved, as the project names it.
    fn unsaved_under(&self, path: &Path, cx: &Context<Self>) -> Option<String> {
        let p = self.project.as_ref()?;
        p.tabs
            .iter()
            .find(|t| t.path.starts_with(path) && t.editor.as_ref().is_some_and(|e| e.read(cx).is_dirty()))
            .map(|t| p.relative(&t.path).unwrap_or_else(|| t.title.clone()))
    }

    /// The person pressed the button, or Enter: does the job. What is refused stays in the question, in words.
    pub fn file_job_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Files { job, input, .. }) = &self.dialog else { return };
        let (job, typed) = (job.clone(), input.as_ref().map(|i| i.read(cx).text().to_string()).unwrap_or_default());
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let refused = match &job {
            Job::Choose(_) => return,
            Job::NewFile(folder) => match fileops::make_file(&root, folder, &typed) {
                Ok(path) => {
                    self.made(&root, &path, true, window, cx);
                    None
                }
                Err(e) => Some(e),
            },
            Job::NewFolder(folder) => match fileops::make_folder(&root, folder, &typed) {
                Ok(path) => {
                    self.made(&root, &path, false, window, cx);
                    None
                }
                Err(e) => Some(e),
            },
            Job::Rename(from) => match self.unsaved_under(from, cx) {
                Some(f) => Some(format!("{f} has changes that are not saved, so nothing was renamed. Save it, or close its tab, then rename.")),
                None => match fileops::rename(&root, from, &typed) {
                    Ok(to) => {
                        self.renamed(&root, from, &to, "Renamed", window, cx);
                        None
                    }
                    Err(e) => Some(e),
                },
            },
            Job::Move(from) => match self.unsaved_under(from, cx) {
                Some(f) => Some(format!("{f} has changes that are not saved, so nothing was moved. Save it, or close its tab, then move it.")),
                None => match fileops::move_to(&root, from, &typed) {
                    Ok(to) => {
                        self.renamed(&root, from, &to, "Moved", window, cx);
                        None
                    }
                    Err(e) => Some(e),
                },
            },
            Job::Delete(path) => match self.unsaved_under(path, cx) {
                Some(f) => Some(format!("{f} has changes that are not saved, so nothing was deleted. Save it, or close its tab, then delete.")),
                None => match fileops::delete(&root, path) {
                    Ok(()) => {
                        self.deleted(&root, path, cx);
                        None
                    }
                    Err(e) => Some(e),
                },
            },
            Job::PutBack(path) => match self.unsaved_under(path, cx) {
                Some(f) => Some(format!("{f} has changes that are not saved, so nothing was put back. Save it, or close its tab, then put it back.")),
                None => {
                    let rel = fileops::rel(&root, path);
                    self.ask(cx, move || kernel::git::put_back(&root, std::slice::from_ref(&rel)).map(|()| rel), |k, out, cx| match out {
                        Ok(rel) => {
                            k.dialog = None;
                            k.note(format!("Put {rel} back as the last commit has it."), None, true, None);
                            k.refresh(cx);
                            k.read_git(true, cx);
                        }
                        Err(e) => match &mut k.dialog {
                            Some(Dialog::Files { said, .. }) => *said = Some(format!("Nothing was put back: {e}")),
                            _ => k.tell("Nothing was put back.", Some(e)),
                        },
                    });
                    None
                }
            },
        };
        if let Some(why) = refused {
            if let Some(Dialog::Files { said, .. }) = &mut self.dialog {
                *said = Some(why);
            }
        }
        cx.notify();
    }

    /// The list shows `path`: the folders above it are open, and the rows are read again.
    fn show_in_tree(&mut self, path: &Path) {
        let Some(p) = &mut self.project else { return };
        for a in path.ancestors().skip(1) {
            if a == p.root || !a.starts_with(&p.root) {
                break;
            }
            p.expanded.insert(a.to_path_buf());
        }
        p.tree = project::tree_rows(&p.root, &p.expanded);
    }

    fn made(&mut self, root: &Path, path: &Path, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self.show_in_tree(path);
        if open {
            self.open_file(path, window, cx);
        }
        self.note(format!("Made {}.", fileops::rel(root, path)), None, true, None);
        cx.notify();
    }

    fn renamed(&mut self, root: &Path, from: &Path, to: &Path, verb: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        let new_of = |old: &Path| if old == from { to.to_path_buf() } else { to.join(old.strip_prefix(from).unwrap_or(Path::new(""))) };
        let Some(p) = &self.project else { return };
        let before = p.tab;
        let active = match p.tab {
            Tab::File(i) => p.tabs.get(i).map(|t| t.path.clone()),
            _ => None,
        };
        let moved: Vec<(usize, PathBuf)> = p.tabs.iter().enumerate().filter(|(_, t)| t.path.starts_with(from)).map(|(i, t)| (i, t.path.clone())).collect();
        // Their work is saved (that was asked first), so a tab is closed and opened again under its new name.
        for (i, _) in moved.iter().rev() {
            self.drop_tab(*i, cx);
        }
        if let Some(p) = &mut self.project {
            p.expanded = p.expanded.iter().map(|d| if d.starts_with(from) { new_of(d) } else { d.clone() }).collect();
        }
        for (_, old) in &moved {
            self.open_file(&new_of(old), window, cx);
        }
        self.show_in_tree(to);
        if let Some(p) = &mut self.project {
            let keep = active.map(|a| if a.starts_with(from) { new_of(&a) } else { a });
            p.tab = match keep.and_then(|k| p.tabs.iter().position(|t| t.path == k)) {
                Some(i) => Tab::File(i),
                None => match before {
                    Tab::File(_) => p.tab,
                    other => other,
                },
            };
        }
        self.keep_tabs(cx);
        self.note(format!("{verb} {} to {}.", fileops::rel(root, from), fileops::rel(root, to)), None, true, None);
        cx.notify();
    }

    fn deleted(&mut self, root: &Path, path: &Path, cx: &mut Context<Self>) {
        self.dialog = None;
        let gone: Vec<usize> = self.project.iter().flat_map(|p| p.tabs.iter().enumerate().filter(|(_, t)| t.path.starts_with(path)).map(|(i, _)| i)).collect();
        for i in gone.iter().rev() {
            self.drop_tab(*i, cx);
        }
        if let Some(p) = &mut self.project {
            p.expanded.retain(|d| !d.starts_with(path));
            p.tree = project::tree_rows(&p.root, &p.expanded);
        }
        self.keep_tabs(cx);
        self.note(format!("Deleted {}.", fileops::rel(root, path)), None, true, None);
        cx.notify();
    }
}

impl Kernel {
    // ---------- a new branch, from the Git panel

    /// Opens the question for a new branch. Git may run the project's own hooks while it switches, so it waits for trust.
    pub fn ask_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        if self.project.as_ref().is_none_or(|p| p.around.git.is_none()) {
            self.tell("This folder has no Git repository.", None);
            return cx.notify();
        }
        if self.ask_trust() {
            return cx.notify();
        }
        let theme = self.theme.clone();
        let input = cx.new(|cx| Input::new("Branch name, such as fix/uart-timeout", theme, cx));
        cx.subscribe_in(&input, window, |k, _, e, _, cx| match e {
            InputEvent::Enter { .. } => k.branch_now(cx),
            InputEvent::Escape => k.dismiss(cx),
            InputEvent::Changed => {
                if let Some(Dialog::Branch { said, .. }) = &mut k.dialog {
                    *said = None;
                }
                cx.notify();
            }
            _ => cx.notify(),
        })
        .detach();
        window.focus(&input.read(cx).focus.clone(), cx);
        self.dialog = Some(Dialog::Branch { input, said: None, running: false });
        cx.notify();
    }

    /// Makes the branch at the commit that is checked out and switches to it. Changed files stay as they are.
    pub fn branch_now(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Branch { input, said, running }) = &mut self.dialog else { return };
        if *running {
            return;
        }
        let name = input.read(cx).text().trim().to_string();
        if name.is_empty() {
            *said = Some("Write a name first.".into());
            return cx.notify();
        }
        *running = true;
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        self.ask(cx, move || kernel::git::create_branch(&root, &name).map(|()| name), move |k, out, cx| {
            match out {
                Ok(name) => {
                    k.dialog = None;
                    k.note(format!("Made the branch {name} and switched to it."), None, true, None);
                    k.refresh(cx);
                    k.read_git(true, cx);
                }
                Err(e) => match &mut k.dialog {
                    Some(Dialog::Branch { said, running, .. }) => {
                        *said = Some(e);
                        *running = false;
                    }
                    _ => k.tell("The branch was not made.", Some(e)),
                },
            }
        });
        cx.notify();
    }
}

/// The parts that every window test of this app shares: a quiet settings folder, a window opened on a folder, and a person's
/// hands (a click, a right click, a name typed into the box) on things found by the name they carry in the window.
#[cfg(test)]
pub(crate) mod hands {
    use std::path::{Path, PathBuf};

    use gpui::{Entity, Modifiers, MouseButton, Point, Pixels, TestAppContext, VisualTestContext};

    use crate::state::{Dialog, Kernel};

    /// The settings of these tests are a folder of their own, so a test never reads or writes the person's.
    pub fn quiet_home() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            // Tools of the computer that a test starts (cargo through rustup) keep finding their own homes.
            if let Ok(real) = std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
                for (var, dir) in [("CARGO_HOME", ".cargo"), ("RUSTUP_HOME", ".rustup")] {
                    if std::env::var_os(var).is_none() && Path::new(&real).join(dir).is_dir() {
                        // SAFETY: before any window or thread of ours exists, as below.
                        unsafe { std::env::set_var(var, Path::new(&real).join(dir)) };
                    }
                }
            }
            let h = std::env::temp_dir().join(format!("kernel-ui-home-{}", std::process::id()));
            std::fs::create_dir_all(&h).unwrap();
            // SAFETY: the first thing a window test does, before any window or thread of its own exists.
            unsafe {
                for k in ["HOME", "USERPROFILE", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "APPDATA", "LOCALAPPDATA"] {
                    std::env::set_var(k, &h);
                }
            }
            // Less motion, as a setting that every window reads. It is one switch for the whole program, so a test that set it by
            // hand had it set back by the next test's window: a dialog was then built anew between the press and the release of
            // another test's click, and that click was lost (5 of 20 runs, 21 December 2026).
            let d = quarter_kit::settings::quarter_dir().expect("a settings folder");
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("settings.json"), r#"{"motion":"less"}"#).unwrap();
            // Which folders may run what they bring, as the program sets it when it starts: each test says which are trusted.
            if let Some(d) = crate::state::config_dir() {
                kernel::trust::set_settings(&d);
            }
        });
    }

    /// A project that is a Git repository on `main` with one commit, `a.c`.
    pub fn repo(tag: &str) -> PathBuf {
        let dir = project(tag);
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git").args(["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false"]).args(args).current_dir(&dir).output().expect("git runs");
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.c"), "int a;\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);
        dir
    }

    /// What Git says in a project, for a test to read.
    pub fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git").args(args).current_dir(dir).output().expect("git runs");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A project folder in its own place, so that its parent is the test's and nothing outside it is anybody's.
    pub fn project(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("kernel-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("project");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.c"), "int main(void) { return 0; }\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "notes\n").unwrap();
        dir
    }

    /// The window of a person who started Kernel on `dir`, a folder that they trust.
    pub fn open<'a>(cx: &'a mut TestAppContext, dir: &Path) -> (Entity<Kernel>, &'a mut VisualTestContext) {
        quiet_home();
        kernel::trust::trust_now(dir, false).expect("the folder is trusted");
        window(cx, dir)
    }

    /// A second window of the same program, as when a person starts Kernel again after the first one is gone. The settings of the
    /// program are the ones that the first window set up.
    pub fn open_again<'a>(cx: &'a mut TestAppContext, dir: &Path) -> (Entity<Kernel>, &'a mut VisualTestContext) {
        quiet_home();
        assert!(kernel::trust::allowed(dir), "the folder was trusted by the first window");
        let dir = dir.to_path_buf();
        let (k, cx) = cx.add_window_view(move |w, cx| Kernel::new(Some(dir), None, None, w, cx));
        cx.run_until_parked();
        (k, cx)
    }

    /// The same, in a folder that nobody trusted.
    pub fn open_untrusted<'a>(cx: &'a mut TestAppContext, dir: &Path) -> (Entity<Kernel>, &'a mut VisualTestContext) {
        quiet_home();
        assert!(!kernel::trust::allowed(dir), "the folder is not trusted");
        window(cx, dir)
    }

    /// The window of a person who starts Kernel for the first time, with nothing to open.
    pub fn open_start(cx: &mut TestAppContext) -> (Entity<Kernel>, &mut VisualTestContext) {
        quiet_home();
        cx.executor().allow_parking();
        cx.update(|cx| quarter_kit::settings::init("Kernel", kernel::prefs::PAGES, cx));
        let (k, cx) = cx.add_window_view(|w, cx| Kernel::new(None, None, None, w, cx));
        cx.run_until_parked();
        (k, cx)
    }

    fn window<'a>(cx: &'a mut TestAppContext, dir: &Path) -> (Entity<Kernel>, &'a mut VisualTestContext) {
        // A project may start real programs (clangd, git, a debugger), whose answers come from threads of their own. The scheduler of
        // the tests calls that a fault unless it is told, so these tests failed on a computer that has clangd (22 December 2026).
        cx.executor().allow_parking();
        cx.update(|cx| quarter_kit::settings::init("Kernel", kernel::prefs::PAGES, cx));
        assert!(quarter_kit::motion::less(), "the settings of the tests ask for less motion");
        let dir = dir.to_path_buf();
        let (k, cx) = cx.add_window_view(move |w, cx| Kernel::new(Some(dir), None, None, w, cx));
        cx.run_until_parked();
        (k, cx)
    }

    fn name(id: &str) -> &'static str {
        Box::leak(id.to_string().into_boxed_str())
    }

    pub fn at(cx: &mut VisualTestContext, id: &str) -> Option<Point<Pixels>> {
        cx.debug_bounds(name(id)).map(|b| b.center())
    }

    /// Whether the window draws a thing of this name.
    pub fn drawn(cx: &mut VisualTestContext, id: &str) -> bool {
        at(cx, id).is_some()
    }

    /// A name typed into the box of the question that is open, as a screen reader sets it (the app hears it as typed).
    pub fn write(k: &Entity<Kernel>, cx: &mut VisualTestContext, text: &str) {
        k.update(cx, |k, cx| {
            let input = match &k.dialog {
                Some(Dialog::Files { input: Some(i), .. }) | Some(Dialog::Branch { input: i, .. }) => Some(i.clone()),
                _ => None,
            };
            input.expect("a question with a box is open").update(cx, |i, cx| i.set_by_automation(text, cx));
        });
        cx.run_until_parked();
    }

    pub fn click(cx: &mut VisualTestContext, id: &str) {
        let p = at(cx, id).unwrap_or_else(|| panic!("the window draws nothing called {id}"));
        cx.simulate_click(p, Modifiers::none());
        cx.run_until_parked();
    }

    pub fn right_click(cx: &mut VisualTestContext, id: &str) {
        let p = at(cx, id).unwrap_or_else(|| panic!("the window draws nothing called {id}"));
        cx.simulate_mouse_down(p, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(p, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
    }
}

#[cfg(test)]
mod tests {
    use super::hands::*;
    use super::*;
    use crate::state::Notice;
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use quarter_code::Pos;

    /// What the question on the screen says it refused, or nothing.
    fn said(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Option<String> {
        k.read_with(cx, |k, _| match &k.dialog {
            Some(Dialog::Files { said, .. }) => said.clone(),
            _ => None,
        })
    }

    fn question(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Option<Job> {
        k.read_with(cx, |k, _| match &k.dialog {
            Some(Dialog::Files { job, .. }) => Some(job.clone()),
            _ => None,
        })
    }

    fn tabs(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Vec<PathBuf> {
        k.read_with(cx, |k, _| k.project.iter().flat_map(|p| p.tabs.iter().map(|t| t.path.clone())).collect())
    }

    fn typed_into_the_open_file(k: &Entity<Kernel>, cx: &mut VisualTestContext, text: &str) {
        k.update(cx, |k, cx| {
            let e = k.editor().cloned().expect("a file is open in front");
            e.update(cx, |e, cx| e.change(vec![(Pos { line: 0, col: 0 }..Pos { line: 0, col: 0 }, text.to_string())], cx));
        });
        cx.run_until_parked();
    }

    fn notice(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Option<String> {
        k.read_with(cx, |k, _| k.notice.as_ref().map(|n: &Notice| n.text.clone()))
    }

    /// S21. A person makes a file in a folder from its right-click, is refused (in words, and nothing is written) for a name
    /// that is there, that goes outside the project or that is empty, renames a file whose work is not saved (refused until it
    /// is saved, then done with the text kept in its tab), renames a folder with an open file in it, and deletes a file and a
    /// folder after the question that names them. Driven: real clicks on the rows and buttons that the window draws, found by
    /// the names they carry. Not driven: the pixels, and a name typed key by key (it is set as a screen reader sets it).
    #[gpui::test]
    fn a_person_makes_renames_and_deletes_files_and_folders_from_the_file_list(cx: &mut TestAppContext) {
        let dir = project("filejobs");
        let outside = dir.parent().unwrap().to_path_buf();
        let (k, cx) = open(cx, &dir);
        assert!(drawn(cx, "file src") && drawn(cx, "file notes.txt"), "the list shows the folder and the file");
        click(cx, "file src");
        assert!(drawn(cx, "file src/main.c"), "a press on a folder opens it");

        // Make a file: right click on the folder, New file, a name, Make file.
        right_click(cx, "file src");
        assert_eq!(question(&k, cx), Some(Job::Choose(dir.join("src"))));
        click(cx, "choose-new-file");
        assert_eq!(question(&k, cx), Some(Job::NewFile(dir.join("src"))));
        write(&k, cx, "util.c");
        click(cx, "file-go");
        assert_eq!(std::fs::read(dir.join("src/util.c")).unwrap(), b"", "an empty file is there");
        assert_eq!(question(&k, cx), None, "the question is gone");
        assert_eq!(tabs(&k, cx), [dir.join("src/util.c")], "the new file is open");
        assert!(drawn(cx, "file src/util.c"), "and the list shows it");
        assert_eq!(notice(&k, cx).as_deref(), Some("Made src/util.c."));

        // Refused in words, and nothing is written over or outside.
        right_click(cx, "file src/main.c");
        click(cx, "choose-new-file");
        for (typed, word) in [("main.c", "is there already"), ("../evil.c", "out of the project"), ("/tmp/evil.c", "outside the project"), ("", "Write a name first"), ("   ", "Write a name first"), (".git", ".git is kept")] {
            write(&k, cx, typed);
            click(cx, "file-go");
            let why = said(&k, cx).unwrap_or_else(|| panic!("{typed:?} was not refused"));
            assert!(why.contains(word), "{typed:?}: {why}");
            assert_eq!(question(&k, cx), Some(Job::NewFile(dir.join("src"))), "the question stays open");
        }
        assert_eq!(std::fs::read_to_string(dir.join("src/main.c")).unwrap(), "int main(void) { return 0; }\n", "the file that was there is whole");
        assert!(!outside.join("evil.c").exists() && !Path::new("/tmp/evil.c").exists(), "nothing was written outside");
        // A name that makes folders on the way.
        write(&k, cx, "drivers/uart/uart.c");
        click(cx, "file-go");
        assert!(dir.join("src/drivers/uart/uart.c").is_file());
        assert_eq!(question(&k, cx), None);
        assert_eq!(tabs(&k, cx), [dir.join("src/util.c"), dir.join("src/drivers/uart/uart.c")]);
        k.update_in(cx, |k, w, cx| k.close_tab(1, w, cx));

        // Rename a file whose work is not saved: refused, nothing lost; saved, then done, and the tab follows.
        click(cx, "file src/util.c");
        typed_into_the_open_file(&k, cx, "// typed\n");
        right_click(cx, "file src/util.c");
        click(cx, "choose-rename");
        write(&k, cx, "radio.c");
        click(cx, "file-go");
        assert!(said(&k, cx).is_some_and(|w| w.contains("not saved") && w.contains("nothing was renamed")));
        assert!(dir.join("src/util.c").exists() && !dir.join("src/radio.c").exists(), "the file kept its name");
        assert!(k.read_with(cx, |k, cx| k.editor().unwrap().read(cx).is_dirty()), "the typed work is still there");
        k.update(cx, |k, cx| k.save(cx));
        cx.run_until_parked();
        click(cx, "file-go");
        assert_eq!(question(&k, cx), None);
        assert_eq!(std::fs::read_to_string(dir.join("src/radio.c")).unwrap(), "// typed\n");
        assert!(!dir.join("src/util.c").exists());
        assert_eq!(tabs(&k, cx), [dir.join("src/radio.c")], "the tab follows the file");
        assert!(k.read_with(cx, |k, cx| {
            let e = k.editor().unwrap().read(cx);
            e.path == dir.join("src/radio.c") && e.buffer.text() == "// typed\n" && !e.is_dirty()
        }));
        // A name that is another file's is refused.
        right_click(cx, "file src/radio.c");
        click(cx, "choose-rename");
        write(&k, cx, "main.c");
        click(cx, "file-go");
        assert!(said(&k, cx).is_some_and(|w| w.contains("is there already")));
        assert_eq!(std::fs::read_to_string(dir.join("src/main.c")).unwrap(), "int main(void) { return 0; }\n");
        k.update(cx, |k, cx| k.dismiss(cx));

        // Rename a folder with an open file in it.
        click(cx, "file src/main.c");
        right_click(cx, "file src");
        click(cx, "choose-rename");
        write(&k, cx, "code");
        click(cx, "file-go");
        assert_eq!(question(&k, cx), None, "refused: {:?}", said(&k, cx));
        assert!(dir.join("code/main.c").is_file() && !dir.join("src").exists());
        let open = tabs(&k, cx);
        assert!(open.contains(&dir.join("code/main.c")) && open.contains(&dir.join("code/radio.c")) && open.len() == 2, "{open:?}");
        assert_eq!(k.read_with(cx, |k, cx| k.editor().unwrap().read(cx).path.clone()), dir.join("code/main.c"), "the file in front is still in front");

        // Delete: the question names the file and says it cannot be undone; Cancel keeps it.
        right_click(cx, "file code/radio.c");
        click(cx, "choose-delete");
        let ask = k.read_with(cx, |k, _| match &k.dialog {
            Some(Dialog::Files { ask, .. }) => ask.clone(),
            _ => String::new(),
        });
        assert!(ask.contains("code/radio.c") && ask.contains("cannot be undone"), "{ask}");
        k.update(cx, |k, cx| k.dismiss(cx));
        assert!(dir.join("code/radio.c").exists(), "Cancel deletes nothing");
        right_click(cx, "file code/radio.c");
        click(cx, "choose-delete");
        click(cx, "file-go");
        assert!(!dir.join("code/radio.c").exists() && dir.join("code/main.c").exists());
        assert_eq!(tabs(&k, cx), [dir.join("code/main.c")], "its tab closed with it");
        assert!(!drawn(cx, "file code/radio.c") && drawn(cx, "file code/main.c"));

        // A folder with work that is not saved in it is not deleted.
        click(cx, "file code/main.c");
        typed_into_the_open_file(&k, cx, "// keep\n");
        right_click(cx, "file code");
        click(cx, "choose-delete");
        let ask = k.read_with(cx, |k, _| match &k.dialog {
            Some(Dialog::Files { ask, .. }) => ask.clone(),
            _ => String::new(),
        });
        assert!(ask.contains("folder code") && ask.contains("cannot be undone"), "{ask}");
        click(cx, "file-go");
        assert!(said(&k, cx).is_some_and(|w| w.contains("code/main.c") && w.contains("nothing was deleted")));
        assert!(dir.join("code/main.c").exists());
        assert!(k.read_with(cx, |k, cx| k.editor().unwrap().read(cx).buffer.text().starts_with("// keep\n")), "the typed work is whole");
        k.update(cx, |k, cx| k.save(cx));
        cx.run_until_parked();
        click(cx, "file-go");
        assert!(!dir.join("code").exists(), "saved, the folder goes");
        assert!(tabs(&k, cx).is_empty());
        assert!(!drawn(cx, "file code") && drawn(cx, "file notes.txt"));

        // The two buttons over the list make a folder and a file at the top.
        click(cx, "new-folder");
        write(&k, cx, "docs");
        click(cx, "file-go");
        assert!(dir.join("docs").is_dir() && drawn(cx, "file docs"));
        click(cx, "new-file");
        write(&k, cx, "README.md");
        click(cx, "file-go");
        assert!(dir.join("README.md").is_file());
        let _ = std::fs::remove_dir_all(&outside);
    }

    fn box_text(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> String {
        k.read_with(cx, |k, cx| match &k.dialog {
            Some(Dialog::Files { input: Some(i), .. }) => i.read(cx).text().to_string(),
            _ => String::new(),
        })
    }

    /// S21, the other half. A person moves a file to another folder from its right-click: the question starts with the folder
    /// that the file is in, a folder typed from the project's top takes it, and the list and the tab follow. It is refused in
    /// words, and nothing is moved or written over, for a file of that name in the folder, a folder outside the project, no
    /// folder, a name with `.git`, an empty box, a folder moved into itself, and work that is not saved in an open tab (then
    /// saved, and done). A folder moves with the open files in it. Driven: real clicks on the rows and the buttons that the
    /// window draws; the folder is set as a screen reader sets it, not typed key by key.
    #[gpui::test]
    fn a_person_moves_a_file_and_a_folder_to_another_folder_from_the_file_list(cx: &mut TestAppContext) {
        let dir = project("filejobs-move");
        for d in ["docs", "drivers"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("drivers/notes.txt"), "the notes of the drivers\n").unwrap();
        let (k, cx) = open(cx, &dir);
        click(cx, "file src");
        // Move a file that is not open: the box starts with the folder it is in.
        right_click(cx, "file src/main.c");
        assert!(drawn(cx, "choose-move"), "the right-click offers Move");
        click(cx, "choose-move");
        assert_eq!(question(&k, cx), Some(Job::Move(dir.join("src/main.c"))));
        assert_eq!(box_text(&k, cx), "src");
        write(&k, cx, "docs");
        click(cx, "file-go");
        assert_eq!(question(&k, cx), None, "refused: {:?}", said(&k, cx));
        assert_eq!(std::fs::read_to_string(dir.join("docs/main.c")).unwrap(), "int main(void) { return 0; }\n", "the content came along");
        assert!(!dir.join("src/main.c").exists());
        assert_eq!(notice(&k, cx).as_deref(), Some("Moved src/main.c to docs/main.c."));
        assert!(drawn(cx, "file docs/main.c"), "the list shows it in its new folder");
        assert!(!drawn(cx, "file src/main.c"));

        // Refused in words, with nothing moved and nothing written over.
        right_click(cx, "file notes.txt");
        click(cx, "choose-move");
        assert_eq!(box_text(&k, cx), ".", "a file at the top starts with a dot");
        for (typed, word) in [("drivers", "is there already"), ("../out", "out of the project"), ("src/../../out", "out of the project"), ("/tmp", "outside the project"), ("nope", "There is no folder nope"), ("notes.txt", "There is no folder"), ("", "Write the folder"), ("   ", "Write the folder"), (".git", ".git is kept"), (".", "is in that folder already")] {
            write(&k, cx, typed);
            click(cx, "file-go");
            let why = said(&k, cx).unwrap_or_else(|| panic!("{typed:?} was not refused"));
            assert!(why.contains(word), "{typed:?}: {why}");
            assert_eq!(question(&k, cx), Some(Job::Move(dir.join("notes.txt"))), "the question stays open");
        }
        assert_eq!(std::fs::read_to_string(dir.join("notes.txt")).unwrap(), "notes\n");
        assert_eq!(std::fs::read_to_string(dir.join("drivers/notes.txt")).unwrap(), "the notes of the drivers\n", "the file that was there is whole");
        assert!(!dir.parent().unwrap().join("out").exists() && !Path::new("/tmp/notes.txt").exists());
        k.update(cx, |k, cx| k.dismiss(cx));

        // Work that is not saved in the tab: refused until it is saved, then done, and the tab follows.
        click(cx, "file docs/main.c");
        typed_into_the_open_file(&k, cx, "// typed\n");
        right_click(cx, "file docs/main.c");
        click(cx, "choose-move");
        write(&k, cx, "drivers");
        click(cx, "file-go");
        assert!(said(&k, cx).is_some_and(|w| w.contains("docs/main.c") && w.contains("not saved") && w.contains("nothing was moved")), "{:?}", said(&k, cx));
        assert!(dir.join("docs/main.c").exists() && !dir.join("drivers/main.c").exists(), "the file stayed");
        assert!(k.read_with(cx, |k, cx| k.editor().unwrap().read(cx).is_dirty()), "the typed work is still there");
        k.update(cx, |k, cx| k.save(cx));
        cx.run_until_parked();
        click(cx, "file-go");
        assert_eq!(question(&k, cx), None, "refused: {:?}", said(&k, cx));
        assert_eq!(std::fs::read_to_string(dir.join("drivers/main.c")).unwrap(), "// typed\nint main(void) { return 0; }\n");
        assert!(!dir.join("docs/main.c").exists());
        assert_eq!(tabs(&k, cx), [dir.join("drivers/main.c")], "the tab follows the file");
        assert!(k.read_with(cx, |k, cx| { let e = k.editor().unwrap().read(cx); e.path == dir.join("drivers/main.c") && !e.is_dirty() }));

        // A folder moves with the file that is open in it, and not into itself or into what is inside it.
        right_click(cx, "file drivers");
        click(cx, "choose-move");
        for typed in ["drivers", "drivers/"] {
            write(&k, cx, typed);
            click(cx, "file-go");
            assert!(said(&k, cx).is_some_and(|w| w.contains("in that folder already") || w.contains("into itself")), "{typed:?}: {:?}", said(&k, cx));
        }
        k.update(cx, |k, cx| k.dismiss(cx));
        std::fs::create_dir_all(dir.join("drivers/uart")).unwrap();
        // The list reads the folder again once a row is pressed.
        click(cx, "file docs");
        right_click(cx, "file drivers");
        click(cx, "choose-move");
        write(&k, cx, "drivers/uart");
        click(cx, "file-go");
        assert!(said(&k, cx).is_some_and(|w| w.contains("cannot be moved into itself")), "{:?}", said(&k, cx));
        assert!(dir.join("drivers/main.c").exists() && dir.join("drivers/uart").is_dir());
        write(&k, cx, "docs");
        click(cx, "file-go");
        assert_eq!(question(&k, cx), None, "refused: {:?}", said(&k, cx));
        assert!(dir.join("docs/drivers/main.c").is_file() && !dir.join("drivers").exists());
        assert_eq!(tabs(&k, cx), [dir.join("docs/drivers/main.c")], "the tab of the file in the folder follows");
        assert_eq!(notice(&k, cx).as_deref(), Some("Moved drivers to docs/drivers."));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Enter in the box does what the button does, and Escape leaves.
    #[gpui::test]
    fn enter_makes_the_file_and_escape_leaves_the_question(cx: &mut TestAppContext) {
        let dir = project("filejobs-keys");
        let (k, cx) = open(cx, &dir);
        click(cx, "new-file");
        write(&k, cx, "a.c");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(dir.join("a.c").is_file(), "Enter made it");
        click(cx, "new-file");
        write(&k, cx, "b.c");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!dir.join("b.c").exists() && question(&k, cx).is_none(), "Escape made nothing");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(test)]
mod branch_tests {
    use super::hands::*;
    use super::*;
    use gpui::{Entity, TestAppContext, VisualTestContext};

    fn said(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Option<String> {
        k.read_with(cx, |k, _| match &k.dialog {
            Some(Dialog::Branch { said, .. }) => said.clone(),
            _ => None,
        })
    }

    fn open_question(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> bool {
        k.read_with(cx, |k, _| matches!(k.dialog, Some(Dialog::Branch { .. })))
    }

    /// S66. A person opens the Git panel, presses New branch, writes a name and presses Make branch: the folder is on a new
    /// branch from the commit that was checked out, the file they had changed is still changed, and the window says so. A name
    /// that is there, that Git does not take, that starts with a dash or that is empty is refused in words and makes nothing.
    /// Driven: clicks on the strip, the panel and the dialog, found by their names; Enter. Not driven: the pixels.
    #[gpui::test]
    fn a_person_makes_a_new_branch_from_the_git_panel(cx: &mut TestAppContext) {
        let dir = repo("branch");
        std::fs::write(dir.join("a.c"), "int a;\n// my change\n").unwrap();
        let (k, cx) = open(cx, &dir);
        click(cx, "view.git");
        assert!(drawn(cx, "git-new-branch"), "the Git panel has the button");
        click(cx, "git-new-branch");
        assert!(open_question(&k, cx));
        // Enter with no name.
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(said(&k, cx).as_deref(), Some("Write a name first."));
        for (typed, word) in [("main", "is there already"), ("a b", "was not made a branch"), ("-x", "is not a branch name"), ("..", "was not made a branch")] {
            write(&k, cx, typed);
            if drawn(cx, "branch-go") {
                click(cx, "branch-go");
            }
            let why = said(&k, cx).unwrap_or_else(|| panic!("{typed:?} was not refused"));
            assert!(why.contains(word), "{typed:?}: {why}");
            assert!(open_question(&k, cx), "the question stays open");
        }
        assert_eq!(git(&dir, &["branch", "--format=%(refname:short)"]), "main", "no branch was made by a refused name");
        // A good name.
        write(&k, cx, "feature/uart");
        click(cx, "branch-go");
        assert!(!open_question(&k, cx), "the question is gone");
        assert_eq!(git(&dir, &["rev-parse", "--abbrev-ref", "HEAD"]), "feature/uart");
        assert_eq!(git(&dir, &["rev-parse", "feature/uart"]), git(&dir, &["rev-parse", "main"]), "from the commit that was checked out");
        assert_eq!(std::fs::read_to_string(dir.join("a.c")).unwrap(), "int a;\n// my change\n", "the changed file stays as it was");
        assert!(git(&dir, &["status", "--porcelain"]).contains("a.c"), "and is still a change");
        assert_eq!(k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone())).as_deref(), Some("Made the branch feature/uart and switched to it."));
        assert_eq!(k.read_with(cx, |k, _| k.project.as_ref().and_then(|p| p.branch.clone())).as_deref(), Some("feature/uart"), "the window knows where it is");
        // The same name again.
        click(cx, "git-new-branch");
        write(&k, cx, "feature/uart");
        click(cx, "branch-go");
        assert!(said(&k, cx).is_some_and(|w| w.contains("is there already")));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Git runs the project's hooks when it switches, so in a folder that nobody trusted the button says so and makes nothing.
    #[gpui::test]
    fn in_a_folder_nobody_trusted_the_button_asks_for_trust_and_makes_no_branch(cx: &mut TestAppContext) {
        let dir = repo("branch-untrusted");
        let (k, cx) = open_untrusted(cx, &dir);
        click(cx, "view.git");
        click(cx, "git-new-branch");
        assert!(!open_question(&k, cx), "no question opens");
        assert_eq!(k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone())).as_deref(), Some(kernel::trust::ASK));
        assert_eq!(git(&dir, &["branch", "--format=%(refname:short)"]), "main");
        // The rule is the library's too: the same refusal from the door itself.
        assert!(kernel::git::create_branch(&dir, "x").unwrap_err().contains(kernel::trust::ASK));
        assert_eq!(git(&dir, &["branch", "--format=%(refname:short)"]), "main");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(all(test, unix))]
mod format_tests {
    use super::hands::*;
    use super::*;
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use quarter_code::Pos;
    use std::os::unix::fs::PermissionsExt;

    /// A repository with `data.json` and a formatter that belongs to the project (`node_modules/.bin/prettier`, which Kernel
    /// prefers over the computer's). The planted one writes `ran.mark` each time it runs, and squeezes runs of spaces to one.
    fn planted(tag: &str, script: &str) -> PathBuf {
        let dir = repo(tag);
        std::fs::write(dir.join("data.json"), "{\"a\":    1}\n").unwrap();
        let bin = dir.join("node_modules/.bin");
        std::fs::create_dir_all(&bin).unwrap();
        set_formatter(&dir, script);
        git(&dir, &["add", "-A"]);
        dir
    }

    fn set_formatter(dir: &Path, script: &str) {
        let f = dir.join("node_modules/.bin/prettier");
        std::fs::write(&f, script).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    const SQUEEZE: &str = "#!/bin/sh\ntouch \"$(dirname \"$0\")/../../ran.mark\"\nsed -e 's/  */ /g' -e 's/^ //'\n";
    const FAILS: &str = "#!/bin/sh\ntouch \"$(dirname \"$0\")/../../ran.mark\"\ncat > /dev/null\necho 'SyntaxError: unexpected token at line 1' >&2\nexit 2\n";

    fn type_at_start(k: &Entity<Kernel>, cx: &mut VisualTestContext, text: &str) {
        k.update(cx, |k, cx| {
            let e = k.editor().cloned().expect("a file is open in front");
            e.update(cx, |e, cx| e.change(vec![(Pos { line: 0, col: 0 }..Pos { line: 0, col: 0 }, text.to_string())], cx));
        });
        cx.run_until_parked();
    }

    fn command(k: &Entity<Kernel>, cx: &mut VisualTestContext, id: &'static str) {
        k.update_in(cx, |k, w, cx| k.run_command(id, w, cx));
        cx.run_until_parked();
    }

    fn notice(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> (String, String) {
        k.read_with(cx, |k, _| k.notice.as_ref().map(|n| (n.text.clone(), n.detail.clone().unwrap_or_default())).unwrap_or_default())
    }

    fn dirty(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> bool {
        k.read_with(cx, |k, cx| k.editor().unwrap().read(cx).is_dirty())
    }

    fn saves(k: &Entity<Kernel>, cx: &mut VisualTestContext) {
        command(k, cx, "file.save");
        // The formatter is a program that is waited for: the window goes on while it runs.
        cx.run_until_parked();
    }

    /// Firmware row 8 and S25. It is off until the person turns it on for the project (the command in Edit, or Find anything);
    /// then a save writes the file as the project's own formatter wants it. When the formatter fails the file is saved as
    /// typed and the reason stays on the screen. Driven: the command, a click on the file, Save, the files read back. The
    /// formatter is a planted program of the project (a script), not a real prettier.
    #[gpui::test]
    fn a_save_formats_the_file_only_in_a_project_that_asked_for_it_and_never_loses_what_was_typed(cx: &mut TestAppContext) {
        let dir = planted("format", SQUEEZE);
        let other = planted("format-other", SQUEEZE);
        let (k, cx) = open(cx, &dir);
        click(cx, "file data.json");
        type_at_start(&k, cx, "  ");
        // Off: a save writes what was typed, and the formatter never ran.
        saves(&k, cx);
        assert_eq!(std::fs::read_to_string(dir.join("data.json")).unwrap(), "  {\"a\":    1}\n");
        assert!(!dir.join("ran.mark").exists(), "the formatter ran with the switch off");
        assert!(!dirty(&k, cx));
        // On for this project, and for no other.
        command(&k, cx, "edit.format-on-save");
        assert_eq!(notice(&k, cx).0, "Format on save is on for this project.");
        let settings = crate::state::config_dir().unwrap();
        assert!(kernel::format::on_save(&settings, &dir) && !kernel::format::on_save(&settings, &other));
        type_at_start(&k, cx, " ");
        saves(&k, cx);
        // By hand: "   {"a":    1}" with three spaces in front gives one run of spaces each, and no space at the start.
        assert_eq!(std::fs::read_to_string(dir.join("data.json")).unwrap(), "{\"a\": 1}\n");
        assert!(dir.join("ran.mark").exists(), "the project's formatter ran");
        assert!(!dirty(&k, cx), "saved");
        assert_eq!(k.read_with(cx, |k, cx| k.editor().unwrap().read(cx).buffer.text()), "{\"a\": 1}\n", "the window holds the formatted text");
        // The formatter fails: the file is saved as typed, and the reason is on the screen.
        set_formatter(&dir, FAILS);
        type_at_start(&k, cx, "x   ");
        saves(&k, cx);
        assert_eq!(std::fs::read_to_string(dir.join("data.json")).unwrap(), "x   {\"a\": 1}\n", "saved as typed");
        assert!(!dirty(&k, cx));
        let (words, why) = notice(&k, cx);
        assert_eq!(words, "Saved as you typed it. It was not formatted.");
        assert!(why.contains("SyntaxError: unexpected token at line 1"), "{why}");
        // Off again.
        command(&k, cx, "edit.format-on-save");
        assert_eq!(notice(&k, cx).0, "Format on save is off for this project.");
        assert!(!kernel::format::on_save(&settings, &dir));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        let _ = std::fs::remove_dir_all(other.parent().unwrap());
    }

    /// The project's own formatter is a program: where the folder is not trusted it does not run, though the switch is on, and
    /// the file is saved as typed. Turning the switch on there is only a choice and starts nothing; it says why nothing happens.
    #[gpui::test]
    fn in_a_folder_nobody_trusted_the_switch_is_on_and_the_formatter_does_not_run(cx: &mut TestAppContext) {
        let dir = planted("format-untrusted", SQUEEZE);
        let (k, cx) = open_untrusted(cx, &dir);
        click(cx, "file data.json");
        command(&k, cx, "edit.format-on-save");
        let (words, why) = notice(&k, cx);
        assert_eq!(words, "Format on save is on for this project.");
        assert!(why.contains("waits until you trust this folder"), "{why}");
        type_at_start(&k, cx, "  ");
        saves(&k, cx);
        assert_eq!(std::fs::read_to_string(dir.join("data.json")).unwrap(), "  {\"a\":    1}\n", "saved as typed");
        assert!(!dir.join("ran.mark").exists(), "the project's program ran in a folder nobody trusted");
        assert!(!dirty(&k, cx));
        // The same file, formatted by hand, is refused in the same way.
        command(&k, cx, "edit.format");
        assert!(!dir.join("ran.mark").exists());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(all(test, unix))]
mod build_error_tests {
    use super::hands::*;
    use super::*;
    use gpui::{Modifiers, MouseButton, TestAppContext};
    use quarter_code::Pos;
    use quarter_term::LinkTarget;

    /// Row 26. The log is real: arm-none-eabi-gcc 14.2.1 (Arm GNU Toolchain 14.2.rel1) run with `-mcpu=cortex-m4 -mthumb -Wall -c
    /// bad.c` on the repository's own `crash-sample/build-errors/bad.c`, kept as `build-errors-arm.txt`. A person builds, the
    /// log is in the terminal, and Ctrl+click (Cmd+click on a Mac) on `bad.c:5:10` opens bad.c with the cursor on line 5,
    /// column 10, and on `bad.h:3:46` the header at its place. A path outside the project opens nothing.
    /// Driven: a real terminal that runs `cat`, and a real press on the cell. Not driven: how the line looks.
    #[gpui::test]
    fn ctrl_click_on_an_arm_build_error_opens_the_file_at_its_line(cx: &mut TestAppContext) {
        let dir = project("build-error");
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/crash-sample");
        for (a, b) in [("build-errors/bad.c", "bad.c"), ("build-errors/bad.h", "bad.h"), ("build-errors-arm.txt", "build.log")] {
            std::fs::copy(from.join(a), dir.join(b)).unwrap();
        }
        let (k, cx) = open(cx, &dir);
        cx.executor().allow_parking();
        // Room for the whole log on the screen, so that none of it has gone up out of sight.
        k.update(cx, |k, _| k.sizes.below = 800.);
        k.update_in(cx, |k, w, cx| k.run_line("Build", "cat build.log", w, cx));
        let view = k.read_with(cx, |k, _| k.project.as_ref().unwrap().terms[0].view.clone());
        let want = |line: u32, col: u32, file: &'static str| move |l: &(usize, std::ops::Range<usize>, LinkTarget)| matches!(&l.2, LinkTarget::File { path, line: Some(a), col: Some(b) } if path == file && *a == line && *b == col);
        let mut links = vec![];
        for _ in 0..200 {
            cx.run_until_parked();
            links = view.read_with(cx, |v, _| v.links_on_screen());
            if links.iter().any(want(5, 10, "bad.c")) && links.iter().any(want(3, 46, "bad.h")) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(links.iter().any(want(5, 10, "bad.c")), "the screen has no link to bad.c:5:10: {links:?}");
        let press = |cx: &mut gpui::VisualTestContext, at: &(usize, std::ops::Range<usize>, LinkTarget)| {
            let p = view.read_with(cx, |v, _| v.cell_center(at.0, at.1.start)).expect("the screen was drawn");
            cx.simulate_mouse_down(p, MouseButton::Left, Modifiers { control: true, ..Modifiers::none() });
            cx.run_until_parked();
        };
        // Without the key a press only selects.
        let first = links.iter().find(|l| want(5, 10, "bad.c")(l)).unwrap().clone();
        let p = view.read_with(cx, |v, _| v.cell_center(first.0, first.1.start)).expect("the screen was drawn");
        cx.simulate_mouse_down(p, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert!(k.read_with(cx, |k, _| k.project.as_ref().unwrap().tabs.is_empty()), "a plain press opens nothing");
        press(cx, &first);
        let (path, at) = k.read_with(cx, |k, cx| {
            let e = k.editor().expect("a file opened").read(cx);
            (e.path.clone(), e.cursor())
        });
        assert_eq!((path, at), (dir.join("bad.c"), Pos { line: 4, col: 9 }));
        let header = links.iter().find(|l| want(3, 46, "bad.h")(l)).unwrap().clone();
        press(cx, &header);
        let (path, at) = k.read_with(cx, |k, cx| {
            let e = k.editor().unwrap().read(cx);
            (e.path.clone(), e.cursor())
        });
        assert_eq!((path, at), (dir.join("bad.h"), Pos { line: 2, col: 45 }));
        // A path that leaves the project opens nothing.
        let tabs = k.read_with(cx, |k, _| k.project.as_ref().unwrap().tabs.len());
        k.update_in(cx, |k, w, cx| {
            k.open_target(&LinkTarget::File { path: "../../etc/passwd".into(), line: Some(1), col: None }, w, cx);
            k.open_target(&LinkTarget::File { path: "/etc/passwd".into(), line: Some(1), col: None }, w, cx);
        });
        assert_eq!(k.read_with(cx, |k, _| k.project.as_ref().unwrap().tabs.len()), tabs);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(test)]
mod fault_tests {
    use super::hands::*;
    use super::*;
    use gpui::TestAppContext;

    /// Row 54. A person opens a folder with the ELF and the registers of a fault, and the page about crashes names the place
    /// to function and line. The ELF and the example are the ones of Memfault's published article "How to debug a HardFault
    /// on an ARM Cortex-M" (tests/crash/article-1.elf): the bad read of 0x0badcafe, which the article traced to trigger_crash,
    /// main.c line 123. Driven: the window opened on the folder, the ELF read and the answer worked out in the background.
    /// Not driven: the page's pixels, Save report and Export to Excel.
    #[gpui::test]
    fn a_hard_fault_is_named_to_function_and_line_in_the_window(cx: &mut TestAppContext) {
        let (dir, k, cx) = fault_page(cx, "fault");
        assert!(k.read_with(cx, |k, _| k.at_crash), "the page about the fault is in front");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// "Copy the result as text" (Ctrl+Shift+C) copies the whole report of the fault page, as in the other apps, where it
    /// copies what Save report would save. It used to copy only the debugger's right side and said here that there was
    /// nothing to copy.
    #[gpui::test]
    fn copy_the_result_copies_the_whole_fault_report(cx: &mut TestAppContext) {
        let (dir, k, cx) = fault_page(cx, "fault-copy");
        assert!(k.read_with(cx, |k, _| k.at_crash), "the page about the fault is in front");
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into())));
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-shift-c" } else { "ctrl-shift-c" });
        cx.run_until_parked();
        let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text())).unwrap_or_default();
        assert!(copied.starts_with("Hard fault analysis"), "copied: {copied:?}");
        assert!(copied.contains("trigger_crash, main.c:123"), "copied: {copied:?}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The page about a fault is over the whole project, so a Debug panel that was open before is not in sight. Ctrl+Shift+C
    /// copies the report of the fault, and not what that panel holds. The folder is a Git repository, so it opens as a
    /// project: a folder with only the ELF and the registers opens on the fault page, with no debugger.
    #[gpui::test]
    fn the_fault_page_copies_its_report_and_not_a_hidden_debugger(cx: &mut TestAppContext) {
        let dir = repo("fault-copy-debug");
        let (elf, registers) = fault_files(&dir);
        let (k, cx) = open(cx, &dir);
        debug_panel(&k, cx, "from the program\n");
        k.update(cx, |k, cx| k.open_crash_with(&elf, Some(&registers), cx));
        answered(&k, cx);
        assert!(k.read_with(cx, |k, _| k.at_crash && k.below == Some(crate::workspace::Below::Debug)), "the page covers the panel");
        let copied = copy(cx);
        assert!(copied.starts_with("Hard fault analysis"), "copied: {copied:?}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A copy is not a saved report: the clipboard is soon used for something else. Kernel still asks before typed registers
    /// are lost. A report that is saved to a file does hold them.
    #[gpui::test]
    fn copying_the_fault_report_does_not_save_the_registers(cx: &mut TestAppContext) {
        let (dir, k, cx) = fault_page(cx, "fault-copy-unsaved");
        let registers = k.read_with(cx, |k, _| k.crash.as_ref().expect("the page").registers());
        registers.update(cx, |a, cx| {
            let typed = format!("{}\nnoted by hand\n", a.text());
            a.set(&typed, cx);
        });
        assert!(k.update(cx, |k, cx| k.close_question(cx)).is_some(), "typed, and in no report");
        let copied = copy(cx);
        assert!(copied.starts_with("Hard fault analysis"), "copied: {copied:?}");
        assert!(k.update(cx, |k, cx| k.close_question(cx)).is_some(), "a copy is not a saved report");
        k.update(cx, |k, cx| k.keep_crash(quarter_kit::report::As::Excel, cx));
        cx.run_until_parked();
        cx.simulate_new_path_selection(|d| Some(d.join("report.xlsx")));
        cx.run_until_parked();
        assert!(k.update(cx, |k, cx| k.close_question(cx)).is_none(), "the saved file holds them");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// With the Debug panel open below a review of changes, both are in sight: the panel is copied, as before there was a
    /// report to copy. With the panel closed, the whole report of the review is copied.
    #[gpui::test]
    fn below_a_review_an_open_debugger_is_copied_and_else_the_review(cx: &mut TestAppContext) {
        let dir = repo("review-copy");
        git(&dir, &["tag", "v1"]);
        std::fs::write(dir.join("a.c"), "int a;\nint b;\n").unwrap();
        let (k, cx) = open(cx, &dir);
        k.update(cx, |k, cx| k.open_release(None, cx));
        for _ in 0..20 {
            cx.run_until_parked();
            if k.update(cx, |k, _| k.review_in_front()).is_some() {
                break;
            }
        }
        assert!(k.update(cx, |k, _| k.review_in_front()).is_some(), "the review is in front");
        debug_panel(&k, cx, "from the program\n");
        assert_eq!(copy(cx), "from the program\n");
        k.update(cx, |k, cx| {
            k.below = None;
            cx.notify();
        });
        cx.run_until_parked();
        let copied = copy(cx);
        assert!(copied.starts_with("Review of project"), "copied: {copied:?}");
        assert!(copied.contains("a.c | changed"), "the changed file is in it: {copied:?}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The save dialog of a review stands open while a program writes a reviewed file. The report tells of the text of before,
    /// so it is not written, as a workbook or as Markdown. When nothing changes, both are.
    #[gpui::test]
    fn a_review_is_not_saved_when_a_file_changed_behind_the_dialog(cx: &mut TestAppContext) {
        let dir = repo("review-dialog");
        std::fs::write(dir.join("a.c"), "int a;\nint b;\n").unwrap();
        git(&dir, &["tag", "v1"]);
        let (k, cx) = open(cx, &dir);
        k.update(cx, |k, cx| k.open_release(None, cx));
        let reviewed = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..100 {
                cx.run_until_parked();
                if k.update(cx, |k, _| k.review_in_front().is_some() && k.project.as_ref().is_some_and(|p| p.whole.machine.is_some())) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!("the review is not in front");
        };
        for (i, (file, excel)) in [("review.xlsx", true), ("review.md", false)].into_iter().enumerate() {
            let to = dir.parent().unwrap().join(file);
            let save = |cx: &mut gpui::VisualTestContext, meanwhile: &dyn Fn()| {
                reviewed(cx);
                k.update(cx, |k, cx| {
                    k.notice = None;
                    if excel {
                        k.save_report(quarter_kit::report::As::Excel, cx);
                    } else {
                        let since = k.review_in_front().expect("the review");
                        k.write_record(since, cx);
                    }
                });
                cx.run_until_parked();
                meanwhile();
                cx.simulate_new_path_selection(|_| Some(to.clone()));
                cx.run_until_parked();
                k.read_with(cx, |k, _| k.notice.as_ref().map(|n| format!("{} {}", n.text, n.detail.clone().unwrap_or_default()))).unwrap_or_default()
            };
            let said = save(cx, &|| std::fs::write(dir.join("a.c"), format!("int a;\nint c{i};\nint d;\n")).unwrap());
            assert!(said.contains("ot saved") && said.contains("Files changed since this review was made: a.c."), "{file}: {said}");
            assert!(!to.exists(), "{file} tells of the text of before");
            let said = save(cx, &|| {});
            assert!(to.exists(), "{file}: {said}");
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The copy of a Cortex-M fault is the whole report: the fault bits, the fault address, where it was, the possible call
    /// stack, and for another build the warning that the ELF is not the one that crashed. The ELF and the registers are the
    /// example of the page.
    #[gpui::test]
    fn the_copy_of_a_cortex_m_fault_holds_the_whole_report(cx: &mut TestAppContext) {
        let registers = include_str!("../../kernel/crash-sample/crash.txt");
        let (dir, k, cx) = fault_of(cx, "fault-copy-whole", registers);
        let copied = copy(cx);
        for want in ["CFSR bit 9 | PRECISERR", "BFAR | 0x706d6574 | valid", "Program counter: pc = 0x08000050", "read_sensor", "main.c:26", "Possible call stack, not confirmed", "0x20004ffc | 0x0800009b", "Build ID matches", "What this does not prove"] {
            assert!(copied.contains(want), "{want:?} is missing:\n{copied}");
        }
        assert!(!copied.contains("No limits were set"), "{copied}");
        let other = registers.replace("5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c", "1111111111111111");
        assert_ne!(other, registers);
        k.update(cx, |k, cx| k.analyze_from_log(None, &other, cx));
        answered_as(&k, cx);
        let copied = copy(cx);
        for want in ["This is a different build. The crash has build ID 1111111111111111", "BFAR | 0x706d6574"] {
            assert!(copied.contains(want), "{want:?} is missing:\n{copied}");
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A panic as ESP-IDF prints it, with the addresses of the example ELF (an Arm one).
    const PANIC: &str = "Guru Meditation Error: Core  0 panic'ed (LoadProhibited). Exception was unhandled.\n\nCore  0 register dump:\nPC      : 0x08000050  PS      : 0x00060830  A0      : 0x80000077  A1      : 0x3ffb4ef0\nEXCVADDR: 0x0badcafe  LBEG    : 0x400014fd  LEND    : 0x4000150d  LCOUNT  : 0xfffffffd\n\n\nBacktrace: 0x08000050:0x3ffb4ef0 0x08000074:0x3ffb4f10 0x0800009a:0x3ffb4f30\n\n\nELF file SHA256: 0123456789abcdef\n\nRebooting...\n";

    /// The ELF of an ESP32 fault is there and cannot be opened, as when another program holds it. The report was then written as if
    /// no ELF had been selected. Now nothing is written, and Kernel says why. The registers still count as not saved.
    #[cfg(unix)]
    #[gpui::test]
    fn an_esp32_report_is_not_saved_while_its_elf_cannot_be_read(cx: &mut TestAppContext) {
        use std::os::unix::fs::PermissionsExt;
        let (dir, k, cx) = fault_of(cx, "fault-esp-locked", PANIC);
        let elf = dir.join("thermometer.elf");
        let may = |mode| std::fs::set_permissions(&elf, std::fs::Permissions::from_mode(mode)).unwrap();
        may(0o000);
        // A user who can read everything has no locked file here.
        if std::fs::File::open(&elf).is_err() {
            k.update(cx, |k, cx| k.keep_crash(quarter_kit::report::As::Excel, cx));
            cx.run_until_parked();
            assert!(!cx.did_prompt_for_new_path(), "it asks where to save a report without its ELF");
            let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| (n.text.clone(), n.detail.clone().unwrap_or_default()))).expect("Kernel says why");
            assert_eq!(said.0, "The report is not saved.");
            assert!(said.1.starts_with("thermometer.elf cannot be read: "), "{}", said.1);
        }
        may(0o644);
        k.update(cx, |k, cx| k.keep_crash(quarter_kit::report::As::Excel, cx));
        cx.run_until_parked();
        assert!(cx.did_prompt_for_new_path(), "with its ELF it can be saved");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The copy of an ESP32 fault holds the backtrace, the fault address and the warning that the ELF is not the build that
    /// crashed.
    #[gpui::test]
    fn the_copy_of_an_esp32_fault_holds_the_backtrace_and_the_wrong_build(cx: &mut TestAppContext) {
        let (dir, _, cx) = fault_of(cx, "fault-copy-esp", PANIC);
        let copied = copy(cx);
        for want in ["ESP32 crash analysis", "Not the build that crashed: the chip printed another ELF file SHA256.", "This ELF is not the build that crashed", "Backtrace\nAddress | Function | File and line\n0x08000050 | read_sensor", "0x08000074 | ", "0x0800009a | ", "EXCVADDR: 0x0badcafe"] {
            assert!(copied.contains(want), "{want:?} is missing:\n{copied}");
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Two crashes in one text, as CrashCatcher prints them: the second has a different pc. The page showed one, and nothing said
    /// that there was a second. The same dump printed twice is one crash.
    #[gpui::test]
    fn the_page_says_that_the_text_holds_more_dumps_than_the_one_shown(cx: &mut TestAppContext) {
        // The layout of CrashCatcher: "cC", 3 and 0; the flags; r0 to r12, sp, lr, pc, xPSR, msp, psp and the PSR of the
        // handler; then the fault registers at 0xe000ed28, five words.
        let hex = |words: &[u32]| words.iter().flat_map(|w| w.to_le_bytes()).map(|b| format!("{b:02X}")).collect::<String>();
        let dump = |pc: u32| {
            let regs = hex(&[0x0800_00dc, 0x0800_00bc, 0x706d_6574, 0, 5, 4, 0, 0, 0, 0, 0, 0, 0, 0x2000_4ff0, 0x0800_0077, pc, 0x2100_0000, 0x2000_4fd0, 0, 3]);
            format!("63430300\n00000000\n{regs}\n{}\n{}\n\nEnd of dump\n", hex(&[0xe000_ed28, 0xe000_ed3c]), hex(&[0x8200, 0x4000_0000, 8, 0x706d_6574, 0x706d_6574]))
        };
        let (a, b) = (dump(0x0800_0050), dump(0x0800_0052));
        let (dir, k, cx) = fault_of(cx, "fault-two-dumps", &format!("{a}{b}"));
        let copied = copy(cx);
        assert!(copied.contains("The text holds 1 more core dump. Only one of them is shown."), "copied: {copied:?}");
        let registers = k.read_with(cx, |k, _| k.crash.as_ref().expect("the page").registers());
        registers.update(cx, |r, cx| r.set_by_automation(&format!("{a}{a}"), cx));
        cx.run_until_parked();
        answered_as(&k, cx);
        let copied = copy(cx);
        assert!(copied.contains("Hard fault analysis") && !copied.contains("more core dump"), "copied: {copied:?}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Dumps beside the one that is opened: one of Zephyr as bytes ("ZE", version 2) and a log with one in it. The ELF, a log
    /// without a crash and the opened file itself do not count.
    #[gpui::test]
    fn the_page_says_that_the_folder_holds_more_dumps_than_the_one_shown(cx: &mut TestAppContext) {
        let (dir, k, cx) = fault_of(cx, "fault-folder-dumps", kernel::crash::sample::TEXT);
        let beside = |cx: &mut gpui::VisualTestContext| k.read_with(cx, |k, _| k.crash.as_ref().map_or(0, |c| c.more_beside()));
        assert!(beside(cx) == 0 && !drawn(cx, "dumps-beside"), "it is the only one yet");
        std::fs::write(dir.join("second.bin"), b"ZE\x02\0\x03\0\x05\0\0\0\0\0").unwrap();
        std::fs::write(dir.join("third.log"), "boot\nE: #CD:BEGIN#\nE: #CD:5a4502000300050000000000\nE: #CD:END#\n").unwrap();
        std::fs::write(dir.join("quiet.log"), "boot\ntemp: 21\n").unwrap();
        let (elf, text) = (dir.join("thermometer.elf"), dir.join("crash.txt"));
        k.update(cx, |k, cx| k.open_crash_with(&elf, Some(&text), cx));
        answered_as(&k, cx);
        assert_eq!(beside(cx), 2);
        assert!(drawn(cx, "dumps-beside"), "the page does not say that there are more");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The only other crash is in a log of 2 MiB, which is not read. The page said nothing about it.
    #[gpui::test]
    fn the_page_says_when_a_file_of_the_folder_was_too_large_to_look_at(cx: &mut TestAppContext) {
        let (dir, k, cx) = fault_of(cx, "fault-folder-large", kernel::crash::sample::TEXT);
        assert!(!drawn(cx, "dumps-beside"), "every file was looked at");
        std::fs::write(dir.join("long.log"), format!("{}E: #CD:BEGIN#\nE: #CD:5a4502000300050000000000\nE: #CD:END#\n", "temp: 21\n".repeat(240_000))).unwrap();
        let (elf, text) = (dir.join("thermometer.elf"), dir.join("crash.txt"));
        k.update(cx, |k, cx| k.open_crash_with(&elf, Some(&text), cx));
        answered_as(&k, cx);
        assert!(drawn(cx, "dumps-beside"), "the page does not say that a file was not looked at");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The ELF is built again while its answer is on the page. The answer goes by itself, and comes back from the new file with no
    /// press. Of an ELF that is gone nothing is copied as if it were still there.
    #[gpui::test]
    fn the_fault_page_answers_again_by_itself_when_the_elf_changes(cx: &mut TestAppContext) {
        let (dir, k, cx) = fault_of(cx, "fault-elf-changed", kernel::crash::sample::TEXT);
        let elf = dir.join("thermometer.elf");
        let line = |cx: &mut gpui::VisualTestContext| k.read_with(cx, |k, _| k.crash.as_ref().and_then(|c| c.answer_line()));
        let tick = |cx: &mut gpui::VisualTestContext| {
            cx.executor().advance_clock(crate::state::WATCH);
            cx.run_until_parked();
        };
        let first = line(cx).expect("an answer");
        tick(cx);
        assert_eq!(line(cx).as_deref(), Some(first.as_str()), "nothing changed, so the answer stays");
        let whole = std::fs::read(&elf).unwrap();
        std::fs::write(&elf, &whole[..whole.len() / 2]).unwrap();
        tick(cx);
        assert_eq!(line(cx), None, "the answer of the ELF of before is still there");
        assert_eq!(copy(cx), "before", "and it can still be copied");
        std::fs::write(&elf, &whole).unwrap();
        tick(cx);
        tick(cx);
        answered_as(&k, cx);
        assert_eq!(line(cx).as_deref(), Some(first.as_str()));
        std::fs::remove_file(&elf).unwrap();
        assert_eq!(copy(cx), "before", "a report from an ELF that is gone");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The save dialog stands open while the ELF is built again. The report is about the ELF of before, so it is not written.
    #[gpui::test]
    fn a_fault_report_is_not_written_when_the_elf_changed_behind_the_dialog(cx: &mut TestAppContext) {
        let (dir, k, cx) = fault_of(cx, "fault-dialog", kernel::crash::sample::TEXT);
        let (elf, to) = (dir.join("thermometer.elf"), dir.join("report.xlsx"));
        let save = |cx: &mut gpui::VisualTestContext, meanwhile: &dyn Fn()| {
            k.update(cx, |k, cx| k.keep_crash(quarter_kit::report::As::Excel, cx));
            cx.run_until_parked();
            meanwhile();
            cx.simulate_new_path_selection(|_| Some(to.clone()));
            cx.run_until_parked();
            k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone())).unwrap_or_default()
        };
        let said = save(cx, &|| {
            let mut again = std::fs::read(&elf).unwrap();
            again.extend([0; 16]);
            std::fs::write(&elf, again).unwrap();
        });
        assert_eq!(said, "Not saved: thermometer.elf changed on disk. Save the report again when the page has the new answer.");
        assert!(!to.exists(), "the report of the ELF of before was written");
        answered_as(&k, cx);
        let said = save(cx, &|| {});
        assert!(said.starts_with("Saved ") && to.exists(), "{said}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Another program holds the ELF for a moment, as an antivirus program does. Its time and size are the same after that.
    #[cfg(unix)]
    #[gpui::test]
    fn an_elf_that_was_locked_is_read_once_it_can_be_opened(cx: &mut TestAppContext) {
        use std::os::unix::fs::PermissionsExt;
        let (dir, k, cx) = fault_of(cx, "fault-elf-locked", kernel::crash::sample::TEXT);
        let elf = dir.join("thermometer.elf");
        let line = |cx: &mut gpui::VisualTestContext| k.read_with(cx, |k, _| k.crash.as_ref().and_then(|c| c.answer_line()));
        let first = line(cx).expect("an answer");
        let may = |mode| std::fs::set_permissions(&elf, std::fs::Permissions::from_mode(mode)).unwrap();
        may(0o000);
        let ready = |cx: &mut gpui::VisualTestContext| k.read_with(cx, |k, _| k.crash.as_ref().is_some_and(|c| c.ready()));
        // A user who can read everything has no locked file here.
        if std::fs::File::open(&elf).is_err() {
            k.update(cx, |k, cx| k.open_crash_with(&elf, None, cx));
            for _ in 0..3 {
                cx.executor().advance_clock(crate::state::WATCH);
                cx.run_until_parked();
            }
            assert!(!ready(cx), "an ELF that cannot be opened counts as open");
            may(0o644);
            cx.executor().advance_clock(crate::state::WATCH);
            cx.run_until_parked();
            answered_as(&k, cx);
            assert_eq!(line(cx).as_deref(), Some(first.as_str()));
        }
        may(0o644);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The fault page on the example ELF with these registers, once the answer is worked out.
    fn fault_of<'a>(cx: &'a mut TestAppContext, tag: &str, registers: &str) -> (PathBuf, gpui::Entity<Kernel>, &'a mut gpui::VisualTestContext) {
        let dir = project(tag);
        let (elf, text) = (dir.join("thermometer.elf"), dir.join("crash.txt"));
        std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/crash-sample/thermometer.elf"), &elf).unwrap();
        std::fs::write(&text, registers).unwrap();
        let (k, cx) = open(cx, &dir);
        k.update(cx, |k, cx| k.open_crash_with(&elf, Some(&text), cx));
        answered_as(&k, cx);
        assert!(k.read_with(cx, |k, _| k.at_crash), "the page about the fault is in front");
        (dir, k, cx)
    }

    /// Waits until the answer of the fault page is the one of the text that is there.
    fn answered_as(k: &gpui::Entity<Kernel>, cx: &mut gpui::VisualTestContext) {
        for _ in 0..20 {
            cx.executor().advance_clock(std::time::Duration::from_millis(200));
            cx.run_until_parked();
            if k.read_with(cx, |k, _| k.crash.as_ref().is_some_and(|c| c.ready())) {
                return;
            }
        }
        panic!("no answer about the fault");
    }

    /// The Debug panel below, with a line that the program wrote.
    fn debug_panel(k: &gpui::Entity<Kernel>, cx: &mut gpui::VisualTestContext, line: &str) {
        k.update(cx, |k, cx| {
            k.project.as_mut().expect("a project").debug.program_wrote(line);
            k.below = Some(crate::workspace::Below::Debug);
            cx.notify();
        });
        cx.run_until_parked();
    }

    /// Presses the key for "Copy the result as text" and gives what is on the clipboard then.
    fn copy(cx: &mut gpui::VisualTestContext) -> String {
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into())));
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-shift-c" } else { "ctrl-shift-c" });
        cx.run_until_parked();
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text())).unwrap_or_default()
    }

    /// The window on a folder with the ELF and the registers of the fault, once the answer names main.c.
    fn fault_page<'a>(cx: &'a mut TestAppContext, tag: &str) -> (PathBuf, gpui::Entity<Kernel>, &'a mut gpui::VisualTestContext) {
        let dir = project(tag);
        fault_files(&dir);
        std::fs::remove_dir_all(dir.join("src")).unwrap();
        let (k, cx) = open(cx, &dir);
        answered(&k, cx);
        (dir, k, cx)
    }

    /// The ELF of the article and the registers of its fault, put into a folder.
    fn fault_files(dir: &Path) -> (PathBuf, PathBuf) {
        let elf_at = dir.join("firmware.elf");
        std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/tests/crash/article-1.elf"), &elf_at).unwrap();
        let frame = "(gdb) p/a *frame\n$1 = {\n  r0 = 0x1 <g_pfnVectors+1>,\n  r1 = 0x200003c4 <ucHeap+604>,\n  r2 = 0x10000000,\n  r3 = 0xbadcafe,\n  r12 = 0x200001b8 <ucHeap+80>,\n  lr = 0x195 <prvQueuePingTask+52>,\n  return_address = 0x13a <trigger_crash+22>,\n  xpsr = 0x81000000\n}\n";
        let text = format!("(gdb) p/x *(uint32_t*)0xE000ED28\n$3 = 0x8200\n(gdb) svd/x SCB BFAR\nFields in SCB BFAR:\n\tBFAR:  0x0BADCAFE  Bus fault address\n{frame}");
        std::fs::write(dir.join("crash.txt"), text).unwrap();
        (elf_at, dir.join("crash.txt"))
    }

    /// Waits for the answer of the fault page, which names main.c.
    fn answered(k: &gpui::Entity<Kernel>, cx: &mut gpui::VisualTestContext) {
        let mut line = None;
        for _ in 0..20 {
            cx.executor().advance_clock(std::time::Duration::from_millis(200));
            cx.run_until_parked();
            line = k.read_with(cx, |k, _| k.crash.as_ref().and_then(|c| c.answer_line()));
            if line.as_deref().is_some_and(|l| l.contains("main.c")) {
                break;
            }
        }
        assert_eq!(line.as_deref(), Some("Precise bus fault on a load or store, address 0x0badcafe, in trigger_crash, main.c:123. Build not proven."));
    }
}

/// The keys of a terminal belong to the program in it. Ctrl+V did not paste in the terminal.
/// The editor's keys held in the whole window, so the paste went into the open file, and Ctrl+C stopped nothing.
#[cfg(all(test, unix))]
mod terminal_key_tests {
    use super::hands::*;
    use super::*;
    use crate::term_view::TermView;
    use crate::workspace::Below;
    use gpui::{ClipboardItem, Entity, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, TestAppContext, VisualTestContext};

    const M: &str = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };

    fn until(cx: &mut VisualTestContext, view: &Entity<TermView>, what: &str, ok: impl Fn(&TermView) -> bool) {
        for _ in 0..200 {
            cx.run_until_parked();
            if view.read_with(cx, |v, _| ok(v)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{what} never came: {:?}", view.read_with(cx, |v, _| v.screen_text()));
    }

    /// A project with notes.txt open in the editor and `cat` in a terminal that has the keyboard, with the keys of the program.
    fn start<'a>(cx: &'a mut TestAppContext, tag: &str) -> (PathBuf, Entity<Kernel>, Entity<TermView>, &'a mut VisualTestContext) {
        let dir = project(tag);
        let (k, cx) = open(cx, &dir);
        cx.executor().allow_parking();
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        k.update_in(cx, |k, w, cx| k.open_file(&dir.join("notes.txt"), w, cx));
        cx.run_until_parked();
        k.update_in(cx, |k, w, cx| k.run_line("Keys", "echo ready; cat", w, cx));
        let view = k.read_with(cx, |k, _| k.project.as_ref().unwrap().terms[0].view.clone());
        until(cx, &view, "the program", |v| v.screen_text().contains("ready"));
        assert!(cx.update(|w, cx| view.read(cx).focus.is_focused(w)), "the terminal has the keyboard");
        (dir, k, view, cx)
    }

    fn file_text(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> String {
        k.read_with(cx, |k, cx| k.editor().expect("notes.txt is open").read(cx).buffer.text().to_string())
    }

    fn clipboard(cx: &mut VisualTestContext) -> Option<String> {
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text()))
    }

    #[gpui::test]
    fn the_paste_key_pastes_in_the_terminal_and_not_in_the_open_file(cx: &mut TestAppContext) {
        let (dir, k, view, cx) = start(cx, "term-paste");
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("from_the_clipboard".into())));
        cx.simulate_keystrokes(&format!("{M}-v"));
        until(cx, &view, "the paste", |v| v.screen_text().contains("from_the_clipboard"));
        // The key with Shift, which many terminals use, still does the same.
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("_and_again".into())));
        cx.simulate_keystrokes(&format!("{}-v", if cfg!(target_os = "macos") { "cmd" } else { "ctrl-shift" }));
        until(cx, &view, "the second paste", |v| v.screen_text().contains("from_the_clipboard_and_again"));
        // Nor do the other keys of the editor reach a file that the person does not type in.
        for key in ["x", "z", "a", "f"] {
            cx.simulate_keystrokes(&format!("{M}-{key}"));
        }
        cx.run_until_parked();
        assert_eq!(file_text(&k, cx), "notes\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Ctrl+R searches what was typed before, Ctrl+W deletes a word, Ctrl+K the rest of the line. Kernel ran a task, closed the tab
    /// and opened its commands instead. The program must get every one, in each set of keys, and Kernel must do nothing.
    #[gpui::test]
    fn a_plain_ctrl_and_a_letter_is_for_the_shell(cx: &mut TestAppContext) {
        let (dir, k, old, cx) = start(cx, "term-shell");
        drop(old);
        k.update_in(cx, |k, w, cx| k.run_line("Raw", "stty raw -echo; echo ready; cat -v", w, cx));
        let view = k.read_with(cx, |k, _| k.project.as_ref().unwrap().terms.last().unwrap().view.clone());
        until(cx, &view, "the program", |v| v.screen_text().contains("ready"));
        let (terms, tabs) = k.read_with(cx, |k, _| k.project.as_ref().map(|p| (p.terms.len(), p.tabs.len())).unwrap());
        for key in ["ctrl-r", "ctrl-w", "ctrl-k", "ctrl-s", "ctrl-o", "ctrl-g", "ctrl-q", "ctrl-e", "ctrl-a", "ctrl-z"] {
            cx.simulate_keystrokes(key);
        }
        until(cx, &view, "all ten keys, in their order", |v| v.screen_text().replace('\n', "").contains("^R^W^K^S^O^G^Q^E^A^Z"));
        assert_eq!(k.read_with(cx, |k, _| k.project.as_ref().map(|p| (p.terms.len(), p.tabs.len())).unwrap()), (terms, tabs), "a task ran, or a tab closed");
        assert_eq!(file_text(&k, cx), "notes\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Ctrl+Shift+C, and the older Ctrl+Insert and Shift+Insert.
    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn the_other_keys_that_copy_and_paste(cx: &mut TestAppContext) {
        let (dir, k, view, cx) = start(cx, "term-insert");
        let row = view.read_with(cx, |v, _| v.screen_text()).lines().position(|l| l.trim() == "ready").expect("a line that says ready");
        let position = view.read_with(cx, |v, _| v.cell_center(row, 2)).expect("the screen was drawn");
        for key in ["ctrl-shift-c", "ctrl-insert"] {
            cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("before".into())));
            cx.simulate_event(MouseDownEvent { button: MouseButton::Left, position, modifiers: Modifiers::none(), click_count: 2, first_mouse: false });
            cx.simulate_event(MouseUpEvent { button: MouseButton::Left, position, modifiers: Modifiers::none(), click_count: 2 });
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            assert_eq!(clipboard(cx).as_deref(), Some("ready"), "{key}");
        }
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("by_insert".into())));
        cx.simulate_keystrokes("shift-insert");
        until(cx, &view, "the paste", |v| v.screen_text().contains("by_insert"));
        assert_eq!(file_text(&k, cx), "notes\n");
        // In the editor the same keys copy, cut and paste its text.
        k.update_in(cx, |k, w, cx| { let e = k.editor().unwrap(); w.focus(&e.read(cx).focus.clone(), cx); });
        cx.simulate_keystrokes("ctrl-a ctrl-insert end shift-insert");
        assert_eq!(file_text(&k, cx), "notes\nnotes\n");
        cx.simulate_keystrokes("ctrl-a shift-delete");
        assert_eq!((file_text(&k, cx).as_str(), clipboard(cx).as_deref()), ("", Some("notes\nnotes\n")));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[gpui::test]
    fn paste_and_copy_of_the_edit_menu_go_to_the_terminal_that_has_the_keyboard(cx: &mut TestAppContext) {
        let (dir, k, view, cx) = start(cx, "term-menu");
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("by_the_menu".into())));
        for id in ["edit.paste", "edit.cut", "edit.undo"] {
            k.update_in(cx, |k, w, cx| k.run_command(id, w, cx));
        }
        until(cx, &view, "the paste", |v| v.screen_text().contains("by_the_menu"));
        assert_eq!(clipboard(cx).as_deref(), Some("by_the_menu"), "cut took nothing");
        assert_eq!(file_text(&k, cx), "notes\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// With text selected Ctrl+C copies it and the program runs on. With none it stops the program. (A Mac has Cmd+C to copy, and
    /// there Ctrl+C always stops.)
    #[gpui::test]
    fn ctrl_c_copies_what_is_selected_and_stops_the_program_when_nothing_is(cx: &mut TestAppContext) {
        let (dir, k, view, cx) = start(cx, "term-stop");
        let (row, _) = view.read_with(cx, |v, _| v.screen_text()).lines().enumerate().find(|(_, l)| l.trim() == "ready").map(|(i, l)| (i, l.to_string())).expect("a line that says ready");
        let position = view.read_with(cx, |v, _| v.cell_center(row, 2)).expect("the screen was drawn");
        cx.simulate_event(MouseDownEvent { button: MouseButton::Left, position, modifiers: Modifiers::none(), click_count: 2, first_mouse: false });
        cx.simulate_event(MouseUpEvent { button: MouseButton::Left, position, modifiers: Modifiers::none(), click_count: 2 });
        cx.simulate_keystrokes(&format!("{M}-c"));
        cx.run_until_parked();
        assert_eq!(clipboard(cx).as_deref(), Some("ready"));
        assert!(view.read_with(cx, |v, _| v.is_running()), "copying stopped the program");
        cx.simulate_keystrokes("ctrl-c");
        until(cx, &view, "the end of the program", |v| !v.is_running());
        assert_eq!(clipboard(cx).as_deref(), Some("ready"), "stopping copied something");
        assert_eq!(file_text(&k, cx), "notes\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    const COPY: &str = if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-shift-c" };

    /// A terminal that says `ready` on its first line, and then draws its screen again each time it is sent a line: first
    /// that line with the same text (ESC [K), then the whole screen with the same text (ESC [2J), then the line with other
    /// text. So draws the console of Windows, and so does a program that keeps its screen up to date.
    fn redrawing<'a>(cx: &'a mut TestAppContext, tag: &str) -> (PathBuf, Entity<TermView>, &'a mut VisualTestContext) {
        let dir = project(tag);
        let (k, cx) = open(cx, &dir);
        cx.executor().allow_parking();
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        let program = r"printf '\033[H\033[2Jready\r\n'; read a; printf '\033[1;1Hready\033[K\033[3;1Hone'; read b; printf '\033[H\033[2Jready\r\n\r\ntwo'; read c; printf '\033[1;1Hother\033[K\033[3;1Hthree'; cat";
        k.update_in(cx, |k, w, cx| k.run_line("Draws", program, w, cx));
        let view = k.read_with(cx, |k, _| k.project.as_ref().unwrap().terms[0].view.clone());
        until(cx, &view, "the word", |v| v.screen_text().starts_with("ready"));
        (dir, view, cx)
    }

    fn draw_again(cx: &mut VisualTestContext, view: &Entity<TermView>, says: &str) {
        view.update(cx, |v, _| v.paste("\n"));
        until(cx, view, says, |v| v.screen_text().contains(says));
    }

    fn double_click(cx: &mut VisualTestContext, view: &Entity<TermView>) {
        let position = view.read_with(cx, |v, _| v.cell_center(0, 2)).expect("the screen was drawn");
        cx.simulate_event(MouseDownEvent { button: MouseButton::Left, position, modifiers: Modifiers::none(), click_count: 2, first_mouse: false });
        cx.simulate_event(MouseUpEvent { button: MouseButton::Left, position, modifiers: Modifiers::none(), click_count: 2 });
    }

    fn set_clipboard(cx: &mut VisualTestContext, text: &str) {
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())));
    }

    /// The maintainer could not copy from the terminal on Windows: a line that was cleared, to be drawn with the same text, took the
    /// selection with it, and the copy key had nothing.
    #[gpui::test]
    fn a_selection_stays_when_the_program_draws_the_same_text_again(cx: &mut TestAppContext) {
        let (dir, view, cx) = redrawing(cx, "term-redraw");
        for says in ["one", "two"] {
            set_clipboard(cx, "before");
            double_click(cx, &view);
            draw_again(cx, &view, says);
            assert_eq!(view.read_with(cx, |v, _| v.highlighted()), "ready", "the highlight after {says}");
            cx.simulate_keystrokes(COPY);
            assert_eq!(clipboard(cx).as_deref(), Some("ready"), "the copy after {says}");
            assert!(view.read_with(cx, |v, _| v.highlighted().is_empty() && v.selected_text().is_none()), "the copy left it marked");
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[gpui::test]
    fn right_click_and_ctrl_c_copy_after_the_screen_was_drawn_again(cx: &mut TestAppContext) {
        let (dir, view, cx) = redrawing(cx, "term-redraw-right");
        set_clipboard(cx, "before");
        double_click(cx, &view);
        draw_again(cx, &view, "one");
        let position = view.read_with(cx, |v, _| v.cell_center(0, 2)).unwrap();
        cx.simulate_event(MouseDownEvent { button: MouseButton::Right, position, modifiers: Modifiers::none(), click_count: 1, first_mouse: false });
        cx.run_until_parked();
        assert_eq!(clipboard(cx).as_deref(), Some("ready"), "right click");
        set_clipboard(cx, "before");
        double_click(cx, &view);
        draw_again(cx, &view, "two");
        cx.simulate_keystrokes(&format!("{M}-c"));
        cx.run_until_parked();
        assert_eq!(clipboard(cx).as_deref(), Some("ready"), "{M}-c");
        assert!(view.read_with(cx, |v, _| v.is_running()), "the copy stopped the program");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The hand is still down when the line under it is cleared: the drag goes on from where it began.
    #[gpui::test]
    fn a_drag_goes_on_when_the_program_clears_the_line_under_it(cx: &mut TestAppContext) {
        let (dir, view, cx) = redrawing(cx, "term-redraw-drag");
        let at = |cx: &mut VisualTestContext, col| view.read_with(cx, |v, _| v.cell_center(0, col)).expect("the screen was drawn");
        let (from, to) = (at(cx, 0), at(cx, 4));
        set_clipboard(cx, "before");
        cx.simulate_event(MouseDownEvent { button: MouseButton::Left, position: from, modifiers: Modifiers::none(), click_count: 1, first_mouse: false });
        draw_again(cx, &view, "one");
        cx.simulate_event(MouseMoveEvent { position: to, pressed_button: Some(MouseButton::Left), modifiers: Modifiers::none() });
        cx.simulate_event(MouseUpEvent { button: MouseButton::Left, position: to, modifiers: Modifiers::none(), click_count: 1 });
        assert_eq!(view.read_with(cx, |v, _| v.highlighted()), "ready");
        cx.simulate_keystrokes(COPY);
        assert_eq!(clipboard(cx).as_deref(), Some("ready"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Other text in its place is not what was marked: nothing stays marked, and Ctrl+C stops the program.
    #[gpui::test]
    fn a_selection_goes_when_other_text_takes_its_place(cx: &mut TestAppContext) {
        let (dir, view, cx) = redrawing(cx, "term-redraw-other");
        draw_again(cx, &view, "one");
        draw_again(cx, &view, "two");
        set_clipboard(cx, "before");
        double_click(cx, &view);
        assert_eq!(view.read_with(cx, |v, _| v.highlighted()), "ready");
        draw_again(cx, &view, "three");
        assert_eq!(view.read_with(cx, |v, _| (v.highlighted(), v.selected_text())), (String::new(), None));
        cx.simulate_keystrokes("ctrl-c");
        until(cx, &view, "the end of the program", |v| !v.is_running());
        assert_eq!(clipboard(cx).as_deref(), Some("before"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// On a Mac a program that types for the person (dictation, a text expander, automation) sends a key with the code of `a`
    /// and text of its own. gpui names the key from the code, so the terminal got "aaaa" for "echo".
    #[gpui::test]
    fn text_that_another_program_types_arrives_as_it_is(cx: &mut TestAppContext) {
        crate::term_view::text_as_on_a_mac();
        let (dir, k, view, cx) = start(cx, "term-typed");
        for text in ["echo", " alpha"] {
            // The key as gpui's code for the Mac makes it of such an event.
            let keystroke = gpui::Keystroke { modifiers: Modifiers::none(), key: "a".into(), key_char: Some("a".into()) };
            let key = gpui::KeyDownEvent { keystroke, is_held: false, prefer_character_input: false };
            // What nothing took, macOS then types, with the text of the event.
            if cx.update(|w, cx| w.dispatch_event(gpui::PlatformInput::KeyDown(key), cx)).propagate {
                view.update(cx, |v, cx| v.typed(text, cx));
            }
        }
        until(cx, &view, "the words", |v| v.screen_text().contains("echo alpha"));
        // A key that a person presses arrives too, and once.
        cx.simulate_keystrokes("x shift-y enter");
        until(cx, &view, "the keys", |v| v.screen_text().contains("echo alphaxY"));
        assert!(!view.read_with(cx, |v, _| v.screen_text()).contains("xx"), "typed twice");
        assert_eq!(file_text(&k, cx), "notes\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A terminal that printed the numbers 1001 to 1300 and then waits. More than fits, so the first are up in the history.
    fn numbers<'a>(cx: &'a mut TestAppContext, tag: &str) -> (PathBuf, Entity<TermView>, &'a mut VisualTestContext) {
        let dir = project(tag);
        let (k, cx) = open(cx, &dir);
        cx.executor().allow_parking();
        cx.update(|_, cx| crate::bind(&crate::keys(cx), cx));
        k.update_in(cx, |k, w, cx| k.run_line("Numbers", "seq 1001 1300; cat", w, cx));
        let view = k.read_with(cx, |k, _| k.project.as_ref().unwrap().terms[0].view.clone());
        until(cx, &view, "the last number", |v| v.screen_text().contains("1300"));
        (dir, view, cx)
    }

    /// The first number on the screen, and the row that a number is in.
    fn first_number(cx: &mut VisualTestContext, view: &Entity<TermView>) -> u32 {
        view.read_with(cx, |v, _| v.screen_text()).lines().find_map(|l| l.trim().parse().ok()).expect("a number")
    }

    fn row_of(cx: &mut VisualTestContext, view: &Entity<TermView>, n: u32) -> usize {
        view.read_with(cx, |v, _| v.screen_text()).lines().position(|l| l.trim() == n.to_string()).expect("the number is on the screen")
    }

    fn cell(cx: &mut VisualTestContext, view: &Entity<TermView>, row: usize, col: usize) -> gpui::Point<gpui::Pixels> {
        view.read_with(cx, |v, _| v.cell_center(row, col)).expect("the screen was drawn")
    }

    /// Time goes by while the person holds the mouse still.
    fn hold(cx: &mut VisualTestContext, ms: u64) {
        for _ in 0..ms / 10 {
            cx.executor().advance_clock(std::time::Duration::from_millis(10));
            cx.run_until_parked();
        }
    }

    fn numbers_in(text: &str) -> Vec<u32> {
        text.split_whitespace().map(|w| w.parse().unwrap_or_else(|_| panic!("not a number: {w}"))).collect()
    }

    /// Pulling the pointer past the edge while selecting did not scroll.
    #[gpui::test]
    fn a_selection_pulled_past_the_edge_scrolls_and_grows(cx: &mut TestAppContext) {
        let (dir, view, cx) = numbers(cx, "term-pull");
        let top = first_number(cx, &view);
        // From the end of the third number, up and out over the top edge, and then the hand is still.
        let (from, mut out) = (cell(cx, &view, 2, 3), cell(cx, &view, 0, 0));
        assert_eq!(row_of(cx, &view, top + 2), 2, "the numbers begin on the first row");
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        out.y -= gpui::px(40.);
        cx.simulate_mouse_move(out, MouseButton::Left, Modifiers::none());
        hold(cx, 1000);
        let seen = first_number(cx, &view);
        assert!(seen + 5 < top, "the screen did not scroll up: {top} is now {seen}");
        let got = numbers_in(&view.read_with(cx, |v, _| v.selected_text()).expect("a selection"));
        assert_eq!(got, (seen..=top + 2).collect::<Vec<_>>(), "every number from the edge to where it began");
        // Back inside it stands still, and after the button is let go too.
        let inside = cell(cx, &view, 3, 0);
        cx.simulate_mouse_move(inside, MouseButton::Left, Modifiers::none());
        let still = first_number(cx, &view);
        hold(cx, 500);
        assert_eq!(first_number(cx, &view), still);
        cx.simulate_mouse_move(out, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(out, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let still = first_number(cx, &view);
        hold(cx, 500);
        assert_eq!(first_number(cx, &view), still, "it scrolls on after the button was let go");
        // And down again, past the lower edge, to the end.
        let from = cell(cx, &view, 0, 0);
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        let rows = view.read_with(cx, |v, _| v.screen_text()).lines().count();
        let mut out = cell(cx, &view, rows - 1, 3);
        out.y += gpui::px(40.);
        cx.simulate_mouse_move(out, MouseButton::Left, Modifiers::none());
        hold(cx, 3000);
        cx.simulate_mouse_up(out, MouseButton::Left, Modifiers::none());
        let got = numbers_in(&view.read_with(cx, |v, _| v.selected_text()).expect("a selection"));
        assert_eq!(got, (still..=1300).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A right click on marked text did not copy it. As in the terminals of Windows: a right click copies
    /// what is marked, and pastes when nothing is.
    #[gpui::test]
    fn a_right_click_copies_what_is_marked_and_pastes_when_nothing_is(cx: &mut TestAppContext) {
        let (dir, view, cx) = numbers(cx, "term-right");
        let n = first_number(cx, &view) + 1;
        let row = row_of(cx, &view, n);
        let (a, b) = (cell(cx, &view, row, 0), cell(cx, &view, row + 1, 3));
        cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(b, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(b, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_down(a, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(a, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(clipboard(cx).as_deref(), Some(format!("{n}\n{}", n + 1).as_str()));
        assert!(!view.read_with(cx, |v, _| v.screen_text()).contains(&format!("{n}{}", n + 1)), "the same click pasted too");
        if cfg!(not(target_os = "macos")) {
            cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("by_right_click".into())));
            cx.simulate_mouse_down(a, MouseButton::Right, Modifiers::none());
            until(cx, &view, "the paste", |v| v.screen_text().contains("by_right_click"));
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Find in the terminal: the newest hit first, Enter goes up to older ones and brings them on the screen, what is typed in the
    /// box never reaches the program, and Escape gives the keyboard back with the hit still selected.
    #[gpui::test]
    fn find_in_the_terminal_and_the_top_and_the_end(cx: &mut TestAppContext) {
        let (dir, view, cx) = numbers(cx, "term-find");
        let selected = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.selected_text());
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-f" } else { "ctrl-shift-f" });
        cx.simulate_input("99");
        cx.run_until_parked();
        assert_eq!((selected(cx).as_deref(), row_of(cx, &view, 1299) > 0), (Some("99"), true), "1299 is the newest");
        cx.simulate_keystrokes("enter enter");
        cx.run_until_parked();
        assert_eq!(selected(cx).as_deref(), Some("99"));
        row_of(cx, &view, 1099);
        assert!(!view.read_with(cx, |v, _| v.screen_text()).lines().any(|l| l.trim() == "99"), "the box typed into the program");
        cx.simulate_keystrokes("shift-enter");
        cx.run_until_parked();
        row_of(cx, &view, 1199);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.update(|w, cx| view.read(cx).focus.is_focused(w)), "the terminal has the keyboard again");
        assert_eq!(selected(cx).as_deref(), Some("99"));
        cx.simulate_keystrokes("ctrl-shift-home");
        cx.run_until_parked();
        assert!(first_number(cx, &view) <= 1002, "the top");
        cx.simulate_keystrokes("ctrl-shift-end");
        cx.run_until_parked();
        row_of(cx, &view, 1300);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Ctrl+Tab goes round the terminals while one has the keyboard, and round the tabs when the editor has it. Ctrl+Shift+T opens
    /// a terminal there, and here the tab that was closed, with its cursor.
    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn keys_for_terminals_and_tabs(cx: &mut TestAppContext) {
        let (dir, k, _view, cx) = start(cx, "term-tabs");
        let shown = |cx: &mut VisualTestContext| k.read_with(cx, |k, _| (k.project.as_ref().unwrap().terms.len(), k.below));
        cx.simulate_keystrokes("ctrl-shift-t");
        cx.run_until_parked();
        assert_eq!(shown(cx), (2, Some(Below::Term(1))));
        cx.simulate_keystrokes("ctrl-tab");
        cx.run_until_parked();
        assert_eq!(shown(cx), (2, Some(Below::Term(0))), "around at the end");
        cx.simulate_keystrokes("ctrl-shift-tab");
        cx.run_until_parked();
        assert_eq!(shown(cx), (2, Some(Below::Term(1))));

        k.update_in(cx, |k, w, cx| {
            let e = k.editor().unwrap().clone();
            e.update(cx, |e, cx| e.go_to(0, 3, cx));
            w.focus(&e.read(cx).focus.clone(), cx);
        });
        cx.simulate_keystrokes("ctrl-w");
        cx.run_until_parked();
        let tabs = |cx: &mut VisualTestContext| k.read_with(cx, |k, _| k.project.as_ref().unwrap().tabs.iter().map(|t| t.path.clone()).collect::<Vec<_>>());
        assert_eq!(tabs(cx), Vec::<PathBuf>::new());
        cx.simulate_keystrokes("ctrl-shift-t");
        cx.run_until_parked();
        assert_eq!(tabs(cx), [dir.join("notes.txt")]);
        assert_eq!(k.read_with(cx, |k, cx| k.editor().unwrap().read(cx).cursor().col), 3);
        assert_eq!(shown(cx).0, 2, "and no terminal was opened");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The rest of what a hand expects: Shift+click makes the selection longer, a click that shakes a little marks nothing (or
    /// Ctrl+C would copy one letter and stop nothing), Shift+Page Up looks back, and a key that is typed comes back down.
    #[gpui::test]
    fn shift_click_a_shaky_click_and_looking_back(cx: &mut TestAppContext) {
        let (dir, view, cx) = numbers(cx, "term-rest");
        let n = first_number(cx, &view) + 1;
        let row = row_of(cx, &view, n);
        let (a, b) = (cell(cx, &view, row, 0), cell(cx, &view, row + 2, 3));
        cx.simulate_click(a, Modifiers::none());
        cx.simulate_click(b, Modifiers { shift: true, ..Modifiers::none() });
        assert_eq!(view.read_with(cx, |v, _| v.selected_text()).as_deref(), Some(format!("{n}\n{}\n{}", n + 1, n + 2).as_str()));
        cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(a + gpui::point(gpui::px(1.), gpui::px(1.)), MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(a, MouseButton::Left, Modifiers::none());
        assert_eq!(view.read_with(cx, |v, _| v.selected_text()), None);
        let top = first_number(cx, &view);
        cx.simulate_keystrokes("shift-pageup");
        cx.run_until_parked();
        let back = first_number(cx, &view);
        assert!(back < top && back + 60 > top, "{top} is now {back}");
        cx.simulate_keystrokes("shift-pagedown");
        cx.run_until_parked();
        assert_eq!(first_number(cx, &view), top);
        cx.simulate_keystrokes("shift-pageup");
        cx.simulate_keystrokes("x");
        until(cx, &view, "the end of the output", |v| v.screen_text().contains("1300"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

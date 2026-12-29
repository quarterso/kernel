//! Search everywhere finds the code of the project: its functions and types, and the lines that hold what was typed.
//! The open files answer at once. The disk and the language servers answer a moment later, away from the window.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Context, prelude::*};
use quarter_code::syntax::{Language, symbols};
use quarter_search::{FileIndex, TextHit, TextQuery, search_text};

use crate::state::Kernel;
use crate::workspace::Found;

/// The rows that the box draws at once.
pub const SEEN: usize = 12;
/// The most rows of functions and types, and of lines.
const SYMBOLS: usize = 20;
const TEXTS: usize = 20;
/// The same when commands or repositories match too.
const BESIDE: usize = 5;
/// The rows on screen that are held for commands and repositories.
const HELD: usize = 3;
/// The most files above the code, and how many of them come before the code gets any room beside commands.
const FILES_ABOVE: usize = 8;
const FILES_FIRST: usize = 5;
/// The lines read for a match, the files of those lines that are read for their names, and the largest of them.
const LINES: usize = 2000;
const OUTLINED: usize = 200;
const LARGEST: u64 = 1024 * 1024;

/// A function or a type, by its file from the root of the project and its line from 0.
#[derive(Clone)]
struct Def {
    name: String,
    path: String,
    line: usize,
}

/// What is known so far for the words in the box. New words make a new one, and the old work stops.
pub struct Looking {
    typed: String,
    files: Vec<Found>,
    below: Vec<Found>,
    open: Vec<Def>,
    disk: Vec<Def>,
    server: Vec<Def>,
    lines: Vec<TextHit>,
    waiting: usize,
    stop: Arc<AtomicBool>,
}

impl Drop for Looking {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn holds(text: &str, low: &str) -> bool {
    text.to_lowercase().contains(low)
}

/// Where the typed words stand in a title, for the letters that are marked.
fn marks(title: &str, typed: &str) -> Vec<usize> {
    title.to_ascii_lowercase().find(&typed.to_ascii_lowercase()).map(|i| (i..i + typed.len()).collect()).unwrap_or_default()
}

/// A line as the title of a row: no space around it, and a match far to the right is brought into view.
fn shown(hit: &TextHit) -> String {
    let at = hit.ranges.first().map_or(0, |r| r.start);
    let mut from = if at > 40 { at - 20 } else { 0 };
    while !hit.line_text.is_char_boundary(from) {
        from -= 1;
    }
    let words = hit.line_text[from..].trim().replace('\t', " ");
    if from > 0 { format!("…{words}") } else { words }
}

/// How many files, names and lines stand in `room` rows. Files come first, names and lines take turns for what
/// is left, and files get what the code does not use.
fn shares(room: usize, files: usize, names: usize, lines: usize) -> [usize; 3] {
    let code = room - files.min(FILES_FIRST);
    let lines = lines.min((code / 2).max(code.saturating_sub(names)));
    let names = names.min(code - lines);
    [files.min(room - names - lines), names, lines]
}

impl Looking {
    /// Whether an answer is still on its way.
    pub fn busy(&self) -> bool {
        self.waiting > 0
    }

    /// Files, functions and types, lines, then commands and repositories. What does not fit on screen above the
    /// commands comes after them.
    pub fn rows(&self) -> Vec<Found> {
        let low = self.typed.to_lowercase();
        // What a server names is not named a second time by the outline.
        let named: HashSet<(&str, &str)> = self.server.iter().map(|d| (d.path.as_str(), d.name.as_str())).collect();
        let outline = self.open.iter().chain(&self.disk).filter(|d| !named.contains(&(d.path.as_str(), d.name.as_str())));
        let mut defs: Vec<&Def> = self.server.iter().chain(outline).collect();
        defs.sort_by_cached_key(|d| {
            let name = d.name.to_lowercase();
            (if name == low { 0 } else if name.starts_with(&low) { 1 } else { 2 }, d.path.clone(), d.line)
        });
        defs.dedup_by(|a, b| a.path == b.path && a.line == b.line && a.name == b.name);
        let beside = !self.below.is_empty();
        defs.truncate(if beside { BESIDE } else { SYMBOLS });
        let at: HashSet<(&str, u64)> = defs.iter().map(|d| (d.path.as_str(), d.line as u64 + 1)).collect();
        let lines: Vec<&TextHit> = self.lines.iter().filter(|h| !at.contains(&(h.path.as_str(), h.line))).take(if beside { BESIDE } else { TEXTS }).collect();

        let mut files = self.files.clone();
        let mut names: Vec<Found> = defs.into_iter().map(|d| Found::Def { name: d.name.clone(), path: d.path.clone(), line: d.line, marks: marks(&d.name, &self.typed) }).collect();
        let mut lines: Vec<Found> = lines
            .into_iter()
            .map(|h| {
                let words = shown(h);
                let marks = marks(&words, &self.typed);
                // The editor counts a column in bytes. A line cut at the left keeps the count of the search.
                let col = h.ranges.first().filter(|_| !h.cut_before).map_or(h.col, |r| r.start + 1);
                Found::Text { words, path: h.path.clone(), line: h.line as usize, col, marks }
            })
            .collect();

        let mut fit = [files.len(), names.len(), lines.len()];
        if !names.is_empty() || !lines.is_empty() {
            fit[0] = fit[0].min(FILES_ABOVE);
            if beside {
                fit = shares(SEEN - self.below.len().min(HELD), fit[0], fit[1], fit[2]);
            }
        }
        let later = [files.split_off(fit[0]), names.split_off(fit[1]), lines.split_off(fit[2])].concat();
        [files, names, lines, self.below.clone(), later].concat()
    }
}

/// The names that hold the words, in the files where a line holds them.
fn outlines(root: &Path, files: Vec<String>, low: &str, stop: &AtomicBool) -> Vec<Def> {
    let mut out = vec![];
    for path in files.into_iter().take(OUTLINED) {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let full = root.join(&path);
        if !std::fs::metadata(&full).is_ok_and(|m| m.is_file() && m.len() <= LARGEST) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&full) else { continue };
        let language = Language::detect(&full, text.lines().next().unwrap_or_default());
        out.extend(symbols(language, &text).into_iter().filter(|s| holds(&s.name, low)).map(|s| Def { name: s.name, path: path.clone(), line: s.line }));
    }
    out
}

/// What a language server named, kept to the files of the project.
fn of_project(found: Vec<quarter_lsp::WorkspaceSymbol>, root: &Path, index: Option<&FileIndex>, low: &str) -> Vec<Def> {
    let real = kernel::place::real(root).unwrap_or_else(|_| root.to_path_buf());
    found
        .into_iter()
        .filter(|s| holds(&s.name, low))
        .filter_map(|s| {
            let at: &PathBuf = &s.location.path;
            let path = at.strip_prefix(root).or_else(|_| at.strip_prefix(&real)).ok()?.to_string_lossy().replace('\\', "/");
            index.is_none_or(|i| i.files().binary_search(&path).is_ok()).then(|| Def { name: s.name, path, line: s.location.range.start.line as usize })
        })
        .collect()
}

impl Kernel {
    /// Starts looking through the code for `typed`. `files` and `below` are the rows that are known already. None
    /// without a project.
    pub(crate) fn look_in_code(&mut self, typed: &str, files: Vec<Found>, below: Vec<Found>, cx: &mut Context<Self>) -> Option<Looking> {
        let p = self.project.as_ref()?;
        let root = p.root.clone();
        let low = typed.to_lowercase();
        let stop = Arc::new(AtomicBool::new(false));
        let mut open = vec![];
        let mut outlined = HashSet::new();
        for e in p.tabs.iter().filter_map(|t| t.editor.as_ref()) {
            let e = e.read(cx);
            let Some(path) = p.relative(&e.path).filter(|_| !e.symbols.is_empty()) else { continue };
            open.extend(e.symbols.iter().filter(|s| holds(&s.name, &low)).map(|s| Def { name: s.name.clone(), path: path.clone(), line: s.line }));
            outlined.insert(path);
        }
        let mut waiting = 0;

        for server in p.servers.namers() {
            let (send, recv) = async_channel::bounded(1);
            server.workspace_symbols(typed, move |r| {
                let _ = send.try_send(r);
            });
            waiting += 1;
            let (root, index, low, stop) = (root.clone(), p.index.clone(), low.clone(), stop.clone());
            cx.spawn(async move |this, cx| {
                let found = recv.recv().await;
                let defs = cx
                    .background_spawn(async move {
                        match found {
                            Ok(Ok(found)) => of_project(found, &root, index.as_deref(), &low),
                            _ => vec![],
                        }
                    })
                    .await;
                this.update(cx, |k, cx| {
                    k.add_to_search(&stop, cx, |l| {
                        l.server.extend(defs);
                        l.waiting -= 1;
                    })
                })
                .ok();
            })
            .detach();
        }

        // One letter is in every file.
        if typed.chars().count() >= 2 {
            waiting += 1;
            let exclude = p.setup.as_ref().map(|s| s.excluded()).unwrap_or_default();
            let query = TextQuery { text: typed.to_string(), exclude, limit: LINES, ..Default::default() };
            let (root, low, stop) = (root.clone(), low.clone(), stop.clone());
            cx.spawn(async move |this, cx| {
                let (from, cancel) = (root.clone(), stop.clone());
                let lines = cx
                    .background_spawn(async move {
                        let mut lines = vec![];
                        // A search that cannot run finds no line. Search in all files says why.
                        let _ = search_text(&from, &query, &cancel, |h| lines.push(h));
                        lines
                    })
                    .await;
                let mut files: Vec<String> = lines.iter().map(|h| h.path.clone()).filter(|p| !outlined.contains(p)).collect();
                files.dedup();
                if this.update(cx, |k, cx| k.add_to_search(&stop, cx, |l| l.lines = lines)).is_err() {
                    return;
                }
                let cancel = stop.clone();
                let defs = cx.background_spawn(async move { outlines(&root, files, &low, &cancel) }).await;
                this.update(cx, |k, cx| {
                    k.add_to_search(&stop, cx, |l| {
                        l.disk = defs;
                        l.waiting -= 1;
                    })
                })
                .ok();
            })
            .detach();
        }

        Some(Looking { typed: typed.to_string(), files, below, open, disk: vec![], server: vec![], lines: vec![], waiting, stop })
    }

    /// Puts an answer into the box, if the words it was asked for still stand there. The picked row stays picked.
    fn add_to_search(&mut self, stop: &Arc<AtomicBool>, cx: &mut Context<Self>, add: impl FnOnce(&mut Looking)) {
        let Some(f) = &mut self.finder else { return };
        let Some(l) = f.looking.as_mut().filter(|l| Arc::ptr_eq(&l.stop, stop)) else { return };
        add(l);
        let rows = l.rows();
        // The first row stands for "the best one", so it stays the first.
        f.at = if f.at == 0 { 0 } else { f.rows.get(f.at).and_then(|on| rows.iter().position(|r| r == on)).unwrap_or(0) };
        f.rows = rows;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use gpui::{Entity, TestAppContext, VisualTestContext};
    use quarter_code::Pos;

    use crate::filejobs::hands::*;
    use crate::state::Kernel;
    use crate::workspace::Found;

    const TABLE: &str = "#define SLOTS 16\n\nstruct table { const char *keys[SLOTS]; };\n\nstatic unsigned hash(const char *s)\n{\n    unsigned h = 0;\n    while (*s)\n        h = h * 31 + (unsigned char)*s++;\n    return h % SLOTS;\n}\n\nint save_table(struct table *t, const char *key)\n{\n    t->keys[hash(key)] = key;\n    return 1;\n}\n";
    const MAIN: &str = "struct table;\nint save_table(struct table *t, const char *key);\n\nint main(void)\n{\n    return save_table(0, \"x\");\n}\n";

    fn code(tag: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = project(tag);
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        dir
    }

    fn done(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Runs the window's own work, and what it does away from the window, until `until` holds.
    fn wait(cx: &mut VisualTestContext, tenths: u32, mut until: impl FnMut(&mut VisualTestContext) -> bool) -> bool {
        cx.executor().allow_parking();
        for _ in 0..tenths {
            cx.run_until_parked();
            if until(cx) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    /// What the window gives a screen reader: a test cannot read pixels.
    fn tree(cx: &mut VisualTestContext) -> serde_json::Value {
        cx.simulate_accessibility_activation();
        cx.run_until_parked();
        cx.update(|w, _| w.refresh());
        cx.run_until_parked();
        let json = cx.update(|w, _| w.debug_a11y_tree_json()).expect("an accessibility tree");
        serde_json::from_str(&json).unwrap()
    }

    /// Every name in the window.
    fn words(cx: &mut VisualTestContext) -> Vec<String> {
        tree(cx)["nodes"].as_object().expect("nodes").values().filter_map(|n| n["aria"]["label"].as_str()).map(String::from).collect()
    }

    /// The rows that the box draws, from the top: what a person sees without moving.
    fn seen(cx: &mut VisualTestContext) -> Vec<String> {
        let v = tree(cx);
        let nodes = &v["nodes"];
        let of_box = |n: &&serde_json::Value| n["aria"]["role"] == "Dialog" && n["aria"]["label"] == "Search everywhere";
        let open = nodes.as_object().expect("nodes").values().find(of_box).expect("the box is open");
        let rows = open["children"].as_array().into_iter().flatten().filter_map(|id| nodes.get(id.as_str()?));
        rows.filter(|n| n["aria"]["role"] == "ListItem").filter_map(|n| n["aria"]["label"].as_str()).map(String::from).collect()
    }

    /// Types into the box and waits until every answer is in. Gives all rows, and the rows on screen.
    fn all_in(k: &Entity<Kernel>, cx: &mut VisualTestContext, typed: &str) -> (Vec<Found>, Vec<String>) {
        k.update_in(cx, |k, w, cx| k.open_finder(typed, w, cx));
        let ended = wait(cx, 100, |cx| k.read_with(cx, |k, _| k.finder.as_ref().and_then(|f| f.looking.as_ref()).is_some_and(|l| !l.busy())));
        assert!(ended, "typed {typed:?}: the search did not end");
        let rows = k.read_with(cx, |k, _| k.finder.as_ref().map(|f| f.rows.clone()).unwrap_or_default());
        (rows, seen(cx))
    }

    /// Twenty comment lines and twenty functions that hold `word`.
    fn much(word: &str) -> String {
        let lines = (0..20).map(|i| format!("/* {word} line {i:02} */\n"));
        lines.chain((0..20).map(|i| format!("void {word}_{i:02}(void) {{}}\n"))).collect()
    }

    /// The names of the file rows, from the top.
    fn files_of(rows: &[Found]) -> Vec<&str> {
        rows.iter().filter_map(|r| match r {
            Found::File { path, .. } => path.rsplit('/').next(),
            _ => None,
        }).collect()
    }

    /// Types into Search everywhere, as Ctrl+P does, and waits until the window names `want`.
    fn search(k: &Entity<Kernel>, cx: &mut VisualTestContext, typed: &str, want: &str) -> Vec<Found> {
        k.update_in(cx, |k, w, cx| k.open_finder(typed, w, cx));
        let found = wait(cx, 100, |cx| words(cx).iter().any(|l| l == want));
        assert!(found, "typed {typed:?}: nothing is named {want:?}. The window names: {:?}", words(cx));
        k.read_with(cx, |k, _| k.finder.as_ref().map(|f| f.rows.clone()).unwrap_or_default())
    }

    /// Enter on the first row, then the file in front and the line of the cursor, from 0.
    fn enter(k: &Entity<Kernel>, cx: &mut VisualTestContext, rows: &[Found]) -> (PathBuf, usize) {
        k.update_in(cx, |k, w, cx| k.choose(rows.first().cloned(), w, cx));
        cx.run_until_parked();
        k.read_with(cx, |k, cx| {
            let e = k.editor().expect("Enter opened no file").read(cx);
            (e.path.clone(), e.cursor().line)
        })
    }

    #[gpui::test]
    fn a_function_of_a_file_that_is_not_open_is_found_and_enter_opens_it_at_its_line(cx: &mut TestAppContext) {
        let dir = code("find-symbol", &[("src/table.c", TABLE), ("src/main.c", MAIN)]);
        let (k, cx) = open(cx, &dir);
        let rows = search(&k, cx, "save", "save_table");
        let said = words(cx);
        assert!(said.iter().any(|l| l == "return save_table(0, \"x\");"), "the line that calls it is a text match: {said:?}");
        let commands: Vec<bool> = rows.iter().map(|r| matches!(r, Found::Command { .. })).collect();
        let first_command = commands.iter().position(|c| *c).expect("the command Save is still found");
        assert!(first_command > 0 && commands[first_command..].iter().all(|c| *c), "the commands stand below the code: {commands:?}");
        let (path, line) = enter(&k, cx, &rows);
        assert!(path.ends_with("src/table.c"), "{path:?}");
        assert_eq!(line, 12, "the line of int save_table");
        done(&dir);
    }

    #[gpui::test]
    fn a_line_that_holds_the_words_is_found_and_enter_opens_it(cx: &mut TestAppContext) {
        let dir = code("find-text", &[("src/board.h", "#pragma once\n\n/* the watchdog pin is shared with the LED */\n#define LED 13\n")]);
        let (k, cx) = open(cx, &dir);
        let rows = search(&k, cx, "watchdog pin", "/* the watchdog pin is shared with the LED */");
        let (path, line) = enter(&k, cx, &rows);
        assert!(path.ends_with("src/board.h"), "{path:?}");
        assert_eq!(line, 2);
        done(&dir);
    }

    #[gpui::test]
    fn a_function_typed_and_not_yet_saved_is_found(cx: &mut TestAppContext) {
        let dir = code("find-unsaved", &[("src/table.c", TABLE)]);
        let (k, cx) = open(cx, &dir);
        click(cx, "file src");
        click(cx, "file src/table.c");
        let e = k.read_with(cx, |k, _| k.editor().cloned().expect("a file is open"));
        let end = Pos { line: 17, col: 0 };
        e.update(cx, |e, cx| e.change(vec![(end..end, "void clear_table(void) {}\n".into())], cx));
        assert!(wait(cx, 100, |cx| e.read_with(cx, |e, _| e.symbols.iter().any(|s| s.name == "clear_table"))), "no outline of the new text");
        e.update(cx, |e, cx| e.go_to(0, 0, cx));
        let rows = search(&k, cx, "clear_t", "clear_table");
        let (path, line) = enter(&k, cx, &rows);
        assert!(path.ends_with("src/table.c"), "{path:?}");
        assert_eq!(line, 17);
        done(&dir);
    }

    #[gpui::test]
    fn enter_on_a_line_with_letters_outside_ascii_puts_the_cursor_on_the_words(cx: &mut TestAppContext) {
        let dir = code("find-column", &[("src/board.h", "/* Grüße: the watchdog */\n")]);
        let (k, cx) = open(cx, &dir);
        let rows = search(&k, cx, "watchdog", "/* Grüße: the watchdog */");
        enter(&k, cx, &rows);
        let col = k.read_with(cx, |k, cx| k.editor().expect("a file is open").read(cx).cursor().col);
        assert_eq!(col, "/* Grüße: the ".len(), "the column is in bytes");
        done(&dir);
    }

    /// The outline of a C file has no names of an enum. The real clangd of the computer has them.
    /// When none starts, this is SKIPPED aloud and is not proven.
    #[gpui::test]
    fn what_only_the_language_server_knows_is_found(cx: &mut TestAppContext) {
        let dir = code("find-server", &[("src/state.c", "enum state {\n    STATE_IDLE,\n    STATE_ARMED,\n};\n\nint main(void)\n{\n    return STATE_IDLE;\n}\n")]);
        let (k, cx) = open(cx, &dir);
        click(cx, "file src");
        click(cx, "file src/state.c");
        let answered = wait(cx, 600, |cx| k.read_with(cx, |k, _| k.project.as_ref().is_some_and(|p| !p.servers.names().is_empty() || !p.servers.failed.is_empty() || !p.servers.missing.is_empty())));
        let named = k.read_with(cx, |k, _| k.project.as_ref().map(|p| p.servers.names()).unwrap_or_default());
        if !answered || named.is_empty() {
            crate::rows4::aloud("SKIPPED: the names of the language server in Search everywhere are NOT proven here: no language server for C started");
            return done(&dir);
        }
        // A server that is still reading names nothing at first, so the person types again.
        let found = (0..20).any(|_| {
            // clangd matches from the start of a word inside a name, so the second word is typed.
            k.update_in(cx, |k, w, cx| k.open_finder("ARMED", w, cx));
            wait(cx, 10, |cx| words(cx).iter().any(|l| l == "STATE_ARMED"))
        });
        assert!(found, "{named:?} runs and STATE_ARMED is not named: {:?}", words(cx));
        let rows = k.read_with(cx, |k, _| k.finder.as_ref().map(|f| f.rows.clone()).unwrap_or_default());
        let (_, line) = enter(&k, cx, &rows);
        assert_eq!(line, 2);
        crate::rows4::aloud(&format!("RAN with the language server {named:?}: its names are in Search everywhere"));
        done(&dir);
    }

    #[gpui::test]
    fn commands_and_repositories_stay_on_screen_below_much_code(cx: &mut TestAppContext) {
        let (saves, wombats) = (much("save"), much("wombat"));
        let dir = code("find-below", &[("src/a.c", saves.as_str()), ("src/b.c", wombats.as_str())]);
        let (k, cx) = open(cx, &dir);
        let repo = dir.parent().unwrap().join("wombat");
        k.update(cx, |k, _| k.recent = vec![repo]);
        let (_, on) = all_in(&k, cx, "save");
        for want in ["save_00", "/* save line 00 */", "Save", "Save all"] {
            assert!(on.iter().any(|l| l == want), "{want:?} is not on screen: {on:?}");
        }
        let (_, on) = all_in(&k, cx, "wombat");
        for want in ["wombat_00", "/* wombat line 00 */", "wombat"] {
            assert!(on.iter().any(|l| l == want), "{want:?} is not on screen: {on:?}");
        }
        done(&dir);
    }

    #[gpui::test]
    fn quick_open_keeps_a_matching_file_above_the_code(cx: &mut TestAppContext) {
        let states = much("state");
        let dir = code("find-quick", &[("src/app_state.c", "int ready;\n"), ("src/machine.c", states.as_str())]);
        let (k, cx) = open(cx, &dir);
        let (rows, on) = all_in(&k, cx, "state");
        assert_eq!(on.first().map(String::as_str), Some("app_state.c"), "the file is not the first row: {on:?}");
        assert!(on.iter().any(|l| l == "state_00"), "the code is on screen too: {on:?}");
        let (path, _) = enter(&k, cx, &rows);
        assert!(path.ends_with("src/app_state.c"), "{path:?}");
        done(&dir);
    }

    #[gpui::test]
    fn files_that_do_not_fit_above_the_code_stand_lower_and_none_is_lost(cx: &mut TestAppContext) {
        // Commands match "state" and nothing but the code matches "qzx".
        let (states, others) = (much("state"), much("qzx"));
        let dir = code("find-many", &[("src/machine.c", states.as_str()), ("src/other.c", others.as_str())]);
        for i in 0..12 {
            std::fs::write(dir.join(format!("src/m{i:02}_state.h")), "int x;\n").unwrap();
            std::fs::write(dir.join(format!("src/n{i:02}_qzx.h")), "int y;\n").unwrap();
        }
        let (k, cx) = open(cx, &dir);
        let (rows, on) = all_in(&k, cx, "qzx");
        let all: Vec<String> = (0..12).map(|i| format!("n{i:02}_qzx.h")).collect();
        assert_eq!(files_of(&rows), all, "every file is a row, in the order of the file index");
        assert_eq!(on[..8], all[..8], "eight files stand above the code");
        assert_eq!(on[8], "qzx_00");

        let (rows, on) = all_in(&k, cx, "state");
        let all: Vec<String> = (0..12).map(|i| format!("m{i:02}_state.h")).collect();
        assert_eq!(files_of(&rows), all, "every file is a row, in the order of the file index");
        assert_eq!(on[..5], all[..5], "files come first");
        let command = rows.iter().find_map(|r| match r {
            Found::Command { title, .. } => Some(title.clone()),
            _ => None,
        });
        let command = command.expect("a command matches state");
        for want in ["state_00", "/* state line 00 */", command.as_str()] {
            assert!(on.iter().any(|l| l == want), "{want:?} is not on screen: {on:?}");
        }
        done(&dir);
    }
}

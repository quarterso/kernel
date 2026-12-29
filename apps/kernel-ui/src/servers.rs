//! Language servers: errors as you type, completion, what a name is, and where it comes from. The protocol
//! lives in `quarter-lsp`; this file joins it to the editors. Servers are the person's own programs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext, Context, Entity, Window};
use quarter_code::syntax::Language;
use quarter_code::{Buffer, Pos};
use quarter_lsp::{Client, Diagnostic, Encoding, LspEvent, LspPos, Severity, StartOptions, Trigger, find_for, servers_for};

use crate::editor::{Editor, Offer, Squiggle};
use crate::state::Kernel;

/// How long typing may go on before the server is told.
const PAUSE: Duration = Duration::from_millis(140);

/// Why a question about a name has no answer, and what to do.
pub const NO_SERVER: &str = "It needs the language server of this file, which is not running. Choose Show problems in the View menu: it says which one, and how to get it.";

#[derive(Default)]
pub struct Servers {
    running: HashMap<String, Arc<Client>>,
    /// The ones of `running` that said hello. Until then nobody has looked at the files.
    ready: BTreeSet<String>,
    /// Servers that ended and were given up, with why.
    pub failed: BTreeMap<String, String>,
    /// Language ids whose server is being looked for, or is not on this computer.
    asked: HashSet<String>,
    /// What to tell someone whose server is missing: its language, and how to get it.
    pub missing: BTreeMap<String, (String, Option<kernel::get::Get>)>,
    pub problems: BTreeMap<PathBuf, Vec<Diagnostic>>,
    pub busy: Option<String>,
    /// The last version of each file that its server was told.
    told: HashMap<PathBuf, u64>,
    /// Which server looks after a file.
    whose: HashMap<PathBuf, String>,
    /// Files whose server has sent its list of problems, an empty one too: until then nobody has looked.
    pub heard: HashSet<PathBuf>,
}

impl Servers {
    /// Tells clangd whose compile_commands.json counts: the one in the build folder of the chosen CMake preset. The other servers
    /// have none and do nothing.
    pub fn use_database(&self, folder: Option<PathBuf>) {
        for c in self.running.values() {
            c.use_database(folder.clone());
        }
    }

    /// Forgets which servers were not here.
    pub fn ask_again(&mut self) {
        self.missing.clear();
        self.failed.clear();
        self.asked.clear();
    }

    pub fn count(&self, of: Severity) -> usize {
        self.problems.values().flatten().filter(|d| d.severity == of).count()
    }

    /// The servers that are at work.
    pub fn names(&self) -> Vec<String> {
        self.ready.iter().cloned().collect()
    }

    /// The servers that can name the functions and types of the whole project.
    pub fn namers(&self) -> Vec<Arc<Client>> {
        self.running.values().filter(|c| c.capabilities().is_some_and(|x| x.workspace_symbols)).cloned().collect()
    }

    /// The servers that were started and have not answered yet.
    pub fn starting(&self) -> Vec<String> {
        let mut v: Vec<String> = self.running.keys().filter(|n| !self.ready.contains(*n)).cloned().collect();
        v.sort();
        v
    }

    /// Takes a server away that ended. Its files are told again to the next one, and what it found is not kept: nobody
    /// looks after it any more.
    fn ended(&mut self, name: &str, why: String) {
        self.ready.remove(name);
        self.failed.insert(name.to_string(), why);
        self.busy = None;
        self.running.remove(name);
        let whose = std::mem::take(&mut self.whose);
        let (its, rest): (HashMap<_, _>, HashMap<_, _>) = whose.into_iter().partition(|(_, n)| n == name);
        self.told.retain(|path, _| !its.contains_key(path));
        self.heard.retain(|path| !its.contains_key(path));
        self.problems.retain(|path, _| !its.contains_key(path));
        self.whose = rest;
    }
}

/// The name the protocol has for a language, for those a server is known for.
fn id_of(l: Language, path: &Path) -> Option<&'static str> {
    let id = match l {
        Language::JavaScript if path.extension().is_some_and(|e| e == "jsx") => "javascriptreact",
        l => l.id(),
    };
    (!servers_for(id).is_empty()).then_some(id)
}

fn to_pos(b: &Buffer, e: Encoding, p: LspPos) -> Pos {
    let line = (p.line as usize).min(b.line_count() - 1);
    match e {
        Encoding::Utf16 => b.utf16_col_to_pos(line, p.character as usize),
        _ => b.clip_pos(Pos { line, col: p.character as usize }),
    }
}

pub fn from_pos(b: &Buffer, e: Encoding, p: Pos) -> LspPos {
    let character = match e {
        Encoding::Utf16 => b.pos_to_utf16_col(p).1,
        _ => p.col,
    };
    LspPos::new(p.line as u32, character as u32)
}

/// rustup puts a stand-in for rust-analyzer on every computer with Rust, which only says that the real one is missing.
fn real(program: &Path) -> bool {
    let stand_in = program.file_stem().is_some_and(|n| n == "rust-analyzer") && program.parent().is_some_and(|d| d.join(if cfg!(windows) { "rustup.exe" } else { "rustup" }).is_file());
    !stand_in || kernel::tools::TOOLS.iter().find(|t| t.program == "rust-analyzer").is_some_and(|t| kernel::tools::look(t).is_some())
}

pub fn range(b: &Buffer, e: Encoding, r: &Range<LspPos>) -> Range<Pos> {
    to_pos(b, e, r.start)..to_pos(b, e, r.end)
}

impl Kernel {
    fn client(&self, path: &Path, language: Language) -> Option<Arc<Client>> {
        let id = id_of(language, path)?;
        let s = &self.project.as_ref()?.servers;
        s.running.values().find(|c| c.spec().language_ids.iter().any(|l| l == id)).cloned()
    }

    /// Looks for servers again, for every open file: one may have been installed just now.
    pub fn serve_again(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        p.servers.ask_again();
        let editors: Vec<_> = p.tabs.iter().filter_map(|t| t.editor.clone()).collect();
        for e in editors {
            self.serve(&e, cx);
        }
    }

    /// Starts the language's server if it is on this computer, and tells it about the file.
    pub fn serve(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let (path, language) = (editor.read(cx).path.clone(), editor.read(cx).language);
        let Some(id) = id_of(language, &path) else { return };
        if let Some(c) = self.client(&path, language) {
            let (text, version) = (editor.read(cx).buffer.text_lf(), editor.read(cx).buffer.version());
            if let Some(p) = &mut self.project
                && p.servers.told.insert(path.clone(), version).is_none()
            {
                p.servers.whose.insert(path.clone(), c.spec().id.clone());
                c.did_open(&path, id, &text);
            }
            return;
        }
        // A language server runs the project's build code (A33): none until the folder is trusted. The bar says so.
        if self.project.as_ref().is_some_and(|p| !kernel::trust::allowed(&p.root)) {
            return;
        }
        let Some(p) = &mut self.project else { return };
        if !p.servers.asked.insert(id.to_string()) {
            return;
        }
        let (root, same) = (p.root.clone(), p.root.clone());
        let (send, recv) = async_channel::unbounded::<(String, LspEvent)>();
        cx.spawn(async move |this, cx| {
            while let Ok((name, e)) = recv.recv().await {
                if this.update(cx, |k, cx| k.heard(&name, e, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let work = move || {
            let specs = servers_for(id);
            for s in &specs {
                if find_for(s, &root).is_some_and(|p| real(&p)) {
                    let (send, name) = (send.clone(), s.id.clone());
                    let database = kernel::cmake_build::look(&root).and_then(|l| l.database);
                    return Client::start_with(s.clone(), &root, StartOptions { database, ..StartOptions::default() }, move |e| {
                        let _ = send.try_send((name.clone(), e));
                    })
                    .map_err(|e| (format!("{} did not start: {e}", s.id), None));
                }
            }
            let has = |p: &str| kernel::tools::which(p).is_some();
            let get = specs.iter().find_map(|s| kernel::get::get(&s.program, kernel::get::System::here(), has));
            Err((specs.first().map(|s| s.install_hint.clone()).unwrap_or_default(), get))
        };
        self.ask(cx, work, move |k, out, cx| {
            let Some(p) = k.project.as_mut().filter(|p| p.root == same) else { return };
            match out {
                Ok(c) => {
                    let name = c.spec().id.clone();
                    p.servers.running.insert(name.clone(), Arc::new(c));
                    // The preset may have been changed while it started.
                    if let Some(l) = &p.size.presets {
                        p.servers.use_database(l.database.clone());
                    }
                    let editors: Vec<_> = p.tabs.iter().filter_map(|t| t.editor.clone()).collect();
                    for e in editors {
                        k.serve(&e, cx);
                    }
                }
                Err((hint, get)) => {
                    p.servers.missing.insert(language.name().to_string(), (hint.clone(), get));
                    k.say(format!("No language server for {}. {hint}", language.name()), false);
                }
            }
        });
    }

    fn heard(&mut self, name: &str, e: LspEvent, cx: &mut Context<Self>) {
        match e {
            LspEvent::Ready(_) => {
                let Some(p) = &mut self.project else { return };
                p.servers.ready.insert(name.to_string());
                self.say(format!("{name} is reading this project."), true);
            }
            LspEvent::Diagnostics { path, items, .. } => {
                let Some(p) = &mut self.project else { return };
                p.servers.whose.insert(path.clone(), name.to_string());
                p.servers.heard.insert(path.clone());
                if items.is_empty() {
                    p.servers.problems.remove(&path);
                } else {
                    p.servers.problems.insert(path.clone(), items);
                }
                let editor = p.tabs.iter().filter_map(|t| t.editor.clone()).find(|e| same_file(&e.read(cx).path, &path));
                if let Some(e) = editor {
                    self.draw_problems(&e, &path, cx);
                }
            }
            LspEvent::Progress { title, percent, done } => {
                if let Some(p) = &mut self.project {
                    p.servers.busy = (!done).then(|| match percent {
                        Some(n) => format!("{title} {n}%"),
                        None => title,
                    });
                }
            }
            LspEvent::Message { .. } => return,
            LspEvent::Exited(why) => {
                let Some(p) = &mut self.project else { return };
                p.servers.ended(name, why.clone());
                for e in p.tabs.iter().filter_map(|t| t.editor.clone()).collect::<Vec<_>>() {
                    let path = e.read(cx).path.clone();
                    if self.client(&path, e.read(cx).language).is_none() {
                        e.update(cx, |e, _| e.squiggles.clear());
                    }
                }
                self.say(why, false);
            }
        }
        cx.notify();
    }

    fn draw_problems(&mut self, editor: &Entity<Editor>, path: &Path, cx: &mut Context<Self>) {
        let (file, language) = (editor.read(cx).path.clone(), editor.read(cx).language);
        let Some(c) = self.client(&file, language) else { return };
        let items = self.project.as_ref().and_then(|p| p.servers.problems.get(path)).cloned().unwrap_or_default();
        let encoding = c.encoding();
        editor.update(cx, |e, cx| {
            e.squiggles = items.iter().map(|d| Squiggle { range: range(&e.buffer, encoding, &d.range), severity: d.severity, text: d.message.clone() }).collect();
            cx.notify();
        });
    }

    /// The next problem after the cursor, or the one before it, over all files and around at the end, with its words.
    pub fn step_problem(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let mut all: Vec<_> = p.servers.problems.iter()
            .flat_map(|(f, items)| items.iter().filter(|d| d.severity != Severity::Hint).map(move |d| ((f.clone(), d.range.start.line, d.range.start.character), d.message.clone())))
            .collect();
        all.sort();
        if all.is_empty() {
            return self.note("No problems are known in this project.", None, true, None);
        }
        let encoding = |k: &Self, e: &Editor| k.client(&e.path, e.language).map_or(Encoding::Utf16, |c| c.encoding());
        let here = self.editor().map(|e| {
            let e = e.read(cx);
            let at = from_pos(&e.buffer, encoding(self, e), e.cursor());
            (e.path.clone(), at.line, at.character)
        });
        let to = match &here {
            None => 0,
            Some(h) if forward => all.iter().position(|x| x.0 > *h).unwrap_or(0),
            Some(h) => all.iter().rposition(|x| x.0 < *h).unwrap_or(all.len() - 1),
        };
        let ((path, line, character), words) = all.swap_remove(to);
        self.open_file_at(&path, Some(line as usize + 1), 1, window, cx);
        if let Some(e) = self.editor().cloned().filter(|e| e.read(cx).path == path) {
            let at = { let e = e.read(cx); to_pos(&e.buffer, encoding(self, e), LspPos::new(line, character)) };
            e.update(cx, |e, cx| e.go_to(at.line, at.col, cx));
        }
        self.focus_middle(window, cx);
        self.note(words, None, false, None);
    }

    /// Tells the server about an edit, once typing pauses.
    pub fn tell_soon(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let (editor, version) = (editor.clone(), editor.read(cx).buffer.version());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |k, cx| {
                if editor.read(cx).buffer.version() == version {
                    k.tell_now(&editor, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn tell_now(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) -> Option<Arc<Client>> {
        let (path, language, version) = (editor.read(cx).path.clone(), editor.read(cx).language, editor.read(cx).buffer.version());
        let c = self.client(&path, language)?;
        let told = &mut self.project.as_mut()?.servers.told;
        if told.get(&path).is_some_and(|v| *v != version) {
            told.insert(path.clone(), version);
            c.did_change(&path, &editor.read(cx).buffer.text_lf());
        }
        Some(c)
    }

    pub fn told_saved(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        if let Some(c) = self.tell_now(editor, cx) {
            c.did_save(&editor.read(cx).path);
        }
    }

    pub fn told_closed(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let (path, language) = (editor.read(cx).path.clone(), editor.read(cx).language);
        if let Some(c) = self.client(&path, language) {
            c.did_close(&path);
        }
        if let Some(p) = &mut self.project {
            p.servers.told.remove(&path);
        }
    }

    /// Asks what could come next. `typed` is the character that led to it.
    pub fn complete(&mut self, editor: &Entity<Editor>, typed: Option<char>, cx: &mut Context<Self>) {
        let Some(c) = self.tell_now(editor, cx) else { return };
        let triggers = c.capabilities().map(|x| x.completion_triggers).unwrap_or_default();
        let trigger = match typed {
            Some(ch) if triggers.iter().any(|t| t.ends_with(ch)) => Trigger::Character(ch),
            Some(ch) if !(ch.is_alphanumeric() || ch == '_') => return,
            _ => Trigger::Invoked,
        };
        let (path, at, encoding) = (editor.read(cx).path.clone(), editor.read(cx).cursor(), c.encoding());
        let pos = from_pos(&editor.read(cx).buffer, encoding, at);
        let (send, recv) = async_channel::bounded(1);
        c.completion(&path, pos, trigger, move |r| {
            let _ = send.try_send(r);
        });
        let editor = editor.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(items)) = recv.recv().await {
                cx.update(|cx| {
                    editor.update(cx, |e, cx| {
                        let offers = items
                            .into_iter()
                            .filter(|i| !i.deprecated)
                            .map(|i| Offer {
                                label: i.label.trim().to_string(),
                                detail: i.detail.unwrap_or_default(),
                                kind: i.kind,
                                text: i.insert.text().to_string(),
                                cursor: match &i.insert {
                                    quarter_lsp::Insert::Snippet(s) => s.stops.first().and_then(|s| s.ranges.first()).cloned(),
                                    _ => None,
                                },
                                replace: i.replace.as_ref().map(|r| range(&e.buffer, encoding, r)),
                                sort: i.sort,
                                filter: i.filter,
                                extra: i.extra_edits.iter().map(|x| (range(&e.buffer, encoding, &x.range), x.text.clone())).collect(),
                            })
                            .collect();
                        e.offer(offers, at, cx);
                    })
                });
            }
        })
        .detach();
    }

    /// Asks what the name under the pointer is.
    pub fn explain(&mut self, editor: &Entity<Editor>, at: Pos, cx: &mut Context<Self>) {
        // What the board or a flight says of this name stands there at once. The language may take a moment.
        let more = self.known_at(editor, at, cx).iter().map(|f| format!("{}: {}", f.app.name(), f.text)).collect::<Vec<_>>().join("\n");
        if !more.is_empty() {
            editor.update(cx, |e, cx| e.show_card(at, more.clone(), cx));
        }
        let Some(c) = self.tell_now(editor, cx) else { return };
        let pos = from_pos(&editor.read(cx).buffer, c.encoding(), at);
        let (send, recv) = async_channel::bounded(1);
        c.hover(&editor.read(cx).path, pos, move |r| {
            let _ = send.try_send(r);
        });
        let editor = editor.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(h))) = recv.recv().await {
                cx.update(|cx| editor.update(cx, |e, cx| e.show_card(at, if more.is_empty() { plain(&h.markdown) } else { format!("{more}\n\n{}", plain(&h.markdown)) }, cx)));
            }
        })
        .detach();
    }

    /// Reads the boards, settings, flights and models of the project again, away from the window.
    pub fn read_known(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.project.as_ref().filter(|p| p.known.as_ref().is_none_or(|k| k.1.elapsed() > std::time::Duration::from_secs(20))) else { return };
        let Some(index) = p.index.clone() else { return };
        let root = p.root.clone();
        let work = cx.background_spawn(async move { (kernel::known::Known::read(&kernel::files::Files::listed(&root, &index)), root) });
        cx.spawn(async move |this, cx| {
            let (k, root) = work.await;
            this.update(cx, |s, _| if let Some(p) = s.project.as_mut().filter(|p| p.root == root) { p.known = Some((std::sync::Arc::new(k), std::time::Instant::now())) }).ok();
        })
        .detach();
    }

    fn known_at(&self, editor: &Entity<Editor>, at: Pos, cx: &Context<Self>) -> Vec<kernel::known::Fact> {
        let Some((k, _)) = self.project.as_ref().and_then(|p| p.known.as_ref()) else { return vec![] };
        let line = editor.read(cx).buffer.line(at.line).into_owned();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let from = line[..at.col.min(line.len())].rfind(|c| !word(c)).map_or(0, |i| i + line[i..].chars().next().map_or(1, char::len_utf8));
        let end = line[from..].find(|c| !word(c)).map_or(line.len(), |e| from + e);
        k.of(&line[from..end], &line)
    }

    /// Opens the file that knows the name under the cursor, in its own app where that is on this computer.
    pub fn go_to_app(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor().cloned() else { return };
        let at = e.read(cx).cursor();
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        match self.known_at(&e, at, cx).into_iter().next() {
            None => self.note("No board, flight or model of this project knows this name.", None, false, None),
            Some(f) => {
                let app = quarter_link::cards_dir().map(|d| quarter_link::installed(&d)).unwrap_or_default().into_iter().find(|a| a.app == f.app);
                match app.map(|a| quarter_link::open(&a, &root.join(&f.path), f.line)) {
                    Some(Ok(())) => {}
                    Some(Err(e)) => self.note(e, None, false, None),
                    None => self.note(format!("{} is not on this computer.", f.app.name()), Some(format!("It stands in {}.", f.path)), false, None),
                }
            }
        }
        cx.notify();
    }

    /// Goes to where the name under the cursor is defined.
    pub fn define(&mut self, editor: &Entity<Editor>, at: Pos, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.tell_now(editor, cx) else {
            self.tell("Kernel cannot tell where this is defined.", Some(NO_SERVER.into()));
            return cx.notify();
        };
        let encoding = c.encoding();
        let pos = from_pos(&editor.read(cx).buffer, encoding, at);
        let (send, recv) = async_channel::bounded(1);
        c.definition(&editor.read(cx).path, pos, move |r| {
            let _ = send.try_send(r);
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = recv.recv().await;
            this.update_in(cx, |k, window, cx| match found {
                Ok(Ok(places)) if places.len() == 1 => {
                    let l = &places[0];
                    k.leave(cx);
                    k.open_file(&l.path, window, cx);
                    if let Some(e) = k.editor().cloned() {
                        e.update(cx, |e, cx| {
                            let p = to_pos(&e.buffer, encoding, l.range.start);
                            e.go_to(p.line, p.col, cx);
                        });
                    }
                }
                // More than one place, as for a name declared in a header and defined in a file: the person picks.
                Ok(Ok(places)) if !places.is_empty() => k.show_places(&places, "defines this", window, cx),
                _ => {
                    k.tell("No definition was found for this.", None);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Lists every place that uses the name under the cursor, with the place that declares it.
    pub fn references(&mut self, editor: &Entity<Editor>, at: Pos, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.tell_now(editor, cx) else {
            self.tell("Kernel cannot tell where this is used.", Some(NO_SERVER.into()));
            return cx.notify();
        };
        let pos = from_pos(&editor.read(cx).buffer, c.encoding(), at);
        let (send, recv) = async_channel::bounded(1);
        c.references(&editor.read(cx).path, pos, true, move |r| {
            let _ = send.try_send(r);
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = recv.recv().await;
            this.update_in(cx, |k, window, cx| match found {
                Ok(Ok(places)) if !places.is_empty() => k.show_places(&places, "use this", window, cx),
                Ok(Err(e)) => {
                    k.tell("The language server did not say where this is used.", Some(e));
                    cx.notify();
                }
                _ => {
                    k.tell("Nothing uses that here.", None);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Puts places into the search panel at the left, one row each with the text of its line, and opens it.
    fn show_places(&mut self, places: &[quarter_lsp::Location], what: &str, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default();
        let open: HashMap<PathBuf, Vec<String>> = self
            .project
            .iter()
            .flat_map(|p| p.tabs.iter().filter_map(|t| t.editor.as_ref()))
            .map(|e| {
                let e = e.read(cx);
                (e.path.clone(), e.buffer.text().lines().map(String::from).collect())
            })
            .collect();
        let at: Vec<(PathBuf, u32, u32)> = places.iter().map(|l| (l.path.clone(), l.range.start.line, l.range.start.character)).collect();
        let hits = place_hits(&root, &at, |p| {
            open.get(p).cloned().or_else(|| match kernel::project::preview(p) {
                kernel::project::Preview::Text(lines) => Some(lines),
                _ => None,
            })
        });
        let files = hits.iter().map(|h| &h.path).collect::<HashSet<_>>().len();
        let state = format!("{} {} {what}", plural_of(hits.len(), "place", "places"), if files == 1 { "in 1 file".to_string() } else { format!("in {files} files") });
        self.show_hits(hits, state, window, cx);
    }
}

fn plural_of(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Rows for places a language server named: path from the root (or whole, when outside it), line from 1, and the
/// text of that line. Sorted by file and line, each place once.
pub fn place_hits(root: &Path, places: &[(PathBuf, u32, u32)], lines: impl Fn(&Path) -> Option<Vec<String>>) -> Vec<quarter_search::TextHit> {
    let mut seen = BTreeSet::new();
    let mut cache: HashMap<PathBuf, Option<Vec<String>>> = HashMap::new();
    let mut out = vec![];
    for (path, line, ch) in places {
        if !seen.insert((path.clone(), *line, *ch)) {
            continue;
        }
        let text = cache.entry(path.clone()).or_insert_with(|| lines(path)).as_ref().and_then(|l| l.get(*line as usize).cloned()).unwrap_or_default();
        let shown = path.strip_prefix(root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| path.to_string_lossy().into_owned());
        out.push(quarter_search::TextHit { path: shown, line: u64::from(*line) + 1, col: *ch as usize + 1, line_text: text, ranges: vec![], cut_before: false, cut_after: false });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)).then(a.col.cmp(&b.col)));
    out
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    a == b || std::fs::canonicalize(a).ok().is_some_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b))
}

/// Markdown as plain lines: the card has no headings or links, and the fences of code blocks only get in the way.
fn plain(md: &str) -> String {
    let lines = md.lines().filter(|l| !l.trim_start().starts_with("```") && l.trim() != "---").map(|l| l.trim_start_matches('#').trim_end().replace('`', "").replace("\\", ""));
    let mut out: Vec<String> = vec![];
    for l in lines {
        if !(l.trim().is_empty() && out.last().is_none_or(|p| p.trim().is_empty())) {
            out.push(l);
        }
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_become_rows_with_their_line() {
        let root = Path::new("/w/core");
        let text = |p: &Path| (p == Path::new("/w/core/src/a.ts")).then(|| vec!["import { cost } from './b';".to_string(), "  return cost(x);".to_string()]);
        let places = [
            (PathBuf::from("/w/core/src/a.ts"), 1, 9),
            (PathBuf::from("/w/core/src/a.ts"), 0, 9),
            // The same place twice, as servers sometimes answer.
            (PathBuf::from("/w/core/src/a.ts"), 1, 9),
            // Outside the project, as in a package that pnpm links in.
            (PathBuf::from("/w/store/b/index.d.ts"), 4, 0),
        ];
        let rows = place_hits(root, &places, text);
        let got: Vec<(&str, u64, usize, &str)> = rows.iter().map(|h| (h.path.as_str(), h.line, h.col, h.line_text.as_str())).collect();
        assert_eq!(got, [("/w/store/b/index.d.ts", 5, 1, ""), ("src/a.ts", 1, 10, "import { cost } from './b';"), ("src/a.ts", 2, 10, "  return cost(x);")]);
    }

    #[test]
    fn a_card_reads_as_plain_text() {
        assert_eq!(plain("### function `hash`\n\n---\n→ `size_t`\n\n\n```cpp\nstatic size_t hash(const char *s)\n```\n"), " function hash\n\n→ size_t\n\nstatic size_t hash(const char *s)");
    }

    #[test]
    fn columns_count_as_the_server_counts() {
        let b = Buffer::new("é😀x\n");
        let x = Pos { line: 0, col: 6 };
        assert_eq!(from_pos(&b, Encoding::Utf16, x).character, 3);
        assert_eq!(to_pos(&b, Encoding::Utf16, LspPos::new(0, 3)), x);
        assert_eq!(from_pos(&b, Encoding::Utf8, x).character, 6);
        // Past the end of the file, as after a deletion the server has not heard of.
        assert_eq!(to_pos(&b, Encoding::Utf8, LspPos::new(40, 9)).line, 1);
    }
}

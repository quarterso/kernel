//! The client: one server process, its open documents, and the requests in flight.
//!
//! Three threads per client, plus one per pipe:
//! - the server thread starts the process, reads its messages, and starts it again after a crash;
//! - a writer thread per process owns its stdin, so a server that stops reading blocks only that;
//! - the clock thread gives up on requests that take too long and on a server that hangs.
//!
//! Callbacks run on the server thread or the clock thread, never inside a call the caller makes and
//! never with a lock held, so they may call the client again.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Map, Value, json};

use crate::edits;
use crate::flags::{Project, is_makefile};
use crate::launch::{Pipes, Server, WSL_PID};
use crate::parse;
use crate::paths::{PathMap, same_path, split_wsl};
use crate::servers::{ServerSpec, find_for};
use crate::types::*;
use crate::wire;

/// Names a request, for [`Client::cancel`].
pub type RequestId = i64;

/// How long to wait before each new start after a crash.
const BACK_OFF: [Duration; 3] = [Duration::from_millis(500), Duration::from_secs(2), Duration::from_secs(5)];
/// A server that ran this long was healthy, and its next crash is the first one again.
const HEALTHY: Duration = Duration::from_secs(180);
/// WSL and a cold disk can both be slow on the first start.
const START_LIMIT: Duration = Duration::from_secs(60);
/// For a polite shutdown, and then for the process to be gone. This is all that a drop can wait.
const POLITE: Duration = Duration::from_millis(1000);
const FIRM: Duration = Duration::from_millis(1000);
/// Unread messages past this size mean the server has stopped reading.
const MAX_UNREAD: usize = 64 << 20;
/// Requests that time out in a row, with not one byte from the server, before it counts as hung.
const HUNG_AFTER: u32 = 3;

/// What [`Client::start`] decides by itself, for callers that know better.
#[derive(Clone, Debug)]
pub struct StartOptions {
    /// The program to run. `None` looks for it with [`crate::find_for`].
    pub program: Option<PathBuf>,
    /// Added over the server's usual `initializationOptions`.
    pub init_options: Value,
    /// Answers for a server that asks for its settings, by section name.
    pub settings: Value,
    /// Offer UTF-8 columns. Wait for `Ready` and ask [`Client::encoding`] before sending positions.
    pub utf8: bool,
    /// A request without an answer after this long gets an `Err`.
    pub request_limit: Duration,
    /// For clangd: the folder whose `compile_commands.json` counts for every file, such as the build folder of a CMake preset.
    /// See [`Client::use_database`].
    pub database: Option<PathBuf>,
}

impl Default for StartOptions {
    fn default() -> Self {
        StartOptions {
            program: None,
            init_options: Value::Null,
            settings: Value::Null,
            utf8: false,
            request_limit: Duration::from_secs(20),
            database: None,
        }
    }
}

/// A running language server.
///
/// Calls return at once. Work given before the server is ready waits for it. Positions in a file
/// are only right if the server has the text they belong to, so call `did_change` first.
///
/// A callback runs at most once. It does not run after `cancel` or after the client is dropped.
///
/// Dropping the client asks the server to stop and waits for at most two seconds, then ends it. A
/// healthy clangd takes a few milliseconds. To never wait at all, drop it on another thread.
pub struct Client {
    inner: Arc<Inner>,
}

struct Inner {
    spec: ServerSpec,
    program: PathBuf,
    /// What the program is started with: the spec's, and for clangd the compilers it may ask.
    args: Mutex<Vec<String>>,
    /// For clangd: the databases and the Makefile the compilers were read from, as they were then.
    stamp: Mutex<Stamp>,
    /// Somebody looks at `stamp` again now, and when that was last asked for while typing.
    looking: AtomicBool,
    looked: Mutex<Option<Instant>>,
    /// Held while the arguments are worked out, so that an older answer never replaces a newer one.
    deciding: Mutex<()>,
    root: PathBuf,
    map: PathMap,
    options: StartOptions,
    on_event: Box<dyn Fn(LspEvent) + Send + Sync>,
    /// Only for clangd.
    project: Option<Project>,
    state: Mutex<State>,
    /// Anything the clock, the back-off or a drop waits for.
    changed: Condvar,
}

#[derive(Default)]
struct State {
    stage: Stage,
    /// The client was dropped.
    closing: bool,
    /// The server thread is done and no process is left.
    finished: bool,
    server: Option<Server>,
    out: Option<Out>,
    caps: Capabilities,
    last_id: RequestId,
    pending: BTreeMap<RequestId, Pending>,
    /// Requests made before the server was ready, in order.
    waiting: VecDeque<(RequestId, &'static str, Value)>,
    docs: HashMap<PathBuf, Doc>,
    /// As the server sent them, because it wants them back when asked for fixes.
    diagnostics: HashMap<PathBuf, Vec<Value>>,
    /// The work the server says it is doing, by its token: the title, and how far it is.
    progress: HashMap<String, (String, Option<u32>)>,
    /// The server was ended to start again with other arguments. That is no crash.
    restart: bool,
    timeouts: u32,
    heard: Option<Instant>,
    errors: VecDeque<String>,
    server_thread: Option<thread::ThreadId>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Stage {
    #[default]
    Starting,
    Ready,
    /// It will not come back.
    Gone,
}

struct Doc {
    language: String,
    version: i32,
    text: String,
}

struct Pending {
    method: &'static str,
    made: Instant,
    deadline: Instant,
    /// An answer we already have. The clock thread delivers it, so the caller's own call does not.
    error: Option<String>,
    /// What the server asked us to change while it ran this command.
    edits: Vec<Value>,
    done: Done,
}

type Done = Box<dyn FnOnce(Result<Answer, String>) + Send>;

struct Answer {
    value: Value,
    edits: Vec<Value>,
}

struct Out {
    send: Sender<Vec<u8>>,
    unread: Arc<AtomicUsize>,
}

impl Client {
    /// Starts the server for the project in `root`. An `Err` is a missing program, with the install
    /// hint. What goes wrong later comes as an event.
    pub fn start(
        spec: ServerSpec,
        root: &Path,
        on_event: impl Fn(LspEvent) + Send + Sync + 'static,
    ) -> Result<Client, String> {
        Self::start_with(spec, root, StartOptions::default(), on_event)
    }

    pub fn start_with(
        spec: ServerSpec,
        root: &Path,
        options: StartOptions,
        on_event: impl Fn(LspEvent) + Send + Sync + 'static,
    ) -> Result<Client, String> {
        let root = std::path::absolute(root).map_err(|why| format!("{}: {why}", root.display()))?;
        if !root.is_dir() {
            return Err(format!("{} is not a folder", root.display()));
        }
        let program = options.program.clone().or_else(|| find_for(&spec, &root));
        let program = program.ok_or_else(|| format!("{} is not installed. {}", spec.id, spec.install_hint))?;
        let map = path_map(&program, &root);
        // Inside WSL the database names Linux programs. They are looked at in that Linux, through its share.
        let clangd = spec.id == "clangd";
        let chosen = options.database.as_deref();
        let stamp = if clangd { crate::database::stamp(&root, chosen) } else { Vec::new() };
        let args = if clangd { crate::database::clangd_args_with(&spec.args, &root, chosen, &map) } else { spec.args.clone() };
        let project = clangd.then(|| Project::new(&root));
        if let Some(project) = &project {
            project.choose(options.database.clone());
        }
        let (server, pipes) = Server::start(&program, &args, &root)?;
        let inner = Arc::new(Inner {
            project,
            state: Mutex::new(State { server: Some(server), ..State::default() }),
            changed: Condvar::new(),
            on_event: Box::new(on_event),
            spec,
            program,
            args: Mutex::new(args),
            stamp: Mutex::new(stamp),
            looking: AtomicBool::new(false),
            looked: Mutex::new(None),
            deciding: Mutex::new(()),
            root,
            map,
            options,
        });
        let client = Client { inner: inner.clone() };
        let spawn = |name: &str, run: Box<dyn FnOnce() + Send>| {
            thread::Builder::new().name(format!("lsp {name}")).spawn(run).map_err(|why| why.to_string())
        };
        let clock = inner.clone();
        // If a thread does not start, dropping `client` ends the server. Nobody will finish it, so
        // say so first.
        let server = inner.clone();
        let started = spawn("clock", Box::new(move || clock.clock()))
            .and_then(|_| spawn("server", Box::new(move || server.run(pipes))));
        if let Err(why) = started {
            let mut state = inner.lock();
            state.server = None;
            state.finished = true;
            drop(state);
            return Err(format!("{} did not start: {why}", client.inner.spec.id));
        }
        Ok(client)
    }

    pub fn spec(&self) -> &ServerSpec {
        &self.inner.spec
    }

    /// The program that runs. A server inside WSL shows as a `\\wsl.localhost` path.
    pub fn program(&self) -> &Path {
        &self.inner.program
    }

    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// What the program was started with, the last time it started.
    pub fn args(&self) -> Vec<String> {
        lock(&self.inner.args).clone()
    }

    /// The unit of [`LspPos::character`]. UTF-16 until the server has agreed to something else.
    pub fn encoding(&self) -> Encoding {
        self.inner.lock().caps.encoding
    }

    /// `None` until the first `Ready`.
    pub fn capabilities(&self) -> Option<Capabilities> {
        let state = self.inner.lock();
        (state.stage == Stage::Ready).then(|| state.caps.clone())
    }

    /// The server's process id, if it is running.
    pub fn pid(&self) -> Option<u32> {
        self.inner.lock().server.as_ref().map(Server::id)
    }

    /// What clangd says while it builds its index of the whole project, such as "indexing 40%", or `None` when it does not.
    /// Only clangd's: its rename across files rests on that index, so a rename then misses the files not read yet. Other
    /// servers say "Indexing" too, such as rust-analyzer while it fills its caches, but they work a rename out when asked.
    pub fn indexing(&self) -> Option<String> {
        // clangd's token for it, as a JSON string, the way `progress` keeps tokens.
        const CLANGD_INDEX: &str = "\"backgroundIndexProgress\"";
        let state = self.inner.lock();
        let (title, percent) = state.progress.get(CLANGD_INDEX)?;
        Some(match percent {
            Some(n) => format!("{title} {n}%"),
            None => title.clone(),
        })
    }

    /// For clangd: if the project's database or Makefile changed since clangd started, and so the compilers it may ask,
    /// clangd starts again with the new ones. On another thread; `typing` asks at most once in a few seconds.
    fn look_again(&self, typing: bool) {
        let inner = &self.inner;
        if inner.project.is_none() {
            return;
        }
        if typing {
            let mut last = lock(&inner.looked);
            if last.is_some_and(|at| at.elapsed() < Duration::from_secs(3)) {
                return;
            }
            *last = Some(Instant::now());
        }
        if inner.looking.swap(true, Ordering::SeqCst) {
            return;
        }
        let (work, flag) = (inner.clone(), inner.clone());
        let started = thread::Builder::new().name("lsp drivers".into()).spawn(move || {
            work.drivers_again();
            work.looking.store(false, Ordering::SeqCst);
        });
        if started.is_err() {
            flag.looking.store(false, Ordering::SeqCst);
        }
    }

    /// For clangd: from now on the database in this folder counts for every file, once it is there, and it wins over the ones
    /// that clangd finds by itself. When that gives different arguments, clangd starts again with them, on a thread of its
    /// own. Call it again after a build that may have made the database. Other servers have no database.
    pub fn use_database(&self, folder: Option<PathBuf>) {
        let Some(project) = &self.inner.project else { return };
        project.choose(folder);
        let work = self.inner.clone();
        // Without the thread, the next file that is opened asks again.
        let _ = thread::Builder::new().name("lsp database".into()).spawn(move || work.drivers_again());
    }

    // Documents

    /// Opening a file that is open already gives it the new text.
    pub fn did_open(&self, path: &Path, language_id: &str, text: &str) {
        self.look_again(false);
        // Reads a Makefile at most once per folder, before the lock is taken.
        let entry = self.inner.compile_entry(path, language_id);
        let mut state = self.inner.lock();
        if state.docs.contains_key(path) {
            drop(state);
            return self.did_change(path, text);
        }
        let doc = Doc { language: language_id.into(), version: 1, text: text.into() };
        if state.stage == Stage::Ready {
            state.send_compile_entries(entry.into_iter().collect());
            let open = open_params(&doc, &self.inner.map.uri_of(path));
            state.notify("textDocument/didOpen", open);
        }
        state.docs.insert(path.to_path_buf(), doc);
    }

    /// The file's whole new text. Only the part that changed is sent, if the server can take that.
    /// Nothing happens for a file that is not open.
    pub fn did_change(&self, path: &Path, text: &str) {
        self.change(path, |old, encoding| {
            let (from, to) = edits::difference(old, text);
            if from.is_empty() && to.is_empty() {
                return None;
            }
            let range = edits::pos_at(old, from.start, encoding)..edits::pos_at(old, from.end, encoding);
            Some((text.to_string(), vec![TextEdit { range, text: text[to].to_string() }]))
        });
    }

    /// The same when the edits are known, which saves comparing a large file. All of them are made
    /// against the text before this call, as several cursors do. Edits that overlap are ignored:
    /// call `did_change` with the whole text if this returns an `Err`.
    pub fn did_change_edits(&self, path: &Path, edits: &[TextEdit]) -> Result<(), String> {
        let mut failed = Ok(());
        self.change(path, |old, encoding| {
            let new = match edits::apply_edits(old, edits, encoding) {
                Ok(new) => new,
                Err(why) => {
                    failed = Err(why);
                    return None;
                }
            };
            // The server applies them one after the other, so send the last one first: then none of
            // them moves the ones still to come.
            let mut list = edits.to_vec();
            list.sort_by_key(|edit| (edit.range.start, edit.range.end));
            list.reverse();
            Some((new, list))
        });
        failed
    }

    fn change(&self, path: &Path, make: impl FnOnce(&str, Encoding) -> Option<(String, Vec<TextEdit>)>) {
        self.look_again(true);
        let mut state = self.inner.lock();
        let state = &mut *state;
        let Some(doc) = state.docs.get_mut(path) else { return };
        let Some((text, edits)) = make(&doc.text, state.caps.encoding) else { return };
        doc.text = text;
        doc.version = doc.version.wrapping_add(1);
        if state.stage != Stage::Ready {
            return;
        }
        let changes: Vec<Value> = if state.caps.incremental {
            edits.iter().map(|e| json!({ "range": parse::range_json(&e.range), "text": e.text })).collect()
        } else {
            vec![json!({ "text": doc.text })]
        };
        let document = json!({ "uri": self.inner.map.uri_of(path), "version": doc.version });
        state.notify("textDocument/didChange", json!({ "textDocument": document, "contentChanges": changes }));
    }

    /// Also call this for a saved Makefile, open here or not: clangd then gets the new flags.
    pub fn did_save(&self, path: &Path) {
        self.look_again(false);
        let mut state = self.inner.lock();
        if state.docs.contains_key(path) && state.stage == Stage::Ready {
            let uri = self.inner.map.uri_of(path);
            state.notify("textDocument/didSave", json!({ "textDocument": { "uri": uri } }));
        }
        drop(state);
        if self.inner.project.is_some() && is_makefile(path) {
            let inner = self.inner.clone();
            // Reads the whole project's folders, so not on the caller's thread.
            let _ = thread::Builder::new().name("lsp makefile".into()).spawn(move || inner.flags_changed());
        }
    }

    pub fn did_close(&self, path: &Path) {
        let mut state = self.inner.lock();
        if state.docs.remove(path).is_some() && state.stage == Stage::Ready {
            let uri = self.inner.map.uri_of(path);
            state.notify("textDocument/didClose", json!({ "textDocument": { "uri": uri } }));
        }
    }

    // Requests

    /// Stops a request and drops its callback.
    pub fn cancel(&self, id: RequestId) {
        let mut state = self.inner.lock();
        let Some(pending) = state.pending.remove(&id) else { return };
        let before = state.waiting.len();
        state.waiting.retain(|(waiting, _, _)| *waiting != id);
        if state.waiting.len() == before {
            state.notify("$/cancelRequest", json!({ "id": id }));
        }
        drop(state);
        drop(pending); // The callback may own anything, so it goes after the lock.
    }

    /// The list is in the server's order. See [`Completion::incomplete`].
    pub fn completion(
        &self,
        path: &Path,
        pos: LspPos,
        trigger: Trigger,
        done: impl FnOnce(Result<Vec<Completion>, String>) + Send + 'static,
    ) -> RequestId {
        let context = match trigger {
            Trigger::Invoked => json!({ "triggerKind": 1 }),
            Trigger::Character(c) => json!({ "triggerKind": 2, "triggerCharacter": c.to_string() }),
            Trigger::Incomplete => json!({ "triggerKind": 3 }),
        };
        let mut params = self.at(path, pos);
        params["context"] = context;
        self.ask("textDocument/completion", params, |v, _| Ok(parse::completions(v)), done)
    }

    /// Fills in what the list left out, such as documentation.
    pub fn resolve(
        &self,
        item: &Completion,
        done: impl FnOnce(Result<Completion, String>) + Send + 'static,
    ) -> RequestId {
        let incomplete = item.incomplete;
        let read = move |v: &Value, _: &Inner| {
            let found = parse::completion(v).ok_or("the answer had no label")?;
            Ok(Completion { incomplete, ..found })
        };
        self.ask("completionItem/resolve", item.raw.clone(), read, done)
    }

    pub fn hover(
        &self,
        path: &Path,
        pos: LspPos,
        done: impl FnOnce(Result<Option<Hover>, String>) + Send + 'static,
    ) -> RequestId {
        self.ask("textDocument/hover", self.at(path, pos), |v, _| Ok(parse::hover(v)), done)
    }

    pub fn signature_help(
        &self,
        path: &Path,
        pos: LspPos,
        done: impl FnOnce(Result<Option<SignatureHelp>, String>) + Send + 'static,
    ) -> RequestId {
        self.ask("textDocument/signatureHelp", self.at(path, pos), |v, _| Ok(parse::signature_help(v)), done)
    }

    pub fn definition(&self, path: &Path, pos: LspPos, done: impl FnOnce(Places) + Send + 'static) -> RequestId {
        self.places("textDocument/definition", self.at(path, pos), done)
    }

    pub fn declaration(&self, path: &Path, pos: LspPos, done: impl FnOnce(Places) + Send + 'static) -> RequestId {
        self.places("textDocument/declaration", self.at(path, pos), done)
    }

    pub fn type_definition(&self, path: &Path, pos: LspPos, done: impl FnOnce(Places) + Send + 'static) -> RequestId {
        self.places("textDocument/typeDefinition", self.at(path, pos), done)
    }

    pub fn implementation(&self, path: &Path, pos: LspPos, done: impl FnOnce(Places) + Send + 'static) -> RequestId {
        self.places("textDocument/implementation", self.at(path, pos), done)
    }

    pub fn references(
        &self,
        path: &Path,
        pos: LspPos,
        include_declaration: bool,
        done: impl FnOnce(Places) + Send + 'static,
    ) -> RequestId {
        let mut params = self.at(path, pos);
        params["context"] = json!({ "includeDeclaration": include_declaration });
        self.places("textDocument/references", params, done)
    }

    /// The outline. Servers that do not nest give a flat list.
    pub fn document_symbols(
        &self,
        path: &Path,
        done: impl FnOnce(Result<Vec<Symbol>, String>) + Send + 'static,
    ) -> RequestId {
        self.ask("textDocument/documentSymbol", self.file(path), |v, _| Ok(parse::symbols(v)), done)
    }

    pub fn workspace_symbols(
        &self,
        query: &str,
        done: impl FnOnce(Result<Vec<WorkspaceSymbol>, String>) + Send + 'static,
    ) -> RequestId {
        let read = |v: &Value, inner: &Inner| Ok(parse::workspace_symbols(v, &inner.map));
        self.ask("workspace/symbol", json!({ "query": query }), read, done)
    }

    /// The name that a rename here would change, or `None` if there is nothing to rename.
    pub fn prepare_rename(
        &self,
        path: &Path,
        pos: LspPos,
        done: impl FnOnce(Result<Option<Range<LspPos>>, String>) + Send + 'static,
    ) -> RequestId {
        let read = |v: &Value, _: &Inner| Ok(parse::range(v).or_else(|| parse::range(&v["range"])));
        self.ask("textDocument/prepareRename", self.at(path, pos), read, done)
    }

    pub fn rename(
        &self,
        path: &Path,
        pos: LspPos,
        new_name: &str,
        done: impl FnOnce(Result<WorkspaceEdit, String>) + Send + 'static,
    ) -> RequestId {
        let mut params = self.at(path, pos);
        params["newName"] = json!(new_name);
        self.ask("textDocument/rename", params, |v, inner| inner.workspace_edit(v), done)
    }

    /// clangd follows the project's `.clang-format` and uses `options` only where that is silent.
    pub fn format(
        &self,
        path: &Path,
        options: FormatOptions,
        done: impl FnOnce(Result<Vec<TextEdit>, String>) + Send + 'static,
    ) -> RequestId {
        let mut params = self.file(path);
        params["options"] = json!({ "tabSize": options.tab_size, "insertSpaces": options.insert_spaces });
        self.ask("textDocument/formatting", params, |v, _| Ok(parse::text_edits(v)), done)
    }

    pub fn format_range(
        &self,
        path: &Path,
        range: Range<LspPos>,
        options: FormatOptions,
        done: impl FnOnce(Result<Vec<TextEdit>, String>) + Send + 'static,
    ) -> RequestId {
        let mut params = self.file(path);
        params["range"] = parse::range_json(&range);
        params["options"] = json!({ "tabSize": options.tab_size, "insertSpaces": options.insert_spaces });
        self.ask("textDocument/rangeFormatting", params, |v, _| Ok(parse::text_edits(v)), done)
    }

    /// Fixes and refactorings for a selection, or for the cursor if the range is empty.
    pub fn code_actions(
        &self,
        path: &Path,
        range: Range<LspPos>,
        done: impl FnOnce(Result<Vec<Action>, String>) + Send + 'static,
    ) -> RequestId {
        let touching: Vec<Value> = {
            let state = self.inner.lock();
            let all = state.diagnostics.get(path).map_or(&[][..], Vec::as_slice);
            let touches = |d: &&Value| {
                parse::range(&d["range"]).is_some_and(|r| r.start <= range.end && range.start <= r.end)
            };
            all.iter().filter(touches).cloned().collect()
        };
        let mut params = self.file(path);
        params["range"] = parse::range_json(&range);
        params["context"] = json!({ "diagnostics": touching });
        let read = |v: &Value, inner: &Inner| {
            let mut found = parse::actions(v, &inner.map);
            found.iter_mut().filter_map(|action| action.edit.as_mut()).for_each(|edit| inner.name_as_opened(edit));
            Ok(found)
        };
        self.ask("textDocument/codeAction", params, read, done)
    }

    /// Gets the edits of an action. Nothing is written: the caller shows and applies them.
    pub fn apply(
        &self,
        action: &Action,
        done: impl FnOnce(Result<WorkspaceEdit, String>) + Send + 'static,
    ) -> RequestId {
        if let Some(edit) = action.edit.clone() {
            return self.ask_with("", Value::Null, move |_| done(Ok(edit)));
        }
        let raw = &action.raw;
        // A bare command has its name right there. An action has the command inside.
        let command = if raw["command"].is_string() { raw } else { &raw["command"] };
        if command["command"].is_string() {
            let params = json!({ "command": command["command"], "arguments": command["arguments"] });
            return self.ask_with("workspace/executeCommand", params, {
                let inner = Arc::downgrade(&self.inner);
                move |answer| {
                    let edits = answer.and_then(|answer| {
                        let inner = inner.upgrade().ok_or("closed")?;
                        let mut all = WorkspaceEdit::default();
                        for edit in &answer.edits {
                            all.files.extend(inner.workspace_edit(edit)?.files);
                        }
                        Ok(all)
                    });
                    done(edits);
                }
            });
        }
        let read = |v: &Value, inner: &Inner| inner.workspace_edit(&v["edit"]);
        self.ask("codeAction/resolve", raw.clone(), read, done)
    }

    pub fn inlay_hints(
        &self,
        path: &Path,
        range: Range<LspPos>,
        done: impl FnOnce(Result<Vec<InlayHint>, String>) + Send + 'static,
    ) -> RequestId {
        let mut params = self.file(path);
        params["range"] = parse::range_json(&range);
        self.ask("textDocument/inlayHint", params, |v, _| Ok(parse::inlay_hints(v)), done)
    }

    /// Every use in this file of the name under the cursor.
    pub fn document_highlight(
        &self,
        path: &Path,
        pos: LspPos,
        done: impl FnOnce(Result<Vec<Highlight>, String>) + Send + 'static,
    ) -> RequestId {
        self.ask("textDocument/documentHighlight", self.at(path, pos), |v, _| Ok(parse::highlights(v)), done)
    }

    pub fn semantic_tokens(
        &self,
        path: &Path,
        done: impl FnOnce(Result<Vec<SemanticToken>, String>) + Send + 'static,
    ) -> RequestId {
        let read = |v: &Value, inner: &Inner| {
            let caps = inner.lock().caps.clone();
            Ok(parse::semantic_tokens(v, &caps))
        };
        self.ask("textDocument/semanticTokens/full", self.file(path), read, done)
    }

    fn file(&self, path: &Path) -> Value {
        json!({ "textDocument": { "uri": self.inner.map.uri_of(path) } })
    }

    fn at(&self, path: &Path, pos: LspPos) -> Value {
        json!({ "textDocument": { "uri": self.inner.map.uri_of(path) }, "position": parse::pos_json(pos) })
    }

    fn places(&self, method: &'static str, params: Value, done: impl FnOnce(Places) + Send + 'static) -> RequestId {
        let read = |v: &Value, inner: &Inner| {
            let mut found = parse::locations(v, &inner.map);
            for place in &mut found {
                place.path = inner.as_opened(std::mem::take(&mut place.path));
            }
            Ok(found)
        };
        self.ask(method, params, read, done)
    }

    /// Sends a request, reads its answer with `read` on the server thread, and calls `done`.
    fn ask<T>(
        &self,
        method: &'static str,
        params: Value,
        read: impl FnOnce(&Value, &Inner) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(Result<T, String>) + Send + 'static,
    ) -> RequestId {
        // Weak, because the client's own state holds this callback.
        let inner = Arc::downgrade(&self.inner);
        self.ask_with(method, params, move |answer| {
            done(answer.and_then(|answer| read(&answer.value, &*inner.upgrade().ok_or("closed")?)))
        })
    }

    fn ask_with(
        &self,
        method: &'static str,
        params: Value,
        done: impl FnOnce(Result<Answer, String>) + Send + 'static,
    ) -> RequestId {
        let mut state = self.inner.lock();
        state.last_id += 1;
        let id = state.last_id;
        let now = Instant::now();
        let mut pending = Pending {
            method,
            made: now,
            deadline: now + self.inner.options.request_limit,
            error: None,
            edits: Vec::new(),
            done: Box::new(done),
        };
        match state.stage {
            // The answer is known already; see `apply`.
            _ if method.is_empty() => {
                pending.error = Some(String::new());
                pending.done = Box::new(move |_| {
                    (pending.done)(Ok(Answer { value: Value::Null, edits: Vec::new() }));
                });
            }
            Stage::Starting => state.waiting.push_back((id, method, params)),
            Stage::Ready => {
                state.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
            }
            Stage::Gone => pending.error = Some(format!("{} is not running", self.inner.spec.id)),
        }
        state.pending.insert(id, pending);
        self.inner.changed.notify_all();
        id
    }
}

/// What the "go to" requests answer with.
pub type Places = Result<Vec<Location>, String>;

impl Drop for Client {
    fn drop(&mut self) {
        let inner = &*self.inner;
        let mut state = inner.lock();
        state.closing = true;
        let callbacks = std::mem::take(&mut state.pending);
        if state.stage == Stage::Ready {
            state.last_id += 1;
            let id = state.last_id;
            state.send(json!({ "jsonrpc": "2.0", "id": id, "method": "shutdown" }));
        } else if let Some(server) = &mut state.server {
            server.kill();
        }
        inner.changed.notify_all();
        // A callback that owns the client can drop it on the server thread, which cannot wait for
        // itself. Then be firm at once.
        if state.server_thread == Some(thread::current().id()) {
            if let Some(server) = &mut state.server {
                server.kill();
            }
        } else {
            for limit in [POLITE, FIRM] {
                let wait = inner.changed.wait_timeout_while(state, limit, |state| !state.finished);
                state = wait.unwrap_or_else(|broken| broken.into_inner()).0;
                if let Some(server) = &mut state.server {
                    server.kill();
                }
            }
        }
        drop(state);
        drop(callbacks);
    }
}

impl State {
    fn send(&mut self, message: Value) {
        let Some(out) = &self.out else { return };
        let bytes = wire::frame(&message);
        let unread = out.unread.fetch_add(bytes.len(), Ordering::Relaxed) + bytes.len();
        let _ = out.send.send(bytes);
        if unread > MAX_UNREAD {
            // It stopped reading long ago. The server thread sees it end and starts it again.
            self.out = None;
            if let Some(server) = &mut self.server {
                server.kill();
            }
        }
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    fn send_compile_entries(&mut self, entries: Map<String, Value>) {
        if !entries.is_empty() {
            let settings = json!({ "settings": { "compilationDatabaseChanges": entries } });
            self.notify("workspace/didChangeConfiguration", settings);
        }
    }

    fn remember_error(&mut self, line: String) {
        if self.errors.len() == 20 {
            self.errors.pop_front();
        }
        self.errors.push_back(line);
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        // Nothing here panics with the lock held, and a caller's callback never has it.
        self.state.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    fn event(&self, event: LspEvent) {
        if !self.lock().closing {
            (self.on_event)(event);
        }
    }

    fn compile_entry(&self, path: &Path, language: &str) -> Option<(String, Value)> {
        self.project.as_ref()?.entry(path, language, &self.map)
    }

    /// The path as the caller wrote it when it opened the file, so it can be compared with `==`.
    fn as_opened(&self, path: PathBuf) -> PathBuf {
        let state = self.lock();
        if state.docs.contains_key(&path) {
            return path;
        }
        state.docs.keys().find(|open| same_path(open, &path)).cloned().unwrap_or(path)
    }

    fn name_as_opened(&self, edit: &mut WorkspaceEdit) {
        for file in &mut edit.files {
            file.path = self.as_opened(std::mem::take(&mut file.path));
        }
    }

    fn workspace_edit(&self, value: &Value) -> Result<WorkspaceEdit, String> {
        let mut edit = parse::workspace_edit(value, &self.map)?;
        self.name_as_opened(&mut edit);
        Ok(edit)
    }

    fn flags_changed(&self) {
        let Some(project) = &self.project else { return };
        project.forget();
        let mut entries = project.scan(&self.map);
        let open: Vec<_> = self.lock().docs.iter().map(|(path, doc)| (path.clone(), doc.language.clone())).collect();
        entries.extend(open.iter().filter_map(|(path, language)| self.compile_entry(path, language)));
        let mut state = self.lock();
        if state.stage == Stage::Ready {
            state.send_compile_entries(entries);
        }
    }

    /// Reads the databases and the Makefile again if they changed, and when the compilers clangd may ask are not the same
    /// any more, ends clangd so that the server thread starts it again with the new ones.
    fn drivers_again(&self) {
        let _one = lock(&self.deciding);
        let chosen = self.project.as_ref().and_then(Project::chosen);
        let now = crate::database::stamp(&self.root, chosen.as_deref());
        {
            let mut stamp = lock(&self.stamp);
            if *stamp == now {
                return;
            }
            *stamp = now;
        }
        let args = crate::database::clangd_args_with(&self.spec.args, &self.root, chosen.as_deref(), &self.map);
        {
            let mut current = lock(&self.args);
            if *current == args {
                return;
            }
            *current = args;
        }
        let mut guard = self.lock();
        let state = &mut *guard;
        if state.closing || state.stage == Stage::Gone {
            return;
        }
        // Without a process the next start reads the new arguments anyway.
        if let Some(server) = &mut state.server {
            state.restart = true;
            server.kill();
        }
    }

    // The server thread

    fn run(&self, pipes: Pipes) {
        self.lock().server_thread = Some(thread::current().id());
        let name = &self.spec.id;
        let mut pipes = pipes;
        let mut crashes = 0;
        loop {
            let started = Instant::now();
            let (why, refused) = self.serve(pipes);
            if self.lock().closing {
                break;
            }
            // Ended on purpose, to start with other arguments: at once, and not counted.
            let again = std::mem::take(&mut self.lock().restart);
            if !again {
                if refused {
                    self.gone(format!("{name} could not start. {why}"));
                    break;
                }
                if started.elapsed() > HEALTHY {
                    crashes = 0;
                }
                let Some(wait) = BACK_OFF.get(crashes) else {
                    self.gone(format!("{name} stopped {} times, so it was not started again. {why}", crashes + 1));
                    break;
                };
                crashes += 1;
                self.event(LspEvent::Message {
                    level: MessageLevel::Warning,
                    text: format!("{name} stopped and will start again ({crashes} of {}). {why}", BACK_OFF.len()),
                });
                let state = self.lock();
                let wait = self.changed.wait_timeout_while(state, *wait, |state| !state.closing);
                drop(wait);
            }
            let args = lock(&self.args).clone();
            match Server::start(&self.program, &args, &self.root) {
                Ok((server, next)) => {
                    let mut state = self.lock();
                    state.server = Some(server);
                    if state.closing {
                        break; // Dropped while it started. `server` ends it below.
                    }
                    pipes = next;
                }
                Err(why) => {
                    self.gone(why);
                    break;
                }
            }
        }
        let server = self.lock().server.take();
        drop(server);
        self.lock().finished = true;
        self.changed.notify_all();
    }

    fn gone(&self, why: String) {
        let mut state = self.lock();
        state.stage = Stage::Gone;
        state.waiting.clear();
        for pending in state.pending.values_mut() {
            pending.error.get_or_insert_with(|| why.clone());
        }
        drop(state);
        self.changed.notify_all();
        self.event(LspEvent::Exited(why));
    }

    /// One life of the server: say hello, read until it ends, clean up. Returns how it ended, and whether it refused
    /// to start: it would say the same again.
    fn serve(&self, pipes: Pipes) -> (String, bool) {
        let Pipes { mut stdin, stdout, stderr } = pipes;
        let (send, receive) = channel::<Vec<u8>>();
        let unread = Arc::new(AtomicUsize::new(0));
        let hello = wire::frame(&self.initialize());
        {
            let mut state = self.lock();
            state.out = Some(Out { send, unread: unread.clone() });
            state.heard = Some(Instant::now());
            state.timeouts = 0;
            state.errors.clear();
        }
        self.changed.notify_all(); // The clock now watches how long the start takes.
        let mut refused = None;
        // Scoped, so both helpers are gone before the next life starts.
        let end = thread::scope(|scope| {
            scope.spawn(move || {
                // It ends when `out` is dropped or the pipe breaks, and then closes stdin.
                let mut next = Some(hello);
                while let Some(bytes) = next {
                    if stdin.write_all(&bytes).and_then(|()| stdin.flush()).is_err() {
                        break;
                    }
                    next = receive.recv().ok();
                    if let Some(bytes) = &next {
                        unread.fetch_sub(bytes.len(), Ordering::Relaxed);
                    }
                }
            });
            scope.spawn(move || self.read_errors(BufReader::new(stderr)));
            let mut from = BufReader::new(stdout);
            let mut said_hello = false;
            let trouble = loop {
                match wire::read_message(&mut from) {
                    Ok(Some(message)) => {
                        self.lock().heard = Some(Instant::now());
                        if !said_hello && message["id"] == 0 && message["method"].is_null() {
                            said_hello = true;
                            if message["error"].is_object() {
                                let why = message["error"]["message"].as_str().unwrap_or("");
                                self.lock().remember_error(why.to_string());
                                refused = Some(why.to_string());
                                break true;
                            }
                            self.ready(&message["result"]);
                        } else {
                            self.message(message);
                        }
                    }
                    Ok(None) => break false,
                    Err(_) => break true,
                }
            };
            let mut state = self.lock();
            state.stage = Stage::Starting;
            state.out = None;
            state.progress.clear();
            let server = state.server.take();
            drop(state);
            let end = server.map(|mut server| {
                if trouble {
                    server.kill();
                }
                server.finish()
            });
            end.unwrap_or_default()
        });
        let mut state = self.lock();
        // The last line that is not a note is the one that explains it.
        let last = state.errors.iter().rev().find(|line| !line.trim().is_empty()).cloned();
        let why = match last {
            Some(line) => format!("It ended with {end}: {}", line.trim()),
            None => format!("It ended with {end}."),
        };
        let waiting: Vec<RequestId> = state.waiting.iter().map(|(id, _, _)| *id).collect();
        for (id, pending) in &mut state.pending {
            if !waiting.contains(id) {
                pending.error.get_or_insert_with(|| format!("{} stopped before it answered", self.spec.id));
            }
        }
        drop(state);
        self.changed.notify_all();
        match refused {
            Some(said) if !said.trim().is_empty() => (said, true),
            r => (why, r.is_some()),
        }
    }

    fn read_errors(&self, mut from: impl BufRead) {
        loop {
            let mut line = Vec::new();
            // Bounded, because nothing promises that a line ends.
            match from.by_ref().take(4096).read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let line = String::from_utf8_lossy(&line).trim_end().to_string();
            let mut state = self.lock();
            match line.strip_prefix(WSL_PID).and_then(|pid| pid.parse().ok()) {
                Some(pid) => {
                    if let Some(server) = &mut state.server {
                        server.set_wsl_pid(pid);
                    }
                }
                None => state.remember_error(line),
            }
        }
    }

    fn initialize(&self) -> Value {
        let mut options = match &*self.spec.id {
            "json" => json!({ "provideFormatter": true }),
            _ => json!({}),
        };
        if let Some(project) = &self.project {
            project.forget();
            options["fallbackFlags"] = json!(project.fallback(&self.map));
            options["compilationDatabaseChanges"] = Value::Object(project.scan(&self.map));
        }
        if let (Some(all), Some(own)) = (options.as_object_mut(), self.options.init_options.as_object()) {
            all.extend(own.clone());
        }
        let uri = self.map.uri_of(&self.root);
        let name = self.root.file_name().unwrap_or_default().to_string_lossy();
        // Servers stop when this process is gone. Inside WSL the number means nothing, and they
        // would stop at once.
        let pid = if !matches!(self.map, PathMap::Wsl { .. }) { json!(std::process::id()) } else { Value::Null };
        json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "processId": pid,
            "clientInfo": { "name": "Kernel", "version": env!("CARGO_PKG_VERSION") },
            "rootPath": self.map.to_server(&self.root),
            "rootUri": uri,
            "workspaceFolders": [{ "uri": uri, "name": name }],
            "capabilities": what_we_can_do(self.options.utf8),
            "initializationOptions": options,
        }})
    }

    fn ready(&self, result: &Value) {
        let caps = parse::capabilities(result, &self.spec.id);
        let open: Vec<_> = self.lock().docs.iter().map(|(path, doc)| (path.clone(), doc.language.clone())).collect();
        let entries = open.iter().filter_map(|(path, language)| self.compile_entry(path, language)).collect();
        let mut state = self.lock();
        if state.closing {
            return;
        }
        state.caps = caps.clone();
        state.notify("initialized", json!({}));
        state.send_compile_entries(entries);
        let opens: Vec<_> = state.docs.iter().map(|(path, doc)| open_params(doc, &self.map.uri_of(path))).collect();
        for params in opens {
            state.notify("textDocument/didOpen", params);
        }
        for (id, method, params) in std::mem::take(&mut state.waiting) {
            state.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        }
        state.stage = Stage::Ready;
        drop(state);
        self.event(LspEvent::Ready(caps));
    }

    fn message(&self, message: Value) {
        match (message["method"].as_str(), &message["id"]) {
            (Some(method), Value::Null) => self.notification(method, &message["params"]),
            (Some(method), id) => self.request(method, id, &message["params"]),
            (None, id) => self.answer(id.as_i64(), &message),
        }
    }

    fn answer(&self, id: Option<RequestId>, message: &Value) {
        let mut state = self.lock();
        state.timeouts = 0;
        if state.closing {
            // The only request left is `shutdown`. Closing stdin after `exit` helps servers that
            // forget to act on it.
            state.notify("exit", Value::Null);
            state.out = None;
            return;
        }
        let Some(pending) = id.and_then(|id| state.pending.remove(&id)) else { return };
        drop(state);
        let answer = match &message["error"] {
            Value::Null => Ok(Answer { value: message["result"].clone(), edits: pending.edits }),
            error if error["code"] == -32601 => {
                Err(format!("{} cannot do this ({})", self.spec.id, pending.method))
            }
            error => Err(error["message"].as_str().unwrap_or("the server gave an error").to_string()),
        };
        (pending.done)(answer);
    }

    fn notification(&self, method: &str, params: &Value) {
        match method {
            "textDocument/publishDiagnostics" => {
                let Some(path) = params["uri"].as_str().and_then(|uri| self.map.path_of(uri)) else { return };
                let path = self.as_opened(path);
                let raw = parse::list(&params["diagnostics"]);
                let items = raw.iter().filter_map(|item| parse::diagnostic(item, &self.map)).collect();
                let mut state = self.lock();
                if raw.is_empty() {
                    state.diagnostics.remove(&path);
                } else {
                    state.diagnostics.insert(path.clone(), raw.to_vec());
                }
                drop(state);
                let version = params["version"].as_i64().map(|v| v as i32);
                self.event(LspEvent::Diagnostics { path, version, items });
            }
            "$/progress" => self.progress(params),
            "window/showMessage" | "window/logMessage" => self.say(params, method == "window/logMessage"),
            _ => {} // Telemetry and servers' own extras.
        }
    }

    fn say(&self, params: &Value, log: bool) {
        let level = match params["type"].as_u64() {
            _ if log => MessageLevel::Log,
            Some(1) => MessageLevel::Error,
            Some(2) => MessageLevel::Warning,
            Some(4 | 5) => MessageLevel::Log,
            _ => MessageLevel::Info,
        };
        if let Some(text) = parse::text(&params["message"]) {
            self.event(LspEvent::Message { level, text });
        }
    }

    fn progress(&self, params: &Value) {
        let value = &params["value"];
        let token = params["token"].to_string();
        let kind = value["kind"].as_str();
        let percent = value["percentage"].as_u64().map(|n| n.min(100) as u32);
        let mut state = self.lock();
        let title = match kind {
            Some("begin") => {
                let title = parse::text(&value["title"]).unwrap_or_default();
                state.progress.insert(token, (title.clone(), percent));
                title
            }
            Some("end") => state.progress.remove(&token).unwrap_or_default().0,
            _ => match state.progress.get_mut(&token) {
                Some(work) => {
                    work.1 = percent.or(work.1);
                    work.0.clone()
                }
                None => String::new(),
            },
        };
        drop(state);
        if !matches!(kind, Some("begin" | "report" | "end")) {
            return;
        }
        let title = match value["message"].as_str().filter(|text| !text.is_empty()) {
            Some(more) if !title.is_empty() => format!("{title}: {more}"),
            Some(more) => more.to_string(),
            None => title,
        };
        self.event(LspEvent::Progress { title, percent, done: kind == Some("end") });
    }

    /// The server asks us something. Every request gets an answer, or some servers wait for ever.
    fn request(&self, method: &str, id: &Value, params: &Value) {
        let result = match method {
            "workspace/applyEdit" => {
                let mut state = self.lock();
                // It belongs to the oldest command still running. Without one, nobody asked for it.
                let running = state.pending.values_mut().find(|p| p.method == "workspace/executeCommand");
                let applied = running.is_some();
                if let Some(pending) = running {
                    pending.edits.push(params["edit"].clone());
                }
                Some(json!({ "applied": applied }))
            }
            "workspace/configuration" => {
                // The caller's own settings come first. Read again at each question: an environment can be made later.
                let (settings, usual) = (&self.options.settings, crate::python::settings(&self.spec.id, &self.root, &self.map));
                let one = |item: &Value| match item["section"].as_str() {
                    Some(name) => crate::python::section(&usual, settings, name),
                    None if settings.is_null() => usual.clone(),
                    None => settings.clone(),
                };
                Some(parse::list(&params["items"]).iter().map(one).collect())
            }
            "workspace/workspaceFolders" => {
                let name = self.root.file_name().unwrap_or_default().to_string_lossy();
                Some(json!([{ "uri": self.map.uri_of(&self.root), "name": name }]))
            }
            "window/showMessageRequest" => {
                self.say(params, false);
                Some(Value::Null)
            }
            "window/showDocument" => Some(json!({ "success": false })),
            "client/registerCapability" | "client/unregisterCapability" | "window/workDoneProgress/create" => {
                Some(Value::Null)
            }
            name if name.ends_with("/refresh") => Some(Value::Null),
            _ => None,
        };
        let answer = match result {
            Some(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            None => {
                let error = json!({ "code": -32601, "message": format!("{method} is not supported") });
                json!({ "jsonrpc": "2.0", "id": id, "error": error })
            }
        };
        self.lock().send(answer);
    }

    // The clock thread

    fn clock(&self) {
        let mut state = self.lock();
        while !state.closing {
            let now = Instant::now();
            let due: Vec<RequestId> = state
                .pending
                .iter()
                .filter(|(_, pending)| pending.error.is_some() || pending.deadline <= now)
                .map(|(id, _)| *id)
                .collect();
            let mut calls = Vec::new();
            for id in due {
                let Some(mut pending) = state.pending.remove(&id) else { continue };
                let why = pending.error.take().unwrap_or_else(|| {
                    state.waiting.retain(|(waiting, _, _)| *waiting != id);
                    state.notify("$/cancelRequest", json!({ "id": id }));
                    let silent = state.heard.is_none_or(|heard| heard < pending.made);
                    state.timeouts = if silent { state.timeouts + 1 } else { 0 };
                    let limit = self.options.request_limit.as_secs_f32();
                    format!("{} did not answer within {limit} seconds", self.spec.id)
                });
                calls.push((pending.done, why));
            }
            // It neither answers nor says anything. End it, and the server thread starts a new one.
            let starting_since = state.heard.filter(|_| state.stage == Stage::Starting && state.out.is_some());
            let hung = state.stage == Stage::Ready && state.timeouts >= HUNG_AFTER;
            if hung || starting_since.is_some_and(|since| since + START_LIMIT <= now) {
                state.timeouts = 0;
                state.remember_error(format!("{} stopped answering", self.spec.id));
                if let Some(server) = &mut state.server {
                    server.kill();
                }
            }
            if !calls.is_empty() {
                drop(state);
                for (done, why) in calls {
                    done(Err(why));
                }
                state = self.lock();
                continue;
            }
            let deadlines = state.pending.values().map(|pending| pending.deadline);
            let next = deadlines.chain(starting_since.map(|since| since + START_LIMIT)).filter(|at| *at > now).min();
            state = match next {
                Some(at) => {
                    let wait = self.changed.wait_timeout(state, at.saturating_duration_since(now));
                    wait.unwrap_or_else(|broken| broken.into_inner()).0
                }
                None => self.changed.wait(state).unwrap_or_else(|broken| broken.into_inner()),
            };
        }
    }
}

/// Each file the compilers are read from, with its size and time.
type Stamp = Vec<(PathBuf, u64, Option<SystemTime>)>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|broken| broken.into_inner())
}

fn path_map(program: &Path, root: &Path) -> PathMap {
    match split_wsl(&program.to_string_lossy()) {
        Some((_, share, _)) if cfg!(windows) => {
            // Keep the spelling the person's folder has, `wsl$` or `wsl.localhost`.
            let own = split_wsl(&root.to_string_lossy()).map(|(_, share, _)| share);
            PathMap::Wsl { share: own.unwrap_or(share) }
        }
        _ => PathMap::here(root),
    }
}

fn open_params(doc: &Doc, uri: &str) -> Value {
    json!({ "textDocument": {
        "uri": uri, "languageId": doc.language, "version": doc.version, "text": doc.text,
    }})
}

fn what_we_can_do(utf8: bool) -> Value {
    let encodings = if utf8 { json!(["utf-8", "utf-16"]) } else { json!(["utf-16"]) };
    let numbers = |last: u32| (1..=last).collect::<Vec<u32>>();
    let markdown = json!(["markdown", "plaintext"]);
    json!({
        "general": { "positionEncodings": encodings },
        "offsetEncoding": encodings, // clangd before 17
        "window": { "workDoneProgress": true, "showMessage": {} },
        "workspace": {
            "applyEdit": true,
            "configuration": true,
            "workspaceFolders": true,
            "didChangeConfiguration": {},
            "executeCommand": {},
            "symbol": { "symbolKind": { "valueSet": numbers(26) } },
            "workspaceEdit": { "documentChanges": true },
        },
        "textDocument": {
            "synchronization": { "didSave": true },
            "publishDiagnostics": {
                "relatedInformation": true,
                "versionSupport": true,
                "codeActionsInline": true, // clangd: the fixes come with the error
            },
            "completion": {
                "contextSupport": true,
                "editsNearCursor": true, // clangd: `p.x` on a pointer offers `p->x`
                "completionItem": {
                    "snippetSupport": true,
                    "deprecatedSupport": true,
                    "documentationFormat": markdown,
                    "labelDetailsSupport": true,
                    "resolveSupport": { "properties": ["documentation", "detail", "additionalTextEdits"] },
                },
                "completionItemKind": { "valueSet": numbers(25) },
            },
            "hover": { "contentFormat": markdown },
            "signatureHelp": {
                "contextSupport": true,
                "signatureInformation": {
                    "documentationFormat": markdown,
                    "parameterInformation": { "labelOffsetSupport": true },
                    "activeParameterSupport": true,
                },
            },
            "definition": { "linkSupport": true },
            "declaration": { "linkSupport": true },
            "typeDefinition": { "linkSupport": true },
            "implementation": { "linkSupport": true },
            "references": {},
            "documentHighlight": {},
            "documentSymbol": {
                "hierarchicalDocumentSymbolSupport": true,
                "symbolKind": { "valueSet": numbers(26) },
            },
            "formatting": {},
            "rangeFormatting": {},
            "rename": { "prepareSupport": true },
            "inlayHint": {},
            "codeAction": {
                "isPreferredSupport": true,
                "disabledSupport": true,
                "dataSupport": true,
                "resolveSupport": { "properties": ["edit"] },
                "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [
                    "", "quickfix", "refactor", "refactor.extract", "refactor.inline",
                    "refactor.rewrite", "source", "source.organizeImports",
                ]}},
            },
            "semanticTokens": {
                "requests": { "full": true },
                "formats": ["relative"],
                "tokenTypes": [
                    "namespace", "type", "class", "enum", "interface", "struct", "typeParameter", "parameter",
                    "variable", "property", "enumMember", "event", "function", "method", "macro", "keyword",
                    "modifier", "comment", "string", "number", "regexp", "operator", "decorator",
                ],
                "tokenModifiers": [
                    "declaration", "definition", "readonly", "static", "deprecated", "abstract", "async",
                    "modification", "documentation", "defaultLibrary",
                ],
            },
        },
    })
}

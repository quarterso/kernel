//! Kernel's language layer on a real cross-compiled tree that we did not write: Raspberry Pi's
//! pico-examples (0d62f75b) with its CMake database for arm-none-eabi-gcc and a Cortex-M0+, and the
//! pico-sdk 2.3.1 beside it. Both are read only. Edits are asked for on the real tree and never
//! applied there; they are applied to a copy in the temporary folder, with a database of its own.
//!
//! Every answer of clangd is checked against one worked out apart from it: grep and awk over the
//! files, and the real arm-none-eabi-gcc.
//!
//! The tree is on the test computer only, in a room that shows it to one job. There:
//!   lt.sh real-fw "-p quarter-lsp --test real_fw -- --ignored --nocapture" kernel/samples/real-fw
//! Without the tree the test fails. It is ignored by default so that other runs do not need it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use quarter_lsp::*;
use serde_json::Value;

const FW: &str = "/home/worker/kernel/samples/real-fw";
const ANSWER: Duration = Duration::from_secs(180);

/// Runs a shell line and gives what it printed.
fn sh(line: &str) -> String {
    let out = Command::new("sh").arg("-c").arg(line).output().expect("sh runs");
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

fn ask<T: Send + 'static>(run: impl FnOnce(Box<dyn FnOnce(Result<T, String>) + Send>) -> RequestId) -> Result<T, String> {
    let (send, receive) = channel();
    run(Box::new(move |answer| drop(send.send(answer))));
    receive.recv_timeout(ANSWER).unwrap_or_else(|_| Err(format!("no answer in {} seconds", ANSWER.as_secs())))
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn pos(text: &str, needle: &str, more: usize) -> LspPos {
    let at = text.find(needle).unwrap_or_else(|| panic!("the text has no {needle:?}"));
    pos_at(text, at + more, Encoding::Utf16)
}

/// What a check found. All of them run, then the test fails with every one that did not hold.
#[derive(Default)]
struct Checks {
    failed: Vec<String>,
}

impl Checks {
    fn check(&mut self, name: &str, ok: bool, detail: impl std::fmt::Display) {
        println!("CHECK {name}: {} {detail}", if ok { "ok" } else { "FAIL" });
        if !ok {
            self.failed.push(format!("{name}: {detail}"));
        }
    }

    fn end(self) {
        assert!(self.failed.is_empty(), "{} checks did not hold:\n{}", self.failed.len(), self.failed.join("\n"));
    }
}

/// The events of one client, read as the test waits.
struct Watch {
    events: Receiver<LspEvent>,
    /// Prints each event, for a run that has to be read afterwards.
    loud: bool,
    indexing: bool,
    began: bool,
    ended: Option<Instant>,
}

impl Watch {
    fn new() -> (impl Fn(LspEvent) + Send + Sync + 'static, Watch) {
        let (send, events) = channel();
        (move |event| drop(send.send(event)), Watch { events, loud: false, indexing: false, began: false, ended: None })
    }

    fn next(&mut self, until: Instant) -> Option<LspEvent> {
        let event = self.events.recv_timeout(until.saturating_duration_since(Instant::now())).ok()?;
        if self.loud {
            match &event {
                LspEvent::Diagnostics { path, version, items } => println!("event: problems of {} version {version:?}: {}", path.display(), shown(items)),
                other => println!("event: {other:.160?}"),
            }
        }
        match &event {
            LspEvent::Progress { title, done, .. } if title.starts_with("indexing") => {
                self.began = true;
                self.indexing = !done;
                self.ended = done.then(Instant::now);
            }
            LspEvent::Exited(why) => panic!("clangd ended: {why}"),
            LspEvent::Message { level: MessageLevel::Error, text } => println!("clangd said: {text}"),
            _ => {}
        }
        Some(event)
    }

    fn ready(&mut self) -> Capabilities {
        let until = Instant::now() + ANSWER;
        while let Some(event) = self.next(until) {
            if let LspEvent::Ready(caps) = event {
                return caps;
            }
        }
        panic!("clangd never said it was ready");
    }

    /// The last list for a file that comes within a few seconds of the first.
    fn diagnostics(&mut self, path: &Path, version: i32) -> Vec<Diagnostic> {
        let until = Instant::now() + ANSWER;
        let mut found = None;
        let mut settle = until;
        while Instant::now() < settle.min(until) {
            let Some(event) = self.next(settle.min(until)) else { break };
            if let LspEvent::Diagnostics { path: p, version: v, items } = event
                && p == path
                && v.is_none_or(|v| v >= version)
            {
                found = Some(items);
                settle = Instant::now() + Duration::from_secs(4);
            }
        }
        found.unwrap_or_else(|| panic!("no problems list came for {}", path.display()))
    }

    /// Waits until the background index has been quiet for five seconds. Gives how long it took.
    fn indexed(&mut self, limit: Duration) -> Option<Duration> {
        let start = Instant::now();
        let until = start + limit;
        loop {
            let quiet = self.ended.is_some_and(|at| at.elapsed() > Duration::from_secs(5)) && !self.indexing;
            if quiet || (!self.began && start.elapsed() > Duration::from_secs(90)) {
                return self.began.then(|| start.elapsed());
            }
            if Instant::now() >= until {
                return None;
            }
            let _ = self.next((Instant::now() + Duration::from_secs(1)).min(until));
        }
    }
}

fn shown(list: &[Diagnostic]) -> String {
    list.iter().map(|d| format!("{}:{} {:?} {}", d.range.start.line + 1, d.range.start.character + 1, d.severity, d.message)).collect::<Vec<_>>().join(" | ")
}

/// Every place as file and line from 1, for comparing with grep.
fn lines_of(places: impl IntoIterator<Item = (PathBuf, u32)>) -> BTreeMap<(PathBuf, u32), usize> {
    let mut all = BTreeMap::new();
    for (path, line) in places {
        *all.entry((real(&path), line)).or_insert(0) += 1;
    }
    all
}

/// grep's word matches of `name` in these files, one per match, as file and line from 1.
fn grep_words(name: &str, files: &[PathBuf]) -> BTreeMap<(PathBuf, u32), usize> {
    let mut found = Vec::new();
    for file in files {
        let out = sh(&format!("grep -now '{name}' '{}'", file.display()));
        for line in out.lines() {
            let number = line.split(':').next().and_then(|n| n.parse().ok()).expect("grep gives a line number");
            found.push((file.clone(), number));
        }
    }
    lines_of(found)
}

struct Tree {
    examples: PathBuf,
    sdk: PathBuf,
    database: Vec<Value>,
}

impl Tree {
    fn open() -> Tree {
        let examples = PathBuf::from(FW).join("pico-examples");
        let sdk = PathBuf::from(FW).join("pico-sdk");
        assert!(examples.join("build/compile_commands.json").is_file(), "the tree is not here: {}", examples.display());
        assert!(sdk.join("src").is_dir(), "the SDK is not here: {}", sdk.display());
        let text = std::fs::read(examples.join("build/compile_commands.json")).unwrap();
        let database: Vec<Value> = serde_json::from_slice(&text).expect("the database reads");
        Tree { examples, sdk, database }
    }

    /// The source files the database compiles, once each.
    fn files(&self) -> BTreeSet<PathBuf> {
        self.database
            .iter()
            .filter_map(|e| {
                let file = Path::new(e["file"].as_str()?);
                Some(real(&Path::new(e["directory"].as_str().unwrap_or("/")).join(file)))
            })
            .collect()
    }

    fn entry(&self, file: &Path) -> Value {
        let file = real(file);
        self.database.iter().find(|e| e["file"].as_str().is_some_and(|f| real(Path::new(f)) == file)).cloned().expect("the file is in the database")
    }
}

fn start(root: &Path) -> (Client, Watch) {
    start_as(servers_for("c").into_iter().next().unwrap(), root)
}

fn start_as(spec: ServerSpec, root: &Path) -> (Client, Watch) {
    let (on_event, watch) = Watch::new();
    let options = StartOptions { request_limit: ANSWER, ..StartOptions::default() };
    let client = Client::start_with(spec, root, options, on_event).expect("clangd starts");
    (client, watch)
}

/// Opening blink.c of the real tree: its problems, its macros from the board header, go to
/// definition, find references, go to a function, and a rename that is only asked for.
#[test]
#[ignore = "needs the pico tree: see the top of this file"]
fn real_tree_blink_reads_right_and_names_are_followed() {
    let tree = Tree::open();
    let mut checks = Checks::default();
    println!("MANIFEST\n{}", sh(&format!("cat {FW}/MANIFEST.tsv")));
    println!("clangd: {}", sh("clangd --version | head -1"));
    println!("gcc: {}", sh("arm-none-eabi-gcc --version | head -1"));
    println!("database: {} entries, {} files", tree.database.len(), tree.files().len());

    // The compilers that the database names, by grep, against what Kernel will let clangd ask.
    let by_grep = sh(&format!("grep -o '\"command\": \"[^ ]*' {}/build/compile_commands.json | sort -u | cut -d'\"' -f4", tree.examples.display()));
    let mut drivers: Vec<String> = query_drivers(&tree.examples).iter().map(|p| p.display().to_string()).collect();
    drivers.sort();
    checks.check("compilers of the database", drivers.join("\n") == by_grep && !by_grep.is_empty(), format!("Kernel {drivers:?}, grep {by_grep:?}"));
    checks.check("database found", database_for(&tree.examples) == Some(tree.examples.join("build/compile_commands.json")), format!("{:?}", database_for(&tree.examples)));

    let blink = tree.examples.join("blink/blink.c");
    let text = std::fs::read_to_string(&blink).unwrap();
    println!("blink.c entry: {}", tree.entry(&blink));
    let before = text.clone();
    let (client, mut watch) = start(&tree.examples);
    println!("program {} {:?}", client.program().display(), client.args());
    let asked = client.args().iter().any(|a| a.starts_with("--query-driver=") && a.contains("arm-none-eabi-gcc"));
    checks.check("clangd may ask the cross compiler", asked, format!("{:?}", client.args()));
    client.did_open(&blink, "c", &text);
    let caps = watch.ready();
    println!("server {} {:?}", caps.server, caps.server_version);
    let found = watch.diagnostics(&blink, 1);
    println!("blink.c problems: {}", shown(&found));
    let errors: Vec<_> = found.iter().filter(|d| d.severity == Severity::Error).collect();
    let missing = found.iter().any(|d| d.message.contains("file not found") || d.message.contains("unknown type name"));
    checks.check("blink.c opens with no errors", errors.is_empty() && !missing, shown(&found));

    // PICO_DEFAULT_LED_PIN is what the board header says, by awk.
    let board = tree.sdk.join("src/boards/include/boards/pico.h");
    let defined = sh(&format!("grep -n -E '^#define PICO_DEFAULT_LED_PIN ' {}", board.display()));
    let (line, value) = defined.split_once(':').map(|(l, rest)| (l.parse::<u32>().unwrap_or(0), rest.split_whitespace().nth(2).unwrap_or("").to_string())).unwrap_or((0, String::new()));
    println!("board header: {defined}");
    let call = "gpio_put(PICO_DEFAULT_LED_PIN";
    let pin = pos(&text, call, 9 + 2);
    let hover = ask(|done| client.hover(&blink, pin, done));
    let markdown = hover.as_ref().ok().and_then(Option::as_ref).map(|h| h.markdown.clone()).unwrap_or_default();
    println!("hover PICO_DEFAULT_LED_PIN: {markdown:?}");
    checks.check("PICO_DEFAULT_LED_PIN is the board's", !value.is_empty() && markdown.contains(&format!("#define PICO_DEFAULT_LED_PIN {value}")), format!("board {value:?}, hover {markdown:?}"));
    let to = ask(|done| client.definition(&blink, pin, done)).unwrap_or_default();
    let landed: Vec<_> = to.iter().map(|l| (real(&l.path), l.range.start.line + 1)).collect();
    checks.check("go to definition of a macro", landed == [(real(&board), line)], format!("went to {landed:?}, grep says {}:{line}", board.display()));

    // gpio_put: a static inline function of the SDK's header, by grep.
    let grep = sh(&format!("grep -rn -E '^static inline void gpio_put\\(' {}/src --include=*.h", tree.sdk.display()));
    println!("grep gpio_put: {grep}");
    let mut parts = grep.splitn(3, ':');
    let (file, line) = (PathBuf::from(parts.next().unwrap_or("")), parts.next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0));
    let to = ask(|done| client.definition(&blink, pos(&text, call, 2), done)).unwrap_or_default();
    let landed: Vec<_> = to.iter().map(|l| (real(&l.path), l.range.start.line + 1)).collect();
    checks.check("go to definition of gpio_put", grep.lines().count() == 1 && landed == [(real(&file), line)], format!("went to {landed:?}, grep says {grep}"));

    // Go to a function in the file, against the definitions grep finds at the start of a line.
    let outline = ask(|done| client.document_symbols(&blink, done)).unwrap_or_default();
    let named: Vec<_> = outline.iter().filter(|s| s.kind == SymbolKind::Function).map(|s| (s.name.clone(), s.selection.start.line + 1)).collect();
    let by_grep: Vec<(String, u32)> = sh(&format!("grep -n -E '^[a-z_]+ [a-z_]+\\(.*\\) \\{{' {}", blink.display()))
        .lines()
        .filter_map(|l| {
            let (n, rest) = l.split_once(':')?;
            Some((rest.split_whitespace().nth(1)?.split('(').next()?.to_string(), n.parse().ok()?))
        })
        .collect();
    checks.check("functions of blink.c", !named.is_empty() && named == by_grep, format!("clangd {named:?}, grep {by_grep:?}"));

    // The whole tree's index, for uses in other files.
    let took = watch.indexed(Duration::from_secs(1500));
    println!("index: {took:?}");
    checks.check("the tree was indexed", took.is_some(), format!("{took:?}"));
    let symbols = ask(|done| client.workspace_symbols("gpio_put", done)).unwrap_or_default();
    let exact: Vec<_> = symbols.iter().filter(|s| s.name == "gpio_put").map(|s| (real(&s.location.path), s.location.range.start.line + 1)).collect();
    checks.check("a function found by name in the whole tree", exact == [(real(&file), line)], format!("{exact:?} of {} found", symbols.len()));

    // Where pico_set_led is used, against grep over the files the database builds and every header.
    let at = pos(&text, "pico_set_led(true)", 2);
    let uses = ask(|done| client.references(&blink, at, true, done));
    let got = lines_of(uses.clone().unwrap_or_default().into_iter().map(|l| (l.path, l.range.start.line + 1)));
    let built = tree.files();
    let mut files: Vec<PathBuf> = sh(&format!("grep -rlw pico_set_led {} --include=*.c --include=*.h", tree.examples.display())).lines().map(|l| real(Path::new(l))).collect();
    let unbuilt: Vec<_> = files.iter().filter(|f| f.extension().is_some_and(|e| e == "c") && !built.contains(*f)).cloned().collect();
    files.retain(|f| !unbuilt.contains(f));
    let want = grep_words("pico_set_led", &files);
    println!("not built for this board, so not known: {unbuilt:?}");
    let count = |m: &BTreeMap<(PathBuf, u32), usize>| m.values().sum::<usize>();
    checks.check("where pico_set_led is used", uses.is_ok() && got == want, format!("clangd {} {got:?}, grep {} {want:?} ({:?})", count(&got), count(&want), uses.as_ref().err()));

    // A rename is asked for and not applied: the edits are the uses, and the tree is as it was.
    let edit = ask(|done| client.rename(&blink, at, "pico_led_set", done));
    let edits = lines_of(edit.clone().unwrap_or_default().files.iter().flat_map(|f| f.edits.iter().map(|e| (f.path.clone(), e.range.start.line + 1))).collect::<Vec<_>>());
    let right = edit.as_ref().is_ok_and(|e| e.files.iter().all(|f| f.edits.iter().all(|x| x.text == "pico_led_set")));
    checks.check("rename asks for the edits grep finds", right && edits == want, format!("{} edits {edits:?} ({:?})", count(&edits), edit.as_ref().err()));
    checks.check("the tree is as it was", std::fs::read_to_string(&blink).unwrap() == before, "blink.c");
    drop(client);
    checks.end();
}

/// A copy of blink in the temporary folder with mistakes planted in it: a misspelled call, a file
/// with its include taken out, and a file that asks the target and the C library what they are.
/// Each mistake gets a problem and a fix, and a rename is applied to the copy.
#[test]
#[ignore = "needs the pico tree: see the top of this file"]
fn real_tree_copy_planted_mistakes_get_problems_and_fixes() {
    let tree = Tree::open();
    let mut checks = Checks::default();
    let blink = tree.examples.join("blink/blink.c");
    let original = std::fs::read_to_string(&blink).unwrap();
    let copy = std::env::temp_dir().join(format!("kernel-real-fw-copy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&copy);
    std::fs::create_dir_all(copy.join("blink")).unwrap();
    std::fs::create_dir_all(copy.join("build")).unwrap();
    let typo = original.replacen("gpio_put(PICO_DEFAULT_LED_PIN", "gpio_putt(PICO_DEFAULT_LED_PIN", 1);
    let include = "#include \"pico/stdlib.h\"\n";
    let bare = original.replacen(include, "", 1);
    let probe = "#include <stdio.h>\n#include \"pico/stdlib.h\"\n#if !defined(__thumb__) || __SIZEOF_POINTER__ != 4 || !defined(__ARM_ARCH_6M__)\n#error not the target of the build\n#endif\nconst char *lib = _NEWLIB_VERSION;\nint led = PICO_DEFAULT_LED_PIN;\n";
    checks.check("the mistakes are planted", typo != original && bare != original, "");
    let entry = tree.entry(&blink);
    let mut entries = Vec::new();
    for (name, body) in [("blink.c", original.as_str()), ("broken.c", typo.as_str()), ("bare.c", bare.as_str()), ("probe.c", probe)] {
        let file = copy.join("blink").join(name);
        std::fs::write(&file, body).unwrap();
        let mut e = entry.clone();
        let real_name = e["file"].as_str().unwrap().to_string();
        let new_name = file.display().to_string();
        e["file"] = Value::String(new_name.clone());
        if let Some(command) = e["command"].as_str() {
            e["command"] = Value::String(command.replace(&real_name, &new_name));
        }
        // `get_mut`, not `e["arguments"]`: that would add `"arguments": null`, which clangd refuses for the whole file.
        if let Some(list) = e.get_mut("arguments").and_then(Value::as_array_mut) {
            for a in list.iter_mut() {
                if a.as_str() == Some(real_name.as_str()) {
                    *a = Value::String(new_name.clone());
                }
            }
        }
        if let Some(o) = e.as_object_mut() {
            o.remove("output");
        }
        entries.push(e);
    }
    std::fs::write(copy.join("build/compile_commands.json"), serde_json::to_string_pretty(&entries).unwrap()).unwrap();
    let (client, mut watch) = start(&copy);
    watch.loud = true;
    println!("copy {} {:?}", copy.display(), client.args());
    // clangd's own account of one file: which database, which command, which headers.
    let args = client.args().iter().filter(|a| a.starts_with("--query-driver")).cloned().collect::<Vec<_>>().join(" ");
    println!("clangd --check:\n{}", sh(&format!("cd {} && timeout 120 clangd {args} --check={}/blink/probe.c 2>&1 | grep -v '^V\\[' | head -80", copy.display(), copy.display())));
    let path = |name: &str| copy.join("blink").join(name);
    for (name, body) in [("blink.c", original.as_str()), ("broken.c", typo.as_str()), ("bare.c", bare.as_str()), ("probe.c", probe)] {
        client.did_open(&path(name), "c", body);
    }
    watch.ready();
    let took = watch.indexed(Duration::from_secs(600));
    println!("copy index: {took:?}");

    // The target and the C library, against the real compiler.
    let found = watch_list(&client, &mut watch, &path("probe.c"), probe);
    println!("probe.c problems: {}", shown(&found));
    checks.check("the target of the build", !found.iter().any(|d| d.severity == Severity::Error), shown(&found));
    let flags = "-mcpu=cortex-m0plus -mthumb";
    let newlib = sh(&format!("echo '#include <stdio.h>' | arm-none-eabi-gcc {flags} -dM -E -x c - | grep -E '^#define _NEWLIB_VERSION '"));
    let hover = ask(|done| client.hover(&path("probe.c"), pos(probe, "_NEWLIB_VERSION;", 3), done));
    let markdown = hover.ok().flatten().map(|h| h.markdown).unwrap_or_default();
    println!("gcc: {newlib}\nhover: {markdown:?}");
    checks.check("newlib's version is gcc's", !newlib.is_empty() && markdown.contains(&newlib), format!("gcc {newlib:?}"));
    let header = sh(&format!("cd {} && arm-none-eabi-gcc {flags} -H -fsyntax-only -x c - < blink/probe.c 2>&1 | grep -m1 -E '^\\. .*/stdio\\.h$' | cut -c3-", copy.display()));
    let to = ask(|done| client.definition(&path("probe.c"), pos(probe, "stdio.h", 1), done)).unwrap_or_default();
    let landed: Vec<_> = to.iter().map(|l| real(&l.path)).collect();
    checks.check("<stdio.h> is newlib's, as gcc reads it", !header.is_empty() && landed == [real(Path::new(&header))], format!("clangd {landed:?}, gcc {header:?}"));

    // A misspelled call: a problem on it, and a fix that gives back the file as it was.
    let found = watch_list(&client, &mut watch, &path("broken.c"), &typo);
    println!("broken.c problems: {}", shown(&found));
    let spot = pos(&typo, "gpio_putt(", 0);
    let on = found.iter().find(|d| d.range.start == spot && d.severity == Severity::Error);
    checks.check("the misspelled call is a problem", on.is_some(), shown(&found));
    let actions = ask(|done| client.code_actions(&path("broken.c"), spot..spot, done)).unwrap_or_default();
    println!("fixes: {:?}", actions.iter().map(|a| (&a.title, &a.kind)).collect::<Vec<_>>());
    let mut mended = None;
    for a in &actions {
        let Ok(edit) = ask(|done| client.apply(a, done)) else { continue };
        let Some(f) = edit.files.iter().find(|f| real(&f.path) == real(&path("broken.c"))) else { continue };
        if apply_edits(&typo, &f.edits, Encoding::Utf16).is_ok_and(|t| t == original) {
            mended = Some(a.title.clone());
        }
    }
    checks.check("a fix gives back gpio_put", mended.is_some(), format!("{mended:?}"));

    // The include taken out: a problem, and a fix that adds a header which declares the function. Without pico/stdlib.h the
    // board's LED pin is not defined, so the branch that calls gpio_init is not compiled; sleep_ms in main is.
    let found = watch_list(&client, &mut watch, &path("bare.c"), &bare);
    println!("bare.c problems: {}", shown(&found));
    let on = found.iter().find(|d| d.severity == Severity::Error && d.message.contains("'sleep_ms'")).cloned();
    checks.check("the missing include is a problem", on.is_some(), shown(&found));
    let mut added = None;
    if let Some(d) = &on {
        let actions = ask(|done| client.code_actions(&path("bare.c"), d.range.clone(), done)).unwrap_or_default();
        println!("fixes: {:?}", actions.iter().map(|a| (&a.title, &a.kind)).collect::<Vec<_>>());
        for a in actions.iter().filter(|a| a.title.contains("#include") || a.title.contains("Include")) {
            let Ok(edit) = ask(|done| client.apply(a, done)) else { continue };
            let Some(f) = edit.files.iter().find(|f| real(&f.path) == real(&path("bare.c"))) else { continue };
            if let Ok(t) = apply_edits(&bare, &f.edits, Encoding::Utf16) {
                added = Some((a.title.clone(), t));
                break;
            }
        }
    }
    let mut declared = 0;
    if let Some((title, fixed)) = &added {
        let new_line = fixed.lines().find(|l| l.starts_with("#include") && !bare.lines().any(|b| b == *l)).unwrap_or("").to_string();
        let name = new_line.split(['"', '<', '>']).nth(1).unwrap_or("").to_string();
        // Does the file now declare sleep_ms? The real compiler says, with the database's own command for blink.c, once for
        // the file before the fix and once after.
        let gcc = |text: &str| {
            let file = copy.join("blink").join("gcc-check.c");
            std::fs::write(&file, text).unwrap();
            let mut words = entry["command"].as_str().unwrap_or("").split_whitespace();
            let mut command = vec![];
            while let Some(w) = words.next() {
                match w {
                    "-o" => drop(words.next()),
                    "-c" => {
                        words.next();
                        command.extend(["-fsyntax-only".to_string(), file.display().to_string()]);
                    }
                    w => command.push(w.to_string()),
                }
            }
            let dir = entry["directory"].as_str().unwrap_or("/");
            let out = Command::new("sh").arg("-c").arg(format!("cd '{dir}' && LC_ALL=C {} 2>&1", command.join(" "))).output().expect("sh runs");
            let _ = std::fs::remove_file(&file);
            (out.status.success(), String::from_utf8_lossy(&out.stdout).trim_end().to_string())
        };
        let ((_, before), (after_ok, after)) = (gcc(&bare), gcc(fixed));
        println!("gcc on bare.c: {}\ngcc after the fix (built: {after_ok}): {}", before.lines().filter(|l| l.contains("error")).take(4).collect::<Vec<_>>().join(" | "), after.lines().filter(|l| l.contains("error")).take(4).collect::<Vec<_>>().join(" | "));
        declared = usize::from(fix_declares(&before, &after));
        println!("fix {title:?} added {new_line:?}; {name}");
        // As the window keeps it: the fixed text is saved.
        std::fs::write(path("bare.c"), fixed).unwrap();
        client.did_change(&path("bare.c"), fixed);
        let after = watch.diagnostics(&path("bare.c"), 3);
        println!("bare.c after the fix: {}", shown(&after));
        checks.check("after the fix sleep_ms is known", !after.iter().any(|d| d.message.contains("'sleep_ms'")), shown(&after));
    }
    checks.check("a fix adds a header that declares sleep_ms", declared > 0, format!("{:?}", added.as_ref().map(|a| &a.0)));

    // A rename applied to the copy, against grep before and after.
    let files: Vec<PathBuf> = ["blink.c", "broken.c", "bare.c"].iter().map(|n| real(&path(n))).collect();
    let want = grep_words("pico_set_led", &files);
    let at = pos(&original, "pico_set_led(true)", 2);
    let edit = ask(|done| client.rename(&path("blink.c"), at, "pico_led_set", done));
    let got = lines_of(edit.clone().unwrap_or_default().files.iter().flat_map(|f| f.edits.iter().map(|e| (f.path.clone(), e.range.start.line + 1))).collect::<Vec<_>>());
    checks.check("rename in the copy finds what grep finds", got == want, format!("{got:?} against {want:?} ({:?})", edit.as_ref().err()));
    for f in edit.unwrap_or_default().files {
        let old = std::fs::read_to_string(&f.path).unwrap();
        if let Ok(new) = apply_edits(&old, &f.edits, Encoding::Utf16) {
            std::fs::write(&f.path, new).unwrap();
        }
    }
    let left = grep_words("pico_set_led", &files);
    let now = grep_words("pico_led_set", &files);
    let count = |m: &BTreeMap<(PathBuf, u32), usize>| m.values().sum::<usize>();
    checks.check("after the rename", left.is_empty() && count(&now) == count(&want) && count(&want) > 0, format!("old name {} times, new name {} of {}", count(&left), count(&now), count(&want)));
    drop(client);

    // The control: the same copy with clangd told to ask no compiler, as Kernel started it before. probe.c must then have
    // errors, or the checks above could not have seen the difference.
    let mut spec = servers_for("c").into_iter().next().unwrap();
    spec.args.push("--query-driver=/no/such/arm-none-eabi-gcc".into());
    let (client, mut watch) = start_as(spec, &copy);
    client.did_open(&path("probe.c"), "c", probe);
    watch.ready();
    let found = watch.diagnostics(&path("probe.c"), 1);
    println!("probe.c with no compiler asked: {}", shown(&found));
    checks.check("the control: without the compiler, probe.c has errors", found.iter().any(|d| d.severity == Severity::Error), shown(&found));
    drop(client);
    let _ = std::fs::remove_dir_all(&copy);
    checks.end();
}

/// The problems of an open file as they are now that the index is there. clangd sends a list again only for a new text: the
/// same text sent back is not built again. So one more line goes at the end, which moves no place above it.
fn watch_list(client: &Client, watch: &mut Watch, path: &Path, text: &str) -> Vec<Diagnostic> {
    client.did_change(path, &format!("{text}\n"));
    watch.diagnostics(path, 2)
}

/// Whether gcc says that an include fix declares sleep_ms: gcc named sleep_ms before the fix, and after it gcc read the whole
/// file and did not name it. Other errors may stay: on the pico tree pico/time.h brings the board's header, so the gpio_init
/// branch is compiled now, and its calls are undeclared (seen at c8666912). So gcc's exit status says nothing here; a fatal
/// error does, because gcc stops there, before it reaches sleep_ms.
fn fix_declares(before: &str, after: &str) -> bool {
    let names_it = |said: &str| said.lines().any(|l| l.contains("sleep_ms") && (l.contains("error") || l.contains("warning")));
    let stopped = after.lines().any(|l| l.contains("fatal error:") || l.trim() == "compilation terminated.");
    names_it(before) && !stopped && !names_it(after)
}

/// A fix that adds a header gcc cannot find ends gcc with a fatal error before it reaches sleep_ms. Then sleep_ms is not named
/// after the fix, and that is no proof. The lines are gcc 14's own words for these cases.
#[test]
fn a_fix_that_gcc_cannot_build_declares_nothing() {
    let before = "bare.c: In function 'main':\nbare.c:9:9: error: implicit declaration of function 'sleep_ms' [-Wimplicit-function-declaration]";
    let fatal = "bare.c:1:10: fatal error: no/such.h: No such file or directory\n    1 | #include <no/such.h>\ncompilation terminated.";
    assert!(!fix_declares(before, fatal), "a header that gcc cannot find counts as a fix");
    assert!(fix_declares(before, "bare.c:24:5: error: implicit declaration of function 'gpio_init' [-Wimplicit-function-declaration]"), "gcc read the whole file and sleep_ms is known");
    assert!(fix_declares(before, ""), "a fix after which gcc builds the file");
    assert!(!fix_declares(before, before), "sleep_ms is still named");
    assert!(!fix_declares("", ""), "there was nothing to fix");
}

//! One pass over everything a C student uses, against the real clangd, and again against a
//! recording of it so the same checks run where clangd is not installed.
//!
//! To record again: `QUARTER_LSP_RECORD=/tmp/rec cargo test -p quarter-lsp --test clangd real`, then
//! `tests/data/record.py /tmp/rec > tests/data/clangd.jsonl`.

mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use quarter_lsp::*;
use support::*;

const MAKEFILE: &str = "\
CC = clang
CFLAGS = -Wall -Wextra -Wstrict-prototypes -pedantic -std=c17 -DLIMIT=10
INCLUDES = -Iinclude
list: main.o list.o
\t$(CC) -o $@ $^
%.o: %.c
\t$(CC) $(CFLAGS) $(INCLUDES) -c $<
";
const LIST_H: &str = "\
#pragma once

typedef struct Node {
    int value;
    struct Node *next;
} Node;

// Puts a value at the front.
Node *list_push(Node *head, int value);
int list_len(const Node *head);
";
const LIST_C: &str = "\
#include \"list.h\"

#include <stdlib.h>

Node *list_push(Node *head, int value) {
    Node *node = malloc(sizeof *node);
    node->value = value;
    node->next = head;
    return node;
}

int list_len(const Node *head) {
    int count = 0;
    for (; head; head = head->next) {
        count += 1;
    }
    return count;
}
";
const MAIN_C: &str = "\
#include \"list.h\"

#include <stdio.h>

int main(void) {
    Node *head = list_push(NULL, LIMIT);
    int unused = 1;
    printf(\"%d\\n\", list_len(hed));
    return 0;
}
";

fn project() -> Folder {
    project_in(&std::env::temp_dir())
}

fn project_in(place: &Path) -> Folder {
    Folder::new_in(place, &[
        ("asgn1/Makefile", MAKEFILE),
        ("asgn1/.clang-format", "BasedOnStyle: LLVM\nIndentWidth: 8\n"),
        ("asgn1/include/list.h", LIST_H),
        ("asgn1/list.c", LIST_C),
        ("asgn1/main.c", MAIN_C),
    ])
}

/// Everything below goes through here, real or recorded.
fn whole_tour(folder: Folder, spec: ServerSpec, options: StartOptions) {
    let before = folder.listing();
    let main = folder.0.join("asgn1").join("main.c");
    let header = folder.0.join("asgn1").join("include").join("list.h");
    let list = folder.0.join("asgn1").join("list.c");
    let (on_event, events) = Events::new();
    let client = Client::start_with(spec, &folder.0, options, on_event).unwrap();
    // Before it is ready, on purpose.
    client.did_open(&main, "c", MAIN_C);
    let early = wait(|done| client.hover(&main, at(MAIN_C, "list_push", 1), done)).unwrap().unwrap();
    assert!(early.markdown.contains("list_push"), "{}", early.markdown);

    let caps = events.ready();
    assert_eq!(caps.server, "clangd");
    assert!(caps.completion && caps.rename && caps.format && caps.incremental);
    assert_eq!(client.encoding(), Encoding::Utf16);

    // An error with its fix. LIMIT comes from the Makefile, or it would be a second error.
    let found = events.diagnostics(&main, 1);
    let [error] = &found[..] else { panic!("{found:#?}") };
    assert_eq!(error.severity, Severity::Error);
    assert!(error.message.contains("undeclared identifier 'hed'"), "{}", error.message);
    assert!(!error.message.contains("fix available"), "{}", error.message);
    assert!(error.fixes_known);
    assert_eq!(error.source.as_deref(), Some("clang"));
    assert_eq!(error.related[0].0, main);
    assert_eq!(error.related[0].1.start, at(MAIN_C, "head", 0));

    let spot = error.range.start;
    let actions = wait(|done| client.code_actions(&main, spot..spot, done)).unwrap();
    let fix = actions.iter().find(|a| a.title.contains("change 'hed' to 'head'")).unwrap_or_else(|| panic!("{actions:#?}"));
    assert_eq!(fix.kind.as_deref(), Some("quickfix"));
    let edit = wait(|done| client.apply(fix, done)).unwrap();
    assert_eq!(edit.files[0].path, main);
    let mut text = apply_edits(MAIN_C, &edit.files[0].edits, Encoding::Utf16).unwrap();
    assert!(text.contains("list_len(head)"));
    client.did_change(&main, &text);
    let found = events.diagnostics(&main, 2);
    // With the error gone clang gets to the warnings. Only the Makefile's -Wall turns this one on.
    let [warning] = &found[..] else { panic!("{found:#?}") };
    assert_eq!((warning.severity, warning.code.as_deref()), (Severity::Warning, Some("-Wunused-variable")));
    assert_eq!(warning.range, at(&text, "unused", 0)..at(&text, "unused", 6));

    // Hover, signature, outline, uses, hints, colours.
    let hover = wait(|done| client.hover(&main, at(&text, "list_push", 2), done)).unwrap().unwrap();
    assert!(hover.markdown.contains("Node *list_push(Node *head, int value)"), "{}", hover.markdown);
    assert_eq!(hover.range, Some(at(&text, "list_push", 0)..at(&text, "list_push", 9)));
    assert_eq!(wait(|done| client.hover(&main, LspPos::new(1, 0), done)).unwrap(), None);
    let help = wait(|done| client.signature_help(&main, at(&text, "LIMIT", 0), done)).unwrap().unwrap();
    let signature = &help.signatures[help.active];
    let parameter = &signature.parameters[signature.active_parameter.unwrap()];
    assert_eq!(&signature.label[parameter.label.clone()], "int value");
    let outline = wait(|done| client.document_symbols(&main, done)).unwrap();
    assert_eq!((outline[0].name.as_str(), outline[0].kind), ("main", SymbolKind::Function));
    let uses = wait(|done| client.document_highlight(&main, at(&text, "head", 0), done)).unwrap();
    assert_eq!(uses.len(), 2);
    assert_eq!(uses[1].kind, HighlightKind::Read);
    let all = LspPos::new(0, 0)..pos_at(&text, text.len(), Encoding::Utf16);
    let hints = wait(|done| client.inlay_hints(&main, all, done)).unwrap();
    assert!(hints.iter().any(|h| h.kind == InlayKind::Parameter && h.label.starts_with("value")), "{hints:#?}");
    let tokens = wait(|done| client.semantic_tokens(&main, done)).unwrap();
    let called = tokens.iter().find(|t| t.range.start == at(&text, "list_push", 0)).unwrap();
    assert_eq!((&*called.kind, called.range.end.character - called.range.start.character), ("function", 9));
    assert!(tokens.iter().any(|t| &*t.kind == "macro" && t.range.start == at(&text, "LIMIT", 0)));

    // list.c was never opened. clangd knows it because we told it about every source file.
    let end = Instant::now() + LIMIT;
    let place = loop {
        let places = wait(|done| client.definition(&main, at(&text, "list_push", 1), done)).unwrap();
        if places[0].path == list {
            break places[0].clone();
        }
        assert_eq!(places[0].path, header);
        assert!(Instant::now() < end, "list.c was never indexed");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(place.range, at(LIST_C, "list_push", 0)..at(LIST_C, "list_push", 9));
    // The comment above the declaration comes from the index too.
    let hover = wait(|done| client.hover(&main, at(&text, "list_push", 1), done)).unwrap().unwrap();
    assert!(hover.markdown.contains("Puts a value at the front."), "{}", hover.markdown);
    let declared = wait(|done| client.declaration(&main, at(&text, "list_push", 1), done)).unwrap();
    assert_eq!(declared[0].path, header);
    let typed = wait(|done| client.type_definition(&main, at(&text, "head", 0), done)).unwrap();
    assert_eq!(typed[0].path, header);
    let uses = wait(|done| client.references(&main, at(&text, "list_push", 1), true, done)).unwrap();
    assert_eq!(uses.len(), 3, "{uses:#?}");
    let named = wait(|done| client.workspace_symbols("list_len", done)).unwrap();
    assert_eq!(named[0].name, "list_len");

    // A rename reaches all three files.
    let name = wait(|done| client.prepare_rename(&main, at(&text, "list_push", 1), done)).unwrap();
    assert_eq!(name, Some(at(&text, "list_push", 0)..at(&text, "list_push", 9)));
    let edit = wait(|done| client.rename(&main, at(&text, "list_push", 1), "list_add", done)).unwrap();
    let mut files: Vec<_> = edit.files.iter().map(|f| f.path.clone()).collect();
    files.sort();
    assert_eq!(files, [header.clone(), list.clone(), main.clone()]);
    for file in &edit.files {
        let old = if file.path == main { text.clone() } else { std::fs::read_to_string(&file.path).unwrap() };
        let new = apply_edits(&old, &file.edits, Encoding::Utf16).unwrap();
        assert_eq!(new, old.replace("list_push", "list_add"));
    }
    let refused = wait(|done| client.rename(&main, at(&text, "list_push", 1), "int", done)).unwrap_err();
    assert!(refused.contains("keyword"), "{refused}");

    // Members, and the `.` that should have been `->`.
    let line = "    printf(";
    for (typed, trigger) in [("head->", '>'), ("head.", '.')] {
        let with = text.replacen(line, &format!("    {typed}\n{line}"), 1);
        client.did_change(&main, &with);
        let cursor = at(&with, &format!("    {typed}\n"), 4 + typed.len());
        let list = wait(|done| client.completion(&main, cursor, Trigger::Character(trigger), done)).unwrap();
        let value = list.iter().find(|c| c.label == "value").unwrap_or_else(|| panic!("{typed}: {list:#?}"));
        assert_eq!((value.kind, value.detail.as_deref()), (CompletionKind::Field, Some("int")));
        let edit = TextEdit { range: value.replace.clone().unwrap(), text: value.insert.text().into() };
        let new = apply_edits(&with, &[edit], Encoding::Utf16).unwrap();
        assert!(new.contains("    head->value\n"), "{new}");
        client.did_change(&main, &text);
    }
    // A call has places to fill in, and a missing header comes along.
    let with = text.replacen(line, &format!("    list_pu\n    isalph\n{line}"), 1);
    client.did_change(&main, &with);
    let cursor = at(&with, "list_pu\n", 7);
    let list = wait(|done| client.completion(&main, cursor, Trigger::Invoked, done)).unwrap();
    let push = list.iter().find(|c| c.filter == "list_push").unwrap();
    let Insert::Snippet(snippet) = &push.insert else { panic!("{push:#?}") };
    assert_eq!(snippet.text, "list_push(Node *head, int value)");
    assert_eq!(&snippet.text[snippet.stops[1].ranges[0].clone()], "int value");
    let cursor = at(&with, "isalph\n", 6);
    let list = wait(|done| client.completion(&main, cursor, Trigger::Invoked, done)).unwrap();
    let isalpha = list.iter().find(|c| c.filter == "isalpha").unwrap_or_else(|| panic!("{list:#?}"));
    assert!(isalpha.extra_edits.iter().any(|e| e.text.contains("<ctype.h>")), "{isalpha:#?}");
    let full = wait(|done| client.resolve(isalpha, done));
    // clangd sends everything at once and has no resolve.
    assert!(full.is_err_and(|why| why.contains("cannot do this")));

    // Format with the folder's own .clang-format, which asks for 8 spaces.
    let messy = "int   main( void ){\nint a=1 ;return a ;}\n";
    client.did_change(&main, messy);
    let edits = wait(|done| client.format(&main, FormatOptions::default(), done)).unwrap();
    text = apply_edits(messy, &edits, Encoding::Utf16).unwrap();
    assert_eq!(text, "int main(void) {\n        int a = 1;\n        return a;\n}\n");

    // Columns after an emoji (two units) and an accent (one unit).
    let wide = "int main(void) {\n    char *s = \"\u{1f600}\u{e9}\"; s[0]++; return lost;\n}\n";
    client.did_change(&main, wide);
    let found = events.until("the unicode error", |event| match event {
        LspEvent::Diagnostics { items, .. } => items.into_iter().find(|d| d.message.contains("lost")),
        _ => None,
    });
    assert_eq!(found.range, at(wide, "lost", 0)..at(wide, "lost", 4));
    assert_eq!(found.range.start, LspPos::new(1, 36));
    let uses = wait(|done| client.document_highlight(&main, at(wide, "s[0]", 0), done)).unwrap();
    assert_eq!(uses[1].range, at(wide, "s[0]", 0)..at(wide, "s[0]", 1));

    // A refactoring that clangd does through a command and a request back to us.
    let sum = "int f(int a) {\n    return a * 2 + 1;\n}\n";
    client.did_change(&main, sum);
    let selection = at(sum, "a * 2", 0)..at(sum, "a * 2", 5);
    let actions = wait(|done| client.code_actions(&main, selection, done)).unwrap();
    let extract = actions.iter().find(|a| a.title.contains("xtract")).unwrap_or_else(|| panic!("{actions:#?}"));
    assert_eq!(extract.edit, None);
    let edit = wait(|done| client.apply(extract, done)).unwrap();
    let new = apply_edits(sum, &edit.files[0].edits, Encoding::Utf16).unwrap();
    assert!(new.contains("= a * 2;"), "{new}");

    // A header is C here, and gets the course's flags. clangd alone takes it for Objective-C++.
    let c_only = format!("{LIST_H}static int *grow(void *from) {{ int *class = from; return class; }}\n");
    client.did_open(&header, "c", &c_only);
    let found = events.diagnostics(&header, 1);
    assert!(found.iter().all(|d| d.severity != Severity::Error), "{found:#?}");

    client.did_close(&header);
    client.did_close(&main);
    let start = Instant::now();
    drop(client);
    assert!(start.elapsed() < Duration::from_millis(1500), "{:?}", start.elapsed());
    assert_eq!(folder.listing(), before, "something was written into the project");
}

#[test]
fn real() {
    let mut spec = servers_for("c").remove(0);
    let Some(program) = find(&spec) else {
        println!("skipped: clangd is not installed. {}", spec.install_hint);
        return;
    };
    let mut options = StartOptions::default();
    if let Ok(to) = std::env::var("QUARTER_LSP_RECORD") {
        let pipe = format!("tee '{to}.in' | '{}' \"$@\" | tee '{to}.out'", program.display());
        options.program = Some("/bin/sh".into());
        spec.args.splice(0..0, ["-c".into(), pipe, "sh".into()]);
    }
    whole_tour(project(), spec, options);
}

/// The same through a link, as every folder in `/var` and `/tmp` is on a Mac. One file keeps one name.
#[cfg(unix)]
#[test]
fn real_behind_a_link() {
    let spec = servers_for("c").remove(0);
    if find(&spec).is_none() {
        println!("skipped: clangd is not installed. {}", spec.install_hint);
        return;
    }
    let place = Folder::new(&[("real/x", "")]);
    let link = place.0.join("link");
    std::os::unix::fs::symlink(place.0.join("real"), &link).unwrap();
    whole_tour(project_in(&link), spec, StartOptions::default());
}

#[test]
fn recorded() {
    let (spec, options) = fake("fake_replay");
    whole_tour(project(), ServerSpec { id: "clangd".into(), ..spec }, options);
}

/// This test program itself, running one of the `fake_` tests below as a server.
fn fake(name: &str) -> (ServerSpec, StartOptions) {
    let args = ["--exact", name, "--ignored", "--nocapture"].map(String::from).to_vec();
    let program = Some(std::env::current_exe().unwrap());
    (ServerSpec { id: name.into(), args, ..Default::default() }, StartOptions { program, ..Default::default() })
}

/// Answers from the recording. A question it does not have gets an error, which fails the tour.
#[test]
#[ignore = "a server for the test above, not a test"]
fn fake_replay() {
    use serde_json::{Value, json};
    use std::io::{BufReader, Write};

    let lines = include_str!("data/clangd.jsonl").lines();
    let recording: Vec<Value> = lines.map(|line| serde_json::from_str(line).unwrap()).collect();
    let mut from = BufReader::new(std::io::stdin());
    let mut root = String::new();
    let say = |message: Value, root: &str| {
        let body = message.to_string().replace("file://ROOT", root);
        print!("Content-Length: {}\r\n\r\n{body}", body.len());
        std::io::stdout().flush().unwrap();
    };
    let diagnose = |uri: &Value, version: &Value, root: &str| {
        let wanted = |r: &&Value| r["diagnostics"]["uri"] == *uri && r["diagnostics"]["version"] == *version;
        for found in recording.iter().filter(wanted) {
            say(json!({"method": "textDocument/publishDiagnostics", "params": found["diagnostics"]}), root);
        }
    };
    while let Some(body) = read_frame(&mut from) {
        let message: Value = serde_json::from_str(&body).unwrap();
        if message["method"] == "initialize" {
            root = message["params"]["rootUri"].as_str().unwrap().to_string();
        }
        let message: Value = serde_json::from_str(&body.replace(&root, "file://ROOT")).unwrap();
        let document = &message["params"]["textDocument"];
        match message["method"].as_str() {
            Some("textDocument/didOpen" | "textDocument/didChange") => {
                diagnose(&document["uri"], &document["version"], &root);
            }
            Some("exit") => return,
            Some(method) if !message["id"].is_null() => {
                let same = |r: &&Value| r["method"] == method && (method == "initialize" || r["params"] == message["params"]);
                // The last one: an early answer can be from before the index was done.
                let reply = match recording.iter().rfind(same) {
                    Some(found) => {
                        for edit in found["applied"].as_array().into_iter().flatten() {
                            say(json!({"id": "edit", "method": "workspace/applyEdit", "params": edit}), &root);
                        }
                        let mut reply = found["answer"].clone();
                        reply["id"] = message["id"].clone();
                        reply
                    }
                    None => json!({"id": message["id"], "error": {"code": 1, "message": format!("not recorded: {message}")}}),
                };
                say(reply, &root);
            }
            _ => {}
        }
    }
}

/// Starts, complains and ends, like a server that is installed wrong.
#[test]
#[ignore = "a server for the test below, not a test"]
fn fake_crash() {
    eprintln!("\nerror: no such component\n");
    std::process::exit(3);
}

/// Takes everything and never says a word.
#[test]
#[ignore = "a server for the test below, not a test"]
fn fake_silent() {
    let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
    std::thread::sleep(Duration::from_secs(60));
}

#[test]
fn a_server_that_cannot_start_is_given_up() {
    let folder = project();
    let (on_event, events) = Events::new();
    let missing = ServerSpec { id: "x".into(), program: "no-such-server".into(), install_hint: "Get x.".into(), ..Default::default() };
    assert_eq!(Client::start(missing, &folder.0, |_| ()).err().unwrap(), "x is not installed. Get x.");
    let (spec, options) = fake("fake_crash");
    assert!(Client::start_with(spec.clone(), &folder.0.join("nowhere"), options.clone(), |_| ()).is_err());

    let client = Client::start_with(spec, &folder.0, options, on_event).unwrap();
    let hover = wait(|done| client.hover(&folder.0.join("a.c"), LspPos::new(0, 0), done));
    assert!(hover.unwrap_err().contains("no such component"));
    let mut notices = 0;
    let why = events.until("Exited", |event| match event {
        LspEvent::Exited(why) => Some(why),
        _ => {
            notices += 1;
            None
        }
    });
    assert_eq!(notices, 3);
    assert!(why.contains("no such component") && why.contains("4 times"), "{why}");
}

/// Runs, and refuses: TypeScript's server does this beside a TypeScript it cannot use.
#[test]
#[ignore = "a server for the test below, not a test"]
fn fake_refusal() {
    use std::io::Write;
    let mut from = std::io::stdin().lock();
    while read_frame(&mut from).is_some() {
        let no = r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32603,"message":"No TypeScript here."}}"#;
        print!("Content-Length: {}\r\n\r\n{no}", no.len());
        std::io::stdout().flush().unwrap();
    }
}

#[test]
fn a_server_that_refuses_is_not_asked_again() {
    let folder = project();
    let (on_event, events) = Events::new();
    let (spec, options) = fake("fake_refusal");
    let _client = Client::start_with(spec, &folder.0, options, on_event).unwrap();
    let mut tries = 0;
    let why = events.until("Exited", |event| match event {
        LspEvent::Exited(why) => Some(why),
        LspEvent::Ready(_) => panic!("it refused"),
        _ => {
            tries += 1;
            None
        }
    });
    assert_eq!((tries, why.as_str()), (0, "fake_refusal could not start. No TypeScript here."));
}

#[test]
fn a_silent_server_blocks_nobody() {
    let folder = project();
    let (spec, options) = fake("fake_silent");
    let options = StartOptions { request_limit: Duration::from_millis(200), ..options };
    let client = Client::start_with(spec, &folder.0, options, |_| ()).unwrap();
    let main = folder.0.join("main.c");
    client.did_open(&main, "c", MAIN_C);
    let why = wait(|done| client.hover(&main, LspPos::new(0, 0), done)).unwrap_err();
    assert!(why.contains("did not answer"), "{why}");
    assert_eq!(client.capabilities(), None);
    let start = Instant::now();
    drop(client);
    assert!(start.elapsed() < Duration::from_millis(900), "{:?}", start.elapsed());
}

/// A cancelled callback never runs, and a callback may drop the client it came from.
#[test]
fn cancel_and_drop_from_a_callback() {
    use std::sync::{Arc, Mutex, mpsc::channel};
    let folder = project();
    let (spec, options) = fake("fake_replay");
    let client = Client::start_with(spec, &folder.0, options, |_| ()).unwrap();
    let main = folder.0.join("asgn1").join("main.c");
    client.did_open(&main, "c", MAIN_C);
    let (send, receive) = channel();
    let cancelled = send.clone();
    let id = client.hover(&main, LspPos::new(0, 0), move |_| cancelled.send("cancelled").unwrap());
    client.cancel(id);
    client.cancel(id);
    client.cancel(12345);
    let shared = Arc::new(Mutex::new(Some(client)));
    let own = shared.clone();
    let guard = shared.lock().unwrap();
    guard.as_ref().unwrap().hover(&main, LspPos::new(0, 0), move |_| {
        let client = own.lock().unwrap().take();
        drop(client);
        send.send("dropped").unwrap();
    });
    drop(guard);
    assert_eq!(receive.recv_timeout(LIMIT), Ok("dropped"));
    assert!(receive.recv_timeout(LIMIT).is_err());
}

/// The course builds with -Werror, and some Makefiles name gcc and warnings only gcc has.
#[test]
fn real_werror_and_gcc_only_flags() {
    let folder = project();
    std::fs::write(folder.0.join("asgn1").join("Makefile"), "CC = gcc\nCFLAGS = -Wall -Werror -Wlogical-op\n").unwrap();
    let Some((client, events, main)) = real_client(&folder.0, StartOptions::default()) else { return };
    client.did_open(&main, "c", "int main(void) { int unused = 1; return 0; }\n");
    let found = events.diagnostics(&main, 1);
    let [only] = &found[..] else { panic!("{found:#?}") };
    // An error, because `make` stops on it.
    assert_eq!((only.severity, only.code.as_deref()), (Severity::Error, Some("-Wunused-variable")));
}

/// Says that it is indexing, at 40 %, as clangd does with its token, and ends that when a file is opened.
#[test]
#[ignore = "a server for the test below, not a test"]
fn fake_indexing() {
    use serde_json::{Value, json};
    use std::io::{BufReader, Write};
    let mut from = BufReader::new(std::io::stdin());
    let say = |message: Value| {
        let body = message.to_string();
        print!("Content-Length: {}\r\n\r\n{body}", body.len());
        std::io::stdout().flush().unwrap();
    };
    let progress = |value: Value| json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "backgroundIndexProgress", "value": value}});
    while let Some(body) = read_frame(&mut from) {
        let message: Value = serde_json::from_str(&body).unwrap();
        match message["method"].as_str() {
            Some("initialize") => say(json!({"jsonrpc": "2.0", "id": message["id"], "result": {"capabilities": {}}})),
            Some("initialized") => {
                say(json!({"jsonrpc": "2.0", "id": "p", "method": "window/workDoneProgress/create", "params": {"token": "backgroundIndexProgress"}}));
                say(progress(json!({"kind": "begin", "title": "indexing", "percentage": 0})));
                say(progress(json!({"kind": "report", "percentage": 40})));
            }
            Some("textDocument/didOpen") => say(progress(json!({"kind": "end"}))),
            Some("shutdown") => say(json!({"jsonrpc": "2.0", "id": message["id"], "result": null})),
            Some("exit") => return,
            _ => {}
        }
    }
}

/// While the server says that it reads the whole project, `indexing` says so, with how far it is; after that, nothing. A rename
/// asked in that time would miss the files it has not read yet.
#[test]
fn indexing_is_known_while_it_lasts() {
    let folder = project();
    let (on_event, events) = Events::new();
    let (spec, options) = fake("fake_indexing");
    let client = Client::start_with(spec, &folder.0, options, on_event).unwrap();
    events.until("40 %", |e| matches!(e, LspEvent::Progress { percent: Some(40), .. }).then_some(()));
    assert_eq!(client.indexing().as_deref(), Some("indexing 40%"));
    client.did_open(&folder.0.join("asgn1").join("main.c"), "c", MAIN_C);
    events.until("the end of indexing", |e| matches!(e, LspEvent::Progress { done: true, .. }).then_some(()));
    assert_eq!(client.indexing(), None);
}

/// Says "Indexing" at 40 %, as rust-analyzer does while it fills its caches, with its own token.
#[test]
#[ignore = "a server for the test below, not a test"]
fn fake_other_indexing() {
    use serde_json::{Value, json};
    use std::io::{BufReader, Write};
    let mut from = BufReader::new(std::io::stdin());
    let say = |message: Value| {
        let body = message.to_string();
        print!("Content-Length: {}\r\n\r\n{body}", body.len());
        std::io::stdout().flush().unwrap();
    };
    let progress = |value: Value| json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "rustAnalyzer/Indexing", "value": value}});
    while let Some(body) = read_frame(&mut from) {
        let message: Value = serde_json::from_str(&body).unwrap();
        match message["method"].as_str() {
            Some("initialize") => say(json!({"jsonrpc": "2.0", "id": message["id"], "result": {"capabilities": {}}})),
            Some("initialized") => {
                say(json!({"jsonrpc": "2.0", "id": "p", "method": "window/workDoneProgress/create", "params": {"token": "rustAnalyzer/Indexing"}}));
                say(progress(json!({"kind": "begin", "title": "Indexing", "percentage": 0})));
                say(progress(json!({"kind": "report", "percentage": 40})));
            }
            Some("shutdown") => say(json!({"jsonrpc": "2.0", "id": message["id"], "result": null})),
            Some("exit") => return,
            _ => {}
        }
    }
}

/// rust-analyzer also says "Indexing", but it works a rename out when asked, from all the files, so its indexing holds no
/// rename back. Only clangd's index of the project, which its rename across files rests on, does.
#[test]
fn another_servers_indexing_does_not_hold_a_rename() {
    let folder = project();
    let (on_event, events) = Events::new();
    let (spec, options) = fake("fake_other_indexing");
    let client = Client::start_with(spec, &folder.0, options, on_event).unwrap();
    events.until("40 %", |e| matches!(e, LspEvent::Progress { percent: Some(40), .. }).then_some(()));
    assert_eq!(client.indexing(), None);
}

/// clangd started before the project had a database, so it was given no compiler to ask. When a database comes, as after
/// `cmake -B build`, the next file opened starts clangd again with the compiler the database names. That is no crash, and
/// nothing is said about one.
#[cfg(unix)]
#[test]
fn a_database_made_later_starts_clangd_again_with_its_compiler() {
    use std::os::unix::fs::PermissionsExt;
    let folder = project();
    let tools = Folder::new(&[("bin/arm-none-eabi-gcc", "#!/bin/sh\nexit 0\n")]);
    let gcc = tools.0.join("bin").join("arm-none-eabi-gcc");
    std::fs::set_permissions(&gcc, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (mut spec, options) = fake("fake_replay");
    // After `--` the test runner takes clangd's --query-driver as one more name of a test, and not as a flag it does not know.
    spec.args.push("--".into());
    let (on_event, events) = Events::new();
    let client = Client::start_with(ServerSpec { id: "clangd".into(), ..spec }, &folder.0, options, on_event).unwrap();
    events.ready();
    let asks = |c: &Client| c.args().iter().any(|a| a.starts_with("--query-driver"));
    assert!(!asks(&client), "{:?}", client.args());
    let first = client.pid();
    let main = folder.0.join("asgn1").join("main.c");
    let database = serde_json::json!([{"directory": folder.0.join("build"), "arguments": [&gcc, "-c", &main], "file": &main}]);
    std::fs::create_dir_all(folder.0.join("build")).unwrap();
    std::fs::write(folder.0.join("build").join("compile_commands.json"), database.to_string()).unwrap();
    client.did_open(&main, "c", MAIN_C);
    let want = format!("--query-driver={}", gcc.display());
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end && !(client.args().contains(&want) && client.pid().is_some_and(|p| Some(p) != first)) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(client.args().last(), Some(&want), "pid {first:?}, then {:?}", client.pid());
    assert_ne!(client.pid(), first, "clangd was not started again");
    let mut said = Vec::new();
    events.until("Ready again", |e| match e {
        LspEvent::Ready(_) => Some(()),
        LspEvent::Message { text, .. } => {
            said.push(text);
            None
        }
        _ => None,
    });
    assert!(said.iter().all(|t| !t.contains("stopped")), "{said:?}");
}

/// A CMake project with the presets Debug and Release: clangd is told the build folder of the chosen one. A different choice, and
/// the first build of a preset, start it again with that folder. The same choice again does not.
#[test]
fn the_folder_of_the_chosen_preset_is_given_to_clangd() {
    let folder = project();
    let (debug, release) = (folder.0.join("build").join("Debug"), folder.0.join("build").join("Release"));
    std::fs::create_dir_all(&debug).unwrap();
    std::fs::create_dir_all(&release).unwrap();
    std::fs::write(debug.join("compile_commands.json"), "[]").unwrap();
    let (mut spec, options) = fake("fake_replay");
    // After `--` the test runner takes clangd's own flags as names of tests.
    spec.args.push("--".into());
    let (on_event, events) = Events::new();
    let options = StartOptions { database: Some(debug), ..options };
    let client = Client::start_with(ServerSpec { id: "clangd".into(), ..spec }, &folder.0, options, on_event).unwrap();
    events.ready();
    // The folder of the tests may be behind a link, and then clangd hears the real name: only the end is compared.
    let told = |c: &Client, end: &str| c.args().iter().any(|a| a.starts_with("--compile-commands-dir=") && a.replace('\\', "/").ends_with(end));
    assert!(told(&client, "/build/Debug"), "{:?}", client.args());
    let first = client.pid();
    // Release has no database yet: clangd goes back to looking by itself, and gets the folder when the build has made one.
    client.use_database(Some(release.clone()));
    let wait_until = |what: &str, ok: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        while !ok() {
            assert!(Instant::now() < end, "{what}: {:?}", client.args());
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    wait_until("no folder", &|| !told(&client, "/build/Debug"));
    std::fs::write(release.join("compile_commands.json"), "[]").unwrap();
    client.use_database(Some(release.clone()));
    wait_until("the folder of Release", &|| told(&client, "/build/Release") && client.pid().is_some_and(|p| Some(p) != first));
    // The process from before the last choice may still be on its way out.
    std::thread::sleep(Duration::from_millis(1500));
    let second = client.pid();
    assert!(second.is_some(), "clangd does not run");
    client.use_database(Some(release));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(client.pid(), second, "the same choice started clangd again");
}

fn read_frame(from: &mut impl std::io::BufRead) -> Option<String> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        if from.read_line(&mut line).ok()? == 0 {
            return None;
        }
        match line.trim() {
            "" => break,
            line => length = line.strip_prefix("Content-Length: ")?.parse().ok()?,
        }
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body).ok()?;
    String::from_utf8(body).ok()
}

/// Only the programs that run. Used by the tests about crashes.
fn real_client(folder: &Path, options: StartOptions) -> Option<(Client, Events, PathBuf)> {
    let spec = servers_for("c").remove(0);
    if find(&spec).is_none() {
        println!("skipped: clangd is not installed. {}", spec.install_hint);
        return None;
    }
    let (on_event, events) = Events::new();
    let client = Client::start_with(spec, folder, options, on_event).unwrap();
    Some((client, events, folder.join("asgn1").join("main.c")))
}

#[test]
fn real_utf8_columns() {
    let folder = project();
    let options = StartOptions { utf8: true, ..Default::default() };
    let Some((client, events, main)) = real_client(&folder.0, options) else { return };
    assert_eq!(events.ready().encoding, Encoding::Utf8);
    let text = "int main(void) { char *s = \"\u{1f600}\"; return s[0] + lost; }\n";
    client.did_open(&main, "c", text);
    let found = events.diagnostics(&main, 1);
    let start = text.find("lost").unwrap();
    assert_eq!(offset_at(text, found[0].range.start, client.encoding()), start);
    assert_eq!(found[0].range.start.character as usize, start);
}

/// Several edits at once, sent as edits: if clangd's copy went wrong, so would its answer.
#[test]
fn real_edits_in_one_go() {
    let folder = project();
    let Some((client, events, main)) = real_client(&folder.0, StartOptions::default()) else { return };
    events.ready();
    let text = "int a;\r\nint \u{e9}b;\r\nint c;\r\n";
    client.did_open(&main, "c", text);
    let put = |start: (u32, u32), end: (u32, u32), new: &str| TextEdit {
        range: LspPos::new(start.0, start.1)..LspPos::new(end.0, end.1),
        text: new.into(),
    };
    let edits = [put((0, 4), (0, 5), "first"), put((1, 4), (1, 6), "second"), put((2, 4), (2, 5), "third"), put((2, 5), (2, 5), " = 3")];
    client.did_change_edits(&main, &edits).unwrap();
    client.did_change(&main, "int first;\r\nint second;\r\nint third = 4;\r\nint last;\r\n");
    let names = wait(|done| client.document_symbols(&main, done)).unwrap();
    let names: Vec<_> = names.iter().map(|s| (s.name.as_str(), s.selection.start)).collect();
    let place = LspPos::new;
    assert_eq!(names, [("first", place(0, 4)), ("second", place(1, 4)), ("third", place(2, 4)), ("last", place(3, 4))]);
    let clash = [put((0, 0), (0, 3), ""), put((0, 1), (0, 4), "")];
    assert!(client.did_change_edits(&main, &clash).is_err());
}

/// New flags in the Makefile reach clangd when it is saved.
#[test]
fn real_makefile_change() {
    let folder = project();
    let Some((client, events, main)) = real_client(&folder.0, StartOptions::default()) else { return };
    client.did_open(&main, "c", "int main(void) { return NEW_FLAG; }\n");
    assert_eq!(events.diagnostics(&main, 1)[0].severity, Severity::Error);
    let makefile = folder.0.join("asgn1").join("Makefile");
    std::fs::write(&makefile, MAKEFILE.replace("-DLIMIT=10", "-DNEW_FLAG=0")).unwrap();
    client.did_save(&makefile);
    events.until("no more error", |event| match event {
        LspEvent::Diagnostics { items, .. } if items.is_empty() => Some(()),
        _ => None,
    });
}

#[cfg(unix)]
mod hard_times {
    use super::*;

    fn signal(client: &Client, name: &str) {
        let pid = client.pid().unwrap().to_string();
        assert!(std::process::Command::new("kill").args([name, &pid]).status().unwrap().success());
    }

    fn alive(pid: u32) -> bool {
        std::process::Command::new("kill").args(["-0", &pid.to_string()]).stderr(std::process::Stdio::null()).status().unwrap().success()
    }

    #[test]
    fn real_kill_and_restart() {
        let folder = project();
        let Some((client, events, main)) = real_client(&folder.0, StartOptions::default()) else { return };
        client.did_open(&main, "c", MAIN_C);
        events.ready();
        for round in 1..=3 {
            assert!(events.diagnostics(&main, round).iter().any(|d| d.severity == Severity::Error));
            signal(&client, "-KILL");
            let text = events.until("the notice", |event| match event {
                LspEvent::Message { level: MessageLevel::Warning, text } => Some(text),
                _ => None,
            });
            assert!(text.contains(&format!("({round} of 3)")) && text.contains("SIGKILL"), "{text}");
            // Typed while the server is away. The next one gets this text.
            client.did_change(&main, &format!("{MAIN_C}// {round}\n"));
            let hover = wait(|done| client.hover(&main, at(MAIN_C, "list_push", 1), done)).unwrap();
            assert!(hover.is_some());
            events.ready();
        }
        signal(&client, "-KILL");
        let why = events.until("Exited", |event| match event {
            LspEvent::Exited(why) => Some(why),
            _ => None,
        });
        assert!(why.contains("4 times"), "{why}");
        assert_eq!(client.pid(), None);
        assert!(wait(|done| client.hover(&main, LspPos::new(0, 0), done)).unwrap_err().contains("not running"));
        client.did_change(&main, "");
    }

    #[test]
    fn real_hang() {
        let folder = project();
        let options = StartOptions { request_limit: Duration::from_millis(400), ..Default::default() };
        let Some((client, events, main)) = real_client(&folder.0, options) else { return };
        events.ready();
        client.did_open(&main, "c", MAIN_C);
        events.diagnostics(&main, 1);
        let pid = client.pid().unwrap();
        signal(&client, "-STOP");
        // Far more than a pipe holds, so a write on this thread would block for ever.
        let big = format!("/* {} */\n{MAIN_C}", "x".repeat(4 << 20));
        let start = Instant::now();
        client.did_change(&main, &big);
        client.did_change(&main, MAIN_C);
        assert!(start.elapsed() < Duration::from_millis(300), "{:?}", start.elapsed());
        for _ in 0..3 {
            let why = wait(|done| client.hover(&main, LspPos::new(5, 10), done)).unwrap_err();
            assert!(why.contains("did not answer"), "{why}");
        }
        // Silent for three requests in a row: ended and started again.
        events.ready();
        assert!(!alive(pid));
    }

    #[test]
    fn real_drop_ends_it() {
        for hang in [false, true] {
            let folder = project();
            let Some((client, events, main)) = real_client(&folder.0, StartOptions::default()) else { return };
            client.did_open(&main, "c", MAIN_C);
            events.ready();
            let pid = client.pid().unwrap();
            if hang {
                signal(&client, "-STOP");
            }
            let start = Instant::now();
            drop(client);
            println!("hang: {hang}, drop took {:?}", start.elapsed());
            assert!(!alive(pid));
            assert!(start.elapsed() < Duration::from_millis(2500));
        }
    }
}

/// Windows with WSL, which is how a C course student on Windows works.
#[cfg(windows)]
mod wsl {
    use super::*;

    fn linux(script: &str) -> String {
        let out = std::process::Command::new("wsl.exe").args(["--exec", "/bin/sh", "-c", script]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A folder inside the default distribution, and its clangd.
    fn inside() -> Option<(PathBuf, PathBuf)> {
        let name = linux("echo $WSL_DISTRO_NAME");
        let place = PathBuf::from(format!(r"\\wsl.localhost\{name}\tmp"));
        let found = find_for(&servers_for("c")[0], &place);
        if found.is_none() {
            println!("skipped: no WSL with clangd");
        }
        Some((place, found?))
    }

    #[test]
    fn real_project_in_wsl() {
        let Some((place, program)) = inside() else { return };
        // Both spellings of the share are the same folder, and paths must come back as they went in.
        for place in [place.clone(), PathBuf::from(place.to_string_lossy().replace("wsl.localhost", "wsl$"))] {
            println!("{} with {}", place.display(), program.display());
            whole_tour(project_in(&place), servers_for("c").remove(0), StartOptions::default());
        }
    }

    #[test]
    fn real_project_on_c_with_clangd_in_wsl() {
        let Some((_, program)) = inside() else { return };
        let options = StartOptions { program: Some(program), ..Default::default() };
        whole_tour(project(), servers_for("c").remove(0), options);
    }

    #[test]
    fn real_drop_ends_it_in_linux_too() {
        let Some((place, _)) = inside() else { return };
        for hang in [false, true] {
            let folder = project_in(&place);
            let name = folder.0.file_name().unwrap().to_string_lossy().into_owned();
            let pids = format!("for p in /proc/[0-9]*; do [ \"$(readlink $p/cwd)\" = '/tmp/{name}' ] && echo ${{p#/proc/}}; done");
            let (client, events, _) = real_client(&folder.0, StartOptions::default()).unwrap();
            events.ready();
            assert_ne!(linux(&pids), "");
            if hang {
                linux(&format!("kill -STOP $({pids})"));
            }
            let start = Instant::now();
            drop(client);
            println!("hang: {hang}, drop took {:?}", start.elapsed());
            assert!(start.elapsed() < Duration::from_millis(2500));
            // The kill inside Linux is on its way but is not waited for.
            let end = Instant::now() + Duration::from_secs(10);
            while !linux(&pids).is_empty() {
                assert!(Instant::now() < end, "still there: {}", linux(&pids));
            }
        }
    }
}

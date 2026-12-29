//! A real Python server on made-up projects: the packages of the project's own environment are found, also when the
//! environment is one of Windows and the server runs in Linux, and the checks are as strict as the project says.

mod support;

use quarter_lsp::*;
use support::*;

/// `extra` has types in one function and none in the other. `n` is the one real mistake.
const MAIN: &str = "import extra\nimport beside\n\nx = extra.plain(1)\ny = extra.loose(1)\nn: int = \"no\"\nz = beside.b\n";
const EXTRA: &str = "def plain(a: int) -> int:\n    return a\n\ndef loose(a):\n    return [a, unknown_thing(a)]\n\ndef unknown_thing(a):\n    return a.b.c\n";

/// The problems that the server names in main.py of this project: (line, code, words).
fn problems(files: &[(&str, &str)]) -> Option<Vec<(u32, String)>> {
    let spec = servers_for("python").into_iter().find(|s| find(s).is_some());
    let Some(spec) = spec else {
        println!("skipped: no Python server is installed");
        return None;
    };
    println!("with {}", spec.id);
    let folder = Folder::new(files);
    // A path file of an editable install names a folder beside the project.
    let beside = Folder::new(&[("beside.py", "b = 1\n")]);
    for site in ["Lib/site-packages", "lib/python3.12/site-packages"] {
        let site = folder.0.join(".venv").join(site);
        if site.is_dir() {
            std::fs::write(site.join("beside.pth"), format!("import os\n{}\n", beside.0.display())).unwrap();
        }
    }
    let main = folder.0.join("main.py");
    let (on_event, events) = Events::new();
    let client = Client::start(spec, &folder.0, on_event).unwrap();
    client.did_open(&main, "python", MAIN);
    events.ready();
    let found = events.until("the mistake in line 6", |event| match event {
        LspEvent::Diagnostics { items, .. } if items.iter().any(|d| d.range.start.line == 5) => Some(items),
        _ => None,
    });
    Some(found.into_iter().map(|d| (d.range.start.line + 1, d.message)).collect())
}

const CFG: &str = "home = C:\\Python312\nversion = 3.12.4\n";

#[test]
fn real_an_environment_of_windows_read_by_a_server_in_linux() {
    let files = [("main.py", MAIN), (".venv/pyvenv.cfg", CFG), (".venv/Scripts/python.exe", ""), (".venv/Lib/site-packages/extra/__init__.py", EXTRA)];
    if let Some(p) = problems(&files) {
        assert!(p.iter().all(|(line, _)| *line == 6), "only the real mistake, and both packages found: {p:#?}");
    }
}

#[test]
fn real_a_project_that_asks_for_strict_gets_strict() {
    let files = [("main.py", MAIN), ("pyrightconfig.json", "{ \"typeCheckingMode\": \"strict\" }"), (".venv/pyvenv.cfg", CFG), (".venv/Scripts/python.exe", ""), (".venv/Lib/site-packages/extra/__init__.py", EXTRA)];
    if let Some(p) = problems(&files) {
        assert!(p.iter().any(|(line, _)| *line == 5) && !p.iter().any(|(line, _)| *line < 3), "the untyped function is told, and the packages are found: {p:#?}");
    }
}

#[test]
fn real_without_an_environment_a_missing_package_is_still_said() {
    if let Some(p) = problems(&[("main.py", MAIN)]) {
        assert!(p.iter().any(|(line, m)| *line == 1 && m.contains("extra")), "{p:#?}");
        assert!(!p.iter().any(|(line, _)| *line == 5), "not strict: {p:#?}");
    }
}

/// The same without a real server: a stand-in that asks for its settings as basedpyright and pyright do, and hands back
/// what it was told as the words of a problem.
#[test]
fn a_python_server_is_told_the_environment_and_the_checks_when_it_asks() {
    use serde_json::{Value, json};
    let told = |id: &str, files: &[(&str, &str)], settings: Value| -> (Value, Folder) {
        let folder = Folder::new(files);
        let (on_event, events) = Events::new();
        let args = ["--exact", "fake_asks", "--ignored", "--nocapture"].map(String::from).to_vec();
        let options = StartOptions { program: Some(std::env::current_exe().unwrap()), settings, ..Default::default() };
        let _client = Client::start_with(ServerSpec { id: id.into(), args, ..Default::default() }, &folder.0, options, on_event).unwrap();
        let words = events.until("what it was told", |event| match event {
            LspEvent::Diagnostics { items, .. } => Some(items[0].message.clone()),
            _ => None,
        });
        (serde_json::from_str(&words).unwrap(), folder)
    };
    // The answers stand in the order of the questions, see `fake_asks`: python, basedpyright, python.analysis.
    let windows = [(".venv/pyvenv.cfg", CFG), (".venv/Scripts/python.exe", ""), (".venv/Lib/site-packages/extra/__init__.py", "")];
    let unix = [(".venv/pyvenv.cfg", ""), (".venv/bin/python", ""), (".venv/lib/python3.12/site-packages/extra/__init__.py", "")];
    let (own, other, program, site) = if cfg!(windows) {
        (&windows, &unix, r".venv\Scripts\python.exe", r".venv\lib\python3.12\site-packages")
    } else {
        (&unix, &windows, ".venv/bin/python", ".venv/Lib/site-packages")
    };
    for id in ["basedpyright", "pyright"] {
        let (a, folder) = told(id, own, Value::Null);
        assert!(a[0]["pythonPath"].as_str().is_some_and(|p| p.ends_with(program)), "{a}");
        let standard = json!({ "typeCheckingMode": "standard" });
        assert_eq!((&a[0]["analysis"], &a[1]["analysis"], &a[2]), (&standard, &standard, &standard));
        drop(folder);
        let (a, _folder) = told(id, other, Value::Null);
        assert!(a[0]["pythonPath"].is_null(), "a program of the other system is not named");
        assert!(a[2]["extraPaths"][0].as_str().is_some_and(|p| p.ends_with(site)) && a[0]["analysis"] == a[2] && a[1]["analysis"] == a[2], "{a}");
    }
    // What the caller sets comes first, and a server of another language is told nothing.
    let (a, _folder) = told("basedpyright", own, json!({ "basedpyright.analysis": { "typeCheckingMode": "strict" } }));
    assert_eq!((&a[1]["analysis"]["typeCheckingMode"], &a[2]["typeCheckingMode"]), (&json!("strict"), &json!("standard")));
    assert_eq!(told("other", own, Value::Null).0, json!([null, null, null]));
}

#[test]
#[ignore = "a server for the test above, not a test"]
fn fake_asks() {
    use serde_json::{Value, json};
    use std::io::{BufRead, Read, Write};
    let mut from = std::io::stdin().lock();
    let say = |message: Value| {
        let body = message.to_string();
        print!("Content-Length: {}\r\n\r\n{body}", body.len());
        std::io::stdout().flush().unwrap();
    };
    let mut root = String::new();
    loop {
        let (mut length, mut line) = (0, String::new());
        while from.read_line(&mut line).unwrap() > 0 && line.trim() != "" {
            length = line.trim().strip_prefix("Content-Length: ").map_or(length, |n| n.parse().unwrap());
            line.clear();
        }
        if length == 0 {
            return;
        }
        let mut body = vec![0; length];
        from.read_exact(&mut body).unwrap();
        let m: Value = serde_json::from_slice(&body).unwrap();
        match m["method"].as_str() {
            Some("initialize") => {
                root = m["params"]["rootUri"].as_str().unwrap().to_string();
                say(json!({ "jsonrpc": "2.0", "id": m["id"], "result": { "capabilities": {} } }));
            }
            Some("initialized") => {
                let items = ["python", "basedpyright", "python.analysis"].map(|s| json!({ "scopeUri": root, "section": s }));
                say(json!({ "jsonrpc": "2.0", "id": 77, "method": "workspace/configuration", "params": { "items": items } }));
            }
            Some("shutdown") => say(json!({ "jsonrpc": "2.0", "id": m["id"], "result": null })),
            Some("exit") => return,
            None if m["id"] == 77 => {
                let place = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } });
                let item = json!({ "range": place, "message": m["result"].to_string() });
                say(json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": { "uri": format!("{root}/main.py"), "diagnostics": [item] } }));
            }
            _ => {}
        }
    }
}

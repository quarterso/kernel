//! The day of a student with a small C project, step by step and with the real tools: build it, see what the compiler
//! says and where, run it under the debugger with arguments and a file as input, and look at a struct, an array and the
//! chains of a hash table. The project is tests/c/words. Its memory is checked in memory.rs.

mod common;

use std::sync::mpsc;
use std::time::Duration;

use common::{Folder, GO_ON, line_of, needs};
use quarter_cdev::build::{self, BuildRequest, Severity};
use quarter_cdev::debug::{Adapter, Breakpoint, DebugEvent, DebugRequest, Debugger, adapters};
use quarter_cdev::picture::{Area, Pointer, draw};
use quarter_cdev::program::{given, programs, way};

fn project() -> Folder {
    let folder = Folder::new();
    for e in std::fs::read_dir(common::root().join("tests/c/words")).unwrap() {
        let from = e.unwrap().path();
        std::fs::copy(&from, folder.0.join(from.file_name().unwrap())).unwrap();
    }
    folder
}

fn make(folder: &Folder, target: &str) -> build::BuildResult {
    let request = BuildRequest {
        command: format!("make {target}"),
        cwd: folder.0.clone(),
        env: vec![],
    };
    build::run(&request, &GO_ON, |_| {})
}

#[test]
fn it_is_built_and_each_mistake_is_at_its_line() {
    if !needs(&["make", "gcc"]) {
        return;
    }
    let folder = project();
    let found = |r: &build::BuildResult| -> Vec<(Severity, String, u32)> {
        let name = |p: &std::path::Path| p.file_name().unwrap().to_string_lossy().into_owned();
        r.diagnostics
            .iter()
            .map(|d| {
                assert!(d.path.starts_with(&folder.0) && d.plain.is_some(), "{d:?}");
                (d.severity, name(&d.path), d.line)
            })
            .collect()
    };
    let r = make(&folder, "");
    assert!(r.ok, "{}", r.output);
    let unused = line_of("words/main.c", "int unused;");
    assert!(
        found(&r).contains(&(Severity::Warning, "main.c".into(), unused)),
        "{r:#?}"
    );

    // A semicolon that is gone, and a name that nobody knows.
    // A Mac has make 3.81, which compares whole seconds. An edit in the second of the last build is no news to it.
    let second = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let built = second(std::fs::metadata(folder.0.join("table.o")).unwrap().modified().unwrap());
    while second(std::time::SystemTime::now()) <= built {
        std::thread::sleep(Duration::from_millis(20));
    }
    let text = std::fs::read_to_string(folder.0.join("table.c")).unwrap();
    let text = text
        .replace("t->used++;", "t->used++")
        .replace("n->count = 1;", "n->count = one;");
    folder.write("table.c", &text);
    let r = make(&folder, "");
    assert!(!r.ok);
    let errors: Vec<u32> = found(&r)
        .iter()
        .filter(|d| d.0 == Severity::Error)
        .map(|d| d.2)
        .collect();
    let line = |t: &str| line_of("words/table.c", t);
    assert_eq!(errors, [line("n->count = 1;"), line("t->used++;")], "{r:#?}");
}

#[test]
fn it_is_debugged_with_arguments_and_a_file_as_input() {
    if cfg!(windows) || !needs(&["make", "gcc", "gdb"]) {
        return;
    }
    if !adapters(&std::env::temp_dir()).contains(&Adapter::Gdb) {
        return println!("skipped: this gdb is too old");
    }
    let folder = project();
    folder.write("in.txt", "tree leaf\ntree root\nseed stem\n");
    // "make test" leaves the program of the tests behind it, which is newer.
    assert!(make(&folder, "").ok && make(&folder, "test_table").ok);
    let program = programs(&folder.0, &way(&folder.0)).remove(0);
    assert_eq!(program, folder.0.join("words"));

    let typed = given("-d leaf < in.txt", &folder.0).unwrap();
    let request = DebugRequest {
        program,
        args: typed.args,
        stdin: typed.input.unwrap(),
        cwd: folder.0.clone(),
        env: vec![],
        stop_at_entry: false,
    };
    let stop = |file: &str, text: &str| Breakpoint {
        path: folder.0.join(file),
        line: line_of(&format!("words/{file}"), text),
        ..Breakpoint::default()
    };
    let here = stop("main.c", "table_print(t);");
    let line = here.line;
    let (send, events) = mpsc::channel();
    let d = Debugger::launch_with(Adapter::Gdb, &request, &[here], move |e| _ = send.send(e)).unwrap();
    let mut printed = String::new();
    let mut next = || loop {
        match events.recv_timeout(Duration::from_secs(60)).expect("an event") {
            DebugEvent::Output { text, .. } => printed.push_str(&text),
            DebugEvent::Continued => {}
            e => return (e, printed.clone()),
        }
    };
    let (DebugEvent::Stopped { line: at, .. }, _) = next() else { panic!("no stop") };
    assert_eq!(at, line);
    let frame = d.stack().remove(0);
    let value = |e: &str| d.evaluate(e, frame.id).unwrap_or_else(|x| panic!("{e}: {x}")).value;
    // It read its file, and the argument took "leaf" out again: tree, root, seed and stem are left.
    assert_eq!((value("t->used"), value("argc")), ("4".into(), "3".into()));

    // A struct, and the array in it.
    let t = d.evaluate("*t", frame.id).unwrap();
    let parts = d.variables(t.reference);
    let names: Vec<&str> = parts.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["size", "used", "slots", "lengths"]);
    let lengths: Vec<String> = d.variables(parts[3].reference).into_iter().map(|v| v.value).collect();
    assert_eq!(lengths, ["0", "0", "0", "6", "0", "0", "0", "0"]);

    // The picture has each word once, at the end of its chain of arrows.
    let picture = draw(&d, frame.id);
    let text = format!("{picture:#?}");
    for word in ["tree", "root", "seed", "stem"] {
        let boxes = picture
            .nodes
            .iter()
            .filter(|n| n.place == Area::Heap && n.fields.iter().any(|f| f.value == format!("\"{word}\"")))
            .count();
        assert_eq!(boxes, 1, "{word}: {text}");
    }
    let wrong = picture
        .nodes
        .iter()
        .flat_map(|n| &n.fields)
        .filter(|f| f.pointer == Pointer::Dangling)
        .count();
    assert_eq!(wrong, 0, "{text}");

    d.go().unwrap();
    let (e, printed) = next();
    assert_eq!(e, DebugEvent::Exited(0));
    assert!(printed.contains("tree 2") && !printed.contains("leaf"), "{printed}");
}

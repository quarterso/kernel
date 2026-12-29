//! A Windows program working on a folder inside WSL: the whole path a student on Windows takes.

mod common;

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use common::GO_ON;
use quarter_cdev::build::{BuildRequest, run};
use quarter_cdev::debug::{Breakpoint, DebugEvent, DebugRequest, Debugger};
use quarter_cdev::format::clang_format;
use quarter_cdev::memory::{Kind, MemTool, Program, check, sanitizer_flags};
use quarter_cdev::picture::draw;
use quarter_cdev::wsl::{Place, distributions, place_of, use_for};

#[test]
fn a_folder_inside_wsl_works_from_windows() {
    let Some(distro) = distributions().into_iter().find(|d| d.default) else {
        println!("skipped: this is not Windows, or it has no WSL");
        return;
    };
    let folder = PathBuf::from(format!(
        r"\\wsl.localhost\{}\tmp\cdev win {}",
        distro.name,
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    assert_eq!(place_of(&folder), Place::Wsl(distro.name.clone()));

    std::fs::write(folder.join("bad.c"), "int main(void) { return count; }\n").unwrap();
    let build = |command: &str| {
        run(
            &BuildRequest {
                command: command.into(),
                cwd: folder.clone(),
                env: vec![("NAME".into(), "it's".into())],
            },
            &GO_ON,
            |_| {},
        )
    };
    let bad = build("clang -Wall bad.c -o bad");
    assert!(!bad.ok && bad.code == 1, "{bad:?}");
    assert_eq!(bad.diagnostics[0].path, folder.join("bad.c"));
    assert!(bad.diagnostics[0].path.is_file());
    assert_eq!(build("echo \"$NAME\" | tr a-z A-Z").output, "IT'S\n");

    let list = include_str!("c/list.c");
    std::fs::write(folder.join("list.c"), list).unwrap();
    assert!(build("clang -g -w list.c -o list").ok);
    let program = Program {
        path: folder.join("list"),
        args: vec![],
        stdin: "typed\n".into(),
        cwd: folder.clone(),
    };
    let mut printed = Vec::new();
    let report = check(&program, MemTool::Valgrind, &GO_ON, |l| {
        printed.push(l.to_string())
    });
    assert!(
        report.ran && report.code == Some(3) && printed.contains(&"got typed".to_string()),
        "{report:?} {printed:?}"
    );
    let leak = report
        .findings
        .iter()
        .find(|f| f.kind == Kind::Leak)
        .unwrap();
    assert!(leak.at.as_ref().unwrap().path.is_file(), "{leak:?}");

    std::fs::write(folder.join("twice.c"), include_str!("c/mem/double_free.c")).unwrap();
    // The flags for this side would be Windows's, so the Linux ones are written out.
    assert!(!sanitizer_flags().is_empty());
    assert!(build("clang -w -g -fsanitize=address,undefined twice.c -o twice").ok);
    let report = check(
        &Program {
            path: folder.join("twice"),
            cwd: folder.clone(),
            ..Program::default()
        },
        MemTool::Sanitizers,
        &GO_ON,
        |_| {},
    );
    assert_eq!(
        (
            report.findings[0].kind,
            report.findings[0].at.as_ref().map(|f| f.line)
        ),
        (Kind::DoubleFree, Some(7)),
        "{report:?}"
    );

    let line = list.lines().position(|l| l.contains("stop here")).unwrap() as u32 + 1;
    let (send, events) = mpsc::channel();
    let request = DebugRequest {
        program: folder.join("list"),
        stdin: "typed\n".into(),
        cwd: folder.clone(),
        ..DebugRequest::default()
    };
    let breakpoint = Breakpoint {
        path: folder.join("list.c"),
        line,
        ..Breakpoint::default()
    };
    let debugger = Debugger::launch(&request, &[breakpoint], move |e| {
        let _ = send.send(e);
    })
    .unwrap();
    loop {
        match events.recv_timeout(Duration::from_secs(60)).unwrap() {
            DebugEvent::Stopped { path, line: at, .. } => {
                assert_eq!((path, at), (folder.join("list.c"), line));
                break;
            }
            DebugEvent::Ended => panic!("it never stopped"),
            _ => {}
        }
    }
    let picture = draw(&debugger, debugger.stack()[0].id);
    assert!(
        picture
            .notes
            .iter()
            .any(|n| n.contains("linked list of 3 nodes")),
        "{:?}",
        picture.notes
    );
    drop(debugger);
    let left = build("pgrep -af 'cdev win.*list' | grep -v pgrep | grep -v 'sh -c'; true");
    assert_eq!(left.output, "");

    assert!(
        clang_format("int  a;", &folder.join("new.c"))
            .unwrap()
            .starts_with("int a;")
    );
    let _ = std::fs::remove_dir_all(&folder);

    // A Windows folder goes to WSL only when the person says so.
    let windows = std::env::temp_dir();
    use_for(&windows, Some(&distro.name));
    let name = run(
        &BuildRequest {
            command: "uname".into(),
            cwd: windows.clone(),
            env: vec![],
        },
        &GO_ON,
        |_| {},
    );
    assert_eq!(name.output, "Linux\n", "{name:?}");
    use_for(&windows, None);
    assert_eq!(place_of(&windows), Place::Here);
}

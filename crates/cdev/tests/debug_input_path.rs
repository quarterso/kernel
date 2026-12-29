//! The program's input reaches it wherever the temporary folder is.

mod common;

use std::sync::mpsc;
use std::time::Duration;

use common::{Folder, cc, compile, needs};
use quarter_cdev::debug::{DebugEvent, DebugRequest, Debugger, adapters};

/// The input is kept in a file in the temporary folder, and TMPDIR may name a folder with a space or a quote in it.
/// tests/c/reads.c is given "x" and prints the first character it reads, so it prints "read x".
#[cfg(unix)]
#[test]
fn input_arrives_from_a_temporary_folder_with_a_space_in_its_name() {
    if !needs(&[cc()]) {
        return;
    }
    let found = adapters(&std::env::temp_dir());
    let odd = Folder::new();
    let temp = odd.0.join("it's a temp");
    std::fs::create_dir_all(&temp).unwrap();
    // SAFETY: this file holds one test, so no other thread reads the environment now.
    unsafe { std::env::set_var("TMPDIR", &temp) };
    for adapter in found {
        let folder = Folder::new();
        let request = DebugRequest {
            program: compile(&folder, "reads.c", cc(), &["-g"]),
            stdin: "x\n".into(),
            cwd: folder.0.clone(),
            ..DebugRequest::default()
        };
        let (send, events) = mpsc::channel();
        let debugger = Debugger::launch_with(adapter, &request, &[], move |e| {
            let _ = send.send(e);
        })
        .unwrap();
        let mut printed = String::new();
        loop {
            match events.recv_timeout(Duration::from_secs(30)) {
                Ok(DebugEvent::Output { category, text }) if category == "stdout" => printed += &text,
                Ok(DebugEvent::Ended) => break,
                Ok(_) => {}
                Err(_) => panic!("{adapter:?}: no end after 30 s. It printed {printed:?}"),
            }
        }
        drop(debugger);
        assert_eq!(printed.trim_end(), "read x", "{adapter:?}");
    }
}

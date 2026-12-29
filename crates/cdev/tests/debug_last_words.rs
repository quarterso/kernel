//! What a program prints just before it ends is still shown.

mod common;

use std::sync::mpsc;
use std::time::Duration;

use common::{Folder, cc, compile, needs};
use quarter_cdev::debug::{DebugEvent, DebugRequest, Debugger, adapters};

/// tests/c/reads.c gets no input, so getchar gives EOF (C17 7.21.7.6) and it prints one line and ends.
/// A window lets go of the debugger when it hears `Ended`, so that line has to come before `Ended`.
/// gdb is late with it about one time in three, so each debugger is tried a few times.
#[test]
fn the_last_line_comes_before_the_end() {
    if !needs(&[cc()]) {
        return;
    }
    for adapter in adapters(&std::env::temp_dir()) {
        for round in 0..6 {
            let folder = Folder::new();
            let request = DebugRequest {
                program: compile(&folder, "reads.c", cc(), &["-g"]),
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
                match events.recv_timeout(Duration::from_secs(60)).expect("an event") {
                    DebugEvent::Output { category, text } if category == "stdout" => printed += &text,
                    DebugEvent::Ended => break,
                    _ => {}
                }
            }
            drop(debugger);
            assert_eq!(printed.trim_end(), "end of input", "{adapter:?}, round {round}");
        }
    }
}

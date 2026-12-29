//! An expression that changes the program runs once.

mod common;

use std::sync::mpsc;
use std::time::Duration;

use common::{Folder, cc, compile, line_of, needs};
use quarter_cdev::debug::{Breakpoint, DebugEvent, DebugRequest, Debugger, adapters};

/// C17 6.5.2.4 and 6.5.3.1: `i--` and `--i` each take 1 from i. From 10 that is 9, then 8.
#[test]
fn a_decrement_takes_one_and_not_two() {
    if !needs(&[cc()]) {
        return;
    }
    for adapter in adapters(&std::env::temp_dir()) {
        println!("with {adapter:?}");
        let folder = Folder::new();
        let request = DebugRequest {
            program: compile(&folder, "count.c", cc(), &["-g"]),
            cwd: folder.0.clone(),
            ..DebugRequest::default()
        };
        let stop = Breakpoint {
            path: folder.0.join("count.c"),
            line: line_of("count.c", "stop here"),
            ..Breakpoint::default()
        };
        let (send, events) = mpsc::channel();
        let debugger = Debugger::launch_with(adapter, &request, &[stop], move |e| {
            let _ = send.send(e);
        })
        .unwrap();
        loop {
            match events.recv_timeout(Duration::from_secs(60)).expect("a stop") {
                DebugEvent::Stopped { .. } => break,
                DebugEvent::Ended => panic!("{adapter:?}: it ended before the breakpoint"),
                _ => {}
            }
        }
        let frame = debugger.stack().remove(0).id;
        let value = |text: &str| debugger.evaluate(text, frame).map(|v| v.value);
        assert_eq!(value("i").as_deref(), Ok("10"));
        value("i--").unwrap();
        assert_eq!(value("i").as_deref(), Ok("9"), "{adapter:?} after i--");
        value("--i").unwrap();
        assert_eq!(value("i").as_deref(), Ok("8"), "{adapter:?} after --i");
    }
}

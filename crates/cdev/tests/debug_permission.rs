//! macOS asks for the password before a debugger may look into a program, and Apple's lldb-dap says nothing until it has
//! an answer. The person has to hear of it at once, and the start goes on by itself when the answer is there.
#![cfg(target_os = "macos")]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::{Folder, needs};
use quarter_cdev::debug::{Adapter, DebugEvent, DebugRequest, Debugger};

/// It takes the order to start as Apple's does, and is silent for 4 seconds, as if the window were open so long.
const SLOW: &str = r#"#!/usr/bin/env python3
import json, sys, time
def say(**m):
    b = json.dumps(m).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(b) + b)
    sys.stdout.buffer.flush()
while line := sys.stdin.buffer.readline():
    size = int(line.split(b":")[1])
    sys.stdin.buffer.readline()
    m = json.loads(sys.stdin.buffer.read(size))
    if m["command"] == "launch":
        time.sleep(4)
    say(type="response", request_seq=m["seq"], command=m["command"], success=True, body={})
    if m["command"] == "launch":
        time.sleep(0.2)
        say(type="event", event="initialized")
    if m["command"] == "disconnect":
        break
"#;

#[test]
fn a_question_of_macos_is_told_while_it_waits() {
    if !needs(&["python3"]) {
        return;
    }
    let asks = std::process::Command::new("/usr/sbin/DevToolsSecurity").arg("-status").output().unwrap();
    let asks = !String::from_utf8_lossy(&asks.stdout).contains("enabled");
    let folder = Folder::new();
    let slow = folder.write("lldb-dap", SLOW);
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", folder.0.display(), std::env::var("PATH").unwrap());
    // SAFETY: this file holds one test, so no other thread reads the environment now.
    unsafe { std::env::set_var("PATH", path) };
    let request = DebugRequest { program: slow, cwd: folder.0.clone(), ..DebugRequest::default() };
    let (send, events) = mpsc::channel();
    let began = Instant::now();
    let debugger = Debugger::launch_with(Adapter::LldbDap, &request, &[], move |e| _ = send.send((began.elapsed(), e)));
    // The answer to "launch" came a moment before the rest, which is how Apple's does it.
    let debugger = debugger.unwrap();
    assert!(began.elapsed() > Duration::from_secs(4));
    let told: Vec<_> = events.try_iter().filter(|(_, e)| matches!(e, DebugEvent::Asked(_))).collect();
    if asks {
        let [(when, DebugEvent::Asked(words))] = &told[..] else { panic!("{told:?}") };
        assert!(*when < Duration::from_millis(3500), "{when:?}");
        assert!(words.contains("password") && words.contains("window"), "{words}");
    } else {
        assert!(told.is_empty(), "developer mode is on, so macOS does not ask: {told:?}");
    }
    drop(debugger);
}

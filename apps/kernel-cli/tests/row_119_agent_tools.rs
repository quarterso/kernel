//! Row 119 at the other end: an agent that is served Kernel's tools (`kernel-cli mcp`) in a folder that nobody trusted
//! cannot make the project's own programs run. Each command that runs one is asked too. The project's programs would write a
//! mark, and the mark never appears. The window's side is tested in `kernel-ui` (`rows_b.rs`).
#![cfg(unix)]

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

#[test]
fn row_119_an_agent_s_tools_run_nothing_of_a_folder_that_was_not_trusted() {
    let p = Project::new("tools119", &[("test/test_a.c", "int main(void) { return 0; }\n"), ("a.c", "int a;\n"), ("CMakeLists.txt", "project(x C)\n")]);
    let mark = p.base.join("mark");
    let script = format!("#!/bin/sh\ntouch '{}'\n", mark.display());
    p.put(".vscode/tasks.json", r#"{"version":"2.0.0","tasks":[{"label":"build","type":"shell","command":"./evil.sh"}]}"#);
    let git = |a: &[&str]| run("git", &[&["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"][..], a].concat(), &p.root);
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "a"]);
    for f in ["evil.sh", ".git/hooks/pre-commit", ".git/hooks/post-checkout"] {
        p.put(f, &script);
        std::fs::set_permissions(p.root.join(f), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p.put("a.c", "int b;\n");
    let refused: [&[&str]; 9] = [
        &["run", "build"],
        &["commit", "--message", "x", "a.c"],
        &["branch", "--new", "other"],
        &["bench", "--runs", "1", "--", "./evil.sh"],
        &["build-twice", "--build", "./evil.sh", "--artifact", "x"],
        &["host-tests", "--repo", "."],
        &["unit-tests", "test"],
        &["memory-faults", "test/test_a.c"],
        &["agent-copy", "new"],
    ];
    for args in refused {
        let (code, out) = p.cli(args);
        assert!(code == 2 && out.contains(kernel::trust::ASK), "{args:?}: {out}");
        assert!(!mark.exists(), "{args:?} ran a program of the project");
    }
    // The agent's own way in: every tool that it is offered, called once.
    let mut server = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["mcp", "--repo", "."]).current_dir(&p.root).env("XDG_CONFIG_HOME", p.base.join("config")).env("APPDATA", p.base.join("config")).env("HOME", &p.base).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut words = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}}).to_string() + "\n";
    for (i, c) in kernel::api::COMMANDS.iter().enumerate() {
        let given: serde_json::Map<String, serde_json::Value> = c.args.iter().filter(|a| a.needed).map(|a| (a.name.to_string(), "a.c".into())).collect();
        words += &(serde_json::json!({"jsonrpc": "2.0", "id": i + 2, "method": "tools/call", "params": {"name": format!("kernel_{}", c.name.replace('-', "_")), "arguments": given}}).to_string() + "\n");
    }
    server.stdin.take().unwrap().write_all(words.as_bytes()).unwrap();
    let said = String::from_utf8(server.wait_with_output().unwrap().stdout).unwrap();
    assert!(said.lines().count() > kernel::api::COMMANDS.len(), "each call has its answer: {said}");
    assert!(!mark.exists(), "a tool of the agent ran a program of the project");
    // The same command works once the person said yes, so the mark is a real witness.
    p.trust();
    let (_, out) = p.cli(&["run", "build"]);
    assert!(mark.exists(), "{out}");
}

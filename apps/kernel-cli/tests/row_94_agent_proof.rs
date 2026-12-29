//! Row 94, what the agent proved and did not, through the program: a real repository with two changed files, and the log of
//! a session as Claude Code writes it, made up here.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run};
use serde_json::json;

fn says(text: &str) -> String {
    json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}}).to_string() + "\n"
}

fn edits(id: &str, file: &str) -> String {
    json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": id, "name": "Edit", "input": {"file_path": file}}]}}).to_string() + "\n"
}

fn runs(id: &str, command: &str, failed: bool) -> String {
    json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}}]}}).to_string()
        + "\n"
        + &json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": id, "is_error": failed}]}}).to_string()
        + "\n"
}

#[test]
fn row_94_what_was_shown_and_what_was_only_said() {
    let p = Project::new("proof94", &[("motor.c", "int a;\n"), ("tool.py", "a = 1\n")]);
    let git = |a: &[&str]| run("git", &[&["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"][..], a].concat(), &p.root);
    git(&["init", "-q"]);
    // Git for Windows is set to change line ends, and this test holds bytes.
    git(&["config", "core.autocrlf", "false"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "a"]);
    p.put("motor.c", "int b;\n");
    p.put("tool.py", "a = 2\n");
    // Outside of the project, so that the log is no change of it.
    let log = p.base.join("log.jsonl");
    let ask = |text: String| {
        std::fs::write(&log, text).unwrap();
        p.cli(&["agent-proof", "--repo", ".", "--session", log.to_str().unwrap()])
    };
    let (c, py) = (p.root.join("motor.c").to_string_lossy().into_owned(), p.root.join("tool.py").to_string_lossy().into_owned());
    let both = edits("1", &c) + &edits("2", &py);
    // Each language needs its own run after the last edit of its file.
    let whole = both.clone() + &runs("3", "ctest", false) + &runs("4", "pytest", false) + &says("All tests pass.");
    let (code, out) = ask(whole);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("motor.c: `ctest` ran after the last edit") && out.contains("tool.py: `pytest` ran after the last edit"), "{out}");
    let (code, out) = ask(both.clone() + &runs("3", "ctest", false));
    assert!(code == 3 && out.lines().any(|l| l.starts_with("FAIL") && l.contains("tool.py")) && out.lines().any(|l| l.starts_with("PASS") && l.contains("motor.c")), "{out}");
    // It says that the tests pass, and none ran; one ran, and a file was edited after it.
    let (code, out) = ask(both.clone() + &says("I fixed the ramp. All tests pass now."));
    assert!(code == 3 && out.contains("\"All tests pass now\""), "{out}");
    let (_, out) = ask(edits("1", &c) + &runs("2", "ctest", false) + &edits("3", &c) + &says("The tests pass."));
    assert!(out.contains("What the agent said"), "{out}");
    // One of two runs failed, only a part ran, and a failed run that was run again and passed.
    let (_, out) = ask(both.clone() + &runs("3", "ctest", false) + &runs("4", "pytest", true) + &says("The tests pass."));
    assert!(out.contains("What the agent said") && out.contains("was not run again"), "{out}");
    let (_, out) = ask(both.clone() + &runs("3", "ctest -R ramp", false) + &says("All tests pass."));
    assert!(out.contains("What the agent said") && out.contains("only a part of the tests"), "{out}");
    let (_, out) = ask(both.clone() + &runs("3", "ctest", true) + &runs("4", "ctest", false) + &says("The tests pass."));
    assert!(!out.contains("What the agent said"), "{out}");
    // Words that claim nothing.
    for words in ["The tests do not pass yet.", "Once the tests pass I will commit.", "Run ctest to make sure the tests pass."] {
        let (_, out) = ask(both.clone() + &says(words));
        assert!(!out.contains("What the agent said"), "{words}: {out}");
    }
}

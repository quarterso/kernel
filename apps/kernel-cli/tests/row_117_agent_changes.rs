//! Row 117, every change that the agent made, through the program: a real repository, a session of Claude Code made up
//! here, and the changed lines counted by hand.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run};
use serde_json::json;

#[test]
fn row_117_every_file_and_every_line_that_changed_is_shown() {
    let p = Project::new("changes117", &[("a.c", "one\ntwo\nthree\n"), ("gone.c", "x\n"), ("same.c", "s\n")]);
    let git = |a: &[&str]| run("git", &[&["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"][..], a].concat(), &p.root);
    git(&["init", "-q"]);
    // Git for Windows is set to change line ends, and this test holds bytes.
    git(&["config", "core.autocrlf", "false"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "a"]);
    let start = git(&["rev-parse", "HEAD"]).trim().to_string();
    let call = |id: &str, name: &str, input: serde_json::Value| json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}}).to_string() + "\n" + &json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": id, "is_error": false}]}}).to_string() + "\n";
    let at = |f: &str| p.root.join(f).to_string_lossy().into_owned();
    let log = p.base.join("log.jsonl");
    let out_file = p.base.join("all.diff");
    let ask = |text: &str| {
        std::fs::write(&log, text).unwrap();
        let _ = std::fs::remove_file(&out_file);
        p.cli(&["agent-changes", "--repo", ".", "--session", log.to_str().unwrap(), "--since", &start, "--out", out_file.to_str().unwrap()])
    };
    // One line changed for two in a.c, which was committed, and a new file of two lines.
    p.put("a.c", "one\nTWO\nand a half\nthree\n");
    git(&["commit", "-qam", "b"]);
    p.put("new.c", "n1\nn2\n");
    let session = call("1", "Edit", json!({"file_path": at("a.c")})) + &call("2", "Write", json!({"file_path": at("new.c")})) + &call("3", "Bash", json!({"command": "git commit -qam b"}));
    let (code, out) = ask(&session);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Lines: a.c +2 -1") && out.contains("Lines: new.c +2 -0") && out.contains("Ran: git commit -qam b") && !out.contains("same.c"), "{out}");
    let diff = std::fs::read_to_string(&out_file).unwrap();
    for l in ["-two", "+TWO", "+and a half", "+n1", "+n2"] {
        assert!(diff.lines().any(|x| x == l), "{l} is not in:\n{diff}");
    }
    p.put("new.c", "n1\r\nn2");
    let (_, out) = ask(&session);
    assert!(out.contains("Lines: new.c +2 -0"), "{out}");
    assert!(std::fs::read_to_string(&out_file).unwrap().contains("+n1\r\n+n2\n\\ No newline at end of file\n"), "each line as it is");
    // What a shell command took away, and a file that is no text, are not passed over.
    std::fs::remove_file(p.root.join("gone.c")).unwrap();
    std::fs::write(p.root.join("image.bin"), [0u8, 159, 146, 150]).unwrap();
    let (code, out) = ask(&(session + &call("4", "Bash", json!({"command": "rm gone.c"}))));
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("Lines: gone.c +0 -1") && out.contains("no edit tool of this session wrote it") && out.contains("no lines to show"), "{out}");
}

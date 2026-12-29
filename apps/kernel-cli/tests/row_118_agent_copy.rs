//! Row 118, a second agent in its own copy, through the program on a real repository: two agents (here: two hands) write
//! the same project at once, neither sees the files of the other, and the work comes back.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run};
use std::path::Path;

#[test]
fn row_118_the_second_agent_works_apart_and_its_work_comes_back() {
    let p = Project::new("copy118", &[("a.c", "a\n"), ("b.c", "b\n")]);
    let git = |dir: &Path, a: &[&str]| run("git", a, dir);
    git(&p.root, &["init", "-q"]);
    for (k, v) in [("user.name", "t"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
        git(&p.root, &["config", k, v]);
    }
    git(&p.root, &["add", "."]);
    git(&p.root, &["commit", "-qm", "first"]);
    let (code, out) = p.cli(&["agent-copy", "new"]);
    assert!(code == 2 && out.contains("trust"), "a checkout runs hooks: {out}");
    p.trust();
    let (code, out) = p.cli(&["agent-copy", "new"]);
    assert_eq!(code, 0, "{out}");
    let copy = p.base.join("p-agent-2");
    assert!(copy.join("a.c").is_file(), "{out}");
    // Both write at once.
    std::fs::write(copy.join("b.c"), "b from two\n").unwrap();
    p.put("a.c", "a from one\n");
    assert!(p.read("b.c") == "b\n" && std::fs::read_to_string(copy.join("a.c")).unwrap() == "a\n", "neither sees the other's files");
    let (code, out) = p.cli(&["agent-copy", "bring", "agent-2"]);
    assert!(code == 2 && out.contains("the copy has files that are not committed: b.c"), "{out}");
    git(&copy, &["commit", "-qam", "two did b"]);
    let (code, out) = p.cli(&["agent-copy", "bring", "agent-2"]);
    assert!(code == 2 && out.contains("this project has files that are not committed: a.c"), "{out}");
    git(&p.root, &["commit", "-qam", "one did a"]);
    let (code, out) = p.cli(&["agent-copy"]);
    assert!(code == 0 && out.contains("1 commit(s) that are not here") && out.contains("two did b"), "{out}");
    let (code, out) = p.cli(&["agent-copy", "remove", "agent-2"]);
    assert!(code == 2 && copy.is_dir(), "{out}");
    let (code, out) = p.cli(&["agent-copy", "bring", "agent-2"]);
    assert!(code == 0 && out.contains("1 file(s): b.c"), "{out}");
    assert!(p.read("a.c") == "a from one\n" && p.read("b.c") == "b from two\n");
    // Both change one line: nothing is merged, and nothing here is changed.
    std::fs::write(copy.join("b.c"), "b again from two\n").unwrap();
    git(&copy, &["commit", "-qam", "two again"]);
    p.put("b.c", "b from one\n");
    git(&p.root, &["commit", "-qam", "one did b"]);
    let head = git(&p.root, &["rev-parse", "HEAD"]);
    let (code, out) = p.cli(&["agent-copy", "bring", "agent-2"]);
    assert!(code == 3 && out.contains("the same lines as this branch: b.c"), "{out}");
    assert!(git(&p.root, &["rev-parse", "HEAD"]) == head && p.read("b.c") == "b from one\n" && git(&p.root, &["status", "--porcelain"]).is_empty());
    // A merge that the person has begun here stays as it is.
    git(&p.root, &["merge", "-q", "-s", "ours", "--no-commit", "agent-2"]);
    let (code, out) = p.cli(&["agent-copy", "bring", "agent-2"]);
    assert!(code == 2 && out.contains("a merge is not finished") && p.root.join(".git/MERGE_HEAD").exists(), "{out}");
    git(&p.root, &["merge", "--abort"]);
    // Resolved in the copy, brought, and the copy goes.
    git(&copy, &["merge", "-q", "-X", "ours", "--no-edit", "-m", "resolve", head.trim()]);
    let (code, out) = p.cli(&["agent-copy", "bring", "agent-2"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(p.read("b.c"), "b again from two\n");
    let (code, out) = p.cli(&["agent-copy", "remove", "agent-2"]);
    assert!(code == 0 && !copy.exists(), "{out}");
    assert!(p.cli(&["agent-copy"]).1.contains("No copy was made"));
}

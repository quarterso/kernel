//! The commands an agent's tools call, against a folder a stranger could have made.

use std::fs;
use std::path::PathBuf;

use kernel::api::{Place, find};
use serde_json::json;

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-api-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("project")).unwrap();
    d
}

/// A program that stands in for the engine. Another process writes it: a file that this one has open for writing, or that a child
/// of another test took along open, cannot be started ("Text file busy").
#[cfg(unix)]
fn script(at: &std::path::Path, text: &str) {
    use std::process::{Command, Stdio};
    let mut w = Command::new("/bin/sh").args(["-c", "cat > \"$0\" && chmod 755 \"$0\""]).arg(at).stdin(Stdio::piped()).spawn().unwrap();
    std::io::Write::write_all(&mut w.stdin.take().unwrap(), text.as_bytes()).unwrap();
    assert!(w.wait().unwrap().success());
}

/// A checkpoint is named SESSION/N. A word that begins with a dash is an option to the engine, and `changes`, `diff`
/// and `put-back` refuse it before the engine starts. `review` has to as well.
#[test]
#[cfg(unix)]
fn review_hands_the_engine_no_option_in_place_of_a_checkpoint() {
    let d = folder("option");
    let (engine, seen) = (d.join("engine.sh"), d.join("seen"));
    script(&engine, &format!("#!/bin/sh\necho \"$@\" >> '{}'\nexit 2\n", seen.display()));
    let place = Place { root: d.join("project"), data: None, engine: engine.to_string_lossy().into_owned() };
    for name in ["changes", "diff", "put-back", "review"] {
        let said = (find(name).unwrap().run)(&place, &json!({"checkpoint": "--repo=/", "path": "a.c"}));
        assert!(said.is_err(), "{name}");
        assert!(!seen.exists(), "{name} started the engine with {:?}", fs::read_to_string(&seen));
    }
    fs::remove_dir_all(d).unwrap();
}

/// `diff` promises that secrets are never shown, and the vault shows names and never contents. `why` answers for one
/// line of a file, and for `.env` that line is the secret itself.
#[test]
fn why_does_not_show_a_line_of_a_file_that_holds_secrets() {
    let d = folder("why");
    fs::write(d.join("project/.env"), "TOKEN=abc123\n").unwrap();
    fs::write(d.join("project/main.c"), "int main(void) { return 0; }\n").unwrap();
    let place = Place { root: d.join("project"), data: Some(d.join("data")), engine: "no-such-engine".into() };
    let why = find("why").unwrap().run;
    let plain = why(&place, &json!({"path": "main.c", "line": 1})).unwrap();
    assert_eq!(plain["text"], "int main(void) { return 0; }");
    if let Ok(said) = why(&place, &json!({"path": ".env", "line": 1})) {
        assert!(!said.to_string().contains("abc123"), "{said}");
    }
    fs::remove_dir_all(d).unwrap();
}

/// Test plan A4 and A5: `apply` is the only path that writes for the command line. A checkpoint that is an option never
/// reaches the engine, and a plan the engine gives for another checkpoint is never approved.
#[test]
#[cfg(unix)]
fn apply_refuses_an_option_and_a_plan_for_another_checkpoint() {
    let d = folder("apply");
    let (engine, seen, plan) = (d.join("engine.sh"), d.join("seen"), d.join("plan.json"));
    let id = "0a2082332f82f3bc4ce85d15f968e510";
    let doc = json!({
        "format": 1, "plan": id, "checkpoint": "20261212-140301-120044/3", "applied": false, "refused": null, "backup": null,
        "version": {"checkpoint": "20261212-140301-120044/3", "kind": "turn", "label": "", "created": "2026-12-12T14:03:01+00:00", "turn": null},
        "steps": [{"path": "src/main.rs", "action": "restore", "mode": "100644", "sha": "aa11", "now": "bb22", "turn": null}],
        "done": [], "failed": [], "not_restorable": [], "warnings": [], "limited_to_paths": false,
        "turns_undone": [], "turns_restored": [], "changed_after_last_checkpoint": false,
        "takes_back_an_undo": false, "finishes_an_undo": false, "unfinished": null, "kept": []
    });
    fs::write(&plan, doc.to_string()).unwrap();
    script(&engine, &format!("#!/bin/sh\necho \"$@\" >> '{}'\ncat '{}'\nexit 4\n", seen.display(), plan.display()));
    let place = Place { root: d.join("project"), data: None, engine: engine.to_string_lossy().into_owned() };
    assert!(kernel::api::apply(&place, "-h", id, None, false).is_err());
    assert!(!seen.exists(), "the engine started with -h as the checkpoint");
    let said = kernel::api::apply(&place, "20261212-140301-120044/0", id, None, false);
    assert!(said.is_err(), "a plan for checkpoint 3 was applied for checkpoint 0: {said:?}");
    let log = fs::read_to_string(&seen).unwrap_or_default();
    assert!(!log.contains("--yes"), "{log}");
    fs::remove_dir_all(d).unwrap();
}

/// Test plan C1 and C2: `why` never shows a line of a secret file through a link to it, and reads nothing outside the
/// project, also through a link.
#[test]
#[cfg(unix)]
fn why_does_not_show_a_secret_through_a_link_or_read_outside() {
    let d = folder("why-link");
    fs::write(d.join("project/.env"), "TOKEN=abc123\n").unwrap();
    fs::write(d.join("outside.txt"), "far\n").unwrap();
    std::os::unix::fs::symlink(d.join("project/.env"), d.join("project/notes.txt")).unwrap();
    std::os::unix::fs::symlink(d.join("outside.txt"), d.join("project/out.txt")).unwrap();
    let place = Place { root: d.join("project"), data: Some(d.join("data")), engine: "no-such-engine".into() };
    let why = find("why").unwrap().run;
    if let Ok(said) = why(&place, &json!({"path": "notes.txt", "line": 1})) {
        assert!(!said.to_string().contains("abc123"), "{said}");
    }
    for p in ["../outside.txt", "out.txt"] {
        let e = why(&place, &json!({"path": p, "line": 1})).unwrap_err();
        assert!(e.contains("is not in this project"), "{p}: {e}");
    }
    fs::remove_dir_all(d).unwrap();
}

/// A folder with an engine that prints this for every command, as `quarter undo ... --json` would.
#[cfg(unix)]
fn stand_in(name: &str, says: &serde_json::Value) -> (PathBuf, Place) {
    let d = folder(name);
    let (engine, doc) = (d.join("engine.sh"), d.join("says.json"));
    fs::write(&doc, says.to_string()).unwrap();
    script(&engine, &format!("#!/bin/sh\ncat '{}'\nexit 0\n", doc.display()));
    let place = Place { root: d.join("project"), data: None, engine: engine.to_string_lossy().into_owned() };
    (d, place)
}

/// What a put-back leaves as it is has to be in the plan and in the answer after it, each with its reason.
#[test]
#[cfg(unix)]
fn a_put_back_names_what_it_does_not_restore() {
    let id = "0a2082332f82f3bc4ce85d15f968e510";
    let at = "20261212-140301-120044/3";
    let doc = json!({
        "format": 1, "plan": id, "checkpoint": at, "applied": false, "refused": null, "backup": null,
        "version": {"checkpoint": at, "kind": "turn", "label": "", "created": "2026-12-12T14:03:01+00:00", "turn": null},
        "steps": [{"path": "src/main.rs", "action": "restore", "mode": "100644", "sha": "aa11", "now": "bb22", "turn": null}],
        "done": [], "failed": [], "not_restorable": [{"path": "big.bin", "reason": "over 10 MB", "state": "changed"}],
        "warnings": [], "changed_after_last_checkpoint": false, "unfinished": null, "kept": [{"path": "own.txt", "why": "changed since"}]
    });
    let (d, place) = stand_in("stays", &doc);
    let plan = (find("put-back").unwrap().run)(&place, &json!({"checkpoint": at})).unwrap();
    assert_eq!(plan["not_restorable"], json!([{"path": "big.bin", "reason": "over 10 MB", "state": "changed"}]), "{plan}");
    assert_eq!(plan["kept"], json!([{"path": "own.txt", "why": "changed since"}]), "{plan}");
    assert!(plan["note"].as_str().unwrap().contains("permissions"), "{plan}");
    fs::remove_dir_all(d).unwrap();
}

/// After the put-back: a plan first, and with `--yes` the same document as done.
#[test]
#[cfg(unix)]
fn an_applied_put_back_names_what_it_did_not_restore() {
    let id = "0a2082332f82f3bc4ce85d15f968e510";
    let at = "20261212-140301-120044/3";
    let doc = |applied: bool| json!({
        "format": 1, "plan": id, "checkpoint": at, "applied": applied, "refused": null, "backup": null,
        "version": {"checkpoint": at, "kind": "turn", "label": "", "created": "2026-12-12T14:03:01+00:00", "turn": null},
        "steps": [{"path": "src/main.rs", "action": "restore", "mode": "100644", "sha": "aa11", "now": "bb22", "turn": null}],
        "done": if applied { json!(["src/main.rs"]) } else { json!([]) }, "failed": [],
        "not_restorable": [{"path": "big.bin", "reason": "over 10 MB", "state": "changed"}],
        "warnings": [], "changed_after_last_checkpoint": false, "unfinished": null, "kept": []
    });
    let (d, place) = stand_in("stays-after", &doc(false));
    fs::write(d.join("done.json"), doc(true).to_string()).unwrap();
    script(&d.join("engine.sh"), &format!("#!/bin/sh\ncase \"$*\" in *--yes*) cat '{0}/done.json';; *) cat '{0}/says.json'; exit 4;; esac\n", d.display()));
    let said = kernel::api::apply(&place, at, id, None, false).unwrap();
    assert_eq!((&said["applied"], &said["failed"]), (&json!(true), &json!([])), "{said}");
    assert_eq!(said["not_restorable"][0]["path"], "big.bin", "{said}");
    assert_eq!(said["not_restorable"][0]["reason"], "over 10 MB", "{said}");
    fs::remove_dir_all(d).unwrap();
}

/// "No files changed" and "not compared" are two answers.
#[test]
#[cfg(unix)]
fn changes_says_what_was_not_compared() {
    let doc = json!({
        "format": 1, "checkpoint": "a/0", "to": null, "created": "", "mode": "full", "files": [],
        "ignored_changes": [{"path": "build/", "change": "maybe changed"}],
        "not_covered": [{"path": "big.bin", "reason": "over 10 MB", "state": "not checked"}],
        "head": {"then": null, "now": null}, "notes": ["one folder was not read"], "unfinished": null
    });
    let (d, place) = stand_in("not-compared", &doc);
    let said = (find("changes").unwrap().run)(&place, &json!({"checkpoint": "a/0"})).unwrap();
    assert_eq!(said["files"], json!([]));
    assert_eq!(said["not_covered"][0]["state"], "not checked", "{said}");
    assert_eq!(said["ignored_changes"][0]["path"], "build/", "{said}");
    assert_eq!(said["notes"][0], "one folder was not read", "{said}");
    fs::remove_dir_all(d).unwrap();
}

/// Of what Git ignores, the part that was not copied is named when the checkpoint is taken and whenever it is used.
#[test]
#[cfg(unix)]
fn a_checkpoint_names_the_ignored_files_it_did_not_copy() {
    let at = "20261212-140301-120044/3";
    // One document that answers `checkpoint`, `review` and `undo` alike.
    let doc = json!({
        "format": 1, "checkpoint": at, "skipped": [], "to": null, "created": "", "mode": "full", "files": [], "head": {"then": null, "now": null}, "unfinished": null,
        "plan": "0a2082332f82f3bc4ce85d15f968e510", "applied": false, "refused": null, "backup": null,
        "version": {"checkpoint": at, "kind": "turn", "label": "", "created": "2026-12-12T14:03:01+00:00", "turn": null},
        "steps": [], "done": [], "failed": [], "not_restorable": [], "warnings": [], "changed_after_last_checkpoint": false, "kept": []
    });
    let (d, mut place) = stand_in("not-copied", &doc);
    place.data = Some(d.join("data"));
    let root = d.join("project");
    assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(&root).status().unwrap().success());
    fs::write(root.join(".gitignore"), "node_modules/\n.env\n").unwrap();
    fs::write(root.join(".env"), "A=1\n").unwrap();
    fs::create_dir_all(root.join("node_modules")).unwrap();
    fs::write(root.join("node_modules/a.js"), "1\n").unwrap();
    let taken = (find("checkpoint").unwrap().run)(&place, &json!({})).unwrap();
    assert_eq!(taken["ignored_files_copied"], 1, "{taken}");
    let later = ["changes", "put-back"].map(|c| (find(c).unwrap().run)(&place, &json!({"checkpoint": at})).unwrap());
    for said in [&taken, &later[0], &later[1]] {
        assert_eq!(said["ignored_not_copied"], json!([{"path": "node_modules/", "reason": "not copied: run your package manager's install again"}]), "{said}");
    }
    fs::remove_dir_all(d).unwrap();
}

/// The same in a review, in each of its formats: only a file that the checkpoint does not hold changed.
#[test]
#[cfg(unix)]
fn a_review_says_what_was_not_compared() {
    let doc = json!({
        "format": 1, "checkpoint": "a/0", "to": null, "created": "", "mode": "full", "files": [],
        "ignored_changes": [{"path": "build/", "change": "maybe changed"}],
        "not_covered": [{"path": "big.bin", "reason": "over 10 MB", "state": "changed"}, {"path": "same.bin", "reason": "over 10 MB", "state": "unchanged"}],
        "head": {"then": null, "now": null}, "notes": [], "unfinished": null
    });
    let (d, place) = stand_in("review-gaps", &doc);
    let run = find("review").unwrap().run;
    let said = run(&place, &json!({"checkpoint": "a/0"})).unwrap();
    let open = said["not_checked"].to_string();
    assert!(open.contains("big.bin (changed; over 10 MB)") && open.contains("build/ (maybe changed)") && !open.contains("same.bin"), "{said}");
    for format in ["text", "record", "page"] {
        let said = run(&place, &json!({"checkpoint": "a/0", "format": format})).unwrap();
        assert!(said["text"].as_str().unwrap().contains("big.bin"), "{format}: {said}");
    }
    fs::remove_dir_all(d).unwrap();
}

/// A changed binary, a file over the limit and a settings file have no lines to show. That is not "no lines changed".
#[test]
#[cfg(unix)]
fn diff_says_why_a_file_has_no_lines() {
    for (kind, withheld, want) in [("binary", None, "binary"), ("too_big", None, "too big"), ("settings", Some("values of .env"), "values of .env"), ("new_kind", None, "not checked")] {
        let doc = json!({"format": 1, "path": "a.x", "status": "modified", "kind": kind, "sizes": {"then": 10, "now": 2048}, "hunks": [], "withheld": withheld, "reason": null});
        let (d, place) = stand_in(&format!("no-lines-{kind}"), &doc);
        let said = (find("diff").unwrap().run)(&place, &json!({"checkpoint": "a/0", "path": "a.x"})).unwrap();
        assert!(said["diff"].is_null(), "{said}");
        assert!(said["why_no_lines"].as_str().unwrap().contains(want), "{said}");
        assert_eq!((&said["size_then"], &said["size_now"]), (&json!(10), &json!(2048)), "{said}");
        fs::remove_dir_all(d).unwrap();
    }
    let line = json!({"op": "+", "old": null, "new": 1, "text": "int a;"});
    let doc = json!({"format": 1, "path": "a.c", "status": "modified", "kind": "text", "hunks": [{"old_start": 0, "old_lines": 0, "new_start": 1, "new_lines": 1, "lines": [line]}], "withheld": null, "reason": null});
    let (d, place) = stand_in("lines", &doc);
    let said = (find("diff").unwrap().run)(&place, &json!({"checkpoint": "a/0", "path": "a.c"})).unwrap();
    assert_eq!(said["diff"], "@@ -0,0 +1,1 @@\n+int a;\n", "{said}");
    assert!(said["why_no_lines"].is_null(), "{said}");
    fs::remove_dir_all(d).unwrap();
}

//! Golden-shaped JSON, built by the test in the shapes of quarter-cli `tests/undo-json/*.json`
//! (branch undo-app), written to a temp folder, read back and parsed. No fixture is checked in.

use std::fs;
use std::path::PathBuf;

use kernel::sessions::{FileState, NotApprovable, PersonApproval, PutBackPlanView, SessionDetail, SessionsView};
use kernel::undo::{self, CheckpointKind, ContractError, StepAction};
use serde_json::{json, Value};

struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("kernel-test-{}-{name}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    /// Write the document as the CLI prints it (indented), and read it back.
    fn round_trip(&self, file: &str, v: &Value) -> String {
        let path = self.0.join(file);
        fs::write(&path, serde_json::to_string_pretty(v).unwrap()).unwrap();
        fs::read_to_string(&path).unwrap()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const S1: &str = "20261212-140301-120044";
const S2: &str = "20261212-090000-000001";
const HEAD: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d";
const PLAN_ID: &str = "0a2082332f82f3bc4ce85d15f968e510";

fn cp(session: &str, n: u32, kind: &str, label: &str, bytes: u64, fc: Value) -> Value {
    json!({"n": n, "ref": format!("refs/quarter/undo/{session}/{n}"), "kind": kind, "label": label,
           "created": format!("2026-12-12T14:0{n}:01.120044+00:00"), "head": HEAD, "mode": "stat",
           "bytes": bytes, "files_changed": fc})
}

fn sessions_doc(counts: bool, damaged: bool, unfinished: Value) -> Value {
    let c = |n: u64| if counts { json!(n) } else { Value::Null };
    json!({
        "format": 1, "root": "/home/dev/project", "worktree": null,
        // Older session first on purpose: the view sorts newest first.
        "sessions": [
            {"session": S2, "agent": false, "worktree": null,
             "started": "2026-12-12T09:00:00.000001+00:00", "last": "2026-12-12T09:05:00+00:00",
             "turns": 1, "bytes": 19, "files_changed": c(1),
             "checkpoints": [cp(S2, 0, "start", "by hand", 0, Value::Null), cp(S2, 1, "mark", "after a", 19, c(1))]},
            {"session": S1, "agent": true, "worktree": null,
             "started": "2026-12-12T14:03:01.120044+00:00", "last": "2026-12-12T14:40:12.004211+00:00",
             "turns": 2, "bytes": 1_258_291, "files_changed": c(3),
             "checkpoints": [cp(S1, 0, "start", "", 19, Value::Null), cp(S1, 1, "turn", "turn 1", 27, c(1)),
                             cp(S1, 2, "turn", "turn 2", 29, c(2))]}
        ],
        "damaged": if damaged { json!([{"ref": "refs/quarter/undo/20261201-090000-000000/0",
                                        "reason": "the checkpoint's record is damaged"}]) } else { json!([]) },
        "unfinished": unfinished
    })
}

fn review_doc() -> Value {
    json!({
        "format": 1, "checkpoint": format!("{S1}/0"), "to": null,
        "created": "2026-12-12T14:03:01.120044+00:00", "mode": "stat",
        "files": [
            {"path": "src/main.rs", "status": "modified", "added": 3, "deleted": 1, "lens": []},
            {"path": "config/app.json", "status": "modified", "added": 1, "deleted": 1,
             "lens": ["keys changed: timeout"]},
            {"path": "assets/logo.png", "status": "added", "added": null, "deleted": null, "lens": []},
            {"path": "old.txt", "status": "deleted", "added": 0, "deleted": 4, "lens": []},
            {"path": "na\\xffme.txt", "path_bytes": "bmH/bWUudHh0", "status": "added", "added": 1, "deleted": 0}
        ],
        "ignored_changes": [{"path": "target/debug/app", "change": "changed"}],
        "not_covered": [{"path": "data/big.parquet", "reason": "over the size cap", "state": "maybe changed"}],
        "head": {"then": HEAD, "now": HEAD},
        "notes": [],
        "unfinished": null
    })
}

fn plan_doc(limited: bool) -> Value {
    let turn1 = json!({"checkpoint": format!("{S1}/1"), "kind": "turn", "label": "turn 1",
                       "created": "2026-12-12T14:01:01+00:00"});
    json!({
        "format": 1, "plan": PLAN_ID, "checkpoint": format!("{S1}/0"), "applied": false, "refused": null,
        "backup": null,
        "version": {"checkpoint": format!("{S1}/0"), "kind": "start", "label": "",
                    "created": "2026-12-12T14:03:01+00:00", "turn": null},
        "steps": [
            {"path": "src/main.rs", "action": "restore", "mode": "100644", "sha": "aa11", "now": "bb22", "turn": null},
            {"path": "assets/logo.png", "action": "delete", "mode": "", "sha": "", "now": "cc33"},
            {"path": "old.txt", "action": "recreate", "mode": "100644", "sha": "dd44", "now": "", "turn": turn1}
        ],
        "done": [], "failed": [],
        "not_restorable": [{"path": "data/big.parquet", "reason": "not stored: over the size cap",
                            "state": "maybe changed"}],
        "warnings": [],
        "limited_to_paths": limited,
        "turns_undone": [turn1, {"checkpoint": format!("{S1}/2"), "kind": "turn", "label": "turn 2",
                                 "created": "2026-12-12T14:02:01+00:00"}],
        "turns_restored": [],
        "changed_after_last_checkpoint": true,
        "takes_back_an_undo": false, "finishes_an_undo": false,
        "unfinished": null, "kept": []
    })
}

#[test]
fn sessions_list_newest_first_with_labels() {
    let t = Tmp::new("list");
    let text = t.round_trip("sessions-counts.json", &sessions_doc(true, false, Value::Null));
    let s = undo::parse_sessions(&text).unwrap();
    assert_eq!(s.sessions[1].checkpoints[2].kind, CheckpointKind::Turn);
    let v = SessionsView::from_contract(&s);
    assert_eq!(v.rows.len(), 2);
    assert_eq!(v.rows[0].id, S1, "newest first");
    assert_eq!(v.rows[0].source, "Agent session");
    assert_eq!(v.rows[0].turns_label, "2 turns");
    assert_eq!(v.rows[0].files_label, "3 files changed");
    assert_eq!(v.rows[0].size_label, "1.2 MB");
    assert_eq!(v.rows[0].start_checkpoint.as_deref(), Some(&*format!("{S1}/0")));
    assert_eq!(v.rows[1].source, "By hand");
    assert_eq!(v.rows[1].files_label, "1 file changed");
    assert_eq!(v.agent_rows().count(), 1);
    assert!(v.banner.is_none() && v.damaged.is_empty() && v.empty_text.is_none());
}

#[test]
fn sessions_without_counts_say_not_counted() {
    let t = Tmp::new("nocounts");
    let s = undo::parse_sessions(&t.round_trip("sessions.json", &sessions_doc(false, false, Value::Null))).unwrap();
    let v = SessionsView::from_contract(&s);
    assert!(v.rows.iter().all(|r| r.files_changed.is_none() && r.files_label == "files not counted"));
}

#[test]
fn empty_damaged_and_unfinished() {
    let t = Tmp::new("states");
    let empty = json!({"format": 1, "root": "/r", "worktree": null, "sessions": [], "damaged": [], "unfinished": null});
    let v = SessionsView::from_contract(&undo::parse_sessions(&t.round_trip("empty.json", &empty)).unwrap());
    assert!(v.rows.is_empty() && v.empty_text.is_some());

    let v = SessionsView::from_contract(
        &undo::parse_sessions(&t.round_trip("damaged.json", &sessions_doc(false, true, Value::Null))).unwrap(),
    );
    assert_eq!(v.damaged.len(), 1);
    assert!(v.damaged[0].ends_with("the checkpoint's record is damaged"));

    let unfinished = json!({"state": "stopped", "backup": format!("{S1}/3"), "to": format!("{S1}/0"), "files": 4,
        "done": ["f0.txt", "f1.txt"], "open": ["f2.txt", "f3.txt"], "changed": [], "unread": [],
        "aside": [{"path": "f0.txt", "name": "f0.txt.quarter-undo-abc123"}], "temporary": [],
        "finish": "quarter undo --finish --yes", "take_back": format!("quarter undo {S1}/3 --yes")});
    let v = SessionsView::from_contract(
        &undo::parse_sessions(&t.round_trip("unfinished.json", &sessions_doc(false, false, unfinished))).unwrap(),
    );
    let b = v.banner.unwrap();
    assert_eq!(b.text, "An undo stopped halfway: 2 of 4 file(s) are done.");
    assert!(!b.running);
    assert_eq!(b.finish_command.as_deref(), Some("quarter undo --finish --yes"));
}

#[test]
fn session_detail_files_with_states() {
    let t = Tmp::new("detail");
    let s = undo::parse_sessions(&t.round_trip("s.json", &sessions_doc(true, false, Value::Null))).unwrap();
    let r = undo::parse_review(&t.round_trip("review.json", &review_doc())).unwrap();
    let agent = s.sessions.iter().find(|x| x.agent).unwrap();
    let d = SessionDetail::new(agent, &r);
    assert_eq!(d.checkpoints.len(), 3);
    assert_eq!(d.checkpoints[1].name, format!("{S1}/1"));
    assert_eq!(d.to, "now");
    assert!(!d.head_moved);
    // Tracked first, in path order; then ignored; then not covered.
    let states: Vec<String> = d.files.iter().map(|f| format!("{} {}", f.path, f.state.label())).collect();
    assert_eq!(
        states,
        [
            "assets/logo.png added",
            "config/app.json modified",
            "na\\xffme.txt added",
            "old.txt deleted",
            "src/main.rs modified",
            "target/debug/app ignored, changed",
            "data/big.parquet not covered, maybe changed",
        ]
    );
    assert_eq!(d.files[0].lines_label, "binary");
    assert_eq!(d.files[4].lines_label, "+3 -1");
    assert_eq!(d.files[1].lens, ["keys changed: timeout"]);
    assert_eq!(d.files[2].path_bytes.as_deref(), Some("bmH/bWUudHh0"));
    assert!(matches!(d.files[6].state, FileState::NotCovered { .. }) && !d.files[6].state.restorable());
    assert_eq!(d.summary(), "5 files changed, 1 ignored changed, 1 not covered");
}

#[test]
fn put_back_plan_is_a_plan_until_a_person_approves() {
    let t = Tmp::new("plan");
    let p = undo::parse_plan(&t.round_trip("plan.json", &plan_doc(false))).unwrap();
    assert_eq!(p.steps[0].turn, Some(None), "null turn: before the first turn");
    assert_eq!(p.steps[1].turn, None, "absent turn: not looked up");
    assert_eq!(p.steps[1].action, StepAction::Delete);
    let v = PutBackPlanView::from_contract(&p);
    assert_eq!(v.title, format!("Put files back as {S1}/0 (start) recorded them."));
    assert_eq!((v.deletes.len(), v.replaces.len(), v.creates.len()), (1, 1, 1));
    assert_eq!(v.creates[0].from_turn.as_deref(), Some(&*format!("{S1}/1 (turn 1)")));
    assert_eq!(v.confirm_names(), ["assets/logo.png", "src/main.rs", "old.txt"], "deletes first");
    assert_eq!(v.stays.len(), 1);
    assert_eq!(v.turns_undone.len(), 2);

    let req = v.approval_request(&[]).unwrap();
    // No approval, a wrong plan id, or no system confirm: nothing to run.
    assert!(req.approve(&PersonApproval { plan_id: PLAN_ID.into(), confirmed: false }).is_none());
    assert!(req.approve(&PersonApproval { plan_id: "f".repeat(32), confirmed: true }).is_none());
    let ok = req.approve(&PersonApproval { plan_id: PLAN_ID.into(), confirmed: true }).unwrap();
    assert_eq!(ok.args, ["undo", &format!("{S1}/0"), "--yes", "--plan", PLAN_ID, "--json"]);
}

#[test]
fn plan_not_approvable_cases() {
    let t = Tmp::new("notok");
    let limited = PutBackPlanView::from_contract(&undo::parse_plan(&t.round_trip("l.json", &plan_doc(true))).unwrap());
    assert_eq!(limited.approval_request(&[]), Err(NotApprovable::PathsMissing));
    let req = limited.approval_request(&["src/main.rs".to_string()]).unwrap();
    let ok = req.approve(&PersonApproval { plan_id: PLAN_ID.into(), confirmed: true }).unwrap();
    assert_eq!(ok.args[ok.args.len() - 2..], ["--".to_string(), "src/main.rs".to_string()]);

    let mut doc = plan_doc(false);
    doc["steps"] = json!([]);
    let empty = PutBackPlanView::from_contract(&undo::parse_plan(&t.round_trip("e.json", &doc)).unwrap());
    assert_eq!(empty.approval_request(&[]), Err(NotApprovable::NothingToDo));

    let mut doc = plan_doc(false);
    doc["refused"] = json!("the plan changed: a file in it was edited");
    let refused = PutBackPlanView::from_contract(&undo::parse_plan(&t.round_trip("r.json", &doc)).unwrap());
    assert!(matches!(refused.approval_request(&[]), Err(NotApprovable::Refused(_))));

    // Test plan B1 to B3: an applied plan, a bad plan id, and a checkpoint that the engine would read as an option.
    let mut doc = plan_doc(false);
    doc["applied"] = json!(true);
    let applied = PutBackPlanView::from_contract(&undo::parse_plan(&t.round_trip("a.json", &doc)).unwrap());
    assert_eq!(applied.approval_request(&[]), Err(NotApprovable::AlreadyApplied));
    let mut bad = PutBackPlanView::from_contract(&undo::parse_plan(&t.round_trip("b.json", &plan_doc(false))).unwrap());
    bad.plan_id = "--yes".into();
    assert_eq!(bad.approval_request(&[]), Err(NotApprovable::BadPlanId));
    let mut doc = plan_doc(false);
    doc["checkpoint"] = json!("--allow-any-commit");
    let option = PutBackPlanView::from_contract(&undo::parse_plan(&t.round_trip("o.json", &doc)).unwrap());
    assert_eq!(option.approval_request(&[]), Err(NotApprovable::BadCheckpoint), "a checkpoint that is an option went to the engine before --yes");
}

#[test]
fn unknown_format_error_and_new_fields() {
    let t = Tmp::new("formats");
    let mut doc = sessions_doc(false, false, Value::Null);
    doc["format"] = json!(2);
    assert!(matches!(
        undo::parse_sessions(&t.round_trip("f2.json", &doc)),
        Err(ContractError::UnknownFormat { got: Some(2), .. })
    ));

    let err = json!({"format": 1, "error": {"kind": "busy", "message": "another undo is running in this folder"}});
    assert!(matches!(undo::parse_review(&t.round_trip("err.json", &err)), Err(ContractError::Engine { kind, .. }) if kind == "busy"));

    // A new field and a new kind do not break the reader.
    let mut doc = sessions_doc(false, false, Value::Null);
    doc["something_new"] = json!(true);
    doc["sessions"][0]["checkpoints"][0]["kind"] = json!("snapshot");
    let s = undo::parse_sessions(&t.round_trip("new.json", &doc)).unwrap();
    assert_eq!(s.sessions[0].checkpoints[0].kind, CheckpointKind::Unknown);

    let mut bad = plan_doc(false);
    bad["plan"] = json!("not-an-id");
    assert!(matches!(undo::parse_plan(&t.round_trip("bad.json", &bad)), Err(ContractError::BadPlanId(_))));
}

#[test]
fn version_check_refuses_other_formats() {
    let t = Tmp::new("version");
    let mut doc = json!({"format": 1, "version": "0.2.0.dev1",
        "formats": {"error": 1, "sessions": 1, "review": 1, "show": 1, "plan": 1, "hooks": 1},
        "git": "2.47.0", "python": "3.13.1"});
    let v = undo::parse_version(&t.round_trip("v.json", &doc)).unwrap();
    assert!(v.check().is_ok());
    doc["formats"]["plan"] = json!(2);
    let v = undo::parse_version(&t.round_trip("v2.json", &doc)).unwrap();
    assert!(matches!(v.check(), Err(ContractError::UnknownFormat { what: "plan", .. })));
}

#[test]
fn read_commands_never_write() {
    use kernel::source::{plan_args, review_args, sessions_args};
    assert_eq!(sessions_args("/r", true), ["undo", "sessions", "--repo", "/r", "--json", "--counts"]);
    assert_eq!(review_args("/r", "S/0", None), ["undo", "review", "S/0", "--repo", "/r", "--json"]);
    let p = plan_args("/r", "S/0", &["a.txt".to_string()]);
    assert_eq!(p, ["undo", "S/0", "--repo", "/r", "--json", "--", "a.txt"]);
    for a in [sessions_args("/r", false), review_args("/r", "S/0", Some("S/1")), p] {
        assert!(!a.iter().any(|x| x == "--yes" || x == "--values" || x == "--allow-any-commit"));
    }
}

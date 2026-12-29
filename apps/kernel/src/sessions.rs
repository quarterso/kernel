//! The "Agent sessions" view model: the first view of Kernel.
//!
//! Three screens, no UI toolkit: the sessions list, one session (its checkpoints and the files that
//! changed, each with a state), and the put-back plan. A plan is only ever shown here. Writing it
//! needs a person: see [`PutBackPlanView::approval_request`] and [`ApprovedPutBack`].

use crate::undo::{
    CheckpointKind, FileStatus, Plan, Review, Session, Sessions, StepAction, TurnLine, Unfinished, UnfinishedState,
};

use crate::vault::{Change, Copies, Difference};

/// Bytes as a person reads them: 0 B, 19 B, 1.2 KB, 3.4 MB.
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1024.0;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", UNITS[i])
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

// ---------- the sessions list

#[derive(Debug, Clone, PartialEq)]
pub struct SessionRow {
    pub id: String,
    /// "Agent session" or "By hand".
    pub source: &'static str,
    pub agent: bool,
    pub started: String,
    pub last: String,
    pub turns: u32,
    pub turns_label: String,
    /// None when the CLI was not asked for counts.
    pub files_changed: Option<u64>,
    pub files_label: String,
    pub size_label: String,
    pub checkpoints: usize,
    pub worktree: Option<String>,
    /// The checkpoint a whole-session put-back goes to: its first one (`SESSION/0` as a rule).
    pub start_checkpoint: Option<String>,
}

/// The band under the top bar while an undo is unfinished.
#[derive(Debug, Clone, PartialEq)]
pub struct UnfinishedBanner {
    pub text: String,
    pub running: bool,
    /// The two ways out. Each shows its plan first; neither runs from here.
    pub finish_command: Option<String>,
    pub take_back_command: Option<String>,
}

impl UnfinishedBanner {
    pub fn from_contract(u: &Unfinished) -> Self {
        let running = u.state == UnfinishedState::Running;
        let text = if running {
            "An undo is running in this folder now.".to_string()
        } else if u.open.is_empty() {
            format!("An undo ended before it could clean up. All its {} file(s) are done.", u.files)
        } else {
            format!("An undo stopped halfway: {} of {} file(s) are done.", u.done.len(), u.files)
        };
        UnfinishedBanner { text, running, finish_command: u.finish.clone(), take_back_command: u.take_back.clone() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionsView {
    pub root: String,
    pub worktree: Option<String>,
    /// Newest first.
    pub rows: Vec<SessionRow>,
    /// One line per damaged record. Its checkpoint is not in any row.
    pub damaged: Vec<String>,
    pub banner: Option<UnfinishedBanner>,
    /// What to show when there are no rows.
    pub empty_text: Option<&'static str>,
}

impl SessionsView {
    pub fn from_contract(s: &Sessions) -> Self {
        let mut rows: Vec<SessionRow> = s.sessions.iter().map(session_row).collect();
        // Session ids are timestamps (YYYYMMDD-HHMMSS-micro): newest first is descending order.
        rows.sort_by(|a, b| b.id.cmp(&a.id));
        let empty_text = rows.is_empty().then_some(
            "No sessions yet. Run `quarter undo start` before an agent works, or add the hooks in Settings.",
        );
        SessionsView {
            root: s.root.clone(),
            worktree: s.worktree.clone(),
            rows,
            damaged: s.damaged.iter().map(|d| format!("{}: {}", d.git_ref, d.reason)).collect(),
            banner: s.unfinished.as_ref().map(UnfinishedBanner::from_contract),
            empty_text,
        }
    }

    pub fn agent_rows(&self) -> impl Iterator<Item = &SessionRow> {
        self.rows.iter().filter(|r| r.agent)
    }
}

fn session_row(s: &Session) -> SessionRow {
    SessionRow {
        id: s.session.clone(),
        source: if s.agent { "Agent session" } else { "By hand" },
        agent: s.agent,
        started: s.started.clone(),
        last: s.last.clone(),
        turns: s.turns,
        turns_label: plural(u64::from(s.turns), "turn", "turns"),
        files_changed: s.files_changed,
        files_label: match s.files_changed {
            Some(n) => plural(n, "file changed", "files changed"),
            None => "files not counted".to_string(),
        },
        size_label: human_bytes(s.bytes),
        checkpoints: s.checkpoints.len(),
        worktree: s.worktree.clone(),
        start_checkpoint: s.checkpoints.iter().min_by_key(|c| c.n).map(|c| c.name(&s.session)),
    }
}

// ---------- one session

#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointRow {
    pub name: String,
    pub kind: CheckpointKind,
    pub kind_label: &'static str,
    pub label: String,
    pub created: String,
    pub files_changed: Option<u64>,
    pub size_label: String,
}

fn kind_label(k: CheckpointKind) -> &'static str {
    match k {
        CheckpointKind::Start => "start",
        CheckpointKind::Mark => "mark",
        CheckpointKind::Turn => "turn",
        CheckpointKind::Between => "between turns",
        CheckpointKind::Backup => "backup before an undo",
        CheckpointKind::Unknown => "other",
    }
}

/// The state of one file in the session view. Tracked changes, ignored files that changed, and what
/// the checkpoint does not hold are all listed: "not checked" never reads as "nothing changed".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileState {
    Added,
    Deleted,
    Modified,
    TypeChanged,
    /// Same content, other permissions. Shown, and never offered for a put-back.
    Permissions,
    /// A status this reader does not know; shown, never hidden.
    Other,
    /// In an ignored folder; `change` is `changed`, `maybe changed`, `added` or `removed`.
    Ignored { change: String },
    /// One side was not stored. `state` says what is known.
    NotCovered { state: String, reason: String },
}

impl FileState {
    pub fn label(&self) -> String {
        match self {
            FileState::Added => "added".into(),
            FileState::Deleted => "deleted".into(),
            FileState::Modified => "modified".into(),
            FileState::TypeChanged => "type changed".into(),
            FileState::Permissions => "only its permissions changed".into(),
            FileState::Other => "changed".into(),
            FileState::Ignored { change } => format!("ignored, {change}"),
            FileState::NotCovered { state, .. } => format!("not covered, {state}"),
        }
    }

    /// Can a put-back bring this file back? Only files the checkpoint stored.
    pub fn restorable(&self) -> bool {
        matches!(self, FileState::Added | FileState::Deleted | FileState::Modified | FileState::TypeChanged)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileRow {
    pub path: String,
    /// Set when the name is not UTF-8: the raw name in base64.
    pub path_bytes: Option<String>,
    pub state: FileState,
    /// "+3 -1", "binary", or "" for rows without lines.
    pub lines_label: String,
    pub lens: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionDetail {
    pub id: String,
    pub source: &'static str,
    pub checkpoints: Vec<CheckpointRow>,
    /// What the files were compared from and to ("now" for the working tree).
    pub from: Option<String>,
    pub to: String,
    /// Tracked changes first (path order), then ignored, then not covered.
    pub files: Vec<FileRow>,
    pub notes: Vec<String>,
    pub head_moved: bool,
    pub banner: Option<UnfinishedBanner>,
}

impl SessionDetail {
    pub fn new(session: &Session, review: &Review) -> Self {
        let mut cps: Vec<_> = session.checkpoints.iter().collect();
        cps.sort_by_key(|c| c.n);
        let checkpoints = cps
            .iter()
            .map(|c| CheckpointRow {
                name: c.name(&session.session),
                kind: c.kind,
                kind_label: kind_label(c.kind),
                label: c.label.clone(),
                created: c.created.clone(),
                files_changed: c.files_changed,
                size_label: human_bytes(c.bytes),
            })
            .collect();

        let mut tracked: Vec<FileRow> = review
            .files
            .iter()
            // A folder whose permissions changed is no file to look at.
            .filter(|f| !(f.status == FileStatus::Permissions && f.path.ends_with('/')))
            .map(|f| FileRow {
                path: f.path.clone(),
                path_bytes: f.path_bytes.clone(),
                state: match f.status {
                    FileStatus::Added => FileState::Added,
                    FileStatus::Deleted => FileState::Deleted,
                    FileStatus::Modified => FileState::Modified,
                    FileStatus::TypeChanged => FileState::TypeChanged,
                    FileStatus::Permissions => FileState::Permissions,
                    FileStatus::Unknown => FileState::Other,
                },
                lines_label: match (f.added, f.deleted) {
                    (Some(a), Some(d)) => format!("+{a} -{d}"),
                    _ if f.status == FileStatus::Permissions => "permissions".to_string(),
                    _ => "binary".to_string(),
                },
                lens: f.lens.clone(),
            })
            .collect();
        tracked.sort_by(|a, b| a.path.cmp(&b.path));
        let ignored = review.ignored_changes.iter().map(|i| FileRow {
            path: i.path.clone(),
            path_bytes: i.path_bytes.clone(),
            state: FileState::Ignored { change: i.change.clone() },
            lines_label: String::new(),
            lens: vec![],
        });
        let gaps = review.not_covered.iter().map(|g| FileRow {
            path: g.path.clone(),
            path_bytes: g.path_bytes.clone(),
            state: FileState::NotCovered { state: g.state.clone(), reason: g.reason.clone() },
            lines_label: String::new(),
            lens: vec![],
        });
        // An ignored folder can be in both lists: it is one row.
        let mut files: Vec<FileRow> = tracked.into_iter().chain(ignored).collect();
        for g in gaps {
            if !files.iter().any(|f| f.path == g.path) {
                files.push(g);
            }
        }

        SessionDetail {
            id: session.session.clone(),
            source: if session.agent { "Agent session" } else { "By hand" },
            checkpoints,
            from: review.checkpoint.clone(),
            to: review.to.clone().unwrap_or_else(|| "now".to_string()),
            files,
            notes: review.notes.clone(),
            head_moved: review.head.then != review.head.now,
            banner: review.unfinished.as_ref().map(UnfinishedBanner::from_contract),
        }
    }

    /// Takes over what the vault knows of ignored files. One that is the same as its copy is no change, and one
    /// that differs is named itself, not as the folder it is in. What the vault could not copy stays listed.
    pub fn name_kept(&mut self, copies: &Copies, kept: &[Difference]) {
        let covered = |path: &str| match path.strip_suffix('/') {
            Some(_) => copies.files.keys().any(|k| k.starts_with(path)),
            None => copies.files.contains_key(path),
        };
        self.files.retain(|f| !matches!(f.state, FileState::Ignored { .. } | FileState::NotCovered { .. }) || !covered(&f.path));
        self.files.extend(kept.iter().map(|d| FileRow {
            path: d.path.clone(),
            path_bytes: None,
            state: FileState::Ignored { change: match d.change { Change::Gone => "removed", Change::Changed => "changed", Change::Permissions => "only its permissions changed" }.into() },
            lines_label: "copied".into(),
            lens: vec![],
        }));
        for l in &copies.left {
            if !self.files.iter().any(|f| f.path == l.path) {
                let state = FileState::NotCovered { state: "not checked".into(), reason: l.reason.clone() };
                self.files.push(FileRow { path: l.path.clone(), path_bytes: None, state, lines_label: String::new(), lens: vec![] });
            }
        }
    }

    pub fn count(&self, pred: impl Fn(&FileState) -> bool) -> usize {
        self.files.iter().filter(|f| pred(&f.state)).count()
    }

    /// "3 changed, 1 ignored changed, 1 not covered".
    pub fn summary(&self) -> String {
        let tracked = self.count(FileState::restorable) + self.count(|s| matches!(s, FileState::Other | FileState::Permissions));
        let ignored = self.count(|s| matches!(s, FileState::Ignored { .. }));
        let gaps = self.count(|s| matches!(s, FileState::NotCovered { .. }));
        let mut parts = match tracked {
            0 => vec!["No files changed".to_string()],
            n => vec![plural(n as u64, "file changed", "files changed")],
        };
        if ignored > 0 {
            parts.push(format!("{ignored} ignored changed"));
        }
        if gaps > 0 {
            parts.push(format!("{gaps} not covered"));
        }
        parts.join(", ")
    }
}

// ---------- the put-back plan

#[derive(Debug, Clone, PartialEq)]
pub struct PlanStepRow {
    pub path: String,
    pub path_bytes: Option<String>,
    pub action: StepAction,
    /// "delete", "replace", "create again".
    pub verb: &'static str,
    /// Which turn this file's version is from, when the CLI knew.
    pub from_turn: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StayRow {
    pub path: String,
    pub reason: String,
    pub state: String,
}

/// Why a plan cannot be offered for approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotApprovable {
    NothingToDo,
    AlreadyApplied,
    Refused(String),
    /// The plan was made for some paths only; the same paths must go with it.
    PathsMissing,
    BadPlanId,
    /// The checkpoint is empty or begins with a dash, which the engine would read as an option.
    BadCheckpoint,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PutBackPlanView {
    pub plan_id: String,
    pub checkpoint: String,
    /// "Put files back as SESSION/N (turn 1) recorded them."
    pub title: String,
    /// Deletes first, as the confirm window names them, then replaces, then creates.
    pub deletes: Vec<PlanStepRow>,
    pub replaces: Vec<PlanStepRow>,
    pub creates: Vec<PlanStepRow>,
    pub other_steps: Vec<PlanStepRow>,
    /// What stays as it is, and why.
    pub stays: Vec<StayRow>,
    pub warnings: Vec<String>,
    pub turns_undone: Vec<String>,
    pub turns_restored: Vec<String>,
    pub limited_to_paths: bool,
    pub changed_after_last_checkpoint: Option<bool>,
    pub takes_back_an_undo: bool,
    pub finishes_an_undo: bool,
    pub applied: bool,
    pub refused: Option<String>,
}

fn turn_text(t: &TurnLine) -> String {
    if t.label.is_empty() {
        format!("{} ({})", t.checkpoint, t.kind)
    } else {
        format!("{} ({})", t.checkpoint, t.label)
    }
}

impl PutBackPlanView {
    pub fn from_contract(p: &Plan) -> Self {
        let mut deletes = vec![];
        let mut replaces = vec![];
        let mut creates = vec![];
        let mut other_steps = vec![];
        for s in &p.steps {
            let row = |verb| PlanStepRow {
                path: s.path.clone(),
                path_bytes: s.path_bytes.clone(),
                action: s.action,
                verb,
                from_turn: s.turn.clone().flatten().map(|t| turn_text(&t)),
            };
            match s.action {
                StepAction::Delete => deletes.push(row("delete")),
                StepAction::Restore => replaces.push(row("replace")),
                StepAction::Recreate => creates.push(row("create again")),
                StepAction::Unknown => other_steps.push(row("unknown step")),
            }
        }
        let v = &p.version;
        let what = if v.label.is_empty() { v.kind.clone() } else { v.label.clone() };
        let title = if what.is_empty() {
            format!("Put files back as {} recorded them.", v.checkpoint)
        } else {
            format!("Put files back as {} ({what}) recorded them.", v.checkpoint)
        };
        PutBackPlanView {
            plan_id: p.plan.clone(),
            checkpoint: p.checkpoint.clone(),
            title,
            deletes,
            replaces,
            creates,
            other_steps,
            stays: p
                .not_restorable
                .iter()
                .map(|n| StayRow { path: n.path.clone(), reason: n.reason.clone(), state: n.state.clone() })
                .collect(),
            warnings: p.warnings.clone(),
            turns_undone: p.turns_undone.iter().map(turn_text).collect(),
            turns_restored: p.turns_restored.iter().map(turn_text).collect(),
            limited_to_paths: p.limited_to_paths,
            changed_after_last_checkpoint: p.changed_after_last_checkpoint,
            takes_back_an_undo: p.takes_back_an_undo,
            finishes_an_undo: p.finishes_an_undo,
            applied: p.applied,
            refused: p.refused.clone(),
        }
    }

    pub fn step_count(&self) -> usize {
        self.deletes.len() + self.replaces.len() + self.creates.len() + self.other_steps.len()
    }

    /// The first five files, deletes first: what the system confirm window names.
    pub fn confirm_names(&self) -> Vec<&str> {
        self.deletes
            .iter()
            .chain(&self.replaces)
            .chain(&self.creates)
            .chain(&self.other_steps)
            .take(5)
            .map(|r| r.path.as_str())
            .collect()
    }

    /// Ask a person. This writes nothing: it is the request the app shows, with the exact
    /// command that would run once a person approves it. `paths` must be the same paths the plan
    /// was made for when it was limited to some paths.
    pub fn approval_request(&self, paths: &[String]) -> Result<ApprovalRequest, NotApprovable> {
        if self.applied {
            return Err(NotApprovable::AlreadyApplied);
        }
        if let Some(why) = &self.refused {
            return Err(NotApprovable::Refused(why.clone()));
        }
        if self.step_count() == 0 {
            return Err(NotApprovable::NothingToDo);
        }
        if !crate::undo::is_plan_id(&self.plan_id) {
            return Err(NotApprovable::BadPlanId);
        }
        if self.checkpoint.is_empty() || self.checkpoint.starts_with('-') {
            return Err(NotApprovable::BadCheckpoint);
        }
        if self.limited_to_paths && paths.is_empty() {
            return Err(NotApprovable::PathsMissing);
        }
        Ok(ApprovalRequest {
            plan_id: self.plan_id.clone(),
            checkpoint: self.checkpoint.clone(),
            paths: if self.limited_to_paths { paths.to_vec() } else { vec![] },
            names: self.confirm_names().iter().map(|s| s.to_string()).collect(),
            steps: self.step_count(),
        })
    }
}

/// A plan waiting for a person. It carries no way to write; only [`ApprovalRequest::approve`]
/// with a [`PersonApproval`] yields the command.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalRequest {
    pub plan_id: String,
    pub checkpoint: String,
    pub paths: Vec<String>,
    /// What the confirm window names (first five, deletes first).
    pub names: Vec<String>,
    pub steps: usize,
}

/// Proof that a person said yes in the app. Built only by the UI layer, from a real click in the
/// plan window that lists every file; never from an agent, a file or an MCP call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonApproval {
    pub plan_id: String,
    /// The person pressed the put-back button (the default is Cancel).
    pub confirmed: bool,
}

/// An approved put-back: the exact argv, always `--yes --plan ID`, never `--yes` alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedPutBack {
    pub args: Vec<String>,
}

impl ApprovalRequest {
    pub fn approve(&self, yes: &PersonApproval) -> Option<ApprovedPutBack> {
        if !yes.confirmed || yes.plan_id != self.plan_id {
            return None;
        }
        let mut args: Vec<String> =
            ["undo", &self.checkpoint, "--yes", "--plan", &self.plan_id, "--json"].iter().map(|s| s.to_string()).collect();
        if !self.paths.is_empty() {
            args.push("--".into());
            args.extend(self.paths.iter().cloned());
        }
        Some(ApprovedPutBack { args })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{Kept, Left};

    #[test]
    fn what_was_not_copied_is_never_hidden() {
        let row = |path: &str, state| FileRow { path: path.into(), path_bytes: None, state, lines_label: String::new(), lens: vec![] };
        let gap = |p: &str| row(p, FileState::NotCovered { state: "ignored".into(), reason: "ignored folder".into() });
        let mut d = SessionDetail { id: "s".into(), source: "", checkpoints: vec![], from: None, to: "now".into(), files: vec![row("a.c", FileState::Modified), gap("dist/"), gap("node_modules/"), gap("big.iso")], notes: vec![], head_moved: false, banner: None };
        let mut copies = Copies::default();
        let kept = Kept { size: 1, modified_ms: 0, sha256: String::new(), mode: None, database: false };
        copies.files.insert("dist/app.js".into(), kept.clone());
        copies.files.insert("dist/same.js".into(), kept);
        copies.left = vec![Left { path: "big.iso".into(), reason: "over 64 MB".into() }, Left { path: "dist/huge.bin".into(), reason: "over 64 MB".into() }];
        let diff = [Difference { path: "dist/app.js".into(), change: Change::Gone, database: false, secret: false, size: 1 }];
        d.name_kept(&copies, &diff);
        assert_eq!(d.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a.c", "node_modules/", "big.iso", "dist/app.js", "dist/huge.bin"]);
    }
}

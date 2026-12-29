//! The undo JSON contract: what `quarter undo ... --json` prints (quarter-cli, branch undo-app,
//! `docs/undo/cli.md#json-output`, goldens in `tests/undo-json/`).
//!
//! Every object carries `format`. A reader asks `quarter undo version --json` first and refuses a
//! format it does not know. A new field does not raise the number, so unknown fields are ignored here,
//! and an unknown enum value reads as `Unknown` rather than failing the whole document.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// The format numbers this reader knows, by name, as `version --json` lists them.
pub const KNOWN_FORMATS: [(&str, u32); 5] = [("error", 1), ("sessions", 1), ("review", 1), ("show", 1), ("plan", 1)];

/// Why a document could not be read.
#[derive(Debug)]
pub enum ContractError {
    /// Not JSON, or not the shape of this format.
    Json(String),
    /// A format number this reader does not know. Refused, never guessed.
    UnknownFormat { what: &'static str, got: Option<u64>, known: u32 },
    /// The engine printed its error object (exit 2).
    Engine { kind: String, message: String },
    /// A plan identifier that is not 32 lowercase hex characters.
    BadPlanId(String),
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ContractError::Json(m) => write!(f, "not the expected JSON: {m}"),
            ContractError::UnknownFormat { what, got, known } => match got {
                Some(g) => write!(f, "{what} format {g} is not one this app reads (it reads {known})"),
                None => write!(f, "{what} has no format number"),
            },
            ContractError::Engine { kind, message } => write!(f, "quarter undo refused ({kind}): {message}"),
            ContractError::BadPlanId(id) => write!(f, "{id:?} is not a plan identifier"),
        }
    }
}

impl std::error::Error for ContractError {}

/// A field that may be absent (outer None) or null (inner None).
fn double_option<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

// ---------- version and error

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Version {
    pub format: u32,
    pub version: String,
    pub formats: BTreeMap<String, u32>,
    pub git: Option<String>,
    pub python: Option<String>,
}

impl Version {
    /// Refuse an engine whose formats differ from the ones this reader knows.
    pub fn check(&self) -> Result<(), ContractError> {
        for (name, known) in KNOWN_FORMATS {
            let got = self.formats.get(name).copied();
            if got != Some(known) {
                return Err(ContractError::UnknownFormat { what: name, got: got.map(u64::from), known });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct EngineErrorBody {
    pub kind: String,
    pub message: String,
}

// ---------- sessions --json

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Sessions {
    pub format: u32,
    pub root: String,
    pub worktree: Option<String>,
    pub sessions: Vec<Session>,
    #[serde(default)]
    pub damaged: Vec<Damaged>,
    pub unfinished: Option<Unfinished>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Session {
    pub session: String,
    /// True when an agent's hook started it. The agent's id is never given.
    pub agent: bool,
    pub worktree: Option<String>,
    pub started: String,
    pub last: String,
    pub turns: u32,
    pub bytes: u64,
    /// With `--counts`: files that differ from its first checkpoint to its last. Else null.
    pub files_changed: Option<u64>,
    pub checkpoints: Vec<Checkpoint>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CheckpointKind {
    Start,
    Mark,
    Turn,
    Between,
    Backup,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CaptureMode {
    Stat,
    Full,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Checkpoint {
    pub n: u32,
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub kind: CheckpointKind,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub created: String,
    pub head: Option<String>,
    pub mode: CaptureMode,
    pub bytes: u64,
    pub files_changed: Option<u64>,
}

impl Checkpoint {
    /// `SESSION/N`, the name every command takes.
    pub fn name(&self, session: &str) -> String {
        format!("{session}/{}", self.n)
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Damaged {
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub reason: String,
}

/// A row that names a path. `path_bytes` (base64) is there only when the name is not UTF-8.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct PathRow {
    pub path: String,
    #[serde(default)]
    pub path_bytes: Option<String>,
    #[serde(flatten)]
    pub rest: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum UnfinishedState {
    Running,
    Stopped,
    #[serde(other)]
    Unknown,
}

/// An undo that stopped halfway. Same object in `sessions`, `review` and the plan.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Unfinished {
    pub state: UnfinishedState,
    pub backup: Option<String>,
    pub to: Option<String>,
    pub files: u64,
    #[serde(default)]
    pub done: Vec<String>,
    #[serde(default)]
    pub open: Vec<String>,
    #[serde(default)]
    pub changed: Vec<String>,
    #[serde(default)]
    pub unread: Vec<String>,
    #[serde(default)]
    pub aside: Vec<Aside>,
    #[serde(default)]
    pub temporary: Vec<PathRow>,
    pub finish: Option<String>,
    pub take_back: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Aside {
    pub path: String,
    pub name: String,
    #[serde(default)]
    pub path_bytes: Option<String>,
}

// ---------- review --json

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Review {
    pub format: u32,
    /// `SESSION/N`; null when compared with the last commit.
    pub checkpoint: Option<String>,
    /// The second checkpoint; null means the working tree now.
    pub to: Option<String>,
    #[serde(default)]
    pub created: String,
    pub mode: CaptureMode,
    pub files: Vec<FileChange>,
    #[serde(default)]
    pub ignored_changes: Vec<IgnoredChange>,
    #[serde(default)]
    pub not_covered: Vec<NotCovered>,
    pub head: Head,
    #[serde(default)]
    pub notes: Vec<String>,
    pub unfinished: Option<Unfinished>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub enum FileStatus {
    #[serde(rename = "added")]
    Added,
    #[serde(rename = "deleted")]
    Deleted,
    #[serde(rename = "modified")]
    Modified,
    #[serde(rename = "type changed")]
    TypeChanged,
    /// The content is the same; who may read or run it is not. A put-back does not change that.
    #[serde(rename = "permissions")]
    Permissions,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct FileChange {
    pub path: String,
    #[serde(default)]
    pub path_bytes: Option<String>,
    pub status: FileStatus,
    /// Lines; null for a binary file.
    pub added: Option<u64>,
    pub deleted: Option<u64>,
    /// A closer look from another Quarter tool (key names, schema changes). Never values.
    #[serde(default)]
    pub lens: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct IgnoredChange {
    pub path: String,
    #[serde(default)]
    pub path_bytes: Option<String>,
    /// `changed`, `maybe changed`, `added` or `removed`.
    pub change: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct NotCovered {
    pub path: String,
    #[serde(default)]
    pub path_bytes: Option<String>,
    pub reason: String,
    /// `changed`, `maybe changed`, `unchanged`, `not checked` or `ignored`.
    pub state: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Head {
    pub then: Option<String>,
    pub now: Option<String>,
}

// ---------- one file: `quarter undo show CHECKPOINT [TO] --json -- PATH`

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ShowKind {
    Text,
    Binary,
    TooBig,
    NotStored,
    Submodule,
    Symlink,
    Settings,
    Data,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ShowLine {
    /// " ", "-" or "+".
    pub op: String,
    #[serde(default)]
    pub old: Option<u64>,
    #[serde(default)]
    pub new: Option<u64>,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Hunk {
    pub old_start: u64,
    pub old_lines: u64,
    pub new_start: u64,
    pub new_lines: u64,
    pub lines: Vec<ShowLine>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
pub struct Sizes {
    pub then: Option<u64>,
    pub now: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Show {
    pub format: u32,
    pub path: String,
    pub status: String,
    pub kind: ShowKind,
    #[serde(default)]
    pub sizes: Sizes,
    #[serde(default)]
    pub hunks: Vec<Hunk>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub lens: Vec<String>,
    pub withheld: Option<String>,
    pub reason: Option<String>,
}

/// What `quarter undo start|mark --json` prints: the checkpoint it took, or a reason it took none.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Taken {
    pub checkpoint: Option<String>,
    #[serde(default)]
    pub skipped: Vec<Value>,
}

// ---------- the plan: `quarter undo [CHECKPOINT] --json` (no --yes)

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Plan {
    pub format: u32,
    /// 32 hex characters, over what it will write and delete and the state of those files.
    pub plan: String,
    pub checkpoint: String,
    pub applied: bool,
    pub refused: Option<String>,
    pub backup: Option<String>,
    pub version: PlanVersion,
    pub steps: Vec<Step>,
    #[serde(default)]
    pub done: Vec<String>,
    #[serde(default)]
    pub failed: Vec<PathRow>,
    #[serde(default)]
    pub not_restorable: Vec<NotCovered>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub limited_to_paths: bool,
    #[serde(default)]
    pub turns_undone: Vec<TurnLine>,
    #[serde(default)]
    pub turns_restored: Vec<TurnLine>,
    pub changed_after_last_checkpoint: Option<bool>,
    #[serde(default)]
    pub takes_back_an_undo: bool,
    #[serde(default)]
    pub finishes_an_undo: bool,
    pub unfinished: Option<Unfinished>,
    #[serde(default)]
    pub kept: Vec<PathRow>,
}

/// The checkpoint whose files come back.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct PlanVersion {
    pub checkpoint: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub created: String,
    /// The last turn in effect at that checkpoint, or null.
    #[serde(default)]
    pub turn: Option<String>,
}

/// One turn, as a plan names it.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct TurnLine {
    pub checkpoint: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub created: String,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StepAction {
    /// Replace what is there with the checkpoint's copy.
    Restore,
    /// Create it again; nothing is there now.
    Recreate,
    /// Delete what is there.
    Delete,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Step {
    pub path: String,
    #[serde(default)]
    pub path_bytes: Option<String>,
    pub action: StepAction,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub sha: String,
    /// The id of what is there now and will be replaced or deleted; empty: nothing.
    #[serde(default)]
    pub now: String,
    /// Absent: not looked up. Null: from before the first turn, or changed outside a turn.
    #[serde(default, deserialize_with = "double_option")]
    pub turn: Option<Option<TurnLine>>,
}

// ---------- parsing

fn value(text: &str) -> Result<Value, ContractError> {
    let v: Value = serde_json::from_str(text).map_err(|e| ContractError::Json(e.to_string()))?;
    if let Some(err) = v.get("error") {
        let body: EngineErrorBody =
            serde_json::from_value(err.clone()).map_err(|e| ContractError::Json(e.to_string()))?;
        return Err(ContractError::Engine { kind: body.kind, message: body.message });
    }
    Ok(v)
}

fn checked<T: for<'de> Deserialize<'de>>(text: &str, what: &'static str) -> Result<T, ContractError> {
    let v = value(text)?;
    let known = KNOWN_FORMATS.iter().find(|(n, _)| *n == what).map(|(_, k)| *k).unwrap_or(1);
    let got = v.get("format").and_then(Value::as_u64);
    if got != Some(u64::from(known)) {
        return Err(ContractError::UnknownFormat { what, got, known });
    }
    serde_json::from_value(v).map_err(|e| ContractError::Json(e.to_string()))
}

pub fn parse_version(text: &str) -> Result<Version, ContractError> {
    let v = value(text)?;
    serde_json::from_value(v).map_err(|e| ContractError::Json(e.to_string()))
}

pub fn parse_sessions(text: &str) -> Result<Sessions, ContractError> {
    checked(text, "sessions")
}

pub fn parse_review(text: &str) -> Result<Review, ContractError> {
    checked(text, "review")
}

pub fn parse_show(text: &str) -> Result<Show, ContractError> {
    checked(text, "show")
}

/// `start` and `mark` print no format number; the error object is still checked.
pub fn parse_taken(text: &str) -> Result<Taken, ContractError> {
    serde_json::from_value(value(text)?).map_err(|e| ContractError::Json(e.to_string()))
}

pub fn parse_plan(text: &str) -> Result<Plan, ContractError> {
    let plan: Plan = checked(text, "plan")?;
    if !is_plan_id(&plan.plan) && !plan.steps.is_empty() {
        return Err(ContractError::BadPlanId(plan.plan));
    }
    Ok(plan)
}

/// 32 lowercase hex characters, as the CLI checks it.
pub fn is_plan_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

//! Where the view model's data comes from: `quarter undo ... --json`, run as its own process
//! through the engine's [`ProcessRunner`]. Every command reads, except two: taking a checkpoint
//! (it adds one, it changes no file) and [`UndoSource::put_back`], which needs an
//! [`ApprovedPutBack`] and so a person's yes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use quarter_engine::process::{ProcessError, ProcessRunner, QUARTER_BIN_ENV};

use crate::sessions::ApprovedPutBack;
use crate::undo::{self, ContractError, Plan, Review, Sessions, Show, Taken, Version};

/// A put-back must never be killed halfway, so it gets no practical time limit.
pub const PUT_BACK_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

/// The engine to run: `QUARTER_BIN`, else the one shipped beside the app (`engine/quarter`, or
/// `../Resources/engine/quarter` in a Mac bundle), else `quarter` on PATH.
pub fn locate_engine(app_dir: Option<&Path>, env: Option<String>) -> String {
    if let Some(p) = env.filter(|p| !p.trim().is_empty()) {
        return p;
    }
    let exe = if cfg!(windows) { "quarter.exe" } else { "quarter" };
    let shipped = |dir: &Path| -> Option<PathBuf> {
        [dir.join("engine").join(exe), dir.join("../Resources/engine").join(exe)].into_iter().find(|p| p.is_file())
    };
    match app_dir.and_then(shipped) {
        Some(p) => p.to_string_lossy().into_owned(),
        None => "quarter".to_string(),
    }
}

/// [`locate_engine`] for the running app.
pub fn engine_for_this_app() -> String {
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    locate_engine(dir.as_deref(), std::env::var(QUARTER_BIN_ENV).ok())
}

/// `quarter undo start --json --label LABEL`: the first checkpoint of a new session taken by hand.
pub fn start_args(repo: &str, label: &str) -> Vec<String> {
    let mut a = base(&["undo", "start"], repo);
    a.extend(["--label".to_string(), label.to_string()]);
    a
}

/// `quarter undo mark --json --label LABEL`: one more checkpoint in the latest session.
pub fn mark_args(repo: &str, label: &str) -> Vec<String> {
    let mut a = base(&["undo", "mark"], repo);
    a.extend(["--label".to_string(), label.to_string()]);
    a
}

/// `quarter undo show FROM [TO] --json -- PATH`.
pub fn show_args(repo: &str, from: &str, to: Option<&str>, path: &str) -> Vec<String> {
    let mut a = vec!["undo".to_string(), "show".to_string(), from.to_string()];
    a.extend(to.map(str::to_string));
    a.extend(["--repo", repo, "--json", "--", path].map(str::to_string));
    a
}

/// The approved argv with `--repo` in it, before the `--` that starts the paths.
pub fn put_back_args(repo: &str, approved: &ApprovedPutBack) -> Vec<String> {
    let mut a = approved.args.clone();
    a.splice(2..2, ["--repo".to_string(), repo.to_string()]);
    a
}

fn base(cmd: &[&str], repo: &str) -> Vec<String> {
    let mut a: Vec<String> = cmd.iter().map(|s| s.to_string()).collect();
    a.push("--repo".into());
    a.push(repo.into());
    a.push("--json".into());
    a
}

pub fn version_args(repo: &str) -> Vec<String> {
    base(&["undo", "version"], repo)
}

/// `quarter undo sessions --json [--counts]`. `--counts` compares stored trees only: it reads no file on disk.
pub fn sessions_args(repo: &str, counts: bool) -> Vec<String> {
    let mut a = base(&["undo", "sessions"], repo);
    if counts {
        a.push("--counts".into());
    }
    a
}

/// `quarter undo review FROM [TO] --json`: the files that changed from a checkpoint to now, or to TO.
pub fn review_args(repo: &str, from: &str, to: Option<&str>) -> Vec<String> {
    let mut a = vec!["undo".to_string(), "review".to_string(), from.to_string()];
    if let Some(t) = to {
        a.push(t.into());
    }
    a.extend(["--repo".to_string(), repo.to_string(), "--json".to_string()]);
    a
}

/// `quarter undo CHECKPOINT --json [-- PATH ...]`: the plan only. Exit 4 when there is something to do.
pub fn plan_args(repo: &str, checkpoint: &str, paths: &[String]) -> Vec<String> {
    let mut a = vec!["undo".to_string(), checkpoint.to_string(), "--repo".into(), repo.into(), "--json".into()];
    if !paths.is_empty() {
        a.push("--".into());
        a.extend(paths.iter().cloned());
    }
    a
}

#[derive(Debug)]
pub enum SourceError {
    Process(ProcessError),
    Contract(ContractError),
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SourceError::Process(e) => write!(f, "{e}"),
            SourceError::Contract(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SourceError {}

/// Reads one repository through the real CLI.
pub struct UndoSource {
    pub runner: ProcessRunner,
    pub repo: String,
}

impl UndoSource {
    pub fn new(runner: ProcessRunner, repo: impl Into<String>) -> Self {
        UndoSource { runner, repo: repo.into() }
    }

    fn run(&self, args: &[String]) -> Result<String, SourceError> {
        self.runner.run(args).map(|o| o.stdout).map_err(SourceError::Process)
    }

    /// Asks for the formats first and refuses one it does not know.
    pub fn version(&self) -> Result<Version, SourceError> {
        let v = undo::parse_version(&self.run(&version_args(&self.repo))?).map_err(SourceError::Contract)?;
        v.check().map_err(SourceError::Contract)?;
        Ok(v)
    }

    pub fn sessions(&self, counts: bool) -> Result<Sessions, SourceError> {
        undo::parse_sessions(&self.run(&sessions_args(&self.repo, counts))?).map_err(SourceError::Contract)
    }

    pub fn review(&self, from: &str, to: Option<&str>) -> Result<Review, SourceError> {
        undo::parse_review(&self.run(&review_args(&self.repo, from, to))?).map_err(SourceError::Contract)
    }

    /// One file's changed lines, from a checkpoint to now or to another checkpoint.
    pub fn show(&self, from: &str, to: Option<&str>, path: &str) -> Result<Show, SourceError> {
        undo::parse_show(&self.run(&show_args(&self.repo, from, to, path))?).map_err(SourceError::Contract)
    }

    /// Takes a checkpoint by hand: in the latest session, or in a new one when there is none yet.
    /// It changes no file.
    pub fn take_checkpoint(&self, label: &str) -> Result<Taken, SourceError> {
        match undo::parse_taken(&self.run(&mark_args(&self.repo, label))?) {
            Err(ContractError::Engine { kind, .. }) if kind == "no_checkpoints" => {
                undo::parse_taken(&self.run(&start_args(&self.repo, label))?).map_err(SourceError::Contract)
            }
            other => other.map_err(SourceError::Contract),
        }
    }

    /// Writes files: puts them back as the approved plan showed. The engine saves a checkpoint
    /// first and gives its name in `backup`, so the same call can take this one back.
    pub fn put_back(&self, approved: &ApprovedPutBack) -> Result<Plan, SourceError> {
        let runner = self.runner.clone().with_timeout(PUT_BACK_TIMEOUT);
        let out = runner.run(&put_back_args(&self.repo, approved)).map_err(SourceError::Process)?;
        undo::parse_plan(&out.stdout).map_err(SourceError::Contract)
    }

    pub fn plan(&self, checkpoint: &str, paths: &[String]) -> Result<Plan, SourceError> {
        undo::parse_plan(&self.run(&plan_args(&self.repo, checkpoint, paths))?).map_err(SourceError::Contract)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_beside_the_app_wins_over_path_and_the_variable_over_both() {
        let d = std::env::temp_dir().join(format!("kernel-engine-{}", std::process::id()));
        std::fs::create_dir_all(d.join("engine")).unwrap();
        assert_eq!(locate_engine(Some(&d), None), "quarter");
        let exe = d.join("engine").join(if cfg!(windows) { "quarter.exe" } else { "quarter" });
        std::fs::write(&exe, "").unwrap();
        assert_eq!(locate_engine(Some(&d), None), exe.to_string_lossy());
        assert_eq!(locate_engine(Some(&d), Some("/x/q".into())), "/x/q");
        assert_eq!(locate_engine(Some(&d), Some(" ".into())), exe.to_string_lossy());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_repo_goes_before_the_paths_of_a_put_back() {
        let a = ApprovedPutBack { args: ["undo", "s/0", "--yes", "--plan", "p", "--json", "--", "a.txt"].map(String::from).into() };
        assert_eq!(
            put_back_args("/r", &a),
            ["undo", "s/0", "--repo", "/r", "--yes", "--plan", "p", "--json", "--", "a.txt"]
        );
    }

    #[test]
    fn one_file_is_named_after_the_dashes() {
        assert_eq!(show_args("/r", "s/0", Some("s/1"), "-x"), ["undo", "show", "s/0", "s/1", "--repo", "/r", "--json", "--", "-x"]);
    }
}

//! All the repositories of one folder at a glance: which branch each is on, what is not pushed, what is behind,
//! what is changed. A linked worktree is a row under its repository, not a repository of its own.
//! Looking writes nothing, and Git is asked through the read door, so no hook or program of a repository runs. The
//! one thing in this file that changes a repository is `fetch_all`, which only the person's press on "Fetch all"
//! starts. `tests/read_only.rs` holds the rule: opening a folder leaves every file of every repository as it was.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use quarter_engine::git as door;

use crate::git;
use crate::hosting::{self, Host, Item};
use crate::project;

/// How many repositories are asked at once. Git is quick, and more would only make the disk wait.
const AT_ONCE: usize = 4;
/// How many pull request lists are read at once from the service.
const ONLINE_AT_ONCE: usize = 3;
/// How many repositories are fetched at once, when the person presses "Fetch all".
const FETCH_AT_ONCE: usize = 2;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Repo {
    pub path: PathBuf,
    pub name: String,
    /// `None` when HEAD is on no branch.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// The upstream is named, but its remote branch is gone: deleted there, or pruned by a fetch. `ahead` and `behind`
    /// are then not known.
    pub gone: bool,
    /// A branch with no upstream whose name is on a remote all the same: it was pushed without `-u`.
    pub on_remote: bool,
    /// For a branch with no upstream, or whose upstream is gone: its commits that are on no remote at all.
    pub unpushed: u32,
    /// `unpushed` is where the read stopped, not the whole count: there are more.
    pub unpushed_capped: bool,
    /// Seconds since the last `git fetch` of this repository, `None` when none is recorded. `behind` is as old as that.
    /// A `git clone` records none, and `git pull` counts as a fetch.
    pub fetched: Option<u64>,
    /// The repository has a remote, so "behind" and the age of the last fetch mean something for it.
    pub remote: bool,
    /// Entries that Git lists as changed, added or not known to it yet. A new folder is one entry, however many files
    /// are in it, so this is not a count of files.
    pub changed: usize,
    /// Branches other than the one checked out that hold commits that no remote has.
    pub other_unpushed: u32,
    /// Their names. A branch that is checked out in a worktree is not counted here: that worktree's row says it.
    pub other_names: Vec<String>,
    /// Entries in the stash, which no remote has either.
    pub stashes: u32,
    /// The repository has submodules. Edits inside them are not looked at: Git is not sent into a submodule, whose
    /// settings nobody has read.
    pub submodules: bool,
    /// Something that this row says could not be read, and why. The row never says 0 for it.
    pub unread: Option<String>,
    /// A merge, rebase, cherry-pick, revert, `git am` or bisect that was started here and not finished, in words. Once
    /// every conflict is settled Git lists nothing as changed, and the row must still not read as clean.
    pub busy: Option<String>,
    /// The linked worktrees of this repository that are in the folder, each with its own state.
    pub worktrees: Vec<Repo>,
    /// All linked worktrees Git knows of, also the ones outside the folder.
    pub linked: usize,
    /// For a worktree whose repository is outside the folder: where that repository's Git folder is.
    pub of: Option<PathBuf>,
    /// Why Git gave no answer.
    pub error: Option<String>,
}

impl Repo {
    /// What needs the person first comes first: work on no remote, then ahead, behind, changed, clean.
    pub fn level(&self) -> u8 {
        if self.error.is_some() {
            0
        } else if self.unpushed > 0 || self.other_unpushed > 0 || self.busy.is_some() {
            // Commits that no remote has, on this branch (ahead or not), on a detached HEAD, or on another branch. Or a
            // merge or rebase left half done, whose work is in no commit yet.
            1
        } else if self.ahead > 0 {
            // Ahead of its upstream, but every commit is on some remote: to push, nothing that could be lost.
            2
        } else if self.behind > 0 || self.unread.is_some() {
            // Behind, or something that could not be read: to look at, but not work at risk.
            3
        } else if self.changed > 0 || self.stashes > 0 {
            4
        } else {
            5
        }
    }

    /// No live upstream: none is set, or the one set is gone. Then `ahead` says nothing and `unpushed` is what counts.
    fn alone(&self) -> bool {
        self.upstream.is_none() || self.gone
    }

    /// How old the last fetch is, for a row. Nothing for a repository with no remote: there is nothing to be behind.
    pub fn fetched_words(&self) -> String {
        if !self.remote {
            return String::new();
        }
        match self.fetched {
            None => "no fetch recorded".into(),
            // FETCH_HEAD is written by a fetch of any remote, so this is the last of any of them.
            Some(s) => format!("last fetch of any remote {}", ago(s)),
        }
    }

    /// The branch as a person reads it.
    pub fn on(&self) -> String {
        self.branch.clone().unwrap_or_else(|| "detached".into())
    }

    /// The words of a row, in the order of what matters: what is changed on disk, then the state of this branch against
    /// its remote, then the work on other branches, the stash, and what could not be read. Nothing of it is cut.
    pub fn words(&self) -> String {
        if let Some(e) = &self.error {
            return format!("Git gave no answer: {e}");
        }
        let mut w = vec![];
        if let Some(b) = &self.busy {
            w.push(b.clone());
        }
        if self.changed > 0 {
            w.push(format!("{} changed", if self.changed == 1 { "1 entry".to_string() } else { format!("{} entries", self.changed) }));
        }
        let lost = if self.unpushed > 0 { format!(", {}{} on no remote", if self.unpushed_capped { "at least " } else { "" }, count(self.unpushed, "commit")) } else { String::new() };
        match (&self.branch, &self.upstream) {
            (None, _) => w.push(format!("on no branch{lost}")),
            // Named upstream, but its branch is not on the remote any more. Git then gives no ahead and no behind.
            (Some(_), Some(_)) if self.gone => w.push(format!("its remote branch is gone{lost}")),
            (Some(_), None) if self.on_remote => w.push(format!("pushed, no upstream set{lost}")),
            (Some(_), None) => w.push(format!("never pushed{lost}")),
            (Some(_), Some(_)) => {
                if self.ahead > 0 {
                    w.push(format!("{} ahead{lost}", self.ahead));
                }
                if self.behind > 0 {
                    w.push(format!("{} behind", self.behind));
                }
            }
        }
        if self.other_unpushed > 0 {
            w.push(if self.other_unpushed == 1 { "1 other branch not pushed".to_string() } else { format!("{} other branches not pushed", self.other_unpushed) });
        }
        if self.stashes > 0 {
            w.push(count(self.stashes, "stash").replace("stashs", "stashes"));
        }
        if let Some(why) = &self.unread {
            w.push(format!("could not read {why}"));
        }
        let mut out = if w.is_empty() { "clean".to_string() } else { w.join(", ") };
        if self.submodules {
            out.push_str("; edits inside submodules are not looked at");
        }
        out
    }

    /// Whether this row or one of its worktrees holds commits that no remote has.
    pub fn work_on_no_remote(&self) -> bool {
        std::iter::once(self).chain(&self.worktrees).any(|r| r.error.is_none() && (r.unpushed > 0 || r.other_unpushed > 0))
    }

    /// Whether this row or one of its worktrees has a merge, rebase or the like that is not finished.
    pub fn unfinished(&self) -> bool {
        std::iter::once(self).chain(&self.worktrees).any(|r| r.error.is_none() && r.busy.is_some())
    }

    /// Whether this row or one of its worktrees has entries changed on disk.
    pub fn has_changes(&self) -> bool {
        std::iter::once(self).chain(&self.worktrees).any(|r| r.error.is_none() && r.changed > 0)
    }

    /// A detached checkout with nothing of its own: no commit that no remote has, nothing changed, no stash, nothing
    /// unread. Such checkouts (a test fixture, a pinned version) are folded into one group at the end of the table.
    pub fn idle_detached(&self) -> bool {
        self.error.is_none() && self.branch.is_none() && self.unpushed == 0 && self.changed == 0 && self.stashes == 0 && self.other_unpushed == 0 && self.unread.is_none() && self.busy.is_none() && self.worktrees.is_empty()
    }
}

/// The line at the top of the table: how many repositories, and how many of them have work on no remote or changes.
pub fn table_words(repos: &[Repo]) -> String {
    let (lost, changed) = (repos.iter().filter(|r| r.work_on_no_remote()).count(), repos.iter().filter(|r| r.has_changes()).count());
    let n = repos.len();
    let mut w = format!("{n} {}", if n == 1 { "repository" } else { "repositories" });
    if lost > 0 {
        w.push_str(&format!(", {lost} with work on no remote"));
    }
    if changed > 0 {
        w.push_str(&format!(", {changed} with changes"));
    }
    let busy = repos.iter().filter(|r| r.unfinished()).count();
    if busy > 0 {
        w.push_str(&format!(", {busy} with a merge or rebase not finished"));
    }
    // A row that Git gave no answer for, or that was read only in part, is not known to be clean: it is named, and the
    // line never says "none" while one of them is there.
    let unread: Vec<&str> = repos.iter().flat_map(|r| std::iter::once(r).chain(&r.worktrees)).filter(|r| r.error.is_some() || r.unread.is_some()).map(|r| r.name.as_str()).collect();
    if !unread.is_empty() {
        let shown = unread.iter().take(5).copied().collect::<Vec<_>>().join(", ");
        w.push_str(&format!(", {} not read: {shown}{}", unread.len(), if unread.len() > 5 { " and more" } else { "" }));
    } else if lost == 0 && changed == 0 && busy == 0 && n > 0 {
        w.push_str(", none with work on no remote or changes");
    }
    w
}

/// The rows of the table apart: those that stay in the list, and the detached checkouts with nothing of their own.
pub fn fold_detached(repos: &[Repo]) -> (Vec<&Repo>, Vec<&Repo>) {
    repos.iter().partition(|r| !r.idle_detached())
}

/// "under an hour ago", "3 hours ago", "1 day ago".
pub fn ago(seconds: u64) -> String {
    match seconds {
        s if s < 3600 => "under an hour ago".into(),
        s if s < 86_400 => format!("{} ago", count(s as u32 / 3600, "hour")),
        s => format!("{} ago", count((s / 86_400) as u32, "day")),
    }
}

/// One line for the top of the table: how old the behind counts can be. Nothing in the table fetches by itself.
pub fn fetch_summary(repos: &[Repo]) -> String {
    let with: Vec<&Repo> = repos.iter().filter(|r| r.remote && r.error.is_none()).collect();
    if with.is_empty() {
        return String::new();
    }
    let none = with.iter().filter(|r| r.fetched.is_none()).count();
    let oldest = with.iter().filter_map(|r| r.fetched.map(|s| (s, &r.name))).max();
    let mut w = vec![];
    if let Some((s, name)) = oldest {
        w.push(format!("The oldest fetch is {} ({name})", ago(s)));
    }
    if none > 0 {
        w.push(format!("{} of {} {} no fetch recorded", none, with.len(), if none == 1 { "has" } else { "have" }));
    }
    format!("\"Behind\" is only as new as the last fetch. {}.", w.join("; "))
}

fn count(n: u32, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// The repositories of a folder, and what the look left out. A table says so when it is not all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Surveyed {
    pub repos: Vec<Repo>,
    pub notes: Vec<String>,
}

/// The repositories in `folder`, three folders down, each asked once. Sorted with what needs the person first.
pub fn survey(folder: &Path) -> Vec<Repo> {
    survey_report(folder).repos
}

/// The same, with what was left out: more repositories than `FIND_LIMIT`, and links to repositories, which are not
/// followed.
pub fn survey_report(folder: &Path) -> Surveyed {
    let found = project::find_repositories_report(folder, 3, FIND_LIMIT);
    let mut notes = vec![];
    if found.more {
        notes.push(format!("This folder has more than {FIND_LIMIT} repositories. Only the first {FIND_LIMIT} are in the table."));
    }
    if !found.links.is_empty() {
        let names: Vec<String> = found.links.iter().take(5).map(|l| l.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect();
        notes.push(format!("{} linked {} not followed, and so not in the table: {}{}.", found.links.len(), if found.links.len() == 1 { "folder is" } else { "folders are" }, names.join(", "), if found.links.len() > 5 { " and more" } else { "" }));
    }
    let read = in_turn(&found.repos, AT_ONCE, |p| look(p));
    Surveyed { repos: group(read), notes }
}

/// Runs `job` on every item, `at_once` at a time, and keeps the order of the items.
fn in_turn<T: Sync, R: Send>(items: &[T], at_once: usize, job: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<R>>> = Mutex::new((0..items.len()).map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..at_once.max(1).min(items.len().max(1)) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else { break };
                    let r = job(item);
                    out.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
                }
            });
        }
    });
    out.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().flatten().collect()
}

/// How many repositories one table looks at.
pub const FIND_LIMIT: usize = 400;
/// The most commits that the count of commits on no remote reads on one branch. More is said as "at least".
const UNPUSHED_HERE_READ: usize = 10_000;
/// Whether a count of `n` commits is where the read stopped, and so not the whole count.
fn read_stopped(n: usize) -> bool {
    n >= UNPUSHED_HERE_READ
}
/// The most commits that the count of unpushed branches reads. A repository with more has a lower bound, and says so.
const UNPUSHED_COMMITS_READ: usize = 100_000;

/// Whether Git's answer for the folder `top` is for `path` itself.
fn is_this_folder(top: &str, path: &Path) -> bool {
    let (a, b) = (crate::place::real(top.trim()), crate::place::real(path));
    matches!((a, b), (Ok(a), Ok(b)) if a == b)
}

/// One repository or worktree, without its children.
fn look(path: &Path) -> Repo {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
    let mut r = Repo { path: path.to_path_buf(), name, ..Repo::default() };
    let ask = |args: &[&str]| door::reads(path).text(args);
    // A `.git` that is empty or damaged makes Git go up to a repository above, and answer for that one. A row says what
    // is in its own folder or says that it cannot.
    match ask(&["rev-parse", "--show-toplevel"]) {
        Ok(top) if is_this_folder(&top, path) => {}
        Ok(_) => {
            r.error = Some(".git is broken here: Git read the repository above this folder instead".into());
            return r;
        }
        Err(e) => {
            r.error = Some(format!(".git is broken or not a repository: {}", e.lines().next().unwrap_or("Git gave no reason")));
            return r;
        }
    }
    match ask(&["status", "--porcelain=v2", "-z", "--branch", "--untracked-files=normal"]) {
        Err(e) => r.error = Some(e.lines().next().unwrap_or("it failed").to_string()),
        Ok(text) => {
            let s = git::parse_status(&text);
            // Git says "(detached)" for a HEAD on no branch.
            r.branch = (!s.branch.is_empty() && !s.branch.starts_with('(')).then_some(s.branch);
            // An upstream whose branch is gone has a name and no ahead/behind line.
            r.gone = s.upstream.is_some() && !text.split('\0').any(|l| l.starts_with("# branch.ab "));
            r.upstream = s.upstream;
            (r.ahead, r.behind, r.changed) = (s.ahead, s.behind, s.files.len());
        }
    }
    if r.error.is_some() {
        return r;
    }
    let tracked = ask(&["for-each-ref", "--format=%(refname)", "refs/remotes"]).unwrap_or_default();
    r.remote = !tracked.trim().is_empty() || git::remote(path).is_some();
    r.submodules = path.join(".gitmodules").is_file();
    r.busy = own_git_dir(path).and_then(|d| unfinished(&d));
    let mut unread: Vec<&str> = vec![];
    // What no remote has, for every row. Without a live upstream `ahead` is 0 whatever the branch holds, on a detached
    // HEAD too; with one, "ahead" can be commits that another remote has, which are not at risk.
    match ask(&["log", &format!("-n{UNPUSHED_HERE_READ}"), "--format=%h", "HEAD", "--not", "--remotes"]) {
        Ok(t) => {
            r.unpushed = t.lines().filter(|l| !l.trim().is_empty()).count() as u32;
            // The count stops where the read stops: it is then a lower bound, and a row never gives it as the number.
            r.unpushed_capped = read_stopped(r.unpushed as usize);
        }
        Err(_) => unread.push("what is on no remote"),
    }
    {
        if r.upstream.is_none() && r.branch.is_some() {
            // "Never pushed" is only for a name that no remote has: a branch pushed without -u is on the remote.
            let branch = r.branch.clone().unwrap_or_default();
            r.on_remote = on_a_remote(&tracked, &branch);
        }
    }
    // The branches with commits that no remote has, all of them, in one call: a branch has such a commit exactly when
    // its tip is one, and the tips of those commits are named in their decoration.
    match ask(&["log", "--branches", "--not", "--remotes", "--decorate=full", "--format=%D", "-n100000"]) {
        Ok(t) => {
            r.other_names = unpushed_heads(&t, r.branch.as_deref()).into_iter().collect();
            r.other_unpushed = r.other_names.len() as u32;
            if t.lines().count() >= UNPUSHED_COMMITS_READ {
                unread.push("all the other branches (the count is a lower bound)");
            }
        }
        Err(_) => unread.push("the other branches"),
    }
    match ask(&["for-each-ref", "--format=%(refname)", "refs/stash"]) {
        Ok(t) if t.trim().is_empty() => {}
        Ok(_) => match ask(&["log", "-g", "--format=%h", "refs/stash", "--"]) {
            Ok(t) => r.stashes = t.lines().filter(|l| !l.trim().is_empty()).count() as u32,
            Err(_) => unread.push("the stash"),
        },
        Err(_) => unread.push("the stash"),
    }
    unread.dedup();
    if !unread.is_empty() {
        r.unread = Some(unread.join(" or "));
    }
    r.fetched = fetched_ago(path);
    r
}

/// The local branches named in the decorations of `git log --branches --not --remotes --decorate=full --format=%D`,
/// without `here`, the branch that is checked out. A line looks like `HEAD -> refs/heads/main, refs/heads/side,
/// tag: refs/tags/v1`.
fn unpushed_heads(log: &str, here: Option<&str>) -> std::collections::BTreeSet<String> {
    let mut heads = std::collections::BTreeSet::new();
    for d in log.lines().flat_map(|l| l.split(", ")) {
        let d = d.trim().strip_prefix("HEAD -> ").unwrap_or(d.trim());
        if let Some(b) = d.strip_prefix("refs/heads/") {
            if Some(b) != here {
                heads.insert(b.to_string());
            }
        }
    }
    heads
}

/// Whether a remote-tracking branch `REMOTE/branch` is in `refs`, the output of `for-each-ref refs/remotes`.
fn on_a_remote(refs: &str, branch: &str) -> bool {
    refs.lines().any(|l| l.strip_prefix("refs/remotes/").and_then(|x| x.split_once('/')).is_some_and(|(_, b)| b == branch))
}

/// Seconds since `git fetch` last wrote `FETCH_HEAD` in the shared Git folder. `None`: it never fetched.
fn fetched_ago(path: &Path) -> Option<u64> {
    let at = fs::metadata(common(path)?.join("FETCH_HEAD")).ok()?.modified().ok()?;
    Some(std::time::SystemTime::now().duration_since(at).map(|d| d.as_secs()).unwrap_or(0))
}

/// The Git folder of this checkout alone: `.git`, or for a linked worktree its own folder under the shared one, where Git
/// keeps the state of a merge or rebase in it.
fn own_git_dir(path: &Path) -> Option<PathBuf> {
    let dot = path.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    crate::project::linked(path)
}

/// What was started in a checkout and not finished, from the files Git leaves in its Git folder until it is
/// (git-rebase(1), git-merge(1), git-cherry-pick(1), git-revert(1), git-am(1), git-bisect(1)).
fn unfinished(git: &Path) -> Option<String> {
    let has = |name: &str| git.join(name).exists();
    let of = |dir: &str| {
        let head = fs::read_to_string(git.join(dir).join("head-name")).ok()?;
        let b = head.trim().strip_prefix("refs/heads/")?.to_string();
        (!b.is_empty()).then_some(b)
    };
    let rebase = |dir: &str| match of(dir) {
        Some(b) => format!("a rebase of {b} is not finished"),
        None => "a rebase is not finished".into(),
    };
    Some(if has("rebase-merge") {
        rebase("rebase-merge")
    } else if has("rebase-apply/applying") {
        "applying patches (git am) is not finished".into()
    } else if has("rebase-apply") {
        rebase("rebase-apply")
    } else if has("MERGE_HEAD") {
        "a merge is not finished".into()
    } else if has("CHERRY_PICK_HEAD") {
        "a cherry-pick is not finished".into()
    } else if has("REVERT_HEAD") {
        "a revert is not finished".into()
    } else if has("BISECT_LOG") {
        "a bisect is not finished".into()
    } else {
        return None;
    })
}

/// The shared Git folder of a checkout, the same for a repository and all its linked worktrees.
fn common(path: &Path) -> Option<PathBuf> {
    let dir = project::git_dir(path)?;
    Some(crate::place::real(&dir).unwrap_or(dir))
}

/// Worktrees go under their repository. A worktree whose repository is not in the folder stays a row of its own.
fn group(all: Vec<Repo>) -> Vec<Repo> {
    let mut by: BTreeMap<PathBuf, Vec<Repo>> = BTreeMap::new();
    let mut alone = vec![];
    for r in all {
        match common(&r.path) {
            Some(k) => by.entry(k).or_default().push(r),
            None => alone.push(r),
        }
    }
    let mut out = alone;
    for (shared, mut rows) in by {
        let linked = fs::read_dir(shared.join("worktrees")).map(|d| d.flatten().filter(|e| e.path().is_dir()).count()).unwrap_or(0);
        match rows.iter().position(|r| r.path.join(".git").is_dir()) {
            Some(main) => {
                let mut m = rows.remove(main);
                rows.sort_by(|a, b| a.level().cmp(&b.level()).then_with(|| a.name.cmp(&b.name)));
                // Branches and the stash belong to the repository, so a worktree does not say them again. A branch that is
                // checked out in a worktree is that worktree's row, and is not counted again as another branch.
                for w in &mut rows {
                    (w.other_unpushed, w.stashes) = (0, 0);
                    w.other_names.clear();
                }
                m.other_names.retain(|b| !rows.iter().any(|w| w.branch.as_deref() == Some(b.as_str())));
                m.other_unpushed = m.other_names.len() as u32;
                m.worktrees = rows;
                m.linked = linked;
                out.push(m);
            }
            None => {
                // The repository is not in the folder, so no row is its own. Its branches and its stash are said once, on
                // the first row, and not by each worktree.
                rows.sort_by(|a, b| a.name.cmp(&b.name));
                let taken: Vec<String> = rows.iter().filter_map(|r| r.branch.clone()).collect();
                for (i, r) in rows.iter_mut().enumerate() {
                    if i == 0 {
                        r.other_names.retain(|b| !taken.contains(b));
                        r.other_unpushed = r.other_names.len() as u32;
                    } else {
                        (r.other_unpushed, r.stashes) = (0, 0);
                        r.other_names.clear();
                    }
                    r.of = Some(shared.clone());
                }
                out.extend(rows);
            }
        }
    }
    // A repository counts as its worst worktree, so work left in one is not hidden under a clean main.
    let worst = |r: &Repo| r.worktrees.iter().map(Repo::level).chain([r.level()]).min().unwrap_or(5);
    out.sort_by(|a, b| worst(a).cmp(&worst(b)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

/// What one press of "Fetch all" did for one repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub name: String,
    /// The first line of what Git said, when it failed.
    pub error: Option<String>,
}

/// The repositories that "Fetch all" would fetch: those with a remote, a worktree counted with its repository.
fn fetch_targets(repos: &[Repo]) -> Vec<(String, PathBuf)> {
    let mut seen = std::collections::BTreeSet::new();
    let mut todo = vec![];
    for r in repos.iter().flat_map(|r| std::iter::once(r).chain(&r.worktrees)) {
        if r.remote && r.error.is_none() && seen.insert(common(&r.path).unwrap_or_else(|| r.path.clone())) {
            todo.push((r.name.clone(), r.path.clone()));
        }
    }
    todo
}

/// The repositories that a fetch would run the programs of, and that the person has not said yes to. A fetch starts
/// what the repository names: its hooks (`reference-transaction`), its credential helper, its `core.sshCommand`.
pub fn untrusted(repos: &[Repo]) -> Vec<PathBuf> {
    fetch_targets(repos).into_iter().map(|(_, p)| p).filter(|p| !door::trusted(p)).collect()
}

/// Keeps the person's yes for these repositories. Only the press on the question comes here.
pub fn trust(paths: &[PathBuf]) -> Result<(), String> {
    let answers = door::Answers::mine().ok_or("Kernel has no settings folder to keep the answer in.")?;
    paths.iter().try_for_each(|p| answers.say(p, true))
}

/// The question that "Fetch all" asks before it fetches in `paths`: which repositories, and what a yes allows.
pub fn trust_question(paths: &[PathBuf]) -> String {
    let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
    let mut names: Vec<String> = paths.iter().take(12).map(name).collect();
    if paths.len() > 12 {
        names.push(format!("and {} more", paths.len() - 12));
    }
    format!(
        "Fetch all runs git fetch in {} {}: {}. Git then runs any program the repository names: its hooks, credential helper, ssh command, upload-pack, git proxy, and insteadOf rewrites. Kernel keeps one yes for each repository, so the same yes also covers the commits and other actions you press in it. Yes is asked once for each repository.",
        paths.len(),
        if paths.len() == 1 { "repository that you have not trusted yet" } else { "repositories that you have not trusted yet" },
        names.join(", ")
    )
}

/// Whether every `remote.X.fetch` line (`git config --get-regexp` output) keeps what a fetch writes inside
/// `refs/remotes/`. A mirror refspec such as `+refs/*:refs/*` writes into the local branches, and with `--prune`
/// deletes the ones that the remote does not have.
pub fn refspecs_stay_in_remote_refs(config_lines: &str) -> Result<(), String> {
    for l in config_lines.lines().filter(|l| !l.trim().is_empty()) {
        let (key, value) = l.split_once(char::is_whitespace).unwrap_or((l, ""));
        let spec = value.trim().trim_start_matches('+');
        // A negative refspec only leaves refs out. One without a destination writes only FETCH_HEAD.
        if spec.starts_with('^') {
            continue;
        }
        if let Some((_, dst)) = spec.split_once(':') {
            if !dst.starts_with("refs/remotes/") {
                return Err(format!("{key} writes into {dst}, which is outside refs/remotes/, and it could change or delete local branches"));
            }
        }
    }
    Ok(())
}

/// Fetches every repository of the table that has a remote and that the person has said yes to. Only the person's press
/// on "Fetch all" starts it, and nothing else in this file starts a fetch. A worktree shares the Git folder of its
/// repository, so each is fetched once. It goes through the door's way for what a person pressed (`works`), after
/// `trusted`, with no submodules and no automatic clean-up. A repository whose `remote.*.fetch` writes outside
/// `refs/remotes/` is not fetched, because `--prune` could delete its local branches.
pub fn fetch_all(repos: &[Repo]) -> Vec<Fetched> {
    in_turn(&fetch_targets(repos), FETCH_AT_ONCE, |(name, path)| {
        let error = fetch_one(path).err();
        Fetched { name: name.clone(), error }
    })
}

/// The arguments of the fetch. `--prune` removes the remote-tracking branches that the remote no longer has, and
/// `--no-prune-tags` keeps it from removing local tags too, which `fetch.pruneTags` or `remote.X.pruneTags` (also in the
/// person's own config) would otherwise make it do.
pub fn fetch_args() -> Vec<&'static str> {
    vec!["-c", "gc.auto=0", "-c", "maintenance.auto=false", "fetch", "--all", "--prune", "--no-prune-tags", "--no-recurse-submodules"]
}

/// Legacy remote files, `.git/remotes/NAME` and `.git/branches/NAME`, name a URL and refspecs that a look at the config
/// does not see. A repository that has one is not fetched. Returns the first such file.
fn legacy_remote_file(path: &Path) -> Option<PathBuf> {
    let git = common(path)?;
    ["remotes", "branches"].iter().flat_map(|d| fs::read_dir(git.join(d)).into_iter().flatten().flatten()).map(|e| e.path()).find(|p| p.is_file())
}

fn fetch_one(path: &Path) -> Result<(), String> {
    if !door::trusted(path) {
        return Err("not fetched: you have not said yes to this repository's own programs (hooks, credential helper, ssh command)".into());
    }
    if let Some(f) = legacy_remote_file(path) {
        return Err(format!("not fetched: {} is a legacy remote file, which names refspecs that Kernel does not check", f.display()));
    }
    let git = door::works(path).within(std::time::Duration::from_secs(120));
    let config = git.run(&["config", "--get-regexp", r"^remote\..*\.fetch$"])?;
    match config.code {
        0 => refspecs_stay_in_remote_refs(&String::from_utf8_lossy(&config.out)).map_err(|e| format!("not fetched: {e}"))?,
        // No such line: Git's own default, which writes into refs/remotes.
        1 => {}
        _ => return Err(format!("not fetched: {}", config.err.lines().next().unwrap_or("Git could not read its settings"))),
    }
    let said = git.run(&fetch_args())?;
    if said.code == 0 { Ok(()) } else { Err(said.err.lines().find(|l| !l.trim().is_empty()).unwrap_or("Git gave no reason").trim().to_string()) }
}

/// The pull requests of each repository that have a problem, read from the service the repository is on.
/// Only GitHub is asked. A repository that gives no answer says why in its note.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Waiting {
    pub repo: String,
    pub path: PathBuf,
    /// Each with why it has a problem.
    pub items: Vec<(&'static str, Item)>,
    /// How many open pull requests the repository has, counted up to `hosting::COUNT_LIMIT`.
    pub open: usize,
    /// How many of them were read with their checks. A repository with many is read only as far as `FLEET_LIMIT_MANY`.
    pub read: usize,
    /// How many of those read have no answer yet on whether they conflict. GitHub works that out when asked.
    pub unknown: usize,
    pub note: Option<String>,
}

impl Waiting {
    /// Said when some open pull requests were not read, so the list is not taken for all of them.
    pub fn unread_words(&self) -> Option<String> {
        (self.read < self.open).then(|| {
            let more = if self.open >= hosting::COUNT_LIMIT { format!("{} or more", hosting::COUNT_LIMIT) } else { self.open.to_string() };
            format!("{}: only the newest {} of {more} open pull requests were read", self.repo, self.read)
        })
    }
}

/// One pull request with a problem, in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub repo: String,
    pub path: PathBuf,
    pub why: &'static str,
    pub item: Item,
}

impl Row {
    /// Why it is on the list, with the checks that failed by name, and what GitHub has not said yet.
    pub fn words(&self) -> String {
        let mut w = String::from(self.why);
        if self.why == "a check failed" && !self.item.failed.is_empty() {
            let names: Vec<&str> = self.item.failed.iter().map(|f| f.name.as_str()).collect();
            w = if names.len() == 1 { format!("a check failed: {}", names[0]) } else { format!("{} checks failed: {}", names.len(), names.join(", ")) };
        }
        match self.item.merge_words() {
            Some(m) if !self.item.conflicts() => format!("{w}. {m}"),
            _ => w,
        }
    }
}

/// A check that fails on several pull requests at once, which is more often the runner or the bill than the code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub check: String,
    /// The pull requests it fails on, all of them, also those that have other problems too.
    pub rows: Vec<Row>,
    pub repos: usize,
}

impl Group {
    pub fn words(&self) -> String {
        let n = self.rows.len();
        let in_repos = if self.repos > 1 { format!(", in {} repositories", self.repos) } else { String::new() };
        format!("{n} PRs fail the same check: {}{in_repos}", self.check)
    }
}

/// The list of pull requests with a problem: checks that fail on many at once come first as one line each, and the
/// pull requests whose only problem is such a check stand under it. Every other one keeps its row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Problems {
    pub groups: Vec<Group>,
    pub rows: Vec<Row>,
    /// All pull requests with a problem, grouped or not.
    pub total: usize,
}

pub fn problems(all: &[Waiting], at_least: usize) -> Problems {
    let every: Vec<Row> = all.iter().flat_map(|w| w.items.iter().map(|(why, i)| Row { repo: w.repo.clone(), path: w.path.clone(), why, item: i.clone() })).collect();
    let mut by: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (ix, r) in every.iter().enumerate() {
        let mut seen = std::collections::BTreeSet::new();
        for f in &r.item.failed {
            if seen.insert(f.name.as_str()) {
                by.entry(f.name.as_str()).or_default().push(ix);
            }
        }
    }
    let shared: BTreeMap<&str, &Vec<usize>> = by.iter().filter(|(_, v)| v.len() >= at_least).map(|(k, v)| (*k, v)).collect();
    let mut groups: Vec<Group> = shared
        .iter()
        .map(|(name, ix)| Group {
            check: name.to_string(),
            rows: ix.iter().map(|i| every[*i].clone()).collect(),
            repos: ix.iter().map(|i| every[*i].repo.as_str()).collect::<std::collections::BTreeSet<_>>().len(),
        })
        .collect();
    groups.sort_by(|a, b| b.rows.len().cmp(&a.rows.len()).then_with(|| a.check.cmp(&b.check)));
    // A pull request stands under its groups only when a failed check is all that is wrong with it.
    let only_checks = |r: &Row| r.why == "a check failed" && !r.item.failed.is_empty() && r.item.failed.iter().all(|f| shared.contains_key(f.name.as_str())) && r.item.merge_words().is_none();
    let rows = every.iter().filter(|r| !only_checks(r)).cloned().collect();
    Problems { groups, rows, total: every.len() }
}

pub fn waiting(repos: &[Repo]) -> Vec<Waiting> {
    let roots: Vec<(String, PathBuf)> = repos.iter().map(|r| (r.name.clone(), r.path.clone())).collect();
    in_turn(&roots, ONLINE_AT_ONCE, |(name, path)| {
        let mut w = Waiting { repo: name.clone(), path: path.clone(), ..Waiting::default() };
        match git::remote(path).as_deref().and_then(hosting::host_of) {
            Some(Host::GitHub) => match hosting::requests(path) {
                Ok(read) => {
                    (w.open, w.read) = (read.open, read.items.len());
                    w.unknown = read.items.iter().filter(|i| i.merge_unknown()).count();
                    w.items = read.items.into_iter().filter_map(|i| Some((hosting::needs_me(&i)?, i))).collect();
                }
                Err(e) => w.note = Some(e),
            },
            Some(Host::GitLab) => w.note = Some("on GitLab, which this list does not read yet".into()),
            None => w.note = Some("not on GitHub".into()),
        }
        w
    })
}

/// Which pull request a diff was asked for: the repository's folder and the number. A number alone is not enough,
/// because every repository has a #12.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrKey {
    pub root: PathBuf,
    pub n: u64,
}

impl PrKey {
    pub fn new(root: &Path, n: u64) -> PrKey {
        PrKey { root: root.to_path_buf(), n }
    }

    /// Whether an answer that came back for (`root`, `n`) belongs to this one.
    pub fn is(&self, root: &Path, n: u64) -> bool {
        self.n == n && self.root == root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(branch: Option<&str>, upstream: Option<&str>, ahead: u32, behind: u32, unpushed: u32, changed: usize) -> Repo {
        Repo { name: "r".into(), branch: branch.map(Into::into), upstream: upstream.map(Into::into), ahead, behind, unpushed, changed, ..Repo::default() }
    }

    #[test]
    fn a_branch_with_no_upstream_is_never_called_up_to_date() {
        let r = row(Some("site/redesign"), None, 0, 0, 3, 0);
        assert_eq!((r.level(), r.words().as_str()), (1, "never pushed, 3 commits on no remote"));
        assert_eq!(row(Some("x"), None, 0, 0, 0, 2).words(), "2 entries changed, never pushed");
        assert_eq!(row(None, None, 0, 0, 0, 0).words(), "on no branch");
        assert_eq!(row(Some("m"), Some("origin/m"), 4, 23, 0, 1).words(), "1 entry changed, 4 ahead, 23 behind");
        assert_eq!(row(Some("m"), Some("origin/m"), 0, 0, 0, 0).words(), "clean");
        assert_eq!(row(Some("m"), Some("origin/m"), 0, 2, 0, 0).level(), 3);
    }

    #[test]
    fn a_count_that_stopped_at_the_limit_is_said_to_be_at_least() {
        let r = Repo { unpushed_capped: true, ..row(Some("big"), None, 0, 0, 10_000, 0) };
        assert_eq!(r.words(), "never pushed, at least 10000 commits on no remote");
        assert_eq!(row(Some("big"), None, 0, 0, 9_999, 0).words(), "never pushed, 9999 commits on no remote");
        assert!(read_stopped(10_000) && !read_stopped(9_999));
    }

    use crate::hosting::{Checks, Failure};

    /// A pull request whose newest commit failed the checks `failed`, each with the address of its run.
    fn pr(n: u64, failed: &[&str], mergeable: &str) -> Item {
        Item {
            id: n,
            title: format!("change {n}"),
            checks: Checks { ok: 1, bad: failed.len() as u32, pending: 0 },
            failed: failed.iter().map(|f| Failure { name: f.to_string(), url: format!("https://github.com/o/r/actions/runs/{n}") }).collect(),
            mergeable: mergeable.into(),
            merge: "UNSTABLE".into(),
            ..Item::default()
        }
    }

    fn repo_with(name: &str, items: Vec<Item>) -> Waiting {
        let items: Vec<_> = items.into_iter().filter_map(|i| Some((hosting::needs_me(&i)?, i))).collect();
        Waiting { repo: name.into(), path: PathBuf::from("/w").join(name), open: items.len(), read: items.len(), items, ..Waiting::default() }
    }

    #[test]
    fn sixteen_failures_say_which_check_failed_and_group_the_same_one() {
        // 14 fail the same check, as when the runner or the bill is the cause. Three others have a story of their own.
        let mut n = 0;
        let mut sandbox = |k: usize| -> Vec<Item> {
            (0..k).map(|_| {
                n += 1;
                pr(n, &["sandbox"], "MERGEABLE")
            }).collect()
        };
        let (a, b, c) = (sandbox(5), sandbox(5), sandbox(4));
        let mut a = a;
        a.push(pr(101, &["lint", "fmt"], "MERGEABLE"));
        a.push(Item { merge: "DIRTY".into(), mergeable: "CONFLICTING".into(), ..pr(102, &[], "CONFLICTING") });
        let mut c = c;
        c.push(pr(103, &["lint"], "UNKNOWN"));
        let all = [repo_with("core", a), repo_with("web", b), repo_with("bench", c)];
        let p = problems(&all, 3);
        assert_eq!(p.total, 17);
        assert_eq!(p.groups.len(), 1, "{:?}", p.groups.iter().map(|g| &g.check).collect::<Vec<_>>());
        assert_eq!((p.groups[0].check.as_str(), p.groups[0].rows.len(), p.groups[0].repos), ("sandbox", 14, 3));
        assert_eq!(p.groups[0].words(), "14 PRs fail the same check: sandbox, in 3 repositories");
        // Each of the rest keeps its own row, with the names of what failed and a link to the run.
        let words: Vec<String> = p.rows.iter().map(Row::words).collect();
        assert_eq!(words, ["2 checks failed: lint, fmt", "conflicts with its base", "a check failed: lint. conflicts: not known yet"]);
        assert_eq!(p.rows[0].item.failed[0].url, "https://github.com/o/r/actions/runs/101");
        // The 14 are under their group, not also rows of their own.
        assert!(p.rows.iter().all(|r| !r.item.failed.iter().any(|f| f.name == "sandbox")));
    }

    #[test]
    fn a_check_that_fails_on_few_keeps_every_row_and_says_unknown_as_not_known_yet() {
        let all = [repo_with("core", vec![pr(1, &["sandbox"], "MERGEABLE"), pr(2, &["sandbox"], "UNKNOWN")])];
        let p = problems(&all, 3);
        assert!(p.groups.is_empty());
        let words: Vec<String> = p.rows.iter().map(Row::words).collect();
        assert_eq!(words, ["a check failed: sandbox", "a check failed: sandbox. conflicts: not known yet"]);
        // UNKNOWN is not "fine" and not a conflict.
        assert_eq!(pr(3, &[], "UNKNOWN").merge_words(), Some("conflicts: not known yet"));
        assert_eq!(pr(3, &[], "MERGEABLE").merge_words(), None);
        assert_eq!(Item { merge: "DIRTY".into(), ..pr(3, &[], "UNKNOWN") }.merge_words(), None);
    }

    #[test]
    fn a_repository_with_many_open_says_that_it_was_not_all_read() {
        let w = Waiting { repo: "web".into(), open: 100, read: 10, ..Waiting::default() };
        assert_eq!(w.unread_words().as_deref(), Some("web: only the newest 10 of 100 or more open pull requests were read"));
        assert_eq!(Waiting { open: 57, read: 10, repo: "web".into(), ..Waiting::default() }.unread_words().as_deref(), Some("web: only the newest 10 of 57 open pull requests were read"));
        assert_eq!(Waiting { open: 12, read: 12, ..Waiting::default() }.unread_words(), None);
    }

    #[test]
    fn a_diff_belongs_to_one_repository_and_one_number() {
        let key = PrKey::new(Path::new("/w/core"), 12);
        assert!(key.is(Path::new("/w/core"), 12));
        assert!(!key.is(Path::new("/w/web"), 12), "#12 of another repository is not this one");
        assert!(!key.is(Path::new("/w/core"), 13));
    }

    #[test]
    fn the_age_of_the_last_fetch_is_said_in_plain_words() {
        assert_eq!(ago(59), "under an hour ago");
        assert_eq!(ago(3600), "1 hour ago");
        assert_eq!(ago(7 * 3600), "7 hours ago");
        assert_eq!(ago(86_400), "1 day ago");
        assert_eq!(ago(9 * 86_400), "9 days ago");
        let mut r = Repo { name: "core".into(), remote: true, fetched: Some(3 * 86_400), ..Repo::default() };
        assert_eq!(r.fetched_words(), "last fetch of any remote 3 days ago");
        r.fetched = None;
        assert_eq!(r.fetched_words(), "no fetch recorded");
        // Nothing to be behind of, so nothing to say.
        assert_eq!(Repo { remote: false, ..r.clone() }.fetched_words(), "");
        let rows = [r.clone(), Repo { name: "web".into(), remote: true, fetched: Some(20 * 86_400), ..Repo::default() }, Repo { name: "local".into(), ..Repo::default() }];
        assert_eq!(fetch_summary(&rows), "\"Behind\" is only as new as the last fetch. The oldest fetch is 20 days ago (web); 1 of 2 has no fetch recorded.");
        assert_eq!(fetch_summary(&[Repo::default()]), "");
    }

    #[test]
    fn a_remote_branch_of_the_same_name_is_found_among_the_remote_ones() {
        let refs = "refs/remotes/origin/HEAD\nrefs/remotes/origin/main\nrefs/remotes/fork/site/redesign\n";
        assert!(on_a_remote(refs, "site/redesign"));
        assert!(on_a_remote(refs, "main"));
        assert!(!on_a_remote(refs, "redesign"));
        assert!(!on_a_remote("", "main"));
    }

    #[test]
    fn a_row_says_first_what_matters_and_wraps_instead_of_cutting() {
        let r = Repo { changed: 5, other_unpushed: 7, stashes: 1, unread: Some("the stash".into()), ..row(Some("main"), Some("origin/main"), 2, 0, 0, 0) };
        assert_eq!(r.words(), "5 entries changed, 2 ahead, 7 other branches not pushed, 1 stash, could not read the stash");
        // Something that could not be read is never as urgent as work that is not pushed.
        assert!(Repo { unread: Some("x".into()), ..row(Some("main"), Some("origin/main"), 0, 0, 0, 0) }.level() > Repo { other_unpushed: 1, ..row(Some("main"), Some("origin/main"), 0, 0, 0, 0) }.level());
    }

    #[test]
    fn ahead_is_red_only_when_a_commit_is_on_no_remote() {
        let ahead = row(Some("main"), Some("origin/main"), 2, 0, 0, 0);
        assert_eq!((ahead.words().as_str(), ahead.level()), ("2 ahead", 2));
        let lost = Repo { unpushed: 2, ..ahead };
        assert_eq!((lost.words().as_str(), lost.level()), ("2 ahead, 2 commits on no remote", 1));
    }

    #[test]
    fn the_decorations_of_the_log_name_the_other_branches_once() {
        let log = "HEAD -> refs/heads/main, refs/heads/side, tag: refs/tags/v1, refs/remotes/o/x\n\nrefs/heads/side\nHEAD\nrefs/heads/feature/x, refs/heads/side\n";
        let got: Vec<String> = unpushed_heads(log, Some("main")).into_iter().collect();
        assert_eq!(got, ["feature/x", "side"]);
        // On a detached HEAD, "HEAD" alone is no branch, and every branch is another one.
        assert_eq!(unpushed_heads("HEAD, refs/heads/main\n", None).len(), 1);
    }

    #[test]
    fn the_top_line_of_the_table_describes_the_table() {
        let r = |name: &str| Repo { name: name.into(), ..row(Some("main"), Some("origin/main"), 0, 0, 0, 0) };
        let rows = [Repo { unpushed: 2, ..r("a") }, Repo { changed: 3, ..r("b") }, Repo { other_unpushed: 1, changed: 1, ..r("c") }, r("d")];
        assert_eq!(table_words(&rows), "4 repositories, 2 with work on no remote, 2 with changes");
        assert_eq!(table_words(&[r("d")]), "1 repository, none with work on no remote or changes");
        assert_eq!(table_words(&[]), "0 repositories");
        // A worktree's work counts for its repository.
        let wt = Repo { worktrees: vec![Repo { unpushed: 1, ..r("w") }], ..r("m") };
        assert_eq!(table_words(&[wt]), "1 repository, 1 with work on no remote");
    }

    #[test]
    fn a_detached_checkout_with_nothing_of_its_own_is_idle() {
        let idle = row(None, None, 0, 0, 0, 0);
        assert!(idle.idle_detached());
        for busy in [Repo { unpushed: 1, ..idle.clone() }, Repo { changed: 1, ..idle.clone() }, Repo { stashes: 1, ..idle.clone() }, Repo { error: Some("x".into()), ..idle.clone() }, row(Some("main"), Some("origin/main"), 0, 0, 0, 0)] {
            assert!(!busy.idle_detached(), "{busy:?}");
        }
    }

    #[test]
    fn a_row_with_other_work_or_something_unread_is_not_called_clean() {
        let clean = row(Some("main"), Some("origin/main"), 0, 0, 0, 0);
        assert_eq!((clean.words().as_str(), clean.level()), ("clean", 5));
        let other = Repo { other_unpushed: 2, ..clean.clone() };
        assert_eq!((other.words().as_str(), other.level()), ("2 other branches not pushed", 1));
        assert_eq!(Repo { other_unpushed: 1, ..clean.clone() }.words(), "1 other branch not pushed");
        let stash = Repo { stashes: 3, ..clean.clone() };
        assert_eq!((stash.words().as_str(), stash.level()), ("3 stashes", 4));
        // A detached HEAD with commits of its own ranks with the work that no remote has.
        let detached = Repo { unpushed: 2, ..row(None, None, 0, 0, 0, 0) };
        assert_eq!((detached.words().as_str(), detached.level()), ("on no branch, 2 commits on no remote", 1));
        // A look that failed is said, and is not a 0.
        let unread = Repo { unread: Some("the stash".into()), ..clean.clone() };
        assert_eq!((unread.words().as_str(), unread.level()), ("could not read the stash", 3));
        // Entries, not files: a new folder is one entry.
        assert_eq!(Repo { changed: 1, ..clean.clone() }.words(), "1 entry changed");
        assert_eq!(Repo { changed: 4, ..clean.clone() }.words(), "4 entries changed");
        assert_eq!(Repo { submodules: true, ..clean }.words(), "clean; edits inside submodules are not looked at");
    }

    #[test]
    fn a_fetch_that_writes_outside_the_remote_refs_is_refused() {
        let ok = "remote.origin.fetch +refs/heads/*:refs/remotes/origin/*\nremote.up.fetch refs/heads/main\nremote.up.fetch ^refs/heads/old\n";
        assert_eq!(refspecs_stay_in_remote_refs(ok), Ok(()));
        assert_eq!(refspecs_stay_in_remote_refs(""), Ok(()));
        let mirror = refspecs_stay_in_remote_refs("remote.origin.fetch +refs/*:refs/*\n").unwrap_err();
        assert!(mirror.contains("remote.origin.fetch") && mirror.contains("refs/*"), "{mirror}");
        assert!(refspecs_stay_in_remote_refs("remote.a.fetch +refs/heads/*:refs/remotes/a/*\nremote.b.fetch refs/heads/*:refs/heads/*").is_err());
    }

    #[test]
    fn the_fetch_keeps_local_tags_whatever_the_config_says() {
        assert!(fetch_args().contains(&"--no-prune-tags"), "{:?}", fetch_args());
    }

    #[test]
    fn the_fetch_goes_into_no_submodule() {
        assert!(fetch_args().contains(&"--no-recurse-submodules"), "{:?}", fetch_args());
    }

    #[test]
    fn the_fetch_starts_no_clean_up_of_its_own() {
        let a = fetch_args();
        let at = |x: &str| a.iter().position(|y| *y == x);
        // Both are settings put in front of the command, so that they hold for it.
        assert!(at("gc.auto=0").is_some_and(|i| i < at("fetch").unwrap()), "{a:?}");
        assert!(at("maintenance.auto=false").is_some_and(|i| i < at("fetch").unwrap()), "{a:?}");
    }

    #[test]
    fn the_question_names_the_repositories_and_what_a_yes_allows() {
        let q = trust_question(&[PathBuf::from("/w/core"), PathBuf::from("/w/web")]);
        assert!(q.contains("2 repositories") && q.contains("core, web"), "{q}");
        for word in ["any program the repository names", "hooks", "credential helper", "ssh command", "upload-pack", "git proxy", "insteadOf", "also covers the commits"] {
            assert!(q.contains(word), "{word} in {q}");
        }
        let many: Vec<PathBuf> = (0..15).map(|i| PathBuf::from(format!("/w/r{i}"))).collect();
        assert!(trust_question(&many).contains("r11, and 3 more"));
    }

    #[test]
    fn many_jobs_keep_their_order() {
        let v: Vec<usize> = (0..50).collect();
        assert_eq!(in_turn(&v, 4, |x| x * 2), (0..50).map(|x| x * 2).collect::<Vec<_>>());
        assert!(in_turn(&Vec::<usize>::new(), 4, |x| *x).is_empty());
    }
}

pub const USAGE: &str = "kernel-cli fleet [FOLDER] [--json]\n\n  FOLDER  a folder with repositories in it, up to three folders down (default: this folder)\n  --json  the answer as JSON\n\nOne line for each repository: its branch, what is changed, what is not pushed, what is behind. What needs you comes first. Looking writes nothing and does not fetch, so \"behind\" is as old as the last fetch, which each line says.\nExit 0 when every repository was read, 5 when none was found or one could not be read (it is named), 2 when the folder is wrong.";

/// `kernel-cli fleet ...`: what to print, what to print on the error line, and the exit code.
pub fn cli(args: &[String]) -> (String, String, i32) {
    match run(args) {
        Ok((out, code)) => (out, String::new(), code),
        Err(e) => (String::new(), e, 2),
    }
}

fn row_json(r: &Repo) -> serde_json::Value {
    serde_json::json!({
        "name": r.name, "path": r.path.display().to_string(), "branch": r.branch, "upstream": r.upstream,
        "ahead": r.ahead, "behind": r.behind, "unpushed": r.unpushed, "changed": r.changed,
        "stashes": r.stashes, "other_unpushed": r.other_unpushed, "words": r.words(), "fetched": r.fetched_words(),
        "error": r.error, "unread": r.unread,
        "worktrees": r.worktrees.iter().map(row_json).collect::<Vec<_>>(),
    })
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let (mut folder, mut json) = (None, false);
    for w in args {
        match w.as_str() {
            "--json" => json = true,
            f if f.starts_with("--") => return Err(format!("fleet has no {f}\n\n{USAGE}")),
            f if folder.is_none() => folder = Some(f.to_string()),
            f => return Err(format!("{f} is a second folder: fleet takes one")),
        }
    }
    let folder = std::path::absolute(folder.as_deref().unwrap_or(".")).map_err(|e| e.to_string())?;
    if !folder.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    let s = survey_report(&folder);
    let all = |r: &Repo| std::iter::once(r.clone()).chain(r.worktrees.clone()).collect::<Vec<_>>();
    let unread: Vec<String> = s.repos.iter().flat_map(all).filter(|r| r.error.is_some() || r.unread.is_some()).map(|r| r.name).collect();
    let code = if s.repos.is_empty() || !unread.is_empty() { 5 } else { 0 };
    if json {
        let v = serde_json::json!({"folder": folder.display().to_string(), "summary": table_words(&s.repos), "exit": code, "notes": s.notes, "repos": s.repos.iter().map(row_json).collect::<Vec<_>>()});
        return Ok((format!("{v:#}\n"), code));
    }
    let mut out = format!("{}: {}\n", folder.display(), table_words(&s.repos));
    if s.repos.is_empty() {
        out += "Not checked: no repository was found in this folder or three folders down.\n";
    }
    for n in &s.notes {
        out += &format!("{n}\n");
    }
    let line = |r: &Repo, indent: &str| {
        let fetch = if r.fetched_words().is_empty() { String::new() } else { format!(" ({})", r.fetched_words()) };
        format!("{indent}{:<24} {:<16} {}{fetch}\n", r.name, r.on(), r.words())
    };
    for r in &s.repos {
        out += &line(r, "");
        for w in &r.worktrees {
            out += &line(w, "  worktree ");
        }
    }
    Ok((out, code))
}

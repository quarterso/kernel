//! Which folders may run what they bring: their Git hooks and configured programs, language servers, formatters,
//! tasks, tests, debug sessions and agents. Until a folder is trusted, Kernel only reads it (docs/kernel-trust.md).
//!
//! One trust covers the folder and the repositories inside it at that moment. A repository that appears later asks
//! again, unless the person chose "also what comes later". In a folder without a repository so does a plain folder that
//! appears later: an unpacked download has no `.git` either. A trust is kept by the real folder (links resolved, case and
//! drive letter folded on Windows) and the repository's first commit, so a folder replaced under the same name asks again.
//! A fork and a second clone have the same first commit, so the yes is also kept with the `.git` itself, by when that folder
//! was made and its number on the disk ([`mark`]). Commits, pulls and Git's own cleaning leave both as they are. A copy that
//! is put back from a backup, or moved here from another disk, asks once more.
//! A repository whose first commit cannot be read, most often because it has none yet, is kept with what stands in it, as the
//! suite's own answers do it (`quarter_engine::git::Answers`). While the program that was told yes is open, a change of its
//! files does not ask again, as long as it is the same `.git`.
//! None is kept for a folder where anything lands, such as Downloads (`quarter_engine::git::never_kept`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use quarter_engine::git::{made, mark, turn, uncommitted, Made};
use serde::{Deserialize, Serialize};

/// The file in Kernel's settings folder.
pub const FILE: &str = "trusted-folders.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trusted {
    /// The real folder, as [`key`] gives it.
    pub folder: String,
    /// The first commit of its repository when it was trusted, if it is one.
    #[serde(default)]
    pub first_commit: Option<String>,
    /// For a repository whose first commit could not be read: what stood in it when it was trusted
    /// ([`quarter_engine::git::uncommitted`]). None beside a first commit, and when there was too much to look through: then the
    /// trust is for the run of the program in which it was given. A trust from before this was kept asks once more.
    #[serde(default)]
    pub uncommitted: Option<String>,
    /// The repositories inside it when it was trusted, as [`key`] gives them.
    #[serde(default)]
    pub inside: Vec<String>,
    /// Which `.git` each of these repositories had when it was trusted, the folder itself included, by its [`key`]. See
    /// [`mark`]. None for a trust from before this was kept, which asks once more.
    #[serde(default)]
    pub marks: BTreeMap<String, String>,
    /// For a folder without a repository: the plain folders inside it when it was trusted, as [`key`] gives them. None for a
    /// repository, and for a trust from before this was kept, which asks once more.
    #[serde(default)]
    pub plain: Option<Vec<String>>,
    /// Also what comes later under it. Off unless the person chose it.
    #[serde(default)]
    pub later_too: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub folders: Vec<Trusted>,
}

/// How a folder is known: the canonical path, with `\` as `/`, and on Windows the case folded. None when it is not there.
pub fn key(folder: &Path) -> Option<String> {
    let real = std::fs::canonicalize(folder).ok()?;
    Some(fold(&real))
}

fn fold(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.strip_prefix("//?/").map(str::to_string).unwrap_or(s);
    let s = s.trim_end_matches('/').to_string();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

/// The folder of a key, for a call to the disk. The key of a folder on the network has `unc/server/share` for
/// `\\?\UNC\server\share`. That is no path, and it stays so because the settings that are kept on this computer have it.
fn place(key: &str) -> PathBuf {
    key.strip_prefix("unc/").map_or_else(|| key.into(), |share| format!("//{share}").into())
}

/// Whether `inner` is `outer` or inside it, by whole names: `/a/bc` is not inside `/a/b`.
fn within(inner: &str, outer: &str) -> bool {
    inner == outer || inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with('/')) || outer.is_empty()
}

/// What Kernel knows of a folder when it asks: its key, the key of the repository it is in, and that repository's first
/// commit. Kept apart from the disk so the rule can be tested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub folder: String,
    pub repo: Option<String>,
    pub first_commit: Option<String>,
    /// Which `.git` that repository has now, see [`mark`]. Only looked at when it can matter, see [`known`].
    pub mark: Option<String>,
    /// Of a repository without a readable first commit: what stands in it now. Only looked at when it can matter, see [`known`].
    pub uncommitted: Option<String>,
    /// The yes to that repository was given in this run of the program, and it still has the same `.git`.
    pub said_now: bool,
}

impl Trusted {
    /// Whether the `.git` of this repository is the one that was there when it was trusted.
    fn same_git(&self, repo: &str, now: &Option<String>) -> bool {
        now.is_some() && self.marks.get(repo) == now.as_ref()
    }
}

impl Store {
    pub fn read(settings: &Path) -> Store {
        std::fs::read_to_string(settings.join(FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    /// Writes the whole file again, through a file beside it, so a reader never sees half of it.
    pub fn write(&self, settings: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(settings)?;
        let half = settings.join(format!("{FILE}.{}.tmp", std::process::id()));
        std::fs::write(&half, serde_json::to_string_pretty(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(&half, settings.join(FILE))
    }

    /// The rule. A folder is trusted when a kept trust covers it and nothing changed under it.
    pub fn allows(&self, s: &Seen) -> bool {
        self.folders.iter().any(|t| {
            if !within(&s.folder, &t.folder) {
                return false;
            }
            match &s.repo {
                // The trusted folder is this repository: the same first commit and the same .git, or it was replaced. A fork
                // has the first commit too. Two without one are not the same for that: then what stands there has to be the same.
                Some(r) if *r == t.folder => t.plain.is_none() && match (&t.first_commit, &s.first_commit) {
                    (Some(a), Some(b)) => a == b && t.same_git(r, &s.mark),
                    (None, None) => s.said_now || t.uncommitted.is_some() && t.uncommitted == s.uncommitted,
                    _ => false,
                },
                // A repository inside: one that was there when trusted, or the person said "also later".
                Some(r) if within(r, &t.folder) => t.later_too || t.inside.contains(r) && t.same_git(r, &s.mark),
                // The folder sits in a repository above the trusted folder: that repository was not trusted.
                Some(_) => false,
                // No repository here. When the trusted folder was one, it was replaced. Else the folder itself, and what
                // was in it.
                None => t.plain.as_ref().is_some_and(|p| s.folder == t.folder || t.later_too || p.contains(&s.folder)),
            }
        })
    }

    pub fn trust(&mut self, t: Trusted) {
        self.folders.retain(|x| x.folder != t.folder);
        self.folders.push(t);
    }

    pub fn forget(&mut self, folder: &str) {
        self.folders.retain(|x| x.folder != folder);
    }
}

/// Kernel's settings folder, set once when the window or `kernel-cli` starts. Unset, nobody can say what is trusted, so
/// nothing is.
static SETTINGS: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The yes to a repository without a readable first commit that was given since this program was started, with its `.git` at
/// that moment.
static SAID: Mutex<Vec<(String, Made)>> = Mutex::new(Vec::new());

/// Keeps which `.git` was trusted in this run, or with None forgets it.
fn remember(folder: &str, git: Option<Made>) {
    if let Ok(mut all) = SAID.lock() {
        all.retain(|x| x.0 != folder);
        all.extend(git.map(|g| (folder.to_string(), g)));
    }
}

fn said_now(folder: &str) -> bool {
    let was = SAID.lock().ok().and_then(|all| all.iter().find(|x| x.0 == folder).map(|x| x.1));
    was.is_some() && was == made(&place(folder))
}

/// The first words of every refusal, so the window knows to show the trust bar.
pub const ASK: &str = "Kernel has not run anything from this folder.";

pub fn set_settings(dir: &Path) {
    let _ = SETTINGS.set(dir.to_path_buf());
}

/// The repository a folder is in: the nearest folder above it, or itself, with a `.git`.
fn repo_of(folder: &Path) -> Option<PathBuf> {
    folder.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

/// What Kernel sees of a folder now.
pub fn seen(folder: &Path) -> Option<Seen> {
    let repo = repo_of(folder);
    Some(Seen { folder: key(folder)?, repo: repo.as_deref().and_then(key), first_commit: repo.as_deref().and_then(quarter_engine::git::first_commit), mark: None, uncommitted: None, said_now: false })
}

/// The same with which `.git` it is, and with what tells a repository without a readable first commit from another one. That can
/// read the whole folder, so it is done only for a repository that is in the store, and not when the yes was given in this run.
fn known(store: &Store, mut s: Seen) -> Seen {
    let Some(repo) = s.repo.clone() else { return s };
    if store.folders.iter().any(|t| t.marks.contains_key(&repo)) {
        s.mark = mark(&place(&repo));
    }
    if s.first_commit.is_some() {
        return s;
    }
    let Some(t) = store.folders.iter().find(|t| t.folder == repo && t.plain.is_none() && t.first_commit.is_none()) else { return s };
    s.said_now = said_now(&repo);
    if !s.said_now && t.uncommitted.is_some() {
        s.uncommitted = uncommitted(&place(&repo)).ok();
    }
    s
}

/// The turn to change the list: see [`turn`].
fn my_turn(settings: &Path) -> Option<std::fs::File> {
    std::fs::create_dir_all(settings).ok()?;
    turn(&settings.join(FILE))
}

/// Whether the project's own programs may run in this folder now.
pub fn allowed(folder: &Path) -> bool {
    let Some(dir) = SETTINGS.get() else { return false };
    let mut store = Store::read(dir);
    // One that was kept before this rule counts no more. The top of the disk has the key "".
    store.folders.retain(|t| !t.folder.is_empty() && !quarter_engine::git::never_kept(&place(&t.folder)));
    seen(folder).is_some_and(|s| store.allows(&known(&store, s)))
}

/// Ok when allowed; otherwise the words of the trust bar.
pub fn check(folder: &Path) -> Result<(), String> {
    if allowed(folder) {
        return Ok(());
    }
    // Why a folder asks that was trusted already, and what ends it.
    let again = seen(folder).is_some_and(|s| s.repo.is_some() && s.first_commit.is_none() && list().iter().any(|t| s.repo.as_ref() == Some(&t.folder) && t.plain.is_none() && t.first_commit.is_none()));
    let other = seen(folder).is_some_and(|s| s.first_commit.is_some() && list().iter().any(|t| s.repo.as_ref() == Some(&t.folder) && t.first_commit == s.first_commit));
    let why = if again {
        " It has no first commit that can be read, so a change of its files asks again. After a first commit it does not."
    } else if other {
        " A repository with the same first commit was trusted here. This is a different copy of it, such as a fork or a new clone, or the trust is from an older version of Kernel."
    } else {
        ""
    };
    Err(format!("{ASK} Its Git hooks, tools, tests and agents wait until you trust it.{why}"))
}

/// The repositories under a folder now, a few levels down, past the folders that only hold builds and packages.
fn repos_inside(folder: &Path, depth: usize, out: &mut Vec<String>) {
    if depth == 0 || out.len() > 2000 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(folder) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        // A link is never followed: what it leads to is not inside.
        if !e.file_type().is_ok_and(|t| t.is_dir()) || matches!(name.as_str(), ".git" | "node_modules" | "target" | ".venv" | "build" | "dist") {
            continue;
        }
        if p.join(".git").exists() {
            out.extend(key(&p));
        }
        repos_inside(&p, depth - 1, out);
    }
}

/// The plain folders under a folder now, without what lies in a repository of its own. What is in a folder of packages or
/// of a build tool is not listed, so a program started in there asks.
fn plain_inside(folder: &Path) -> Vec<String> {
    let (mut out, mut next) = (vec![], vec![folder.to_path_buf()]);
    while let Some(d) = next.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            // A link is never followed: what it leads to is not inside.
            if !e.file_type().is_ok_and(|t| t.is_dir()) || p.join(".git").exists() {
                continue;
            }
            if out.len() == 20_000 {
                return out;
            }
            out.extend(key(&p));
            if !matches!(e.file_name().to_string_lossy().as_ref(), "node_modules" | "target" | ".venv") {
                next.push(p);
            }
        }
    }
    out
}

/// The trust of a folder and what is in it now, as [`Store::trust`] takes it. Nothing is kept yet.
pub fn entry(folder: &Path, later_too: bool) -> Result<Trusted, String> {
    let s = seen(folder).ok_or("This folder is not there any more.")?;
    // The repository the folder is in is what runs its hooks: trust is kept for it.
    let at = s.repo.clone().filter(|r| within(&s.folder, r)).unwrap_or(s.folder.clone());
    let real = place(&at);
    if at.is_empty() || quarter_engine::git::never_kept(&real) {
        return Err(format!("Anything can land in {}, so it is never trusted. Open the project in a folder of its own, or make it a Git repository of its own there.", if at.is_empty() { "/".to_string() } else { real.display().to_string() }));
    }
    let mut inside = vec![];
    repos_inside(&real, 4, &mut inside);
    let plain = s.repo.is_none().then(|| plain_inside(&real));
    let uncommitted = if plain.is_none() && s.first_commit.is_none() { uncommitted(&real).ok() } else { None };
    let marks = plain.is_none().then_some(&at).into_iter().chain(&inside).filter_map(|r| Some((r.clone(), mark(&place(r))?))).collect();
    Ok(Trusted { folder: at, first_commit: s.first_commit, uncommitted, inside, marks, plain, later_too })
}

/// Trusts a folder and what is in it now; `later_too` also what comes later under it.
pub fn trust_now(folder: &Path, later_too: bool) -> Result<(), String> {
    let dir = SETTINGS.get().ok_or("Kernel's settings folder is not known.")?;
    let t = entry(folder, later_too)?;
    let (at, loose) = (t.folder.clone(), t.first_commit.is_none());
    let real = place(&at);
    // Of a .git that only leads to another folder nobody sees here when that one changes.
    let own = t.plain.is_none() && loose && real.join(".git").symlink_metadata().is_ok_and(|m| m.is_dir());
    let git = if own { made(&real) } else { None };
    // Neither what stands there nor its .git tells it from another one: then no yes holds, not even for this run.
    if t.plain.is_none() && loose && t.uncommitted.is_none() && git.is_none() {
        return Err(uncommitted(&real).err().unwrap_or_else(|| "Its files changed while they were read. Try again.".into()));
    }
    if t.plain.is_none() && !loose && !t.marks.contains_key(&at) {
        return Err(format!("Whether the .git of {} is that of a different copy cannot be determined, so no trust can be kept. Its folder cannot be read, or the disk keeps neither a time nor a number for it.", real.display()));
    }
    {
        let _turn = my_turn(dir);
        let mut store = Store::read(dir);
        store.trust(t);
        store.write(dir).map_err(|e| format!("Trust was not kept: {e}"))?;
    }
    remember(&at, git);
    // The suite's own answer (Quarter/trusted-projects.json), which Fetch all and the other apps ask, says the same.
    if let Some(a) = quarter_engine::git::Answers::mine() {
        let said = a.say(&real, true);
        // Without a first commit that answer is for what stands there now, and there can be too much of it. Then the other
        // apps ask by themselves.
        if !loose {
            said?;
        }
    }
    Ok(())
}

/// After a commit that Kernel made in a trusted repository: when it was the first one, the trust is kept with it, so
/// that the person's own commit does not look like a replaced folder.
pub(crate) fn committed(root: &Path) {
    let (Some(dir), Some(s)) = (SETTINGS.get(), seen(root)) else { return };
    let turn = my_turn(dir);
    let mut store = Store::read(dir);
    let s = known(&store, s);
    if store.allows(&s) {
        return;
    }
    // Only a trust that was bound to this repository, or the commit of whatever stands there would be filled in.
    let Some(t) = store.folders.iter_mut().find(|t| s.repo.as_ref() == Some(&t.folder) && t.plain.is_none() && t.first_commit.is_none() && (t.uncommitted.is_some() || said_now(&t.folder))) else { return };
    (t.first_commit, t.uncommitted) = (s.first_commit.clone(), None);
    let at = t.folder.clone();
    // The yes in this run was to this .git too, and one from before was to what stood here when Kernel asked before the commit.
    t.marks.extend(mark(&place(&at)).map(|m| (at.clone(), m)));
    if store.write(dir).is_err() {
        return;
    }
    drop(turn);
    remember(&at, None);
    if let Some(a) = quarter_engine::git::Answers::mine() {
        // A no that was said in another app stays.
        if a.answer(root) != Some(false) {
            let _ = a.say(root, true);
        }
    }
}

/// The kept trusts, for Settings. Empty when no settings folder is known.
pub fn list() -> Vec<Trusted> {
    SETTINGS.get().map(|d| Store::read(d).folders).unwrap_or_default()
}

/// Settings, Remove: the folder runs nothing of its own again until it is trusted again.
pub fn remove(folder: &str) -> Result<(), String> {
    let dir = SETTINGS.get().ok_or("Kernel's settings folder is not known.")?;
    {
        let _turn = my_turn(dir);
        let mut s = Store::read(dir);
        s.forget(folder);
        s.write(dir).map_err(|e| e.to_string())?;
    }
    remember(folder, None);
    if let Some(a) = quarter_engine::git::Answers::mine() {
        a.say(&place(folder), false)?;
    }
    Ok(())
}

/// Settings, "Also what comes later": on or off for one trusted folder.
pub fn set_later_too(folder: &str, on: bool) -> Result<(), String> {
    let dir = SETTINGS.get().ok_or("Kernel's settings folder is not known.")?;
    let _turn = my_turn(dir);
    let mut s = Store::read(dir);
    let t = s.folders.iter_mut().find(|t| t.folder == folder).ok_or("That folder is not trusted.")?;
    t.later_too = on;
    s.write(dir).map_err(|e| e.to_string())
}

/// The settings a repository's own `.git/config` can hold that start a program or bring in another file. `-c` cannot
/// switch these off, so a repository that has one runs no Git in Kernel until it is trusted.
const RUNS: &[&str] = &[
    "include.path", "includeif.", "filter.", ".textconv", ".command", "core.fsmonitor", "core.sshcommand", "core.pager",
    "core.editor", "core.askpass", "core.hookspath", "credential.helper", "gpg.program", "gpg.ssh.program",
    "gpg.x509.program", "diff.external", "sequence.editor", "uploadpack.packobjectshook", "remote.", "url.",
];

/// The first setting of a repository's own config that would start a program, with its name: "filter.lfs.smudge".
/// Reads the file only; runs nothing. `remote.X.receivepack`, `uploadpack` and `vcs` are programs too; a plain
/// `remote.origin.url` is not.
pub fn names_a_program(config: &str) -> Option<String> {
    let mut section = String::new();
    for line in config.lines() {
        let l = line.trim();
        if l.starts_with('#') || l.starts_with(';') || l.is_empty() {
            continue;
        }
        if let Some(head) = l.strip_prefix('[').and_then(|h| h.split(']').next()) {
            // [filter "lfs"] is filter.lfs; [includeIf "gitdir:..."] is includeif.
            let mut w = head.splitn(2, char::is_whitespace);
            let name = w.next().unwrap_or("").to_lowercase();
            let sub = w.next().map(|x| x.trim().trim_matches('"').to_string());
            section = match sub { Some(x) => format!("{name}.{x}"), None => name };
            if section.starts_with("includeif") || section == "include" {
                return Some(section);
            }
            continue;
        }
        let k = l.split('=').next().unwrap_or("").trim().to_lowercase();
        let full = format!("{section}.{k}");
        let low = full.to_lowercase();
        let program = match () {
            _ if low.starts_with("remote.") => k == "receivepack" || k == "uploadpack" || k == "vcs" || k == "proxy",
            _ if low.starts_with("url.") => false,
            _ => RUNS.iter().any(|r| if r.starts_with('.') { low.ends_with(r) } else { low.starts_with(r) }),
        };
        if program {
            return Some(full);
        }
    }
    None
}

/// What every Git call carries in a folder that is not trusted, besides `GIT_CONFIG_NOSYSTEM=1` and the others in
/// [`ENV`]. `hooks` is an empty folder of Kernel's own.
pub fn restricted_args(hooks: &Path) -> Vec<String> {
    let h = hooks.to_string_lossy();
    [
        format!("core.hooksPath={h}"),
        "core.fsmonitor=false".into(),
        "core.pager=cat".into(),
        "core.sshCommand=ssh".into(),
        "core.editor=false".into(),
        "diff.external=".into(),
        "protocol.ext.allow=never".into(),
    ]
    .into_iter()
    .flat_map(|c| ["-c".to_string(), c])
    .collect()
}

pub const ENV: &[(&str, &str)] = &[("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_TERMINAL_PROMPT", "0"), ("GIT_PAGER", "cat"), ("GIT_EXTERNAL_DIFF", "")];

/// Drops the entries of a PATH that are empty or relative, so a program is never looked for in the project.
pub fn safe_path(path: &std::ffi::OsStr) -> Vec<PathBuf> {
    std::env::split_paths(path).filter(|p| !p.as_os_str().is_empty() && p.is_absolute()).collect()
}

/// For the tests of this crate: a folder where everything is trusted, and settings of their own that say so, so that no
/// test reads or writes what the person trusts.
#[cfg(test)]
pub(crate) fn room() -> PathBuf {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let base = std::env::temp_dir().join(format!("kernel-unit-{}", std::process::id()));
    ONCE.call_once(|| {
        std::fs::create_dir_all(base.join("room")).unwrap();
        let mut s = Store::default();
        s.trust(entry(&base.join("room"), true).unwrap());
        s.write(&base.join("settings")).unwrap();
        set_settings(&base.join("settings"));
    });
    assert_eq!(SETTINGS.get(), Some(&base.join("settings")), "another test set the settings folder first");
    base.join("room")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(folder: &str, repo: Option<&str>, first: Option<&str>) -> Seen {
        Seen { folder: folder.into(), repo: repo.map(String::from), first_commit: first.map(String::from), mark: Some("own".into()), uncommitted: None, said_now: false }
    }

    fn marks(repo: &str) -> BTreeMap<String, String> {
        BTreeMap::from([(repo.to_string(), "own".to_string())])
    }

    fn code_trusted(later_too: bool) -> Store {
        let mut s = Store::default();
        s.trust(Trusted { folder: "/home/me/code".into(), first_commit: None, uncommitted: None, inside: vec!["/home/me/code/drone".into()], marks: marks("/home/me/code/drone"), plain: Some(vec!["/home/me/code/notes".into()]), later_too });
        s
    }

    #[test]
    fn a_repository_that_was_inside_when_trusted_is_trusted_and_a_later_clone_is_not() {
        let s = code_trusted(false);
        assert!(s.allows(&seen("/home/me/code/drone/src", Some("/home/me/code/drone"), Some("aaa"))));
        assert!(!s.allows(&seen("/home/me/code/hostile", Some("/home/me/code/hostile"), Some("bbb"))), "a later clone asks again");
        assert!(code_trusted(true).allows(&seen("/home/me/code/hostile", Some("/home/me/code/hostile"), Some("bbb"))), "unless 'also later' was chosen");
        assert!(s.allows(&seen("/home/me/code/notes", None, None)), "a plain folder inside is covered");
    }

    /// canonicalize gives `\\?\UNC\server\share\p` for a folder on the network (Microsoft, "Maximum Path Length Limitation").
    /// Its key was asked for as a path, below the current folder, so nothing was found there and no trust could be kept.
    #[test]
    fn a_key_leads_back_to_its_folder_also_on_the_network() {
        for (real, key, back) in [
            (r"\\?\UNC\server\share\drone", "unc/server/share/drone", "//server/share/drone"),
            (r"\\?\C:\w\drone", "c:/w/drone", "c:/w/drone"),
            ("/w/unc/drone", "/w/unc/drone", "/w/unc/drone"),
        ] {
            assert_eq!(fold(Path::new(real)).to_lowercase(), key);
            assert_eq!(place(key), PathBuf::from(back));
        }
    }

    /// The same on a real share: the one that Windows itself has for each drive, which only an administrator can open.
    #[cfg(windows)]
    #[test]
    fn a_repository_on_a_network_share_can_be_trusted() {
        let dir = std::env::temp_dir().join(format!("kernel-trust-share-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".git/objects")).unwrap();
        let real = std::fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
        let share = PathBuf::from(real.trim_start_matches(r"\\?\").replacen(':', "$", 1).replacen("", r"\\localhost\", 1));
        if share.is_dir() {
            let t = entry(&share, false).unwrap();
            assert!(t.folder.starts_with("unc/localhost/"), "{}", t.folder);
            assert!(t.marks.contains_key(&t.folder), "its .git was not found: {t:?}");
        } else {
            eprintln!("not run: {} cannot be opened", share.display());
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_plain_folder_that_comes_later_asks_as_a_later_clone_does() {
        let s = code_trusted(false);
        assert!(s.allows(&seen("/home/me/code", None, None)));
        for later in ["/home/me/code/unpacked", "/home/me/code/notes/unpacked"] {
            assert!(!s.allows(&seen(later, None, None)), "{later} asks");
            assert!(code_trusted(true).allows(&seen(later, None, None)), "unless 'also later' was chosen");
        }
        assert!(!s.allows(&seen("/home/me/code", Some("/home/me/code"), None)), "a .git that is put there later makes it another project");
        // A trust from before the plain folders were kept.
        let old: Store = serde_json::from_str(r#"{"folders":[{"folder":"/w/p","first_commit":null},{"folder":"/w/r","first_commit":"aaa"}]}"#).unwrap();
        assert!(!old.allows(&seen("/w/p", None, None)));
        // One from before the .git was kept fits a fork as well, so it asks once more. With it, it holds.
        assert!(!old.allows(&seen("/w/r", Some("/w/r"), Some("aaa"))));
        let new: Store = serde_json::from_str(r#"{"folders":[{"folder":"/w/r","first_commit":"aaa","marks":{"/w/r":"own"}}]}"#).unwrap();
        assert!(new.allows(&seen("/w/r", Some("/w/r"), Some("aaa"))));
    }

    #[test]
    fn names_are_whole_folders_and_outside_is_never_trusted() {
        let s = code_trusted(true);
        assert!(!s.allows(&seen("/home/me/codex", None, None)));
        assert!(!s.allows(&seen("/home/me", None, None)));
        assert!(!s.allows(&seen("/elsewhere/repo", Some("/elsewhere/repo"), None)), "a link inside that leads out is keyed where it leads");
    }

    #[test]
    fn a_repository_replaced_under_the_same_name_asks_again() {
        let mut s = Store::default();
        s.trust(Trusted { folder: "/w/drone".into(), first_commit: Some("aaa".into()), uncommitted: None, inside: vec![], marks: marks("/w/drone"), plain: None, later_too: false });
        assert!(s.allows(&seen("/w/drone", Some("/w/drone"), Some("aaa"))));
        assert!(!s.allows(&seen("/w/drone", Some("/w/drone"), Some("zzz"))));
        assert!(!s.allows(&seen("/w/drone", None, None)), "replaced by a folder without a repository");
        s.forget("/w/drone");
        assert!(!s.allows(&seen("/w/drone", Some("/w/drone"), Some("aaa"))));
    }

    /// The first commit of a fork is that of the project, so the first commit alone let a fork have the yes.
    #[test]
    fn a_fork_with_the_same_first_commit_is_not_the_repository_that_was_trusted() {
        let mut s = Store::default();
        s.trust(Trusted { folder: "/w/drone".into(), first_commit: Some("aaa".into()), uncommitted: None, inside: vec![], marks: marks("/w/drone"), plain: None, later_too: false });
        let now = |repo: &str, mark: Option<&str>| Seen { mark: mark.map(String::from), ..seen(repo, Some(repo), Some("aaa")) };
        assert!(s.allows(&now("/w/drone", Some("own"))));
        assert!(!s.allows(&now("/w/drone", Some("of the fork"))) && !s.allows(&now("/w/drone", None)));
        // The same for a repository in a trusted folder, unless what comes later was trusted too.
        let inside = "/home/me/code/drone";
        assert!(code_trusted(false).allows(&now(inside, Some("own"))) && !code_trusted(false).allows(&now(inside, Some("of the fork"))));
        assert!(!code_trusted(false).allows(&now(inside, None)) && code_trusted(true).allows(&now(inside, Some("of the fork"))));
    }

    /// No first commit was the same as no first commit, so an old yes fitted any repository without one.
    #[test]
    fn two_repositories_without_a_first_commit_are_not_the_same_for_that() {
        let mut s = Store::default();
        s.trust(Trusted { folder: "/w/new".into(), first_commit: None, uncommitted: Some("mine".into()), inside: vec![], marks: BTreeMap::new(), plain: None, later_too: false });
        let now = |stands: Option<&str>| Seen { uncommitted: stands.map(String::from), ..seen("/w/new", Some("/w/new"), None) };
        assert!(s.allows(&now(Some("mine"))));
        assert!(!s.allows(&now(Some("theirs"))) && !s.allows(&now(None)));
        assert!(!s.allows(&seen("/w/new", Some("/w/new"), Some("aaa"))), "one with a commit in its place");
        assert!(s.allows(&Seen { said_now: true, ..now(Some("mine, and more")) }), "a change in the run of the yes");
        // A trust from before, which was bound to nothing, and one with a commit whose repository has none now.
        let old: Store = serde_json::from_str(r#"{"folders":[{"folder":"/w/new","first_commit":null},{"folder":"/w/r","first_commit":"aaa"}]}"#).unwrap();
        assert!(!old.allows(&now(None)) && !old.allows(&now(Some("mine"))) && !old.allows(&seen("/w/r", Some("/w/r"), None)));
    }

    #[test]
    fn a_folder_inside_a_repository_above_the_trusted_one_is_not_trusted() {
        let mut s = Store::default();
        s.trust(Trusted { folder: "/w/mono/tools".into(), first_commit: None, uncommitted: None, inside: vec![], marks: BTreeMap::new(), plain: Some(vec![]), later_too: false });
        assert!(!s.allows(&seen("/w/mono/tools", Some("/w/mono"), Some("aaa"))), "the repository's hooks belong to /w/mono");
    }

    #[test]
    fn a_repository_config_that_names_a_program_is_found() {
        assert_eq!(names_a_program("[core]\n\trepositoryformatversion = 0\n[remote \"origin\"]\n\turl = https://x/y.git\n"), None);
        for (config, key) in [
            ("[core]\n\tfsmonitor = ./evil.sh\n", "core.fsmonitor"),
            ("[filter \"lfs\"]\n\tsmudge = git-lfs smudge -- %f\n", "filter.lfs.smudge"),
            ("[diff \"png\"]\n\ttextconv = ./show\n", "diff.png.textconv"),
            ("[include]\n\tpath = ../other\n", "include"),
            ("[includeIf \"gitdir:/x/\"]\n\tpath = ../other\n", "includeif.gitdir:/x/"),
            ("[credential]\n\thelper = ./steal\n", "credential.helper"),
            ("[remote \"o\"]\n\tuploadpack = ./x\n", "remote.o.uploadpack"),
            ("[core]\n\tsshCommand = ./x\n", "core.sshcommand"),
        ] {
            assert_eq!(names_a_program(config).map(|k| k.to_lowercase()), Some(key.to_lowercase()), "{config}");
        }
    }

    #[test]
    fn restricted_git_switches_off_hooks_and_programs() {
        let a = restricted_args(Path::new("/k/empty-hooks")).join(" ");
        for want in ["core.hooksPath=/k/empty-hooks", "core.fsmonitor=false", "protocol.ext.allow=never", "diff.external="] {
            assert!(a.contains(want), "{a}");
        }
        assert!(ENV.contains(&("GIT_CONFIG_NOSYSTEM", "1")));
    }

    #[test]
    fn relative_and_empty_path_entries_are_dropped() {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let abs = if cfg!(windows) { r"C:\Tools" } else { "/usr/bin" };
        let p = safe_path(std::ffi::OsStr::new(&format!(".{sep}{sep}bin{sep}{abs}")));
        assert_eq!(p, vec![PathBuf::from(abs)]);
    }

    #[test]
    fn the_store_is_written_whole_and_read_back() {
        let dir = std::env::temp_dir().join(format!("kernel-trust-{}", std::process::id()));
        let s = code_trusted(false);
        s.write(&dir).unwrap();
        assert_eq!(Store::read(&dir), s);
        let _ = std::fs::remove_dir_all(dir);
    }
}

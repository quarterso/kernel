//! The folder a person opened: its files, read lazily, and a cheap sign that a new checkpoint is there.
//! Nothing here writes.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use quarter_engine::reach::near;

/// Files over this are not read into a tab.
pub const MAX_PREVIEW: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
}

/// The visible rows of the file tree: folders first, then files, each by name without case.
/// Only expanded folders are read, so a big repository costs what is on screen.
pub fn tree_rows(root: &Path, expanded: &HashSet<PathBuf>) -> Vec<TreeRow> {
    let mut out = vec![];
    walk(root, 0, expanded, &mut out);
    out
}

fn walk(dir: &Path, depth: usize, expanded: &HashSet<PathBuf>, out: &mut Vec<TreeRow>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut items: Vec<(bool, String, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_name() != ".git")
        .map(|e| {
            // file_type does not follow links, so a link to a folder above cannot loop.
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            (is_dir, e.file_name().to_string_lossy().into_owned(), e.path())
        })
        .collect();
    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())).then_with(|| a.1.cmp(&b.1)));
    for (is_dir, name, path) in items {
        let open = is_dir && expanded.contains(&path);
        out.push(TreeRow { path: path.clone(), name, depth, is_dir, expanded: open });
        if open {
            walk(&path, depth + 1, expanded, out);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preview {
    Text(Vec<String>),
    Binary(u64),
    TooBig(u64),
    Missing(String),
}

/// The text of a UTF-16 file, known by the mark it starts with, and whether the low byte comes first. None for all else, also
/// for one that is cut in the middle of a letter or has a NUL in it: that could not be saved back as it was.
pub fn utf16(bytes: &[u8]) -> Option<(String, bool)> {
    let low_first = match bytes {
        [0xff, 0xfe, ..] => true,
        [0xfe, 0xff, ..] => false,
        _ => return None,
    };
    let unit = |c: &[u8]| <[u8; 2]>::try_from(c).ok().map(|c| if low_first { u16::from_le_bytes(c) } else { u16::from_be_bytes(c) });
    let units: Vec<u16> = bytes[2..].chunks(2).map(unit).collect::<Option<_>>()?;
    let text = String::from_utf16(&units).ok()?;
    (!text.contains('\0')).then_some((text, low_first))
}

/// A file's lines for a tab. Tabs become four spaces: the renderer has no tab stops.
pub fn preview(path: &Path) -> Preview {
    let size = match fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) => return Preview::Missing(e.to_string()),
    };
    if size > MAX_PREVIEW {
        return Preview::TooBig(size);
    }
    let bytes = match fs::read(path) {
        Err(e) => return Preview::Missing(e.to_string()),
        Ok(bytes) => bytes,
    };
    let text = match utf16(&bytes) {
        Some((text, _)) => text,
        None if bytes.iter().take(8000).any(|b| *b == 0) => return Preview::Binary(size),
        None => String::from_utf8_lossy(&bytes).into_owned(),
    };
    Preview::Text(text.lines().map(|l| l.replace('\t', "    ")).collect())
}

/// The shared `.git` folder of a working folder: `.git` itself, or what a linked worktree points to.
pub fn git_dir(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    let dir = linked(root)?;
    match fs::read_to_string(dir.join("commondir")) {
        Ok(c) => near(&dir, c.trim()),
        Err(_) => Some(dir),
    }
}

/// Where the file `.git` of a linked worktree or a submodule leads. None for one that names another computer or drive:
/// this is read as soon as a folder is opened, before anybody trusts it, and Windows signs in where a path leads.
pub(crate) fn linked(root: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(root.join(".git")).ok()?;
    near(root, text.strip_prefix("gitdir:")?.trim())
}

/// The branch HEAD is on, or the first 8 characters of a detached commit.
pub fn branch(root: &Path) -> Option<String> {
    let dot = root.join(".git");
    let dir = if dot.is_dir() {
        dot
    } else {
        linked(root)?
    };
    let head = fs::read_to_string(dir.join("HEAD")).ok()?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: refs/heads/") {
        Some(b) => b.to_string(),
        None => head.chars().take(8).collect(),
    })
}

/// Changes when a checkpoint was added or dropped. It reads a few folder times and starts no process,
/// so the app can look every few seconds and only ask the engine when this moved.
pub fn checkpoint_stamp(root: &Path) -> Option<(SystemTime, usize)> {
    let git = git_dir(root)?;
    let mut newest = fs::metadata(git.join("packed-refs")).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    let mut count = 0;
    let refs = git.join("refs/quarter/undo");
    if let Ok(t) = fs::metadata(&refs).and_then(|m| m.modified()) {
        newest = newest.max(t);
    }
    for e in fs::read_dir(&refs).into_iter().flatten().flatten() {
        count += 1;
        if let Ok(t) = e.metadata().and_then(|m| m.modified()) {
            newest = newest.max(t);
        }
    }
    Some((newest, count))
}

/// What looking for repositories found, and what it left out. A page that says "20 repositories" must also say
/// when that is not all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub repos: Vec<PathBuf>,
    /// There were more than the limit, and the rest were not looked for.
    pub more: bool,
    /// Links to folders that hold a repository. A link is not followed, so they are not in `repos`.
    pub links: Vec<PathBuf>,
}

/// The Git repositories in a folder, at most `deep` folders down. Hidden folders, dependency folders and links
/// are left out, and a repository is not looked into.
pub fn find_repositories(dir: &Path, deep: usize, limit: usize) -> Vec<PathBuf> {
    find_repositories_report(dir, deep, limit).repos
}

/// The same, with what it left out: past the limit, and links to repositories.
pub fn find_repositories_report(dir: &Path, deep: usize, limit: usize) -> Found {
    fn look(dir: &Path, deep: usize, limit: usize, out: &mut Found) {
        if out.more {
            return;
        }
        if dir.join(".git").exists() {
            if out.repos.len() >= limit {
                out.more = true;
            } else {
                out.repos.push(dir.to_path_buf());
            }
            return;
        }
        if deep == 0 {
            return;
        }
        let mut inside: Vec<PathBuf> = vec![];
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || matches!(name.as_str(), "node_modules" | "target" | "venv") {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => inside.push(e.path()),
                Ok(t) if t.is_symlink() && e.path().join(".git").exists() => out.links.push(e.path()),
                _ => {}
            }
        }
        inside.sort();
        for d in inside {
            look(&d, deep - 1, limit, out);
        }
    }
    let mut out = Found::default();
    look(dir, deep, limit, &mut out);
    out.links.sort();
    out
}

/// Which remembered folder of repositories holds `root`, the nearest one. "All repositories" in a search goes only as
/// far as a folder the person chose, and never to a parent that nobody chose, such as the Desktop.
pub fn table_for(tables: &[PathBuf], root: &Path) -> Option<PathBuf> {
    let root = crate::place::real(root).unwrap_or_else(|_| root.to_path_buf());
    tables
        .iter()
        .filter_map(|t| Some((t.clone(), crate::place::real(t).ok()?)))
        .filter(|(_, c)| root.starts_with(c) && *c != root)
        .max_by_key(|(_, c)| c.components().count())
        .map(|(t, _)| t)
}

/// How many folders opened lately are remembered.
const RECENT_MAX: usize = 8;
/// How many folders the person added by hand are kept. Adding is a choice, so these never push each other out.
const KEPT_MAX: usize = 400;

/// The list as it was written. A folder that is not there now (an unplugged drive, a folder that is being moved) stays
/// in it, and the page says it is missing; it is the person who takes a folder out.
fn parse_list(text: &str, cap: usize) -> Vec<PathBuf> {
    serde_json::from_str::<Vec<PathBuf>>(text).unwrap_or_default().into_iter().take(cap).collect()
}

/// The folders opened before, newest first. Ones that are missing now stay: see `parse_list`.
pub fn parse_recent(text: &str) -> Vec<PathBuf> {
    parse_list(text, RECENT_MAX)
}

/// The folders the person added by hand, in the order they were added.
pub fn parse_kept(text: &str) -> Vec<PathBuf> {
    parse_list(text, KEPT_MAX)
}

/// `recent` with `path` moved to the front, at most eight.
pub fn push_recent(mut recent: Vec<PathBuf>, path: &Path) -> Vec<PathBuf> {
    recent.retain(|p| p != path);
    recent.insert(0, path.to_path_buf());
    recent.truncate(RECENT_MAX);
    recent
}

/// `kept` with `path` at the end, if it is not there yet.
pub fn add_kept(mut kept: Vec<PathBuf>, path: &Path) -> Vec<PathBuf> {
    if !kept.iter().any(|p| p == path) {
        kept.push(path.to_path_buf());
    }
    kept.truncate(KEPT_MAX);
    kept
}

/// What a waiter has seen of one file: its time and content, and when (by its own monotonic clock) that last changed.
#[derive(Default)]
struct Watch {
    seen: Option<((Option<SystemTime>, Vec<u8>), std::time::Instant)>,
}

impl Watch {
    /// Whether `p` shows no sign of life. A time more than ten seconds in the past is old. A time in the future is never
    /// trusted (the clock was set back): the file counts as old only after this waiter has watched its time and content
    /// stay the same for ten seconds by its own `Instant`, so a window that is renewing it is never taken over.
    fn stale(&mut self, p: &Path) -> bool {
        let period = std::time::Duration::from_secs(10);
        let Ok(time) = fs::metadata(p).and_then(|m| m.modified()) else {
            self.seen = None;
            return false;
        };
        if time.elapsed().is_ok_and(|age| age > period) {
            return true;
        }
        let sig = (Some(time), fs::read(p).unwrap_or_default());
        match &self.seen {
            Some((was, since)) if *was == sig => since.elapsed() > period && time.elapsed().is_err(),
            _ => {
                self.seen = Some((sig, std::time::Instant::now()));
                false
            }
        }
    }
}

/// Takes over a lock that shows no sign of life for ten seconds, which a killed window left. Two windows that both saw it old would
/// each remove it, and the second would remove the fresh lock that the first had just made. So the takeover has a lock
/// of its own, and its holder looks at the age again before it removes anything. Returns whether it removed one.
fn take_over_if_stale(lock: &Path, watch: &mut (Watch, Watch)) -> bool {
    let name = lock.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let steal = lock.with_file_name(format!("{name}.steal"));
    if fs::OpenOptions::new().write(true).create_new(true).open(&steal).is_err() {
        // Another window is looking at it. One that was killed on the way leaves this file too.
        if watch.1.stale(&steal) {
            let _ = fs::remove_file(&steal);
        }
        return false;
    }
    watch.1.seen = None;
    let stale = watch.0.stale(lock);
    if stale {
        let _ = fs::remove_file(lock);
        watch.0.seen = None;
    }
    let _ = fs::remove_file(&steal);
    stale
}
/// How long a window waits for the lock of a list before it says the project is busy.
pub const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// How often a window that holds a lock says it is still working, well inside the ten seconds after which a lock
/// counts as left behind.
const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(2);

/// Why a list was not changed. In both cases nothing was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Another window held the lock the whole wait, or changed the list while this one worked on it.
    Busy,
    /// The folder of the list cannot be written: read-only, missing and not makeable, or a full disk.
    CannotWrite { folder: PathBuf, reason: String },
}

pub use Refused::Busy;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Busy => f.write_str("The project is busy in another window; try again."),
            Refused::CannotWrite { folder, reason } => write!(f, "Cannot write in {}: {reason}.", folder.display()),
        }
    }
}

fn cannot_write(file: &Path, e: &std::io::Error) -> Refused {
    let folder = file.parent().map(Path::to_path_buf).unwrap_or_default();
    Refused::CannotWrite { folder, reason: e.to_string() }
}

/// A lock this window holds: the lock file, and the token written in it that no other holder has.
struct Lock {
    path: PathBuf,
    token: String,
}

impl Lock {
    fn ours(&self) -> bool {
        fs::read_to_string(&self.path).is_ok_and(|t| t == self.token)
    }

    /// Says "still working" by renewing the time of the lock file, so it does not look left behind.
    fn renew(&self) {
        if self.ours() {
            let _ = fs::File::options().write(true).open(&self.path).and_then(|f| f.set_modified(SystemTime::now()));
        }
    }

}

/// Removes the lock file when the guard goes, also while a panic unwinds, only if it is still this one: a window that
/// took it over keeps its own.
impl Drop for Lock {
    fn drop(&mut self) {
        if self.ours() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Makes the lock file beside `file` with a new token in it, waiting while another window holds it. A lock older than
/// ten seconds was left behind and is taken over. `Busy` when none is free within `wait`; `CannotWrite` when the lock
/// cannot be made for any other reason.
fn lock(file: &Path, wait: std::time::Duration) -> Result<Lock, Refused> {
    use std::io::Write;
    use std::time::{Duration, Instant};
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let path = file.with_file_name(format!(".{name}.lock"));
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(|e| cannot_write(file, &e))?;
    }
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let token = format!("{}-{nanos}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let (start, mut pause) = (Instant::now(), Duration::from_millis(2));
    let mut watch = (Watch::default(), Watch::default());
    // How often in a row Windows refused although no lock was there to see.
    let mut unseen = 0;
    loop {
        let held = match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(token.as_bytes()) {
                    drop(f);
                    let _ = fs::remove_file(&path);
                    return Err(cannot_write(file, &e));
                }
                return Ok(Lock { path, token });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => true,
            // Windows refuses a file that another window is removing this moment: that is a lock, not a folder fault.
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && !matches!(path.try_exists(), Ok(false)) => true,
            // The removal can also end between the refusal and that look. A folder that cannot be written refuses every time.
            Err(e) if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied && unseen < 10 && start.elapsed() < wait => {
                unseen += 1;
                false
            }
            Err(e) => return Err(cannot_write(file, &e)),
        };
        if held {
            unseen = 0;
        }
        if held && take_over_if_stale(&path, &mut watch) {
            continue;
        }
        if start.elapsed() >= wait {
            return Err(Busy);
        }
        std::thread::sleep(pause.min(wait.saturating_sub(start.elapsed())));
        pause = (pause * 2).min(Duration::from_millis(50));
    }
}

/// Reads the list in `file` as it is on disk now, changes it, and writes it back whole. Each window changes what is
/// on disk and not its own copy, so what another window added a moment ago is not lost. Returns the new list;
/// `Busy` when the lock was not free within `wait` or another window changed the list meanwhile; `CannotWrite` when
/// the folder cannot be written. When it is refused, nothing was written. `cap` is the most the list holds.
///
/// How two windows never both write (the lock alone is not enough: a lock that looks left behind is taken over, and
/// its first holder may only have been slow):
/// 1. The lock file holds a token that only this window has.
/// 2. While `change` runs, a heartbeat renews the lock's time every two seconds, so a window that is working is never
///    taken over. Only one that was killed, or whose whole program stood still for ten seconds, can be.
/// 3. The new list goes into a file of its own first. It takes the place of the list (an atomic rename) only after
///    this window has checked that the lock still holds its token AND that the list on disk is byte for byte the one
///    it read. If either changed, another window took over and wrote: this one removes its file, writes nothing and
///    says `Busy`, so the change that the other window committed stays. The person tries again on top of it.
///
/// What is left: the check and the rename are two steps. A program that stands still for over ten seconds exactly
/// between them, while another window takes over and writes, could still overwrite that write.
pub fn change_list_within(file: &Path, cap: usize, wait: std::time::Duration, change: impl FnOnce(Vec<PathBuf>) -> Vec<PathBuf>) -> Result<Vec<PathBuf>, Refused> {
    let lock = lock(file, wait)?;
    let (stop, beat) = std::sync::mpsc::channel::<()>();
    let held = &lock;
    let (before, next) = std::thread::scope(|s| {
        s.spawn(move || {
            while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = beat.recv_timeout(HEARTBEAT) {
                held.renew();
            }
        });
        let before = fs::read(file).ok();
        let now = before.as_deref().map(|b| parse_list(&String::from_utf8_lossy(b), cap)).unwrap_or_default();
        let next = change(now);
        drop(stop);
        (before, next)
    });
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let new = file.with_file_name(format!(".{name}.{}.new", lock.token));
    let text = serde_json::to_string_pretty(&next).unwrap_or_else(|_| "[]".into());
    if let Err(e) = fs::write(&new, text) {
        let _ = fs::remove_file(&new);
        return Err(cannot_write(file, &e));
    }
    lock.renew();
    let committed = if lock.ours() && fs::read(file).ok() == before { take_place(&new, file).map_err(|e| cannot_write(file, &e)) } else { Err(Busy) };
    if committed.is_err() {
        let _ = fs::remove_file(&new);
    } else {
        remove_left_new_files(file, &lock);
    }
    committed.map(|()| next)
}

/// The atomic rename. Windows refuses it while another program, such as a virus scanner, has the list open for an instant, so it
/// is tried again there for less than a fifth of a second: far shorter than the time after which a lock is taken over.
fn take_place(new: &Path, file: &Path) -> std::io::Result<()> {
    for pause in [1, 5, 20, 50, 100] {
        match fs::rename(new, file) {
            Err(e) if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied => std::thread::sleep(std::time::Duration::from_millis(pause)),
            done => return done,
        }
    }
    fs::rename(new, file)
}

/// After a commit, while this window holds the lock: removes the `.new` files of this list that a window killed hard left,
/// older than ten seconds and not the one of the live lock. Only names of the shape `.NAME.PID-NANOS-N.new`.
fn remove_left_new_files(file: &Path, lock: &Lock) {
    let (Some(dir), Some(name)) = (file.parent(), file.file_name().map(|n| n.to_string_lossy().into_owned())) else { return };
    let Ok(entries) = fs::read_dir(dir) else { return };
    let prefix = format!(".{name}.");
    for e in entries.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let Some(token) = n.strip_prefix(&prefix).and_then(|r| r.strip_suffix(".new")) else { continue };
        let parts: Vec<&str> = token.split('-').collect();
        if parts.len() != 3 || !parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) || token == lock.token {
            continue;
        }
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > std::time::Duration::from_secs(10));
        if old {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// `change_list_within` with the usual wait.
pub fn change_list(file: &Path, cap: usize, change: impl FnOnce(Vec<PathBuf>) -> Vec<PathBuf>) -> Result<Vec<PathBuf>, Refused> {
    change_list_within(file, cap, LOCK_WAIT, change)
}

/// `change_list` for the folders opened lately.
pub fn change_recent(file: &Path, change: impl FnOnce(Vec<PathBuf>) -> Vec<PathBuf>) -> Result<Vec<PathBuf>, Refused> {
    change_list(file, RECENT_MAX, change)
}

/// `change_list` for the folders whose repositories were shown as one table, newest first, at most as many as `recent`.
pub fn change_tables(file: &Path, change: impl FnOnce(Vec<PathBuf>) -> Vec<PathBuf>) -> Result<Vec<PathBuf>, Refused> {
    change_list(file, RECENT_MAX, change)
}

/// `kernel --repos [FOLDER]`: `None` without the flag; with it, the folder after it, if there is one. A folder is a
/// word that does not begin with `--`. Without a folder the one shown last time opens.
pub fn repos_flag(args: &[std::ffi::OsString]) -> Option<Option<PathBuf>> {
    let at = args.iter().position(|a| a == "--repos")?;
    Some(args.get(at + 1).filter(|a| !a.to_string_lossy().starts_with("--")).map(PathBuf::from))
}

/// `change_list` for the folders added by hand.
pub fn change_kept(file: &Path, change: impl FnOnce(Vec<PathBuf>) -> Vec<PathBuf>) -> Result<Vec<PathBuf>, Refused> {
    change_list(file, KEPT_MAX, change)
}

/// The windows this one started, to ask before a second one opens on the same repository.
#[derive(Debug, Default)]
pub struct Opened {
    live: Vec<(PathBuf, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    asked: Option<PathBuf>,
}

impl Opened {
    /// Whether a window may be started on `repo`. When one of ours is still open there, the first call says no and
    /// remembers that it asked; the same call again says yes.
    pub fn may_open(&mut self, repo: &Path) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        self.live.retain(|(_, done)| !done.load(Relaxed));
        if !self.live.iter().any(|(p, _)| p == repo) || self.asked.as_deref() == Some(repo) {
            self.asked = None;
            return true;
        }
        self.asked = Some(repo.to_path_buf());
        false
    }

    /// A window was started on `repo`. `done` is set when it closes.
    pub fn started(&mut self, repo: &Path, done: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.live.push((repo.to_path_buf(), done));
    }
}

/// How to open `folder` in a window of its own: the same program again, with the folder as its one argument, as
/// `kernel PATH` already takes it. A `.code-workspace` file opens its first folder, as when it is opened from a window.
pub fn new_window(exe: &Path, folder: &Path) -> (PathBuf, Vec<std::ffi::OsString>) {
    (exe.to_path_buf(), vec![folder.as_os_str().to_os_string()])
}

/// The same for a file of another repository, opened in its project at a line, as `kernel FILE --line N` takes it.
pub fn new_window_at(exe: &Path, file: &Path, line: usize) -> (PathBuf, Vec<std::ffi::OsString>) {
    let (exe, mut args) = new_window(exe, file);
    args.extend(["--line".into(), line.to_string().into()]);
    (exe, args)
}

/// Writes a small file so that another Kernel reading it at the same time sees the old text or the new, never half.
/// The new text goes into a file of its own in the same folder first, and then takes the place of the old one.
pub fn write_whole(path: &Path, text: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    fs::create_dir_all(dir)?;
    let name = path.file_name().ok_or_else(|| std::io::Error::other("no name"))?.to_string_lossy();
    // Each writer has a name of its own: another process, or another thread of this one.
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let next = dir.join(format!(".{name}.{}-{n}.new", std::process::id()));
    fs::write(&next, text)?;
    fs::rename(&next, path).inspect_err(|_| {
        let _ = fs::remove_file(&next);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kernel-project-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// On Unix "//folder" is the plain folder, so an answer shows that the disk was asked.
    #[test]
    #[cfg(unix)]
    fn a_git_file_that_leads_to_another_computer_is_not_followed() {
        let d = temp("reach");
        let (root, real) = (d.join("p"), d.join("real"));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let point = |to: &str| fs::write(root.join(".git"), format!("gitdir: {to}\n")).unwrap();
        for fine in ["../real".to_string(), real.display().to_string()] {
            point(&fine);
            assert_eq!((branch(&root).as_deref(), git_dir(&root).is_some()), (Some("main"), true), "{fine}");
        }
        for away in [format!("/{}", real.display()), "//host/share".into(), r"\\host\share".into(), "Z:/x".into()] {
            point(&away);
            assert_eq!((branch(&root), git_dir(&root)), (None, None), "{away}");
        }
        // The second step, from the folder that .git leads to.
        point("../real");
        fs::write(real.join("commondir"), "//host/share\n").unwrap();
        assert_eq!(git_dir(&root), None);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn folders_come_first_and_only_open_ones_are_read() {
        let d = temp("tree");
        fs::create_dir_all(d.join("src/deep")).unwrap();
        fs::create_dir_all(d.join(".git")).unwrap();
        for f in ["b.txt", "A.txt", "src/main.rs"] {
            fs::write(d.join(f), "x").unwrap();
        }
        let names = |e: &HashSet<PathBuf>| tree_rows(&d, e).into_iter().map(|r| (r.name, r.depth)).collect::<Vec<_>>();
        assert_eq!(names(&HashSet::new()), [("src".into(), 0), ("A.txt".into(), 0), ("b.txt".into(), 0)]);
        let open = HashSet::from([d.join("src")]);
        assert_eq!(names(&open)[1..3], [("deep".into(), 1), ("main.rs".into(), 1)]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_preview_says_what_it_is() {
        let d = temp("preview");
        fs::write(d.join("a"), "one\n\ttwo\n").unwrap();
        fs::write(d.join("b"), [1, 0, 2]).unwrap();
        assert_eq!(preview(&d.join("a")), Preview::Text(vec!["one".into(), "    two".into()]));
        assert_eq!(preview(&d.join("b")), Preview::Binary(3));
        assert!(matches!(preview(&d.join("none")), Preview::Missing(_)));
        fs::remove_dir_all(d).unwrap();
    }

    /// Worked by hand: "hi" and a line end, with the low byte first and last. UTF-32 has the same first two bytes and then NULs,
    /// and the last two are cut in the middle of a letter and of a pair.
    #[test]
    fn a_utf16_file_is_text_and_not_binary() {
        let d = temp("preview-utf16");
        let f = d.join("a");
        for text in [&[0xff, 0xfe, b'h', 0, b'i', 0, 10, 0][..], &[0xfe, 0xff, 0, b'h', 0, b'i', 0, 10]] {
            fs::write(&f, text).unwrap();
            assert_eq!(preview(&f), Preview::Text(vec!["hi".into()]));
        }
        for not in [&[0xff, 0xfe, 0, 0, b'h', 0, 0, 0][..], &[0xff, 0xfe, b'h', 0, b'i'], &[0xff, 0xfe, b'h', 0, 0, 0xd8]] {
            fs::write(&f, not).unwrap();
            assert_eq!(preview(&f), Preview::Binary(not.len() as u64), "{not:?}");
        }
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_stamp_moves_with_a_new_checkpoint() {
        let d = temp("stamp");
        assert_eq!(checkpoint_stamp(&d), None);
        fs::create_dir_all(d.join(".git/refs/quarter/undo/s1")).unwrap();
        let one = checkpoint_stamp(&d).unwrap();
        fs::create_dir_all(d.join(".git/refs/quarter/undo/s2")).unwrap();
        assert_ne!(checkpoint_stamp(&d).unwrap(), one);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn repositories_are_found_but_not_looked_into() {
        let d = temp("near");
        for p in ["a/.git", "a/inner/.git", "b/c/.git", "b/node_modules/x/.git", ".hidden/.git", "1/2/3/4/.git"] {
            fs::create_dir_all(d.join(p)).unwrap();
        }
        assert_eq!(find_repositories(&d, 3, 60), [d.join("a"), d.join("b/c")]);
        assert_eq!(find_repositories(&d, 3, 1).len(), 1);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_second_window_is_the_same_program_with_the_folder() {
        let (exe, args) = new_window(Path::new("/opt/Kernel/kernel"), Path::new("/home/m/Docs/My Repos/core"));
        assert_eq!(exe, PathBuf::from("/opt/Kernel/kernel"));
        // One word, spaces and all: it never goes through a shell.
        assert_eq!(args, [std::ffi::OsString::from("/home/m/Docs/My Repos/core")]);
        assert_eq!(new_window(&exe, Path::new("/w/all.code-workspace")).1, [std::ffi::OsString::from("/w/all.code-workspace")]);
        let at: Vec<String> = new_window_at(&exe, Path::new("/w/web/src/a b.ts"), 42).1.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(at, ["/w/web/src/a b.ts", "--line", "42"]);
    }

    #[test]
    fn two_windows_writing_the_recent_list_never_leave_half_a_file() {
        let d = temp("whole");
        let f = d.join("recent.json");
        let long = |c: char| serde_json::to_string(&vec![c.to_string().repeat(4000); 40]).unwrap();
        let (a, b) = (long('a'), long('b'));
        std::thread::scope(|s| {
            for text in [&a, &b] {
                let f = &f;
                s.spawn(move || {
                    for _ in 0..200 {
                        write_whole(f, text.as_bytes()).unwrap();
                    }
                });
            }
            s.spawn(|| {
                for _ in 0..400 {
                    if let Ok(t) = fs::read_to_string(&f) {
                        assert!(t == a || t == b, "half a file, {} bytes", t.len());
                    }
                }
            });
        });
        // Nothing is left behind beside it.
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn recent_folders_move_to_the_front() {
        let r = push_recent(vec!["/a".into(), "/b".into()], Path::new("/b"));
        assert_eq!(r, [PathBuf::from("/b"), PathBuf::from("/a")]);
        assert!(parse_recent("not json").is_empty());
    }

    #[test]
    fn repositories_added_by_hand_are_all_kept_and_two_windows_add_to_the_same_list() {
        let d = temp("kept");
        let folders: Vec<PathBuf> = (0..20)
            .map(|i| {
                let p = d.join(format!("r{i}"));
                fs::create_dir_all(&p).unwrap();
                p
            })
            .collect();
        let (recent_file, kept_file) = (d.join("recent.json"), d.join("kept.json"));
        // Eight folders opened lately fill the recent list, then twelve more are added by hand.
        for f in &folders[..8] {
            change_recent(&recent_file, |l| push_recent(l, f)).unwrap();
        }
        for f in &folders[8..] {
            change_kept(&kept_file, |l| add_kept(l, f)).unwrap();
        }
        // The next start reads both files: nothing that was added is gone.
        let kept = parse_kept(&fs::read_to_string(&kept_file).unwrap());
        assert_eq!(kept, folders[8..]);
        assert_eq!(parse_recent(&fs::read_to_string(&recent_file).unwrap()).len(), 8);
        // Opening another folder pushes the oldest recent out, and keeps what was added.
        change_recent(&recent_file, |l| push_recent(l, &folders[19])).unwrap();
        assert_eq!(parse_kept(&fs::read_to_string(&kept_file).unwrap()).len(), 12);
        // Two windows: each changes what is on disk, so neither wipes what the other added a moment ago.
        let (x, y, z) = (d.join("x"), d.join("y"), d.join("z"));
        for p in [&x, &y, &z] {
            fs::create_dir_all(p).unwrap();
        }
        let other = d.join("other.json");
        change_kept(&other, |l| add_kept(l, &x)).unwrap(); // window A starts with [x]
        change_kept(&other, |l| add_kept(l, &y)).unwrap(); // window B adds y
        assert_eq!(change_kept(&other, |l| add_kept(l, &z)).unwrap(), [x.clone(), y.clone(), z.clone()]); // window A adds z
        // A forget in one window is a change of the disk list too.
        assert_eq!(change_kept(&other, |mut l| {
            l.retain(|p| p != &y);
            l
        }).unwrap(), [x, z]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn two_windows_adding_at_the_same_moment_lose_nothing() {
        let d = temp("racing");
        let file = d.join("kept.json");
        let mine: Vec<Vec<PathBuf>> = ["a", "b"]
            .iter()
            .map(|w| (0..30).map(|i| d.join(format!("{w}{i}"))).collect())
            .collect();
        // Two windows, each adding its own folders to the one file, as fast as they can. The wait is long, so a slow
        // disk only makes it slower: every addition must be kept, and none may be refused.
        let wait = std::time::Duration::from_secs(120);
        std::thread::scope(|s| {
            for list in &mine {
                let file = &file;
                s.spawn(move || {
                    for p in list {
                        change_list_within(file, KEPT_MAX, wait, |l| add_kept(l, p)).expect("a long wait must get the lock");
                    }
                });
            }
        });
        let kept = parse_kept(&fs::read_to_string(&file).unwrap());
        assert_eq!(kept.len(), 60, "folders that one window added were wiped by the other");
        for p in mine.iter().flatten() {
            assert!(kept.contains(p), "{} was lost", p.display());
        }
        // No lock, and no half-written file, is left beside it.
        let left: Vec<String> = fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with('.') || n.ends_with(".new")).collect();
        assert!(left.is_empty(), "{left:?}");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_writer_that_cannot_get_the_lock_says_so_and_writes_nothing() {
        let d = temp("busy");
        let file = d.join("kept.json");
        let (a, b) = (d.join("a"), d.join("b"));
        change_kept(&file, |l| add_kept(l, &a)).unwrap();
        let before = fs::read_to_string(&file).unwrap();
        // Another window holds a fresh lock the whole time.
        let lock = d.join(".kept.json.lock");
        fs::write(&lock, "").unwrap();
        let mut ran = false;
        let started = std::time::Instant::now();
        let got = change_list_within(&file, KEPT_MAX, std::time::Duration::from_millis(300), |l| {
            ran = true;
            add_kept(l, &b)
        });
        assert_eq!(got, Err(Busy));
        assert!(!ran, "the change ran without the lock");
        assert!(started.elapsed() >= std::time::Duration::from_millis(300), "it gave up early");
        assert_eq!(fs::read_to_string(&file).unwrap(), before, "the file was written without the lock");
        assert!(lock.exists(), "the other window's lock was removed");
        assert_eq!(Busy.to_string(), "The project is busy in another window; try again.");
        fs::remove_file(&lock).unwrap();
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_window_that_wakes_after_another_wrote_is_refused_and_loses_nothing() {
        let d = temp("woke");
        let file = d.join("kept.json");
        let lock = d.join(".kept.json.lock");
        let (a, b, c) = (d.join("a"), d.join("b"), d.join("c"));
        // A holds the lock and stands still; B takes it over (as it would after ten quiet seconds) and adds b.
        let got = change_list_within(&file, KEPT_MAX, std::time::Duration::from_secs(5), |l| {
            fs::remove_file(&lock).unwrap();
            assert_eq!(change_kept(&file, |l| add_kept(l, &b)).unwrap(), [b.clone()]);
            add_kept(l, &a)
        });
        assert_eq!(got, Err(Busy), "A wrote over what B committed");
        assert_eq!(parse_kept(&fs::read_to_string(&file).unwrap()), [b.clone()], "B's addition was lost");
        // A tries again, on top of B: both are kept.
        assert_eq!(change_kept(&file, |l| add_kept(l, &a)).unwrap(), [b.clone(), a.clone()]);
        // The lock is still A's, but the list changed under it (a writer that skipped the lock): refused as well.
        let got = change_list_within(&file, KEPT_MAX, std::time::Duration::from_secs(5), |l| {
            write_whole(&file, b"[]").unwrap();
            add_kept(l, &c)
        });
        assert_eq!(got, Err(Busy));
        assert_eq!(fs::read_to_string(&file).unwrap(), "[]");
        // No lock and no new file is left behind.
        let left: Vec<String> = fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with('.')).collect();
        assert!(left.is_empty(), "{left:?}");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_new_file_left_by_a_hard_kill_goes_after_the_next_commit_and_others_stay() {
        let d = temp("leftnew");
        let file = d.join("kept.json");
        let old = SystemTime::now() - std::time::Duration::from_secs(60);
        let mk = |n: &str, t: SystemTime| {
            let p = d.join(n);
            fs::write(&p, "x").unwrap();
            fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
            p
        };
        let (gone, fresh, other, odd) = (mk(".kept.json.1-2-3.new", old), mk(".kept.json.1-2-4.new", SystemTime::now()), mk(".other.json.1-2-3.new", old), mk(".kept.json.x.new", old));
        change_kept(&file, |l| push_recent(l, &d)).unwrap();
        assert!(!gone.exists() && fresh.exists() && other.exists() && odd.exists());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_folder_that_cannot_be_written_says_so() {
        let d = temp("cannot");
        // The list's folder is a file, so it cannot be made.
        fs::write(d.join("plain"), "").unwrap();
        let got = change_list_within(&d.join("plain/kept.json"), KEPT_MAX, std::time::Duration::from_millis(100), |l| l);
        match got {
            Err(Refused::CannotWrite { folder, reason }) => {
                assert_eq!(folder, d.join("plain"));
                assert!(!reason.is_empty());
                assert!(Refused::CannotWrite { folder, reason }.to_string().starts_with(&format!("Cannot write in {}: ", d.join("plain").display())));
            }
            other => panic!("{other:?}"),
        }
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_lock_left_by_a_window_that_was_killed_is_taken_over() {
        let d = temp("stale");
        let file = d.join("recent.json");
        let lock = d.join(".recent.json.lock");
        let held = fs::File::create(&lock).unwrap();
        held.set_modified(SystemTime::now() - std::time::Duration::from_secs(60)).unwrap();
        drop(held);
        let a = d.join("a");
        fs::create_dir_all(&a).unwrap();
        let started = std::time::Instant::now();
        assert_eq!(change_recent(&file, |l| push_recent(l, &a)).unwrap(), [a]);
        assert!(started.elapsed() < std::time::Duration::from_secs(4), "it waited for a lock that nobody holds");
        assert!(!lock.exists());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_table_of_a_folder_is_reopened_by_the_flag_with_or_without_a_folder() {
        let a = |v: &[&str]| v.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        assert_eq!(repos_flag(&a(&["--repos", "/w/team"])), Some(Some(PathBuf::from("/w/team"))));
        assert_eq!(repos_flag(&a(&["--repos"])), Some(None));
        // Another flag after it is not a folder.
        assert_eq!(repos_flag(&a(&["--repos", "--line", "3"])), Some(None));
        assert_eq!(repos_flag(&a(&["/w/team", "--line", "3"])), None);
        assert_eq!(repos_flag(&a(&[])), None);
    }

    #[test]
    fn the_folders_of_tables_are_remembered_newest_first_and_merged_between_windows() {
        let d = temp("tables");
        let (file, x, y) = (d.join("tables.json"), d.join("x"), d.join("y"));
        fs::create_dir_all(&x).unwrap();
        fs::create_dir_all(&y).unwrap();
        change_tables(&file, |l| push_recent(l, &x)).unwrap();
        // Another window shows its own folder; the first window's is still there.
        assert_eq!(change_tables(&file, |l| push_recent(l, &y)).unwrap(), [y.clone(), x.clone()]);
        assert_eq!(parse_recent(&fs::read_to_string(&file).unwrap()).first(), Some(&y));
        assert_eq!(change_tables(&file, |l| push_recent(l, &x)).unwrap(), [x, y]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_fresh_lock_is_never_taken_over_and_a_stale_one_is_taken_once() {
        let d = temp("steal");
        let lock = d.join(".l.lock");
        // A lock that a window made a moment ago: a window that saw an older one must not remove it.
        fs::write(&lock, "").unwrap();
        let mut w = (Watch::default(), Watch::default());
        assert!(!take_over_if_stale(&lock, &mut w));
        assert!(lock.exists());
        // An old one goes, once, and the lock of the takeover goes with it.
        fs::File::options().write(true).open(&lock).unwrap().set_modified(SystemTime::now() - std::time::Duration::from_secs(60)).unwrap();
        assert!(take_over_if_stale(&lock, &mut w));
        assert!(!take_over_if_stale(&lock, &mut w));
        assert!(!lock.exists() && !d.join(".l.lock.steal").exists());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn folders_that_are_missing_now_stay_in_the_lists() {
        let d = temp("missing");
        let (file, here, away) = (d.join("recent.json"), d.join("here"), d.join("unplugged"));
        fs::create_dir_all(&here).unwrap();
        change_recent(&file, |l| push_recent(l, &away)).unwrap();
        let after = change_recent(&file, |l| push_recent(l, &here)).unwrap();
        assert_eq!(after, [here, away.clone()], "a folder on a drive that is unplugged was dropped for good");
        assert_eq!(parse_recent(&fs::read_to_string(&file).unwrap()).last(), Some(&away));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn what_looking_for_repositories_leaves_out_is_said() {
        let d = temp("found");
        for n in ["a", "b", "c"] {
            fs::create_dir_all(d.join(n).join(".git")).unwrap();
        }
        let f = find_repositories_report(&d, 3, 400);
        assert_eq!((f.repos.len(), f.more, f.links.len()), (3, false, 0));
        // Past the limit: the first two, and a word that there are more.
        let f = find_repositories_report(&d, 3, 2);
        assert_eq!((f.repos.len(), f.more), (2, true));
        // Exactly the limit is not "more".
        assert!(!find_repositories_report(&d, 3, 3).more);
        // A link to a repository is not followed, and is named.
        #[cfg(unix)]
        {
            let far = temp("found-far");
            fs::create_dir_all(far.join("r/.git")).unwrap();
            std::os::unix::fs::symlink(far.join("r"), d.join("linked")).unwrap();
            let f = find_repositories_report(&d, 3, 400);
            assert_eq!((f.repos.len(), f.links), (3, vec![d.join("linked")]));
            fs::remove_dir_all(far).unwrap();
        }
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn all_repositories_of_a_search_stay_inside_a_folder_the_person_chose() {
        let d = temp("tablefor");
        let (table, other, project) = (d.join("team"), d.join("Desktop"), d.join("team/core"));
        for p in [&table, &other, &project] {
            fs::create_dir_all(p).unwrap();
        }
        // The project is inside a chosen folder: that folder.
        assert_eq!(table_for(&[other.clone(), table.clone()], &project), Some(table.clone()));
        // The parent of a project that is in no chosen folder is not guessed.
        let lone = other.join("scratch");
        fs::create_dir_all(&lone).unwrap();
        assert_eq!(table_for(&[table.clone()], &lone), None);
        assert_eq!(table_for(&[], &project), None);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_second_window_on_a_repository_is_asked_for_once() {
        use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
        let (web, core) = (Path::new("/w/web"), Path::new("/w/core"));
        let mut o = Opened::default();
        assert!(o.may_open(web), "the first window needs no question");
        let done = Arc::new(AtomicBool::new(false));
        o.started(web, done.clone());
        assert!(o.may_open(core), "another repository is another matter");
        assert!(!o.may_open(web), "web is open in a window of ours: ask first");
        assert!(o.may_open(web), "the same press again means yes");
        // Once that window is closed, no question is asked.
        done.store(true, Ordering::Relaxed);
        assert!(o.may_open(web));
    }
}

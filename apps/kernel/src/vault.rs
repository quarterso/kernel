//! Copies of what Git ignores: `.env`, build output, local databases. The undo engine only notes that such
//! files changed, because a secret must never get into Git's folder. The vault keeps its copies in the
//! person's own data folder instead, closed to other users, so a put-back can bring them back too.
//!
//! - A copy belongs to one checkpoint, by name. The same content is kept once.
//! - Names are shown, contents never.
//! - A put-back changes and recreates files. It never deletes a file that is new since, except the side files
//!   of a database it replaces, which would otherwise spoil it.
//! - Dependency folders are not copied: they are big, and their tool makes them again.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_FILE: u64 = 64 * 1024 * 1024;
pub const MAX_DATABASE: u64 = 1024 * 1024 * 1024;
pub const MAX_FILES: usize = 20_000;
/// All copies of one project together. The oldest checkpoints' copies go first when it is over.
pub const MAX_TOTAL: u64 = 4 * 1024 * 1024 * 1024;

/// Folders a tool fills again by itself, and how.
const REMADE: &[(&str, &str)] = &[
    ("node_modules", "run your package manager's install again"),
    (".venv", "make the environment again"),
    ("venv", "make the environment again"),
    ("target", "build again"),
    (".gradle", "build again"),
    ("__pycache__", "Python makes it again"),
    (".mypy_cache", "its tool makes it again"),
    (".pytest_cache", "its tool makes it again"),
    (".next", "build again"),
    (".terraform", "run terraform init again"),
];

const SQLITE: &[u8; 16] = b"SQLite format 3\0";
const SIDES: [&str; 3] = ["-wal", "-shm", "-journal"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub size: u64,
    pub modified_ms: u64,
    pub sha256: String,
    /// Unix permissions.
    #[serde(default)]
    pub mode: Option<u32>,
    #[serde(default)]
    pub database: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copies {
    format: u32,
    /// From the project's top folder, with forward slashes.
    pub files: BTreeMap<String, Kept>,
    /// What was not copied, and why.
    pub left: Vec<Left>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// It is there with other content: the old content comes back.
    Changed,
    /// It is gone: it is made again.
    Gone,
    /// The same content, and other people may read or run it: the old permissions come back.
    Permissions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    pub path: String,
    pub change: Change,
    pub database: bool,
    pub secret: bool,
    pub size: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Restored {
    pub done: Vec<String>,
    pub failed: Vec<Left>,
}

pub struct Vault {
    root: PathBuf,
    dir: PathBuf,
    /// [`MAX_FILES`], and fewer in a test.
    most: usize,
}

pub use quarter_settings::is_secret;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A path from a record or from Git, made safe to join: no way up, no absolute path.
fn inside(path: &str) -> Option<PathBuf> {
    let p = PathBuf::from(path);
    (!path.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)))).then_some(p)
}

/// A checkpoint's name ("20261213-191711-249041/0") as one file name.
fn file_name(checkpoint: &str) -> Option<String> {
    let ok = !checkpoint.is_empty() && checkpoint.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'/'));
    ok.then(|| format!("{}.json", checkpoint.replace('/', "_")))
}

fn stamp(m: &fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(unix)]
fn mode(m: &fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(m.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn mode(_: &fs::Metadata) -> Option<u32> {
    None
}

fn private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

impl Vault {
    /// `data` is the person's own data folder for Kernel. Each project gets a folder in it, named by a hash of
    /// its path, so the folder names say nothing.
    pub fn open(data: &Path, root: &Path) -> Vault {
        let id = hex(&Sha256::digest(root.to_string_lossy().as_bytes())[..12]);
        Vault { root: root.to_path_buf(), dir: data.join("vault").join(id), most: MAX_FILES }
    }

    fn record(&self, checkpoint: &str) -> Option<PathBuf> {
        Some(self.dir.join("checkpoints").join(file_name(checkpoint)?))
    }

    fn blob(&self, sha: &str) -> PathBuf {
        self.dir.join("files").join(&sha[..2]).join(&sha[2..])
    }

    pub fn has(&self, checkpoint: &str) -> bool {
        self.record(checkpoint).is_some_and(|p| p.is_file())
    }

    pub fn read(&self, checkpoint: &str) -> Option<Copies> {
        let c: Copies = serde_json::from_slice(&fs::read(self.record(checkpoint)?).ok()?).ok()?;
        let sound = |k: &Kept| k.sha256.len() == 64 && k.sha256.bytes().all(|b| b.is_ascii_hexdigit());
        (c.format == 1 && c.files.iter().all(|(p, k)| inside(p).is_some() && sound(k))).then_some(c)
    }

    /// Copies what Git ignores now, under this checkpoint's name. A file that has not changed since the last
    /// copy is not read again. The copies of a checkpoint are made once: a second keep under the same name is refused,
    /// because it would put the files of now in place of the files of then.
    pub fn keep(&self, checkpoint: &str) -> Result<Copies, String> {
        let record = self.record(checkpoint).ok_or("not a checkpoint's name")?;
        if record.exists() {
            return Err(ALREADY.into());
        }
        private_dir(&self.dir).map_err(|e| e.to_string())?;
        private_dir(&self.dir.join("checkpoints")).map_err(|e| e.to_string())?;
        let last = self.newest().unwrap_or_default();
        let (paths, mut left) = self.ignored()?;
        let mut copies = Copies { format: 1, ..Default::default() };
        for path in paths {
            let full = self.root.join(&path);
            match self.keep_one(&full, last.files.get(&path)) {
                Ok(Some(k)) => {
                    copies.files.insert(path, k);
                }
                Ok(None) => {}
                Err(reason) => left.push(Left { path, reason }),
            }
        }
        left.sort_by(|a, b| a.path.cmp(&b.path));
        copies.left = left;
        let text = serde_json::to_vec(&copies).map_err(|e| e.to_string())?;
        write_new(&record, &text).map_err(|e| if e.kind() == io::ErrorKind::AlreadyExists { ALREADY.to_string() } else { e.to_string() })?;
        self.sweep(&record);
        Ok(copies)
    }

    fn keep_one(&self, full: &Path, before: Option<&Kept>) -> Result<Option<Kept>, String> {
        // A file that is being written can change while it is read. Then it is read again, and after three
        // tries it is named as not copied rather than kept half old and half new.
        for _ in 0..3 {
            let m = match fs::symlink_metadata(full) {
                Ok(m) if m.is_file() => m,
                Ok(_) => return Err("a link or a special file".into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.to_string()),
            };
            let group = side_stamps(full);
            if let Some(k) = before.filter(|k| k.size == m.len() && k.modified_ms == stamp(&m) && self.blob(&k.sha256).is_file()) {
                return Ok(Some(Kept { mode: mode(&m), ..k.clone() }));
            }
            let database = is_database(full);
            let cap = if database || is_side(full) { MAX_DATABASE } else { MAX_FILE };
            if m.len() > cap {
                return Err(format!("over {} MB", cap / 1024 / 1024));
            }
            let sha256 = self.store(full).map_err(|e| e.to_string())?;
            let same = fs::symlink_metadata(full).is_ok_and(|n| n.len() == m.len() && stamp(&n) == stamp(&m));
            if same && (!database || side_stamps(full) == group) {
                return Ok(Some(Kept { size: m.len(), modified_ms: stamp(&m), sha256, mode: mode(&m), database }));
            }
            std::thread::sleep(Duration::from_millis(60));
        }
        Err("it was being written the whole time".into())
    }

    /// Copies a file's bytes into the store under their hash.
    fn store(&self, full: &Path) -> io::Result<String> {
        let temp_dir = self.dir.join("files");
        private_dir(&temp_dir)?;
        let temp = temp_dir.join(format!("new-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
        let (mut from, mut to, mut sha, mut buf) = (File::open(full)?, private_file(&temp)?, Sha256::new(), vec![0; 256 * 1024]);
        loop {
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            sha.update(&buf[..n]);
            to.write_all(&buf[..n])?;
        }
        drop(to);
        let name = hex(&sha.finalize());
        let blob = self.blob(&name);
        if blob.is_file() {
            fs::remove_file(&temp)?;
        } else {
            private_dir(blob.parent().unwrap_or(&self.dir))?;
            fs::rename(&temp, &blob)?;
        }
        Ok(name)
    }

    /// The files Git ignores, and the folders that are left out.
    fn ignored(&self) -> Result<(Vec<String>, Vec<Left>), String> {
        let out = quarter_engine::git::reads(&self.root).text(&["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"])?;
        let (mut files, mut left) = (vec![], vec![]);
        let mut stopped = false;
        for p in out.split('\0').filter(|p| !p.is_empty()) {
            if p.contains('\u{fffd}') {
                left.push(Left { path: p.into(), reason: "its name is not UTF-8".into() });
            } else if let Some(dir) = p.strip_suffix('/') {
                let mut here = false;
                self.walk(dir, &mut files, &mut left, &mut here);
                if here {
                    left.push(Left { path: p.into(), reason: format!("not all of it was copied: only {} files are", self.most) });
                }
                stopped |= here;
            } else {
                files.push(p.to_string());
            }
        }
        if files.len() > self.most {
            // Once the walk stopped nobody counted the rest, so no number is given for it.
            let more = match files.len() - self.most - 1 {
                n if stopped => format!("and at least {} more, the rest was not counted", n + 1),
                n => format!("and {n} more"),
            };
            left.push(Left { path: files[self.most].clone(), reason: format!("{more}: only {} files are copied", self.most) });
            files.truncate(self.most);
        }
        Ok((files, left))
    }

    fn walk(&self, dir: &str, files: &mut Vec<String>, left: &mut Vec<Left>, stopped: &mut bool) {
        let name = dir.rsplit('/').next().unwrap_or(dir);
        if let Some((_, how)) = REMADE.iter().find(|(n, _)| *n == name) {
            return left.push(Left { path: format!("{dir}/"), reason: format!("not copied: {how}") });
        }
        let full = self.root.join(dir);
        if full.join(".git").exists() {
            return left.push(Left { path: format!("{dir}/"), reason: "another repository".into() });
        }
        let entries = match fs::read_dir(&full) {
            Ok(e) => e,
            Err(e) => return left.push(Left { path: format!("{dir}/"), reason: e.to_string() }),
        };
        for e in entries.flatten() {
            if files.len() > self.most {
                *stopped = true;
                return;
            }
            let Ok(name) = e.file_name().into_string() else {
                left.push(Left { path: format!("{dir}/"), reason: "a name in it is not UTF-8".into() });
                continue;
            };
            let path = format!("{dir}/{name}");
            match e.file_type() {
                Ok(t) if t.is_dir() => self.walk(&path, files, left, stopped),
                Ok(t) if t.is_file() => files.push(path),
                _ => left.push(Left { path, reason: "a link or a special file".into() }),
            }
        }
    }

    /// What a put-back to this checkpoint would change. `None` when no copies were made for it.
    pub fn differences(&self, checkpoint: &str) -> Option<Vec<Difference>> {
        let copies = self.read(checkpoint)?;
        let mut out = vec![];
        for (path, k) in &copies.files {
            let full = self.root.join(path);
            // The index files of a database come and go with it and say nothing to a person.
            if is_side(&full) {
                continue;
            }
            let change = match fs::symlink_metadata(&full) {
                Err(_) => Change::Gone,
                Ok(m) if m.is_file() && m.len() == k.size && (stamp(&m) == k.modified_ms || hash(&full).as_ref() == Ok(&k.sha256)) && !self.sides_differ(&copies, path) => {
                    if k.mode.is_none() || mode(&m).is_none() || mode(&m) == k.mode {
                        continue;
                    }
                    Change::Permissions
                }
                Ok(_) => Change::Changed,
            };
            out.push(Difference { path: path.clone(), change, database: k.database, secret: is_secret(path), size: k.size });
        }
        Some(out)
    }

    /// A database in WAL mode changes in its `-wal` file first.
    fn sides_differ(&self, copies: &Copies, path: &str) -> bool {
        if !copies.files.get(path).is_some_and(|k| k.database) {
            return false;
        }
        let side = format!("{path}-wal");
        let now = self.root.join(&side);
        let length = fs::metadata(&now).map(|m| m.len()).unwrap_or(0);
        match copies.files.get(&side).filter(|k| k.size > 0) {
            None => length > 0,
            Some(k) => length != k.size || hash(&now).as_ref() != Ok(&k.sha256),
        }
    }

    /// Puts these files back as the checkpoint's copies have them. Call [`Vault::keep`] for the files as they
    /// are now first, so this can be taken back.
    pub fn put_back(&self, checkpoint: &str, paths: &[String]) -> Result<Restored, String> {
        let copies = self.read(checkpoint).ok_or("no copies were made for this checkpoint")?;
        let mut out = Restored::default();
        for path in paths {
            let Some(k) = copies.files.get(path) else {
                out.failed.push(Left { path: path.clone(), reason: "it was not copied".into() });
                continue;
            };
            let done = self.write_back(path, k).and_then(|()| {
                if !k.database {
                    return Ok(());
                }
                // An old `-wal` beside a newer database, or the other way round, breaks it: they move together.
                for s in SIDES {
                    let side = format!("{path}{s}");
                    match copies.files.get(&side).filter(|_| s != "-shm") {
                        Some(k) => self.write_back(&side, k)?,
                        None => match fs::remove_file(self.root.join(&side)) {
                            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.to_string()),
                            _ => {}
                        },
                    }
                }
                Ok(())
            });
            match done {
                Ok(()) => out.done.push(path.clone()),
                Err(reason) => out.failed.push(Left { path: path.clone(), reason }),
            }
        }
        Ok(out)
    }

    fn write_back(&self, path: &str, k: &Kept) -> Result<(), String> {
        let full = self.root.join(inside(path).ok_or("not a path in this project")?);
        // A folder on the way that became a link could lead out of the project.
        let mut at = self.root.clone();
        for part in Path::new(path).parent().into_iter().flat_map(Path::components) {
            at.push(part);
            if fs::symlink_metadata(&at).is_ok_and(|m| !m.is_dir()) {
                return Err(format!("{} is not a folder now", at.display()));
            }
        }
        if fs::symlink_metadata(&full).is_ok_and(|m| !m.is_file()) {
            return Err("something else has this name now".into());
        }
        let bytes = self.blob(&k.sha256);
        if hash(&bytes).as_ref() != Ok(&k.sha256) {
            return Err("its copy is damaged or gone".into());
        }
        if let Some(d) = full.parent() {
            fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let name = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let temp = full.with_file_name(format!(".{name}.kernel-{}", std::process::id()));
        let write = || -> io::Result<()> {
            let mut to = private_file(&temp)?;
            io::copy(&mut File::open(&bytes)?, &mut to)?;
            // The old time back too, so a build tool does not see a change that is none.
            to.set_modified(UNIX_EPOCH + Duration::from_millis(k.modified_ms))?;
            drop(to);
            #[cfg(unix)]
            if let Some(m) = k.mode {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&temp, fs::Permissions::from_mode(m))?;
            }
            fs::rename(&temp, &full)
        };
        write().map_err(|e| {
            let _ = fs::remove_file(&temp);
            if k.database { format!("{e}. Stop the program that uses it and try again") } else { e.to_string() }
        })
    }

    fn records(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(self.dir.join("checkpoints")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
        v.sort_by_key(|p| fs::metadata(p).map(|m| stamp(&m)).unwrap_or(0));
        v
    }

    fn newest(&self) -> Option<Copies> {
        self.records().iter().rev().find_map(|p| serde_json::from_slice(&fs::read(p).ok()?).ok())
    }

    /// Drops the oldest checkpoints' copies while the store is over its size, and the contents nothing names.
    fn sweep(&self, keep: &Path) {
        let mut blobs = vec![];
        for d in fs::read_dir(self.dir.join("files")).into_iter().flatten().flatten().filter(|d| d.path().is_dir()) {
            blobs.extend(fs::read_dir(d.path()).into_iter().flatten().flatten().filter_map(|f| Some((f.path(), f.metadata().ok()?.len()))));
        }
        if blobs.iter().map(|(_, n)| n).sum::<u64>() <= MAX_TOTAL {
            return;
        }
        let mut records = self.records();
        records.retain(|r| r != keep);
        let mut total: u64 = blobs.iter().map(|(_, n)| n).sum();
        for r in records {
            if total <= MAX_TOTAL * 3 / 4 {
                break;
            }
            let _ = fs::remove_file(r);
            let named: HashSet<String> = self.records().iter().filter_map(|p| serde_json::from_slice::<Copies>(&fs::read(p).ok()?).ok()).flat_map(|c| c.files.into_values().map(|k| k.sha256)).collect();
            blobs.retain(|(p, n)| {
                let sha = format!("{}{}", p.parent().and_then(|d| d.file_name()).unwrap_or_default().to_string_lossy(), p.file_name().unwrap_or_default().to_string_lossy());
                let used = named.contains(&sha);
                if !used && fs::remove_file(p).is_ok() {
                    total -= n;
                }
                used
            });
        }
    }
}

fn is_database(p: &Path) -> bool {
    let mut head = [0; 16];
    File::open(p).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == SQLITE
}

fn is_side(p: &Path) -> bool {
    let name = p.to_string_lossy();
    SIDES.iter().any(|s| name.strip_suffix(s).is_some_and(|d| is_database(Path::new(d))))
}

fn side_stamps(p: &Path) -> Vec<Option<(u64, u64)>> {
    SIDES.iter().filter(|s| **s != "-shm").map(|s| fs::metadata(format!("{}{s}", p.to_string_lossy())).ok().map(|m| (m.len(), stamp(&m)))).collect()
}

fn hash(p: &Path) -> Result<String, String> {
    let mut sha = Sha256::new();
    io::copy(&mut File::open(p).map_err(|e| e.to_string())?, &mut sha).map_err(|e| e.to_string())?;
    Ok(hex(&sha.finalize()))
}

fn private_file(p: &Path) -> io::Result<File> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(p)
}

const ALREADY: &str = "copies were already kept for this checkpoint, and they are not replaced";

/// Writes a record whole, and only where none is yet. A link to the finished file takes the name or fails, so two
/// writers at the same moment cannot replace each other's record. A file system without links gets a look first.
fn write_new(p: &Path, bytes: &[u8]) -> io::Result<()> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = p.with_extension(format!("{}-{n}.new", std::process::id()));
    let done = (|| {
        private_file(&temp)?.write_all(bytes)?;
        match fs::hard_link(&temp, p) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
                if p.exists() {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                fs::rename(&temp, p)
            }
            other => other,
        }
    })();
    let _ = fs::remove_file(&temp);
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A limit of 3 files. The walk stops there, so how many are left is not known, and is not said to be none.
    #[test]
    fn files_over_the_limit_are_not_said_to_be_none() {
        let d = std::env::temp_dir().join(format!("kernel-vault-limit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("repo/build")).unwrap();
        assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(d.join("repo")).status().unwrap().success());
        fs::write(d.join("repo/.gitignore"), "build/\n").unwrap();
        let v = Vault { most: 3, ..Vault::open(&d.join("data"), &d.join("repo")) };
        for i in 0..4 {
            fs::write(d.join(format!("repo/build/{i}.o")), "x").unwrap();
        }
        // One over, and the walk saw all of them.
        let (files, left) = v.ignored().unwrap();
        assert_eq!((files.len(), left.len()), (3, 1), "{left:?}");
        assert!(left[0].reason.starts_with("and 0 more"), "{left:?}");
        for i in 4..10 {
            fs::write(d.join(format!("repo/build/{i}.o")), "x").unwrap();
        }
        let (files, left) = v.ignored().unwrap();
        assert_eq!(files.len(), 3);
        assert!(left.iter().any(|l| l.path == "build/" && l.reason.contains("not all of it")), "{left:?}");
        assert!(left.iter().any(|l| l.reason.starts_with("and at least 1 more, the rest was not counted")), "{left:?}");
        fs::remove_dir_all(d).unwrap();
    }
}

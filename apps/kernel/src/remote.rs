//! `kernel-cli remote open|status|update|push|run|get` (row 12): works on a project that lies on another computer, over the
//! person's own `ssh`. `open` copies the project here, where the window, the search and the language server work on it as on any
//! other; `push` sends back what was changed; `run` sends it and runs a command there, such as the build; `get` fetches a file
//! that came out of it.
//!
//! What each file was when it was copied is kept in Kernel's settings folder. A file that was changed on both sides is never
//! written over: `push` looks at the file there in the same step in which it writes it, and `update` keeps the one here. Kernel
//! keeps no password and asks for none: ssh does that, with the person's keys and settings. The other computer needs `sh`,
//! `find`, `base64` and `sha256sum` or `shasum`. Links and names with a line end in them are not copied, and are said. A file
//! of the project that became a link on one side, or lies in a folder that did, is not gone: it is deleted on neither side.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::field;

pub const USAGE: &str = "kernel-cli remote open HOST:FOLDER HERE [--port N] [--ssh-config FILE] [--skip NAMES]\nkernel-cli remote status|update|push HERE\nkernel-cli remote run HERE -- COMMAND\nkernel-cli remote get HERE FILE\n\n  open    copy the project of the other computer into the new folder HERE\n  status  what was changed here and there\n  update  take what was changed there; a file that was changed here too is kept\n  push    send what was changed here; a file that was changed there too is not written over\n  run     push, then run a command there, in the project's folder\n  get     fetch one file that open left out, such as build/fw.elf\n  --skip  folders that are not copied (default .git,build,target,node_modules,.venv)\n\nExit 0 done (run: the command's own code), 3 changed on both sides, 5 something was left out, 2 bad input or no connection.";

const SKIP: &str = ".git,build,target,node_modules,.venv";
/// The most that is copied in one go.
const MOST: u64 = 512 * 1024 * 1024;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// Where a copy comes from, and the sum of each file when both sides were the same.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Twin {
    host: String,
    folder: String,
    port: Option<u16>,
    ssh_config: Option<String>,
    skip: Vec<String>,
    files: BTreeMap<String, String>,
    /// What `get` brought beside them, with its sum then.
    #[serde(default)]
    got: BTreeMap<String, String>,
}

fn sum(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn base64(b: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len() / 3 * 4 + 4);
    for c in b.chunks(3) {
        let v = u32::from(c[0]) << 16 | u32::from(*c.get(1).unwrap_or(&0)) << 8 | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= c.len() { char::from(SIGNS[(v >> (18 - 6 * i) & 63) as usize]) } else { '=' });
        }
    }
    out
}

/// A word for the shell of the other computer. `~/` in front stays what it means there.
fn quoted(s: &str) -> String {
    let (home, rest) = if s == "~" { ("~", "") } else { s.strip_prefix("~/").map_or(("", s), |r| ("~/", r)) };
    if rest.is_empty() && !home.is_empty() { home.to_string() } else { format!("{home}'{}'", rest.replace('\'', "'\\''")) }
}

/// A path inside of the project, with no way out of it.
fn inside(p: &str) -> bool {
    !p.is_empty() && !p.starts_with('/') && !p.contains(['\n', '\r', '\\', '\0']) && !(cfg!(windows) && p.contains(':')) && p.split('/').all(|x| !matches!(x, "" | "." | ".."))
}

/// Whether a system takes this name for `.git`: Windows leaves out dots and spaces at the end and what stands behind a colon,
/// and `git~1` is its short name there. A Mac and Windows do not tell large letters from small ones.
fn is_git(name: &str) -> bool {
    let name = name.split(':').next().unwrap_or(name).trim_end_matches(['.', ' ']);
    name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case("git~1")
}

/// What the scripts there begin with: the folder, and the program that makes the sums.
fn head(c: &Twin) -> String {
    format!("cd {} || exit 97; if command -v sha256sum >/dev/null; then S=sha256sum; else S='shasum -a 256'; fi; ", quoted(&c.folder))
}

/// The files of one side.
#[derive(Debug, Default)]
struct Side {
    /// Those that were read, with their sums.
    files: BTreeMap<String, String>,
    /// What is left out, each in words.
    left: Vec<String>,
    /// Where something is that was not read: a link, or a name that is not taken.
    shut: BTreeSet<String>,
}

impl Side {
    /// Whether this path was not read because something else is there, or on the way to it. Then nobody can say that it is gone.
    fn hides(&self, p: &str) -> bool {
        !self.files.contains_key(p) && (self.shut.contains(p) || p.match_indices('/').any(|(i, _)| self.shut.contains(&p[..i])))
    }

    /// The files of the list that are hidden on this side.
    fn hidden<'a>(&self, list: &'a BTreeMap<String, String>) -> Vec<&'a String> {
        list.keys().filter(|p| self.hides(p)).collect()
    }
}

impl Twin {
    fn ssh(&self, script: &str) -> Result<Command, String> {
        let mut cmd = Command::new(crate::tools::absolute("ssh")?);
        if let Some(p) = self.port {
            cmd.args(["-p", &p.to_string()]);
        }
        if let Some(f) = &self.ssh_config {
            cmd.args(["-F", f]);
        }
        // Behind -- a host cannot be read as an option.
        cmd.args(["--", &self.host, script]);
        Ok(cmd)
    }

    /// Runs a script there with `input` and gives what it printed. What ssh says itself goes to the person.
    fn ask(&self, script: &str, input: Vec<u8>) -> Result<Vec<u8>, String> {
        let mut child = self.ssh(script)?.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().map_err(|e| format!("ssh could not start: {e}"))?;
        let mut to = child.stdin.take().ok_or("ssh takes no input")?;
        // From a thread of its own: the other side answers while it still reads.
        let writer = std::thread::spawn(move || to.write_all(&input));
        let mut out = vec![];
        child.stdout.take().ok_or("ssh gives no output")?.take(2 * MOST).read_to_end(&mut out).map_err(|e| e.to_string())?;
        let status = child.wait().map_err(|e| e.to_string())?;
        let _ = writer.join();
        match status.code() {
            Some(0) => Ok(out),
            Some(97) => Err(format!("{} has no folder {}", self.host, self.folder)),
            Some(255) => Err(format!("no connection to {}", self.host)),
            _ => Err(format!("the other computer did not do it ({status})")),
        }
    }

    /// The files there with their sums, and what is left out.
    fn there(&self) -> Result<Side, String> {
        let skip: String = self.skip.iter().map(|s| format!("-name {} -o ", quoted(s))).collect();
        // A skipped folder is not gone into; -o keeps the rest. A file that cannot be read ends it: left out it would look deleted.
        let find = |kind: &str, act: &str| if skip.is_empty() { format!("find . {kind} {act}") } else { format!("find . -type d \\( {} \\) -prune -o {kind} {act}", skip.trim_end_matches(" -o ")) };
        let script = format!("{}{} || exit 95; echo LINKS; {}", head(self), find("-type f", "-exec $S {} +"), find("-type l", "-print"));
        let out = String::from_utf8_lossy(&self.ask(&script, vec![])?).into_owned();
        let (files, links) = out.rsplit_once("LINKS\n").ok_or("the list of the files there is cut off")?;
        let shut: BTreeSet<String> = links.lines().map(|l| l.trim_start_matches("./").to_string()).collect();
        let mut left: Vec<String> = shut.iter().map(|l| format!("{l} is a link")).collect();
        let mut all = BTreeMap::new();
        for l in files.lines() {
            // "SUM  ./path"; a name with a line end or a \ in it has a \ in front of the sum.
            match l.split_once("  ").map(|(s, p)| (s, p.trim_start_matches("./"))) {
                Some((_, p)) if inside(p) && self.skipped(p) => left.push(format!("{p} lies in what is left out")),
                Some((s, p)) if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) && inside(p) => {
                    all.insert(p.to_string(), s.to_string());
                }
                _ => left.push(format!("{l} has a name that is not read")),
            }
        }
        Ok(Side { files: all, left, shut })
    }

    /// Whether a path lies in what is left out. The other computer was asked to leave it out, and need not have done so. Git
    /// takes programs to run from its settings: `.GIT` is the same folder on a Mac and on Windows, and a file `.git` can name any
    /// other folder as the one with the settings.
    fn skipped(&self, p: &str) -> bool {
        let folder = p.rsplit_once('/').map_or("", |x| x.0);
        folder.split('/').any(|x| self.skip.iter().any(|s| s == x)) || self.skip.iter().any(|s| s == ".git") && p.split('/').any(is_git)
    }

    /// The bytes of files there, each held against its sum.
    fn fetch(&self, want: &BTreeMap<String, String>) -> Result<BTreeMap<String, Vec<u8>>, String> {
        let list: String = want.keys().map(|p| format!("{p}\n")).collect();
        let script = format!("{}while IFS= read -r f; do n=$(wc -c < \"./$f\") || exit 96; echo $n; cat \"./$f\"; done", head(self));
        let all = self.ask(&script, list.into_bytes())?;
        let mut rest = &all[..];
        let mut out = BTreeMap::new();
        for (p, s) in want {
            let cut = rest.iter().position(|b| *b == b'\n').ok_or_else(|| format!("{p} did not come"))?;
            let n: usize = std::str::from_utf8(&rest[..cut]).ok().and_then(|t| t.trim().parse().ok()).ok_or_else(|| format!("{p} did not come whole"))?;
            let b = rest.get(cut + 1..).and_then(|r| r.get(..n)).ok_or_else(|| format!("{p} did not come whole"))?;
            if !s.is_empty() && sum(b) != *s {
                return Err(format!("{p} was changed there while it was copied: try again"));
            }
            out.insert(p.clone(), b.to_vec());
            rest = &rest[cut + 1 + n..];
        }
        Ok(out)
    }

    /// The files here with their sums, and what is left out.
    fn here(&self, top: &Path) -> Result<Side, String> {
        let mut side = Side::default();
        let mut next = vec![top.to_path_buf()];
        while let Some(d) = next.pop() {
            for e in std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))? {
                let e = e.map_err(|e| e.to_string())?;
                let (p, kind) = (e.path(), e.file_type().map_err(|e| e.to_string())?);
                let rel = p.strip_prefix(top).map_err(|e| e.to_string())?.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
                // What stands in its place for a name that is no UTF-8 is another name.
                let named = e.file_name().to_str().is_some();
                if kind.is_dir() && named {
                    if !self.skip.iter().any(|s| *s == e.file_name().to_string_lossy()) {
                        next.push(p);
                    }
                } else if kind.is_file() && named && inside(&rel) {
                    side.files.insert(rel, sum(&std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?));
                } else {
                    side.left.push(format!("{rel} is a link or has a name that is not sent"));
                    side.shut.insert(rel);
                }
            }
        }
        // The disk is asked too: a system that does not tell large letters from small ones finds `src` where the link `SRC` is.
        for p in self.files.keys().filter(|p| !side.files.contains_key(*p)) {
            if top.join(p).ancestors().take_while(|a| *a != top).any(Path::is_symlink) {
                side.shut.insert(p.clone());
            }
        }
        Ok(side)
    }
}

/// What changed since the sums that were kept: a path, and its sum now or nothing when the file is gone. One that is hidden on
/// that side is not gone, so it is not among them.
fn changes(old: &BTreeMap<String, String>, now: &Side) -> BTreeMap<String, Option<String>> {
    let names: BTreeSet<&String> = old.keys().chain(now.files.keys()).collect();
    names.into_iter().filter(|n| old.get(*n) != now.files.get(*n) && !now.hides(n)).map(|n| (n.clone(), now.files.get(n).cloned())).collect()
}

/// The files of the list that are hidden on one side, for the person.
fn kept_back(hidden: &[&String], what: &str, side: &str) -> String {
    hidden.iter().map(|p| format!("{what}: {p} ({side} it is a link, lies behind one, or has a name that is not read)\n")).collect()
}

fn kept_at(top: &Path) -> Result<PathBuf, String> {
    let key = crate::trust::key(top).ok_or_else(|| format!("{} is not a folder", top.display()))?;
    Ok(crate::run_task::window_settings().ok_or("Kernel's settings folder cannot be found")?.join("remotes").join(format!("{}.json", &sum(key.as_bytes())[..32])))
}

fn load(top: &Path) -> Result<Twin, String> {
    let text = std::fs::read_to_string(kept_at(top)?).map_err(|_| format!("{} was not opened with kernel-cli remote open", top.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("what is kept of {} cannot be read: {e}", top.display()))
}

fn save(top: &Path, c: &Twin) -> Result<(), String> {
    let at = kept_at(top)?;
    let part = at.with_extension("tmp");
    let text = serde_json::to_string(c).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(at.parent().unwrap_or(Path::new("."))).and_then(|()| std::fs::write(&part, text)).and_then(|()| std::fs::rename(&part, &at)).map_err(|e| format!("{}: {e}", at.display()))
}

/// Writes a file of the copy. No folder on the way may be a link that leads out of it.
fn put(top: &Path, p: &str, b: &[u8]) -> Result<(), String> {
    let at = top.join(p);
    let say = |e: std::io::Error| format!("{}: {e}", at.display());
    let folder = at.parent().unwrap_or(top);
    // Looked at before a folder is made: that would be made behind the link too.
    let there = folder.ancestors().find(|a| a.symlink_metadata().is_ok()).unwrap_or(top);
    if !crate::place::real(there).map_err(say)?.starts_with(top) || at.is_symlink() {
        return Err(format!("{p} would be written through a link"));
    }
    std::fs::create_dir_all(folder).map_err(say)?;
    std::fs::write(&at, b).map_err(say)
}

fn left_out(left: &[String]) -> String {
    left.iter().map(|l| format!("Not copied: {l}\n")).collect()
}

fn open(o: &field::Opts, from: &str, to: &str) -> Result<(String, i32), String> {
    let (host, folder) = from.split_once(':').filter(|x| !x.0.is_empty() && !x.1.is_empty()).ok_or("write HOST:FOLDER")?;
    if host.starts_with('-') || !host.chars().all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c)) || folder.contains(['\n', '\0']) {
        return Err(format!("{from} is no HOST:FOLDER"));
    }
    let port = o.one("port")?.map(|p| p.parse::<u16>().map_err(|_| format!("--port {p} is no port"))).transpose()?;
    let ssh_config = o.one("ssh-config")?.map(|f| std::path::absolute(f).map(|p| p.display().to_string()).map_err(|e| format!("{f}: {e}"))).transpose()?;
    let skip = o.one("skip")?.unwrap_or(SKIP).split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    let mut c = Twin { host: host.into(), folder: folder.into(), port, ssh_config, skip, files: BTreeMap::new(), got: BTreeMap::new() };
    if Path::new(to).symlink_metadata().is_ok() {
        return Err(format!("{to} is there already: give a new folder"));
    }
    let Side { files, left, .. } = c.there()?;
    let all = c.fetch(&files)?;
    std::fs::create_dir_all(to).map_err(|e| format!("{to}: {e}"))?;
    let top = crate::place::real(to).map_err(|e| format!("{to}: {e}"))?;
    for (p, b) in &all {
        put(&top, p, b)?;
    }
    c.files = files;
    save(&top, &c)?;
    Ok((format!("{} files of {from} are in {}\n{}", all.len(), top.display(), left_out(&left)), if left.is_empty() { 0 } else { 5 }))
}

/// What became of a push.
struct Pushed {
    say: String,
    /// A file was changed on both sides.
    both: bool,
    /// A file of the project could not be compared here, so the one there may be another one.
    hidden: bool,
    /// Something was left out.
    left: bool,
}

/// Sends what was changed here.
fn push(top: &Path, c: &mut Twin) -> Result<Pushed, String> {
    let here = c.here(top)?;
    let mine = changes(&c.files, &here);
    let mut t = String::new();
    if !mine.is_empty() {
        // For each file: its name, the sum that it must have there still, and its bytes. "-" stands for no file.
        let mut input = String::new();
        for (p, now) in &mine {
            let was = c.files.get(p).map_or("-", String::as_str);
            let bytes = match now {
                Some(s) => {
                    let b = std::fs::read(top.join(p)).map_err(|e| format!("{p}: {e}"))?;
                    if sum(&b) != *s {
                        return Err(format!("{p} was changed while it was sent: try again"));
                    }
                    format!("+{}", base64(&b))
                }
                None => "-".into(),
            };
            input += &format!("{p}\n{was}\n{bytes}\n");
        }
        // A link there, or one on the way, is a change of that side: nothing is written or deleted through it.
        let script = format!(
            "{}while IFS= read -r f && IFS= read -r was && IFS= read -r b; do d=$f; while test -n \"$d\" && ! test -L \"./$d\"; do case $d in */*) d=${{d%/*}};; *) d=;; esac; done; \
             if test -n \"$d\"; then echo \"C $f\"; continue; fi; now=-; if test -e \"./$f\"; then now=$($S < \"./$f\" | cut -c1-64); fi; \
             if test \"$now\" != \"$was\"; then echo \"C $f\"; continue; fi; \
             if test \"$b\" = -; then rm \"./$f\" && echo \"D $f\"; continue; fi; \
             mkdir -p \"$(dirname \"./$f\")\" && printf %s \"${{b#+}}\" | base64 -d > \"./$f.kernel-part\" && cat \"./$f.kernel-part\" > \"./$f\" && rm \"./$f.kernel-part\" && echo \"W $($S < \"./$f\" | cut -c1-64) $f\"; done",
            head(c)
        );
        let out = String::from_utf8_lossy(&c.ask(&script, input.into_bytes())?).into_owned();
        for l in out.lines() {
            match l.split_once(' ') {
                Some(("D", p)) => {
                    c.files.remove(p);
                    t += &format!("Deleted there: {p}\n");
                }
                Some(("W", r)) => {
                    let (s, p) = r.split_once(' ').unwrap_or((r, ""));
                    if mine.get(p).and_then(Option::as_deref) == Some(s) {
                        c.files.insert(p.to_string(), s.to_string());
                        t += &format!("Sent: {p}\n");
                    }
                }
                _ => {}
            }
        }
        // Also when a later one failed: what was sent is known.
        save(top, c)?;
    }
    let open = changes(&c.files, &here);
    let there = if open.is_empty() { Side::default() } else { c.there()? };
    let mut both = false;
    for (p, now) in &open {
        if there.files.get(p) == now.as_ref() && !there.hides(p) {
            // The same change was made there.
            match now {
                Some(s) => c.files.insert(p.clone(), s.clone()),
                None => c.files.remove(p),
            };
            continue;
        }
        if there.files.get(p) == c.files.get(p) && !there.hides(p) {
            return Err(format!("{t}{p} could not be written there"));
        }
        both = true;
        t += &format!("Changed on both sides, not sent: {p}\n");
    }
    save(top, c)?;
    let hidden = here.hidden(&c.files);
    if mine.is_empty() && hidden.is_empty() {
        t += "Nothing was changed here\n";
    }
    t += &kept_back(&hidden, "Not sent, and not deleted there", "here");
    t += &left_out(&here.left);
    Ok(Pushed { both, hidden: !hidden.is_empty(), left: !here.left.is_empty() || !hidden.is_empty(), say: t })
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let cut = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let o = field::opts(&args[..cut], &["port", "ssh-config", "skip"], &[], USAGE)?;
    let words: Vec<&str> = o.pos.iter().map(String::as_str).collect();
    if let ["open", from, to] = words[..] {
        return open(&o, from, to);
    }
    let [what, here, ref more @ ..] = words[..] else { return Err(USAGE.into()) };
    let top = crate::place::real(here).map_err(|e| format!("{here}: {e}"))?;
    let mut c = load(&top)?;
    match (what, more) {
        ("status", []) => {
            let (now, there) = (c.here(&top)?, c.there()?);
            let left: Vec<String> = now.left.iter().chain(&there.left).cloned().collect();
            let hidden = kept_back(&now.hidden(&c.files), "Not compared", "here") + &kept_back(&there.hidden(&c.files), "Not compared", "on the other side");
            let (mine, theirs) = (changes(&c.files, &now), changes(&c.files, &there));
            let mut t = format!("{}:{}\n", c.host, c.folder);
            for p in mine.keys().chain(theirs.keys()).collect::<BTreeSet<_>>() {
                t += &format!("{}: {p}\n", match (mine.get(p), theirs.get(p)) {
                    (Some(a), Some(b)) if a == b => "The same change on both sides",
                    (Some(_), Some(_)) => "Changed on both sides",
                    (Some(_), None) => "Changed here",
                    _ => "Changed there",
                });
            }
            let both = mine.iter().any(|(p, a)| theirs.get(p).is_some_and(|b| a != b));
            t += &hidden;
            if mine.is_empty() && theirs.is_empty() && hidden.is_empty() {
                t += if left.is_empty() { "Both sides are the same\n" } else { "All that is copied is the same on both sides\n" };
            }
            Ok((t + &left_out(&left), if both { 3 } else if left.is_empty() && hidden.is_empty() { 0 } else { 5 }))
        }
        ("update", []) => {
            let (now, there) = (c.here(&top)?, c.there()?);
            let (mine, theirs) = (changes(&c.files, &now), changes(&c.files, &there));
            let mut t = String::new();
            let mut both = false;
            let mut want = BTreeMap::new();
            for (p, new) in &theirs {
                match (mine.get(p), new) {
                    (Some(a), b) if a != b => {
                        both = true;
                        t += &format!("Changed on both sides, the one here is kept: {p}\n");
                    }
                    // Nothing is written through a link, and nothing behind one is deleted.
                    (_, Some(_)) if now.hides(p) => {
                        both = true;
                        t += &format!("Changed there, and a link is here, so it was not taken: {p}\n");
                    }
                    (_, None) if now.hides(p) => {
                        c.files.remove(p);
                        t += &format!("Deleted there. The link that is here stays: {p}\n");
                    }
                    (_, Some(s)) => {
                        want.insert(p.clone(), s.clone());
                    }
                    (_, None) => {
                        if now.files.contains_key(p) {
                            std::fs::remove_file(top.join(p)).map_err(|e| format!("{p}: {e}"))?;
                        }
                        c.files.remove(p);
                        t += &format!("Deleted, as it is there: {p}\n");
                    }
                }
            }
            for (p, b) in c.fetch(&want)? {
                put(&top, &p, &b)?;
                t += &format!("Taken: {p}\n");
                c.files.insert(p, sum(&b));
            }
            save(&top, &c)?;
            let hidden = there.hidden(&c.files);
            if theirs.is_empty() && hidden.is_empty() {
                t += "Nothing was changed there\n";
            }
            t += &kept_back(&hidden, "Not taken, and not deleted here", "on the other side");
            Ok((t + &left_out(&there.left), if both { 3 } else if there.left.is_empty() && hidden.is_empty() { 0 } else { 5 }))
        }
        ("push", []) => {
            let p = push(&top, &mut c)?;
            Ok((p.say, if p.both { 3 } else if p.left { 5 } else { 0 }))
        }
        ("get", [file]) => {
            if !inside(file) {
                return Err(format!("{file} is no path inside of the project"));
            }
            let b = c.fetch(&BTreeMap::from([((*file).to_string(), String::new())]))?.remove(*file).ok_or("it did not come")?;
            let old = c.files.get(*file).or_else(|| c.got.get(*file)).cloned();
            // Written over only when it is what came from there before, or the same again.
            if let Some(now) = std::fs::read(top.join(file)).ok().map(|n| sum(&n)).filter(|n| *n != sum(&b) && Some(n) != old.as_ref()) {
                return Err(if old.is_some() { format!("{file} was changed here: push or put it away first") } else { format!("{file} is there already and did not come from there (SHA-256 {now}): put it away first") });
            }
            put(&top, file, &b)?;
            // Only when it is here: a sum of what was not written would make the old file look like a change of yours.
            let known = if c.files.contains_key(*file) { &mut c.files } else { &mut c.got };
            known.insert((*file).to_string(), sum(&b));
            save(&top, &c)?;
            Ok((format!("{file}: {} bytes, SHA-256 {}\n", b.len(), sum(&b)), 0))
        }
        ("run", []) if cut + 1 < args.len() => {
            let p = push(&top, &mut c)?;
            print!("{}", p.say);
            if p.both {
                return Ok(("Nothing was run: the files there are not those here. See kernel-cli remote status\n".into(), 3));
            }
            // The one there is as it was. What is built from it would say nothing of the one here.
            if p.hidden {
                return Ok(("Nothing was run: a file of the project was not sent, so the one there may not be the one here. Put the file itself here in place of the link\n".into(), 5));
            }
            let _ = std::io::stdout().flush();
            // The person's own line goes to the shell there as it was typed.
            let status = c.ssh(&format!("cd {} && {}", quoted(&c.folder), args[cut + 1..].join(" ")))?.status().map_err(|e| format!("ssh could not start: {e}"))?;
            let code = status.code().unwrap_or(2);
            Ok((if code == 255 { format!("No connection to {}, or the command ended with 255\n", c.host) } else { format!("On {} it ended with {code}\n", c.host) }, code))
        }
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The other computer chooses the names. Git runs programs that the settings in `.git` name.
    #[test]
    fn a_name_that_a_system_takes_for_the_git_folder_is_left_out() {
        for n in [".git", ".GIT", ".git.", ".git ", ".git. .", ".git::$INDEX_ALLOCATION", "git~1", "GIT~1"] {
            assert!(is_git(n), "{n}");
        }
        for n in [".gitignore", ".github", "git", "git~", "a.git", ".gitattributes"] {
            assert!(!is_git(n), "{n}");
        }
    }

    fn twin(files: &[&str]) -> Twin {
        Twin { host: "h".into(), folder: "f".into(), port: None, ssh_config: None, skip: vec!["build".into()], files: files.iter().map(|f| (f.to_string(), sum(b"1"))).collect(), got: BTreeMap::new() }
    }

    /// A file that is gone is a change. One that is hidden by a link, itself or in a folder above it, is none.
    #[test]
    fn what_a_link_hides_is_not_gone() {
        let c = twin(&["a.c", "src/b.c", "src/deep/c.c", "srcs/d.c", "e.c"]);
        let side = Side { files: BTreeMap::from([("e.c".to_string(), sum(b"2"))]), left: vec![], shut: ["a.c", "src"].map(String::from).into() };
        let want = BTreeMap::from([("e.c".to_string(), Some(sum(b"2"))), ("srcs/d.c".to_string(), None)]);
        assert_eq!(changes(&c.files, &side), want);
        assert_eq!(side.hidden(&c.files), ["a.c", "src/b.c", "src/deep/c.c"]);
    }

    /// The same on the disk: a file and a folder became links, a name cannot be read, and one file was deleted.
    #[test]
    #[cfg(unix)]
    fn a_file_that_became_a_link_is_not_deleted() {
        let top = std::env::temp_dir().join(format!("kernel-remote-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(top.join("else/where")).unwrap();
        let top = crate::place::real(&top).unwrap();
        for f in ["keep.c", "else/a.c", "else/where/b.c", "a\\b.c"] {
            std::fs::write(top.join(f), "1").unwrap();
        }
        std::os::unix::fs::symlink("else/a.c", top.join("a.c")).unwrap();
        std::os::unix::fs::symlink("else/where", top.join("src")).unwrap();
        std::os::unix::fs::symlink("nowhere", top.join("lost.c")).unwrap();
        let c = twin(&["a.c", "else/a.c", "else/where/b.c", "gone.c", "keep.c", "lost.c", "src/b.c"]);
        let side = c.here(&top).unwrap();
        std::fs::remove_dir_all(&top).unwrap();
        assert_eq!(changes(&c.files, &side), BTreeMap::from([("gone.c".to_string(), None)]), "{side:?}");
        assert_eq!(side.hidden(&c.files), ["a.c", "lost.c", "src/b.c"]);
        assert_eq!(side.left.len(), 4, "the three links and the name with a \\ in it: {:?}", side.left);
    }

    #[test]
    fn bytes_and_words_for_the_shell_there() {
        // RFC 4648, section 10.
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(a.as_bytes()), b);
        }
        assert_eq!((quoted("a b"), quoted("~/it's"), quoted("~")), ("'a b'".into(), "~/'it'\\''s'".into(), "~".into()));
        assert!(inside("a/b.c") && !inside("../b") && !inside("/b") && !inside("a//b") && !inside("a/./b") && !inside("a\nb"));
    }
}

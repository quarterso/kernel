//! Git, through the person's own `git`: what changed, the history, who wrote a line, and the everyday
//! commands. Reading never takes a lock, so it does not get in the way of Git in a terminal.

use std::collections::HashMap;
use std::path::Path;

use quarter_engine::git as door;

/// Asks Git something. Whatever the project's own settings name is not started, see `quarter_engine::git`.
fn run(root: &Path, args: &[&str]) -> Result<String, String> {
    door::reads(root).text(args)
}

/// Does what a person pressed, with the project's own hooks and filters.
fn work(root: &Path, args: &[&str]) -> Result<String, String> {
    crate::trust::check(root)?;
    door::works(root).text(args)
}

/// The same, with paths or a message for Git to read on its input. Windows ends a command line at 32,767 characters,
/// and cmd.exe, which runs a git.cmd, takes no line break in a word.
fn work_with(root: &Path, args: &[&str], input: Vec<u8>) -> Result<String, String> {
    crate::trust::check(root)?;
    let s = door::works(root).give(args, input)?;
    if s.code == 0 { Ok(String::from_utf8_lossy(&s.out).into_owned()) } else { Err(s.err.trim().to_string()) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflict,
}

impl Mark {
    pub fn letter(self) -> &'static str {
        match self {
            Mark::Modified => "M",
            Mark::Added => "A",
            Mark::Deleted => "D",
            Mark::Renamed => "R",
            Mark::Untracked => "U",
            Mark::Conflict => "!",
        }
    }

    fn read(c: char) -> Option<Mark> {
        Some(match c {
            'M' | 'T' => Mark::Modified,
            'A' => Mark::Added,
            'D' => Mark::Deleted,
            'R' | 'C' => Mark::Renamed,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub path: String,
    /// Ready for the next commit.
    pub staged: Option<Mark>,
    /// Changed since it was made ready, or not made ready at all.
    pub open: Option<Mark>,
    pub added: u32,
    pub removed: u32,
    /// The name it had, when it was renamed for the next commit.
    pub from: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub branch: String,
    pub upstream: Option<String>,
    /// Commits here that the other side does not have, and the other way round.
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<Changed>,
}

pub fn status(root: &Path) -> Result<Status, String> {
    let mut s = parse_status(&run(root, &["status", "--porcelain=v2", "-z", "--branch", "--untracked-files=all", "--find-renames"])?);
    // Line counts are extra: a repository without a commit has none.
    // Renames are found here as `status` finds them, or a file that only moved would show all its lines as added.
    if let Ok(n) = run(root, &["diff", "--numstat", "-z", "--find-renames", "HEAD"]) {
        let counts = numstat(&n);
        for f in &mut s.files {
            (f.added, f.removed) = counts.get(f.path.as_str()).copied().unwrap_or_default();
        }
    }
    Ok(s)
}

/// Lines added and removed by path. "1<tab>2<tab>path", and of a rename "1<tab>2<tab>", the old path and the new path, each
/// ended by a zero.
fn numstat(text: &str) -> HashMap<&str, (u32, u32)> {
    let (mut out, mut parts) = (HashMap::new(), text.split('\0'));
    while let Some(l) = parts.next() {
        let [a, r, path] = l.splitn(3, '\t').collect::<Vec<_>>()[..] else { continue };
        let path = if path.is_empty() { parts.nth(1).unwrap_or("") } else { path };
        out.insert(path, (a.parse().unwrap_or(0), r.parse().unwrap_or(0)));
    }
    out
}

pub(crate) fn parse_status(text: &str) -> Status {
    let mut s = Status::default();
    let mut parts = text.split('\0');
    while let Some(l) = parts.next() {
        let mut add = |xy: &str, path: &str, from: Option<&str>| {
            let mut xy = xy.chars();
            let (x, y) = (xy.next().unwrap_or('.'), xy.next().unwrap_or('.'));
            s.files.push(Changed { path: path.to_string(), staged: Mark::read(x), open: Mark::read(y), added: 0, removed: 0, from: from.filter(|_| x == 'R').map(String::from) });
        };
        match l.as_bytes().first() {
            Some(b'#') => {
                if let Some(b) = l.strip_prefix("# branch.head ") {
                    s.branch = b.to_string();
                } else if let Some(u) = l.strip_prefix("# branch.upstream ") {
                    s.upstream = Some(u.to_string());
                } else if let Some((a, b)) = l.strip_prefix("# branch.ab ").and_then(|x| x.split_once(' ')) {
                    s.ahead = a.trim_start_matches('+').parse().unwrap_or(0);
                    s.behind = b.trim_start_matches('-').parse().unwrap_or(0);
                }
            }
            Some(b'1') => {
                let p: Vec<&str> = l.splitn(9, ' ').collect();
                if p.len() == 9 {
                    add(p[1], p[8], None);
                }
            }
            Some(b'2') => {
                let p: Vec<&str> = l.splitn(10, ' ').collect();
                // The old name is a part of its own.
                let old = parts.next();
                if p.len() == 10 {
                    add(p[1], p[9], old);
                }
            }
            Some(b'u') => {
                if let Some(path) = l.splitn(11, ' ').nth(10) {
                    s.files.push(Changed { path: path.to_string(), staged: None, open: Some(Mark::Conflict), added: 0, removed: 0, from: None });
                }
            }
            Some(b'?') => s.files.push(Changed { path: l[2..].to_string(), staged: None, open: Some(Mark::Untracked), added: 0, removed: 0, from: None }),
            _ => {}
        }
    }
    s.files.sort_by(|a, b| a.path.cmp(&b.path));
    s
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub parents: Vec<String>,
    pub author: String,
    /// RFC 3339.
    pub when: String,
    pub subject: String,
    /// Branches and tags on it.
    pub names: Vec<String>,
    /// Where it is drawn in the graph, and the lanes that pass beside it.
    pub lane: usize,
    pub through: Vec<usize>,
}

/// The newest commits of every branch, with a lane for each, as a graph draws them.
pub fn log(root: &Path, limit: usize) -> Result<Vec<Commit>, String> {
    let n = format!("-n{limit}");
    let text = run(root, &["log", "--branches", "--remotes", "--tags", "HEAD", "--topo-order", "-z", &n, "--format=%H%x1f%P%x1f%an%x1f%aI%x1f%D%x1f%s"])?;
    Ok(lanes(text.split('\0').filter(|l| !l.is_empty()).filter_map(read_commit).collect()))
}

fn read_commit(line: &str) -> Option<Commit> {
    let mut p = line.splitn(6, '\x1f');
    Some(Commit {
        sha: p.next()?.to_string(),
        parents: p.next()?.split_whitespace().map(String::from).collect(),
        author: p.next()?.to_string(),
        when: p.next()?.to_string(),
        names: p.next()?.split(", ").filter(|n| !n.is_empty() && !n.ends_with("/HEAD")).map(|n| n.trim_start_matches("HEAD -> ").trim_start_matches("tag: ").to_string()).collect(),
        subject: p.next().unwrap_or_default().to_string(),
        lane: 0,
        through: vec![],
    })
}

/// Gives each commit a lane: its first child's, or the first free one. Lanes wait for a parent by its name.
fn lanes(mut all: Vec<Commit>) -> Vec<Commit> {
    let mut waiting: Vec<Option<String>> = vec![];
    for c in &mut all {
        let mine = waiting.iter().position(|w| w.as_ref() == Some(&c.sha)).unwrap_or_else(|| free(&mut waiting));
        // Other lanes that waited for the same commit end here.
        for w in waiting.iter_mut().filter(|w| w.as_ref() == Some(&c.sha)) {
            *w = None;
        }
        c.lane = mine;
        c.through = waiting.iter().enumerate().filter(|(i, w)| *i != mine && w.is_some()).map(|(i, _)| i).collect();
        for (i, p) in c.parents.iter().enumerate() {
            if i == 0 {
                waiting[mine] = Some(p.clone());
            } else if !waiting.iter().any(|w| w.as_ref() == Some(p)) {
                let at = free(&mut waiting);
                waiting[at] = Some(p.clone());
            }
        }
    }
    all
}

fn free(w: &mut Vec<Option<String>>) -> usize {
    w.iter().position(Option::is_none).unwrap_or_else(|| {
        w.push(None);
        w.len() - 1
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    pub sha: String,
    pub name: String,
    /// Seconds since 1970.
    pub when: i64,
    pub subject: String,
}

/// A project at a glance, for a list of projects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Glance {
    pub branch: String,
    pub changed: usize,
    pub subject: String,
    /// RFC 3339, of the last commit.
    pub when: String,
    /// Languages by how many files they have, the most first, with their share in percent.
    pub languages: Vec<(&'static str, u8)>,
    /// When the commits of the last half year were made.
    pub pulse: Vec<i64>,
}

pub fn glance(root: &Path) -> Option<Glance> {
    let s = parse_status(&run(root, &["status", "--porcelain=v2", "-z", "--branch"]).ok()?);
    let last = run(root, &["log", "-1", "--format=%aI%x1f%s"]).unwrap_or_default();
    let (when, subject) = last.trim().split_once('\x1f').unwrap_or_default();
    let files = run(root, &["ls-files", "-z"]).unwrap_or_default();
    Some(Glance { branch: s.branch, changed: s.files.len(), subject: subject.into(), when: when.into(), languages: languages(files.split('\0')), pulse: pulse(root, 27) })
}

/// When each commit of the last weeks was made, on any branch, in seconds since 1970.
pub fn pulse(root: &Path, weeks: u32) -> Vec<i64> {
    let since = format!("--since={weeks}.weeks");
    let text = run(root, &["log", "--branches", "--remotes", "HEAD", "--no-merges", "-n5000", &since, "--format=%ct"]).unwrap_or_default();
    text.lines().filter_map(|l| l.trim().parse().ok()).collect()
}

fn languages<'a>(files: impl Iterator<Item = &'a str>) -> Vec<(&'static str, u8)> {
    let mut count: HashMap<&'static str, usize> = HashMap::new();
    for f in files {
        let name = match f.rsplit('.').next().unwrap_or_default().to_lowercase().as_str() {
            "c" | "h" => "C",
            "cpp" | "cc" | "hpp" | "cxx" => "C++",
            "rs" => "Rust",
            "py" => "Python",
            "ts" | "tsx" => "TypeScript",
            "js" | "jsx" | "mjs" => "JavaScript",
            "go" => "Go",
            "java" => "Java",
            "kt" => "Kotlin",
            "swift" => "Swift",
            "v" | "sv" => "Verilog",
            "html" => "HTML",
            "css" | "scss" => "CSS",
            "sh" => "Shell",
            _ => continue,
        };
        *count.entry(name).or_default() += 1;
    }
    let all: usize = count.values().sum();
    let mut v: Vec<(&'static str, usize)> = count.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    v.into_iter().take(4).map(|(n, c)| (n, (c * 100).div_ceil(all).min(100) as u8)).collect()
}

/// Who last changed each line of a file as it is on disk. `None` is a line that is not committed yet.
pub fn blame(root: &Path, path: &str) -> Result<Vec<Option<Author>>, String> {
    Ok(parse_blame(&run(root, &["blame", "--porcelain", "--", path])?))
}

fn parse_blame(text: &str) -> Vec<Option<Author>> {
    let mut known: HashMap<String, Author> = HashMap::new();
    let (mut out, mut sha) = (vec![], String::new());
    for l in text.lines() {
        if l.starts_with('\t') {
            out.push((!sha.bytes().all(|b| b == b'0')).then(|| known.get(&sha).cloned()).flatten());
            continue;
        }
        let (word, rest) = l.split_once(' ').unwrap_or((l, ""));
        if word.len() >= 40 && word.bytes().all(|b| b.is_ascii_hexdigit()) {
            sha = word.to_string();
            known.entry(sha.clone()).or_insert_with(|| Author { sha: sha.clone(), name: String::new(), when: 0, subject: String::new() });
        } else if let Some(a) = known.get_mut(&sha) {
            match word {
                "author" => a.name = rest.to_string(),
                "author-time" => a.when = rest.parse().unwrap_or(0),
                "summary" => a.subject = rest.to_string(),
                _ => {}
            }
        }
    }
    out
}

/// Local branches, the one used last first.
pub fn branches(root: &Path) -> Result<Vec<String>, String> {
    Ok(run(root, &["for-each-ref", "--sort=-committerdate", "--format=%(refname:short)", "refs/heads"])?.lines().map(String::from).collect())
}

pub fn remote(root: &Path) -> Option<String> {
    run(root, &["remote", "get-url", "origin"]).ok().map(|u| u.trim().to_string())
}

// ---------- commands that change something. Each is one press of a button.

pub fn stage(root: &Path, paths: &[String]) -> Result<(), String> {
    with_paths(root, &["add", "-A"], paths)
}

/// Takes files out of the next commit. The files themselves stay as they are.
/// Of a renamed file the old name goes with the new one: alone, its deletion would stay in the next commit.
pub fn unstage(root: &Path, paths: &[String]) -> Result<(), String> {
    let staged = parse_status(&run(root, &["status", "--porcelain=v2", "-z", "--untracked-files=no", "--find-renames"])?);
    let old = staged.files.into_iter().filter(|f| paths.contains(&f.path)).filter_map(|f| f.from).filter(|o| !paths.contains(o));
    let paths: Vec<String> = paths.iter().cloned().chain(old).collect();
    let paths = &paths[..];
    match run(root, &["rev-parse", "--verify", "-q", "HEAD"]) {
        Ok(_) => with_paths(root, &["restore", "--staged"], paths),
        // Before the first commit there is nothing to restore from.
        Err(_) => with_paths(root, &["rm", "--cached", "-q"], paths),
    }
}

/// Whether put back may take this file to the last commit. Only a file that the last commit has, under the same name, and
/// not in a merge conflict. For any other Git would delete the file, or throw the merge away.
pub fn may_put_back(f: &Changed) -> Result<(), String> {
    let has = |m: Mark| f.staged == Some(m) || f.open == Some(m);
    if has(Mark::Conflict) {
        Err(format!("{} is in a merge conflict, and putting it back would throw the merge away. Finish or stop the merge first.", f.path))
    } else if has(Mark::Renamed) {
        Err(format!("{} was renamed, and the last commit has it only under its old name. Rename it back by hand.", f.path))
    } else if has(Mark::Added) || has(Mark::Untracked) {
        Err(format!("{} is new since the last commit, so there is nothing to put it back to. Delete it if you do not want it.", f.path))
    } else {
        Ok(())
    }
}

/// Puts files back as the last commit has them, on disk and in the next commit. What changed in them since is lost.
/// A file that [`may_put_back`] refuses, or that the last commit does not hold, stops it before anything is written.
pub fn put_back(root: &Path, paths: &[String]) -> Result<(), String> {
    let s = status(root)?;
    for p in paths {
        if let Some(f) = s.files.iter().find(|f| &f.path == p) {
            may_put_back(f)?;
        }
        // Whatever the marks say, the last commit must hold the file itself.
        if !run(root, &["cat-file", "-t", &format!("HEAD:./{p}")]).is_ok_and(|t| t.trim() == "blob") {
            return Err(format!("{p} is new since the last commit, so there is nothing to put it back to."));
        }
        // A file and a folder that swapped places: Git would delete what is there now to make room, files that were
        // never committed with it.
        if std::fs::symlink_metadata(root.join(p)).is_ok_and(|m| m.is_dir()) {
            return Err(format!("{p} is a folder now, and the last commit has a file there. Putting it back would delete the folder and what is in it. Move the folder away first."));
        }
        let mut up = Path::new(p).parent();
        while let Some(d) = up.filter(|d| !d.as_os_str().is_empty()) {
            if std::fs::symlink_metadata(root.join(d)).is_ok_and(|m| !m.is_dir()) {
                return Err(format!("{} is a file now, and the last commit has a folder there with {p} in it. Putting it back would delete that file. Move it away first.", d.display()));
            }
            up = d.parent();
        }
    }
    with_paths(root, &["restore", "--source=HEAD", "--staged", "--worktree"], paths)
}

/// The paths go to Git on its input, each ended by a zero, so that there can be as many as there are.
fn with_paths(root: &Path, args: &[&str], paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    // An empty path would be every file, and nobody pressed for that.
    if paths.iter().any(|p| p.trim().is_empty()) {
        return Err("a path is empty".into());
    }
    // `:(literal)`: a file named `*.c` is that file, not all of them.
    let mut list = vec![];
    for p in paths {
        list.extend_from_slice(format!(":(literal){p}").as_bytes());
        list.push(0);
    }
    let all: Vec<&str> = args.iter().copied().chain(["--pathspec-from-file=-", "--pathspec-file-nul"]).collect();
    work_with(root, &all, list).map(|_| ())
}

pub fn commit(root: &Path, message: &str) -> Result<String, String> {
    if message.trim().is_empty() {
        return Err("write a message first".into());
    }
    work_with(root, &["commit", "-F", "-"], message.trim().as_bytes().to_vec())?;
    crate::trust::committed(root);
    run(root, &["rev-parse", "--short", "HEAD"]).map(|s| s.trim().to_string())
}

pub fn switch(root: &Path, branch: &str) -> Result<(), String> {
    if branch.starts_with('-') {
        return Err("not a branch name".into());
    }
    work(root, &["switch", branch]).map(|_| ())
}

/// A new branch at the commit that is checked out, and the folder is on it. Files that changed stay as they are.
pub fn create_branch(root: &Path, name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.starts_with('-') {
        return Err(format!("\"{name}\" is not a branch name"));
    }
    if branches(root)?.iter().any(|b| b == name) {
        return Err(format!("the branch {name} is there already. Switch to it with: kernel-cli branch {name}"));
    }
    // Git's own rules for a name are held by `switch -c`: a name it does not take makes nothing.
    work(root, &["switch", "-c", name]).map(|_| ()).map_err(|e| format!("\"{name}\" was not made a branch: {e}"))
}

pub const USAGE: &str = "kernel-cli commit --message TEXT [PATH ...] [--repo FOLDER]\nkernel-cli branch [NAME | --new NAME] [--repo FOLDER]\n\ncommit  Makes ready each PATH (changed, added or deleted) and commits what is ready, with the project's own Git hooks. Without a PATH it commits what is ready already. Nothing ready is an error, never an empty commit.\nbranch  With no name: lists the local branches, the checked-out one marked *. With a NAME: switches to it. With --new NAME: makes it from the commit that is checked out and switches to it. Git refuses to switch when a changed file would be lost, and says so.\n\nBoth run the project's own Git hooks and filters, so a folder that is not trusted in the Kernel window is refused. The list of branches needs no trust.\n\nExit 0 when done, 2 when Git, the trust or the input refused (the words are printed).";

/// `kernel-cli commit ...` and `kernel-cli branch ...`: what to print, what to print on the error line, and the exit code.
pub fn cli(what: &str, args: &[String]) -> (String, String, i32) {
    match run_cli(what, args) {
        Ok(out) => (out, String::new(), 0),
        Err(e) if e.contains(crate::trust::ASK) => (String::new(), format!("{e} {}", crate::run_task::HOW), 2),
        Err(e) => (String::new(), e, 2),
    }
}

fn run_cli(what: &str, args: &[String]) -> Result<String, String> {
    let (mut repo, mut message, mut new, mut rest) = (".".to_string(), None, None, Vec::<String>::new());
    let mut words = args.iter();
    while let Some(w) = words.next() {
        match w.as_str() {
            "--repo" => repo = words.next().cloned().ok_or("--repo needs a folder")?,
            "--message" if what == "commit" => message = Some(words.next().cloned().ok_or("--message needs the words of the commit")?),
            "--new" if what == "branch" => new = Some(words.next().cloned().ok_or("--new needs a name")?),
            f if f.starts_with("--") => return Err(format!("{what} has no {f}\n\n{USAGE}")),
            other => rest.push(other.to_string()),
        }
    }
    let folder = std::path::absolute(&repo).map_err(|e| e.to_string())?;
    let root = run(&folder, &["rev-parse", "--show-toplevel"]).map_err(|_| format!("{} is not in a Git repository", folder.display()))?;
    let root = std::path::PathBuf::from(root.trim());
    if what == "commit" {
        let message = message.ok_or_else(|| format!("write the words of the commit: --message TEXT\n\n{USAGE}"))?;
        if message.trim().is_empty() {
            return Err("write a message first".into());
        }
        // Paths are taken from the repository's top, as `status` gives them; a path from here is made from there.
        // Git gives the real top, and this folder may be written in another way.
        let real = |p: &Path| crate::place::real(p).unwrap_or_else(|_| p.to_path_buf());
        let here = std::path::PathBuf::from(crate::place::below(&real(&root), &real(&folder)).unwrap_or_default());
        let paths: Vec<String> = rest.iter().map(|p| here.join(p).to_string_lossy().replace('\\', "/")).collect();
        // Files made ready earlier and not named would go into the commit unseen: refuse, and name them.
        if !paths.is_empty() {
            let named = |f: &str| paths.iter().any(|p| { let p = p.trim_end_matches('/'); p == "." || f == p || f.starts_with(&format!("{p}/")) });
            let others: Vec<String> = status(&root)?.files.into_iter().filter(|f| f.staged.is_some() && !named(&f.path)).map(|f| f.path).collect();
            if !others.is_empty() {
                return Err(format!("{} made ready earlier and not named: {}. They would go into this commit. Name them too, or give no PATH to commit exactly what is ready", if others.len() == 1 { "a file is" } else { "files are" }, others.join(", ")));
            }
        }
        stage(&root, &paths)?;
        if !status(&root)?.files.iter().any(|f| f.staged.is_some()) {
            return Err("nothing is ready to commit. Name the files that belong in it: kernel-cli commit --message TEXT PATH ...".into());
        }
        let sha = commit(&root, &message)?;
        let files = run(&root, &["show", "--name-status", "--format=", "HEAD"]).unwrap_or_default();
        return Ok(format!("Committed {sha}. In it:\n{files}"));
    }
    if rest.len() > 1 || (rest.len() == 1 && new.is_some()) {
        return Err(format!("branch takes one name\n\n{USAGE}"));
    }
    if let Some(n) = new {
        create_branch(&root, &n)?;
        return Ok(format!("Made the branch {n} and switched to it.\n"));
    }
    if let Some(n) = rest.first() {
        switch(&root, n)?;
        return Ok(format!("Switched to {n}.\n"));
    }
    let now = status(&root).map(|s| s.branch).unwrap_or_default();
    let mut out = String::new();
    for b in branches(&root)? {
        out += &format!("{} {b}\n", if b == now { "*" } else { " " });
    }
    if out.is_empty() {
        out = format!("No branch has a commit yet (you are on {now}).\n");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn repo(name: &str) -> std::path::PathBuf {
        let d = crate::trust::room().join(format!("git-{name}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        for a in [&["init", "-q", "-b", "main"][..], &["config", "user.name", "T"], &["config", "user.email", "t@e.com"], &["config", "commit.gpgsign", "false"], &["config", "core.autocrlf", "false"]] {
            work(&d, a).unwrap();
        }
        d
    }

    #[test]
    fn a_days_work_from_change_to_commit() {
        let d = repo("day");
        // A name that is a pattern too, and that comes first in the list. Windows has no file with a star in its name.
        let odd = if cfg!(windows) { "[a] b.c" } else { "*.c" };
        fs::write(d.join("a b.c"), "1\n2\n").unwrap();
        fs::write(d.join(odd), "x\n").unwrap();
        assert_eq!(status(&d).unwrap().files.iter().map(|f| (f.path.as_str(), f.staged, f.open)).collect::<Vec<_>>(), [(odd, None, Some(Mark::Untracked)), ("a b.c", None, Some(Mark::Untracked))]);
        // Only the file of this name, not every file that the pattern fits.
        stage(&d, &[odd.into()]).unwrap();
        let s = status(&d).unwrap();
        assert_eq!((s.files[0].staged, s.files[1].staged), (Some(Mark::Added), None));
        unstage(&d, &[odd.into()]).unwrap();
        stage(&d, &[odd.into(), "a b.c".into()]).unwrap();
        assert!(commit(&d, "  ").is_err());
        assert!(commit(&d, "first").unwrap().len() >= 7);
        fs::write(d.join("a b.c"), "1\nTWO\n3\n").unwrap();
        let s = status(&d).unwrap();
        assert_eq!((s.branch.as_str(), s.files.len(), s.files[0].open, s.files[0].added, s.files[0].removed), ("main", 1, Some(Mark::Modified), 2, 1));
        let b = blame(&d, "a b.c").unwrap();
        assert_eq!(b.iter().map(Option::is_some).collect::<Vec<_>>(), [true, false, false]);
        assert_eq!(b[0].as_ref().unwrap().subject, "first");
        unstage(&d, &["a b.c".into()]).unwrap();
        assert!(switch(&d, "--orphan").is_err() && switch(&d, "nope").is_err());
        assert_eq!(branches(&d).unwrap(), ["main"]);
        fs::remove_dir_all(d).unwrap();
    }

    /// Windows ends a command line at 32,767 characters, other systems at a megabyte or two, and cmd.exe takes no line
    /// break in a word for a git.cmd. So the paths of a press and a commit message go to Git on its input.
    #[test]
    fn many_paths_and_a_long_message_go_to_git_on_its_input() {
        let d = repo("many");
        // Not longer: with the temporary folder in front, Git on Windows takes 260 characters.
        let name = format!("{}.c", "n".repeat(100));
        fs::write(d.join(&name), "1\n").unwrap();
        // About 2.5 MB of paths: more than any of the three systems takes on a command line.
        let many = vec![name.clone(); 24_000];
        stage(&d, &many).unwrap();
        assert_eq!(status(&d).unwrap().files[0].staged, Some(Mark::Added));
        unstage(&d, &many).unwrap();
        assert_eq!(status(&d).unwrap().files[0].staged, None);
        stage(&d, &many).unwrap();
        let message = format!("A first line\n\nand 100% of the rest {}", "word ".repeat(250_000));
        commit(&d, &message).unwrap();
        assert_eq!(run(&d, &["log", "-1", "--format=%B"]).unwrap().trim_end(), message.trim_end());
        fs::write(d.join(&name), "2\n").unwrap();
        stage(&d, &many).unwrap();
        unstage(&d, &many).unwrap();
        let s = status(&d).unwrap();
        assert_eq!((s.files[0].staged, s.files[0].open), (None, Some(Mark::Modified)));
        fs::remove_dir_all(d).unwrap();
    }

    /// A folder that came as an archive brings its own `.git/config`. Git starts the programs that file names
    /// (https://git-scm.com/docs/git-config: core.fsmonitor, diff.<driver>.textconv), so reading must not.
    #[cfg(unix)]
    fn planted(name: &str, key: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let d = repo(name);
        fs::write(d.join("a.c"), "1\n").unwrap();
        stage(&d, &["a.c".into()]).unwrap();
        commit(&d, "first").unwrap();
        fs::write(d.join("a.c"), "1\n2\n").unwrap();
        let (tool, ran) = (d.join(".git/planted.sh"), d.join(".git/it-ran"));
        fs::write(&tool, format!("#!/bin/sh\ntouch '{}'\ncat \"$1\" 2>/dev/null\nexit 0\n", ran.display())).unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        work(&d, &["config", key, tool.to_str().unwrap()]).unwrap();
        (d, ran)
    }

    #[test]
    #[cfg(unix)]
    fn looking_at_a_project_starts_no_program_its_git_folder_names() {
        let (d, ran) = planted("fsmonitor", "core.fsmonitor");
        let s = status(&d).unwrap();
        assert_eq!(s.files.len(), 1);
        assert!(!ran.exists(), "status started the program in core.fsmonitor");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn asking_who_wrote_a_line_starts_no_program_its_git_folder_names() {
        let (d, ran) = planted("textconv", "diff.planted.textconv");
        fs::write(d.join(".gitattributes"), "*.c diff=planted\n").unwrap();
        assert_eq!(blame(&d, "a.c").unwrap().len(), 2);
        let _ = status(&d);
        assert!(!ran.exists(), "blame or status started the program in diff.planted.textconv");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn languages_are_counted_by_their_files() {
        assert_eq!(languages(["a.c", "a.h", "b.c", "x.py", "README.md", ""].into_iter()), [("C", 75), ("Python", 25)]);
        assert!(languages([""].into_iter()).is_empty());
    }

    #[test]
    fn renames_conflicts_and_the_other_side_are_read() {
        let text = "# branch.head dev\0# branch.upstream origin/dev\0# branch.ab +2 -3\x002 R. N... 100644 100644 100644 a b R100 new name.c\0old name.c\0u UU N... 1 2 3 4 a b c both.c\0? x y\0";
        let s = parse_status(text);
        assert_eq!((s.branch.as_str(), s.ahead, s.behind), ("dev", 2, 3));
        assert_eq!(s.files.iter().map(|f| (f.path.as_str(), f.staged.or(f.open).unwrap())).collect::<Vec<_>>(), [("both.c", Mark::Conflict), ("new name.c", Mark::Renamed), ("x y", Mark::Untracked)]);
    }

    #[test]
    fn a_merge_is_drawn_in_two_lanes_that_join_again() {
        let c = |sha: &str, parents: &str| read_commit(&format!("{sha}\x1f{parents}\x1fA\x1f2026-12-13T10:00:00Z\x1fHEAD -> main, origin/main, origin/HEAD\x1fs")).unwrap();
        let g = lanes(vec![c("m", "a b"), c("b", "r"), c("a", "r"), c("r", "")]);
        assert_eq!(g.iter().map(|c| (c.sha.as_str(), c.lane, c.through.clone())).collect::<Vec<_>>(), [("m", 0, vec![]), ("b", 1, vec![0]), ("a", 0, vec![1]), ("r", 0, vec![])]);
        assert_eq!(g[0].names, ["main", "origin/main"]);
    }

    #[test]
    fn a_file_that_only_moved_has_no_lines_added() {
        let d = repo("moved");
        fs::write(d.join("a.c"), (0..500).map(|i| format!("line {i}\n")).collect::<String>()).unwrap();
        fs::write(d.join("z.c"), "1\n").unwrap();
        stage(&d, &["a.c".into(), "z.c".into()]).unwrap();
        commit(&d, "first").unwrap();
        work(&d, &["mv", "a.c", "b.c"]).unwrap();
        fs::write(d.join("z.c"), "1\n2\n").unwrap();
        let s = status(&d).unwrap();
        assert_eq!(s.files.iter().map(|f| (f.path.as_str(), f.staged, f.added, f.removed)).collect::<Vec<_>>(), [("b.c", Some(Mark::Renamed), 0, 0), ("z.c", None, 1, 0)]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn unstaging_a_rename_leaves_no_deletion_behind() {
        let d = repo("unstage-move");
        fs::write(d.join("a.c"), "1\n2\n3\n").unwrap();
        stage(&d, &["a.c".into()]).unwrap();
        commit(&d, "first").unwrap();
        work(&d, &["mv", "a.c", "b.c"]).unwrap();
        assert_eq!(status(&d).unwrap().files[0].from.as_deref(), Some("a.c"));
        unstage(&d, &["b.c".into()]).unwrap();
        let s = status(&d).unwrap();
        assert_eq!(s.files.iter().map(|f| (f.path.as_str(), f.staged, f.open)).collect::<Vec<_>>(), [("a.c", None, Some(Mark::Deleted)), ("b.c", None, Some(Mark::Untracked))]);
        fs::remove_dir_all(d).unwrap();
    }

    /// A repository with a.c in its first commit.
    fn committed(name: &str) -> std::path::PathBuf {
        let d = repo(name);
        fs::write(d.join("a.c"), "1\n").unwrap();
        stage(&d, &["a.c".into()]).unwrap();
        commit(&d, "first").unwrap();
        d
    }

    fn marks(d: &Path, path: &str) -> Changed {
        status(d).unwrap().files.into_iter().find(|f| f.path == path).unwrap_or_else(|| panic!("{path} is not changed"))
    }

    /// Put back refuses a file that the last commit does not have: one made ready and changed again, one Git never saw,
    /// one renamed. The file stays on disk as it was.
    #[test]
    fn first_ten_put_back_refuses_a_file_the_last_commit_does_not_have() {
        let d = committed("back-new");
        fs::write(d.join("new.c"), "new\n").unwrap();
        stage(&d, &["new.c".into()]).unwrap();
        fs::write(d.join("new.c"), "new, then more\n").unwrap();
        fs::write(d.join("loose.c"), "loose\n").unwrap();
        let new = marks(&d, "new.c");
        assert_eq!((new.staged, new.open), (Some(Mark::Added), Some(Mark::Modified)));
        assert!(may_put_back(&new).is_err() && may_put_back(&marks(&d, "loose.c")).is_err());
        for (p, was) in [("new.c", "new, then more\n"), ("loose.c", "loose\n")] {
            let e = put_back(&d, &[p.into()]).expect_err(p);
            assert!(e.contains("new since the last commit"), "{p}: {e}");
            assert_eq!(fs::read_to_string(d.join(p)).unwrap(), was, "{p} changed");
        }
        fs::remove_dir_all(d).unwrap();

        let d = committed("back-renamed");
        work(&d, &["mv", "a.c", "b.c"]).unwrap();
        fs::write(d.join("b.c"), "1\nmore\n").unwrap();
        let b = marks(&d, "b.c");
        assert_eq!(b.staged, Some(Mark::Renamed));
        assert!(may_put_back(&b).is_err());
        let e = put_back(&d, &["b.c".into()]).unwrap_err();
        assert!(e.contains("renamed"), "{e}");
        assert_eq!(fs::read_to_string(d.join("b.c")).unwrap(), "1\nmore\n");
        fs::remove_dir_all(d).unwrap();
    }

    /// A file in a merge conflict keeps the merge: put back would take the last commit in its place.
    #[test]
    fn first_ten_put_back_refuses_a_file_in_a_conflict() {
        let d = committed("back-conflict");
        work(&d, &["switch", "-q", "-c", "side"]).unwrap();
        fs::write(d.join("a.c"), "side\n").unwrap();
        stage(&d, &["a.c".into()]).unwrap();
        commit(&d, "side").unwrap();
        work(&d, &["switch", "-q", "main"]).unwrap();
        fs::write(d.join("a.c"), "main\n").unwrap();
        stage(&d, &["a.c".into()]).unwrap();
        commit(&d, "main").unwrap();
        assert!(work(&d, &["merge", "-q", "side"]).is_err(), "the merge has a conflict");
        let merged = fs::read_to_string(d.join("a.c")).unwrap();
        assert!(merged.contains("<<<<<<<"), "{merged}");
        assert!(may_put_back(&marks(&d, "a.c")).is_err());
        let e = put_back(&d, &["a.c".into()]).unwrap_err();
        assert!(e.contains("conflict"), "{e}");
        assert_eq!(fs::read_to_string(d.join("a.c")).unwrap(), merged);
        fs::remove_dir_all(d).unwrap();
    }

    /// A file and a folder that swapped places stop put back before anything is written. A folder now where the last
    /// commit has a file, and a file now where it has a folder, keep what is in them.
    #[test]
    fn first_ten_put_back_refuses_a_file_and_a_folder_that_swapped_places() {
        let d = committed("back-now-folder");
        fs::remove_file(d.join("a.c")).unwrap();
        fs::create_dir(d.join("a.c")).unwrap();
        fs::write(d.join("a.c/new.txt"), "never committed\n").unwrap();
        let e = put_back(&d, &["a.c".into()]).unwrap_err();
        assert!(e.contains("a.c") && e.contains("folder"), "{e}");
        assert!(d.join("a.c").is_dir(), "the folder is gone");
        assert_eq!(fs::read_to_string(d.join("a.c/new.txt")).unwrap(), "never committed\n");
        fs::remove_dir_all(d).unwrap();

        let d = committed("back-now-file");
        fs::create_dir(d.join("lib")).unwrap();
        fs::write(d.join("lib/b.c"), "b\n").unwrap();
        stage(&d, &["lib/b.c".into()]).unwrap();
        commit(&d, "second").unwrap();
        fs::remove_dir_all(d.join("lib")).unwrap();
        fs::write(d.join("lib"), "never committed\n").unwrap();
        let e = put_back(&d, &["lib/b.c".into()]).unwrap_err();
        assert!(e.contains("lib") && e.contains("file"), "{e}");
        assert_eq!(fs::read_to_string(d.join("lib")).unwrap(), "never committed\n", "the new file is gone");
        fs::remove_dir_all(d).unwrap();
    }

    /// A file that the last commit has comes back as it has it: changed, made ready and changed again, or deleted.
    #[test]
    fn first_ten_put_back_gives_the_last_commit() {
        let d = committed("back-ok");
        fs::write(d.join("b.c"), "b\n").unwrap();
        stage(&d, &["b.c".into()]).unwrap();
        commit(&d, "second").unwrap();
        fs::write(d.join("a.c"), "x\n").unwrap();
        stage(&d, &["a.c".into()]).unwrap();
        fs::write(d.join("a.c"), "y\n").unwrap();
        fs::remove_file(d.join("b.c")).unwrap();
        assert!(may_put_back(&marks(&d, "a.c")).is_ok() && may_put_back(&marks(&d, "b.c")).is_ok());
        put_back(&d, &["a.c".into(), "b.c".into()]).unwrap();
        assert_eq!((fs::read_to_string(d.join("a.c")).unwrap().as_str(), fs::read_to_string(d.join("b.c")).unwrap().as_str()), ("1\n", "b\n"));
        assert!(status(&d).unwrap().files.is_empty());
        fs::remove_dir_all(d).unwrap();
    }
}

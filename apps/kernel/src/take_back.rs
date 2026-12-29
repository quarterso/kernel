//! Put one change back, or all of them (row 113), with Git alone: `kernel-cli take-back [--file PATH [--change N] | --all]
//! [--yes PLAN] [--repo FOLDER]`.
//!
//! With nothing named it lists what is changed against the last commit, and the changes in each file with their numbers.
//! With `--file`, `--file` and `--change`, or `--all` it shows what would go back, and a plan. With `--yes PLAN` it does that:
//! the plan is a sum over the changes and the files as they are, so when anything moved meanwhile it is refused.
//!
//! Before a byte is written, each file that is touched is copied to `.git/kernel-taken-back/PLAN/`, so what was taken back
//! can be had again. A new file is moved there. Files that are made ready for a commit are refused, since Git would keep the
//! change there; so are submodules and files in a conflict. Git writes the files, with the project's own filters, so the
//! folder has to be trusted. A person applies it: an agent is not offered this command.

use std::path::{Path, PathBuf};

use quarter_engine::git as door;

use crate::field;

pub const USAGE: &str = "kernel-cli take-back [--file PATH [--change N] | --all] [--yes PLAN] [--repo FOLDER]\n\nWith nothing named: the changes since the last commit, each with its number. --file, --change and --all show a plan; --yes PLAN puts it back.\n\nExit 0 listed, shown or put back, 2 refused (the words are printed; nothing was changed, or it says what was).";

struct File {
    path: String,
    /// Not in the last commit and not known to Git: putting it back takes it away.
    new: bool,
    head: String,
    /// The changes of the file, each from its "@@" line on. None for a file with no lines to show.
    changes: Vec<String>,
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The head of a patch and its hunks.
fn hunks(patch: &str) -> (String, Vec<String>) {
    let mut out: Vec<String> = vec![];
    let mut head = String::new();
    for l in patch.split_inclusive('\n') {
        if l.starts_with("@@ ") {
            out.push(l.to_string());
        } else {
            out.last_mut().unwrap_or(&mut head).push_str(l);
        }
    }
    (head, out)
}

fn list(root: &Path) -> Result<Vec<File>, String> {
    let git = door::reads(root);
    let names = |t: String| t.split('\0').filter(|s| !s.is_empty()).map(str::to_string).collect::<Vec<_>>();
    let changed = names(git.text(&["diff", "--name-only", "--no-renames", "-z", "HEAD", "--"]).map_err(|e| format!("Git: {e}"))?);
    let new = names(git.text(&["ls-files", "--others", "--exclude-standard", "-z"])?);
    let mut out = vec![];
    for path in changed {
        // No context: changes that stand close together stay apart, and each can go back alone.
        let patch = git.bytes(&["diff", "--no-renames", "--full-index", "--src-prefix=a/", "--dst-prefix=b/", "-U0", "HEAD", "--", path.as_str()])?;
        let (head, changes) = match String::from_utf8(patch) {
            Ok(t) => {
                let h = hunks(&t);
                // Only the time of the file is another: Git names it, and shows no change.
                if h.1.is_empty() && h.0.lines().count() < 2 {
                    continue;
                }
                h
            }
            Err(_) => (String::new(), vec![]),
        };
        out.push(File { path, new: false, head, changes });
    }
    out.extend(new.into_iter().map(|path| File { path, new: true, head: String::new(), changes: vec![] }));
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// What stands at a path now, for the plan: its bytes, or that it is a link or gone.
fn now(at: &Path) -> Result<Vec<u8>, String> {
    match at.symlink_metadata() {
        Err(_) => Ok(b"gone".to_vec()),
        Ok(m) if m.file_type().is_symlink() => std::fs::read_link(at).map(|l| l.to_string_lossy().into_owned().into_bytes()).map_err(|e| format!("{}: {e}", at.display())),
        Ok(m) if m.is_file() => std::fs::read(at).map_err(|e| format!("{}: {e}", at.display())),
        Ok(_) => Err(format!("{} is not a file (a submodule or a repository of its own?): it is not put back from here", at.display())),
    }
}

fn plan(root: &Path, files: &[&File], change: Option<usize>) -> Result<String, String> {
    let mut all = format!("{}\n{change:?}\n", door::reads(root).text(&["rev-parse", "HEAD"])?.trim()).into_bytes();
    for f in files {
        let bytes = now(&root.join(&f.path))?;
        all.extend_from_slice(format!("{}\n{}\n{}\n", f.path, f.new, bytes.len()).as_bytes());
        all.extend_from_slice(&bytes);
    }
    Ok(quarter_report::sha256(&all)[..16].to_string())
}

/// Copies what stands there now. Nothing is written over: the folder is new for each plan and moment.
fn keep(root: &Path, id: &str, files: &[&File]) -> Result<PathBuf, String> {
    let git = PathBuf::from(door::reads(root).text(&["rev-parse", "--absolute-git-dir"])?.trim());
    let top = (0..1000).map(|n| git.join("kernel-taken-back").join(if n == 0 { id.to_string() } else { format!("{id}-{n}") })).find(|p| !p.exists()).ok_or("no room for the copies in .git/kernel-taken-back")?;
    std::fs::create_dir_all(&top).map_err(|e| format!("{}: {e}", top.display()))?;
    for f in files {
        let from = root.join(&f.path);
        if from.symlink_metadata().is_err() {
            continue;
        }
        let to = top.join(&f.path);
        std::fs::create_dir_all(to.parent().unwrap_or(&top)).map_err(|e| format!("{}: {e}", to.display()))?;
        let bytes = now(&from)?;
        std::fs::write(&to, &bytes).map_err(|e| format!("{}: {e}", to.display()))?;
        if std::fs::read(&to).ok().as_ref() != Some(&bytes) {
            return Err(format!("the copy of {} is not the same as the file: nothing was changed", f.path));
        }
    }
    Ok(top)
}

fn told(files: &[&File], change: Option<usize>) -> String {
    let mut t = String::new();
    for f in files {
        t += &match (f.new, f.changes.len()) {
            (true, _) => format!("{}: new, not in the last commit\n", f.path),
            (_, 0) => format!("{}: changed, with no lines to show; only the whole file can go back\n", f.path),
            _ => format!("{}\n", f.path),
        };
        for (i, c) in f.changes.iter().enumerate().filter(|(i, _)| change.is_none_or(|n| n == i + 1)) {
            t += &format!("  change {}: {}", i + 1, c.lines().map(|l| format!("{l}\n    ")).collect::<String>().trim_end());
            t.push('\n');
        }
    }
    t
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["file", "change", "yes", "repo"], &["all"], USAGE)?;
    o.files(0, USAGE)?;
    let here = std::path::absolute(o.one("repo")?.unwrap_or(".")).map_err(|e| e.to_string())?;
    let root = PathBuf::from(door::reads(&here).text(&["rev-parse", "--show-toplevel"]).map_err(|_| format!("{} is not in a Git repository", here.display()))?.trim());
    let all = list(&root)?;
    let change = o.one("change")?.map(|n| n.parse::<usize>().ok().filter(|n| *n > 0).ok_or("--change is the number of a change")).transpose()?;
    let chosen: Vec<&File> = match (o.one("file")?, o.flag("all")) {
        (None, false) if change.is_none() && o.one("yes")?.is_none() => {
            let every: Vec<&File> = all.iter().collect();
            return Ok((if every.is_empty() { "Nothing is changed since the last commit.\n".into() } else { told(&every, None) }, 0));
        }
        (Some(f), false) => {
            // From the top of the repository, as the list gives it.
            let f = f.trim_start_matches("./").replace('\\', "/");
            vec![all.iter().find(|x| x.path == f).ok_or_else(|| format!("{f} is not changed since the last commit"))?]
        }
        (None, true) if change.is_none() => all.iter().collect(),
        _ => return Err(format!("name one file, or --all; --change goes with --file\n\n{USAGE}")),
    };
    if chosen.is_empty() {
        return Err("nothing is changed since the last commit".into());
    }
    if let Some(n) = change {
        if n > chosen[0].changes.len() {
            return Err(format!("{} has {} changes that can go back alone, and no change {n}", chosen[0].path, chosen[0].changes.len()));
        }
    }
    let ready = door::reads(&root).text(&["diff", "--name-only", "--no-renames", "--cached", "-z", "HEAD", "--"])?;
    if let Some(f) = chosen.iter().find(|f| ready.split('\0').any(|r| r == f.path)) {
        return Err(format!("{} is made ready for the next commit, or in a conflict. Take it out first (git restore --staged): the change would stay there", f.path));
    }
    let id = plan(&root, &chosen, change)?;
    let Some(yes) = o.one("yes")? else {
        return Ok((format!("This would go back to the last commit:\n{}Nothing was changed. To put it back, add --yes {id}\n", told(&chosen, change)), 0));
    };
    if yes != id {
        return Err("the plan is not of what stands there now: a file changed since it was shown. Nothing was changed; look at the plan again".into());
    }
    crate::run_task::trusted(&root)?;
    let copies = keep(&root, &id, &chosen)?;
    let git = door::works(&root);
    let failed = |e: String| format!("{e}\nWhat stood there before is in {}", copies.display());
    let does = |args: &[&str], input: Vec<u8>| git.give(args, input).and_then(|s| if s.code == 0 { Ok(()) } else { Err(s.err.trim().to_string()) }).map_err(failed);
    match change {
        Some(n) => {
            let f = chosen[0];
            does(&["apply", "-R", "--unidiff-zero", "--whitespace=nowarn", "-"], format!("{}{}", f.head, f.changes[n - 1]).into_bytes())?;
        }
        None => {
            let mut paths = vec![];
            for f in chosen.iter().filter(|f| !f.new) {
                paths.extend_from_slice(format!(":(literal){}\0", f.path).as_bytes());
            }
            if !paths.is_empty() {
                does(&["restore", "--source=HEAD", "--worktree", "--pathspec-from-file=-", "--pathspec-file-nul"], paths)?;
            }
            for f in chosen.iter().filter(|f| f.new) {
                std::fs::remove_file(root.join(&f.path)).map_err(|e| failed(format!("{}: {e}", f.path)))?;
            }
        }
    }
    // What is there now, asked again: the chosen changes are gone, and each other one stands as it did.
    let after = list(&root)?;
    let count = |l: &[File], path: &str| l.iter().find(|x| x.path == path).map_or(0, |x| x.changes.len().max(1));
    for f in &all {
        let mine = chosen.iter().any(|c| c.path == f.path);
        let want = match (mine, change) {
            (false, _) => count(&all, &f.path),
            (true, None) => 0,
            (true, Some(_)) => f.changes.len() - 1,
        };
        if count(&after, &f.path) != want {
            return Err(failed(format!("{} is not as the plan said: look at it", f.path)));
        }
    }
    Ok((format!("Put back:\n{}What stood there before is in {}\n", told(&chosen, change), copies.display()), 0))
}

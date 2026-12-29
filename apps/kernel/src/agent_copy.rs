//! A second agent in its own copy (row 118): `kernel-cli agent-copy [new | bring NAME | remove NAME] [--repo FOLDER]`.
//!
//! `new` makes a Git worktree beside the project, `PROJECT-agent-2` on the branch `agent-2`, as the window does. The agent
//! that is started there never writes the files of the first one. With nothing named the copies are listed, each with what it
//! has: commits that are not in the project's branch, and files that are not committed. `bring` merges the branch of a copy
//! into the branch that is checked out here. Files not committed on either side are refused, since a merge would leave them
//! out or mix them in; a merge that conflicts is taken back whole, and the files are named. `remove` takes a copy away only
//! when all of its work is here.
//!
//! Git's hooks run at each of these, so the folder has to be trusted. No agent is started from the command line.

use std::path::{Path, PathBuf};

use quarter_engine::git as door;

use crate::field;

pub const USAGE: &str = "kernel-cli agent-copy [new | bring NAME | remove NAME] [--repo FOLDER]\n\nWith nothing named: the copies of this project and what each has. NAME is the branch, such as agent-2.\n\nExit 0 done, 3 the work conflicts and was not brought (nothing was changed), 2 refused.";

struct Copy {
    path: PathBuf,
    branch: String,
}

/// The first free copy beside a project, and its branch: `PROJECT-agent-2`, `agent-2`.
pub fn beside(root: &Path, taken: impl Fn(&Path, &str) -> bool) -> Option<(PathBuf, String)> {
    let name = root.file_name()?.to_string_lossy().into_owned();
    let up = root.parent()?;
    (2..100).map(|n| (up.join(format!("{name}-agent-{n}")), format!("agent-{n}"))).find(|(p, b)| !taken(p, b))
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The copies that were made for an agent: worktrees on a branch `agent-N`, without the one we stand in.
fn copies(root: &Path) -> Result<Vec<Copy>, String> {
    let s = door::works(root).text(&["worktree", "list", "--porcelain"])?;
    let mut out = vec![];
    let mut path = PathBuf::new();
    for l in s.lines() {
        if let Some(p) = l.strip_prefix("worktree ") {
            path = PathBuf::from(p);
        } else if let Some(b) = l.strip_prefix("branch refs/heads/") {
            let agent = b.strip_prefix("agent-").is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()));
            if agent && path != root {
                out.push(Copy { path: path.clone(), branch: b.to_string() });
            }
        }
    }
    Ok(out)
}

fn loose(at: &Path) -> Result<Vec<String>, String> {
    Ok(crate::git::status(at)?.files.into_iter().map(|f| f.path).collect())
}

/// The commits of a branch that are not in the one checked out here.
fn ahead(root: &Path, branch: &str) -> Result<Vec<String>, String> {
    Ok(door::reads(root).text(&["log", "--format=%h %s", &format!("HEAD..refs/heads/{branch}"), "--"])?.lines().map(str::to_string).collect())
}

fn few(v: &[String]) -> String {
    let more = if v.len() > 10 { format!(" and {} more", v.len() - 10) } else { String::new() };
    format!("{}{more}", v.iter().take(10).map(String::as_str).collect::<Vec<_>>().join(", "))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo"], &[], USAGE)?;
    let here = std::path::absolute(o.one("repo")?.unwrap_or(".")).map_err(|e| e.to_string())?;
    let root = PathBuf::from(door::reads(&here).text(&["rev-parse", "--show-toplevel"]).map_err(|_| format!("{} is not in a Git repository", here.display()))?.trim());
    crate::run_task::trusted(&root)?;
    let git = door::works(&root);
    let find = |name: &str| copies(&root)?.into_iter().find(|c| c.branch == name).ok_or_else(|| format!("there is no copy {name}. kernel-cli agent-copy lists them"));
    let words: Vec<&str> = o.pos.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] => {
            let mut t = String::new();
            for c in copies(&root)? {
                let (work, open) = (ahead(&root, &c.branch)?, loose(&c.path)?);
                t += &format!("{} in {}: {} commit(s) that are not here, {} file(s) not committed\n", c.branch, c.path.display(), work.len(), open.len());
                work.iter().for_each(|w| t += &format!("  {w}\n"));
            }
            Ok((if t.is_empty() { "No copy was made for a second agent.\n".into() } else { t }, 0))
        }
        ["new"] => {
            let branches = crate::git::branches(&root)?;
            let (place, branch) = beside(&root, |p, b| p.exists() || branches.iter().any(|x| x == b)).ok_or("there is no room beside this project for another copy")?;
            git.text(&["worktree", "add", "-b", &branch, &place.to_string_lossy()])?;
            let open = loose(&root)?;
            let left = if open.is_empty() { String::new() } else { format!("Not in the copy, since it is not committed: {}\n", few(&open)) };
            Ok((format!("Made {branch} in {}. Start the second agent there. Its work comes back with: kernel-cli agent-copy bring {branch}\n{left}", place.display()), 0))
        }
        ["bring", name] => {
            let c = find(name)?;
            for (at, whose) in [(&c.path, "the copy"), (&root, "this project")] {
                let open = loose(at)?;
                if !open.is_empty() {
                    return Err(format!("{whose} has files that are not committed: {}. Commit them first. Nothing was merged", few(&open)));
                }
            }
            // Taking back a merge that conflicts would take back that one too.
            if door::reads(&root).run(&["rev-parse", "--quiet", "--verify", "MERGE_HEAD"])?.code == 0 {
                return Err("a merge is not finished in this project: commit it or take it back first. Nothing was merged".into());
            }
            let work = ahead(&root, &c.branch)?;
            if work.is_empty() {
                return Ok((format!("{name} has nothing that is not here already.\n"), 0));
            }
            let before = door::reads(&root).text(&["rev-parse", "HEAD"])?;
            let said = git.run(&["merge", "--no-ff", "--no-edit", "-m", &format!("Bring back the work of {name}"), &format!("refs/heads/{name}")])?;
            if said.code == 0 {
                let files: Vec<String> = door::reads(&root).text(&["diff", "--name-only", before.trim(), "HEAD", "--"])?.lines().map(str::to_string).collect();
                let mut t = format!("Brought {} commit(s) of {name}, {} file(s): {}\n", work.len(), files.len(), few(&files));
                work.iter().for_each(|w| t += &format!("  {w}\n"));
                return Ok((t, 0));
            }
            let clash: Vec<String> = door::reads(&root).text(&["diff", "--name-only", "--diff-filter=U", "--"]).unwrap_or_default().lines().map(str::to_string).collect();
            // A merge that a hook or Git refused before it began has nothing to take back.
            let _ = git.run(&["merge", "--abort"]);
            let same = door::reads(&root).text(&["rev-parse", "HEAD"])? == before && loose(&root)?.is_empty();
            if !same {
                return Err(format!("the merge of {name} did not end, and could not be taken back whole: look at git status. {}", said.err.trim()));
            }
            if clash.is_empty() {
                return Err(format!("Git did not merge {name}: {}. Nothing was changed", said.err.trim()));
            }
            Ok((format!("FAIL        {name} changed the same lines as this branch: {}. Nothing was merged. Merge this branch in the copy, resolve it there, and bring it again.\n", few(&clash)), 3))
        }
        ["remove", name] => {
            let c = find(name)?;
            let (work, open) = (ahead(&root, &c.branch)?, loose(&c.path)?);
            if !work.is_empty() || !open.is_empty() {
                return Err(format!("{name} has work that is not here: {} commit(s), {} file(s) not committed. Nothing was removed", work.len(), open.len()));
            }
            // Without --force, so Git too refuses to lose something.
            git.text(&["worktree", "remove", &c.path.to_string_lossy()])?;
            git.text(&["branch", "-d", name])?;
            Ok((format!("Removed {} and the branch {name}. All of its work is here.\n", c.path.display()), 0))
        }
        _ => Err(USAGE.into()),
    }
}

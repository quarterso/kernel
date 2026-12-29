//! A folder of repositories as a person has it after a few weeks with agents: one ahead, one behind, one never
//! pushed, one on no branch, and a linked worktree beside its repository. Real Git, in a temporary folder, with a
//! bare repository as the remote. No network.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use kernel::fleet::{Repo, fetch_all, survey, survey_report, trust, untrusted};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", "-c", "protocol.file.allow=always"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?} in {}: {}", dir.display(), String::from_utf8_lossy(&out.stderr));
}

fn commit(dir: &Path, file: &str) {
    fs::write(dir.join(file), file).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", file]);
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-fleet-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    kernel::place::real(&d).unwrap()
}

fn find<'a>(rows: &'a [Repo], name: &str) -> &'a Repo {
    rows.iter().find(|r| r.name == name).unwrap_or_else(|| panic!("no row {name} in {:?}", rows.iter().map(|r| &r.name).collect::<Vec<_>>()))
}

#[test]
fn a_folder_of_repositories_reads_as_one_table() {
    let base = temp("table");
    let (remote, folder) = (base.join("remote.git"), base.join("team"));
    fs::create_dir_all(&folder).unwrap();
    git(&base, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    let url = remote.to_str().unwrap();

    // ahead: pushed once, then one commit more.
    git(&folder, &["clone", "-q", url, "ahead"]);
    let ahead = folder.join("ahead");
    commit(&ahead, "one");
    git(&ahead, &["push", "-q", "-u", "origin", "main"]);
    // behind: cloned now, and then the other one pushes again.
    git(&folder, &["clone", "-q", url, "behind"]);
    commit(&ahead, "two");
    git(&ahead, &["push", "-q"]);
    git(&folder.join("behind"), &["fetch", "-q"]);
    commit(&ahead, "three");
    // detached: on a commit, on no branch.
    git(&folder, &["clone", "-q", url, "detached"]);
    git(&folder.join("detached"), &["checkout", "-q", "--detach", "HEAD~1"]);
    // never pushed: its own Git, two commits and a new file, no remote at all.
    let alone = folder.join("alone");
    fs::create_dir_all(&alone).unwrap();
    git(&alone, &["init", "-q"]);
    commit(&alone, "a");
    commit(&alone, "b");
    fs::write(alone.join("new.txt"), "x").unwrap();
    // A linked worktree of `ahead`, on a branch of its own that was never pushed, with one commit of its own.
    git(&ahead, &["worktree", "add", "-q", "-b", "fix-cost", "../wt-fix-cost"]);
    commit(&folder.join("wt-fix-cost"), "fix");

    let rows = survey(&folder);
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(rows.len(), 4, "the worktree is no repository of its own: {names:?}");
    // What needs the person comes first: never pushed, then ahead, behind, and a clean one last. `ahead` counts as its
    // worktree, which holds commits that no remote has.
    assert_eq!(names, ["ahead", "alone", "behind", "detached"]);

    let a = find(&rows, "alone");
    assert_eq!((a.branch.as_deref(), a.upstream.as_deref(), a.unpushed, a.changed), (Some("main"), None, 2, 1));
    assert_eq!(a.words(), "1 entry changed, never pushed, 2 commits on no remote");

    let h = find(&rows, "ahead");
    assert_eq!((h.ahead, h.behind, h.upstream.as_deref()), (1, 0, Some("origin/main")));
    assert_eq!((h.linked, h.worktrees.len()), (1, 1));
    let w = &h.worktrees[0];
    assert_eq!((w.name.as_str(), w.branch.as_deref(), w.upstream.as_deref(), w.unpushed), ("wt-fix-cost", Some("fix-cost"), None, 2));

    let b = find(&rows, "behind");
    assert_eq!((b.ahead, b.behind, b.words().as_str()), (0, 1, "1 behind"));

    let d = find(&rows, "detached");
    assert_eq!((d.branch.as_deref(), d.words().as_str()), (None, "on no branch"));

    fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_worktree_whose_repository_is_elsewhere_stays_a_row_and_says_so() {
    let base = temp("elsewhere");
    let (main, folder) = (base.join("main"), base.join("here"));
    fs::create_dir_all(&main).unwrap();
    fs::create_dir_all(&folder).unwrap();
    git(&main, &["init", "-q"]);
    commit(&main, "a");
    git(&main, &["worktree", "add", "-q", "-b", "side", folder.join("wt").to_str().unwrap()]);
    let rows = survey(&folder);
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].name.as_str(), rows[0].branch.as_deref()), ("wt", Some("side")));
    assert!(rows[0].of.as_ref().is_some_and(|o| o.ends_with(".git")), "{:?}", rows[0].of);
    fs::remove_dir_all(base).unwrap();
}

/// A bare remote with one commit on `main`, and a folder to clone into.
fn with_remote(name: &str) -> (PathBuf, PathBuf, String) {
    let base = temp(name);
    let (remote, folder) = (base.join("remote.git"), base.join("team"));
    fs::create_dir_all(&folder).unwrap();
    git(&base, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    let url = remote.to_str().unwrap().to_string();
    git(&folder, &["clone", "-q", &url, "seed"]);
    commit(&folder.join("seed"), "first");
    git(&folder.join("seed"), &["push", "-q", "-u", "origin", "main"]);
    (base, folder, url)
}

#[test]
fn a_branch_whose_remote_branch_is_gone_is_not_called_clean() {
    let (base, folder, url) = with_remote("gone");
    git(&folder, &["clone", "-q", &url, "gone"]);
    let g = folder.join("gone");
    git(&g, &["switch", "-q", "-c", "topic"]);
    commit(&g, "x");
    commit(&g, "y");
    git(&g, &["push", "-q", "-u", "origin", "topic"]);
    // Somebody deletes the branch on the remote, and a fetch with --prune takes its name away here too.
    git(&base.join("remote.git"), &["branch", "-q", "-D", "topic"]);
    git(&g, &["fetch", "-q", "--prune"]);

    let rows = survey(&folder);
    let r = find(&rows, "gone");
    assert_eq!((r.upstream.as_deref(), r.gone, r.ahead, r.unpushed), (Some("origin/topic"), true, 0, 2));
    assert_eq!(r.words(), "its remote branch is gone, 2 commits on no remote");
    assert_eq!(r.level(), 1);
    // Gone, and nothing on it that is not elsewhere: still not "clean".
    git(&g, &["switch", "-q", "main"]);
    git(&g, &["merge", "-q", "--ff-only", "topic"]);
    git(&g, &["push", "-q", "origin", "main"]);
    git(&g, &["switch", "-q", "topic"]);
    let r = survey(&folder).into_iter().find(|r| r.name == "gone").unwrap();
    assert_eq!((r.gone, r.unpushed, r.words().as_str()), (true, 0, "its remote branch is gone"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn never_pushed_is_said_only_when_no_remote_has_a_branch_of_that_name() {
    let (base, folder, url) = with_remote("pushed");
    // Pushed without -u: it is on the remote, though Git has no upstream for it.
    git(&folder, &["clone", "-q", &url, "plain"]);
    let p = folder.join("plain");
    git(&p, &["switch", "-q", "-c", "feature"]);
    commit(&p, "f");
    git(&p, &["push", "-q", "origin", "feature"]);
    // Pushed without -u, and one commit more on top.
    git(&folder, &["clone", "-q", &url, "plus"]);
    let q = folder.join("plus");
    // Its own branch name: two commits made in different seconds would otherwise be refused by the remote.
    git(&q, &["switch", "-q", "-c", "feature-plus"]);
    commit(&q, "f");
    git(&q, &["push", "-q", "origin", "feature-plus"]);
    commit(&q, "g");
    // Not pushed at all.
    git(&folder, &["clone", "-q", &url, "lonely"]);
    let l = folder.join("lonely");
    git(&l, &["switch", "-q", "-c", "lonely"]);
    commit(&l, "l");

    let rows = survey(&folder);
    assert_eq!(find(&rows, "plain").words(), "pushed, no upstream set");
    assert_eq!(find(&rows, "plus").words(), "pushed, no upstream set, 1 commit on no remote");
    assert_eq!(find(&rows, "lonely").words(), "never pushed, 1 commit on no remote");
    assert_eq!(find(&rows, "lonely").level(), 1);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn the_table_never_fetches_and_says_how_old_the_fetch_is_and_fetch_all_does_it_when_pressed() {
    let (base, folder, url) = with_remote("fetch");
    git(&folder, &["clone", "-q", &url, "stale"]);
    let alone = folder.join("alone");
    fs::create_dir_all(&alone).unwrap();
    git(&alone, &["init", "-q"]);
    commit(&alone, "a");
    // The remote moves on, and "stale" has not asked.
    commit(&folder.join("seed"), "second");
    git(&folder.join("seed"), &["push", "-q"]);

    let rows = survey(&folder);
    let s = find(&rows, "stale");
    // It is behind, and the table cannot know: it does not fetch. It says that no fetch is recorded.
    assert_eq!((s.behind, s.fetched, s.fetched_words().as_str()), (0, None, "no fetch recorded"));
    assert!(!folder.join("stale/.git/FETCH_HEAD").exists(), "the table fetched by itself");
    assert_eq!(find(&rows, "alone").fetched_words(), "", "no remote, so no age to say");

    // The person presses "Fetch all". Nothing is fetched from a repository that they have not said yes to: that is
    // asked once, and it stays asked until they say yes.
    // Where Windows has the settings, and where Linux has them.
    std::env::set_var("APPDATA", base.join("config"));
    std::env::set_var("XDG_CONFIG_HOME", base.join("config"));
    let ask_first = untrusted(&rows);
    assert_eq!(ask_first.len(), 2, "{ask_first:?}");
    let refused = fetch_all(&rows);
    assert!(refused.iter().all(|d| d.error.as_deref().is_some_and(|e| e.starts_with("not fetched: you have not said yes"))), "{refused:?}");
    assert!(!folder.join("stale/.git/FETCH_HEAD").exists(), "a repository that was not trusted was fetched");
    trust(&ask_first).unwrap();
    assert!(untrusted(&rows).is_empty());
    // Every repository with a remote, each once, and none without.
    let done = fetch_all(&rows);
    let mut names: Vec<&str> = done.iter().map(|d| d.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["seed", "stale"]);
    assert!(done.iter().all(|d| d.error.is_none()), "{done:?}");
    let rows = survey(&folder);
    let s = find(&rows, "stale");
    assert_eq!((s.behind, s.words().as_str(), s.fetched_words().as_str()), (1, "1 behind", "last fetch of any remote under an hour ago"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn other_branches_stashes_a_detached_head_and_submodules_are_not_called_clean() {
    let (base, folder, url) = with_remote("other");
    // `busy` is on main with nothing to push, but another branch holds a commit that no remote has, and a stash.
    git(&folder, &["clone", "-q", &url, "busy"]);
    let b = folder.join("busy");
    git(&b, &["switch", "-q", "-c", "side"]);
    commit(&b, "side");
    git(&b, &["switch", "-q", "main"]);
    fs::write(b.join("first"), "edited").unwrap();
    git(&b, &["stash", "-q"]);
    // `loose` is on no branch and has a commit of its own.
    git(&folder, &["clone", "-q", &url, "loose"]);
    let l = folder.join("loose");
    git(&l, &["checkout", "-q", "--detach"]);
    commit(&l, "mine");
    // `many`: a new folder of three files is one entry, and says so. It has submodules, which are not looked into.
    git(&folder, &["clone", "-q", &url, "many"]);
    let m = folder.join("many");
    fs::create_dir_all(m.join("newdir")).unwrap();
    for f in ["a", "b", "c"] {
        fs::write(m.join("newdir").join(f), f).unwrap();
    }
    fs::write(m.join(".gitmodules"), "").unwrap();

    let rows = survey(&folder);
    let b = find(&rows, "busy");
    assert_eq!((b.words().as_str(), b.level()), ("1 other branch not pushed, 1 stash", 1));
    let l = find(&rows, "loose");
    assert_eq!((l.words().as_str(), l.level()), ("on no branch, 1 commit on no remote", 1));
    let m = find(&rows, "many");
    assert_eq!((m.changed, m.words().as_str()), (2, "2 entries changed; edits inside submodules are not looked at"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_broken_git_folder_is_not_read_as_the_repository_above_it() {
    let base = temp("broken");
    git(&base, &["init", "-q"]);
    commit(&base, "top");
    let folder = base.join("team");
    fs::create_dir_all(folder.join("hollow/.git")).unwrap();
    let rows = survey(&folder);
    assert_eq!(rows.len(), 1);
    let e = rows[0].error.as_deref().unwrap_or_default();
    assert!(e.starts_with(".git is broken"), "{:?}", rows[0]);
    assert_eq!(rows[0].level(), 0);
    fs::remove_dir_all(base).unwrap();
}

#[cfg(unix)]
#[test]
fn a_table_says_what_it_left_out() {
    let (base, folder, url) = with_remote("links");
    let far = base.join("far");
    fs::create_dir_all(&far).unwrap();
    git(&far, &["clone", "-q", &url, "elsewhere"]);
    std::os::unix::fs::symlink(far.join("elsewhere"), folder.join("linked")).unwrap();
    let s = survey_report(&folder);
    assert_eq!(s.repos.len(), 1);
    assert_eq!(s.notes, ["1 linked folder is not followed, and so not in the table: linked."]);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn every_unpushed_branch_is_counted_and_what_is_changed_comes_first() {
    let (base, folder, url) = with_remote("branches");
    git(&folder, &["clone", "-q", &url, "many"]);
    let m = folder.join("many");
    // 70 branches that hold a commit of their own, and 10 that hold nothing that the remote lacks.
    for i in 0..70 {
        git(&m, &["switch", "-q", "-c", &format!("b{i}"), "main"]);
        commit(&m, &format!("f{i}"));
    }
    for i in 0..10 {
        git(&m, &["branch", &format!("same{i}"), "main"]);
    }
    git(&m, &["switch", "-q", "main"]);
    // And five files changed on disk.
    for i in 0..5 {
        fs::write(m.join(format!("new{i}")), "x").unwrap();
    }
    let rows = survey(&folder);
    let r = find(&rows, "many");
    assert_eq!(r.other_unpushed, 70, "every branch with a commit of its own is counted");
    assert_eq!(r.words(), "5 entries changed, 70 other branches not pushed");
    assert_eq!(r.level(), 1);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn detached_checkouts_with_nothing_of_their_own_are_folded_and_the_others_are_not() {
    let (base, folder, url) = with_remote("detached-fold");
    for n in ["fix-a", "fix-b", "fix-c", "mine", "dirty"] {
        git(&folder, &["clone", "-q", &url, n]);
        git(&folder.join(n), &["checkout", "-q", "--detach"]);
    }
    commit(&folder.join("mine"), "own");
    fs::write(folder.join("dirty/new.txt"), "x").unwrap();
    let rows = survey(&folder);
    let (shown, folded) = kernel::fleet::fold_detached(&rows);
    let names = |v: &[&Repo]| v.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&folded), ["fix-a", "fix-b", "fix-c"]);
    assert_eq!(names(&shown), ["mine", "dirty", "seed"]);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn untracked_files_are_seen_whatever_the_repository_config_says() {
    let (base, folder, url) = with_remote("untracked");
    git(&folder, &["clone", "-q", &url, "hides"]);
    let h = folder.join("hides");
    git(&h, &["config", "status.showUntrackedFiles", "no"]);
    fs::write(h.join("new.txt"), "x").unwrap();
    let rows = survey(&folder);
    let r = find(&rows, "hides");
    assert_eq!((r.changed, r.words().as_str()), (1, "1 entry changed"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn ahead_commits_that_no_remote_has_are_red_and_ahead_commits_another_remote_has_are_not() {
    let (base, folder, url) = with_remote("ahead-red");
    let mirror = base.join("mirror.git");
    git(&base, &["init", "-q", "--bare", mirror.to_str().unwrap()]);
    // `lost`: two commits ahead, pushed nowhere.
    git(&folder, &["clone", "-q", &url, "lost"]);
    commit(&folder.join("lost"), "a");
    commit(&folder.join("lost"), "b");
    // `kept`: two commits ahead of its upstream, but another remote has them.
    git(&folder, &["clone", "-q", &url, "kept"]);
    let k = folder.join("kept");
    commit(&k, "a");
    commit(&k, "b");
    git(&k, &["remote", "add", "mirror", mirror.to_str().unwrap()]);
    git(&k, &["push", "-q", "mirror", "main"]);
    let rows = survey(&folder);
    let l = find(&rows, "lost");
    assert_eq!((l.ahead, l.unpushed, l.words().as_str(), l.level()), (2, 2, "2 ahead, 2 commits on no remote", 1));
    let k = find(&rows, "kept");
    assert_eq!((k.ahead, k.unpushed, k.words().as_str(), k.level()), (2, 0, "2 ahead", 2));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_branch_behind_another_unpushed_branch_is_counted_and_the_checked_out_one_is_not() {
    let (base, folder, url) = with_remote("behind-branch");
    git(&folder, &["clone", "-q", &url, "chain"]);
    let c = folder.join("chain");
    // `a` has one commit; `b` is `a` and one more; `cur` is checked out at the same commit as `b`.
    git(&c, &["switch", "-q", "-c", "a"]);
    commit(&c, "one");
    git(&c, &["switch", "-q", "-c", "b"]);
    commit(&c, "two");
    git(&c, &["switch", "-q", "-c", "cur"]);
    let rows = survey(&folder);
    let r = find(&rows, "chain");
    // `a` is behind `b`, and still holds a commit that no remote has. `b` shares its commit with the branch in front,
    // whose decoration reads "HEAD -> refs/heads/cur, refs/heads/b".
    assert_eq!((r.other_unpushed, r.other_names.clone()), (2, vec!["a".to_string(), "b".to_string()]));
    assert_eq!(r.unpushed, 2);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_branch_in_a_worktree_is_not_counted_twice_and_the_shared_counts_are_said_once() {
    let base = temp("wt-shared");
    let (main, folder) = (base.join("main"), base.join("here"));
    fs::create_dir_all(&main).unwrap();
    fs::create_dir_all(&folder).unwrap();
    git(&main, &["init", "-q"]);
    commit(&main, "a");
    // Another branch with a commit, and a stash, in the repository that is outside the folder.
    git(&main, &["switch", "-q", "-c", "elsewhere"]);
    commit(&main, "e");
    git(&main, &["switch", "-q", "main"]);
    fs::write(main.join("a"), "edited").unwrap();
    git(&main, &["stash", "-q"]);
    git(&main, &["worktree", "add", "-q", "-b", "w1", folder.join("wt1").to_str().unwrap()]);
    commit(&folder.join("wt1"), "w1c");
    git(&main, &["worktree", "add", "-q", "-b", "w2", folder.join("wt2").to_str().unwrap()]);
    let rows = survey(&folder);
    assert_eq!(rows.len(), 2);
    // The stash and the other branches (`elsewhere`, and `main`, which no row in the folder has) are said on one row only.
    // `w1` and `w2`, which the worktrees have, are their own rows' and are not counted again.
    let said: Vec<(&str, u32, u32)> = rows.iter().map(|r| (r.name.as_str(), r.stashes, r.other_unpushed)).collect();
    assert_eq!(said, [("wt1", 1, 2), ("wt2", 0, 0)], "{rows:?}");
    // The same repository inside the folder: its branch that a worktree has is not counted in its row.
    let inside = base.join("inside");
    fs::create_dir_all(&inside).unwrap();
    git(&inside, &["init", "-q"]);
    commit(&inside, "a");
    git(&inside, &["worktree", "add", "-q", "-b", "wt-branch", "../wtb"]);
    commit(&base.join("wtb"), "x");
    let rows = survey(&base);
    let r = rows.iter().find(|r| r.name == "inside").unwrap();
    assert_eq!(r.other_unpushed, 0, "{r:?}");
    assert_eq!(r.worktrees[0].unpushed, 2, "the initial commit and its own");
    fs::remove_dir_all(base).unwrap();
}

/// Git as a person types it, where a stop with a conflict is what is wanted.
fn git_stops(dir: &Path, args: &[&str]) {
    let out = Command::new("git").args(["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false", "-c", "core.editor=true"]).args(args).current_dir(dir).output().expect("git runs");
    assert!(!out.status.success(), "git {args:?} was meant to stop at a conflict");
}

/// A merge or a rebase that stopped at a conflict, with the conflict settled and nothing committed. Git then lists
/// nothing as changed, and the half-done rebase is on no branch with nothing of its own. Neither may read as clean.
#[test]
fn a_repository_in_the_middle_of_a_merge_or_a_rebase_is_not_called_clean() {
    let (base, folder, url) = with_remote("midway");
    for n in ["merging", "rebasing"] {
        git(&folder, &["clone", "-q", &url, n]);
        let r = folder.join(n);
        // Each its own branch on the remote: the second clone would else push over the first one's.
        let side = if n == "merging" { "theirs" } else { "side" };
        git(&r, &["switch", "-q", "-c", side]);
        fs::write(r.join("f.txt"), "side\n").unwrap();
        git(&r, &["add", "-A"]);
        git(&r, &["commit", "-q", "-m", "side"]);
        git(&r, &["push", "-q", "-u", "origin", side]);
        git(&r, &["switch", "-q", "main"]);
        fs::write(r.join("f.txt"), &format!("{n}\n")).unwrap();
        git(&r, &["add", "-A"]);
        git(&r, &["commit", "-q", "-m", n]);
        git(&r, &["push", "-q", "origin", "main"]);
    }
    let m = folder.join("merging");
    git_stops(&m, &["merge", "-q", "origin/theirs"]);
    git(&m, &["checkout", "-q", "--ours", "f.txt"]);
    git(&m, &["add", "f.txt"]);
    let b = folder.join("rebasing");
    git(&b, &["switch", "-q", "side"]);
    git_stops(&b, &["rebase", "-q", "origin/main"]);
    git(&b, &["checkout", "-q", "--ours", "f.txt"]);
    git(&b, &["add", "f.txt"]);

    let rows = survey(&folder);
    let merging = find(&rows, "merging");
    assert_eq!(merging.changed, 0, "the settled merge lists nothing as changed");
    assert_eq!(merging.words(), "a merge is not finished");
    assert_eq!(merging.level(), 1);
    let rebasing = find(&rows, "rebasing");
    assert_eq!((rebasing.branch.as_deref(), rebasing.changed), (None, 0));
    assert_eq!(rebasing.words(), "a rebase of side is not finished, on no branch");
    let (_, folded) = kernel::fleet::fold_detached(&rows);
    assert!(folded.is_empty(), "a rebase that is not finished was folded away as an idle checkout");
    assert!(kernel::fleet::table_words(&rows).contains("2 with a merge or rebase not finished"), "{}", kernel::fleet::table_words(&rows));
    fs::remove_dir_all(base).unwrap();
}

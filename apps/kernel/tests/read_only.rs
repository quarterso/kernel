//! The table of all repositories of a folder only READS them, until the person presses something.
//!
//! The folder here has the traps that a person's own repositories can have: a hook of every kind, a watcher that
//! `core.fsmonitor` names, a filter in `.gitattributes`, and a tracked file whose time moved, which makes a plain
//! `git status` write a new index. Each trap writes a file into its repository, or is itself the write. Opening the
//! folder (the same calls as `kernel --repos FOLDER`, and as adding a repository to the start page) must leave every
//! file of every repository exactly as it was: the same bytes, the same times, no new file and no lock.
//!
//! Then the one button that asks GitHub is pressed, with a `gh` of ours in front of the real one, which only writes a
//! line into a log outside the repositories. It may be called only with `pr list` and only after the press.
//!
//! This file is the whole test of that rule: `apps/kernel/tests/read_only.rs`. It covers `fleet::survey`,
//! `project::find_repositories`, `git::glance` and `fleet::waiting`, and so every read the table starts.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use kernel::fleet::{survey, waiting};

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

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Every hook that Git knows, a watcher, and a filter. Each one writes a file named after it into the repository.
fn set_traps(repo: &Path) {
    let git_dir = repo.join(".git");
    for hook in [
        "pre-commit", "prepare-commit-msg", "commit-msg", "post-commit", "pre-merge-commit", "post-merge", "pre-rebase", "post-checkout", "post-rewrite", "pre-push", "pre-auto-gc", "reference-transaction",
        "post-index-change", "applypatch-msg", "fsmonitor-watchman", "push-to-checkout",
    ] {
        script(&git_dir.join("hooks").join(hook), &format!("echo ran > '{}/HOOK-{hook}'", repo.display()));
    }
    let watcher = repo.join("..").join(format!("watcher-{}.sh", repo.file_name().unwrap().to_string_lossy()));
    // Version 2 of the watcher's answer: a token, a zero, and then the paths that changed. None are named.
    script(&watcher, &format!("echo ran > '{}/WATCHER-RAN'\nprintf 'token\\0'", repo.display()));
    let filter = repo.join("..").join(format!("filter-{}.sh", repo.file_name().unwrap().to_string_lossy()));
    script(&filter, &format!("echo ran > '{}/FILTER-RAN'\ncat", repo.display()));
    git(repo, &["config", "filter.trap.clean", filter.to_str().unwrap()]);
    git(repo, &["config", "filter.trap.smudge", filter.to_str().unwrap()]);
    fs::write(repo.join(".gitattributes"), "*.txt filter=trap\n").unwrap();
    git(repo, &["add", ".gitattributes"]);
    git(repo, &["commit", "-q", "--allow-empty", "-m", "attributes"]);
    // A tracked file with the same text and a new time: Git has to look at it, and a plain `git status` then writes
    // the index and runs the filter. The traps are made after the last commit, so none of them fired for the fixture.
    fs::write(repo.join("notes.txt"), "same text").unwrap();
    git(repo, &["add", "notes.txt"]);
    git(repo, &["-c", "core.hooksPath=/dev/null", "commit", "-q", "--allow-empty", "-m", "notes"]);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    fs::write(repo.join("notes.txt"), "same text").unwrap();
    // The fixture's own work left marks. Take them away: what is left is only what a read could add.
    for e in fs::read_dir(repo).unwrap().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with("HOOK-") || n == "WATCHER-RAN" || n == "FILTER-RAN" {
            fs::remove_file(e.path()).unwrap();
        }
    }
    // The watcher is named last: it is for the reads that come after, and not for the commits above.
    git(repo, &["config", "core.fsmonitor", watcher.to_str().unwrap()]);
}

fn marks(repo: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(repo).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("HOOK-") || n == "WATCHER-RAN" || n == "FILTER-RAN").collect();
    v.sort();
    v
}

/// Every file and folder under `top`, with its size, its time to the nanosecond and a sum of its bytes. A link counts
/// as a link. Git's own folders are in it.
fn snapshot(top: &Path) -> BTreeMap<PathBuf, (u64, u128, u64)> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, (u64, u128, u64)>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            let m = fs::symlink_metadata(&p).unwrap();
            let at = m.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let sum = if m.is_file() { fs::read(&p).unwrap().iter().fold(1469598103934665603u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(1099511628211)) } else { 0 };
            out.insert(p.clone(), (m.len(), at, sum));
            if m.is_dir() {
                walk(&p, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(top, &mut out);
    out
}

fn changes(before: &BTreeMap<PathBuf, (u64, u128, u64)>, after: &BTreeMap<PathBuf, (u64, u128, u64)>) -> Vec<String> {
    let mut v = vec![];
    for (p, x) in before {
        match after.get(p) {
            None => v.push(format!("gone: {}", p.display())),
            Some(y) if y != x => v.push(format!("changed: {}", p.display())),
            _ => {}
        }
    }
    v.extend(after.keys().filter(|p| !before.contains_key(*p)).map(|p| format!("new: {}", p.display())));
    v
}

#[test]
fn opening_a_folder_of_repositories_writes_nothing_in_them_and_asks_nobody_before_the_press() {
    let base = fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("kernel-read-only-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let (remote, folder, outside) = (base.join("remote.git"), base.join("team"), base.join("outside"));
    for d in [&folder, &outside] {
        fs::create_dir_all(d).unwrap();
    }
    git(&base, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    let url = remote.to_str().unwrap();

    // ahead, behind, detached, never pushed, with a worktree beside one: the kinds of row the table has.
    git(&folder, &["clone", "-q", url, "ahead"]);
    let ahead = folder.join("ahead");
    commit(&ahead, "one");
    git(&ahead, &["push", "-q", "-u", "origin", "main"]);
    git(&folder, &["clone", "-q", url, "behind"]);
    commit(&ahead, "two");
    git(&ahead, &["push", "-q"]);
    git(&folder.join("behind"), &["fetch", "-q"]);
    commit(&ahead, "three");
    git(&folder, &["clone", "-q", url, "detached"]);
    git(&folder.join("detached"), &["checkout", "-q", "--detach", "HEAD~1"]);
    let alone = folder.join("alone");
    fs::create_dir_all(&alone).unwrap();
    git(&alone, &["init", "-q"]);
    commit(&alone, "a");
    git(&ahead, &["worktree", "add", "-q", "-b", "fix-cost", "../wt-fix-cost"]);
    commit(&folder.join("wt-fix-cost"), "fix");
    // Two on GitHub's address, so that the pull request button has something to ask. Nothing ever contacts it.
    for name in ["site", "core"] {
        let r = folder.join(name);
        fs::create_dir_all(&r).unwrap();
        git(&r, &["init", "-q"]);
        commit(&r, "a");
        git(&r, &["remote", "add", "origin", &format!("https://github.com/acme/{name}.git")]);
    }
    // The worktree shares the Git folder of `ahead`, so its traps are the ones of `ahead`.
    let repos = ["ahead", "behind", "detached", "alone", "site", "core"];
    for r in repos {
        set_traps(&folder.join(r));
    }

    // The traps are live: a plain `git status` in a copy of one of these repositories does write, so that the test
    // below cannot pass for the reason that nothing was ever set to catch it.
    let copy = outside.join("copy");
    git(&outside, &["clone", "-q", "--no-hardlinks", folder.join("alone").to_str().unwrap(), "copy"]);
    set_traps(&copy);
    let index_before = fs::read(copy.join(".git/index")).unwrap();
    let plain = Command::new("git").args(["status", "--porcelain"]).current_dir(&copy).output().unwrap();
    assert!(plain.status.success(), "{}", String::from_utf8_lossy(&plain.stderr));
    // Each trap alone, so that none of them is taken for granted: the watcher, the filter and the index.
    let m = marks(&copy);
    assert!(m.contains(&"WATCHER-RAN".to_string()), "a plain git status did not start the watcher: {m:?}");
    assert!(m.contains(&"FILTER-RAN".to_string()), "a plain git status did not start the filter: {m:?}");
    assert!(fs::read(copy.join(".git/index")).unwrap() != index_before, "a plain git status did not rewrite the index");

    // A gh of ours, in front of the real one. It writes a line into a log outside every repository.
    let (bin, log) = (outside.join("bin"), outside.join("gh.log"));
    fs::create_dir_all(&bin).unwrap();
    script(
        &bin.join("gh"),
        &format!(
            r#"echo "$PWD|$*" >> '{log}'
case "$*" in
  "pr list --limit 100 --json number") echo '[{{"number":1}},{{"number":2}}]' ;;
  "pr list --limit 30 --json "*) echo '[{{"number":1,"title":"t","author":{{"login":"a"}},"url":"https://github.com/acme/x/pull/1","isDraft":false,"reviewDecision":"","mergeStateStatus":"UNSTABLE","mergeable":"UNKNOWN","statusCheckRollup":[{{"__typename":"CheckRun","name":"sandbox","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"https://github.com/acme/x/actions/runs/1"}}]}}]' ;;
  *) echo "gh: this test lets only pr list through" >&2; exit 1 ;;
esac"#,
            log = log.display()
        ),
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    std::env::set_var("PATH", path);

    // ---- opening the folder: what `kernel --repos FOLDER` and the start page's "Add" start
    let before = snapshot(&folder);
    let found = kernel::project::find_repositories(&folder, 3, 400);
    assert_eq!(found.len(), repos.len() + 1, "{found:?}");
    let rows = survey(&folder);
    for p in &found {
        kernel::git::glance(p);
    }
    let after = snapshot(&folder);
    assert_eq!(changes(&before, &after), Vec::<String>::new(), "opening the folder changed a repository");
    for r in repos {
        assert_eq!(marks(&folder.join(r)), Vec::<String>::new(), "a hook, the watcher or the filter of {r} ran");
    }
    assert!(!log.exists(), "gh was started before anybody pressed the pull request button: {:?}", fs::read_to_string(&log));
    assert_eq!(rows.len(), repos.len(), "{:?}", rows.iter().map(|r| &r.name).collect::<Vec<_>>());

    // ---- before the folder is trusted the button starts nothing, and says why
    kernel::trust::set_settings(&outside.join("settings"));
    let early = waiting(&rows);
    assert!(!log.exists(), "gh was started in a folder that nobody trusted: {:?}", fs::read_to_string(&log));
    assert!(early.iter().any(|x| x.note.as_deref().is_some_and(|n| n.contains("trust"))), "{:?}", early.iter().map(|x| &x.note).collect::<Vec<_>>());

    // ---- trusted, as a person does it; then the pull request button, and only that
    kernel::trust::trust_now(&folder, false).unwrap();
    let w = waiting(&rows);
    let after_press = snapshot(&folder);
    assert_eq!(changes(&before, &after_press), Vec::<String>::new(), "the pull request button changed a repository");
    let said = fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = said.lines().collect();
    // Two repositories are on GitHub, each asked twice: its count, and its list.
    assert_eq!(lines.len(), 4, "{said}");
    for l in &lines {
        let (cwd, args) = l.split_once('|').unwrap();
        assert!(args.starts_with("pr list "), "gh was asked for something that is not a list: {l}");
        assert!(cwd.ends_with("/site") || cwd.ends_with("/core"), "{l}");
        for forbidden in ["checkout", "merge", "comment", "review", "close", "create", "edit", "ready", "reopen", "fork", "sync"] {
            assert!(!args.split(' ').any(|a| a == forbidden), "{l}");
        }
    }
    // What came back is real: the failed check is named and not only counted, and the unknown is said.
    let site = w.iter().find(|x| x.repo == "site").unwrap();
    assert_eq!((site.open, site.read, site.unknown, site.items.len()), (2, 1, 1, 1));
    assert_eq!(site.items[0].1.failed[0].name, "sandbox");

    fs::remove_dir_all(&base).unwrap();
}

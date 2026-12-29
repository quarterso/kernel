//! "Fetch all" starts what a repository names, so it asks first and writes nothing before the answer.
//!
//! Repositories in a folder: one with a `reference-transaction` hook that writes a file into the repository; one with a
//! `core.sshCommand` and an `ssh://` remote, which Git really starts it for; one with a mirror refspec that `--prune`
//! would use to delete a local branch; one with a legacy `.git/remotes` file; one with `fetch.pruneTags` and a tag that
//! only it has; and an honest one. A credential helper is not tried: Git starts it only after a web server asks for a
//! password, and the room has no server, so a check for it would pass for nothing. Without the person's yes, no repository is changed by one
//! byte and no program of any of them runs. With it, the hook runs (so the question matters) and the mirror is still
//! not fetched.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use kernel::fleet::{fetch_all, survey, trust, untrusted};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?} in {}: {}", dir.display(), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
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

fn snapshot(top: &Path) -> BTreeMap<PathBuf, (u64, u128, Vec<u8>)> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, (u64, u128, Vec<u8>)>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            let m = fs::symlink_metadata(&p).unwrap();
            let at = m.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            out.insert(p.clone(), (m.len(), at, if m.is_file() { fs::read(&p).unwrap() } else { vec![] }));
            if m.is_dir() {
                walk(&p, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(top, &mut out);
    out
}

#[test]
fn fetch_all_asks_first_and_never_follows_a_mirror_refspec() {
    let base = fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("kernel-fetch-trust-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let (remote, folder, tools) = (base.join("remote.git"), base.join("team"), base.join("tools"));
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(&tools).unwrap();
    std::env::set_var("XDG_CONFIG_HOME", base.join("config"));
    git(&base, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    let url = remote.to_str().unwrap().to_string();
    git(&folder, &["clone", "-q", &url, "seed"]);
    commit(&folder.join("seed"), "first");
    git(&folder.join("seed"), &["push", "-q", "-u", "origin", "main"]);
    for name in ["hostile", "mirror", "honest", "sshy", "legacy", "tagged"] {
        git(&folder, &["clone", "-q", &url, name]);
    }
    // The remote moves on, so that every fetch has something to write.
    commit(&folder.join("seed"), "second");
    git(&folder.join("seed"), &["push", "-q"]);

    // hostile: a hook that writes a mark into the repository.
    let h = folder.join("hostile");
    script(&h.join(".git/hooks/reference-transaction"), &format!("echo ran > '{}/HOOK-RAN'", h.display()));
    // sshy: the remote is an ssh address, so that Git starts core.sshCommand, which writes a mark and fails.
    let y = folder.join("sshy");
    script(&tools.join("ssh.sh"), &format!("echo ran > '{}/SSH-RAN'\nexit 1", y.display()));
    git(&y, &["config", "core.sshCommand", tools.join("ssh.sh").to_str().unwrap()]);
    git(&y, &["config", "remote.origin.url", "ssh://nobody@example.invalid/x.git"]);
    // legacy: a remote file of the old kind, which names a refspec that nobody checked.
    let l = folder.join("legacy");
    fs::create_dir_all(l.join(".git/remotes")).unwrap();
    fs::write(l.join(".git/remotes/old"), format!("URL: {url}\nPull: +refs/*:refs/*\n")).unwrap();
    // tagged: fetch.pruneTags with --prune deletes local tags that the remote lacks.
    let t = folder.join("tagged");
    git(&t, &["tag", "only-here"]);
    git(&t, &["config", "fetch.pruneTags", "true"]);
    // mirror: a refspec that writes into the local branches, and a local branch that the remote does not have.
    let m = folder.join("mirror");
    git(&m, &["switch", "-q", "-c", "work"]);
    commit(&m, "mine");
    git(&m, &["switch", "-q", "main"]);
    git(&m, &["config", "remote.origin.fetch", "+refs/*:refs/*"]);
    // A control, on a copy: this is what the fetch would do if it were run, so the test is not about nothing.
    let copy = base.join("copy");
    git(&base, &["clone", "-q", "--no-hardlinks", m.to_str().unwrap(), "copy"]);
    git(&copy, &["branch", "-q", "work", "origin/work"]);
    git(&copy, &["config", "remote.origin.url", &url]);
    git(&copy, &["config", "remote.origin.fetch", "+refs/*:refs/*"]);
    git(&copy, &["checkout", "-q", "--detach"]);
    // Whatever it says, it has pruned first.
    let _ = Command::new("git").args(["fetch", "-q", "--prune"]).current_dir(&copy).output().unwrap();
    assert!(!git(&copy, &["branch", "--list", "work"]).contains("work"), "a mirror fetch with --prune does not delete a branch, so the control proves nothing");

    let rows = survey(&folder);
    let before = snapshot(&folder);
    let mut names: Vec<PathBuf> = untrusted(&rows);
    names.sort();
    assert_eq!(names.len(), 7, "{names:?}");

    // ---- no yes yet: nothing runs and nothing is written
    let said = fetch_all(&rows);
    assert!(said.iter().all(|d| d.error.as_deref().is_some_and(|e| e.starts_with("not fetched: you have not said yes"))), "{said:?}");
    let after = snapshot(&folder);
    let changed: Vec<&PathBuf> = before.keys().filter(|p| after.get(*p) != before.get(*p)).chain(after.keys().filter(|p| !before.contains_key(*p))).collect();
    assert!(changed.is_empty(), "fetching without a yes changed {changed:?}");
    for mark in ["HOOK-RAN"] {
        assert!(!h.join(mark).exists(), "{mark}: a program of the repository ran before anybody said yes");
    }
    assert!(!y.join("SSH-RAN").exists(), "the ssh command of a repository ran before anybody said yes");

    // ---- the person says yes to all four
    trust(&names).unwrap();
    let said = fetch_all(&rows);
    let by = |n: &str| said.iter().find(|d| d.name == n).unwrap_or_else(|| panic!("{n} in {said:?}")).error.clone();
    assert_eq!((by("seed"), by("hostile"), by("honest")), (None, None, None));
    // With the yes, the hook of the repository ran: that is what the question is for.
    assert!(h.join("HOOK-RAN").exists());
    // The ssh command ran too, since Git really starts it for an ssh address, and its failure is reported.
    assert!(y.join("SSH-RAN").exists(), "the ssh command was not started, so the check before the yes proved nothing");
    assert!(by("sshy").is_some());
    // The tag that only this repository has is still there, though fetch.pruneTags is set.
    assert!(git(&t, &["tag", "--list", "only-here"]).contains("only-here"), "a local tag was deleted by the fetch");
    // A legacy remote file is refused, with its name.
    let e = by("legacy").unwrap_or_default();
    assert!(e.starts_with("not fetched:") && e.contains(".git/remotes/old"), "{e}");
    // The mirror is not fetched whatever the person said: its refspec could delete a branch.
    let e = by("mirror").unwrap_or_default();
    assert!(e.starts_with("not fetched: remote.origin.fetch writes into"), "{e}");
    assert!(git(&m, &["branch", "--list", "work"]).contains("work"), "a local branch was deleted");
    assert!(!m.join(".git/FETCH_HEAD").exists());

    // A repository that comes into the folder after the yes is asked about, and only it.
    git(&folder, &["clone", "-q", &url, "late"]);
    let rows = survey(&folder);
    let asked = untrusted(&rows);
    assert_eq!(asked, [folder.join("late")], "{asked:?}");
    let q = kernel::fleet::trust_question(&asked);
    assert!(q.contains("late"), "{q}");

    fs::remove_dir_all(base).unwrap();
}

//! `kernel-cli commit` and `kernel-cli branch`, as programs, on real repositories made in a temporary folder. The identity
//! is set in the temporary repository's own config, never in the person's, and no remote is made or named.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").args(["-c", "commit.gpgsign=false"]).args(args).current_dir(dir).output().expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A folder where everything is trusted, and settings of this test that say so.
fn room() -> &'static Path {
    static ROOM: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOM.get_or_init(|| {
        let base = std::env::temp_dir().join(format!("kernel-cli-git-{}", std::process::id()));
        fs::create_dir_all(base.join("room")).unwrap();
        let mut s = kernel::trust::Store::default();
        s.trust(kernel::trust::entry(&base.join("room"), true).unwrap());
        for k in ["Quarter/Kernel", "Library/Application Support/Quarter/Kernel"] {
            s.write(&base.join("home").join(k)).unwrap();
        }
        base
    })
}

fn repo(name: &str) -> PathBuf {
    let d = room().join("room").join(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    let d = kernel::place::real(&d).unwrap();
    git(&d, &["init", "-q", "-b", "main"]);
    git(&d, &["config", "user.name", "T"]);
    // Git for Windows is set to change line ends, and these tests hold bytes.
    git(&d, &["config", "core.autocrlf", "false"]);
    git(&d, &["config", "user.email", "t@e.com"]);
    d
}

fn kc(what: &str, args: &[&str]) -> (Option<i32>, String, String) {
    kc_as(&room().join("home"), what, args)
}

/// The same for a person whose settings are in `home`.
fn kc_as(home: &Path, what: &str, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg(what).args(args).env("HOME", home).env("XDG_CONFIG_HOME", home).env("APPDATA", home).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn count(d: &Path) -> usize {
    Command::new("git").args(["rev-list", "--count", "--all"]).current_dir(d).output().ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok()).unwrap_or(0)
}

#[test]
fn a_commit_takes_the_named_files_and_only_them() {
    let d = repo("commit");
    let r = d.to_str().unwrap();
    fs::write(d.join("a.c"), "1\n").unwrap();
    fs::write(d.join("b.c"), "2\n").unwrap();
    // A name that is also a pattern for the other files. Windows has no name with a star.
    let star = if cfg!(windows) { "[ab].c" } else { "*.c" };
    fs::write(d.join(star), "star\n").unwrap();
    let message = "Add a\n\nBecause é matters, and 100% of the rest.";
    let (code, out, err) = kc("commit", &["--repo", r, "--message", message, "a.c"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    let sha = git(&d, &["rev-parse", "--short", "HEAD"]);
    // Changed on review: the answer lists the files of the commit, not only the hash.
    assert_eq!(out, format!("Committed {}. In it:\nA\ta.c\n", sha.trim()));
    assert_eq!(git(&d, &["log", "-1", "--format=%B"]).trim_end(), message);
    assert_eq!(git(&d, &["show", "--name-only", "--format=", "HEAD"]).trim_end(), "a.c");
    // b.c and the pattern were not named, so they are still not in Git.
    assert_eq!(git(&d, &["status", "--porcelain"]).lines().collect::<Vec<_>>(), [format!("?? {star}").as_str(), "?? b.c"]);
    // A file named with a pattern is that file, not every file that fits it.
    let (code, _, err) = kc("commit", &["--repo", r, "--message", "star", star]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert_eq!(git(&d, &["show", "--name-only", "--format=", "HEAD"]).trim_end(), star);
    assert_eq!(git(&d, &["status", "--porcelain"]).trim_end(), "?? b.c");
    // What was made ready by hand is committed with no path, and a change after that is left out.
    git(&d, &["add", "b.c"]);
    fs::write(d.join("b.c"), "2\nmore\n").unwrap();
    let (code, _, err) = kc("commit", &["--repo", r, "--message", "b"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert_eq!(git(&d, &["show", "HEAD:b.c"]), "2\n");
    assert_eq!(git(&d, &["status", "--porcelain"]).trim_end(), " M b.c");
    // From a folder inside the repository, a path is read from there.
    fs::create_dir_all(d.join("sub")).unwrap();
    fs::write(d.join("sub/x.c"), "x\n").unwrap();
    let (code, _, err) = kc("commit", &["--repo", d.join("sub").to_str().unwrap(), "--message", "x", "x.c"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert_eq!(git(&d, &["show", "--name-only", "--format=", "HEAD"]).trim_end(), "sub/x.c");
    // A deleted file is committed as deleted.
    fs::remove_file(d.join("a.c")).unwrap();
    assert_eq!(kc("commit", &["--repo", r, "--message", "gone", "a.c"]).0, Some(0));
    assert_eq!(git(&d, &["show", "--name-status", "--format=", "HEAD"]).trim_end(), "D\ta.c");
    let _ = fs::remove_dir_all(&d);
}

/// A sent folder with its own hooks: `commit` and `branch` ran them, though nobody had trusted the folder. `online`
/// started gh with this person's sign-in.
#[cfg(unix)]
#[test]
fn a_folder_that_is_not_trusted_runs_no_hook_and_asks_nothing_online() {
    use std::os::unix::fs::PermissionsExt;
    let d = repo("stranger");
    let (r, nobody) = (d.to_str().unwrap(), room().join("nobody"));
    fs::create_dir_all(&nobody).unwrap();
    fs::write(d.join("a.c"), "1\n").unwrap();
    git(&d, &["add", "a.c"]);
    git(&d, &["commit", "-q", "-m", "one"]);
    git(&d, &["branch", "other"]);
    git(&d, &["remote", "add", "origin", "https://github.com/nobody/nothing.git"]);
    let mark = room().join("hook-ran");
    for h in ["pre-commit", "post-checkout"] {
        let f = d.join(".git/hooks").join(h);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(&f, format!("#!/bin/sh\ntouch '{}'\n", mark.display())).unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(d.join("a.c"), "2\n").unwrap();
    for (what, args) in [("commit", vec!["--repo", r, "--message", "two", "a.c"]), ("branch", vec!["--repo", r, "other"]), ("branch", vec!["--repo", r, "--new", "third"])] {
        let (code, out, err) = kc_as(&nobody, what, &args);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{args:?}: {err}");
        assert!(err.contains(kernel::trust::ASK) && err.contains("trust it"), "{err}");
    }
    assert!(!mark.exists(), "a hook of the folder ran before anybody trusted it");
    assert_eq!((count(&d), git(&d, &["status", "--porcelain"]).trim_end()), (1, " M a.c"));
    let (code, out, err) = kc_as(&nobody, "online", &["--repo", r]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains(kernel::trust::ASK), "{out}");
    // Reading needs no trust, and with it the hooks belong to the project.
    assert_eq!(kc_as(&nobody, "branch", &["--repo", r]).0, Some(0));
    assert_eq!(kc("commit", &["--repo", r, "--message", "two", "a.c"]).0, Some(0));
    assert!(mark.exists(), "the trap does not work, so this shows nothing");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_commit_that_is_refused_makes_no_commit() {
    let d = repo("refused");
    let r = d.to_str().unwrap();
    fs::write(d.join("a.c"), "1\n").unwrap();
    let n = count(&d);
    for (args, want) in [
        (vec!["--message", "m"], "nothing is ready to commit"),
        (vec!["--message", "   ", "a.c"], "write a message first"),
        (vec!["--message", "", "a.c"], "write a message first"),
        (vec!["a.c"], "write the words of the commit"),
        (vec!["--message", "m", "nope.c"], "nope.c"),
        (vec!["--message", "m", ""], "a path is empty"),
        (vec!["--message"], "--message needs"),
        (vec!["--message", "m", "--nope"], "commit has no --nope"),
    ] {
        let mut a = vec!["--repo", r];
        a.extend(args.iter());
        let (code, out, err) = kc("commit", &a);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{args:?}: {err}");
        assert!(err.contains(want), "{args:?}: {err}");
        assert_eq!(count(&d), n, "{args:?} made a commit");
    }
    // Not a repository.
    let plain = room().join("plain");
    fs::create_dir_all(&plain).unwrap();
    let (code, _, err) = kc("commit", &["--repo", plain.to_str().unwrap(), "--message", "m", "a.c"]);
    assert_eq!(code, Some(2));
    assert!(err.contains("is not in a Git repository"), "{err}");
    let _ = fs::remove_dir_all(&plain);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_branch_is_listed_made_switched_to_and_kept_apart() {
    let d = repo("branch");
    let r = d.to_str().unwrap();
    // No commit yet: the list says so and does not make one up.
    let (code, out, _) = kc("branch", &["--repo", r]);
    assert_eq!(code, Some(0));
    assert_eq!(out, "No branch has a commit yet (you are on main).\n");
    fs::write(d.join("a.c"), "main\n").unwrap();
    assert_eq!(kc("commit", &["--repo", r, "--message", "one", "a.c"]).0, Some(0));
    let (_, out, _) = kc("branch", &["--repo", r]);
    assert_eq!(out, "* main\n");
    // A new branch starts at the commit that is checked out, and the folder is on it.
    let (code, out, err) = kc("branch", &["--repo", r, "--new", "feat/one"]);
    assert_eq!((code, out.as_str(), err.as_str()), (Some(0), "Made the branch feat/one and switched to it.\n", ""));
    assert_eq!(git(&d, &["branch", "--show-current"]).trim(), "feat/one");
    fs::write(d.join("f.c"), "feat\n").unwrap();
    fs::write(d.join("a.c"), "feat edit\n").unwrap();
    assert_eq!(kc("commit", &["--repo", r, "--message", "on feat", "f.c", "a.c"]).0, Some(0));
    let (_, out, _) = kc("branch", &["--repo", r]);
    let mut lines: Vec<&str> = out.lines().collect();
    lines.sort();
    assert_eq!(lines, ["  main", "* feat/one"]);
    // Back to main: the commit of feat is not in it, and the file of feat is gone from the folder.
    let (code, out, _) = kc("branch", &["--repo", r, "main"]);
    assert_eq!((code, out.as_str()), (Some(0), "Switched to main.\n"));
    assert_eq!(fs::read_to_string(d.join("a.c")).unwrap(), "main\n");
    assert!(!d.join("f.c").exists());
    assert_eq!(git(&d, &["log", "--format=%s", "main"]).trim(), "one");
    // A change in the folder comes along to a branch that does not touch the file, and is kept.
    fs::write(d.join("loose.c"), "loose\n").unwrap();
    assert_eq!(kc("branch", &["--repo", r, "feat/one"]).0, Some(0));
    assert_eq!(fs::read_to_string(d.join("loose.c")).unwrap(), "loose\n");
    assert_eq!(kc("branch", &["--repo", r, "main"]).0, Some(0));
    // A change that would be lost is not lost: Git refuses, the file keeps its words, and the branch stays.
    fs::write(d.join("a.c"), "my unsaved work\n").unwrap();
    let (code, out, err) = kc("branch", &["--repo", r, "feat/one"]);
    assert_eq!((code, out.as_str()), (Some(2), ""), "{err}");
    assert_eq!(fs::read_to_string(d.join("a.c")).unwrap(), "my unsaved work\n");
    assert_eq!(git(&d, &["branch", "--show-current"]).trim(), "main");
    fs::write(d.join("a.c"), "main\n").unwrap();
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn bad_branch_names_and_branches_that_are_not_there_are_refused() {
    let d = repo("badbranch");
    let r = d.to_str().unwrap();
    fs::write(d.join("a.c"), "1\n").unwrap();
    assert_eq!(kc("commit", &["--repo", r, "--message", "one", "a.c"]).0, Some(0));
    let before = git(&d, &["branch", "--list"]);
    for name in ["bad name", "a..b", "x.lock", "main/", "a@{b", "-x", "", "   ", "~x", "a:b", "main"] {
        let (code, out, err) = kc("branch", &["--repo", r, "--new", name]);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{name:?}: {err}");
        assert!(!err.is_empty(), "{name:?}");
        assert_eq!(git(&d, &["branch", "--list"]), before, "{name:?} changed the branches");
    }
    let (code, _, err) = kc("branch", &["--repo", r, "nope"]);
    assert_eq!(code, Some(2), "{err}");
    let (code, _, err) = kc("branch", &["--repo", r, "--orphan"]);
    assert_eq!(code, Some(2), "{err}");
    // Two names, a name and --new together.
    assert_eq!(kc("branch", &["--repo", r, "a", "b"]).0, Some(2));
    assert_eq!(kc("branch", &["--repo", r, "a", "--new", "b"]).0, Some(2));
    assert_eq!(git(&d, &["branch", "--list"]), before);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn files_made_ready_before_and_not_named_are_not_taken_in_silence() {
    let d = repo("staged");
    let r = d.to_str().unwrap();
    fs::write(d.join("a.c"), "1\n").unwrap();
    fs::write(d.join("b.c"), "2\n").unwrap();
    fs::create_dir_all(d.join("dir")).unwrap();
    fs::write(d.join("dir/x.c"), "x\n").unwrap();
    fs::write(d.join("c.c"), "3\n").unwrap();
    git(&d, &["add", "b.c"]);
    let n = count(&d);
    let (code, out, err) = kc("commit", &["--repo", r, "--message", "m", "a.c"]);
    assert_eq!((code, out.as_str()), (Some(2), ""), "{err}");
    assert!(err.contains("b.c") && err.contains("Name them too") && err.contains("no PATH"), "{err}");
    assert_eq!(count(&d), n, "a refused commit made a commit");
    assert_eq!(git(&d, &["status", "--porcelain"]).lines().filter(|l| l.starts_with("A ")).count(), 1, "a.c must not have been made ready either");
    // Naming both works, and the answer lists the files of the commit.
    let (code, out, err) = kc("commit", &["--repo", r, "--message", "m", "a.c", "b.c"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.starts_with("Committed ") && out.contains("A\ta.c") && out.contains("A\tb.c") && !out.contains("c.c"), "{out}");
    // A staged file inside a named folder is named by it.
    git(&d, &["add", "dir/x.c"]);
    let (code, out, err) = kc("commit", &["--repo", r, "--message", "d", "dir"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("A\tdir/x.c"), "{out}");
    // No PATH: what is ready is committed, and listed.
    git(&d, &["add", "c.c"]);
    let (code, out, _) = kc("commit", &["--repo", r, "--message", "c"]);
    assert_eq!(code, Some(0));
    assert!(out.contains("A\tc.c"), "{out}");
    let _ = fs::remove_dir_all(&d);
}

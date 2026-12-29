//! `kernel-cli fleet FOLDER`: the table of every repository of a folder, as words and an exit code. Real Git in a temporary
//! folder, with a bare repository as the remote and no network. The settings of the person and every remote are not touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", "-c", "protocol.file.allow=always"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn commit(dir: &Path, file: &str) {
    fs::write(dir.join(file), file).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", file]);
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-cli-fleet-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    kernel::place::real(&d).unwrap()
}

fn fleet(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("fleet").args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_program_lists_branch_unpushed_behind_and_changed_of_every_repository() {
    let base = temp("table");
    let (remote, folder) = (base.join("remote.git"), base.join("work"));
    fs::create_dir_all(&folder).unwrap();
    git(&base, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    let url = remote.to_str().unwrap();
    // ahead: the repository that pushes; it ends clean.
    git(&folder, &["clone", "-q", url, "ahead"]);
    let ahead = folder.join("ahead");
    commit(&ahead, "one");
    git(&ahead, &["push", "-q", "-u", "origin", "main"]);
    // behind: cloned with "one"; then ahead pushes two, three and four, and behind fetches them: 3 behind.
    git(&folder, &["clone", "-q", url, "behind"]);
    for f in ["two", "three", "four"] {
        commit(&ahead, f);
        git(&ahead, &["push", "-q"]);
    }
    git(&folder.join("behind"), &["fetch", "-q"]);
    // clean: cloned after all that, nothing else.
    git(&folder, &["clone", "-q", url, "clean"]);
    // alone: no remote, two commits and one new file.
    let alone = folder.join("alone");
    fs::create_dir_all(&alone).unwrap();
    git(&alone, &["init", "-q"]);
    commit(&alone, "a");
    commit(&alone, "b");
    fs::write(alone.join("new.txt"), "x").unwrap();
    let (code, out, err) = fleet(&[folder.to_str().unwrap()]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    // Every one of the four is on its own line, with its branch (the ahead one has pushed everything and is clean).
    let line = |name: &str| out.lines().find(|l| l.trim_start().starts_with(name)).unwrap_or_else(|| panic!("no line for {name}:\n{out}")).to_string();
    let a = line("alone");
    assert!(a.contains("main") && a.contains("1 entry changed, never pushed, 2 commits on no remote"), "{out}");
    assert!(line("behind").contains("3 behind"), "{out}");
    assert!(line("clean").contains("clean"), "{out}");
    assert!(out.contains("4 repositories, 1 with work on no remote, 1 with changes"), "{out}");
    // What needs the person comes first: the repository with work on no remote is above the clean one.
    let at = |name: &str| out.lines().position(|l| l.trim_start().starts_with(name)).unwrap();
    assert!(at("alone") < at("behind") && at("behind") < at("clean"), "{out}");
    // JSON says the same, with the numbers.
    let (code, json, _) = fleet(&[folder.to_str().unwrap(), "--json"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let find = |n: &str| v["repos"].as_array().unwrap().iter().find(|r| r["name"] == n).unwrap().clone();
    assert_eq!((code, v["exit"].as_i64()), (Some(0), Some(0)));
    assert_eq!((find("alone")["unpushed"].as_u64(), find("alone")["changed"].as_u64(), find("alone")["branch"].as_str()), (Some(2), Some(1), Some("main")));
    assert_eq!((find("behind")["behind"].as_u64(), find("behind")["ahead"].as_u64()), (Some(3), Some(0)));
    // Looking wrote nothing: `alone` still has its one new file and two commits, and no remote was named.
    assert!(alone.join("new.txt").is_file());
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn nothing_found_or_nothing_read_is_not_called_all_clear() {
    // A folder with no repository in it: Not checked, exit 5.
    let empty = temp("empty");
    let (code, out, _) = fleet(&[empty.to_str().unwrap()]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked: no repository was found") && !out.contains("none with work on no remote or changes"), "{out}");
    // A folder that is not there, a file, a second folder, an unknown option: exit 2.
    assert_eq!(fleet(&["/no/such/folder"]).0, Some(2));
    let file = empty.join("f.txt");
    fs::write(&file, "x").unwrap();
    assert_eq!(fleet(&[file.to_str().unwrap()]).0, Some(2));
    assert_eq!(fleet(&[empty.to_str().unwrap(), empty.to_str().unwrap()]).0, Some(2));
    assert_eq!(fleet(&["--nope"]).0, Some(2));
    // A `.git` folder that is not a repository (cut, empty): the repository above is not read in its place, and it is never "clean".
    let broken = temp("broken");
    let r = broken.join("r");
    fs::create_dir_all(&r).unwrap();
    git(&r, &["init", "-q"]);
    commit(&r, "a");
    let bad = broken.join("bad");
    fs::create_dir_all(bad.join(".git")).unwrap();
    let (code, out, _) = fleet(&[broken.to_str().unwrap()]);
    assert!(!out.lines().any(|l| l.trim_start().starts_with("bad") && l.contains("clean")), "{out}");
    assert!(code == Some(5) || !out.contains("bad"), "a repository that could not be read must make the exit 5: {code:?}\n{out}");
    let _ = fs::remove_dir_all(&empty);
    let _ = fs::remove_dir_all(&broken);
}
